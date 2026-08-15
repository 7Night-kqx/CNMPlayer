//! 听歌识曲结果弹窗的独立播放器。
//!
//! 与主队列/主播放器完全解耦：自持一个独立的 rodio `AudioPlayer`（独立输出
//! sink），负责播放识别出的歌曲，并支持从命中位置（`start_ms`）继续、播放/
//! 暂停、快退/快进。流式"从指定位置开始播放"复用主播放器同款机制
//! （Range 偏移 / 无损 seektable / `skip_duration` 兜底）。

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use anyhow::Result;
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
        }
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn position(&self) -> Duration {
        self.player.position()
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
    pub fn play(&mut self, outcome: &RecognitionOutcome) {
        self.track = Some(outcome.clone());
        self.error = None;
        let total = self.total_duration();
        let start_ms = outcome.start_ms.clamp(0, total.as_millis() as i64);
        let start = Duration::from_millis(start_ms as u64).min(total);
        self.pending_target = Some(start);
    }

    pub fn toggle_play_pause(&mut self) {
        self.player.toggle_play_pause();
    }

    /// 相对当前位置快退/快进（秒，正数前进、负数后退）。
    pub fn seek_by(&mut self, delta_secs: i64) {
        let total = self.total_duration();
        let current = self.player.position().as_secs() as i64;
        let target = (current + delta_secs).max(0) as u64;
        let target = Duration::from_secs(target).min(total);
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
                let start_offset = if !lossless && result.size > 0 {
                    (result.size as f64 * ratio as f64).round() as u64
                } else {
                    0
                };
                let force_decoder_skip = lossless.then_some(target);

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
                let reader = download.reader().map_err(|e| e.to_string())?;

                AudioPlayer::build_streaming_restart(
                    reader,
                    progress_rx,
                    song_id,
                    target,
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