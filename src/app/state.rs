use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayMode {
    Idle,
    LocalPlayback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState {
    Playing,
    Paused,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LyricDisplayMode {
    Local,
    Original,
    Trans,
    Roma,
}

impl Default for LyricDisplayMode {
    fn default() -> Self {
        LyricDisplayMode::Local
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatMode {
    Sequence,
    Shuffle,
    LoopAll,
    LoopOne,
}

impl RepeatMode {
    pub fn symbol(self) -> &'static str {
        match self {
            // 需求：使用 Nerd Font 图标
            // 顺序播放 ，随机播放 ，列表循环 ，单曲循环 
            RepeatMode::Sequence => "",
            RepeatMode::Shuffle => "",
            RepeatMode::LoopAll => "",
            RepeatMode::LoopOne => "",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct EqSettings {
    pub bands_db: [f32; EQ_BANDS],
}

pub const EQ_BANDS: usize = 10;
pub const EQ_FREQS_HZ: [f32; EQ_BANDS] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

impl Default for EqSettings {
    fn default() -> Self {
        Self {
            bands_db: [0.0; EQ_BANDS],
        }
    }
}

impl EqSettings {
    pub fn clamp(self) -> Self {
        let mut out = self;
        for v in &mut out.bands_db {
            *v = v.clamp(-12.0, 12.0);
        }
        out
    }
}

mod duration_serde {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::time::Duration;

    pub fn serialize<S: Serializer>(d: &Duration, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u64(d.as_millis() as u64)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        let millis = u64::deserialize(d)?;
        Ok(Duration::from_millis(millis))
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LyricLine {
    pub start_ms: u64,
    pub text: String,
    #[serde(default)]
    pub trans: Option<String>,
    #[serde(default)]
    pub roma: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TrackMetadata {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub date: Option<i32>,
    pub track_number: Option<i32>,
    #[serde(with = "duration_serde")]
    pub duration: Duration,
    pub cover: Option<Arc<Vec<u8>>>,
    pub cover_hash: Option<u64>,
    pub cover_folder: Option<PathBuf>,
    pub lyrics: Option<Vec<LyricLine>>,
    #[serde(default)]
    pub local_lyrics: Option<Vec<LyricLine>>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct CoverSnapshot {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover: Option<Arc<Vec<u8>>>,
    pub cover_hash: Option<u64>,
    pub cover_folder: Option<PathBuf>,
}

impl From<&TrackMetadata> for CoverSnapshot {
    fn from(t: &TrackMetadata) -> Self {
        Self {
            title: t.title.clone(),
            artist: t.artist.clone(),
            album: t.album.clone(),
            cover: t.cover.clone(),
            cover_hash: t.cover_hash,
            cover_folder: t.cover_folder.clone(),
        }
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct CoverAnim {
    pub from: CoverSnapshot,
    pub to: CoverSnapshot,
    // -1 => slide left (next), +1 => slide right (prev)
    pub dir: i8,
    pub started_at: Instant,
    pub duration: Duration,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct PlaylistAlbumAnim {
    pub from_cover: Option<Vec<u8>>,
    pub from_hash: Option<u64>,
    pub from_folder: Option<PathBuf>,
    pub to_cover: Option<Vec<u8>>,
    pub to_hash: Option<u64>,
    pub to_folder: Option<PathBuf>,
    // -1 => slide left (next), +1 => slide right (prev)
    pub dir: i8,
    pub started_at: Instant,
    pub duration: Duration,
}

impl Default for TrackMetadata {
    fn default() -> Self {
        Self {
            title: "Unknown".to_string(),
            artist: "Unknown".to_string(),
            album: "Unknown".to_string(),
            date: None,
            track_number: None,
            duration: Duration::from_secs(0),
            cover: None,
            cover_hash: None,
            cover_folder: None,
            lyrics: None,
            local_lyrics: None,
        }
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct SpectrumData {
    pub bars: Vec<f32>,
    pub bars_left: Vec<f32>,
    pub bars_right: Vec<f32>,
    pub stereo_left: [f32; 64],
    pub stereo_right: [f32; 64],

    // Oscilloscope synthesis state (kept across frames for stability).
    pub osc_phase_left: [f32; 64],
    pub osc_phase_right: [f32; 64],
}

impl Default for SpectrumData {
    fn default() -> Self {
        Self {
            bars: vec![0.0; 64],
            bars_left: vec![0.0; 64],
            bars_right: vec![0.0; 64],
            stereo_left: [0.0; 64],
            stereo_right: [0.0; 64],
            osc_phase_left: [0.0; 64],
            osc_phase_right: [0.0; 64],
        }
    }
}

#[derive(Debug)]
pub struct PlayerState {
    pub mode: PlayMode,
    pub playback: PlaybackState,
    pub position: Duration,
    pub volume: f32,
    pub repeat_mode: RepeatMode,
    pub liked: bool,
    pub in_cloud: bool,
    pub track: TrackMetadata,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            mode: PlayMode::Idle,
            playback: PlaybackState::Stopped,
            position: Duration::from_secs(0),
            volume: 0.0,
            repeat_mode: RepeatMode::Sequence,
            liked: false,
            in_cloud: false,
            track: TrackMetadata::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    None,
    Playlist,
    FolderInput,
    SettingsModal,
    BarSettingsModal,
    LocalAudioSettingsModal,
    AboutModal,
    AcoustIdModal,
    HelpModal,
    EqModal,
    SaveConfirm,
    RenameConfirm,
    SourceSelect,
    Fetching,
    TrackDetail,
    CloudMatch,
    DownloadConfirm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalFolderKind {
    Plain,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SaveSelections {
    pub title: bool,
    pub artist: bool,
    pub album: bool,
    pub date: bool,
    pub lyrics: bool,
    pub cover: bool,
    pub include_trans: bool,
    #[serde(default = "default_save_song_id")]
    pub song_id: bool,
    #[serde(default = "default_save_netease_mark")]
    pub netease_mark: bool,
}

fn default_save_song_id() -> bool {
    true
}

fn default_save_netease_mark() -> bool {
    true
}

impl Default for SaveSelections {
    fn default() -> Self {
        Self {
            title: true,
            artist: true,
            album: true,
            date: true,
            lyrics: true,
            cover: true,
            include_trans: false,
            song_id: true,
            netease_mark: true,
        }
    }
}

impl SaveSelections {
    pub fn any(&self) -> bool {
        self.title
            || self.artist
            || self.album
            || self.date
            || self.lyrics
            || self.cover
            || self.include_trans
            || self.song_id
            || self.netease_mark
    }
}

#[derive(Debug, Clone)]
pub struct PendingSaveInfo {
    pub path: PathBuf,
    pub file_title: String,
    pub file_artist: String,
    pub file_album: String,
    pub file_date: Option<i32>,
    pub file_has_cover: bool,
    pub file_has_lyrics: bool,
    pub file_has_trans: bool,
    pub file_has_netease: bool,
    pub file_cover: Option<Arc<Vec<u8>>>,
    pub file_song_id: Option<String>,
    pub matched_title: String,
    pub matched_artist: String,
    pub matched_album: String,
    pub matched_date: Option<i32>,
    pub matched_cover: Option<Arc<Vec<u8>>>,
    pub matched_lyrics: Option<Vec<LyricLine>>,
    pub matched_song_id: Option<String>,
    pub selections: SaveSelections,
    pub focus: usize,
}

#[derive(Debug, Clone)]
pub struct PendingRenameInfo {
    pub path: PathBuf,
    pub extension: String,
    pub title: String,
    pub artist: String,
    pub track_number: Option<i32>,
    pub selected_row: usize,
    pub custom_text: String,
    pub composers: Vec<String>,
    pub composer_separator: String,
}

impl PendingRenameInfo {
    fn effective_separator(&self) -> String {
        if self.composer_separator.is_empty() {
            ",".to_string()
        } else {
            self.composer_separator.clone()
        }
    }

    pub fn composer_display(&self) -> String {
        if self.composers.is_empty() {
            return String::new();
        }
        self.composers.join(&self.effective_separator())
    }

    /// Artist field with multi-artist values re-joined by the configured
    /// separator (e.g. "A / B / C" -> "A,B,C" when separator is ",").
    pub fn artist_display(&self) -> String {
        if self.artist.is_empty() {
            return String::new();
        }
        let parts = crate::data::metadata::split_multi_value(&self.artist);
        if parts.is_empty() {
            return self.artist.clone();
        }
        if parts.len() == 1 && parts[0] == self.artist {
            return self.artist.clone();
        }
        parts.join(&self.effective_separator())
    }

    pub fn compute_preview(&self) -> String {
        let scheme = self.selected_row.min(3);
        let composer = self.composer_display();
        let artist = self.artist_display();
        let name = match scheme {
            0 => format!("{} - {}", artist, self.title),
            1 => format!("{} - {}", self.title, artist),
            2 => self.title.clone(),
            _ => {
                let mut s = self.custom_text.clone();
                s = s.replace("{title}", &self.title);
                s = s.replace("{artist}", &artist);
                s = s.replace("{艺术家}", &artist);
                s = s.replace("{composer}", &composer);
                s = s.replace("{作曲}", &composer);
                if let Some(tn) = self.track_number {
                    s = s.replace("{track}", &tn.to_string());
                } else {
                    s = s.replace("{track}", "");
                }
                s
            }
        };
        let name: String = name.chars()
            .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
            .collect();
        let name = name.trim().to_string();
        if name.is_empty() { "_".to_string() } else { name }
    }

    pub fn new_filename(&self) -> String {
        format!("{}.{}", self.compute_preview(), self.extension)
    }

    pub fn current_filename(&self) -> String {
        self.path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string()
    }
}

pub fn override_entry_path(dir: &std::path::Path, path: &std::path::Path) -> std::path::PathBuf {
    dir.join(override_entry_filename(path))
}

pub fn override_entry_filename(path: &std::path::Path) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    format!("{:016x}.json", hasher.finish())
}

pub fn write_override_entry(dir: &std::path::Path, path: &std::path::Path, meta: &TrackMetadata) -> bool {
    let _ = std::fs::create_dir_all(dir);
    let mut stripped = meta.clone();
    stripped.cover = None;
    stripped.cover_hash = None;
    let json = match serde_json::to_string(&(path.to_path_buf(), stripped)) {
        Ok(j) => j,
        Err(_) => return false,
    };
    std::fs::write(override_entry_path(dir, path), json).is_ok()
}

pub fn strip_override_covers(dir: &std::path::Path) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut stripped = 0usize;
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok((key, meta)) =
            serde_json::from_str::<(std::path::PathBuf, TrackMetadata)>(&raw)
        else {
            continue;
        };
        if meta.cover.is_some() && write_override_entry(dir, &key, &meta) {
            stripped += 1;
        }
    }
    stripped
}

pub fn migrate_legacy_overrides_file(
    old_file: &std::path::Path,
    dir: &std::path::Path,
) -> usize {
    if !old_file.is_file() {
        return 0;
    }
    let Ok(raw) = std::fs::read_to_string(old_file) else {
        return 0;
    };
    let Ok(list) = serde_json::from_str::<Vec<(std::path::PathBuf, TrackMetadata)>>(&raw) else {
        return 0;
    };
    let mut written = 0usize;
    for (path, meta) in &list {
        if write_override_entry(dir, path, meta) {
            written += 1;
        }
    }
    if written == list.len() {
        let _ = std::fs::remove_file(old_file);
    }
    written
}