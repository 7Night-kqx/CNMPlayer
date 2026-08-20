//! 听歌识曲：系统回环采集 → node 侧车指纹 → NetEase audio_match。
//!
//! afp.wasm 是 emscripten+embind 混淆模块，`ExtractQueryFP` 无法在 wasmtime
//! 直接驱动，故指纹经 Node 子进程调用 `fp.cjs` 生成（见 `assets/recognize/`）。
//! 回环采集按平台分派：Linux/其他用 `pw-record` + `pw-link`
//! （`--target` 采到静音，不可用）；Windows 用 WASAPI loopback
//! （`crate::audio::loopback`），输出格式一致（f32 mono 48kHz raw）。

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// 识别结果（来自 audio_match `data.result[0]`）。
#[derive(Debug, Clone)]
pub struct RecognitionResult {
    pub song_name: String,
    pub artist: String,
    pub album: String,
    pub song_id: String,
    pub duration_ms: i64,
    /// 命中位置（毫秒）。
    pub start_ms: i64,
    /// 歌曲音频真正开始流入采集文件的时刻（用于外部源精确对齐）。
    pub audio_onset: Option<Instant>,
    /// 录音开始时刻（pw-record 启动成功）。
    pub record_started_at: Instant,
    /// 实际用于指纹窗口的起点（秒）= onset 检测值或回退 4.0。
    pub from_used: f32,
}

/// 探测当前活动的 Audio/Sink（state==running 优先，否则任一 Sink）。
/// Windows 用 WASAPI loopback（默认渲染设备），无需探测，恒可用。
#[cfg(not(windows))]
pub fn detect_active_sink() -> Option<String> {
    let out = Command::new("pw-dump").output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let arr = v.as_array()?;
    let mut running: Option<String> = None;
    let mut any: Option<String> = None;
    for p in arr {
        let props = &p["info"]["props"];
        if props["media.class"].as_str() != Some("Audio/Sink") {
            continue;
        }
        let name = props["node.name"].as_str()?.to_string();
        if any.is_none() {
            any = Some(name.clone());
        }
        if p["info"]["state"].as_str() == Some("running") {
            running = Some(name);
        }
    }
    running.or(any)
}

/// Windows：WASAPI loopback 采集的对象即默认渲染设备，无需探测 sink。
#[cfg(windows)]
pub fn detect_active_sink() -> Option<String> {
    Some("default".to_string())
}

/// 完整识别流程：采集 ~seconds 秒回环 → 指纹 → 匹配。
pub fn run_recognition(
    sink: &str,
    assets_dir: &Path,
    seconds: u64,
) -> Result<RecognitionResult, String> {
    let out_dir = std::env::temp_dir().join("cnmplayer_recognize");
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let raw = out_dir.join("cap.raw");

    let info = capture_loopback(sink, &raw, seconds)?;
    // 指纹窗口对齐到歌曲真正起点，消除固定 `from` 带来的 ~4s 超前。
    let from = info.onset_file_sec.unwrap_or(4.0);
    eprintln!(
        "[RECOGNIZE-ONSET] onset_file_sec={:?} from_used={} record_started_at={:?}",
        info.onset_file_sec, from, info.record_started_at,
    );
    let fp = fingerprint(assets_dir, &raw, from)?;
    let mut res = match_audio(&fp)?;
    res.audio_onset =
        info.onset_file_sec.map(|a| info.record_started_at + Duration::from_secs_f32(a));
    res.record_started_at = info.record_started_at;
    res.from_used = from;
    Ok(res)
}

/// 采集信息。
struct CaptureInfo {
    /// 歌曲音频在采集文件中的起点（秒）；检测失败为 `None`。
    onset_file_sec: Option<f32>,
    /// 录音开始时刻（pw-record 启动成功）。
    record_started_at: Instant,
}

#[cfg(not(windows))]
fn capture_loopback(sink: &str, raw: &Path, seconds: u64) -> Result<CaptureInfo, String> {
    let _ = std::fs::remove_file(raw);
    let mut rec = Command::new("pw-record")
        .args(["--format", "f32", "--channels", "1", "--rate", "48000"])
        .arg(raw)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("无法启动 pw-record: {e}"))?;
    let record_started_at = Instant::now();

    std::thread::sleep(Duration::from_millis(1000));

    // 断开默认源到 record 输入的原连接，再手动链接 sink monitor。
    let _ = Command::new("sh")
        .arg("-c")
        .arg(
            "for p in $(pw-link -i 2>/dev/null | rg 'pw-record:input_MONO' | awk '{print $1}'); do pw-link -d \"$p\" 2>/dev/null; done",
        )
        .status();
    std::thread::sleep(Duration::from_millis(300));

    let link = Command::new("pw-link")
        .args([format!("{sink}:monitor_FL"), "pw-record:input_MONO".to_string()])
        .status();
    if !link.map(|s| s.success()).unwrap_or(false) {
        let _ = rec.kill();
        let _ = rec.wait();
        return Err(format!("无法链接回环 monitor（sink: {sink}）"));
    }

    std::thread::sleep(Duration::from_secs(seconds));
    let _ = rec.kill();
    let _ = rec.wait();
    let onset_file_sec = detect_audio_onset(raw);
    Ok(CaptureInfo { onset_file_sec, record_started_at })
}

#[cfg(windows)]
fn capture_loopback(_sink: &str, raw: &Path, seconds: u64) -> Result<CaptureInfo, String> {
    let _ = std::fs::remove_file(raw);
    // WASAPI loopback：录 seconds 秒默认渲染输出，写 f32 mono 48kHz 原始文件。
    let (samples, record_started_at) =
        crate::audio::loopback::capture_mono_48k(seconds as f32)
            .map_err(|e| format!("回环采集失败: {e}"))?;
    let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    std::fs::write(raw, bytes).map_err(|e| format!("写入采集文件失败: {e}"))?;
    let onset_file_sec = detect_audio_onset(raw);
    Ok(CaptureInfo {
        onset_file_sec,
        record_started_at,
    })
}

/// 在 f32 mono 48kHz 采集文件中定位歌曲起点：首个超过阈值且持续 ~50ms 的样本。
fn detect_audio_onset(raw: &Path) -> Option<f32> {
    let bytes = std::fs::read(raw).ok()?;
    if bytes.len() < 4 {
        return None;
    }
    let samples: &[f32] =
        unsafe { std::slice::from_raw_parts(bytes.as_ptr() as *const f32, bytes.len() / 4) };
    const SAMPLE_RATE: f32 = 48000.0;
    const THRESHOLD: f32 = 0.01;
    let hold_frames = (SAMPLE_RATE as usize * 50) / 1000; // 50ms 持续判定
    let mut run = 0usize;
    for (idx, s) in samples.iter().enumerate() {
        if s.abs() >= THRESHOLD {
            run += 1;
            if run >= hold_frames {
                return Some((idx - run + 1) as f32 / SAMPLE_RATE);
            }
        } else {
            run = 0;
        }
    }
    None
}

fn fingerprint(assets_dir: &Path, raw: &Path, from: f32) -> Result<String, String> {
    let fp_cjs = assets_dir.join("fp.cjs");
    if !fp_cjs.is_file() {
        return Err("识别资源缺失（assets/recognize）".to_string());
    }

    let handle = {
        let fp_cjs = fp_cjs.clone();
        let raw = raw.to_path_buf();
        std::thread::spawn(move || -> Option<String> {
            let out = Command::new("node")
                .arg(&fp_cjs)
                .arg(&raw)
                .arg(from.to_string())
                .arg("6")
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .ok()?;
            let mut child = out;
            let stdout = child.stdout.take()?;
            let mut buf = String::new();
            stdout.take(u64::MAX).read_to_string(&mut buf).ok()?;
            let _ = child.wait();
            let mut fp = String::new();
            let mut in_fp = false;
            for line in buf.lines() {
                if line == "FP_START" {
                    in_fp = true;
                    continue;
                }
                if line == "FP_END" {
                    break;
                }
                if in_fp {
                    fp.push_str(line);
                }
            }
            Some(fp)
        })
    };

    match handle.join() {
        Ok(Some(fp)) if !fp.is_empty() => Ok(fp),
        Ok(_) => Err("指纹生成失败".to_string()),
        Err(_) => Err("指纹任务异常".to_string()),
    }
}

fn match_audio(fp: &str) -> Result<RecognitionResult, String> {
    let body = ureq::post("https://interface.music.163.com/api/music/audio/match")
        .header("content-type", "application/x-www-form-urlencoded; charset=UTF-8")
        .header("origin", "chrome-extension://pgphbbekcgpfaekhcbjamjjkegcclhhd")
        .header("user-agent", "Mozilla/5.0")
        .send_form(vec![
            ("sessionId".to_string(), "441df692-afea-4a54-8aff-f5f20fd34f12".to_string()),
            ("algorithmCode".to_string(), "shazam_v2".to_string()),
            ("duration".to_string(), "6".to_string()),
            ("rawdata".to_string(), fp.to_string()),
            ("times".to_string(), "2".to_string()),
            ("decrypt".to_string(), "1".to_string()),
        ])
        .map_err(|e| format!("匹配请求失败: {e}"))?;

    let mut text = String::new();
    body.into_body()
        .into_reader()
        .read_to_string(&mut text)
        .map_err(|e| format!("读取响应失败: {e}"))?;
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("响应解析失败: {e}"))?;

    if v["data"]["noMatchReason"].as_i64().unwrap_or(0) != 0 {
        return Err("未识别到歌曲".to_string());
    }
    let first = v["data"]["result"]
        .as_array()
        .and_then(|a| a.first())
        .ok_or_else(|| "未识别到歌曲".to_string())?;
    let song = &first["song"];
    let duration_ms = song["duration"].as_i64().unwrap_or(0);
    let start_ms = first["startTime"].as_i64().unwrap_or(0);
    // 坏匹配防护：命中位置超出歌曲范围则判识别失败，避免弹窗卡在歌尾。
    if duration_ms > 0 && (start_ms < 0 || start_ms > duration_ms) {
        return Err("匹配位置超出歌曲范围".to_string());
    }
    Ok(RecognitionResult {
        song_name: song["name"].as_str().unwrap_or("未知").to_string(),
        artist: song["artists"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(|ar| ar["name"].as_str())
            .unwrap_or("未知")
            .to_string(),
        album: song["album"]["name"].as_str().unwrap_or("").to_string(),
        song_id: song["id"].as_i64().map(|i| i.to_string()).unwrap_or_default(),
        duration_ms,
        start_ms,
        audio_onset: None,
        record_started_at: Instant::now(),
        from_used: 4.0,
    })
}
