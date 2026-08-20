//! Windows 系统回环采集（WASAPI loopback，经 `wasapi` crate）。
//!
//! 频谱可视化（`cava.rs`）与听歌识曲（`recognize.rs`）共用：以默认**渲染**设备
//! 开 loopback 采集，输出统一的 f32 mono 48kHz 采样流。
//!
//! 首选请求 32bit float / 立体声 / 48kHz（`AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM` SRC，
//! 二者组合），由 Windows 引擎自动做采样率与格式转换；若失败则回退到设备混音格式，
//! 手动解码为 f32、下混 mono 并线性重采样到 48kHz。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::OnceLock;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use wasapi::{
    get_default_device, AudioClient, AudioCaptureClient, Direction, Handle, SampleType, ShareMode,
    WaveFormat,
};

/// 统一输出的采样率。
pub const TARGET_SAMPLE_RATE: u32 = 48000;
/// 采集线程每块推给下游的 mono 采样数。
const CHUNK_FRAMES: usize = 4096;
/// wasapi crate 的通用错误类型（`Box<dyn Error>`，非 Send+Sync，无法直接 `?` 进 anyhow）。
type WResult<T> = Result<T, Box<dyn std::error::Error>>;

/// 探测默认渲染设备能否开 loopback 采集（轻量，缓存）。
pub fn supported() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        let _ = wasapi::initialize_mta();
        probe_loopback().is_ok()
    })
}

/// 只验证「能初始化 loopback 流」（不实际采集数据）。
fn probe_loopback() -> WResult<()> {
    let _ = open_loopback()?;
    Ok(())
}

/// 打开到默认渲染设备的 loopback 采集流。返回：
/// `(audio_client, capture_client, 帧字节数, 实际格式, 事件句柄)`。
///
/// **注意**：`AudioClient`/`AudioCaptureClient` 均 `!Send`，只能在当前线程使用。
/// 直接用引擎混音格式（`get_mixformat`）初始化：解码参数一律取自真实交付格式，
/// 不信任 autoconvert 的假定，避免采样率/位深/通道对位错乱。
fn open_loopback() -> WResult<(AudioClient, AudioCaptureClient, usize, WaveFormat, Handle)> {
    let device = get_default_device(&Direction::Render)?;
    let mut client = device.get_iaudioclient()?;
    let (_def_time, min_time) = client.get_periods()?;

    let mix = client.get_mixformat()?;
    client
        .initialize_client(&mix, min_time, &Direction::Capture, &ShareMode::Shared, false)?;

    let bpf = mix.get_blockalign() as usize;
    let h_event = client.set_get_eventhandle()?;
    let cap = client.get_audiocaptureclient()?;
    client.start_stream()?;
    Ok((client, cap, bpf, mix, h_event))
}

/// 最后一次生效的采集流格式说明（供诊断输出）。
static FORMAT_NOTE: OnceLock<String> = OnceLock::new();

pub fn format_note() -> Option<&'static str> {
    FORMAT_NOTE.get().map(|s| s.as_str())
}

fn remember_format(fmt: &WaveFormat) {
    let _ = FORMAT_NOTE.get_or_init(|| {
        let sub = match fmt.get_subformat() {
            Ok(SampleType::Float) => "float",
            Ok(SampleType::Int) => "int",
            _ => "?",
        };
        format!(
            "{sub}{}/{}ch/{}Hz",
            fmt.get_bitspersample(),
            fmt.get_nchannels(),
            fmt.get_samplespersec()
        )
    });
}

/// 连续回环流：后台采集线程推 mono 块，任意线程可拉取。
pub struct LoopbackStream {
    rx: mpsc::Receiver<Vec<f32>>,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
    pending: Vec<f32>,
    started_at: Instant,
}

impl LoopbackStream {
    /// 启动一条回环采集流。
    pub fn start() -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = Arc::clone(&stop);
        let started_at = Instant::now();
        let join = thread::Builder::new()
            .name("wasapi-loopback".into())
            .spawn(move || capture_thread(tx, stop2))
            .context("spawn loopback capture thread")?;
        Ok(Self {
            rx,
            stop,
            join: Some(join),
            pending: Vec::new(),
            started_at,
        })
    }

    /// 采集流启动时刻（用于识别外部源的时间对齐）。
    pub fn started_at(&self) -> Instant {
        self.started_at
    }

    /// 拉取最多 `want` 个 f32 mono 48kHz 采样追加到 `out`；返回实际追加个数。
    /// 每轮最多阻塞约 200ms，流断开后返回余量（之后恒 0）。
    pub fn read_mono_48k(&mut self, out: &mut Vec<f32>, want: usize) -> usize {
        while self.pending.len() < want {
            match self.rx.recv_timeout(Duration::from_millis(200)) {
                Ok(chunk) => self.pending.extend(chunk),
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        let n = want.min(self.pending.len());
        out.extend_from_slice(&self.pending[..n]);
        self.pending.drain(..n);
        n
    }
}

impl Drop for LoopbackStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.join.take() {
            let _ = h.join();
        }
    }
}

fn capture_thread(tx: mpsc::Sender<Vec<f32>>, stop: Arc<AtomicBool>) {
    let _ = wasapi::initialize_mta();
    if let Err(e) = run_capture(&tx, &stop) {
        eprintln!("[LOOPBACK] 采集线程退出: {e:#}");
    }
    drop(tx);
}

fn run_capture(tx: &mpsc::Sender<Vec<f32>>, stop: &AtomicBool) -> WResult<()> {
    let (client, cap, bpf, format, h_event) = open_loopback()?;
    remember_format(&format);
    let input_rate = format.get_samplespersec();
    let mut resampler = LinResampler::new(input_rate, TARGET_SAMPLE_RATE);
    let mut deque: VecDeque<u8> = VecDeque::new();
    let mut chunk: Vec<f32> = Vec::with_capacity(CHUNK_FRAMES);

    while !stop.load(Ordering::Relaxed) {
        if h_event.wait_for_event(1000).is_err() {
            continue; // 超时：回到循环检查停止标记，并排空缓冲区
        }
        let flags = match cap.read_from_device_to_deque(bpf, &mut deque) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("[LOOPBACK] 读取失败: {e}");
                break;
            }
        };
        let frames = deque.len() / bpf;
        chunk.clear();
        chunk.reserve(frames);
        if flags.silent || frames == 0 {
            chunk.resize(frames, 0.0);
            deque.clear();
        } else {
            // 混音格式原文交付：解码 → 下混 mono → 线性重采样到 48kHz。
            // 不假定 float32/立体声/48k，一律按真实格式解码。
            let bytes: Vec<u8> = deque.drain(..).collect();
            decode_mono_48k(&format, &bytes, &mut resampler, &mut chunk);
        }
        if !chunk.is_empty() && tx.send(chunk.clone()).is_err() {
            break;
        }
    }
    let _ = client.stop_stream();
    Ok(())
}

/// 阻塞式录制 `seconds` 秒回环音频，返回 f32 mono 48kHz 采样与采集启动时刻。
pub fn capture_mono_48k(seconds: f32) -> Result<(Vec<f32>, Instant)> {
    let mut stream = LoopbackStream::start()?;
    let started_at = stream.started_at();
    let want = (TARGET_SAMPLE_RATE as f32 * seconds.max(0.1)) as usize;
    let mut out = Vec::with_capacity(want);
    let deadline =
        Instant::now() + Duration::from_secs_f32(seconds.max(0.1)) + Duration::from_secs(5);
    while out.len() < want {
        let remaining = want - out.len();
        let n = stream.read_mono_48k(&mut out, remaining);
        if n == 0 {
            if Instant::now() >= deadline {
                return Err(anyhow::anyhow!("回环采集超时（无数据）"));
            }
            thread::sleep(Duration::from_millis(30));
        }
    }
    Ok((out, started_at))
}

/// 把任意 WASAPI 格式的原始字节解码为 f32 mono 并重采样到 48kHz。
fn decode_mono_48k(fmt: &WaveFormat, bytes: &[u8], resampler: &mut LinResampler, out: &mut Vec<f32>) {
    let channels = fmt.get_nchannels() as usize;
    let bits = fmt.get_bitspersample() as usize;
    let sub = fmt.get_subformat().unwrap_or(SampleType::Float);
    let bytes_per_sample = bits / 8;
    let frame_bytes = channels * bytes_per_sample;
    if frame_bytes == 0 {
        return;
    }
    let mut i = 0usize;
    while i + frame_bytes <= bytes.len() {
        let mut acc = 0.0f32;
        for ch in 0..channels {
            let off = i + ch * bytes_per_sample;
            let s = match sub {
                SampleType::Float => match bytes_per_sample {
                    4 => {
                        f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
                    }
                    8 => {
                        let mut b = [0u8; 8];
                        b.copy_from_slice(&bytes[off..off + 8]);
                        f64::from_le_bytes(b) as f32
                    }
                    _ => 0.0,
                },
                SampleType::Int => decode_int_sample(bytes, off, bytes_per_sample),
            };
            acc += s;
        }
        resampler.feed(acc / channels as f32, out);
        i += frame_bytes;
    }
}

fn decode_int_sample(bytes: &[u8], off: usize, n: usize) -> f32 {
    match n {
        1 => (bytes[off] as i8) as f32 / 128.0,
        2 => {
            let v = i16::from_le_bytes([bytes[off], bytes[off + 1]]) as f32;
            v / 32768.0
        }
        3 => {
            let b0 = bytes[off] as u32;
            let b1 = bytes[off + 1] as u32;
            let b2 = bytes[off + 2] as u32;
            let mut v = b0 | (b1 << 8) | (b2 << 16);
            if v & 0x80_0000 != 0 {
                v |= 0xFF00_0000;
            }
            (v as i32 as f32) / 8_388_608.0
        }
        4 => {
            let v = i32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
                as f32;
            v / 2_147_483_648.0
        }
        _ => 0.0,
    }
}

/// 线性重采样器（相位累加，比值任意），简单可靠。
struct LinResampler {
    step: f32,
    pos: f32,
    last_in: f32,
    have: bool,
}

impl LinResampler {
    fn new(rate_in: u32, rate_out: u32) -> Self {
        let step = if rate_out == 0 {
            1.0
        } else {
            rate_in as f32 / rate_out as f32
        };
        Self {
            step,
            pos: 0.0,
            last_in: 0.0,
            have: false,
        }
    }

    /// 喂入一个输入采样，可能向 `out` 产出 0..N 个输出采样。
    fn feed(&mut self, x: f32, out: &mut Vec<f32>) {
        if !self.have {
            self.last_in = x;
            self.have = true;
            self.pos = 0.0;
            return;
        }
        while self.pos < 1.0 {
            out.push(self.last_in + self.pos * (x - self.last_in));
            self.pos += self.step;
        }
        self.pos -= 1.0;
        self.last_in = x;
    }
}