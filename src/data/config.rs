use crate::data::assets;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

const DEFAULT_EQ_BANDS_DB: [f32; crate::app::state::EQ_BANDS] =
    [0.0; crate::app::state::EQ_BANDS];
const LEGACY_STARTUP_FOLDER_KEY: &str = concat!("default", "_opening", "_folder");
const LEGACY_STARTUP_FOLDER_KEY_KEBAB: &str = concat!("default", "-opening", "-folder");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum GraphicsProtocol {
    Off,
    #[default]
    Halfblocks,
    Sixel,
    #[serde(alias = "auto")]
    #[serde(alias = "kitty")]
    Kitty,
    Iterm2,
}

impl GraphicsProtocol {
    const ALL: [Self; 5] = [
        Self::Off,
        Self::Halfblocks,
        Self::Sixel,
        Self::Kitty,
        Self::Iterm2,
    ];

    pub fn to_ratatui_protocol(self) -> Option<ratatui_image::picker::ProtocolType> {
        match self {
            GraphicsProtocol::Off => None,
            GraphicsProtocol::Halfblocks => Some(ratatui_image::picker::ProtocolType::Halfblocks),
            GraphicsProtocol::Sixel => Some(ratatui_image::picker::ProtocolType::Sixel),
            GraphicsProtocol::Kitty => Some(ratatui_image::picker::ProtocolType::Kitty),
            GraphicsProtocol::Iterm2 => Some(ratatui_image::picker::ProtocolType::Iterm2),
        }
    }

    pub fn cycle(self, delta: i32) -> Self {
        if delta == 0 {
            return self;
        }

        let current = match self {
            GraphicsProtocol::Off => 0,
            GraphicsProtocol::Halfblocks => 1,
            GraphicsProtocol::Sixel => 2,
            GraphicsProtocol::Kitty => 3,
            GraphicsProtocol::Iterm2 => 4,
        };
        let next = (current as i32 + delta).rem_euclid(Self::ALL.len() as i32) as usize;
        Self::ALL[next]
    }

    pub fn display_name(self) -> &'static str {
        match self {
            GraphicsProtocol::Off => "off",
            GraphicsProtocol::Halfblocks => "Halfblocks",
            GraphicsProtocol::Sixel => "Sixel",
            GraphicsProtocol::Kitty => "Kitty",
            GraphicsProtocol::Iterm2 => "iTerm2",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum HomeRecommendScheme {
    #[default]
    Fixed,
    Personalized,
    HighQuality,
    Toplist,
}

impl HomeRecommendScheme {
    const ALL: [Self; 4] = [
        Self::Fixed,
        Self::Personalized,
        Self::HighQuality,
        Self::Toplist,
    ];

    pub fn cycle(self, delta: i32) -> Self {
        if delta == 0 {
            return self;
        }

        let current = Self::ALL
            .iter()
            .position(|scheme| *scheme == self)
            .unwrap_or(0) as i32;
        let next = (current + delta).rem_euclid(Self::ALL.len() as i32) as usize;
        Self::ALL[next]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ListSortMode {
    #[default]
    Default,
    Title,
    Artist,
    Album,
    Duration,
    Added,
    Modified,
    Liked,
    Cloud,
    Downloaded,
    Bitrate,
}

impl ListSortMode {
    pub fn label(&self, lang: &Language) -> &'static str {
        match (self, lang) {
            (Self::Default, Language::Zh) => "默认",
            (Self::Default, Language::En) => "Default",
            (Self::Title, Language::Zh) => "标题",
            (Self::Title, Language::En) => "Title",
            (Self::Artist, Language::Zh) => "歌手",
            (Self::Artist, Language::En) => "Artist",
            (Self::Album, Language::Zh) => "专辑",
            (Self::Album, Language::En) => "Album",
            (Self::Duration, Language::Zh) => "时长",
            (Self::Duration, Language::En) => "Duration",
            (Self::Added, Language::Zh) => "添加时间",
            (Self::Added, Language::En) => "Added",
            (Self::Modified, Language::Zh) => "修改时间",
            (Self::Modified, Language::En) => "Modified",
            (Self::Liked, Language::Zh) => "喜爱",
            (Self::Liked, Language::En) => "Liked",
            (Self::Cloud, Language::Zh) => "云盘",
            (Self::Cloud, Language::En) => "Cloud",
            (Self::Downloaded, Language::Zh) => "已下载",
            (Self::Downloaded, Language::En) => "Downloaded",
            (Self::Bitrate, Language::Zh) => "码率",
            (Self::Bitrate, Language::En) => "Bitrate",
        }
    }

    pub fn display(&self, lang: &Language, direction: ListSortDirection) -> String {
        if *self == Self::Default {
            self.label(lang).to_string()
        } else {
            format!("{}{}", self.label(lang), direction.arrow())
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ListSortDirection {
    #[default]
    Ascending,
    Descending,
}

impl ListSortDirection {
    pub fn arrow(&self) -> &'static str {
        match self {
            Self::Ascending => "↑",
            Self::Descending => "↓",
        }
    }

    }

fn next_in_cycle(
    mode: ListSortMode,
    direction: ListSortDirection,
    cycle: &[(ListSortMode, ListSortDirection)],
) -> (ListSortMode, ListSortDirection) {
    if mode == ListSortMode::Default {
        return cycle[0];
    }
    let pos = cycle
        .iter()
        .position(|&(m, d)| m == mode && d == direction)
        .unwrap_or(0);
    if pos + 1 == cycle.len() {
        (ListSortMode::Default, ListSortDirection::Ascending)
    } else {
        cycle[pos + 1]
    }
}

const BASE_SORT_CYCLE: &[(ListSortMode, ListSortDirection)] = &[
    (ListSortMode::Title, ListSortDirection::Ascending),
    (ListSortMode::Title, ListSortDirection::Descending),
    (ListSortMode::Artist, ListSortDirection::Ascending),
    (ListSortMode::Artist, ListSortDirection::Descending),
    (ListSortMode::Album, ListSortDirection::Ascending),
    (ListSortMode::Album, ListSortDirection::Descending),
    (ListSortMode::Duration, ListSortDirection::Ascending),
    (ListSortMode::Duration, ListSortDirection::Descending),
    (ListSortMode::Liked, ListSortDirection::Ascending),
    (ListSortMode::Liked, ListSortDirection::Descending),
    (ListSortMode::Cloud, ListSortDirection::Ascending),
    (ListSortMode::Cloud, ListSortDirection::Descending),
    (ListSortMode::Downloaded, ListSortDirection::Ascending),
    (ListSortMode::Downloaded, ListSortDirection::Descending),
];

pub fn next_playlist_sort(
    mode: ListSortMode,
    direction: ListSortDirection,
) -> (ListSortMode, ListSortDirection) {
    next_in_cycle(mode, direction, BASE_SORT_CYCLE)
}

pub fn next_local_sort(
    mode: ListSortMode,
    direction: ListSortDirection,
) -> (ListSortMode, ListSortDirection) {
    const CYCLE: &[(ListSortMode, ListSortDirection)] = &[
        (ListSortMode::Title, ListSortDirection::Ascending),
        (ListSortMode::Title, ListSortDirection::Descending),
        (ListSortMode::Artist, ListSortDirection::Ascending),
        (ListSortMode::Artist, ListSortDirection::Descending),
        (ListSortMode::Album, ListSortDirection::Ascending),
        (ListSortMode::Album, ListSortDirection::Descending),
        (ListSortMode::Duration, ListSortDirection::Ascending),
        (ListSortMode::Duration, ListSortDirection::Descending),
        (ListSortMode::Added, ListSortDirection::Ascending),
        (ListSortMode::Added, ListSortDirection::Descending),
        (ListSortMode::Modified, ListSortDirection::Ascending),
        (ListSortMode::Modified, ListSortDirection::Descending),
        (ListSortMode::Liked, ListSortDirection::Ascending),
        (ListSortMode::Liked, ListSortDirection::Descending),
        (ListSortMode::Cloud, ListSortDirection::Ascending),
        (ListSortMode::Cloud, ListSortDirection::Descending),
        (ListSortMode::Bitrate, ListSortDirection::Ascending),
        (ListSortMode::Bitrate, ListSortDirection::Descending),
    ];
    next_in_cycle(mode, direction, CYCLE)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarListenMode {
    #[default]
    Today,
    Week,
    Month,
    Year,
}

impl SidebarListenMode {
    const ALL: [Self; 4] = [Self::Today, Self::Week, Self::Month, Self::Year];

    pub fn cycle(self, delta: i32) -> Self {
        if delta == 0 {
            return self;
        }
        let current = Self::ALL
            .iter()
            .position(|m| *m == self)
            .unwrap_or(0) as i32;
        let next = (current + delta).rem_euclid(Self::ALL.len() as i32) as usize;
        Self::ALL[next]
    }

    pub fn label(&self, lang: &Language) -> &'static str {
        match (self, lang) {
            (Self::Today, Language::Zh) => "今日",
            (Self::Today, Language::En) => "Today",
            (Self::Week, Language::Zh) => "本周",
            (Self::Week, Language::En) => "This Week",
            (Self::Month, Language::Zh) => "本月",
            (Self::Month, Language::En) => "This Month",
            (Self::Year, Language::Zh) => "本年",
            (Self::Year, Language::En) => "This Year",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WriteMetadataMode {
    Off,
    #[default]
    Auto,
    Manual,
}

impl WriteMetadataMode {
    const ALL: [Self; 3] = [Self::Off, Self::Auto, Self::Manual];

    pub fn cycle(self, delta: i32) -> Self {
        if delta == 0 {
            return self;
        }
        let current = Self::ALL
            .iter()
            .position(|m| *m == self)
            .unwrap_or(1) as i32;
        let next = (current + delta).rem_euclid(Self::ALL.len() as i32) as usize;
        Self::ALL[next]
    }

    pub fn label(&self, lang: &Language) -> &'static str {
        match (self, lang) {
            (Self::Off, Language::Zh) => "关",
            (Self::Off, Language::En) => "Off",
            (Self::Auto, Language::Zh) => "自动",
            (Self::Auto, Language::En) => "Auto",
            (Self::Manual, Language::Zh) => "手动",
            (Self::Manual, Language::En) => "Manual",
        }
    }
}

/// What to do after pressing G on an online song: download, upload to cloud
/// disk, or both. Persisted so the choice is remembered across sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DownloadAction {
    #[default]
    DownloadOnly,
    UploadOnly,
    DownloadAndUpload,
}

impl DownloadAction {
    const ALL: [Self; 3] = [Self::DownloadOnly, Self::UploadOnly, Self::DownloadAndUpload];

    pub fn cycle(self, delta: i32) -> Self {
        if delta == 0 {
            return self;
        }
        let current = Self::ALL
            .iter()
            .position(|m| *m == self)
            .unwrap_or(0) as i32;
        let next = (current + delta).rem_euclid(Self::ALL.len() as i32) as usize;
        Self::ALL[next]
    }

    pub fn label(&self, lang: &Language) -> &'static str {
        match (self, lang) {
            (Self::DownloadOnly, Language::Zh) => "仅下载",
            (Self::DownloadOnly, Language::En) => "Download Only",
            (Self::UploadOnly, Language::Zh) => "仅上传",
            (Self::UploadOnly, Language::En) => "Upload Only",
            (Self::DownloadAndUpload, Language::Zh) => "下载并上传",
            (Self::DownloadAndUpload, Language::En) => "Download & Upload",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub theme: String,
    pub ui_fps: u32,
    pub spectrum_hz: u32,
    pub mpris_poll_ms: u64,

    #[serde(default = "default_visualize")]
    pub visualize: VisualizeMode,

    #[serde(default = "default_eq_bands_db")]
    pub eq_bands_db: [f32; crate::app::state::EQ_BANDS],

    #[serde(default = "default_app_volume")]
    pub app_volume: f32,

    #[serde(default)]
    pub transparent_background: bool,

    #[serde(default = "default_album_border")]
    pub album_border: bool,

    #[serde(default)]
    pub graphics_protocol: GraphicsProtocol,

    #[serde(default = "default_kitty_cover_scale_percent")]
    pub kitty_cover_scale_percent: u8,

    #[serde(default)]
    pub super_smooth_bar: bool,

    #[serde(default = "default_lyrics_area_ratio")]
    pub lyrics_area_ratio: u8,

    #[serde(default)]
    pub lyric_display_mode: crate::app::state::LyricDisplayMode,

    #[serde(default)]
    pub save_selections: crate::app::state::SaveSelections,

    #[serde(default)]
    pub bars_gap: bool,

    #[serde(default = "default_bar_number")]
    pub bar_number: BarNumber,

    #[serde(default = "default_bar_channels")]
    pub bar_channels: BarChannels,

    #[serde(default)]
    pub bar_channel_reverse: bool,

    #[serde(default)]
    pub lyrics_cover_fetch: bool,

    #[serde(default)]
    pub lyrics_cover_download: bool,

    #[serde(default)]
    pub audio_fingerprint: bool,

    #[serde(default, alias = "playlist_title_format")]
    pub list_title_format: ListTitleFormat,

    #[serde(default)]
    pub acoustid_api_key: String,

    #[serde(default)]
    pub resume_last_position: bool,

    #[serde(default)]
    pub default_opening_title: String,

    #[serde(default = "default_language")]
    pub language: Language,

    #[serde(default = "default_audio_quality")]
    pub audio_quality: AudioQuality,

    #[serde(default = "default_audio_quality")]
    pub download_quality: AudioQuality,

    #[serde(default)]
    pub playback_memory: bool,

    #[serde(default = "default_page_lyrics")]
    pub page_lyrics: bool,

    #[serde(default = "default_show_hints")]
    pub show_hints: bool,

    #[serde(default)]
    pub home_more_recommend: bool,

    #[serde(default)]
    pub home_recommend_scheme: HomeRecommendScheme,

    #[serde(default = "default_home_tile_height")]
    pub home_tile_height: u16,

    #[serde(default)]
    pub playlist_sort_mode: ListSortMode,

    #[serde(default)]
    pub playlist_sort_direction: ListSortDirection,

    #[serde(default)]
    pub local_sort_mode: ListSortMode,

    #[serde(default)]
    pub local_sort_direction: ListSortDirection,

    #[serde(default)]
    pub sidebar_listen_mode: SidebarListenMode,

    #[serde(default)]
    pub proxy_enabled: bool,

    #[serde(default)]
    pub proxy_address: String,

    #[serde(default)]
    pub cache: CacheConfig,

    #[serde(default = "default_keybind_search_box")]
    pub keybind_search_box: String,

    #[serde(default = "default_keybind_fullscreen")]
    pub keybind_fullscreen: String,

    #[serde(default = "default_keybind_settings")]
    pub keybind_settings: String,

    #[serde(default = "default_keybind_sidebar")]
    pub keybind_sidebar: String,

    #[serde(default = "default_keybind_playback_queue")]
    pub keybind_playback_queue: String,

    #[serde(default = "default_keybind_quit")]
    pub keybind_quit: String,

    #[serde(default = "default_keybind_prev")]
    pub keybind_prev: String,

    #[serde(default = "default_keybind_next")]
    pub keybind_next: String,

    #[serde(default = "default_keybind_toggle_play_pause")]
    pub keybind_toggle_play_pause: String,

    #[serde(default = "default_keybind_toggle_mode")]
    pub keybind_toggle_mode: String,

    #[serde(default = "default_keybind_fullscreen_prev")]
    pub keybind_fullscreen_prev: String,

    #[serde(default = "default_keybind_fullscreen_next")]
    pub keybind_fullscreen_next: String,

    #[serde(default = "default_keybind_fullscreen_toggle_play_pause")]
    pub keybind_fullscreen_toggle_play_pause: String,

    #[serde(default = "default_keybind_fullscreen_toggle_mode")]
    pub keybind_fullscreen_toggle_mode: String,

    #[serde(default = "default_keybind_fullscreen_eq")]
    pub keybind_fullscreen_eq: String,

    #[serde(default = "default_keybind_fullscreen_eq_reset")]
    pub keybind_fullscreen_eq_reset: String,

    #[serde(default = "default_keybind_toggle_like_fullscreen")]
    pub keybind_toggle_like_fullscreen: String,

    #[serde(default = "default_keybind_toggle_like_collapsed")]
    pub keybind_toggle_like_collapsed: String,

    #[serde(default = "default_keybind_toggle_like_list_row")]
    pub keybind_toggle_like_list_row: String,

    #[serde(default = "default_keybind_cloud_song_match")]
    pub keybind_cloud_song_match: String,

    #[serde(default = "default_keybind_cloud_upload_progress")]
    pub keybind_cloud_upload_progress: String,

    #[serde(default = "default_keybind_local_library")]
    pub keybind_local_library: String,

    #[serde(default = "default_keybind_open_track_detail")]
    pub keybind_open_track_detail: String,

    #[serde(default = "default_keybind_delete_local_dir")]
    pub keybind_delete_local_dir: String,

    #[serde(default = "default_keybind_pin_home_tile")]
    pub keybind_pin_home_tile: String,

    #[serde(default = "default_keybind_collect_home_tile")]
    pub keybind_collect_home_tile: String,

    #[serde(default = "default_keybind_add_local_dir")]
    pub keybind_add_local_dir: String,

    #[serde(default = "default_scrobble_source")]
    pub scrobble_source: String,

    // ---- 持久设备身份(登录与 NCBL 上报统一,缺失时在 load_or_default 生成一次) ----
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub nmtid: String,
    #[serde(default)]
    pub device_model: String,
    #[serde(default)]
    pub nnid: String,
    #[serde(default)]
    pub nuid: String,
    #[serde(default)]
    pub client_sign: String,

    #[serde(default, alias = "local_library_dir")]
    pub local_library_dirs: Vec<String>,

    #[serde(default)]
    pub home_pinned: Vec<HomePinnedTile>,

    #[serde(default = "default_download_path")]
    pub download_path: String,

    #[serde(default = "default_download_naming_pattern")]
    pub download_naming_pattern: String,

    #[serde(default = "default_download_artist_separator")]
    pub download_artist_separator: String,
    #[serde(
        default = "default_rename_multi_value_separator",
        alias = "rename_composer_separator"
    )]
    pub rename_multi_value_separator: String,

    #[serde(
        default = "default_write_metadata_after_download",
        deserialize_with = "deserialize_write_metadata_mode"
    )]
    pub write_metadata_after_download: WriteMetadataMode,

    #[serde(default = "default_download_action")]
    pub download_action: DownloadAction,

    #[serde(default = "default_keybind_download_song")]
    pub keybind_download_song: String,

    #[serde(default = "default_keybind_download_current_song")]
    pub keybind_download_current_song: String,

    #[serde(default = "default_keybind_cloud_match_or_upload_current")]
    pub keybind_cloud_match_or_upload_current: String,

    #[serde(default = "default_keybind_match_local_library")]
    pub keybind_match_local_library: String,

    #[serde(default = "default_keybind_list_next_up")]
    pub keybind_list_next_up: String,
    #[serde(default = "default_keybind_list_add_to_queue")]
    pub keybind_list_add_to_queue: String,
    #[serde(default = "default_keybind_list_refresh")]
    pub keybind_list_refresh: String,
    #[serde(default = "default_keybind_list_sort")]
    pub keybind_list_sort: String,
    #[serde(default = "default_keybind_save_metadata_focused")]
    pub keybind_save_metadata_focused: String,
    #[serde(default = "default_keybind_fullscreen_lyric_display")]
    pub keybind_fullscreen_lyric_display: String,
    #[serde(default = "default_keybind_fullscreen_lyrics_comments")]
    pub keybind_fullscreen_lyrics_comments: String,
    #[serde(default = "default_keybind_fullscreen_rename")]
    pub keybind_fullscreen_rename: String,
    #[serde(default = "default_keybind_recognize_song")]
    pub keybind_recognize_song: String,

    #[serde(default = "default_prefer_local_copy")]
    pub prefer_local_copy: bool,

    #[serde(default = "default_player_bar_show_cover")]
    pub player_bar_show_cover: bool,

    #[serde(default = "default_spectrogram_palette")]
    pub spectrogram_palette: String,
    #[serde(default = "default_spectrogram_window")]
    pub spectrogram_window: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HomePinnedTile {
    pub kind: String,
    pub id: Option<String>,
    pub title: String,
    pub subtitle: String,
    pub cover_url: Option<String>,
    pub local_dir: Option<String>,
}

impl HomePinnedTile {
    pub fn is_playlist(&self) -> bool {
        self.kind == "playlist"
    }

    pub fn is_local(&self) -> bool {
        self.kind == "local"
    }

    pub fn unique_key(&self) -> Option<String> {
        match self.kind.as_str() {
            "playlist" => self.id.clone().map(|id| format!("playlist:{}", id)),
            "local" => Some(format!("local:{}", self.local_dir.clone().unwrap_or_default())),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum CacheCleanStrategy {
    Size,
    Age,
    #[default]
    Both,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheConfig {
    #[serde(default)]
    pub path: Option<String>,

    #[serde(default)]
    pub clean_strategy: CacheCleanStrategy,

    #[serde(default = "default_cache_max_size_mb")]
    pub max_size_mb: u64,

    #[serde(default = "default_cache_max_age_days")]
    pub max_age_days: u64,

    #[serde(default = "default_cache_clean_on_startup")]
    pub clean_on_startup: bool,

    /// On a cache hit, verify the current stream source matches the cached
    /// audio (by comparing a small prefix hash) before playing the cache.
    /// Detects when a proxy/provider starts serving a different source while
    /// the request URL stays the same.
    #[serde(default = "default_cache_verify_audio_source")]
    pub verify_audio_source: bool,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            path: None,
            clean_strategy: CacheCleanStrategy::default(),
            max_size_mb: default_cache_max_size_mb(),
            max_age_days: default_cache_max_age_days(),
            clean_on_startup: default_cache_clean_on_startup(),
            verify_audio_source: default_cache_verify_audio_source(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VisualizeMode {
    Off,
    Bars,
    Oscilloscope,
}

impl VisualizeMode {
    pub fn cycle(self, delta: i32) -> Self {
        const MODES: [VisualizeMode; 3] = [
            VisualizeMode::Off,
            VisualizeMode::Bars,
            VisualizeMode::Oscilloscope,
        ];

        let index = MODES.iter().position(|mode| *mode == self).unwrap_or(1) as i32;
        let next = (index + delta).rem_euclid(MODES.len() as i32) as usize;
        MODES[next]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BarChannels {
    Stereo,
    Mono,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BarNumber {
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "16")]
    N16,
    #[serde(rename = "32")]
    N32,
    #[serde(rename = "48")]
    N48,
    #[serde(rename = "64")]
    N64,
    #[serde(rename = "80")]
    N80,
    #[serde(rename = "96")]
    N96,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Zh,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioQuality {
    #[serde(rename = "standard")]
    Standard,
    #[serde(rename = "higher")]
    Higher,
    #[serde(rename = "exhigh")]
    Exhigh,
    #[serde(rename = "lossless")]
    Lossless,
    #[serde(rename = "hires")]
    Hires,
    #[serde(rename = "jyeffect")]
    Jyeffect,
    #[serde(rename = "sky")]
    Sky,
    #[serde(rename = "dolby")]
    Dolby,
    #[serde(rename = "jymaster")]
    Jymaster,
}

impl AudioQuality {
    pub const FREE_LEVELS: [Self; 3] = [Self::Standard, Self::Higher, Self::Exhigh];
    pub const ALL_LEVELS: [Self; 9] = [
        Self::Standard,
        Self::Higher,
        Self::Exhigh,
        Self::Lossless,
        Self::Hires,
        Self::Jyeffect,
        Self::Sky,
        Self::Dolby,
        Self::Jymaster,
    ];

    pub fn as_api_level(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Higher => "higher",
            Self::Exhigh => "exhigh",
            Self::Lossless => "lossless",
            Self::Hires => "hires",
            Self::Jyeffect => "jyeffect",
            Self::Sky => "sky",
            Self::Dolby => "dolby",
            Self::Jymaster => "jymaster",
        }
    }

    pub fn clamp_for_vip(self, vip_unlocked: bool) -> Self {
        if vip_unlocked {
            self
        } else {
            match self {
                Self::Standard | Self::Higher | Self::Exhigh => self,
                _ => Self::Exhigh,
            }
        }
    }

    pub fn cycle(self, delta: i32, vip_unlocked: bool) -> Self {
        let options: &[Self] = if vip_unlocked {
            &Self::ALL_LEVELS
        } else {
            &Self::FREE_LEVELS
        };

        let current = self.clamp_for_vip(vip_unlocked);
        let index = options
            .iter()
            .position(|item| *item == current)
            .unwrap_or(0) as i32;
        let next = (index + delta).rem_euclid(options.len() as i32) as usize;
        options[next]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ListTitleFormat {
    Title,
    ArtistTitle,
    TitleArtist,
}

impl Default for ListTitleFormat {
    fn default() -> Self {
        ListTitleFormat::TitleArtist
    }
}

impl ListTitleFormat {
    pub fn cycle(self, delta: i32) -> Self {
        const OPTIONS: [ListTitleFormat; 3] = [
            ListTitleFormat::Title,
            ListTitleFormat::ArtistTitle,
            ListTitleFormat::TitleArtist,
        ];
        let idx = OPTIONS.iter().position(|&v| v == self).unwrap_or(2) as i32;
        OPTIONS[(idx + delta).rem_euclid(OPTIONS.len() as i32) as usize]
    }
}

fn default_visualize() -> VisualizeMode {
    if crate::audio::cava::is_available() {
        VisualizeMode::Bars
    } else {
        VisualizeMode::Off
    }
}

fn default_eq_bands_db() -> [f32; crate::app::state::EQ_BANDS] {
    DEFAULT_EQ_BANDS_DB
}

fn default_album_border() -> bool {
    true
}

fn default_kitty_cover_scale_percent() -> u8 {
    100
}

fn default_lyrics_area_ratio() -> u8 {
    30
}

fn default_bar_number() -> BarNumber {
    BarNumber::Auto
}

fn default_bar_channels() -> BarChannels {
    BarChannels::Mono
}

fn default_language() -> Language {
    Language::Zh
}

fn default_audio_quality() -> AudioQuality {
    AudioQuality::Exhigh
}

fn default_show_hints() -> bool {
    true
}

fn default_cache_max_size_mb() -> u64 {
    500
}

fn default_cache_max_age_days() -> u64 {
    7
}

fn default_cache_clean_on_startup() -> bool {
    true
}

fn default_cache_verify_audio_source() -> bool {
    true
}

fn default_keybind_search_box() -> String {
    "Ctrl+S".to_string()
}

fn default_keybind_fullscreen() -> String {
    "Ctrl+F".to_string()
}

fn default_keybind_settings() -> String {
    "T".to_string()
}

fn default_keybind_sidebar() -> String {
    "Ctrl+P".to_string()
}

fn default_keybind_playback_queue() -> String {
    "P".to_string()
}

fn is_legacy_sidebar_default(value: &str) -> bool {
    let normalized = value.trim().to_ascii_lowercase().replace(' ', "");
    normalized == "alt+b" || normalized == "p"
}

fn default_keybind_quit() -> String {
    "Q".to_string()
}

fn default_keybind_prev() -> String {
    "Alt+Left".to_string()
}

fn default_keybind_next() -> String {
    "Alt+Right".to_string()
}

fn default_keybind_toggle_play_pause() -> String {
    "Alt+Space".to_string()
}

fn default_keybind_toggle_mode() -> String {
    "Alt+M".to_string()
}

fn default_keybind_fullscreen_prev() -> String {
    "Left".to_string()
}

fn default_keybind_fullscreen_next() -> String {
    "Right".to_string()
}

fn default_keybind_fullscreen_toggle_play_pause() -> String {
    "Space".to_string()
}

fn default_keybind_fullscreen_toggle_mode() -> String {
    "M".to_string()
}

fn default_keybind_fullscreen_eq() -> String {
    "E".to_string()
}

fn default_keybind_fullscreen_eq_reset() -> String {
    "Alt+R".to_string()
}

fn default_keybind_toggle_like_fullscreen() -> String {
    "L".to_string()
}

fn default_keybind_toggle_like_collapsed() -> String {
    "Alt+L".to_string()
}

fn default_keybind_toggle_like_list_row() -> String {
    "Ctrl+L".to_string()
}

fn default_keybind_cloud_song_match() -> String {
    "U".to_string()
}

fn default_keybind_cloud_upload_progress() -> String {
    "B".to_string()
}

fn default_keybind_local_library() -> String {
    "Ctrl+O".to_string()
}

fn default_keybind_open_track_detail() -> String {
    "I".to_string()
}

fn default_keybind_delete_local_dir() -> String {
    "D".to_string()
}

fn default_keybind_pin_home_tile() -> String {
    "Alt+P".to_string()
}

fn default_keybind_collect_home_tile() -> String {
    "Ctrl+D".to_string()
}

fn default_keybind_add_local_dir() -> String {
    "A".to_string()
}

fn default_keybind_download_song() -> String {
    "G".to_string()
}

fn default_keybind_download_current_song() -> String {
    "Alt+G".to_string()
}

fn default_keybind_cloud_match_or_upload_current() -> String {
    "Alt+U".to_string()
}

fn default_keybind_match_local_library() -> String {
    "Ctrl+R".to_string()
}

fn default_keybind_list_next_up() -> String {
    "N".to_string()
}

fn default_keybind_list_add_to_queue() -> String {
    "A".to_string()
}

fn default_keybind_list_refresh() -> String {
    "R".to_string()
}

fn default_keybind_list_sort() -> String {
    "S".to_string()
}

fn default_keybind_save_metadata_focused() -> String {
    "o".to_string()
}

fn default_keybind_fullscreen_lyric_display() -> String {
    "C".to_string()
}

fn default_keybind_fullscreen_lyrics_comments() -> String {
    "I".to_string()
}

fn default_keybind_fullscreen_rename() -> String {
    "R".to_string()
}

fn default_keybind_recognize_song() -> String {
    "Alt+W".to_string()
}

fn default_prefer_local_copy() -> bool {
    true
}

fn default_player_bar_show_cover() -> bool {
    false
}

fn default_spectrogram_palette() -> String {
    "sox".to_string()
}

fn default_spectrogram_window() -> String {
    "hann".to_string()
}

fn default_download_path() -> String {    if let Some(base_dirs) = directories::BaseDirs::new() {
        base_dirs
            .home_dir()
            .join("Music")
            .join("CNMPlayer")
            .to_string_lossy()
            .to_string()
    } else {
        "downloads".to_string()
    }
}

fn default_download_naming_pattern() -> String {
    "{artist} - {title}".to_string()
}

fn default_download_artist_separator() -> String {
    "_".to_string()
}

fn default_rename_multi_value_separator() -> String {
    ",".to_string()
}

fn default_write_metadata_after_download() -> WriteMetadataMode {
    WriteMetadataMode::Auto
}

fn default_app_volume() -> f32 {
    1.0
}

fn default_download_action() -> DownloadAction {
    DownloadAction::DownloadOnly
}

fn deserialize_write_metadata_mode<'de, D>(
    deserializer: D,
) -> Result<WriteMetadataMode, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = serde_json::Value::deserialize(deserializer).map_err(serde::de::Error::custom)?;
    match val {
        serde_json::Value::Bool(true) => Ok(WriteMetadataMode::Auto),
        serde_json::Value::Bool(false) => Ok(WriteMetadataMode::Off),
        serde_json::Value::String(s) => match s.as_str() {
            "off" => Ok(WriteMetadataMode::Off),
            "auto" => Ok(WriteMetadataMode::Auto),
            "manual" => Ok(WriteMetadataMode::Manual),
            other => Err(serde::de::Error::custom(format!(
                "unknown write metadata mode: {other}"
            ))),
        },
        _ => Ok(WriteMetadataMode::Auto),
    }
}

fn default_scrobble_source() -> String {
    "pc".to_string()
}

fn default_page_lyrics() -> bool {
    false
}

fn default_home_tile_height() -> u16 {
    10
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "frappe".to_string(),
            ui_fps: 30,
            spectrum_hz: 60,
            mpris_poll_ms: 100,
            visualize: default_visualize(),
            eq_bands_db: default_eq_bands_db(),
            app_volume: default_app_volume(),
            transparent_background: true,
            album_border: default_album_border(),
            graphics_protocol: GraphicsProtocol::default(),
            kitty_cover_scale_percent: default_kitty_cover_scale_percent(),
            super_smooth_bar: false,
            lyrics_area_ratio: default_lyrics_area_ratio(),
            lyric_display_mode: crate::app::state::LyricDisplayMode::Local,
            save_selections: Default::default(),
            bars_gap: false,
            bar_number: default_bar_number(),
            bar_channels: default_bar_channels(),
            bar_channel_reverse: false,
            lyrics_cover_fetch: false,
            lyrics_cover_download: false,
            audio_fingerprint: false,
            list_title_format: ListTitleFormat::default(),
            acoustid_api_key: String::new(),
            resume_last_position: false,
            default_opening_title: String::new(),
            language: default_language(),
            audio_quality: default_audio_quality(),
            download_quality: default_audio_quality(),
            playback_memory: false,
            show_hints: default_show_hints(),
            home_more_recommend: false,
            home_recommend_scheme: HomeRecommendScheme::Fixed,
            home_tile_height: default_home_tile_height(),
            playlist_sort_mode: ListSortMode::default(),
            playlist_sort_direction: ListSortDirection::default(),
            local_sort_mode: ListSortMode::default(),
            local_sort_direction: ListSortDirection::default(),
            sidebar_listen_mode: SidebarListenMode::default(),
            proxy_enabled: false,
            proxy_address: String::new(),
            cache: CacheConfig::default(),
            keybind_search_box: default_keybind_search_box(),
            keybind_fullscreen: default_keybind_fullscreen(),
            keybind_settings: default_keybind_settings(),
            keybind_sidebar: default_keybind_sidebar(),
            keybind_playback_queue: default_keybind_playback_queue(),
            keybind_quit: default_keybind_quit(),
            keybind_prev: default_keybind_prev(),
            keybind_next: default_keybind_next(),
            keybind_toggle_play_pause: default_keybind_toggle_play_pause(),
            keybind_toggle_mode: default_keybind_toggle_mode(),
            keybind_fullscreen_prev: default_keybind_fullscreen_prev(),
            keybind_fullscreen_next: default_keybind_fullscreen_next(),
            keybind_fullscreen_toggle_play_pause: default_keybind_fullscreen_toggle_play_pause(),
            keybind_fullscreen_toggle_mode: default_keybind_fullscreen_toggle_mode(),
            keybind_fullscreen_eq: default_keybind_fullscreen_eq(),
            keybind_fullscreen_eq_reset: default_keybind_fullscreen_eq_reset(),
            keybind_toggle_like_fullscreen: default_keybind_toggle_like_fullscreen(),
            keybind_toggle_like_collapsed: default_keybind_toggle_like_collapsed(),
            keybind_toggle_like_list_row: default_keybind_toggle_like_list_row(),
            keybind_cloud_song_match: default_keybind_cloud_song_match(),
            keybind_cloud_upload_progress: default_keybind_cloud_upload_progress(),
            keybind_local_library: default_keybind_local_library(),
            keybind_open_track_detail: default_keybind_open_track_detail(),
            keybind_delete_local_dir: default_keybind_delete_local_dir(),
keybind_add_local_dir: default_keybind_add_local_dir(),
             scrobble_source: default_scrobble_source(),
             device_id: String::new(),
             nmtid: String::new(),
             device_model: String::new(),
             nnid: String::new(),
             nuid: String::new(),
             client_sign: String::new(),
             keybind_pin_home_tile: default_keybind_pin_home_tile(),
            keybind_collect_home_tile: default_keybind_collect_home_tile(),
            page_lyrics: default_page_lyrics(),
            local_library_dirs: Vec::new(),
            home_pinned: Vec::new(),
            download_path: default_download_path(),
            download_naming_pattern: default_download_naming_pattern(),
            download_artist_separator: default_download_artist_separator(),
            rename_multi_value_separator: default_rename_multi_value_separator(),
            write_metadata_after_download: default_write_metadata_after_download(),
            download_action: default_download_action(),
            keybind_download_song: default_keybind_download_song(),
            keybind_download_current_song: default_keybind_download_current_song(),
            keybind_cloud_match_or_upload_current: default_keybind_cloud_match_or_upload_current(),
            keybind_match_local_library: default_keybind_match_local_library(),
            keybind_list_next_up: default_keybind_list_next_up(),
            keybind_list_add_to_queue: default_keybind_list_add_to_queue(),
            keybind_list_refresh: default_keybind_list_refresh(),
            keybind_list_sort: default_keybind_list_sort(),
            keybind_save_metadata_focused: default_keybind_save_metadata_focused(),
            keybind_fullscreen_lyric_display: default_keybind_fullscreen_lyric_display(),
            keybind_fullscreen_lyrics_comments: default_keybind_fullscreen_lyrics_comments(),
            keybind_fullscreen_rename: default_keybind_fullscreen_rename(),
            keybind_recognize_song: default_keybind_recognize_song(),
            prefer_local_copy: default_prefer_local_copy(),
            player_bar_show_cover: default_player_bar_show_cover(),
            spectrogram_palette: default_spectrogram_palette(),
            spectrogram_window: default_spectrogram_window(),
        }
    }
}

impl Config {
    pub fn load_or_default() -> Result<Self> {
        let _ = assets::ensure_assets_ready();
        let path = Self::default_path();
        if !path.exists() {
            let cfg = Self::default();
            let _ = cfg.save();
            return Ok(cfg);
        }

        let raw = fs::read_to_string(path)?;
        let legacy_startup_folder_key_present = raw.contains(LEGACY_STARTUP_FOLDER_KEY_KEBAB)
            || raw.contains(LEGACY_STARTUP_FOLDER_KEY);
        let graphics_protocol_needs_save = graphics_protocol_needs_save(&raw);
        let mut cfg: Config = toml::from_str(&raw).unwrap_or_default();

        // 首次运行补齐持久设备身份(生成一套并保存,后续保持不变)
        if cfg.device_id.is_empty() || cfg.nmtid.is_empty() {
            let dev = crate::data::device_identity();
            cfg.device_id = dev.device_id;
            cfg.nmtid = dev.nmtid;
            cfg.device_model = dev.model;
            cfg.nnid = dev.nnid;
            cfg.nuid = dev.nuid;
            cfg.client_sign = dev.client_sign;
        }

        if cfg.ui_fps == 0 {
            cfg.ui_fps = 30;
        }
        if cfg.spectrum_hz == 0 {
            cfg.spectrum_hz = 60;
        }

        let mut forced_visualize_off = false;
        if !crate::audio::cava::is_available() && cfg.visualize != VisualizeMode::Off {
            cfg.visualize = VisualizeMode::Off;
            forced_visualize_off = true;
        }

        let mut migrated_legacy_sidebar = false;
        if is_legacy_sidebar_default(&cfg.keybind_sidebar) {
            cfg.keybind_sidebar = default_keybind_sidebar();
            migrated_legacy_sidebar = true;
        }

        if !raw.contains("default_opening_title")
            || !raw.contains("language")
            || !raw.contains("eq_bands_db")
            || !raw.contains("audio_quality")
            || !raw.contains("playback_memory")
            || !raw.contains("show_hints")
            || !raw.contains("home_more_recommend")
            || !raw.contains("[cache]")
            || !raw.contains("bar_number")
            || !raw.contains("bar_channels")
            || !raw.contains("bar_channel_reverse")
            || graphics_protocol_needs_save
            || !raw.contains("keybind_search_box")
            || !raw.contains("keybind_fullscreen")
            || !raw.contains("keybind_settings")
            || !raw.contains("keybind_sidebar")
            || !raw.contains("keybind_quit")
            || !raw.contains("keybind_prev")
            || forced_visualize_off
            || !raw.contains("keybind_next")
            || !raw.contains("keybind_toggle_play_pause")
            || !raw.contains("keybind_toggle_mode")
            || !raw.contains("keybind_fullscreen_prev")
            || !raw.contains("keybind_fullscreen_next")
            || !raw.contains("keybind_fullscreen_toggle_play_pause")
            || !raw.contains("keybind_fullscreen_toggle_mode")
            || !raw.contains("keybind_fullscreen_eq")
            || !raw.contains("keybind_fullscreen_eq_reset")
            || !raw.contains("keybind_toggle_like_fullscreen")
            || !raw.contains("keybind_toggle_like_collapsed")
            || !raw.contains("keybind_toggle_like_list_row")
            || !raw.contains("keybind_cloud_song_match")
            || !raw.contains("keybind_cloud_upload_progress")
            || !raw.contains("keybind_local_library")
            || !raw.contains("keybind_open_track_detail")
            || !raw.contains("keybind_delete_local_dir")
|| !raw.contains("keybind_add_local_dir")
             || !raw.contains("scrobble_source")
             || !raw.contains("keybind_pin_home_tile")
            || !raw.contains("keybind_collect_home_tile")
            || !raw.contains("keybind_playback_queue")
            || !raw.contains("home_pinned")
            || !raw.contains("list_title_format")
            || !raw.contains("home_tile_height")
            || !raw.contains("proxy_enabled")
            || !raw.contains("proxy_address")
            || !raw.contains("download_path")
            || !raw.contains("download_artist_separator")
            || !raw.contains("download_quality")
            || !raw.contains("rename_multi_value_separator")
            || !raw.contains("keybind_download_song")
            || !raw.contains("keybind_download_current_song")
            || !raw.contains("keybind_cloud_match_or_upload_current")
             || !raw.contains("app_volume")
             || !raw.contains("keybind_match_local_library")
             || !raw.contains("keybind_list_next_up")
             || !raw.contains("keybind_list_add_to_queue")
             || !raw.contains("keybind_list_refresh")
             || !raw.contains("keybind_list_sort")
             || !raw.contains("keybind_save_metadata_focused")
             || !raw.contains("keybind_fullscreen_lyric_display")
             || !raw.contains("keybind_fullscreen_lyrics_comments")
             || !raw.contains("keybind_fullscreen_rename")
             || !raw.contains("keybind_recognize_song")
             || !raw.contains("page_lyrics")
            || !raw.contains("lyrics_area_ratio")
            || !raw.contains("prefer_local_copy")
            || !raw.contains("player_bar_show_cover")
            || legacy_startup_folder_key_present
            || migrated_legacy_sidebar
            || !raw.contains("device_id")
        {
            let _ = cfg.save();
        }

        Ok(cfg)
    }

    pub fn save(&self) -> Result<()> {
        let _ = assets::ensure_assets_ready();
        let path = Self::default_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let raw = toml::to_string_pretty(self).unwrap_or_default();
        fs::write(path, raw)?;
        Ok(())
    }

    /// 从持久化字段构建设备身份(供 ApiClient 使用)
    pub fn device_info(&self) -> ncm_api::util::device::DeviceInfo {
        ncm_api::util::device::DeviceInfo {
            device_id: self.device_id.clone(),
            nmtid: self.nmtid.clone(),
            model: self.device_model.clone(),
            nnid: self.nnid.clone(),
            nuid: self.nuid.clone(),
            client_sign: self.client_sign.clone(),
        }
    }

    fn default_path() -> PathBuf {
        assets::resolve_config_path()
    }
}

fn graphics_protocol_needs_save(raw: &str) -> bool {
    let Some(value) = raw.lines().map(str::trim).find_map(|line| {
        if line.starts_with('#') || !line.starts_with("graphics_protocol") {
            return None;
        }

        let (_, value) = line.split_once('=')?;
        let value = value.split('#').next()?.trim().trim_matches('"');
        Some(value)
    }) else {
        return true;
    };

    matches!(value, "auto" | "kitty")
}

#[cfg(test)]
mod tests {
    use super::GraphicsProtocol;
    use serde::Deserialize;

    #[derive(Debug, Deserialize)]
    struct GraphicsProtocolWrapper {
        protocol: GraphicsProtocol,
    }

    #[test]
    fn graphics_protocol_keeps_legacy_values_loadable() {
        let cases = [
            ("off", GraphicsProtocol::Off),
            ("halfblocks", GraphicsProtocol::Halfblocks),
            ("auto", GraphicsProtocol::Kitty),
            ("sixel", GraphicsProtocol::Sixel),
            ("kitty", GraphicsProtocol::Kitty),
            ("iterm2", GraphicsProtocol::Iterm2),
        ];

        for (raw, expected) in cases {
            let parsed: GraphicsProtocolWrapper =
                toml::from_str(&format!("protocol = \"{}\"", raw)).unwrap();
            assert_eq!(parsed.protocol, expected);
        }
    }
}
