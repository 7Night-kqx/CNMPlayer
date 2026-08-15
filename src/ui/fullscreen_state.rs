use crate::data::config::{Config, Language};
use crate::app::state::{
    CoverAnim, EqSettings, LyricDisplayMode, LocalFolderKind,
    Overlay, PendingRenameInfo, PlayMode, PlaybackState, PlayerState, RepeatMode, SpectrumData,
};
use crate::audio::smoother::Ema;
use crate::data::playlist::{Playlist, PlaylistItem};
use crate::render::cover_cache::{CoverCache, CoverKey};
use crate::render::cover_renderer::render_cover_ascii_bytes;
use crate::ui::theme::Theme;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Upper bound for the `(cover_hash -> dominant rgb)` cache; entries are
/// cheap to recompute so we just clear once past the cap.
const COVER_DOMINANT_RGB_CACHE_MAX: usize = 256;

struct CoverRenderRequest {
    key: CoverKey,
    bytes: Vec<u8>,
    placeholder: char,
    persist_folder: Option<PathBuf>,
}

struct CoverRenderResult {
    key: CoverKey,
    ascii: String,
}

fn fill_ascii_placeholder(width: u16, height: u16, ch: char) -> String {
    let row = ch.to_string().repeat(width as usize);
    let mut s = String::new();
    for _ in 0..height {
        s.push_str(&row);
        s.push('\n');
    }
    s
}

/// Adapter struct that bridges host App data into the format tmplayer panel renderers expect.
#[allow(dead_code)]
pub struct TmplayerUiState {
    // -- Shared types (same as host) --
    pub config: Config,
    pub theme: Theme,
    pub language: Language,
    pub config_signature: (LyricDisplayMode, crate::data::config::VisualizeMode, crate::data::config::Language, crate::data::config::GraphicsProtocol, bool, u8, crate::data::config::BarNumber, bool, bool, crate::data::config::BarChannels, bool),

    // -- Player state (tmplayer types, populated from host) --
    pub player: PlayerState,

    // -- Playlist (mirrored from SharedQueue) --
    pub playlist: Playlist,
    pub playlist_view: Playlist,
    pub queue: crate::app::SharedQueueHandle,

    // -- Spectrum --
    pub spectrum: SpectrumData,
    pub spectrum_bar_smoother: Ema,
    pub spectrum_render_grid: Vec<Vec<char>>,

    // -- Cover rendering --
    pub cover_cache: RefCell<CoverCache>,
    pub cover_dominant_rgb_cache: RefCell<HashMap<u64, (u8, u8, u8)>>,
    cover_render_tx: Sender<CoverRenderRequest>,
    cover_render_rx: Receiver<CoverRenderResult>,
    cover_render_inflight: RefCell<HashSet<CoverKey>>,

    // -- Kitty/halfblocks protocol cache (avoids per-frame image decode) --
    pub kitty_protocol_cache: Option<(u64, std::sync::Arc<std::sync::Mutex<ratatui_image::protocol::StatefulProtocol>>,)>,
    pub last_host_overlay_sig: Option<(bool, u8, bool, bool, bool, bool, bool, bool, bool, bool)>,

    // -- Cover slide animation --
    pub cover_anim_prev_hash: Option<u64>,
    pub cover_anim_prev_bytes: Option<Arc<Vec<u8>>>,
    pub cover_anim_started: Option<Instant>,
    pub cover_anim_direction: i8, // -1 = slide left (next), +1 = slide right (prev)

    // -- UI overlay / animation state --
    pub overlay: Overlay,
    pub playlist_slide_x: i16,
    pub playlist_slide_target_x: i16,
    pub cover_anim: Option<CoverAnim>,
    pub last_frame: Instant,
    pub toast: Option<(String, Instant)>,

    // -- Playlist UI --
    pub playlist_search: String,
    pub playlist_search_active: bool,
    pub playlist_filter_frozen: bool,
    pub playlist_filter_indices: Vec<usize>,
    pub playlist_full_backup: Option<Playlist>,
    pub playlist_restore_confirm: bool,

    // -- Local album (for playlist panel cover) --
    pub local_view_album_folder: Option<PathBuf>,
    pub local_folder_kind: LocalFolderKind,
    pub local_view_album_index: usize,
    pub local_album_folders: Vec<PathBuf>,
    pub playlist_album_anim: Option<crate::app::state::PlaylistAlbumAnim>,

    // -- Next-up --
    pub next_up_path: Option<PathBuf>,

    // -- Lyrics --
    pub show_comments: bool,
    pub lyric_display_mode: LyricDisplayMode,
    pub lyric_scroll_offset: f32,
    pub comments: Vec<crate::track_detail::CommentItem>,
    pub comments_total: usize,
    pub comments_scroll: usize,
    pub comments_focus: usize,
    pub comment_offset: usize,

    // -- Misc --
    pub vip_audio_unlocked: bool,
    pub eq: EqSettings,
    pub eq_selected: usize,
    last_local_lyrics_path: Option<PathBuf>,
    /// (song_id, cover_hash, host lyrics_generation) of the last cloned track
    /// fields; lets per-frame sync skip redundant title/artist/album/lyrics clones.
    last_track_sig: Option<(String, Option<u64>, u64)>,

    // -- Rename confirm modal --
    pub pending_rename: Option<PendingRenameInfo>,
}

impl TmplayerUiState {
    pub fn new(config: Config, theme: Theme, language: Language, queue: crate::app::SharedQueueHandle) -> Self {
        let lyric_display_mode = config.lyric_display_mode;
        let (cover_render_tx, cover_render_req_rx) = mpsc::channel::<CoverRenderRequest>();
        let (cover_render_res_tx, cover_render_rx) = mpsc::channel::<CoverRenderResult>();

        std::thread::spawn(move || {
            while let Ok(req) = cover_render_req_rx.recv() {
                let ascii = render_cover_ascii_bytes(&req.bytes, req.key.width, req.key.height)
                    .unwrap_or_else(|| fill_ascii_placeholder(req.key.width, req.key.height, req.placeholder));

                if let Some(folder) = req.persist_folder.as_deref() {
                    let _ = crate::data::playlist::write_cover_ascii_cache(
                        folder,
                        req.key.hash,
                        req.key.width,
                        req.key.height,
                        &ascii,
                    );
                }
                let _ = cover_render_res_tx.send(CoverRenderResult {
                    key: req.key,
                    ascii,
                });
            }
        });

        Self {
            config: config.clone(),
            theme,
            language,
            config_signature: (config.lyric_display_mode, config.visualize, config.language, config.graphics_protocol, config.transparent_background, config.lyrics_area_ratio, config.bar_number, config.bars_gap, config.super_smooth_bar, config.bar_channels, config.album_border),
            player: PlayerState::default(),
            playlist: Playlist::default(),
            playlist_view: Playlist::default(),
            queue,
            spectrum: SpectrumData::default(),
            spectrum_bar_smoother: Ema::new(0.35, 64),
            spectrum_render_grid: Vec::new(),
            cover_cache: RefCell::new(CoverCache::new(20)),
            cover_dominant_rgb_cache: RefCell::new(HashMap::new()),
            cover_render_tx,
            cover_render_rx,
            cover_render_inflight: RefCell::new(HashSet::new()),
            kitty_protocol_cache: None,
            last_host_overlay_sig: None,
            cover_anim_prev_hash: None,
            cover_anim_prev_bytes: None,
            cover_anim_started: None,
            cover_anim_direction: 0,
            overlay: Overlay::None,
            playlist_slide_x: 0,
            playlist_slide_target_x: 0,
            cover_anim: None,
            last_frame: Instant::now(),
            toast: None,
            playlist_search: String::new(),
            playlist_search_active: false,
            playlist_filter_frozen: false,
            playlist_filter_indices: Vec::new(),
            playlist_full_backup: None,
            playlist_restore_confirm: false,
            local_view_album_folder: None,
            local_folder_kind: LocalFolderKind::Plain,
            local_view_album_index: 0,
            local_album_folders: Vec::new(),
            playlist_album_anim: None,
            next_up_path: None,
            show_comments: false,
            lyric_display_mode,
            lyric_scroll_offset: 0.0,
            comments: Vec::new(),
            comments_total: 0,
            comments_scroll: 0,
            comments_focus: 0,
            comment_offset: 0,
            vip_audio_unlocked: false,
            eq: EqSettings::default(),
            eq_selected: 0,
            last_local_lyrics_path: None,
            last_track_sig: None,
            pending_rename: None,
        }
    }

    /// Signature that decides whether the host's track content must be re-synced.
    /// Single source of truth for both the per-frame snapshot gating (host side)
    /// and `sync_from_parts_minimal`. Fast path: same Arc allocation (per-frame
    /// clone) reuses the stored cover hash without re-hashing the bytes.
    pub fn track_sync_signature(
        &self,
        track: &crate::app::PlaybackTrack,
        lyrics_generation: u64,
    ) -> (String, Option<u64>, u64) {
        let new_cover_hash = match (&self.player.track.cover, &track.cover) {
            (Some(a), Some(b)) if Arc::ptr_eq(a, b) => self.player.track.cover_hash,
            _ => track.cover.as_ref().map(|bytes| {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                bytes.as_slice().hash(&mut h);
                h.finish()
            }),
        };
        (track.song_id.clone(), new_cover_hash, lyrics_generation)
    }

    /// Whether the host must hand over a full track clone for this frame.
    pub fn needs_track_reclone(
        &self,
        track: &crate::app::PlaybackTrack,
        lyrics_generation: u64,
    ) -> bool {
        self.last_track_sig.as_ref() != Some(&self.track_sync_signature(track, lyrics_generation))
    }

    /// Minimal per-frame sync: only player state + cover change detection.
    /// Heavy work (config, volume, toast, spectrum) is done in tick_fullscreen_state.
    pub fn sync_from_parts_minimal(
        &mut self,
        snapshot: &crate::app::FullscreenPlaybackSnapshot,
    ) {
        let now = Instant::now();
        self.last_frame = now;

        // Drain cover render results (background thread may produce new results)
        if !self.cover_render_inflight.borrow().is_empty() {
            loop {
                match self.cover_render_rx.try_recv() {
                    Ok(msg) => {
                        self.cover_render_inflight.borrow_mut().remove(&msg.key);
                        self.cover_cache.borrow_mut().put(msg.key, msg.ascii);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => break,
                }
            }
        }

        // Expire cover animation
        if let Some(anim) = &self.cover_anim {
            if now.duration_since(anim.started_at) >= anim.duration {
                self.cover_anim = None;
            }
        }

        // Sync player state from host (position changes every frame)
        if let Some(track) = snapshot.now_playing.as_ref() {
            self.player.mode = if track.is_local {
                PlayMode::LocalPlayback
            } else {
                PlayMode::Idle
            };
            self.player.playback = match snapshot.state {
                crate::app::PlaybackRuntimeState::Playing => PlaybackState::Playing,
                crate::app::PlaybackRuntimeState::Paused => PlaybackState::Paused,
                crate::app::PlaybackRuntimeState::Stopped => PlaybackState::Stopped,
            };
            self.player.position = snapshot.position;
            self.player.repeat_mode = match snapshot.repeat_mode {
                crate::app::PlaybackRepeatMode::Sequence => RepeatMode::Sequence,
                crate::app::PlaybackRepeatMode::Shuffle => RepeatMode::Shuffle,
                crate::app::PlaybackRepeatMode::LoopAll => RepeatMode::LoopAll,
                crate::app::PlaybackRepeatMode::LoopOne => RepeatMode::LoopOne,
            };
            self.player.liked = snapshot.now_playing_liked;
            self.player.in_cloud = snapshot.now_playing_in_cloud;

            // Fix 4+5: Cover changed detection + non-cover content gating.
            // Single signature decision shared with the host's snapshot builder.
            let sig = self.track_sync_signature(track, snapshot.lyrics_generation);
            let cover_changed = self.player.track.cover_hash != sig.1;
            if cover_changed {
                // Detect direction for slide animation
                if self.player.track.cover_hash.is_some() && sig.1.is_some() {
                    if self.cover_anim_started.is_none() {
                        self.cover_anim_started = Some(now);
                        self.cover_anim_direction = -1;
                    }
                }
                self.cover_anim_prev_hash = self.player.track.cover_hash;
                self.cover_anim_prev_bytes = self.player.track.cover.clone();

                // Now clone the new cover data
                self.player.track.title = track.title.clone();
                self.player.track.artist = track.artist.clone();
                self.player.track.album = track.album.clone();
                self.player.track.duration = Duration::from_millis(track.duration_ms.max(0) as u64);
                self.player.track.cover = track.cover.clone();
                self.player.track.cover_hash = sig.1;
                self.player.track.lyrics = track.lyrics.clone();

                // Update dominant color cache
                if let (Some(bytes), Some(hash)) = (self.player.track.cover.as_ref(), sig.1) {
                    if !self.cover_dominant_rgb_cache.borrow().contains_key(&hash) {
                        if let Some(rgb) = crate::render::dominant_color::dominant_rgb_from_image_bytes(bytes) {
                            self.cover_dominant_rgb_cache.borrow_mut().insert(hash, rgb);
                        }
                    }
                }
                if self.cover_dominant_rgb_cache.borrow().len() > COVER_DOMINANT_RGB_CACHE_MAX {
                    self.cover_dominant_rgb_cache.borrow_mut().clear();
                }
                self.last_track_sig = Some(sig);
            } else {
                // Cover didn't change - only update non-cover fields if content changed.
                let sig_changed = self.last_track_sig.as_ref() != Some(&sig);
                if sig_changed {
                    self.player.track.title = track.title.clone();
                    self.player.track.artist = track.artist.clone();
                    self.player.track.album = track.album.clone();
                    self.player.track.duration = Duration::from_millis(track.duration_ms.max(0) as u64);
                    self.player.track.lyrics = track.lyrics.clone();
                    self.last_track_sig = Some(sig);
                }
                // Keep the cover Arc aligned with the snapshot so the ptr_eq fast
                // path in `track_sync_signature` hits even when the host re-created
                // an identical Arc; otherwise every frame re-hashes the bytes.
                self.player.track.cover = track.cover.clone();
            }

            // Populate local_lyrics from local file when path changes
            if track.is_local {
                let path_changed = self.last_local_lyrics_path != track.file_path;
                if path_changed {
                    self.last_local_lyrics_path = track.file_path.clone();
                    self.player.track.local_lyrics = track.file_path.as_ref().and_then(|p| {
                        crate::data::metadata::read_metadata(p).ok().and_then(|m| {
                            m.local_lyrics.or(m.lyrics)
                        })
                    });
                }
            } else {
                self.last_local_lyrics_path = None;
            }

            // Expire cover animation after 220ms
            if let Some(started) = self.cover_anim_started {
                if now.duration_since(started) >= Duration::from_millis(220) {
                    self.cover_anim_started = None;
                    self.cover_anim_prev_bytes = None;
                }
            }
        } else {
            self.player.playback = PlaybackState::Stopped;
            self.player.position = Duration::ZERO;
        }

        // Fix 6+7: Sync playlist + next_up in one lock
        self.sync_playlist_and_next_up();

        // Sync lyric display mode from config
        self.lyric_display_mode = self.config.lyric_display_mode;

        // Tick playlist slide animation
        self.tick_playlist_slide(0);
    }

    fn sync_playlist_and_next_up(&mut self) {
        let queue = self.queue_lock();
        let new_len = queue.tracks.len();
        let new_index = queue.index;
        let new_next_up = queue.next_up_song_id.clone();

        // Fix 6: Only rebuild if queue actually changed
        let queue_changed = self.playlist.items.len() != new_len
            || self.playlist.current != new_index;

        if queue_changed {
            let items: Vec<PlaylistItem> = queue.tracks.iter().map(|t| {
                let path = t.file_path.clone().unwrap_or_else(|| {
                    PathBuf::from(format!("ncm://{}", t.song_id))
                });
                PlaylistItem {
                    path,
                    title: t.title.clone(),
                    artist: t.artist.clone(),
                }
            }).collect();
            drop(queue);

            self.playlist.items = items;
            self.playlist.current = new_index;
            self.playlist.selected = new_index.unwrap_or(0).min(self.playlist.items.len().saturating_sub(1));
            self.playlist_view = self.playlist.clone();
        } else {
            drop(queue);
        }

        // Fix 7: Resolve next_up_path from the same queue snapshot
        if let Some(song_id) = &new_next_up {
            let next_path = {
                let queue = self.queue_lock();
                queue.tracks.iter()
                    .find(|t| &t.song_id == song_id)
                    .map(|t| t.file_path.clone().unwrap_or_else(|| {
                        PathBuf::from(format!("ncm://{}", t.song_id))
                    }))
            };
            self.next_up_path = next_path;
        } else {
            self.next_up_path = None;
        }
    }

    /// Tick playlist slide animation (called each frame before rendering).
    pub fn tick_playlist_slide(&mut self, panel_width: u16) {
        if self.playlist_slide_x == self.playlist_slide_target_x {
            return;
        }
        let target = self.playlist_slide_target_x;
        let diff = target - self.playlist_slide_x;
        let step = 8i16;
        if diff.abs() <= step {
            self.playlist_slide_x = target;
        } else {
            self.playlist_slide_x += diff.signum() * step;
        }
        let _ = panel_width;
    }

    /// Apply search filter to the playlist view.
    pub fn apply_playlist_filter(&mut self) {
        let query = self.playlist_search.trim().to_lowercase();
        if query.is_empty() {
            self.restore_playlist_filter();
            return;
        }
        if !self.playlist_filter_frozen {
            self.playlist_full_backup = Some(self.playlist.clone());
            self.playlist_filter_frozen = true;
        }
        self.playlist_filter_indices.clear();
        for (i, item) in self.playlist.items.iter().enumerate() {
            let matches = item.title.to_lowercase().contains(&query)
                || item.artist.to_lowercase().contains(&query);
            if matches {
                self.playlist_filter_indices.push(i);
            }
        }
        self.playlist_view.items.clear();
        for &idx in &self.playlist_filter_indices {
            if let Some(item) = self.playlist.items.get(idx) {
                self.playlist_view.items.push(item.clone());
            }
        }
        self.playlist_view.current = self.playlist.current;
        self.playlist_view.selected = 0;
    }

    /// Restore the full playlist (clear filter).
    pub fn restore_playlist_filter(&mut self) {
        if let Some(backup) = self.playlist_full_backup.take() {
            self.playlist = backup;
        }
        self.playlist_filter_frozen = false;
        self.playlist_filter_indices.clear();
        self.playlist_view = self.playlist.clone();
        self.playlist_restore_confirm = false;
    }

    /// Sync playlist from shared queue.
    // -- Methods called by tmplayer panel renderers --

    pub fn peek_cover_dominant_rgb(&self, hash: u64) -> Option<(u8, u8, u8)> {
        self.cover_dominant_rgb_cache.borrow().get(&hash).copied()
    }

    pub fn queue_cover_ascii_render(
        &self,
        key: CoverKey,
        bytes: &[u8],
        placeholder: char,
        persist_folder: Option<PathBuf>,
    ) {
        if self.cover_cache.borrow().contains(key) {
            return;
        }
        if self.cover_render_inflight.borrow().contains(&key) {
            return;
        }
        self.cover_render_inflight.borrow_mut().insert(key);
        let _ = self.cover_render_tx.send(CoverRenderRequest {
            key,
            bytes: bytes.to_vec(),
            placeholder,
            persist_folder,
        });
    }

    pub fn queue_lock(&self) -> std::sync::MutexGuard<'_, crate::app::SharedQueue> {
        self.queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }
}
