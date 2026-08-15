//! 听歌识曲结果弹窗的独立播放器。
//!
//! 与主队列/主播放器完全解耦：自持一个独立的 rodio `AudioPlayer`（独立输出
//! sink），负责播放识别出的歌曲，并支持从命中位置（`start_ms`）继续、播放/
//! 暂停、快退/快进。流式"从指定位置开始播放"复用主播放器同款机制
//! （Range 偏移 / 无损 seektable / `skip_duration` 兜底）。

use std::io::Seek;
use std::num::NonZero;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use rodio::Source;
use tokio::sync::watch;

use crate::app::api::ApiState;
use crate::app::player::{
    AudioPlayer, AudioPlayerState, StreamingRestartPackage, cache_fingerprint_for_url,
};
use crate::app::streaming::StreamingDownload;
use crate::app::build_stream_client;
use crate::app::RecognitionOutcome;
use crate::data::config::Config;

/// 弹窗播放器快退/快进的步长（秒）。
pub const RECOGNIZE_SEEK_STEP: i64 = 5;

/// 独立播放器：一个识别结果对应一个播放器，随弹窗生命周期创建/销毁。
pub struct RecognizePlayer {
    player: AudioPlayer,
    api: ApiState,
    cookie: Option<String>,
    proxy_enabled: bool,
    proxy_address: String,
    quality: String,
    track: Option<RecognitionOutcome>,
    /// 流重启结果通道（独立任务回传）。
    seek_rx: Option<Receiver<Result<StreamingRestartPackage, String>>>,
    /// 待开始/待跳转的目标时间；由 tick 消费并发起流式重启。
    pending_target: Option<Duration>,
    last_seek_at: Option<Instant>,
    error: Option<String>,
    /// 实际解码毫秒（跨线程原子），供 position() 读取；避免墙钟在流式缓冲
    /// 停顿期间超前于真实音频。按解码采样累计，暂停/停顿时自然冻结。
    position_clock: Arc<AtomicU64>,
    /// 下次重启是否为"初始播放"：若是，则整首缓冲完成后再从命中位置精确
    /// 跳转（消除 VBR 字节偏移导致的音频/歌词错位）；手动 seek 置 false。
    full_buffer_next: bool,
    /// 采集开始时刻（锚点），用于计时器补偿：开播节点 =
    /// `recognition_base_ms + elapsed(采集开始→解码就绪的耗时)`；手动 seek 置 None。
    recognition_anchor: Option<Instant>,
    /// 采集开始时主播放器位置（毫秒），作开播基准；配合 anchor 纯计时器补偿。
    recognition_base_ms: u64,
    /// 采集开始时刻，供挂载点诊断计算主播放器理论位置。
    recognition_capture_started: Option<Instant>,
}

/// 包装解码器：累计已解码采样数，把"解码到哪了"写入共享时钟。
/// 位置 = 播放起点(seek_start) + 已解码时长，而非墙钟。
struct PositionSource {
    inner: Box<dyn Source<Item = f32> + Send>,
    clock: Arc<AtomicU64>,
    sample_rate: u32,
    channels: u32,
    frames: AtomicU64,
    /// 播放起点（seek_start）毫秒；解码位置 = base + 已解码时长。
    base_ms: AtomicU64,
}

impl PositionSource {
    fn new(
        inner: Box<dyn Source<Item = f32> + Send>,
        clock: Arc<AtomicU64>,
        seek_start: Duration,
    ) -> Self {
        let base_ms = seek_start.as_millis() as u64;
        let sample_rate = inner.sample_rate().get();
        let channels = inner.channels().get() as u32;
        clock.store(base_ms, Ordering::Relaxed);
        Self {
            inner,
            clock,
            sample_rate,
            channels,
            frames: AtomicU64::new(0),
            base_ms: AtomicU64::new(base_ms),
        }
    }
}

impl Source for PositionSource {
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }

    fn channels(&self) -> NonZero<u16> {
        self.inner.channels()
    }

    fn sample_rate(&self) -> NonZero<u32> {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        let r = self.inner.try_seek(pos);
        if r.is_ok() {
            let base_ms = pos.as_millis() as u64;
            self.clock.store(base_ms, Ordering::Relaxed);
            self.base_ms.store(base_ms, Ordering::Relaxed);
            self.frames.store(0, Ordering::Relaxed);
        }
        r
    }
}

impl Iterator for PositionSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let sample = self.inner.next()?;
        let frames = self.frames.fetch_add(1, Ordering::Relaxed) + 1;
        // 每 1024 采样（约 23ms @48kHz）更新一次时钟，降低原子写开销。
        if frames % 1024 == 0 {
            let base = self.base_ms.load(Ordering::Relaxed);
            // next() 每帧返回一个交织采样（单声道），真实时长需除以
            // sample_rate × channels（立体声有 2 个采样/时间帧）。
            let denom = (self.sample_rate as u64).saturating_mul(self.channels as u64).max(1);
            let decoded = frames.saturating_mul(1000) / denom;
            self.clock.store(base.saturating_add(decoded), Ordering::Relaxed);
        }
        Some(sample)
    }
}

impl RecognizePlayer {
    pub fn new(config: &Config, api: ApiState) -> Self {
        // 独立配置克隆：关闭启动清理，避免与主播放器重复清理音频缓存目录。
        let mut cfg = config.clone();
        cfg.cache.clean_on_startup = false;
        Self {
            player: AudioPlayer::new(&cfg),
            cookie: api.session_cookie().map(|s| s.to_string()),
            proxy_enabled: config.proxy_enabled,
            proxy_address: config.proxy_address.clone(),
            quality: config.audio_quality.as_api_level().to_string(),
            api,
            track: None,
            seek_rx: None,
            pending_target: None,
            last_seek_at: None,
            error: None,
            position_clock: Arc::new(AtomicU64::new(0)),
            full_buffer_next: false,
            recognition_anchor: None,
            recognition_base_ms: 0,
            recognition_capture_started: None,
        }
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn position(&self) -> Duration {
        Duration::from_millis(self.position_clock.load(Ordering::Relaxed))
    }

    pub fn state(&self) -> AudioPlayerState {
        self.player.state()
    }

    pub fn total_duration(&self) -> Duration {
        self.player.duration().unwrap_or_else(|| {
            self.track
                .as_ref()
                .map(|t| Duration::from_millis(t.duration_ms.max(0) as u64))
                .unwrap_or_default()
        })
    }

    /// 开始播放识别结果，从命中位置（`start_ms`）继续。
    ///
    /// 计时器模式：`anchor` 为锚点（自识别=采集开始时刻，外部源=歌曲真正开始流入时刻），
    /// `base_ms` 为开播基准（自识别=采集开始时主播放器位置，外部源=命中位置 `start_ms`），
    /// 开播节点 = `base_ms + elapsed(锚点→解码就绪的耗时)`。
    pub fn play(
        &mut self,
        outcome: &RecognitionOutcome,
        capture_started: Option<Instant>,
        base_ms: u64,
    ) {
        self.track = Some(outcome.clone());
        self.error = None;
        self.full_buffer_next = true;
        self.recognition_anchor = Some(capture_started.unwrap_or_else(Instant::now));
        self.recognition_base_ms = base_ms;
        self.recognition_capture_started = capture_started;
        let total = self.total_duration();
        let start_ms = outcome.start_ms.clamp(0, total.as_millis() as i64);
        let start = Duration::from_millis(start_ms as u64).min(total);
        self.pending_target = Some(start);
    }

    pub fn toggle_play_pause(&mut self) {
        self.player.toggle_play_pause();
    }

    /// 流式缓冲进度 `(downloaded, total)`（无缓冲数据时为 `None`），与主播放器同源。
    pub fn buffer_progress(&mut self) -> Option<(u64, u64)> {
        self.player.recv_progress()
    }

    /// 按比例跳转（0.0..=1.0），复用流式重启管线。
    pub fn seek_to_ratio(&mut self, ratio: f32) {
        let total = self.total_duration();
        if total.is_zero() {
            return;
        }
        let target = Duration::from_secs_f64((ratio as f64 * total.as_secs_f64()).clamp(0.0, total.as_secs_f64()));
        self.full_buffer_next = false;
        self.recognition_anchor = None;
        self.pending_target = Some(target);
    }

    /// 相对当前位置快退/快进（秒，正数前进、负数后退）。
    pub fn seek_by(&mut self, delta_secs: i64) {
        let total = self.total_duration();
        let current = self.position().as_secs() as i64;
        let target = (current + delta_secs).max(0) as u64;
        let target = Duration::from_secs(target).min(total);
        self.full_buffer_next = false;
        self.recognition_anchor = None;
        self.pending_target = Some(target);
    }

    /// 主循环每帧调用：排空流重启结果 + 发起待开始/待跳转。
    pub async fn tick(&mut self) {
        // 排空一个已完成的重启结果。
        if let Some(rx) = self.seek_rx.take() {
            match rx.try_recv() {
                Ok(Ok(pkg)) => {
                    let still_current = self
                        .track
                        .as_ref()
                        .map(|t| t.song_id.as_str())
                        == Some(pkg.song_id.as_str());
                    if !still_current {
                        return;
                    }
                    // 包装解码器为解码计数时钟，position() 按实际解码位置读取，
                    // 避免流式缓冲停顿期间墙钟超前导致进度/歌词与声音错位。
                    let mut pkg = pkg;
                    let wrapped = PositionSource::new(
                        pkg.decoder,
                        self.position_clock.clone(),
                        pkg.seek_start,
                    );
                    pkg.decoder = Box::new(wrapped);
                    if let Some(ts) = self.recognition_capture_started {
                        let elapsed = ts.elapsed().as_millis() as u64;
                        let main_est = self.recognition_base_ms + elapsed;
                        let seek_ms = pkg.seek_start.as_millis() as u64;
                        eprintln!(
                            "[RECOGNIZE-ATTACH] elapsed_at_attach_ms={} main_est_ms={} seek_start_ms={} residual_ms={}",
                            elapsed,
                            main_est,
                            seek_ms,
                            main_est as i64 - seek_ms as i64,
                        );
                    }
                    if let Err(err) = self.player.attach_streaming_decoder(pkg) {
                        self.error = Some(err.to_string());
                    }
                }
                Ok(Err(err)) => self.error = Some(err),
                Err(TryRecvError::Empty) => self.seek_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {
                    self.error = Some("播放任务中断".to_string());
                }
            }
        }

        // 有待开始/待跳转目标：发一次流式重启。
        let Some(target) = self.pending_target.take() else {
            return;
        };
        if self.seek_rx.is_some() {
            self.pending_target = Some(target);
            return;
        }
        let now = Instant::now();
        if let Some(last) = self.last_seek_at {
            if now.saturating_duration_since(last) < Duration::from_millis(700) {
                self.pending_target = Some(target);
                return;
            }
        }
        self.last_seek_at = Some(now);

        let Some(track) = self.track.clone() else {
            return;
        };
        // 消费初始播放标记：整首缓冲后再从命中位置精确跳转。
        let full_buffer = self.full_buffer_next;
        self.full_buffer_next = false;
        // 采集开始锚点 + 采集起点主位置基准：开播节点 = 基准 + elapsed。
        let anchor = self.recognition_anchor.take();
        let base_ms = self.recognition_base_ms;
        let total = self.total_duration();
        if total.is_zero() {
            return;
        }
        let ratio = (target.as_secs_f32() / total.as_secs_f32()).clamp(0.0, 0.999);

        let mut api = self.api.clone();
        let cookie = self.cookie.clone();
        let proxy_enabled = self.proxy_enabled;
        let proxy_address = self.proxy_address.clone();
        let song_id = track.song_id.clone();
        let quality = self.quality.clone();

        let (tx, rx) = mpsc::channel();
        self.seek_rx = Some(rx);
        tokio::spawn(async move {
            let result = async {
                let result = api
                    .song_stream_url_with_quality(&song_id, &quality)
                    .await
                    .map_err(|e| e.to_string())?;
                let fingerprint = cache_fingerprint_for_url(&result.url);
                // 无损格式无法从文件中间解码，需整包下载后经解码器 seek table 跳跃。
                let lossless = matches!(result.format_type.as_str(), "flac" | "ape" | "wav");
                // 初始播放：整首下载（offset=0）后从命中位置精确跳转，规避
                // mp3 VBR 字节偏移错位；手动 seek 维持原字节偏移快速定位。
                let start_offset = if full_buffer {
                    0u64
                } else if !lossless && result.size > 0 {
                    (result.size as f64 * ratio as f64).round() as u64
                } else {
                    0
                };

                let (stream_http, stream_url) =
                    build_stream_client(&api, proxy_enabled, &proxy_address, &result.url);

                // 弹窗播放器不写缓存：cache_path=None 使用独立临时文件，避免与
                // 主播放器缓存互相干扰。
                let (progress_tx, progress_rx) = watch::channel::<(u64, u64)>((0, 0));
                let download = StreamingDownload::start(
                    &stream_http,
                    &stream_url,
                    None,
                    true,
                    cookie.as_deref(),
                    progress_tx,
                    start_offset,
                )
                .await
                .map_err(|e| e.to_string())?;

                // 初始播放：等整首下载完成再解码，保证解码位置精确等于目标。
                let mut seek_start = target;
                if full_buffer {
                    download
                        .wait_for_completion()
                        .await
                        .map_err(|e| e.to_string())?;
                }
                // 计时器补偿：开播节点 = 采集起点主位置 + 锚点→此刻的耗时。
                if let Some(a) = anchor {
                    seek_start = (Duration::from_millis(base_ms) + a.elapsed()).min(total);
                }
                eprintln!(
                    "[RECOGNIZE-SEEK] format={} full_buffer={} target={:?} elapsed_ms={} seek_start={:?} total={:?}",
                    result.format_type,
                    full_buffer,
                    target,
                    anchor.map(|a| a.elapsed().as_millis()).unwrap_or(0),
                    seek_start,
                    total,
                );
                // 有损（mp3）整首缓冲首次播放走字节偏移快跳：把下载文件 Seek 到
                // 目标字节处解码，避免 symphonia Accurate seek 从开头前向解码
                // 造成的 5-7s 延迟。VBR 字节↔时间映射近似，歌词有小的恒定偏移。
                let use_byte_offset = full_buffer && !lossless && result.size > 0;
                let force_decoder_skip = if use_byte_offset {
                    None
                } else if full_buffer {
                    Some(seek_start)
                } else {
                    lossless.then_some(target)
                };

                let mut reader = download.reader().map_err(|e| e.to_string())?;
                if use_byte_offset {
                    let ratio = (seek_start.as_secs_f32() / total.as_secs_f32()).clamp(0.0, 0.999);
                    let target_byte = (result.size as f64 * ratio as f64).round() as u64;
                    reader
                        .seek(std::io::SeekFrom::Start(target_byte))
                        .map_err(|e| e.to_string())?;
                }

                AudioPlayer::build_streaming_restart(
                    reader,
                    progress_rx,
                    song_id,
                    seek_start,
                    total,
                    force_decoder_skip,
                    fingerprint,
                    Some(download),
                    lossless,
                )
                .await
                .map_err(|e| e.to_string())
            }
            .await;
            let _ = tx.send(result);
        });
    }
}