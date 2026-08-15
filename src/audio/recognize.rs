//! 听歌识曲：系统回环采集 → node 侧车指纹 → NetEase audio_match。
//!
//! afp.wasm 是 emscripten+embind 混淆模块，`ExtractQueryFP` 无法在 wasmtime
//! 直接驱动，故指纹经 Node 子进程调用 `fp.cjs` 生成（见 `assets/recognize/`）。
//! 回环采集用 `pw-record` + `pw-link`（`--target` 采到静音，不可用）。

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use ureq::ResponseExt;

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
}

/// 探测当前活动的 Audio/Sink（state==running 优先，否则任一 Sink）。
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

/// 完整识别流程：采集 ~seconds 秒回环 → 指纹 → 匹配。
pub fn run_recognition(
    sink: &str,
    assets_dir: &Path,
    seconds: u64,
) -> Result<RecognitionResult, String> {
    let out_dir = std::env::temp_dir().join("cnmplayer_recognize");
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let raw = out_dir.join("cap.raw");

    capture_loopback(sink, &raw, seconds)?;
    let fp = fingerprint(assets_dir, &raw)?;
    match_audio(&fp)
}

fn capture_loopback(sink: &str, raw: &Path, seconds: u64) -> Result<(), String> {
    let _ = std::fs::remove_file(raw);
    let mut rec = Command::new("pw-record")
        .args(["--format", "f32", "--channels", "1", "--rate", "48000"])
        .arg(raw)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("无法启动 pw-record: {e}"))?;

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
    Ok(())
}

fn fingerprint(assets_dir: &Path, raw: &Path) -> Result<String, String> {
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
                .args(["4", "6"])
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
        duration_ms: song["duration"].as_i64().unwrap_or(0),
        start_ms: first["startTime"].as_i64().unwrap_or(0),
    })
}
