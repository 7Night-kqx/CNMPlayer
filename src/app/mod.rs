mod api;
mod input;
mod mpris_bridge;
pub(crate) mod player;
pub(crate) mod recognize_player;
pub(crate) mod state;
pub(crate) mod streaming;

use crate::app::api::MAX_COVER_IMAGE_BYTES;
use crate::data::config::{AudioQuality, BarChannels, BarNumber, Language};
use crate::data::config::{
    Config, GraphicsProtocol, HomeRecommendScheme, ListSortDirection, ListSortMode,
    next_local_sort, next_playlist_sort,
};
use crate::data::playback_session;
use crate::data::session;
use crate::data::theme_loader::ThemeLoader;
use crate::render::cover_renderer::render_cover_ascii;
use crate::app::state::LyricLine;
use crate::audio::cava::{CavaChannels, CavaConfig, CavaRunner};
use crate::ipc::IpcCommand;
use crate::data::metadata::{merge_lyric_subtitles, parse_lrc, parse_plain_lyrics};
use crate::ui::theme::Theme;
use anyhow::{Context, Result, anyhow};
use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use futures::{FutureExt, StreamExt, future::Shared};
use image::DynamicImage;
use ncm_api::ApiResponse;
use ratatui::Frame;
use ratatui::layout::{Rect, Size};
use ratatui::style::Style;
use ratatui::widgets::{Block, Paragraph};
use ratatui_image::StatefulImage;
use ratatui_image::picker::Picker;
use ratatui_image::protocol::{StatefulProtocol, StatefulProtocolType};
use reqwest::{Client, header};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;
use tokio::task;
use unicode_width::UnicodeWidthChar;

use api::ApiState;
use api::SongUrlResult;
use mpris_bridge::{MprisBridge, MprisControlEvent, MprisSyncPayload};
use player::{AudioPlayer, AudioPlayerState, StreamingRestartPackage, cache_fingerprint_for_url, cleanup_cache_dir, resolve_cache_root, song_cache_path};
use recognize_player::RecognizePlayer;
use streaming::StreamingDownload;

use crate::local_library::{CacheEntry, LocalLibrary, LocalTrack};

const MAX_INPUT_LEN: usize = 64;
const SEARCH_RESULT_PAGE_SIZE: usize = 50;
const SEARCH_BOX_TARGET_HEIGHT: u16 = 3;
const HOME_SIDEBAR_PLAYLIST_LIMIT: usize = 100;
const SETTINGS_ROOT_ITEMS: usize = 8;
const SETTINGS_GENERAL_ITEMS: usize = 5;
const SETTINGS_HOME_ITEMS: usize = 4;
const SETTINGS_DLNET_ITEMS: usize = 6;
const SETTINGS_PLAYBACK_ITEMS: usize = 16;
const SETTINGS_ADVANCED_ITEMS: usize = 4;
pub(crate) const SETTINGS_KEYBIND_ITEMS: usize = 40;
const CONTENT_DOUBLE_CLICK_MS: u64 = 400;
const GLOBAL_HOTKEY_COOLDOWN_MS: u64 = 120;
const STARTUP_LOADING_MIN_VISIBLE_SECS: f32 = 0.75;
const STARTUP_LOADING_FILL_SECS: f32 = 0.62;
const STARTUP_LOADING_COMPLETE_RAMP_SECS: f32 = 0.26;
const RESERVED_RESET_KEYBIND: &str = "Ctrl+Alt+R";
const COVER_CACHE_SUBDIR: &str = "cover";
const COVER_FETCH_RETRY_MS: u64 = 1500;
const LYRICS_FETCH_RETRY_MS: u64 = 1500;
const LOCAL_MATCH_INTERVAL_MS: u64 = 600;
const MANUAL_LOCAL_MATCH_INTERVAL_MS: u64 = 1200;
const LOCAL_MATCH_RETRY_BASE_MS: u64 = 500;
const LOCAL_MATCH_RETRY_MAX_MS: u64 = 4000;
const LOCAL_MATCH_MAX_RETRIES: usize = 3;
const RICH_LYRIC_FETCH_COOLDOWN_MS: u64 = 120_000;
const SIDEBAR_SLIDE_STEP_CELLS: f32 = 4.0;
const LIKED_SONG_REFRESH_ON_OPEN: Duration = Duration::from_secs(60);
const LIKED_SONG_REFRESH_PERIODIC: Duration = Duration::from_secs(300);

const DEFAULT_KEYBIND_SEARCH_BOX: &str = "Ctrl+S";
const DEFAULT_KEYBIND_FULLSCREEN: &str = "Ctrl+F";
const DEFAULT_KEYBIND_SETTINGS: &str = "T";
const DEFAULT_KEYBIND_SIDEBAR: &str = "Ctrl+P";
const DEFAULT_KEYBIND_PLAYBACK_QUEUE: &str = "P";
const DEFAULT_KEYBIND_QUIT: &str = "Q";
const DEFAULT_KEYBIND_PREV: &str = "Alt+Left";
const DEFAULT_KEYBIND_NEXT: &str = "Alt+Right";
const DEFAULT_KEYBIND_TOGGLE_PLAY_PAUSE: &str = "Alt+Space";
const DEFAULT_KEYBIND_TOGGLE_MODE: &str = "Alt+M";
const DEFAULT_KEYBIND_FULLSCREEN_PREV: &str = "Left";
const DEFAULT_KEYBIND_FULLSCREEN_NEXT: &str = "Right";
const DEFAULT_KEYBIND_FULLSCREEN_TOGGLE_PLAY_PAUSE: &str = "Space";
const DEFAULT_KEYBIND_FULLSCREEN_TOGGLE_MODE: &str = "M";
const DEFAULT_KEYBIND_FULLSCREEN_EQ: &str = "E";
const DEFAULT_KEYBIND_FULLSCREEN_EQ_RESET: &str = "Alt+R";
const DEFAULT_KEYBIND_TOGGLE_LIKE_FULLSCREEN: &str = "L";
const DEFAULT_KEYBIND_TOGGLE_LIKE_COLLAPSED: &str = "Alt+L";
const DEFAULT_KEYBIND_TOGGLE_LIKE_LIST_ROW: &str = "Ctrl+L";
const DEFAULT_KEYBIND_LOCAL_LIBRARY: &str = "Ctrl+O";
const DEFAULT_KEYBIND_OPEN_TRACK_DETAIL: &str = "I";
const DEFAULT_KEYBIND_DELETE_LOCAL_DIR: &str = "D";
const DEFAULT_KEYBIND_ADD_LOCAL_DIR: &str = "A";
const DEFAULT_KEYBIND_PIN_HOME_TILE: &str = "Alt+P";
const DEFAULT_KEYBIND_COLLECT_HOME_TILE: &str = "Ctrl+D";
const DEFAULT_KEYBIND_CLOUD_SONG_MATCH: &str = "U";
const DEFAULT_KEYBIND_CLOUD_UPLOAD_PROGRESS: &str = "B";
const DEFAULT_KEYBIND_DOWNLOAD_SONG: &str = "G";
const DEFAULT_KEYBIND_DOWNLOAD_CURRENT_SONG: &str = "Alt+G";
const DEFAULT_KEYBIND_CLOUD_MATCH_OR_UPLOAD_CURRENT: &str = "Alt+U";
const DEFAULT_KEYBIND_MATCH_LOCAL_LIBRARY: &str = "Ctrl+R";
const DEFAULT_KEYBIND_LIST_NEXT_UP: &str = "N";
const DEFAULT_KEYBIND_LIST_ADD_TO_QUEUE: &str = "A";
const DEFAULT_KEYBIND_LIST_REFRESH: &str = "R";
const DEFAULT_KEYBIND_LIST_SORT: &str = "S";
const DEFAULT_KEYBIND_SAVE_METADATA_FOCUSED: &str = "o";
const DEFAULT_KEYBIND_FULLSCREEN_LYRIC_DISPLAY: &str = "C";
const DEFAULT_KEYBIND_FULLSCREEN_LYRICS_COMMENTS: &str = "I";
const DEFAULT_KEYBIND_FULLSCREEN_RENAME: &str = "R";
const DEFAULT_KEYBIND_RECOGNIZE_SONG: &str = "Alt+W";

/// Number of leading bytes fetched from the current stream source to verify a
/// cached file still matches (detects a proxy/provider serving a new source
/// while the request URL stays the same).
const STREAM_PROBE_BYTES: usize = 64 * 1024;
/// Timeout for the cache-verification probe request.
const STREAM_PROBE_TIMEOUT: Duration = Duration::from_secs(8);

/// Builds the HTTP client and rewritten URL used for streaming (and cache
/// verification). When the proxy is enabled the CDN URL is rewritten https→http
/// so unblockneteasemusic can intercept it.
pub(crate) fn build_stream_client(
    api: &ApiState,
    proxy_enabled: bool,
    proxy_address: &str,
    url: &str,
) -> (Client, String) {
    if proxy_enabled && !proxy_address.is_empty() {
        let mut hdrs = header::HeaderMap::new();
        hdrs.insert(
            header::USER_AGENT,
            header::HeaderValue::from_static("Mozilla/5.0 CNMPlayer/0.1"),
        );
        hdrs.insert(
            header::REFERER,
            header::HeaderValue::from_static("https://music.163.com/"),
        );
        let proxy_client = Client::builder()
            .default_headers(hdrs)
            .connect_timeout(Duration::from_secs(3))
            .proxy(reqwest::Proxy::http(proxy_address).unwrap())
            .build()
            .unwrap_or_else(|_| api.http_client().clone());
        (proxy_client, url.replacen("https://", "http://", 1))
    } else {
        (api.http_client().clone(), url.to_string())
    }
}

/// Fetches the first `STREAM_PROBE_BYTES` of the current stream source through
/// the same client/URL-rewrite used for playback. Returns the raw bytes (may be
/// shorter for small files, or when the server ignores Range and sends a full
/// body that we cut short). Errors when the source is unreachable.
async fn probe_stream_source(
    client: &Client,
    url: &str,
    cookie: Option<&str>,
) -> Result<Vec<u8>> {
    let mut request = client.get(url);
    if let Some(cookie) = cookie {
        request = request.header("Cookie", cookie);
    }
    let request = request.header(
        header::RANGE,
        format!("bytes=0-{}", STREAM_PROBE_BYTES.saturating_sub(1)),
    );
    let mut response = match tokio::time::timeout(STREAM_PROBE_TIMEOUT, request.send()).await {
        Ok(res) => res.context("send stream probe request")?,
        Err(_) => anyhow::bail!("stream probe timed out"),
    };
    let mut data = Vec::with_capacity(STREAM_PROBE_BYTES);
    loop {
        if data.len() >= STREAM_PROBE_BYTES {
            break;
        }
        let chunk = match tokio::time::timeout(STREAM_PROBE_TIMEOUT, response.chunk()).await {
            Ok(Ok(Some(chunk))) => chunk,
            Ok(Ok(None)) => break,
            Ok(Err(e)) => anyhow::bail!("stream probe chunk error: {}", e),
            Err(_) => anyhow::bail!("stream probe stalled"),
        };
        let room = STREAM_PROBE_BYTES - data.len();
        let take = chunk.len().min(room);
        data.extend_from_slice(&chunk[..take]);
        if take < chunk.len() {
            break;
        }
    }
    Ok(data)
}

fn prefix_hash(data: &[u8]) -> String {
    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Hashes the first `len` bytes of `path` (or the whole file if shorter).
fn file_prefix_hash(path: &Path, len: usize) -> String {
    let mut bytes = vec![0u8; len];
    let read = fs::File::open(path)
        .ok()
        .and_then(|mut f| {
            use std::io::Read;
            f.read(&mut bytes).ok()
        })
        .unwrap_or(0);
    prefix_hash(&bytes[..read.min(len)])
}

#[derive(Debug, Clone, Copy)]
enum KeybindAction {
    SearchBox,
    Fullscreen,
    Settings,
    Sidebar,
    PlaybackQueue,
    Quit,
    Prev,
    Next,
    TogglePlayPause,
    ToggleMode,
    FullscreenPrev,
    FullscreenNext,
    FullscreenTogglePlayPause,
    FullscreenToggleMode,
    FullscreenEq,
    FullscreenEqReset,
    ToggleLikeFullscreen,
    ToggleLikeCollapsed,
    ToggleLikeListRow,
    LocalLibrary,
    OpenTrackDetail,
    DeleteLocalDir,
    AddLocalDir,
    PinHomeTile,
    CollectHomeTile,
    CloudSongMatch,
    CloudUploadProgress,
    DownloadSong,
    DownloadCurrentSong,
    CloudMatchOrUploadCurrent,
    MatchLocalLibrary,
    ListNextUp,
    ListAddToQueue,
    ListRefresh,
    ListSort,
    SaveMetadataFocused,
    FullscreenLyricDisplay,
    FullscreenLyricsComments,
    FullscreenRename,
    RecognizeSong,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Login,
    Loading,
    Home,
    Playlist,
    Author,
    Search,
    LocalLibrary,
    FullscreenPlayback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    Settings,
    SettingsGeneral,
    SettingsHome,
    SettingsDownloadNetwork,
    SettingsPlayback,
    SettingsAdvanced,
    SettingsKeybinds,
    SettingsAbout,
    SettingsAccount,
    SettingsAccountPick,
    SearchBox,
}

/// 听歌识曲流程阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RecognitionPhase {
    #[default]
    Idle,
    Capturing,
    Result,
    Error,
}

/// 听歌识曲识别结果。
#[derive(Debug, Clone)]
pub struct RecognitionOutcome {
    pub song_name: String,
    pub artist: String,
    pub album: String,
    pub song_id: String,
    pub duration_ms: i64,
    pub start_ms: i64,
    /// 歌曲音频开始流入采集文件的时刻（外部源精确对齐用）。
    pub audio_onset: Option<Instant>,
    /// 录音开始时刻（pw-record 启动成功）。
    pub record_started_at: Instant,
    /// 实际用于指纹窗口的起点（秒）= onset 检测值或回退 4.0。
    pub from_used: f32,
}

/// 识别弹窗一次性抓取结果（歌词 + 封面 URL）。
struct RecognizeFetchResult {
    lyrics: Result<Vec<LyricLine>, String>,
    cover_url: Option<String>,
}

/// 识别结果页「改写网盘音乐数据」确认框快照：当前网盘曲目数据 + 目标（识别歌曲）。
#[derive(Debug, Clone)]
pub struct RecognizeCloudRewriteConfirm {
    pub cloud_song_id: String,
    pub cloud_title: String,
    pub cloud_artist: String,
    pub cloud_album: String,
    pub cloud_duration_ms: i64,
}

/// 听歌识曲 UI 状态。
#[derive(Debug, Clone, Default)]
pub struct RecognitionState {
    pub phase: RecognitionPhase,
    pub result: Option<RecognitionOutcome>,
    pub error: Option<String>,
    pub cloud_rewrite: Option<RecognizeCloudRewriteConfirm>,
}

impl RecognitionState {
    pub fn active(&self) -> bool {
        !matches!(self.phase, RecognitionPhase::Idle)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginMethod {
    Qr,
    Username,
    Phone,
}

pub struct LoginState {
    pub method: LoginMethod,
    pub focus_index: usize,
    pub username: String,
    pub password: String,
    pub phone: String,
    pub captcha: String,
    pub qr_key: String,
    pub qr_url: String,
    pub status_line: String,
}

impl Default for LoginState {
    fn default() -> Self {
        Self {
            method: LoginMethod::Qr,
            focus_index: 0,
            username: String::new(),
            password: String::new(),
            phone: String::new(),
            captcha: String::new(),
            qr_key: String::new(),
            qr_url: String::new(),
            status_line: "按 F1 刷新二维码后扫码登录".to_string(),
        }
    }
}

impl LoginState {
    pub fn set_method(&mut self, method: LoginMethod) {
        if self.method != method {
            self.method = method;
            self.focus_index = 0;
        }
    }

    pub fn field_count(&self) -> usize {
        match self.method {
            LoginMethod::Qr => 2,
            LoginMethod::Username => 3,
            LoginMethod::Phone => 4,
        }
    }

    pub fn next_focus(&mut self) {
        let total = self.field_count();
        if total == 0 {
            return;
        }
        self.focus_index = (self.focus_index + 1) % total;
    }

    pub fn prev_focus(&mut self) {
        let total = self.field_count();
        if total == 0 {
            return;
        }
        self.focus_index = if self.focus_index == 0 {
            total - 1
        } else {
            self.focus_index - 1
        };
    }

    fn is_input_focused(&self) -> bool {
        match self.method {
            LoginMethod::Qr => false,
            LoginMethod::Username => self.focus_index <= 1,
            LoginMethod::Phone => self.focus_index <= 1,
        }
    }

    fn active_input_mut(&mut self) -> Option<&mut String> {
        match self.method {
            LoginMethod::Qr => None,
            LoginMethod::Username => match self.focus_index {
                0 => Some(&mut self.username),
                1 => Some(&mut self.password),
                _ => None,
            },
            LoginMethod::Phone => match self.focus_index {
                0 => Some(&mut self.phone),
                1 => Some(&mut self.captcha),
                _ => None,
            },
        }
    }

    pub fn push_char(&mut self, ch: char) {
        if ch.is_control() || !self.is_input_focused() {
            return;
        }
        if let Some(value) = self.active_input_mut() {
            if value.chars().count() < MAX_INPUT_LEN {
                value.push(ch);
            }
        }
    }

    pub fn pop_char(&mut self) {
        if !self.is_input_focused() {
            return;
        }
        if let Some(value) = self.active_input_mut() {
            value.pop();
        }
    }
}

type SharedFuture<T> = Shared<Pin<Box<dyn Future<Output = Option<T>> + Send>>>;
type CoverFuture = SharedFuture<CoverImage>;
type AsciiFuture = SharedFuture<String>;

pub(crate) struct CoverImage(pub(crate) Arc<DynamicImage>);

impl CoverImage {
    fn new(img: DynamicImage) -> Self {
        Self(Arc::new(img))
    }

    fn from_arc(img: Arc<DynamicImage>) -> Self {
        Self(img)
    }
}

impl Clone for CoverImage {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl Drop for CoverImage {
    fn drop(&mut self) {}
}

impl std::ops::Deref for CoverImage {
    type Target = DynamicImage;
    fn deref(&self) -> &DynamicImage {
        &self.0
    }
}

fn shot_and_share<F>(fut: F) -> Shared<F>
where
    F: Future + Sized + Send + 'static,
    F::Output: Clone + Sync + Send,
{
    let shared = fut.shared();
    tokio::spawn(shared.clone());
    shared
}

pub fn peek_shared_future<T>(cover_bytes: &Option<SharedFuture<T>>) -> Option<&T> {
    cover_bytes.as_ref()?.peek()?.as_ref()
}

fn malloc_trim_now() {
    #[cfg(target_os = "linux")]
    unsafe {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        let _ = malloc_trim(0);
    }
}

#[cfg(not(target_os = "linux"))]
fn malloc_trim_now() {}

fn build_graphics_picker(protocol: GraphicsProtocol) -> Picker {
    let Some(configured) = protocol.to_ratatui_protocol() else {
        return Picker::halfblocks();
    };

    match Picker::from_query_stdio() {
        Ok(queried) if queried.protocol_type() == configured => queried,
        Ok(queried) => {
            let mut queried = queried;
            queried.set_protocol_type(configured);
            queried
        }
        Err(_) => {
            let mut p = Picker::halfblocks();
            p.set_protocol_type(configured);
            p
        }
    }
}

/// identity of a music.126.net cover URL: path after last '/', minus any query.
/// NetEase CDN rotation (p3/p4 host swap) must not invalidate cover reuse/cache.
pub(crate) fn cover_url_basename(url: &str) -> &str {
    url.rsplit('/').next().unwrap_or(url).split('?').next().unwrap_or("")
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

#[derive(Clone, Default)]
pub struct CoverFetchState {
    pub url: Option<String>,
    pub image: Option<CoverFuture>,
    ascii: Option<AsciiFuture>,
    size: Size,
    protocol: Option<Arc<Mutex<StatefulProtocol>>>,
    last_render_area: Option<Rect>,
    last_frame_rendered: u64,
    last_force_retx: u64,
    pub square_crop: bool,
    loaded_key: Option<String>,
    rebuild_pending: bool,
}

struct CoverImageCache {
    map: HashMap<String, Arc<DynamicImage>>,
    order: VecDeque<String>,
}

static COVER_IMAGE_CACHE: OnceLock<Mutex<CoverImageCache>> = OnceLock::new();
const COVER_IMAGE_CACHE_MAX: usize = 32;

fn cover_image_cache() -> &'static Mutex<CoverImageCache> {
    COVER_IMAGE_CACHE.get_or_init(|| {
        Mutex::new(CoverImageCache {
            map: HashMap::new(),
            order: VecDeque::new(),
        })
    })
}

fn get_cached_cover(url: &str) -> Option<Arc<DynamicImage>> {
    let mut cache = cover_image_cache().lock().unwrap();
    let hit = cache.map.get(url).cloned();
    if hit.is_some() {
        if let Some(pos) = cache.order.iter().position(|k| k == url) {
            let key = cache.order.remove(pos).unwrap();
            cache.order.push_back(key);
        }
    }
    hit
}

fn put_cached_cover(url: &str, img: Arc<DynamicImage>) {
    let mut cache = cover_image_cache().lock().unwrap();
    if cache.map.contains_key(url) {
        cache.map.insert(url.to_string(), img);
        if let Some(pos) = cache.order.iter().position(|k| k == url) {
            let key = cache.order.remove(pos).unwrap();
            cache.order.push_back(key);
        }
        return;
    }
    while cache.order.len() >= COVER_IMAGE_CACHE_MAX {
        if let Some(old) = cache.order.pop_front() {
            cache.map.remove(&old);
        }
    }
    cache.map.insert(url.to_string(), img);
    cache.order.push_back(url.to_string());
}

fn center_crop_square(img: image::DynamicImage) -> image::DynamicImage {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 || w == h {
        return img;
    }
    let side = w.min(h);
    let x = (w - side) / 2;
    let y = (h - side) / 2;
    img.crop_imm(x, y, side, side)
}

impl CoverFetchState {
    pub fn load(&mut self, api: ApiState, url: String) {
        let key = cover_url_basename(&url).to_string();
        if self.loaded_key.as_deref() == Some(key.as_str())
            && peek_shared_future(&self.image).is_some()
        {
            return;
        }
        self.loaded_key = Some(key);
        self.rebuild_pending = true;
        if let Some(cached) = get_cached_cover(&url) {
            let fut = futures::future::ready(Some(CoverImage::from_arc(cached)));
            let fut = Box::pin(fut);
            self.image = Some(shot_and_share(fut));
            self.url = Some(url);
            self.size = Size::ZERO;
            return;
        }

        let cover_url = url.clone();
        let fut = async move {
            let bytes = api.fetch_cover_bytes_cached(&cover_url).await.ok();
            let flatten = bytes.filter(|x| !x.is_empty());
            let image = flatten.and_then(|x| image::load_from_memory(&x).ok());

            // Downsampling to 500px to save memory.
            let thumb = image.map(|x| x.thumbnail(500, 500)).map(CoverImage::new);
            if let Some(cover) = &thumb {
                put_cached_cover(&cover_url, Arc::clone(&cover.0));
            }
            thumb
        };
        let fut = Box::pin(fut);
        self.image = Some(shot_and_share(fut));
        self.url = Some(url);
        self.size = Size::ZERO;
    }

    pub fn load_bytes(&mut self, bytes: Arc<Vec<u8>>) {
        let key = format!("bytes:{}", hash_bytes(&bytes));
        if self.loaded_key.as_deref() == Some(key.as_str())
            && peek_shared_future(&self.image).is_some()
        {
            return;
        }
        self.loaded_key = Some(key);
        self.rebuild_pending = true;
        let square_crop = self.square_crop;
        let fut = async move {
            let image = image::load_from_memory(&bytes).ok();
            image
                .map(|x| {
                    if square_crop {
                        center_crop_square(x)
                    } else {
                        x
                    }
                })
                .map(|x| x.thumbnail(500, 500))
                .map(CoverImage::new)
        };
        let fut = Box::pin(fut);
        self.image = Some(shot_and_share(fut));
        self.size = Size::ZERO;
    }

    pub fn render(
        &mut self,
        frame: &mut Frame,
        picker: &mut Picker,
        area: Rect,
        text_style: Style,
        bg_style: Option<Style>,
        draw_ascii: bool,
        skip_resize: bool,
    ) {
        if let Some(bg) = bg_style {
            frame.render_widget(Block::default().style(bg), area);
        }

        let (w, h) = (area.width, area.height);
        if draw_ascii {
            let placeholder = move || placeholder_cover_ascii(w, h, '░');
            if self.ascii.is_none() || (!skip_resize && self.size != area.as_size()) {
                if let Some(bytes) = peek_shared_future(&self.image) {
                    self.ascii = Some(make_ascii_future(bytes.clone(), w, h));
                    self.size = area.as_size();
                }
            }
            let ascii = match peek_shared_future(&self.ascii) {
                Some(x) => x.clone(),
                None => placeholder(),
            };
            frame.render_widget(Paragraph::new(ascii).style(text_style), area);
        } else {
            let mut rebuilt = false;
            match peek_shared_future(&self.image) {
                Some(img) => {
                    if self.rebuild_pending
                        || self.protocol.is_none()
                        || (!skip_resize && self.size != area.as_size())
                    {
                        let (font_w, font_h) = picker.font_size();
                        let target_w = ((area.width as u32) * (font_w as u32)).max(1);
                        let target_h = ((area.height as u32) * (font_h as u32)).max(1);
                        let img = img.resize_exact(
                            target_w,
                            target_h,
                            image::imageops::FilterType::Triangle,
                        );
                        self.protocol = Some(Arc::new(Mutex::new(picker.new_resize_protocol(img))));
                        self.size = area.as_size();
                        self.rebuild_pending = false;
                        rebuilt = true;
                    }
                }
                None => {
                    if self.protocol.is_none() {
                        return;
                    }
                }
            }
            if let Some(proto) = &self.protocol {
                let mut proto = proto.lock().unwrap();
                let frame_idx = crate::ui::draw_frame_index();
                let was_visible_last = self.last_frame_rendered.saturating_add(1) == frame_idx;
                self.last_frame_rendered = frame_idx;
                let force_idx = crate::ui::cover_force_retx_index();
                let force_changed = self.last_force_retx != force_idx;
                self.last_force_retx = force_idx;
                let transmit = rebuilt
                    || !was_visible_last
                    || force_changed
                    || self.last_render_area != Some(area);
                if !transmit && matches!(proto.protocol_type(), StatefulProtocolType::Sixel(_)) {
                    let buf = frame.buffer_mut();
                    for y in area.top()..area.bottom() {
                        for x in area.left()..area.right() {
                            if let Some(cell) = buf.cell_mut((x, y)) {
                                cell.set_skip(true);
                            }
                        }
                    }
                } else {
                    let widget = StatefulImage::<StatefulProtocol>::default();
                    frame.render_stateful_widget(widget, area, &mut proto);
                    self.last_render_area = Some(area);
                }
            }
        }
    }
}

fn make_ascii_future(bytes: CoverImage, width: u16, height: u16) -> AsciiFuture {
    let fut = Box::pin(async move {
        let hnd = task::spawn_blocking(move || render_cover_ascii(Arc::clone(&bytes.0), width, height));
        hnd.await.ok().flatten()
    });
    shot_and_share(fut)
}

#[derive(Clone)]
pub struct HomeTile {
    pub id: Option<String>,
    pub title: String,
    pub subtitle: String,
    pub cover: CoverFetchState,
}

impl HomeTile {
    fn placeholder_daily() -> Self {
        Self {
            id: Some(HOME_DAILY_RECOMMEND_TILE_ID.to_string()),
            title: "每日推荐".to_string(),
            subtitle: String::new(),
            cover: CoverFetchState::default(),
        }
    }

    fn from_recommendation(
        id: Option<String>,
        title: String,
        subtitle: String,
        cover_url: Option<String>,
    ) -> Self {
        let mut cover = CoverFetchState::default();
        cover.url = cover_url;
        Self {
            id,
            title,
            subtitle,
            cover,
        }
    }

    fn load_pending_cover(&mut self, api: &ApiState) {
        if self.cover.image.is_none() {
            if let Some(url) = self.cover.url.clone() {
                self.cover.load(api.clone(), url);
            }
        }
    }
}

pub struct HomeState {
    pub focused_idx: usize,
    pub columns: usize,
    pub tiles: Vec<HomeTile>,
    pub status_line: String,
    pub scroll_row_offset: usize,
    pub visible_rows: usize,
    pub delete_confirm: Option<usize>,
    pub collect_confirm: Option<usize>,
    pub pinned_tile_count: usize,
}

impl Default for HomeState {
    fn default() -> Self {
        Self {
            focused_idx: 0,
            columns: 1,
            tiles: vec![HomeTile::placeholder_daily()],
            status_line: "方向键/Tab 切换，Enter 进入".to_string(),
            scroll_row_offset: 0,
            visible_rows: 1,
            delete_confirm: None,
            collect_confirm: None,
            pinned_tile_count: 0,
        }
    }
}

impl HomeState {
    fn total_virtual_rows(&self) -> usize {
        if self.tiles.is_empty() {
            return 0;
        }

        let columns = self.columns.max(1);
        let last_virtual = home_tile_real_to_virtual_index(
            self.tiles.len() - 1,
            columns,
            self.pinned_tile_count,
        );
        last_virtual / columns + 1
    }

    fn max_scroll_row_offset(&self) -> usize {
        self.total_virtual_rows()
            .saturating_sub(self.visible_rows.max(1))
    }

    fn clamp_scroll_row_offset(&mut self) {
        self.scroll_row_offset = self.scroll_row_offset.min(self.max_scroll_row_offset());
    }

    fn ensure_focus_visible(&mut self) {
        if self.tiles.is_empty() {
            self.focused_idx = 0;
            self.scroll_row_offset = 0;
            return;
        }

        self.focused_idx = self.focused_idx.min(self.tiles.len() - 1);
        let columns = self.columns.max(1);
        let focused_row = home_tile_real_to_virtual_index(
            self.focused_idx,
            columns,
            self.pinned_tile_count,
        ) / columns;
        let visible_rows = self.visible_rows.max(1);

        if focused_row < self.scroll_row_offset {
            self.scroll_row_offset = focused_row;
        } else {
            let bottom_row = self
                .scroll_row_offset
                .saturating_add(visible_rows.saturating_sub(1));
            if focused_row > bottom_row {
                self.scroll_row_offset = focused_row.saturating_add(1).saturating_sub(visible_rows);
            }
        }

        self.clamp_scroll_row_offset();
    }

    pub fn set_columns(&mut self, columns: usize) {
        self.columns = columns.max(1);
        self.ensure_focus_visible();
    }

    pub fn set_visible_rows(&mut self, visible_rows: usize) {
        self.visible_rows = visible_rows.max(1);
        self.ensure_focus_visible();
    }

    pub fn effective_scroll_row_offset(&self) -> usize {
        self.scroll_row_offset.min(self.max_scroll_row_offset())
    }

    pub fn set_tiles(&mut self, tiles: Vec<HomeTile>) {
        self.pinned_tile_count = tiles.iter().filter(|t| is_pinned_home_tile(t)).count();
        self.tiles = tiles;
        self.focused_idx = 0;
        self.scroll_row_offset = 0;
        self.ensure_focus_visible();
    }

    pub fn focus_next(&mut self) {
        if self.tiles.is_empty() {
            return;
        }
        self.focused_idx = (self.focused_idx + 1) % self.tiles.len();
        self.ensure_focus_visible();
    }

    pub fn focus_prev(&mut self) {
        if self.tiles.is_empty() {
            return;
        }
        self.focused_idx = if self.focused_idx == 0 {
            self.tiles.len() - 1
        } else {
            self.focused_idx - 1
        };
        self.ensure_focus_visible();
    }

    pub fn focus_left(&mut self) {
        self.focus_prev();
    }

    pub fn focus_right(&mut self) {
        self.focus_next();
    }

    pub fn focus_up(&mut self) {
        if self.tiles.is_empty() {
            return;
        }

        let step = self.columns.max(1);
        let focused_virtual = home_tile_real_to_virtual_index(self.focused_idx, step, self.pinned_tile_count);
        if focused_virtual < step {
            return;
        }

        let focused_row = focused_virtual / step;
        let target_virtual = focused_virtual - step;
        if let Some(target) = home_tile_virtual_to_real_index(
            target_virtual,
            step,
            self.pinned_tile_count,
            self.tiles.len(),
        ) {
            let is_top_edge = focused_row == self.scroll_row_offset;
            self.focused_idx = target;
            if is_top_edge && self.scroll_row_offset > 0 {
                self.scroll_row_offset -= 1;
            }
            self.ensure_focus_visible();
        }
    }

    pub fn focus_down(&mut self) {
        if self.tiles.is_empty() {
            return;
        }

        let step = self.columns.max(1);
        let focused_virtual = home_tile_real_to_virtual_index(self.focused_idx, step, self.pinned_tile_count);
        let focused_row = focused_virtual / step;
        let target_virtual = focused_virtual.saturating_add(step);

        if let Some(target) = home_tile_virtual_to_real_index(
            target_virtual,
            step,
            self.pinned_tile_count,
            self.tiles.len(),
        ) {
            let bottom_edge_row = self
                .scroll_row_offset
                .saturating_add(self.visible_rows.max(1).saturating_sub(1));
            let is_bottom_edge = focused_row >= bottom_edge_row;
            self.focused_idx = target;
            if is_bottom_edge {
                self.scroll_row_offset = self
                    .scroll_row_offset
                    .saturating_add(1)
                    .min(self.max_scroll_row_offset());
            }
            self.ensure_focus_visible();
        }
    }
}

const HOME_DAILY_RECOMMEND_TILE_ID: &str = "__cnm_daily_recommend_songs__";
pub(crate) const CLOUD_DISK_PLAYLIST_ID: &str = "__cnm_cloud_disk__";
const CLOUD_DISK_FIRST_BATCH: usize = 100;
const HOME_PINNED_TITLES: [&str; 2] = ["每日推荐", "私人雷达"];

fn home_tile_real_to_virtual_index(index: usize, columns: usize, pinned_count: usize) -> usize {
    let cols = columns.max(1);
    if index < pinned_count {
        index
    } else {
        let pinned_rows_end = pinned_count.div_ceil(cols) * cols;
        pinned_rows_end + (index - pinned_count)
    }
}

fn home_tile_virtual_to_real_index(
    virtual_index: usize,
    columns: usize,
    pinned_count: usize,
    tile_len: usize,
) -> Option<usize> {
    let cols = columns.max(1);

    if virtual_index < pinned_count {
        return (virtual_index < tile_len).then_some(virtual_index);
    }

    let pinned_rows_end = pinned_count.div_ceil(cols) * cols;
    if virtual_index < pinned_rows_end {
        return None;
    }

    let real_index = virtual_index - pinned_rows_end + pinned_count;
    (real_index < tile_len).then_some(real_index)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeSidebarSection {
    Created,
    Collected,
    LocalLibrary,
}

#[derive(Debug, Clone)]
pub struct HomeSidebarPlaylist {
    pub id: Option<String>,
    pub title: String,
    pub creator: String,
    pub track_count: usize,
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HomeSidebarHit {
    pub section: HomeSidebarSection,
    pub index: usize,
}

pub struct HomeSidebarState {
    pub expanded: bool,
    pub loading: bool,
    pub user_id: Option<String>,
    pub liked_playlist_id: Option<String>,
    pub user_name: String,
    pub avatar_url: Option<String>,
    pub avatar_cover: CoverFetchState,
    pub signature: String,
    pub user_level: u32,
    pub vip_type: u32,
    pub created_playlists: Vec<HomeSidebarPlaylist>,
    pub collected_playlists: Vec<HomeSidebarPlaylist>,
    pub cloud_items: Vec<CloudItem>,
    pub cloud_loaded: bool,
    pub cloud_count: usize,
    pub cloud_cover_url: Option<String>,
    pub cloud_used_size: u64,
    pub cloud_total_size: u64,
    pub focused_section: HomeSidebarSection,
    pub focused_index: usize,
    pub created_focused_index: usize,
    pub collected_focused_index: usize,
    pub created_scroll_offset: usize,
    pub collected_scroll_offset: usize,
    pub local_library_focused: bool,
    pub local_focused_index: usize,
    pub local_dirs: Vec<String>,
    pub local_dir_counts: HashMap<String, usize>,
    pub adding_local_dir: Option<String>,
    pub local_scroll_offset: usize,
    pub anim_progress: f32,
    pub status_line: String,
    pub api_listen_duration_min: i64,
    pub api_today_song_count: usize,
    pub pin_confirm: Option<crate::data::config::HomePinnedTile>,
    pub pin_name_buf: Option<String>,
    pub local_delete_confirm: Option<String>,
    pub collected_unsubscribe_confirm: Option<usize>,
}

impl Default for HomeSidebarState {
    fn default() -> Self {
        Self {
            expanded: false,
            loading: false,
            user_id: None,
            liked_playlist_id: None,
            user_name: String::new(),
            avatar_url: None,
            avatar_cover: CoverFetchState::default(),
            signature: String::new(),
            user_level: 0,
            vip_type: 0,
            created_playlists: Vec::new(),
            collected_playlists: Vec::new(),
            cloud_items: Vec::new(),
            cloud_loaded: false,
            cloud_count: 0,
            cloud_cover_url: None,
            cloud_used_size: 0,
            cloud_total_size: 0,
            focused_section: HomeSidebarSection::Created,
            focused_index: 0,
            created_focused_index: 0,
            collected_focused_index: 0,
            created_scroll_offset: 0,
            collected_scroll_offset: 0,
            local_library_focused: false,
            local_focused_index: 0,
            local_dirs: Vec::new(),
            local_dir_counts: HashMap::new(),
            adding_local_dir: None,
            local_scroll_offset: 0,
            anim_progress: 0.0,
            status_line: String::new(),
            api_listen_duration_min: 0,
            api_today_song_count: 0,
            pin_confirm: None,
            pin_name_buf: None,
            local_delete_confirm: None,
            collected_unsubscribe_confirm: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct QueuePanelState {
    pub open: bool,
    pub anim_progress: f32,
    pub selected: usize,
    pub scroll_offset: usize,
    pub search_active: bool,
    pub search: String,
    pub confirm_restore: bool,
    filtered_cache: Option<(String, usize, Vec<usize>)>,
}

impl Default for QueuePanelState {
    fn default() -> Self {
        Self {
            open: false,
            anim_progress: 0.0,
            selected: 0,
            scroll_offset: 0,
            search_active: false,
            search: String::new(),
            confirm_restore: false,
            filtered_cache: None,
        }
    }
}

impl QueuePanelState {
    pub fn is_visible(&self) -> bool {
        self.open || self.anim_progress > 0.0
    }

    pub fn is_fully_open(&self) -> bool {
        self.open && self.anim_progress >= 0.999
    }
}

/// The single playback list shared between the host TUI and the fullscreen
/// tmplayer: one in-memory object, so the home queue panel and the tmplayer
/// playlist are literally the same list. The host owns the `Arc` and hands a
/// clone to `run_fullscreen`; both sides read/write the same `SharedQueue`.
/// The two event loops never run concurrently (the host main loop is suspended
/// inside `run_fullscreen`), so the `Mutex` is only for shared ownership.
#[derive(Debug, Default)]
pub struct SharedQueue {
    pub tracks: Vec<PlaybackTrack>,
    pub index: Option<usize>,
    pub next_up_song_id: Option<String>,
    pub next_up_copy_inserted: bool,
    pub filter_frozen: bool,
    pub filter_backup: Vec<PlaybackTrack>,
    pub filter_backup_index: Option<usize>,
}

pub type SharedQueueHandle = Arc<Mutex<SharedQueue>>;

impl SharedQueue {
    /// Move the track at `from` to `to` (pre-move queue indices), fixing up the
    /// current index and clearing a next-up marker whose target left the queue.
    pub fn move_item(&mut self, from: usize, to: usize) {
        if from >= self.tracks.len() || to >= self.tracks.len() || from == to {
            return;
        }
        let track = self.tracks.remove(from);
        self.tracks.insert(to, track);
        let adjust = |pos: &mut usize| {
            if *pos == from {
                *pos = to;
            } else if from < *pos && to >= *pos {
                *pos = pos.saturating_sub(1);
            } else if from > *pos && to <= *pos {
                *pos += 1;
            }
        };
        if let Some(pi) = self.index.as_mut() {
            adjust(pi);
        }
        if let Some(nuid) = self.next_up_song_id.as_deref() {
            if !self.tracks.iter().any(|t| t.song_id == nuid) {
                self.next_up_song_id = None;
                self.next_up_copy_inserted = false;
            }
        }
    }

    /// Remove the track at `index` (both `tracks` and the frozen `filter_backup`,
    /// so a later restore does not resurrect it), fixing the current index and
    /// clearing a next-up marker whose target was removed.
    pub fn remove_at(&mut self, index: usize) {
        if index >= self.tracks.len() {
            return;
        }
        let removed = self.tracks.remove(index);
        let sid = removed.song_id.clone();

        if !sid.is_empty() {
            if self.next_up_song_id.as_deref() == Some(sid.as_str()) {
                self.next_up_song_id = None;
                self.next_up_copy_inserted = false;
            }
            if !self.filter_backup.is_empty() {
                if let Some(bi) = self.filter_backup.iter().position(|t| t.song_id == sid) {
                    self.filter_backup.remove(bi);
                    if let Some(bpi) = self.filter_backup_index.as_mut() {
                        if *bpi == bi {
                            if self.filter_backup.is_empty() {
                                self.filter_backup_index = None;
                            }
                        } else if bi < *bpi {
                            *bpi -= 1;
                        }
                    }
                }
            }
        }

        if let Some(pi) = self.index.as_mut() {
            if *pi == index {
                if self.tracks.is_empty() {
                    self.index = None;
                }
            } else if index < *pi {
                *pi -= 1;
            }
        }
    }

    /// Freeze the queue on a title/artist filter (home panel + tmplayer share
    /// this single state). The filtered result becomes `tracks`; the full list
    /// is kept in `filter_backup` only on the first freeze, so repeated filters
    /// narrow further while restore always returns to the original list.
    pub fn apply_filter(&mut self, query: &str, current_song_id: Option<&str>) {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return;
        }
        if !self.filter_frozen {
            self.filter_backup = self.tracks.clone();
            self.filter_backup_index = self.index;
        }
        let filtered: Vec<PlaybackTrack> = self
            .tracks
            .iter()
            .filter(|t| {
                t.title.to_lowercase().contains(&q) || t.artist.to_lowercase().contains(&q)
            })
            .cloned()
            .collect();
        self.index = current_song_id.and_then(|sid| filtered.iter().position(|t| t.song_id == sid));
        self.tracks = filtered;
        self.filter_frozen = true;
    }

    /// Undo a frozen filter: restore the full queue (`filter_backup`).
    pub fn restore_filter(&mut self, current_song_id: Option<&str>) {
        let backup = std::mem::take(&mut self.filter_backup);
        let backup_index = self.filter_backup_index.take();
        if backup.is_empty() && backup_index.is_none() {
            self.filter_frozen = false;
            return;
        }
        self.tracks = backup;
        self.index = current_song_id
            .and_then(|sid| self.tracks.iter().position(|t| t.song_id == sid))
            .or(backup_index);
        self.filter_frozen = false;
    }

    pub fn clear_filter(&mut self) {
        self.filter_frozen = false;
        self.filter_backup.clear();
        self.filter_backup_index = None;
    }
}

impl HomeSidebarState {
    fn section_memory(&self, section: HomeSidebarSection) -> usize {
        match section {
            HomeSidebarSection::Created => self.created_focused_index,
            HomeSidebarSection::Collected => self.collected_focused_index,
            HomeSidebarSection::LocalLibrary => self.local_focused_index,
        }
    }

    fn set_section_memory(&mut self, section: HomeSidebarSection, index: usize) {
        match section {
            HomeSidebarSection::Created => {
                self.created_focused_index = index;
            }
            HomeSidebarSection::Collected => {
                self.collected_focused_index = index;
            }
            HomeSidebarSection::LocalLibrary => {
                self.local_focused_index = index;
            }
        }
    }

    pub fn section_scroll_offset(&self, section: HomeSidebarSection) -> usize {
        match section {
            HomeSidebarSection::Created => self.created_scroll_offset,
            HomeSidebarSection::Collected => self.collected_scroll_offset,
            HomeSidebarSection::LocalLibrary => self.local_scroll_offset,
        }
    }

    pub fn set_section_scroll_offset(&mut self, section: HomeSidebarSection, offset: usize) {
        match section {
            HomeSidebarSection::Created => {
                self.created_scroll_offset = offset;
            }
            HomeSidebarSection::Collected => {
                self.collected_scroll_offset = offset;
            }
            HomeSidebarSection::LocalLibrary => {
                self.local_scroll_offset = offset;
            }
        }
    }

    fn sync_memory_from_current(&mut self) {
        self.set_section_memory(self.focused_section, self.focused_index);
    }

    fn section_len(&self, section: HomeSidebarSection) -> usize {
        match section {
            HomeSidebarSection::Created => self.created_playlists.len(),
            HomeSidebarSection::Collected => self.collected_playlists.len(),
            HomeSidebarSection::LocalLibrary => self.local_dirs.len() + 2,
        }
    }

    pub fn clamp_focus(&mut self) {
        let created_len = self.created_playlists.len();
        let collected_len = self.collected_playlists.len();

        self.created_focused_index = if created_len == 0 {
            0
        } else {
            self.created_focused_index
                .min(created_len.saturating_sub(1))
        };
        self.collected_focused_index = if collected_len == 0 {
            0
        } else {
            self.collected_focused_index
                .min(collected_len.saturating_sub(1))
        };
        let local_len = self.local_dirs.len() + 2;
        self.local_focused_index = self.local_focused_index.min(local_len.saturating_sub(1));

        if created_len == 0 && collected_len == 0 {
            match self.focused_section {
                HomeSidebarSection::Created | HomeSidebarSection::Collected => {
                    self.focused_section = HomeSidebarSection::LocalLibrary;
                }
                HomeSidebarSection::LocalLibrary => {}
            }
            self.focused_index = self.section_memory(self.focused_section);

            let created_max_start = created_len.saturating_sub(1);
            let collected_max_start = collected_len.saturating_sub(1);
            self.created_scroll_offset = self.created_scroll_offset.min(created_max_start);
            self.collected_scroll_offset = self.collected_scroll_offset.min(collected_max_start);
            return;
        }

        match self.focused_section {
            HomeSidebarSection::Created if created_len == 0 => {
                self.focused_section = HomeSidebarSection::Collected;
            }
            HomeSidebarSection::Collected if collected_len == 0 => {
                self.focused_section = HomeSidebarSection::LocalLibrary;
            }
            HomeSidebarSection::LocalLibrary => {}
            _ => {}
        }

        self.focused_index = self.section_memory(self.focused_section);

        let created_max_start = created_len.saturating_sub(1);
        let collected_max_start = collected_len.saturating_sub(1);
        self.created_scroll_offset = self.created_scroll_offset.min(created_max_start);
        self.collected_scroll_offset = self.collected_scroll_offset.min(collected_max_start);
    }

    pub fn reset_focus(&mut self) {
        self.created_focused_index = 0;
        self.collected_focused_index = 0;
        self.created_scroll_offset = 0;
        self.collected_scroll_offset = 0;
        self.focused_section = if !self.created_playlists.is_empty() {
            HomeSidebarSection::Created
        } else if !self.collected_playlists.is_empty() {
            HomeSidebarSection::Collected
        } else {
            HomeSidebarSection::LocalLibrary
        };
        self.focused_index = 0;
        self.clamp_focus();
    }

    pub fn focus_next(&mut self) {
        let len = self.section_len(self.focused_section);
        if len == 0 {
            return;
        }
        self.focused_index = (self.focused_index + 1) % len;
        self.sync_memory_from_current();
    }

    pub fn focus_prev(&mut self) {
        let len = self.section_len(self.focused_section);
        if len == 0 {
            return;
        }
        self.focused_index = if self.focused_index == 0 {
            len - 1
        } else {
            self.focused_index - 1
        };
        self.sync_memory_from_current();
    }

    pub fn switch_section_prev(&mut self) {
        self.sync_memory_from_current();
        self.focused_section = match self.focused_section {
            HomeSidebarSection::Created => HomeSidebarSection::LocalLibrary,
            HomeSidebarSection::Collected => HomeSidebarSection::Created,
            HomeSidebarSection::LocalLibrary => HomeSidebarSection::Collected,
        };
        self.clamp_focus();
    }

    pub fn switch_section_next(&mut self) {
        self.sync_memory_from_current();
        self.focused_section = match self.focused_section {
            HomeSidebarSection::Created => HomeSidebarSection::Collected,
            HomeSidebarSection::Collected => HomeSidebarSection::LocalLibrary,
            HomeSidebarSection::LocalLibrary => HomeSidebarSection::Created,
        };
        self.clamp_focus();
    }

    pub fn set_focus(&mut self, section: HomeSidebarSection, index: usize) {
        self.sync_memory_from_current();
        self.focused_section = section;
        self.focused_index = index;
        self.sync_memory_from_current();
        self.clamp_focus();
    }

    pub fn focused_playlist(&self) -> Option<&HomeSidebarPlaylist> {
        match self.focused_section {
            HomeSidebarSection::Created => self.created_playlists.get(self.focused_index),
            HomeSidebarSection::Collected => self.collected_playlists.get(self.focused_index),
            HomeSidebarSection::LocalLibrary => None,
        }
    }

    pub fn is_visible(&self) -> bool {
        self.expanded || self.anim_progress > 0.0
    }
}

#[derive(Debug, Clone)]
pub struct PlaylistTrack {
    pub kind: PlaylistTrackKind,
    pub id: Option<String>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_url: Option<String>,
    pub duration_ms: i64,
    pub duration: String,
    pub file_name: Option<String>,
    pub file_size: Option<u64>,
    pub fee: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistTrackKind {
    Song,
    Album,
    Ep,
    Single,
}

#[derive(Clone)]
pub struct SearchItem {
    pub left_label: String,
    pub right_label: String,
    pub type_tag: Option<String>,
    pub song_id: Option<String>,
    pub album_id: Option<String>,
    pub playlist_id: Option<String>,
    pub artist_id: Option<String>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub cover_url: Option<String>,
    pub duration_ms: Option<i64>,
    pub fee: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchFilter {
    Single,
    SongId,
    Album,
    Author,
    Playlist,
}

impl SearchFilter {
    fn search_type(self) -> i32 {
        match self {
            Self::Single => 1,
            Self::SongId => 1,
            Self::Album => 10,
            Self::Author => 100,
            Self::Playlist => 1000,
        }
    }

    fn display_name(self) -> &'static str {
        match self {
            Self::Single => "单曲",
            Self::SongId => "单曲",
            Self::Album => "专辑",
            Self::Author => "作者",
            Self::Playlist => "歌单",
        }
    }
}

pub struct SearchState {
    pub query: String,
    pub focused_idx: usize,
    pub results: Vec<SearchItem>,
    pub status_line: String,
    pub filter: SearchFilter,
    pub next_offset: usize,
    pub has_more: bool,
    pub scroll_offset: usize,
    pub visible_rows: usize,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            query: String::new(),
            focused_idx: 0,
            results: Vec::new(),
            status_line: "输入关键词后按 Enter 搜索".to_string(),
            filter: SearchFilter::Single,
            next_offset: 0,
            has_more: false,
            scroll_offset: 0,
            visible_rows: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudMatchMode {
    Correct,
    Upload,
    MetadataWrite,
    MetadataMatch,
}

pub struct CloudMatchState {
    pub active: bool,
    pub focused_idx: usize,
    pub scroll_offset: usize,
    pub visible_rows: usize,
    pub results: Vec<SearchItem>,
    pub cloud_song_id: Option<String>,
    pub query: String,
    pub status_line: String,
    pub mode: CloudMatchMode,
    pub pending_local_file: Option<PathBuf>,
    pub pending_local_title: String,
    pub pending_local_artist: String,
    pub pending_local_duration_ms: i64,
    pub total_results: usize,
}

impl Default for CloudMatchState {
    fn default() -> Self {
        Self {
            active: false,
            focused_idx: 0,
            scroll_offset: 0,
            visible_rows: 1,
            results: Vec::new(),
            cloud_song_id: None,
            query: String::new(),
            status_line: String::new(),
            mode: CloudMatchMode::Correct,
            pending_local_file: None,
            pending_local_title: String::new(),
            pending_local_artist: String::new(),
            pending_local_duration_ms: 0,
            total_results: 0,
        }
    }
}

/// 云盘纠错目标（当前被纠正的云盘曲目）。
#[derive(Debug, Clone)]
pub struct UCloudTarget {
    pub track: PlaybackTrack,
}

/// 本地上传目标（当前待上传的本地曲目）。
#[derive(Debug, Clone)]
pub struct ULocalTarget {
    pub track: PlaybackTrack,
}

/// U 键二选一菜单目标。
#[derive(Debug, Clone)]
pub enum UTarget {
    Cloud(UCloudTarget),
    Local(ULocalTarget),
}

/// U 键二选一菜单（默认搜索匹配 / 按歌曲ID匹配）。
#[derive(Debug, Clone)]
pub struct UChoice {
    pub target: UTarget,
    pub focused: usize,
}

/// U 键按ID匹配的 ID 输入态。
#[derive(Debug, Clone)]
pub struct UIdInput {
    pub target: UTarget,
    pub buf: String,
}

/// U 键按ID匹配的比较确认态（原曲 vs 匹配曲）。
#[derive(Clone)]
pub struct UCompare {
    pub target: UTarget,
    pub matched: SearchItem,
}

impl CloudMatchState {
    fn visible_len(&self) -> usize {
        self.results.len()
    }

    fn max_scroll_offset(&self) -> usize {
        self.visible_len().saturating_sub(self.visible_rows.max(1))
    }

    pub fn effective_scroll_offset(&self) -> usize {
        self.scroll_offset.min(self.max_scroll_offset())
    }

    fn ensure_focus_visible(&mut self) {
        let len = self.visible_len();
        if len == 0 {
            self.focused_idx = 0;
            self.scroll_offset = 0;
            return;
        }

        self.focused_idx = self.focused_idx.min(len - 1);
        if self.focused_idx < self.scroll_offset {
            self.scroll_offset = self.focused_idx;
        } else {
            let bottom = self
                .scroll_offset
                .saturating_add(self.visible_rows.max(1).saturating_sub(1));
            if self.focused_idx > bottom {
                self.scroll_offset = self
                    .focused_idx
                    .saturating_add(1)
                    .saturating_sub(self.visible_rows.max(1));
            }
        }
    }

    pub fn set_visible_rows(&mut self, visible_rows: usize) {
        self.visible_rows = visible_rows.max(1);
        self.ensure_focus_visible();
    }
}

pub struct LocalLibraryState {
    pub library: LocalLibrary,
    pub focused_idx: usize,
    pub scroll_offset: usize,
    pub visible_rows: usize,
    pub status_line: String,
    pub library_dir: Option<PathBuf>,
    pub search_query: String,
    pub filtered_indices: Vec<usize>,
    pub search_active: bool,
    pub sort_mode: ListSortMode,
    pub sort_direction: ListSortDirection,
    pub cover: CoverFetchState,
    pub cover_path: Option<PathBuf>,
    pub delete_confirm: Option<usize>,
}

impl Default for LocalLibraryState {
    fn default() -> Self {
        Self {
            library: LocalLibrary::new(),
            focused_idx: 0,
            scroll_offset: 0,
            visible_rows: 1,
            status_line: "按 Enter 选择目录后扫描".to_string(),
            library_dir: None,
            search_query: String::new(),
            filtered_indices: Vec::new(),
            search_active: false,
            sort_mode: ListSortMode::Default,
            sort_direction: ListSortDirection::Ascending,
            cover: CoverFetchState::default(),
            cover_path: None,
            delete_confirm: None,
        }
    }
}

impl LocalLibraryState {
    pub fn visible_len(&self) -> usize {
        self.filtered_indices.len()
    }

    pub fn visible_track(&self, index: usize) -> Option<&LocalTrack> {
        self.filtered_indices
            .get(index)
            .and_then(|&i| self.library.tracks.get(i))
    }

    pub fn actual_index(&self, visible_idx: usize) -> Option<usize> {
        self.filtered_indices.get(visible_idx).copied()
    }

    pub fn is_empty(&self) -> bool {
        self.visible_len() == 0
    }

    pub fn set_visible_rows(&mut self, visible_rows: usize) {
        self.visible_rows = visible_rows.max(1);
        self.ensure_focus_visible();
    }

    fn max_scroll_offset(&self) -> usize {
        self.visible_len().saturating_sub(self.visible_rows.max(1))
    }

    pub fn effective_scroll_offset(&self) -> usize {
        self.scroll_offset.min(self.max_scroll_offset())
    }

    fn ensure_focus_visible(&mut self) {
        let len = self.visible_len();
        if len == 0 {
            self.focused_idx = 0;
            self.scroll_offset = 0;
            return;
        }

        self.focused_idx = self.focused_idx.min(len - 1);
        if self.focused_idx < self.scroll_offset {
            self.scroll_offset = self.focused_idx;
        } else {
            let bottom = self
                .scroll_offset
                .saturating_add(self.visible_rows.max(1).saturating_sub(1));
            if self.focused_idx > bottom {
                self.scroll_offset = self
                    .focused_idx
                    .saturating_add(1)
                    .saturating_sub(self.visible_rows.max(1));
            }
        }
    }

    pub fn set_focus(&mut self, index: usize) {
        let len = self.visible_len();
        if len == 0 {
            self.focused_idx = 0;
            self.scroll_offset = 0;
            return;
        }

        self.focused_idx = index.min(len - 1);
        self.ensure_focus_visible();
    }

    pub fn focus_next(&mut self) -> bool {
        let len = self.visible_len();
        if len == 0 || self.focused_idx + 1 >= len {
            return false;
        }

        self.focused_idx += 1;
        self.ensure_focus_visible();
        true
    }

    pub fn focus_prev(&mut self) -> bool {
        if self.focused_idx == 0 {
            return false;
        }

        self.focused_idx -= 1;
        self.ensure_focus_visible();
        true
    }

    pub fn sorted_indices(&self, flags: &[(bool, bool, bool)]) -> Vec<usize> {
        use std::cmp::Ordering;
        let mut order: Vec<usize> = (0..self.library.tracks.len()).collect();
        if self.sort_mode == ListSortMode::Default {
            return order;
        }
        let ordering = |ord: Ordering| match self.sort_direction {
            ListSortDirection::Ascending => ord,
            ListSortDirection::Descending => ord.reverse(),
        };
        order.sort_by(|&a, &b| {
            let ta = &self.library.tracks[a];
            let tb = &self.library.tracks[b];
            let ord = match self.sort_mode {
                ListSortMode::Title => ta.title.to_lowercase().cmp(&tb.title.to_lowercase()),
                ListSortMode::Artist => ta.artist.to_lowercase().cmp(&tb.artist.to_lowercase()),
                ListSortMode::Album => ta.album.to_lowercase().cmp(&tb.album.to_lowercase()),
                ListSortMode::Duration => ta.duration_ms.cmp(&tb.duration_ms),
                ListSortMode::Added => ta.added.cmp(&tb.added),
                ListSortMode::Modified => ta.mtime.cmp(&tb.mtime),
                ListSortMode::Liked => flags[a].0.cmp(&flags[b].0),
            ListSortMode::Cloud => flags[a].1.cmp(&flags[b].1),
            ListSortMode::Bitrate => ta.bitrate_kbps.cmp(&tb.bitrate_kbps),
            ListSortMode::Downloaded => Ordering::Equal,
                ListSortMode::Default => Ordering::Equal,
            };
            ordering(ord)
        });
        order
    }

    pub fn apply_sort(
        &mut self,
        mode: ListSortMode,
        direction: ListSortDirection,
        flags: &[(bool, bool, bool)],
    ) {
        self.sort_mode = mode;
        self.sort_direction = direction;
        self.rebuild_visible(flags);
    }

    pub fn rebuild_visible(&mut self, flags: &[(bool, bool, bool)]) {
        let lower = self.search_query.trim().to_lowercase();
        if lower.is_empty() {
            self.filtered_indices = self.sorted_indices(flags);
        } else {
            self.filtered_indices = self
                .sorted_indices(flags)
                .into_iter()
                .filter(|&i| {
                    let t = &self.library.tracks[i];
                    t.title.to_lowercase().contains(&lower)
                        || t.artist.to_lowercase().contains(&lower)
                        || t.album.to_lowercase().contains(&lower)
                })
                .collect();
        }
        self.ensure_focus_visible();
    }

    pub fn perform_search(&mut self, query: &str, flags: &[(bool, bool, bool)]) {
        self.search_query = query.to_string();
        self.search_active = !query.is_empty();
        self.focused_idx = 0;
        self.scroll_offset = 0;
        self.rebuild_visible(flags);
    }

    pub fn clear_search(&mut self, flags: &[(bool, bool, bool)]) {
        self.search_query.clear();
        self.search_active = false;
        self.focused_idx = 0;
        self.scroll_offset = 0;
        self.rebuild_visible(flags);
    }
}

impl SearchState {
    fn max_scroll_offset(&self) -> usize {
        self.results.len().saturating_sub(self.visible_rows.max(1))
    }

    fn clamp_scroll_offset(&mut self) {
        self.scroll_offset = self.scroll_offset.min(self.max_scroll_offset());
    }

    fn ensure_focus_visible(&mut self) {
        if self.results.is_empty() {
            self.focused_idx = 0;
            self.scroll_offset = 0;
            return;
        }

        self.focused_idx = self.focused_idx.min(self.results.len() - 1);
        if self.focused_idx < self.scroll_offset {
            self.scroll_offset = self.focused_idx;
        } else {
            let bottom = self
                .scroll_offset
                .saturating_add(self.visible_rows.max(1).saturating_sub(1));
            if self.focused_idx > bottom {
                self.scroll_offset = self
                    .focused_idx
                    .saturating_add(1)
                    .saturating_sub(self.visible_rows.max(1));
            }
        }

        self.clamp_scroll_offset();
    }

    pub fn set_visible_rows(&mut self, visible_rows: usize) {
        self.visible_rows = visible_rows.max(1);
        self.ensure_focus_visible();
    }

    pub fn effective_scroll_offset(&self) -> usize {
        self.scroll_offset.min(self.max_scroll_offset())
    }

    pub fn set_focus(&mut self, index: usize) {
        if self.results.is_empty() {
            self.focused_idx = 0;
            self.scroll_offset = 0;
            return;
        }

        self.focused_idx = index.min(self.results.len() - 1);
        self.ensure_focus_visible();
    }

    pub fn focus_next(&mut self) -> bool {
        if self.results.is_empty() || self.focused_idx + 1 >= self.results.len() {
            return false;
        }

        let bottom = self
            .scroll_offset
            .saturating_add(self.visible_rows.max(1).saturating_sub(1));
        let is_bottom_edge = self.focused_idx >= bottom;

        self.focused_idx += 1;
        if is_bottom_edge {
            self.scroll_offset = self
                .scroll_offset
                .saturating_add(1)
                .min(self.max_scroll_offset());
        }
        self.ensure_focus_visible();
        true
    }

    pub fn focus_prev(&mut self) -> bool {
        if self.results.is_empty() || self.focused_idx == 0 {
            return false;
        }

        let is_top_edge = self.focused_idx == self.scroll_offset;
        self.focused_idx -= 1;
        if is_top_edge && self.scroll_offset > 0 {
            self.scroll_offset -= 1;
        }
        self.ensure_focus_visible();
        true
    }

    pub fn set_results(&mut self, results: Vec<SearchItem>) {
        self.results = results;
        self.focused_idx = 0;
        self.next_offset = self.results.len();
        self.has_more = self.results.len() >= SEARCH_RESULT_PAGE_SIZE;
        self.scroll_offset = 0;
        self.ensure_focus_visible();
    }

    pub fn append_results(&mut self, mut results: Vec<SearchItem>) -> usize {
        let added = results.len();
        self.results.append(&mut results);
        self.next_offset = self.results.len();
        self.has_more = added >= SEARCH_RESULT_PAGE_SIZE;
        self.clamp_scroll_offset();
        added
    }
}

#[derive(Clone)]
pub struct PlaylistState {
    pub id: Option<String>,
    pub title: String,
    pub artist: String,
    pub description: String,
    pub cover: CoverFetchState,
    pub focused_idx: usize,
    pub scroll_offset: usize,
    pub visible_rows: usize,
    pub tracks: Vec<PlaylistTrack>,
    pub all_tracks: Vec<PlaylistTrack>,
    pub filter_query: String,
    pub sort_mode: ListSortMode,
    pub sort_direction: ListSortDirection,
    pub is_online_playlist: bool,
    pub is_user_playlist: bool,
    pub collect_confirm: bool,
    pub delete_confirm: Option<usize>,
}

impl Default for PlaylistState {
    fn default() -> Self {
        Self {
            id: None,
            title: "歌单详情".to_string(),
            artist: "网易云音乐".to_string(),
            description: "从主页进入歌单后加载真实数据。".to_string(),
            cover: CoverFetchState::default(),
            focused_idx: 0,
            scroll_offset: 0,
            visible_rows: 1,
            tracks: Vec::new(),
            all_tracks: Vec::new(),
            filter_query: String::new(),
            sort_mode: ListSortMode::Default,
            sort_direction: ListSortDirection::Ascending,
            is_online_playlist: false,
            is_user_playlist: false,
            collect_confirm: false,
            delete_confirm: None,
        }
    }
}

impl PlaylistState {
    fn max_scroll_offset(&self) -> usize {
        self.tracks.len().saturating_sub(self.visible_rows.max(1))
    }

    fn clamp_scroll_offset(&mut self) {
        self.scroll_offset = self.scroll_offset.min(self.max_scroll_offset());
    }

    fn ensure_focus_visible(&mut self) {
        if self.tracks.is_empty() {
            self.focused_idx = 0;
            self.scroll_offset = 0;
            return;
        }

        self.focused_idx = self.focused_idx.min(self.tracks.len() - 1);
        if self.focused_idx < self.scroll_offset {
            self.scroll_offset = self.focused_idx;
        } else {
            let bottom = self
                .scroll_offset
                .saturating_add(self.visible_rows.max(1).saturating_sub(1));
            if self.focused_idx > bottom {
                self.scroll_offset = self
                    .focused_idx
                    .saturating_add(1)
                    .saturating_sub(self.visible_rows.max(1));
            }
        }

        self.clamp_scroll_offset();
    }

    pub fn set_visible_rows(&mut self, visible_rows: usize) {
        self.visible_rows = visible_rows.max(1);
        self.ensure_focus_visible();
    }

    pub fn effective_scroll_offset(&self) -> usize {
        self.scroll_offset.min(self.max_scroll_offset())
    }

    pub fn set_focus(&mut self, index: usize) {
        if self.tracks.is_empty() {
            self.focused_idx = 0;
            self.scroll_offset = 0;
            return;
        }

        self.focused_idx = index.min(self.tracks.len() - 1);
        self.ensure_focus_visible();
    }

    pub fn set_tracks(&mut self, tracks: Vec<PlaylistTrack>, flags: &[(bool, bool, bool)]) {
        self.all_tracks = tracks.clone();
        self.tracks = tracks;
        self.filter_query.clear();
        self.apply_sort(self.sort_mode, self.sort_direction, flags);
    }

    pub fn apply_sort(
        &mut self,
        mode: ListSortMode,
        direction: ListSortDirection,
        flags: &[(bool, bool, bool)],
    ) {
        self.sort_mode = mode;
        self.sort_direction = direction;

        let mut base = self.all_tracks.clone();
        if mode != ListSortMode::Default {
            sort_tracks(&mut base, mode, direction, flags);
        }

        let q = self.filter_query.trim().to_lowercase();
        if q.is_empty() {
            self.tracks = base;
        } else {
            self.tracks = base
                .into_iter()
                .filter(|t| {
                    t.title.to_lowercase().contains(&q)
                        || t.artist.to_lowercase().contains(&q)
                })
                .collect();
        }
        self.set_focus(0);
    }

    pub fn focus_next(&mut self) -> bool {
        if self.tracks.is_empty() || self.focused_idx + 1 >= self.tracks.len() {
            return false;
        }

        let bottom = self
            .scroll_offset
            .saturating_add(self.visible_rows.max(1).saturating_sub(1));
        let is_bottom_edge = self.focused_idx >= bottom;

        self.focused_idx += 1;
        if is_bottom_edge {
            self.scroll_offset = self
                .scroll_offset
                .saturating_add(1)
                .min(self.max_scroll_offset());
        }
        self.ensure_focus_visible();
        true
    }

    pub fn focus_prev(&mut self) -> bool {
        if self.tracks.is_empty() || self.focused_idx == 0 {
            return false;
        }

        let is_top_edge = self.focused_idx == self.scroll_offset;
        self.focused_idx -= 1;
        if is_top_edge && self.scroll_offset > 0 {
            self.scroll_offset -= 1;
        }
        self.ensure_focus_visible();
        true
    }

    pub fn page_down(&mut self) -> bool {
        if self.tracks.is_empty() {
            return false;
        }
        let step = 50.min(self.tracks.len().saturating_sub(self.focused_idx + 1));
        if step == 0 {
            return false;
        }
        self.focused_idx += step;
        self.ensure_focus_visible();
        true
    }

    pub fn page_up(&mut self) -> bool {
        if self.tracks.is_empty() || self.focused_idx == 0 {
            return false;
        }
        let step = 50.min(self.focused_idx);
        self.focused_idx -= step;
        self.ensure_focus_visible();
        true
    }

    pub fn focus_first(&mut self) -> bool {
        if self.tracks.is_empty() || self.focused_idx == 0 {
            return false;
        }
        self.focused_idx = 0;
        self.scroll_offset = 0;
        self.ensure_focus_visible();
        true
    }

    pub fn focus_last(&mut self) -> bool {
        if self.tracks.is_empty() {
            return false;
        }
        self.focused_idx = self.tracks.len() - 1;
        self.ensure_focus_visible();
        true
    }
}

fn sort_tracks(
    tracks: &mut Vec<PlaylistTrack>,
    mode: ListSortMode,
    direction: ListSortDirection,
    flags: &[(bool, bool, bool)],
) {
    use std::cmp::Ordering;
    let ordering = |ord: Ordering| match direction {
        ListSortDirection::Ascending => ord,
        ListSortDirection::Descending => ord.reverse(),
    };
    match mode {
        ListSortMode::Title => {
            tracks.sort_by(|a, b| ordering(a.title.to_lowercase().cmp(&b.title.to_lowercase())))
        }
        ListSortMode::Artist => {
            tracks.sort_by(|a, b| ordering(a.artist.to_lowercase().cmp(&b.artist.to_lowercase())))
        }
        ListSortMode::Album => {
            tracks.sort_by(|a, b| ordering(a.album.to_lowercase().cmp(&b.album.to_lowercase())))
        }
        ListSortMode::Duration => tracks.sort_by(|a, b| ordering(a.duration_ms.cmp(&b.duration_ms))),
        ListSortMode::Liked | ListSortMode::Cloud | ListSortMode::Downloaded => {
            let key = |i: usize| match mode {
                ListSortMode::Liked => flags[i].0,
                ListSortMode::Cloud => flags[i].1,
                _ => flags[i].2,
            };
            let mut indices: Vec<usize> = (0..tracks.len()).collect();
            indices.sort_by(|&a, &b| ordering(key(a).cmp(&key(b))));
            let old = std::mem::take(tracks);
            *tracks = indices.into_iter().map(|i| old[i].clone()).collect();
        }
        ListSortMode::Default | ListSortMode::Added | ListSortMode::Modified | ListSortMode::Bitrate => {}
    }
}

pub(crate) fn normalize_match_key(s: &str) -> String {
    let s = s.to_lowercase();
    // Normalize brackets
    let s: String = s.chars().map(|c| match c { '（' | '【' => '(', '）' | '】' => ')', '—' | '–' => '-', _ => c }).collect();
    // Remove parenthesized content matching common qualifier keywords
    let mut result = String::new();
    let mut depth = 0i32;
    let mut buf = String::new();
    let qualifiers = ["live", "remaster", "remix", "edit", "version", "mix", "ver", "acoustic", "demo", "bonus", "track", "single", "mono", "stereo", "instrumental", "karaoke", "radio", "original", "explicit", "clean", "feat", "ft"];
    for ch in s.chars() {
        match ch {
            '(' => { depth += 1; if depth == 1 { buf.clear(); } else { buf.push(ch); } }
            ')' => {
                if depth == 1 {
                    let inner = buf.trim().to_lowercase();
                    let has_qualifier = qualifiers.iter().any(|q| {
                        let words: Vec<&str> = inner.split_whitespace().collect();
                        words.first().map_or(false, |w| {
                            let w = w.trim_end_matches('.');
                            w == *q
                        })
                    });
                    if !has_qualifier {
                        result.push('(');
                        result.push_str(&buf);
                        result.push(')');
                    }
                } else {
                    if depth > 0 { buf.push(ch); }
                }
                depth = depth.saturating_sub(1);
                if depth == 0 { buf.clear(); }
            }
            _ => {
                if depth > 0 { buf.push(ch); }
                else { result.push(ch); }
            }
        }
    }
    // Remove remaining feat. patterns (not in parens)
    let result = result.replace("feat.", "").replace("ft.", "").replace("featuring", "").replace("feat ", "");
    // Remove punctuation except spaces
    let result: String = result.chars().filter(|c| c.is_alphanumeric() || c.is_whitespace()).collect();
    // Collapse whitespace
    let result: Vec<&str> = result.split_whitespace().collect();
    result.join(" ")
}

/// Split an artist string on common multi-artist separators and normalize each
/// token. `"A / B"` / `"A、B"` / `"A & B"` / `"A,B"` → `["a", "b"]`; a single
/// artist `"A"` → `["a"]`. Empty tokens are dropped.
fn normalized_artist_tokens(artist: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for part in artist.split(['/', '、', ',', '，', '&', ';', '；']) {
        let norm = normalize_match_key(part);
        if !norm.is_empty() && !tokens.contains(&norm) {
            tokens.push(norm);
        }
    }
    tokens
}

/// Key for local-copy matching. The artist is normalized token-by-token and
/// sorted, so the artist count must strictly match: `"A / B"` only matches a
/// local copy also tagged with two artists (`a;b`), never a single-artist one.
pub(crate) fn local_copy_key(title: &str, artist: &str) -> String {
    let mut toks = normalized_artist_tokens(artist);
    toks.sort();
    toks.dedup();
    format!("{}|{}", normalize_match_key(title), toks.join(";"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthorTileKind {
    HotSong,
    Album,
    Ep,
    Single,
}

pub struct AuthorTile {
    pub kind: AuthorTileKind,
    pub title: String,
    pub subtitle: String,
    pub cover: CoverFetchState,
}

impl AuthorTile {
    fn placeholder() -> Self {
        Self {
            kind: AuthorTileKind::Album,
            title: "暂无内容".to_string(),
            subtitle: "No content".to_string(),
            cover: CoverFetchState::default(),
        }
    }

    fn from_album(
        api: &ApiState,
        title: String,
        subtitle: String,
        cover_url: Option<String>,
        kind: AuthorTileKind,
    ) -> Self {
        let mut cover = CoverFetchState::default();
        cover_url.map(|x| cover.load(api.clone(), x));
        Self {
            kind,
            title,
            subtitle,
            cover,
        }
    }
}

pub struct AuthorState {
    pub id: Option<String>,
    pub title: String,
    pub artist: String,
    pub description: String,
    pub cover: CoverFetchState,
    pub focused_idx: usize,
    pub columns: usize,
    pub scroll_row_offset: usize,
    pub visible_rows: usize,
    pub tiles: Vec<AuthorTile>,
    pub hot_songs: Vec<PlaylistTrack>,
    pub albums: Vec<PlaylistTrack>,
    pub eps: Vec<PlaylistTrack>,
    pub singles: Vec<PlaylistTrack>,
}

impl Default for AuthorState {
    fn default() -> Self {
        Self {
            id: None,
            title: "作者页".to_string(),
            artist: "网易云音乐".to_string(),
            description: "从搜索结果进入作者页后加载真实数据。".to_string(),
            cover: CoverFetchState::default(),
            focused_idx: 0,
            columns: 1,
            scroll_row_offset: 0,
            visible_rows: 1,
            tiles: vec![AuthorTile::placeholder()],
            hot_songs: Vec::new(),
            albums: Vec::new(),
            eps: Vec::new(),
            singles: Vec::new(),
        }
    }
}

impl AuthorState {
    fn total_rows(&self) -> usize {
        if self.tiles.is_empty() {
            0
        } else {
            (self.tiles.len() - 1) / self.columns.max(1) + 1
        }
    }

    fn max_scroll_row_offset(&self) -> usize {
        self.total_rows().saturating_sub(self.visible_rows.max(1))
    }

    fn clamp_scroll_row_offset(&mut self) {
        self.scroll_row_offset = self.scroll_row_offset.min(self.max_scroll_row_offset());
    }

    fn ensure_focus_visible(&mut self) {
        if self.tiles.is_empty() {
            self.focused_idx = 0;
            self.scroll_row_offset = 0;
            return;
        }

        self.focused_idx = self.focused_idx.min(self.tiles.len() - 1);
        let focused_row = self.focused_idx / self.columns.max(1);
        if focused_row < self.scroll_row_offset {
            self.scroll_row_offset = focused_row;
        } else {
            let bottom_row = self
                .scroll_row_offset
                .saturating_add(self.visible_rows.max(1).saturating_sub(1));
            if focused_row > bottom_row {
                self.scroll_row_offset = focused_row
                    .saturating_add(1)
                    .saturating_sub(self.visible_rows.max(1));
            }
        }

        self.clamp_scroll_row_offset();
    }

    pub fn set_tiles(&mut self, mut tiles: Vec<AuthorTile>) {
        if tiles.is_empty() {
            tiles.push(AuthorTile::placeholder());
        }
        self.tiles = tiles;
        self.focused_idx = 0;
        self.scroll_row_offset = 0;
        self.ensure_focus_visible();
    }

    pub fn set_columns(&mut self, columns: usize) {
        self.columns = columns.max(1);
        self.ensure_focus_visible();
    }

    pub fn set_visible_rows(&mut self, visible_rows: usize) {
        self.visible_rows = visible_rows.max(1);
        self.ensure_focus_visible();
    }

    pub fn effective_scroll_row_offset(&self) -> usize {
        self.scroll_row_offset.min(self.max_scroll_row_offset())
    }

    pub fn set_focus(&mut self, index: usize) {
        if self.tiles.is_empty() {
            self.focused_idx = 0;
            self.scroll_row_offset = 0;
            return;
        }

        self.focused_idx = index.min(self.tiles.len() - 1);
        self.ensure_focus_visible();
    }

    pub fn focus_next(&mut self) -> bool {
        if self.tiles.is_empty() {
            return false;
        }

        self.focused_idx = if self.focused_idx + 1 < self.tiles.len() {
            self.focused_idx + 1
        } else {
            0
        };
        self.ensure_focus_visible();
        true
    }

    pub fn focus_prev(&mut self) -> bool {
        if self.tiles.is_empty() {
            return false;
        }

        self.focused_idx = if self.focused_idx == 0 {
            self.tiles.len() - 1
        } else {
            self.focused_idx - 1
        };
        self.ensure_focus_visible();
        true
    }

    pub fn focus_left(&mut self) {
        self.focus_prev();
    }

    pub fn focus_right(&mut self) {
        self.focus_next();
    }

    pub fn focus_up(&mut self) -> bool {
        if self.tiles.is_empty() {
            return false;
        }

        let step = self.columns.max(1);
        if self.focused_idx < step {
            return false;
        }

        let focused_row = self.focused_idx / step;
        let is_top_edge = focused_row == self.scroll_row_offset;
        self.focused_idx -= step;
        if is_top_edge && self.scroll_row_offset > 0 {
            self.scroll_row_offset -= 1;
        }
        self.ensure_focus_visible();
        true
    }

    pub fn focus_down(&mut self) -> bool {
        if self.tiles.is_empty() {
            return false;
        }

        let step = self.columns.max(1);
        let target = self.focused_idx + step;
        if target >= self.tiles.len() {
            return false;
        }

        let focused_row = self.focused_idx / step;
        let bottom_edge_row = self
            .scroll_row_offset
            .saturating_add(self.visible_rows.max(1).saturating_sub(1));
        let is_bottom_edge = focused_row >= bottom_edge_row;
        self.focused_idx = target;
        if is_bottom_edge {
            self.scroll_row_offset = self
                .scroll_row_offset
                .saturating_add(1)
                .min(self.max_scroll_row_offset());
        }
        self.ensure_focus_visible();
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackRepeatMode {
    #[default]
    Sequence,
    Shuffle,
    LoopAll,
    LoopOne,
}

impl PlaybackRepeatMode {
    pub fn next(self) -> Self {
        match self {
            Self::Sequence => Self::Shuffle,
            Self::Shuffle => Self::LoopAll,
            Self::LoopAll => Self::LoopOne,
            Self::LoopOne => Self::Sequence,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackRuntimeState {
    Playing,
    Paused,
    #[default]
    Stopped,
}

#[derive(Debug, Clone)]
pub struct PlaybackTrack {
    pub song_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: i64,
    pub cover_url: Option<String>,
    pub cover: Option<Arc<Vec<u8>>>,
    pub lyrics: Option<Vec<LyricLine>>,
    pub is_local: bool,
    pub file_path: Option<PathBuf>,
    pub lrc_path: Option<PathBuf>,
    pub file_name: Option<String>,
    pub file_size: Option<u64>,
    pub bitrate_kbps: Option<u32>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u32>,
}

impl PlaybackTrack {
    fn from_playlist_track(track: &PlaylistTrack) -> Option<Self> {
        if track.kind != PlaylistTrackKind::Song {
            return None;
        }

        let song_id = track.id.as_ref()?.trim().to_string();
        if song_id.is_empty() {
            return None;
        }

        Some(Self {
            song_id,
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            duration_ms: track.duration_ms,
            cover_url: track.cover_url.clone(),
            cover: None,
            lyrics: None,
            is_local: false,
            file_path: None,
            lrc_path: None,
            file_name: track.file_name.clone(),
            file_size: track.file_size,
            bitrate_kbps: None,
            sample_rate: None,
            bit_depth: None,
        })
    }

    fn from_search_item(item: &SearchItem) -> Option<Self> {
        let song_id = item.song_id.as_ref()?.trim().to_string();
        if song_id.is_empty() {
            return None;
        }

        Some(Self {
            song_id,
            title: item
                .title
                .clone()
                .unwrap_or_else(|| item.left_label.clone()),
            artist: item
                .artist
                .clone()
                .unwrap_or_else(|| "Unknown Artist".to_string()),
            album: item
                .album
                .clone()
                .unwrap_or_else(|| "Unknown Album".to_string()),
            duration_ms: item.duration_ms.unwrap_or_default(),
            cover_url: item.cover_url.clone(),
            cover: None,
            lyrics: None,
            is_local: false,
            file_path: None,
            lrc_path: None,
            file_name: None,
            file_size: None,
            bitrate_kbps: None,
            sample_rate: None,
            bit_depth: None,
        })
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct HitRect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl HitRect {
    pub fn contains(self, col: u16, row: u16) -> bool {
        self.width > 0
            && self.height > 0
            && col >= self.x
            && col < self.x.saturating_add(self.width)
            && row >= self.y
            && row < self.y.saturating_add(self.height)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PlayerBarHitTargets {
    pub prev: Option<HitRect>,
    pub play_pause: Option<HitRect>,
    pub next: Option<HitRect>,
    pub mode: Option<HitRect>,
    pub like: Option<HitRect>,
    pub progress: Option<HitRect>,
    pub page_lyrics_toggle: Option<HitRect>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FullscreenHitTargets {
    pub progress: Option<HitRect>,
    pub volume: Option<HitRect>,
    pub prev: Option<HitRect>,
    pub play_pause: Option<HitRect>,
    pub next: Option<HitRect>,
    pub repeat: Option<HitRect>,
}

pub(crate) const FULLSCREEN_TRANSITION_SECS: f32 = 0.16;

#[derive(Debug, Clone, Copy)]
pub struct FullscreenTransition {
    pub opening: bool,
    pub started_at: Instant,
}

#[derive(Debug, Clone)]
pub struct FullscreenPlaybackSnapshot {
    pub now_playing: Option<PlaybackTrack>,
    pub now_playing_liked: bool,
    pub now_playing_in_cloud: bool,
    pub state: PlaybackRuntimeState,
    pub repeat_mode: PlaybackRepeatMode,
    pub position: Duration,
    pub lyrics_generation: u64,
}

#[derive(Debug, Clone)]
struct CoverFetchRequest {
    song_id: String,
    url: String,
}

#[derive(Debug, Clone)]
struct CoverFetchResult {
    song_id: String,
    url: String,
    bytes: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
struct LyricFetchRequest {
    song_id: String,
    is_local: bool,
    title: String,
    artist: String,
    duration_ms: i64,
    cookie: Option<String>,
}

#[derive(Debug, Clone)]
struct LyricFetchResult {
    song_id: String,
    resolved_song_id: Option<String>,
    lyrics: Option<Vec<LyricLine>>,
}

#[derive(Debug)]
pub(crate) struct CloudDiskFetchResult {
    pub(crate) items: Option<Vec<CloudItem>>,
    pub(crate) song_ids: HashSet<String>,
}

/// One local library track's online match result from the background matcher.
/// `key` is the local track's `song_id` (`local_*`); `song_id` is `None` when no
/// match was found (still cached so the track is not retried every scan).
/// `failed` is `true` when the search API was busy/errored and the match could
/// not be attempted properly — such results are not cached so they get retried.
#[derive(Debug)]
pub(crate) struct LocalMatchResult {
    pub key: String,
    pub song_id: Option<String>,
    pub failed: bool,
}

/// Background match outcome for a local track. `Matched(None)` means every search
/// returned a healthy (200) response but no candidate scored high enough;
/// `ApiFailed` means requests errored or were rate-limited (busy), so the caller
/// should retry rather than treating the track as unmatched.
pub(crate) enum LocalMatchOutcome {
    Matched(Option<(String, Option<String>, String, String, String)>),
    ApiFailed,
}


#[derive(Debug)]
pub(crate) struct CloudUploadResult {
    ok: bool,
    message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloudUploadStatus {
    Queued,
    Running(ncm_api::CloudUploadStage),
    Done,
    Failed,
}

#[derive(Debug)]
pub(crate) struct CloudUploadTask {
    pub id: u64,
    pub file_name: String,
    pub title: String,
    pub status: CloudUploadStatus,
    pub sent: u64,
    pub total: u64,
    pub message: String,
    /// Whether to keep the local downloaded file after a successful upload.
    pub keep_local: bool,
    /// Local destination path (for cleanup when keep_local is false).
    pub dest_path: Option<std::path::PathBuf>,
}

#[derive(Debug)]
pub(crate) enum CloudUploadEvent {
    Started { id: u64 },
    Stage { id: u64, stage: ncm_api::CloudUploadStage },
    Progress { id: u64, sent: u64, total: u64 },
    Finished { id: u64, ok: bool, message: String },
}

pub(crate) enum DetailInfoUpdate {
    CommentTotal(usize),
    RedCount(Option<i64>),
}

#[derive(Debug)]
pub(crate) struct CloudUploadRequest {
    pub id: u64,
    pub file_path: std::path::PathBuf,
    pub song_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: i64,
    pub uid: String,
}

#[derive(Debug)]
pub(crate) struct CloudUploadPanelState {
    pub open: bool,
    pub anim_progress: f32,
    pub selected: usize,
    pub scroll_offset: usize,
    pub active_tab: PanelTab,
}

impl Default for CloudUploadPanelState {
    fn default() -> Self {
        Self {
            open: false,
            anim_progress: 0.0,
            selected: 0,
            scroll_offset: 0,
            active_tab: PanelTab::Download,
        }
    }
}

impl CloudUploadPanelState {
    pub fn is_visible(&self) -> bool {
        self.open || self.anim_progress > 0.0
    }

    pub fn is_fully_open(&self) -> bool {
        self.open && self.anim_progress >= 0.999
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PanelTab {
    Download,
    Upload,
}

const DOWNLOAD_NAMING_PATTERNS: [&str; 3] = [
    "{artist} - {title}",
    "{title} - {artist}",
    "{title}",
];

const DOWNLOAD_ARTIST_SEPARATORS: [&str; 5] = ["_", ",", "-", "&", "、"];

pub(crate) fn download_naming_cycle(current: &str, delta: i32) -> String {
    let idx = DOWNLOAD_NAMING_PATTERNS
        .iter()
        .position(|p| *p == current)
        .unwrap_or(0) as i32;
    let next = (idx + delta).rem_euclid(DOWNLOAD_NAMING_PATTERNS.len() as i32) as usize;
    DOWNLOAD_NAMING_PATTERNS[next].to_string()
}

pub(crate) fn download_artist_separator_cycle(current: &str, delta: i32) -> String {
    let idx = DOWNLOAD_ARTIST_SEPARATORS
        .iter()
        .position(|p| *p == current)
        .unwrap_or(0) as i32;
    let next = (idx + delta).rem_euclid(DOWNLOAD_ARTIST_SEPARATORS.len() as i32) as usize;
    DOWNLOAD_ARTIST_SEPARATORS[next].to_string()
}

/// Rejoin a multi-artist string (e.g. "A / B" or "A/B") with the configured
/// separator. Single artists pass through unchanged.
fn apply_download_artist_separator(artist: &str, separator: &str) -> String {
    artist
        .split('/')
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(separator)
}

pub(crate) fn apply_download_naming_pattern(
    pattern: &str,
    title: &str,
    artist: &str,
    artist_separator: &str,
) -> String {
    let title = if title.is_empty() { "unknown" } else { title };
    let artist = if artist.is_empty() {
        "unknown".to_string()
    } else {
        apply_download_artist_separator(artist, artist_separator)
    };
    pattern
        .replace("{artist}", &artist)
        .replace("{title}", title)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DownloadStatus {
    Resolving,
    Downloading,
    Done,
    Failed,
}

#[derive(Debug)]
pub(crate) struct DownloadTask {
    pub id: u64,
    pub song_id: String,
    pub title: String,
    pub artist: String,
    pub status: DownloadStatus,
    pub sent: u64,
    pub total: u64,
    pub message: String,
    pub dest_path: Option<std::path::PathBuf>,
}

/// Persisted record of an online song that was downloaded to `download_path`.
/// Used only to mark playlist/search rows as "downloaded"; playback preference
/// (prefer_local_copy) still resolves against the local library.
#[derive(serde::Serialize, serde::Deserialize)]
struct DownloadedSongEntry {
    song_id: String,
    title: String,
    artist: String,
    path: String,
    /// Duration of the downloaded file (ms). `0` = unknown (legacy entries).
    #[serde(default)]
    duration_ms: i64,
    /// Album tag of the downloaded file. Empty = unknown (legacy entries).
    #[serde(default)]
    album: String,
}

/// A local file that may be the on-disk copy of an online song.
/// Carries the metadata used to validate a candidate match (duration/album).
pub(crate) struct LocalCopyEntry {
    pub(crate) path: PathBuf,
    pub(crate) duration_ms: i64,
    pub(crate) album: String,
}

const LOCAL_COPY_DURATION_TOLERANCE_MS: i64 = 3000;

fn local_copy_album_unknown(album: &str) -> bool {
    let a = album.trim();
    if a.is_empty() {
        return true;
    }
    let lower = a.to_lowercase();
    lower == "unknown"
        || lower == "unknown album"
        || a == "未知"
        || a == "未知专辑"
        || a == "未知唱片集"
}

/// Duration/album validation for a candidate local-copy match.
/// Duration: both known (>0) must be within tolerance; else skip.
/// Album: both known must be normalized-equal; else skip.
fn metadata_matches(
    entry_duration_ms: i64,
    entry_album: &str,
    duration_ms: Option<i64>,
    album: &str,
) -> bool {
    if let Some(d) = duration_ms {
        if d > 0 && entry_duration_ms > 0 {
            if (d - entry_duration_ms).abs() > LOCAL_COPY_DURATION_TOLERANCE_MS {
                return false;
            }
        }
    }
    if !album.is_empty()
        && !local_copy_album_unknown(album)
        && !local_copy_album_unknown(entry_album)
    {
        if normalize_match_key(album) != normalize_match_key(entry_album) {
            return false;
        }
    }
    true
}

fn local_copy_entry_matches(entry: &LocalCopyEntry, duration_ms: Option<i64>, album: &str) -> bool {
    metadata_matches(entry.duration_ms, &entry.album, duration_ms, album)
}

/// User-picked match (Manual mode) whose metadata is written into the
/// downloaded file once the download finishes. Selected before the download
/// starts.
pub(crate) struct PickedMetadataWrite {
    pub song_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
}

/// Parameters stored while waiting for a download to complete, after which a
/// cloud upload is automatically triggered (UploadOnly / DownloadAndUpload).
struct PendingUploadAfter {
    song_id: String,
    title: String,
    artist: String,
    duration_ms: i64,
    keep_local: bool,
}

/// The download has finished and the cloud upload is ready to be enqueued on
/// the main loop. Stored temporarily between `apply_download_event` (sync) and
/// `tick_deferred_cloud_upload` (async).
struct DeferredCloudUpload {
    dest_path: std::path::PathBuf,
    song_id: String,
    title: String,
    artist: String,
    duration_ms: i64,
    keep_local: bool,
}

/// Result of the background uid-resolve + conflict-delete task.
/// Sent back to the main loop so that `start_cloud_upload` (which needs
/// `&mut self`) can be called from `tick`.
struct DeferredCloudUploadResult {
    ok: bool,
    message: String,
    dest_path: std::path::PathBuf,
    song_id: String,
    title: String,
    artist: String,
    duration_ms: i64,
    uid: String,
    keep_local: bool,
}

/// Queued async write of the picked metadata into the finished download file.
struct PendingMetadataWriteApply {
    dest_path: std::path::PathBuf,
    metadata: PickedMetadataWrite,
}

#[derive(Debug)]
pub(crate) enum DownloadEvent {
    Started { id: u64 },
    Progress { id: u64, sent: u64, total: u64 },
    Finished { id: u64, ok: bool, message: String },
}

#[derive(Debug)]
pub(crate) struct DownloadRequest {
    pub id: u64,
    pub song_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub quality: String,
    pub dest_dir: String,
    pub naming_pattern: String,
    /// Separator used to rejoin multi-artist names in the download filename.
    pub artist_separator: String,
    pub write_metadata: bool,
    pub proxy_enabled: bool,
    pub proxy_address: String,
    /// Pre-resolved audio URL (from the confirmation step), skip re-resolving.
    pub preset_url: Option<String>,
    /// Audio encoding format (e.g. "flac", "mp3"), authoritative extension source.
    pub format_type: String,
}

#[derive(Debug, Clone)]
pub(crate) struct DownloadConfirmState {
    pub song_id: String,
    pub title: String,
    pub artist: String,
    /// Computed final filename (naming pattern applied, with extension).
    pub file_name: String,
    /// File size in bytes from the stream URL API (0 if unknown).
    pub file_size: u64,
    pub quality: String,
    /// Currently selected audio quality level (drives Left/Right cycling).
    pub selected_quality: crate::data::config::AudioQuality,
    /// Pre-fetched stream URL to avoid re-resolving on confirm.
    pub url: String,
    /// Audio encoding format (e.g. "flac", "mp3"), authoritative extension source.
    pub format_type: String,
    /// Song duration in milliseconds (needed for cloud upload bitrate calc).
    pub duration_ms: i64,
    /// Which config row is focused in the confirm dialog (0 = quality,
    /// 1 = write metadata, 2 = download action). Used for up/down navigation.
    pub focused_config: usize,
    /// Snapshot of the download action at dialog open time.
    pub download_action: crate::data::config::DownloadAction,
}

pub(crate) struct PlaylistTrackFetchResult {
    tracks: Option<Vec<PlaylistTrack>>,
}

async fn loop_cloud_disk_fetch(mut api: ApiState, tx: Sender<CloudDiskFetchResult>) {
    const PAGE_SIZE: usize = 500;

    let mut song_ids: HashSet<String> = HashSet::new();
    let t0 = std::time::Instant::now();

    let (page0, total, failed) = match api.user_cloud(PAGE_SIZE, 0).await {
        Ok(response) => {
            if response_code(&response) != 200 {
                (Vec::new(), 0usize, true)
            } else {
                let page = response
                    .body
                    .get("data")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let total = response
                    .body
                    .get("count")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize)
                    .unwrap_or(0);
                for item in &page {
                    if let Some(song_id) = item
                        .get("songId")
                        .and_then(|v| parse_value_as_string(Some(v)))
                        .filter(|id| !id.is_empty())
                    {
                        song_ids.insert(song_id);
                    }
                }
                (page, total, false)
            }
        }
        Err(_) => (Vec::new(), 0usize, true),
    };
    eprintln!(
        "[START-DEBUG] cloud worker: page0 done +{:?} total={} page0_len={} failed={}",
        t0.elapsed(),
        total,
        page0.len(),
        failed
    );

    if failed {
        let _ = tx.send(CloudDiskFetchResult {
            items: None,
            song_ids,
        });
        return;
    }

    if total <= page0.len() {
        let _ = tx.send(CloudDiskFetchResult {
            items: Some(page0.iter().filter_map(CloudItem::from_value).collect()),
            song_ids,
        });
        return;
    }

    let offsets: Vec<usize> = (PAGE_SIZE..total).step_by(PAGE_SIZE).collect();
    let mut slots: HashMap<usize, Vec<Value>> = HashMap::new();
    let mut page_failed = false;

    let pages = futures::stream::iter(offsets.iter().copied().map(|offset| {
        let mut api = api.clone();
        async move {
            let data = match api.user_cloud(PAGE_SIZE, offset).await {
                Ok(resp) if response_code(&resp) == 200 => resp
                    .body
                    .get("data")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default(),
                _ => return (offset, None),
            };
            (offset, Some(data))
        }
    }))
    .buffer_unordered(4);
    futures::pin_mut!(pages);
    while let Some((offset, data)) = pages.next().await {
        let Some(data) = data else {
            page_failed = true;
            break;
        };
        for item in &data {
            if let Some(song_id) = item
                .get("songId")
                .and_then(|v| parse_value_as_string(Some(v)))
                .filter(|id| !id.is_empty())
            {
                song_ids.insert(song_id);
            }
        }
        slots.insert(offset, data);
    }

    if page_failed || slots.len() != offsets.len() {
        let _ = tx.send(CloudDiskFetchResult {
            items: None,
            song_ids,
        });
        return;
    }

    let mut items = page0;
    for offset in &offsets {
        if let Some(mut page) = slots.remove(offset) {
            items.append(&mut page);
        }
    }

    eprintln!(
        "[START-DEBUG] cloud worker: done +{:?} pages={} items={}",
        t0.elapsed(),
        offsets.len() + 1,
        items.len()
    );
    let _ = tx.send(CloudDiskFetchResult {
        items: Some(items.iter().filter_map(CloudItem::from_value).collect()),
        song_ids,
    });
}

/// Background matcher for local library tracks. Each job is `(local song_id,
/// title, artist, duration_ms, album)`; results are sent back per track so the
/// UI can light up ❤️/☁️ progressively. Runs serially, throttled, and retries
/// rate-limited (busy) API failures with exponential backoff so large libraries
/// don't hammer the search API.
async fn loop_local_track_match(
    mut api: ApiState,
    jobs: Vec<(String, String, String, i64, String, String)>,
    tx: Sender<LocalMatchResult>,
    interval_ms: u64,
) {
    for (key, title, artist, duration_ms, album, existing_song_id) in jobs {
        if !existing_song_id.starts_with("local_") {
            continue;
        }
        let mut outcome = None;
        let mut backoff = LOCAL_MATCH_RETRY_BASE_MS;
        for attempt in 0..=LOCAL_MATCH_MAX_RETRIES {
            let matched = App::match_local_track_online_free_checked(
                    &mut api,
                    &title,
                    &artist,
                    &album,
                    duration_ms,
                )
                .await;
            match matched {
                LocalMatchOutcome::Matched(matched) => {
                    outcome = Some(LocalMatchResult {
                        key: key.clone(),
                        song_id: matched.map(|(sid, _, _, _, _)| sid),
                        failed: false,
                    });
                    break;
                }
                LocalMatchOutcome::ApiFailed => {
                    if attempt >= LOCAL_MATCH_MAX_RETRIES {
                        outcome = Some(LocalMatchResult {
                            key: key.clone(),
                            song_id: None,
                            failed: true,
                        });
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(backoff)).await;
                    backoff = (backoff * 2).min(LOCAL_MATCH_RETRY_MAX_MS);
                }
            }
        }
        let Some(result) = outcome else {
            continue;
        };
        tokio::time::sleep(std::time::Duration::from_millis(interval_ms)).await;
        if tx.send(result).is_err() {
            return;
        }
    }
}

async fn loop_cloud_upload_queue(
    mut api: ApiState,
    mut rx: tokio::sync::mpsc::Receiver<CloudUploadRequest>,
    tx: Sender<CloudUploadEvent>,
) {
    while let Some(req) = rx.recv().await {
        let file_name = req
            .file_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("song")
            .to_string();
        let ext = req
            .file_path
            .extension()
            .map(|e| e.to_string_lossy().to_string())
            .unwrap_or_else(|| "mp3".to_string());

        let _ = tx.send(CloudUploadEvent::Started { id: req.id });

        let file_data = match tokio::fs::read(&req.file_path).await {
            Ok(data) => data,
            Err(err) => {
                let _ = tx.send(CloudUploadEvent::Finished {
                    id: req.id,
                    ok: false,
                    message: err.to_string(),
                });
                continue;
            }
        };

        let duration_sec = (req.duration_ms.max(0) as u64 / 1000).max(1);
        let bitrate = if req.duration_ms > 0 {
            (file_data.len() as u64 * 8).saturating_div(duration_sec)
        } else {
            0
        };

        let total = file_data.len() as u64;
        let progress: Arc<dyn Fn(usize, usize) + Send + Sync> = {
            let tx = tx.clone();
            let id = req.id;
            Arc::new(move |sent, _total| {
                let _ = tx.send(CloudUploadEvent::Progress {
                    id,
                    sent: sent as u64,
                    total: total,
                });
            })
        };
        let stage_tx = tx.clone();
        let stage_id = req.id;
        let stage = move |stage: ncm_api::CloudUploadStage| {
            let _ = stage_tx.send(CloudUploadEvent::Stage { id: stage_id, stage });
        };

        let result = match api
            .cloud_upload_song(
                &file_name,
                file_data,
                &bitrate.to_string(),
                &ext,
                &req.uid,
                &req.song_id,
                &req.title,
                &req.artist,
                &req.album,
                Some(&stage),
                Some(progress),
            )
            .await
        {
            Ok(resp) if response_code(&resp) == 200 => CloudUploadResult {
                ok: true,
                message: req.title,
            },
            Ok(resp) => {
                let code = response_code(&resp);
                let msg = response_message(&resp);
                CloudUploadResult {
                    ok: false,
                    message: format!("({}): {}", code, msg),
                }
            }
            Err(err) => CloudUploadResult {
                ok: false,
                message: err.to_string(),
            },
        };

        let _ = tx.send(CloudUploadEvent::Finished {
            id: req.id,
            ok: result.ok,
            message: result.message,
        });
    }
}

async fn loop_download_queue(
    mut api: ApiState,
    mut rx: tokio::sync::mpsc::Receiver<DownloadRequest>,
    tx: Sender<DownloadEvent>,
) {
    while let Some(req) = rx.recv().await {
        let _ = tx.send(DownloadEvent::Started { id: req.id });
        let (ok, message) = download_one_song(&mut api, &req, &tx).await;
        let _ = tx.send(DownloadEvent::Finished {
            id: req.id,
            ok,
            message,
        });
    }
}

fn sanitize_file_name(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let trimmed = out.trim().to_string();
    if trimmed.is_empty() {
        "unknown".to_string()
    } else {
        trimmed
    }
}

/// Resolve the audio file extension, preferring the API-reported format type
/// (e.g. "flac") over the CDN URL path which often ends in `.mp3` even for
/// lossless streams.
fn audio_extension_from_format(format_type: &str, url: &str) -> String {
    let from_type = format_type.trim().to_lowercase();
    if !from_type.is_empty()
        && from_type.len() >= 2
        && from_type.len() <= 5
        && from_type.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return from_type;
    }
    url.rsplit('.')
        .next()
        .map(|e| e.to_lowercase())
        .filter(|e| e.len() >= 2 && e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or_else(|| "mp3".to_string())
}

async fn download_one_song(
    api: &mut ApiState,
    req: &DownloadRequest,
    tx: &Sender<DownloadEvent>,
) -> (bool, String) {
    let url_result = match &req.preset_url {
        Some(url) if !url.is_empty() => {
            let size = 0;
            SongUrlResult {
                url: url.clone(),
                is_free_trial: false,
                time_ms: 0,
                size,
                format_type: req.format_type.clone(),
            }
        }
        _ => match api
            .song_stream_url_with_quality(&req.song_id, &req.quality)
            .await
        {
            Ok(result) => result,
            Err(err) => return (false, err.to_string()),
        },
    };

    let dest_dir = PathBuf::from(&req.dest_dir);
    if let Err(err) = fs::create_dir_all(&dest_dir) {
        return (false, format!("create dir failed: {}", err));
    }

    let mut url = url_result.url;
    let mut http = api.http_client().clone();

    // When proxy is enabled, use a proxy-enabled client and rewrite CDN URL https→http
    // so unblockneteasemusic can intercept the audio request.
    if req.proxy_enabled && !req.proxy_address.is_empty() {
        if let Ok(proxy) = reqwest::Proxy::http(&req.proxy_address) {
            let mut hdrs = reqwest::header::HeaderMap::new();
            hdrs.insert(
                reqwest::header::USER_AGENT,
                reqwest::header::HeaderValue::from_static("Mozilla/5.0 CNMPlayer/0.1"),
            );
            hdrs.insert(
                reqwest::header::REFERER,
                reqwest::header::HeaderValue::from_static("https://music.163.com/"),
            );
            if let Ok(client) = Client::builder()
                .default_headers(hdrs)
                .connect_timeout(std::time::Duration::from_secs(3))
                .proxy(proxy)
                .build()
            {
                http = client;
                url = url.replacen("https://", "http://", 1);
            }
        }
    }

    let ext = audio_extension_from_format(&url_result.format_type, &url);

    let base_name = sanitize_file_name(&apply_download_naming_pattern(
        &req.naming_pattern,
        &req.title,
        &req.artist,
        &req.artist_separator,
    ));
    let mut final_path = dest_dir.join(format!("{}.{}", base_name, ext));
    let mut counter = 1;
    while final_path.exists() {
        final_path = dest_dir.join(format!("{}_{}.{}", base_name, counter, ext));
        counter += 1;
    }

    let mut request = http.get(&url);
    if let Some(cookie) = api.session_cookie() {
        if !cookie.is_empty() {
            request = request.header(reqwest::header::COOKIE, cookie);
        }
    }
    request = request.header(reqwest::header::REFERER, "https://music.163.com/");

    let response = match request.send().await {
        Ok(resp) => resp,
        Err(err) => return (false, err.to_string()),
    };
    if !response.status().is_success() {
        return (false, format!("HTTP {}", response.status()));
    }

    let total = response.content_length().unwrap_or(0);

    match tokio::fs::File::create(&final_path).await {
        Ok(mut file) => {
            let mut response = response;
            let mut sent: u64 = 0;
            loop {
                let chunk = match response.chunk().await {
                    Ok(Some(chunk)) => chunk,
                    Ok(None) => break,
                    Err(err) => {
                        let _ = fs::remove_file(&final_path);
                        return (false, err.to_string());
                    }
                };
                sent = sent.saturating_add(chunk.len() as u64);
                if tokio::io::AsyncWriteExt::write_all(&mut file, &chunk).await.is_err() {
                    let _ = fs::remove_file(&final_path);
                    return (false, "write failed".to_string());
                }
                let _ = tx.send(DownloadEvent::Progress {
                    id: req.id,
                    sent,
                    total,
                });
            }
            if req.write_metadata {
                if let Err(err) = write_download_metadata(&final_path, req).await {
                    eprintln!("[CNMPlayer] download metadata write failed: {err}");
                }
            }
            (true, final_path.to_string_lossy().to_string())
        }
        Err(err) => (false, err.to_string()),
    }
}

async fn write_download_metadata(path: &Path, req: &DownloadRequest) -> Result<()> {
    // 读下载文件时长（worker Netease 分支守卫要求 duration_secs > 0）。
    let duration_secs = lofty::read_from_path(path)
        .ok()
        .map(|t| {
            use lofty::file::AudioFile;
            t.properties().duration().as_secs()
        })
        .unwrap_or(0);

    let request = crate::data::remote_fetch::RemoteFetchRequest {
        key: crate::data::remote_fetch::TrackKey {
            path: Some(path.to_path_buf()),
            title: req.title.clone(),
            artist: req.artist.clone(),
            album: req.album.clone(),
        },
        path: Some(path.to_path_buf()),
        title: req.title.clone(),
        artist: req.artist.clone(),
        album: req.album.clone(),
        duration_secs,
        has_lyrics: false,
        has_cover: false,
        options: crate::data::remote_fetch::FetchOptions {
            enable_fetch: true,
            download: false,
            enable_fingerprint: false,
            acoustid_api_key: None,
        },
        online_id: Some(req.song_id.clone()),
        preferred_source: crate::data::remote_fetch::FetchSource::Netease,
        skip_throttle: true,
        lyrics_override: false,
    };

    // 与主页「根据 id 匹配」同源：走 process_request(FetchSource::Netease)，
    // 全量字段（title/artist/album/date/lyrics/cover）一致。阻塞调用用 spawn_blocking 包裹。
    let result = tokio::task::spawn_blocking(move || {
        crate::data::remote_fetch::process_request(request)
    })
    .await
    .map_err(|err| anyhow!("metadata fetch task join failed: {err}"))?
    .ok_or_else(|| anyhow!("no metadata match"))?;

    let path = path.to_path_buf();
    let meta_title = result.title.unwrap_or_else(|| req.title.clone());
    let meta_artist = result.artist.unwrap_or_else(|| req.artist.clone());
    let meta_album = result.album.unwrap_or_default();
    let meta_date = result.date;
    let meta_cover = result.cover;
    let meta_lyrics = result.lyrics;
    let meta_song_id = req.song_id.clone();

    tokio::task::spawn_blocking(move || {
        write_tags_to_downloaded_file(
            &path,
            &meta_title,
            &meta_artist,
            &meta_album,
            meta_date,
            meta_cover,
            meta_lyrics,
            Some(meta_song_id.as_str()),
        )
    })
    .await
    .map_err(|err| anyhow!("metadata write task join failed: {err}"))?
}

fn write_tags_to_downloaded_file(
    path: &Path,
    title: &str,
    artist: &str,
    album: &str,
    date: Option<i32>,
    cover: Option<Vec<u8>>,
    lyrics: Option<Vec<LyricLine>>,
    song_id: Option<&str>,
) -> anyhow::Result<()> {
    use lofty::config::WriteOptions;
    use lofty::file::{AudioFile, TaggedFileExt};
    use lofty::picture::{Picture, PictureType};
    use lofty::tag::{Accessor, ItemKey};

    let mut tagged = lofty::read_from_path(path)?;
    if tagged.primary_tag_mut().is_none() {
        let tag_type = tagged.primary_tag_type();
        tagged.insert_tag(lofty::tag::Tag::new(tag_type));
    }
    let tag = tagged
        .primary_tag_mut()
        .ok_or_else(|| anyhow::anyhow!("no tag found"))?;

    if !title.is_empty() && !title.starts_with("Unknown") {
        tag.set_title(title.to_string());
    }
    if !artist.is_empty() && !artist.starts_with("Unknown") {
        tag.set_artist(artist.to_string());
    }
    if !album.is_empty() && !album.starts_with("Unknown") {
        tag.set_album(album.to_string());
    }
    if let Some(y) = date {
        tag.remove_key(ItemKey::RecordingDate);
        tag.remove_key(ItemKey::Year);
        tag.insert_text(ItemKey::RecordingDate, y.to_string());
    }
    if let Some(bytes) = cover.as_ref() {
        while !tag.pictures().is_empty() {
            tag.remove_picture(0);
        }
        let mime = if bytes.len() > 4
            && bytes[0] == 0x89
            && bytes[1] == b'P'
            && bytes[2] == b'N'
            && bytes[3] == b'P'
        {
            lofty::picture::MimeType::Png
        } else {
            lofty::picture::MimeType::Jpeg
        };
        let picture = Picture::unchecked(bytes.to_vec())
            .pic_type(PictureType::CoverFront)
            .mime_type(mime)
            .build();
        tag.push_picture(picture);
    }
    if let Some(lyr) = lyrics.as_ref() {
        let lrc = crate::data::metadata::format_lrc(lyr, true);
        tag.remove_key(ItemKey::Lyrics);
        tag.remove_key(ItemKey::UnsyncLyrics);
        if !tag.insert_text(ItemKey::Lyrics, lrc.clone()) {
            tag.insert_text(ItemKey::UnsyncLyrics, lrc);
        }
    }

    if let Some(id) = song_id {
        if !id.is_empty() {
            tag.take(ItemKey::MusicBrainzRecordingId);
            tag.insert_text(ItemKey::MusicBrainzRecordingId, id.to_string());
        }
    }

    crate::data::metadata::purge_invalid_language_items(tag);

    tagged.save_to_path(path, WriteOptions::default())?;
    Ok(())
}

async fn loop_playlist_track_fetch(
    mut api: ApiState,
    tx: Sender<PlaylistTrackFetchResult>,
    ids: Vec<String>,
) {
    let mut by_id: HashMap<String, PlaylistTrack> = HashMap::new();
    let mut failed = false;

    let chunks: Vec<String> = ids.chunks(500).map(|chunk| chunk.join(",")).collect();
    let pages = futures::stream::iter(chunks.into_iter().map(|chunk| {
        let mut api = api.clone();
        async move { api.song_detail(&chunk).await }
    }))
    .buffer_unordered(4);
    futures::pin_mut!(pages);
    while let Some(resp) = pages.next().await {
        match resp {
            Ok(resp) => {
                if let Some(songs) = resp.body.get("songs").and_then(|v| v.as_array()) {
                    for track in parse_tracks(songs) {
                        if let Some(id) = track.id.clone() {
                            by_id.insert(id, track);
                        }
                    }
                }
            }
            Err(_) => {
                failed = true;
                break;
            }
        }
    }

    let tracks: Vec<PlaylistTrack> = ids
        .iter()
        .filter_map(|id| by_id.remove(id))
        .collect();

    let _ = tx.send(PlaylistTrackFetchResult {
        tracks: if failed { None } else { Some(tracks) },
    });
}

async fn loop_cover_fetch(
    mut rx: UnboundedReceiver<CoverFetchRequest>,
    tx: Sender<CoverFetchResult>,
    client: Client,
) {
    let process_fn = async move |req: &CoverFetchRequest| {
        if req.url.is_empty() {
            return None;
        }
        let resp = client
            .get(req.url.as_str())
            .timeout(Duration::from_secs(8))
            .send()
            .await
            .ok()?;
        let mut resp = resp.error_for_status().ok()?;
        if let Some(len) = resp.content_length() {
            if len > MAX_COVER_IMAGE_BYTES as u64 {
                return None;
            }
        }
        let mut bytes = Vec::new();
        while let Some(item) = resp.chunk().await.ok().flatten() {
            if item.is_empty() {
                continue;
            }
            if bytes.len().saturating_add(item.len()) > MAX_COVER_IMAGE_BYTES {
                return None;
            }
            bytes.extend_from_slice(&item);
        }
        (!bytes.is_empty()).then(|| bytes)
    };
    while let Some(req) = rx.recv().await {
        let bytes = process_fn(&req).await;
        let _ = tx.send(CoverFetchResult {
            song_id: req.song_id,
            url: req.url,
            bytes: bytes,
        });
    }
}

async fn loop_lyric_fetch(
    mut rx: UnboundedReceiver<LyricFetchRequest>,
    tx: Sender<LyricFetchResult>,
    mut api: ApiState,
) {
    let mut process_fn = async move |req: &LyricFetchRequest| -> LyricFetchResult {
        if let Some(cookie) = &req.cookie {
            api.set_cookie(cookie.to_string());
        }

        let song_id = if req.is_local && !req.title.is_empty() {
            let keywords = if req.artist.is_empty() {
                req.title.clone()
            } else {
                format!("{} {}", req.title, req.artist)
            };
//             eprintln!("[DEBUG-LF] searching for keywords={:?}", keywords);
            if let Ok(resp) = api.search(&keywords, 1, 5, 0).await {
                let found = resp.body.pointer("/result/songs").and_then(|v| v.as_array())
                    .and_then(|songs| {
//                         eprintln!("[DEBUG-LF] search returned {} songs", songs.len());
                        songs.first().and_then(|song| {
                            let id = song.get("id").and_then(|v| v.as_i64());
                            let name = song.get("name").and_then(|v| v.as_str());
//                             eprintln!("[DEBUG-LF] first match: id={:?} name={:?}", id, name);
                            id.map(|id| id.to_string())
                        })
                    });
                if found.is_none() {
//                     eprintln!("[DEBUG-LF] search returned no results or bad format");
                }
                found
            } else {
//                 eprintln!("[DEBUG-LF] search API call failed");
                None
            }
        } else {
            Some(req.song_id.clone())
        };

//         eprintln!("[DEBUG-LF] resolved song_id={:?}", song_id);

        let resolved_song_id = song_id.clone();
        let lyrics = match song_id {
            Some(id) => {
//                 eprintln!("[DEBUG-LF] fetching lyric for id={:?}", id);
                let lyric = api.lyric(&id).await.ok();
                match lyric {
                    Some(resp) => {
                        let lrc = resp.body.pointer("/lrc/lyric").and_then(|v| v.as_str());
                        if let Some(raw) = lrc {
                            let parsed = parse_lrc(raw).or_else(|| parse_plain_lyrics(raw));
                            let trans = resp
                                .body
                                .pointer("/tlyric/lyric")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string())
                                .filter(|s| !s.trim().is_empty());
                            let roma = resp
                                .body
                                .pointer("/romalrc/lyric")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string())
                                .filter(|s| !s.trim().is_empty());
                            parsed.map(|lines| {
                                merge_lyric_subtitles(lines, trans.as_deref(), roma.as_deref())
                            })
                        } else {
//                             eprintln!("[DEBUG-LF] /lrc/lyric not found in response");
                            None
                        }
                    }
                    None => {
//                         eprintln!("[DEBUG-LF] lyric API call failed");
                        None
                    }
                }
            }
            None => None,
        };

        LyricFetchResult {
            song_id: req.song_id.clone(),
            resolved_song_id,
            lyrics,
        }
    };
    while let Some(req) = rx.recv().await {
        let result = process_fn(&req).await;
//         eprintln!("[DEBUG-LF] result song_id={:?} resolved={:?} has_lyrics={}",
//             result.song_id, result.resolved_song_id, result.lyrics.is_some());
        let _ = tx.send(result);
    }
}

pub use crate::track_detail::CommentItem;

pub struct TrackDetailState {
    pub view: crate::track_detail::TrackDetailView,
    pub cover: CoverFetchState,
    /// Set when the user pressed Alt+D in the track detail page; awaiting
    /// Enter (confirm) / Esc (cancel) in the delete confirmation dialog.
    pub delete_confirm: bool,
}

pub struct App {
    pub config: Config,
    pub theme: Theme,
    pub page: Page,
    pub overlay: Option<Overlay>,
    pub login: LoginState,
    pub home: HomeState,
    pub home_sidebar: HomeSidebarState,
    home_sidebar_anim_span_cells: u16,
    pub playlist: PlaylistState,
    pub author: AuthorState,
    pub search: SearchState,
    pub cloud_match: CloudMatchState,
    pub cloud_match_above_detail: bool,
    /// U 键「按歌曲ID匹配」的菜单 / ID输入 / 比较确认状态。
    pub u_choice: Option<UChoice>,
    pub u_id_input: Option<UIdInput>,
    pub u_compare: Option<UCompare>,
    /// User-picked metadata source (Manual mode) to write after the download.
    picked_metadata_write: Option<PickedMetadataWrite>,
    /// Queued async write of the picked metadata into the finished download file.
    pending_metadata_write_apply: Option<PendingMetadataWriteApply>,
    /// Upload params waiting for a download to finish (UploadOnly / DownloadAndUpload).
    /// The first element is the download id for matching.
    upload_after_params: Option<(u64, PendingUploadAfter)>,
    /// Channel draining the background uid-resolve + conflict-delete task.
    deferred_cloud_upload_rx: Option<Receiver<DeferredCloudUploadResult>>,
    pub local_library: LocalLibraryState,
    pub track_detail: Option<TrackDetailState>,
    pub now_playing: Option<PlaybackTrack>,
    pub now_playing_liked: bool,
pub liked_song_ids: HashSet<String>,
 pub last_liked_song_cache_at: Option<Instant>,
      pub scrobble_start_time: Option<Instant>,
     pub scrobble_online_song_id: Option<String>,
     pub cloud_song_ids: HashSet<String>,
     pub local_copy_index: HashMap<String, Vec<LocalCopyEntry>>,
     pub downloaded_songs: HashMap<String, DownloadedSongEntry>,
     /// Currently active user ID used to namespace per-user caches
     /// (local match cache, downloaded songs, rich lyrics overrides, home pinned).
/// `None` = not logged in / user not resolved yet.
    pub(crate) current_user_id: Option<String>,
     /// Local library track song_id (`local_*`) -> matched online Netease song_id.
     /// `None` value = attempted but no match found.
     /// Keys already queued/attempted so the matcher never re-processes them.
     local_match_started: HashSet<String>,
      local_match_rx: Option<Receiver<LocalMatchResult>>,
      local_match_loading: bool,
      /// Total tracks of the running manual match (`0` when not manual).
      local_match_total: usize,
      /// 后台本地库扫描任务句柄
      local_scan_rx: Option<tokio::sync::oneshot::Receiver<Vec<LocalTrack>>>,
     /// Matched/completed count of the running manual match.
     local_match_done: usize,
     /// Whether the currently running match was triggered manually (Ctrl+R),
     /// which shows `x/m` progress toasts.
     local_match_manual: bool,
     pub cloud_disk_fetch_rx: Option<Receiver<CloudDiskFetchResult>>,
    pub cloud_disk_loading: bool,
    pub cloud_upload_rx: Option<Receiver<CloudUploadEvent>>,
    pub cloud_upload_tasks: Vec<CloudUploadTask>,
    pub cloud_upload_next_id: u64,
    pub cloud_upload_req_tx: Option<tokio::sync::mpsc::Sender<CloudUploadRequest>>,
    pub cloud_upload_panel: CloudUploadPanelState,
    pub cloud_upload_panel_anim_span_cells: u16,
    pub download_rx: Option<Receiver<DownloadEvent>>,
    pub download_tasks: Vec<DownloadTask>,
    pub download_next_id: u64,
    pub download_req_tx: Option<tokio::sync::mpsc::Sender<DownloadRequest>>,
    pub download_confirm: Option<DownloadConfirmState>,
    pub recognition: RecognitionState,
    #[cfg(feature = "recognize")]
    recognition_rx: Option<Receiver<Result<RecognitionOutcome, String>>>,
    /// 采集开始时刻（锚点），识别播放器计时器补偿用。
    #[cfg(feature = "recognize")]
    recognition_capture_started: Option<Instant>,
    /// 采集开始时主播放器位置（毫秒），作识别播放器开播基准。
    #[cfg(feature = "recognize")]
    recognition_capture_main_pos: u64,
    /// 识别结果弹窗的独立播放器（懒创建，随识别成功建立、关闭弹窗销毁）。
    pub recognize_player: Option<RecognizePlayer>,
    /// 识别结果弹窗歌词（随识别曲目异步抓取）。
    pub recognize_lyrics: Vec<LyricLine>,
    pub recognize_lyrics_loading: bool,
    recognize_lyrics_rx: Option<mpsc::Receiver<RecognizeFetchResult>>,
    pub recognize_cover: CoverFetchState,
    pub spectrogram: Option<crate::ui::spectrogram::SpectrogramState>,
    spectrogram_rx: Option<std::sync::mpsc::Receiver<Result<Vec<u8>, String>>>,
    pub playlist_detail_fetch_rx: Option<Receiver<PlaylistTrackFetchResult>>,
    pub playlist_detail_fetch_loading: bool,
    pub playlist_detail_fetch_playlist_id: Option<String>,
    pub queue: SharedQueueHandle,
    pub playback_repeat_mode: PlaybackRepeatMode,
    pub playback_state: PlaybackRuntimeState,
    pub startup_loading_progress: f32,
    pub player_bar_hits: PlayerBarHitTargets,
    pub fullscreen_hits: FullscreenHitTargets,
    pub home_sidebar_panel_hit: Option<HitRect>,
    pub home_sidebar_playlist_hits: Vec<(HitRect, HomeSidebarHit)>,
    pub home_tile_hits: Vec<(HitRect, usize)>,
    pub playlist_track_hits: Vec<(HitRect, usize)>,
    pub author_tile_hits: Vec<(HitRect, usize)>,
    pub search_item_hits: Vec<(HitRect, usize)>,
    pub local_library_track_hits: Vec<(HitRect, usize)>,
    pub search_box_input: String,
    pub search_box_cursor: usize,
    pub search_box_anim_height: u16,
    pub search_box_proxy_mode: bool,
    pub search_box_download_path_mode: bool,
    pub settings_selected: usize,
    pub settings_general_selected: usize,
    pub settings_home_selected: usize,
    pub settings_dlnet_selected: usize,
    pub settings_playback_selected: usize,
    pub settings_advanced_selected: usize,
    pub settings_keybind_selected: usize,
    pub settings_keybind_rebinding: Option<usize>,
    /// 账号操作子菜单：已保存账号列表（含当前账号）。
    pub settings_accounts: Vec<crate::data::session::AccountInfo>,
    pub settings_account_selected: usize,
    /// 账号操作主菜单（切换账号/登录新账号/退出登录）的选中项。
    pub settings_account_menu_selected: usize,
    pub session_cookie: Option<String>,
    pub should_quit: bool,
    pub launch_fullscreen_requested: bool,
    pub fullscreen_state: Option<crate::ui::fullscreen_state::TmplayerUiState>,
    pub fullscreen_transition: Option<FullscreenTransition>,
    fullscreen_previous_page: Page,
    pub queue_panel: QueuePanelState,
    pub queue_panel_anim_span_cells: u16,
    pub queue_panel_cover: CoverFetchState,
    queue_panel_cover_song_id: Option<String>,
    queue_panel_cover_loaded_bytes: bool,
    pub player_bar_cover: CoverFetchState,
    player_bar_cover_song_id: Option<String>,
    player_bar_cover_loaded_bytes: bool,
    ipc_cover_color_cache: Option<(u64, String)>,
    pub ipc_cover_version: u64,
    pub(crate) ipc_cover_sig: Option<(String, bool)>,
    pub vip_audio_unlocked: bool,
    pub toast: Option<(String, Instant)>,
    home_recommend_offset: usize,
    home_recommend_lasttime: i64,
    search_return_page: Page,
    playlist_return_page: Page,
    playlist_section_return_snapshot: Option<PlaylistState>,
    qr_last_poll_at: Option<Instant>,
    startup_loading_started_at: Option<Instant>,
    startup_loading_complete_started_at: Option<Instant>,
    startup_loading_complete_requested: bool,
    last_global_hotkey_at: Option<Instant>,
    last_content_click: Option<(Instant, Page, usize)>,
    drag_progress_ratio: Option<f32>,
    drag_last_seek_at: Option<Instant>,
    recognize_drag_progress_ratio: Option<f32>,
    recognize_drag_last_seek_at: Option<Instant>,
    pub(crate) recognize_progress_hit: Option<HitRect>,
    pending_streaming_seek: Option<f32>,
    last_streaming_seek_at: Option<Instant>,
    streaming_seek_rx: Option<mpsc::Receiver<Result<StreamingRestartPackage, String>>>,
    main_cava: Option<CavaRunner>,
    main_cava_bars: Vec<f32>,
    main_cava_last_tick: Instant,
    cover_cache_dir: PathBuf,
    rich_lyrics_overrides: HashMap<PathBuf, Arc<Vec<LyricLine>>>,
    rich_lyrics_overrides_dir: Option<PathBuf>,
    rich_lyrics_overrides_cache: HashMap<PathBuf, (SystemTime, PathBuf, Arc<Vec<LyricLine>>)>,
    rich_lyrics_session: HashMap<String, Arc<Vec<LyricLine>>>,
    rich_lyrics_session_order: VecDeque<String>,
    rich_lyric_fetch_cooldown_until: HashMap<String, Instant>,
    /// Bumped whenever `now_playing.lyrics` or the current queue slot's lyrics
    /// is replaced in place; lets the fullscreen page skip per-frame clones.
    pub(crate) lyrics_generation: u64,
    /// Cached serialized lyrics JSON for the IPC state, keyed by
    /// `(song_id, lyrics_generation)` so the 30-tick IPC writer skips
    /// re-serializing an unchanged lyric array.
    pub(crate) ipc_lyrics_cache: Option<(String, u64, String)>,
    metadata_signature_cache: std::cell::Cell<Option<(Instant, u64)>>,
    cover_fetch_tx: UnboundedSender<CoverFetchRequest>,
    cover_fetch_rx: Receiver<CoverFetchResult>,
    cover_fetch_inflight_url: Option<String>,
    cover_fetch_last_attempt_at: Option<Instant>,
    lyric_fetch_tx: UnboundedSender<LyricFetchRequest>,
    lyric_fetch_rx: Receiver<LyricFetchResult>,
    lyric_fetch_inflight_song_id: Option<String>,
    lyric_fetch_last_attempt_at: Option<Instant>,
    detail_info_rx: Option<Receiver<DetailInfoUpdate>>,
    mpris_bridge: MprisBridge,
    mpris_last_sync_at: Instant,
    mpris_last_signature: Option<u64>,
    mpris_last_playback: PlaybackRuntimeState,
    pub(crate) api: ApiState,
    audio_player: AudioPlayer,
    pub graphics_picker: Picker,

    // -- Save metadata (O-key workflow, shared by fullscreen + host TUI) --
    pub save_metadata_target: Option<PlaybackTrack>,
    pub save_metadata_active: bool,
    pub save_metadata_phase: SaveMetadataPhase,
    pub save_metadata_source_index: usize,
    pub save_metadata_pending_save: Option<crate::app::state::PendingSaveInfo>,
    pub save_metadata_matched_online_id: Option<String>,
    pub save_metadata_picked_item: Option<SearchItem>,
    pub save_metadata_id_input: Option<String>,
    pub save_metadata_fetch_key: Option<crate::data::remote_fetch::TrackKey>,
    pub save_metadata_fetch_source: Option<crate::data::remote_fetch::FetchSource>,
    pub save_metadata_fetch_start: Option<Instant>,
    pub save_metadata_direct: bool,
    save_metadata_remote_fetch_tx: Option<std::sync::mpsc::Sender<crate::data::remote_fetch::RemoteFetchRequest>>,
    save_metadata_remote_fetch_rx: Option<std::sync::mpsc::Receiver<crate::data::remote_fetch::RemoteFetchResult>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveMetadataPhase {
    SourceSelect,
    Fetching,
    SaveConfirm,
    MatchFailed,
}

fn lyrics_are_rich(lyrics: &[LyricLine]) -> bool {
    lyrics.iter().any(|l| l.trans.is_some() || l.roma.is_some())
}

impl App {
    pub fn draw_ascii(&self) -> bool {
        self.config.graphics_protocol == GraphicsProtocol::Off
    }

    /// Short-lived guard over the shared playback list. Never hold it across an
    /// `.await` or re-lock the queue inside its scope (the `Mutex` is not
    /// reentrant).
    pub(crate) fn queue_lock(&self) -> std::sync::MutexGuard<'_, SharedQueue> {
        self.queue.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    async fn fetch_sidebar_listen_stats(&mut self) {
        let mode = self.config.sidebar_listen_mode;
        let (duration_min, song_count) = match mode {
            crate::data::config::SidebarListenMode::Today => {
                // Today: extract today's entry from weekly report + song count
                let duration_min = match self.api.listen_data_realtime_report("week").await {
                    Ok(resp) => {
                        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
                        resp.body
                            .pointer("/data/listenTimeDistributionBlock/durationDetails")
                            .and_then(|v| v.as_array())
                            .and_then(|arr| {
                                arr.iter()
                                    .find(|item| {
                                        item.get("period")
                                            .and_then(|p| p.as_str())
                                            .map(|p| p == today)
                                            .unwrap_or(false)
                                    })
                                    .and_then(|item| item.get("duration"))
                                    .and_then(|d| d.as_i64())
                            })
                            .unwrap_or(0)
                    }
                    Err(_) => 0,
                };
                let song_count = match self.api.listen_data_today_song().await {
                    Ok(resp) => resp
                        .body
                        .pointer("/data/songDTOs")
                        .and_then(|v| v.as_array())
                        .map(|arr| arr.len())
                        .unwrap_or(0),
                    Err(_) => 0,
                };
                (duration_min, song_count)
            }
            crate::data::config::SidebarListenMode::Week => {
                // Week: sum all daily entries from weekly report
                let duration_min = match self.api.listen_data_realtime_report("week").await {
                    Ok(resp) => resp
                        .body
                        .pointer("/data/listenTimeDistributionBlock/durationDetails")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|item| item.get("duration").and_then(|d| d.as_i64()))
                                .sum::<i64>()
                        })
                        .unwrap_or(0),
                    Err(_) => 0,
                };
                (duration_min, 0)
            }
            crate::data::config::SidebarListenMode::Month => {
                // Month: sum all daily entries from monthly report
                let duration_min = match self.api.listen_data_realtime_report("month").await {
                    Ok(resp) => resp
                        .body
                        .pointer("/data/listenTimeDistributionBlock/durationDetails")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|item| item.get("duration").and_then(|d| d.as_i64()))
                                .sum::<i64>()
                        })
                        .unwrap_or(0),
                    Err(_) => 0,
                };
                (duration_min, 0)
            }
            crate::data::config::SidebarListenMode::Year => {
                // Year: use year report (playDuration is in seconds, convert to minutes)
                let duration_min = match self.api.listen_data_year_report().await {
                    Ok(resp) => {
                        let current_year = chrono::Local::now().format("%Y").to_string();
                        resp.body
                            .pointer("/data/yearItems")
                            .and_then(|v| v.as_array())
                            .and_then(|arr| {
                                arr.iter()
                                    .find(|item| {
                                        item.get("year")
                                            .and_then(|y| y.as_i64())
                                            .map(|y| y.to_string() == current_year)
                                            .unwrap_or(false)
                                    })
                                    .and_then(|item| item.get("playDuration"))
                                    .and_then(|d| d.as_i64())
                            })
                            .map(|secs| secs / 60)
                            .unwrap_or(0)
                    }
                    Err(_) => 0,
                };
                (duration_min, 0)
            }
        };

        self.home_sidebar.api_listen_duration_min = duration_min;
        self.home_sidebar.api_today_song_count = song_count;
    }

    fn build_sidebar_status_line(&self) -> String {
        let min = self.home_sidebar.api_listen_duration_min;
        let count = self.home_sidebar.api_today_song_count;
        let mode = self.config.sidebar_listen_mode;
        let mode_label = mode.label(&self.config.language);
        if min > 0 || count > 0 {
            let min_text = if min >= 60 {
                let h = min / 60;
                let m = min % 60;
                match self.config.language {
                    Language::Zh => format!("{}时{}分", h, m),
                    Language::En => format!("{}h {}m", h, m),
                }
            } else {
                match self.config.language {
                    Language::Zh => format!("{}分", min),
                    Language::En => format!("{}m", min),
                }
            };
            if matches!(mode, crate::data::config::SidebarListenMode::Today) && count > 0 {
                match self.config.language {
                    Language::Zh => format!("{}听歌 {} · {}首", mode_label, min_text, count),
                    Language::En => format!("{} {} · {} songs", mode_label, min_text, count),
                }
            } else {
                match self.config.language {
                    Language::Zh => format!("{}听歌 {}", mode_label, min_text),
                    Language::En => format!("{} {}", mode_label, min_text),
                }
            }
        } else {
            match self.config.language {
                Language::Zh => format!("{}暂无听歌数据", mode_label),
                Language::En => format!("No listening data {}", mode_label.to_lowercase()),
            }
        }
    }

    pub async fn new(config: Config, theme: Theme) -> Result<Self> {
        let saved_cookie = session::load_cookie().ok().flatten();
        let t_pre = std::time::Instant::now();
        let audio_player = AudioPlayer::new(&config);
        eprintln!("[PRE-T0] +{:?} AudioPlayer::new", t_pre.elapsed());


        let mut headers = header::HeaderMap::new();
        headers.insert(
            header::USER_AGENT,
            header::HeaderValue::from_static("Mozilla/5.0 CNMPlayer/0.1"),
        );
        headers.insert(
            header::REFERER,
            header::HeaderValue::from_static("https://music.163.com/"),
        );
        let http_client = Client::builder()
            .default_headers(headers)
            .connect_timeout(Duration::from_secs(3))
            .build()?;
        eprintln!("[PRE-T0] +{:?} http_client built", t_pre.elapsed());

        let cache_root = resolve_cache_root(&config);
        let cover_cache_dir = cache_root.join(COVER_CACHE_SUBDIR);
        let mpris_bridge = MprisBridge::new(&cache_root, &config.cache);
        if config.cache.clean_on_startup {
            let _ = cleanup_cache_dir(&cover_cache_dir, &config.cache);
        }
        let _ = fs::create_dir_all(&cover_cache_dir);

        let (cover_fetch_tx, cover_fetch_req_rx) = unbounded_channel();
        let (cover_fetch_res_tx, cover_fetch_rx) = mpsc::channel::<CoverFetchResult>();
        let worker = loop_cover_fetch(cover_fetch_req_rx, cover_fetch_res_tx, http_client.clone());
        tokio::spawn(worker);

        let api = ApiState::new(
            saved_cookie.clone(),
            http_client.clone(),
            Some(cover_cache_dir.clone()),
            config.device_info(),
        )?;

        let (lyric_fetch_tx, lyric_fetch_req_rx) = unbounded_channel();
        let (lyric_fetch_res_tx, lyric_fetch_rx) = mpsc::channel::<LyricFetchResult>();
        let worker = loop_lyric_fetch(lyric_fetch_req_rx, lyric_fetch_res_tx, api.clone());
        tokio::spawn(worker);
        eprintln!("[PRE-T0] +{:?} api + workers spawned", t_pre.elapsed());


        let mut app = Self {
            config,
            theme,
            page: Page::Login,
            overlay: None,
            login: LoginState::default(),
            home: HomeState::default(),
            home_sidebar: HomeSidebarState::default(),
            home_sidebar_anim_span_cells: 24,
            playlist: PlaylistState::default(),
            author: AuthorState::default(),
            search: SearchState::default(),
            cloud_match: CloudMatchState::default(),
            cloud_match_above_detail: false,
            u_choice: None,
            u_id_input: None,
            u_compare: None,
            picked_metadata_write: None,
            pending_metadata_write_apply: None,
            upload_after_params: None,
            deferred_cloud_upload_rx: None,
            local_library: LocalLibraryState::default(),
            track_detail: None,
            now_playing: None,
            now_playing_liked: false,
            liked_song_ids: HashSet::new(),
last_liked_song_cache_at: None,
cloud_song_ids: HashSet::new(),
             local_copy_index: HashMap::new(),

             downloaded_songs: HashMap::new(),
            current_user_id: None,
             local_match_started: HashSet::new(),
             local_match_rx: None,
              local_match_loading: false,
              local_match_total: 0,
              local_match_done: 0,
              local_scan_rx: None,
             local_match_manual: false,
             scrobble_start_time: None,
             scrobble_online_song_id: None,
            cloud_disk_fetch_rx: None,
            cloud_disk_loading: false,
            cloud_upload_rx: None,
            cloud_upload_tasks: Vec::new(),
            cloud_upload_next_id: 0,
            cloud_upload_req_tx: None,
            cloud_upload_panel: CloudUploadPanelState::default(),
            cloud_upload_panel_anim_span_cells: 0,
            download_rx: None,
            download_tasks: Vec::new(),
            download_next_id: 0,
            download_req_tx: None,
            download_confirm: None,
            recognition: RecognitionState::default(),
            #[cfg(feature = "recognize")]
            recognition_rx: None,
            #[cfg(feature = "recognize")]
            recognition_capture_started: None,
            #[cfg(feature = "recognize")]
            recognition_capture_main_pos: 0,
            recognize_player: None,
            recognize_lyrics: Vec::new(),
            recognize_lyrics_loading: false,
            recognize_lyrics_rx: None,
            recognize_cover: CoverFetchState::default(),
            spectrogram: None,
            spectrogram_rx: None,
            playlist_detail_fetch_rx: None,
            playlist_detail_fetch_loading: false,
            playlist_detail_fetch_playlist_id: None,
            queue: Arc::new(Mutex::new(SharedQueue::default())),
            playback_repeat_mode: PlaybackRepeatMode::Sequence,
            playback_state: PlaybackRuntimeState::Stopped,
            startup_loading_progress: 0.0,
            player_bar_hits: PlayerBarHitTargets::default(),
            fullscreen_hits: FullscreenHitTargets::default(),
            home_sidebar_panel_hit: None,
            home_sidebar_playlist_hits: Vec::new(),
            home_tile_hits: Vec::new(),
            playlist_track_hits: Vec::new(),
            author_tile_hits: Vec::new(),
            search_item_hits: Vec::new(),
            local_library_track_hits: Vec::new(),
            search_box_input: String::new(),
            search_box_cursor: 0,
            search_box_anim_height: 0,
            search_box_proxy_mode: false,
            search_box_download_path_mode: false,
            settings_selected: 0,
            settings_general_selected: 0,
            settings_home_selected: 0,
            settings_dlnet_selected: 0,
            settings_playback_selected: 0,
            settings_advanced_selected: 0,
            settings_keybind_selected: 0,
            settings_keybind_rebinding: None,
            settings_accounts: Vec::new(),
            settings_account_selected: 0,
            settings_account_menu_selected: 0,
            session_cookie: None,
            should_quit: false,
            launch_fullscreen_requested: false,
            fullscreen_state: None,
            fullscreen_transition: None,
            fullscreen_previous_page: Page::Home,
            queue_panel: QueuePanelState::default(),
            queue_panel_anim_span_cells: 0,
            queue_panel_cover: CoverFetchState::default(),
            queue_panel_cover_song_id: None,
            queue_panel_cover_loaded_bytes: false,
            player_bar_cover: CoverFetchState::default(),
            player_bar_cover_song_id: None,
            player_bar_cover_loaded_bytes: false,
            ipc_cover_color_cache: None,
            ipc_cover_version: 0,
            ipc_cover_sig: None,
            toast: None,
            vip_audio_unlocked: false,
            home_recommend_offset: 0,
            home_recommend_lasttime: 0,
            search_return_page: Page::Home,
            playlist_return_page: Page::Home,
            playlist_section_return_snapshot: None,
            qr_last_poll_at: None,
            startup_loading_started_at: None,
            startup_loading_complete_started_at: None,
            startup_loading_complete_requested: false,
            last_global_hotkey_at: None,
            last_content_click: None,
            drag_progress_ratio: None,
            drag_last_seek_at: None,
            recognize_drag_progress_ratio: None,
            recognize_drag_last_seek_at: None,
            recognize_progress_hit: None,
            pending_streaming_seek: None,
            last_streaming_seek_at: None,
            streaming_seek_rx: None,
            main_cava: None,
            main_cava_bars: vec![0.0; 20],
            main_cava_last_tick: Instant::now(),
cover_cache_dir,
            rich_lyrics_overrides: HashMap::new(),
            rich_lyrics_overrides_dir: Some(cache_root.join("tmplayer_matched_overrides")),
            rich_lyrics_overrides_cache: HashMap::new(),
            rich_lyrics_session: HashMap::new(),
            rich_lyrics_session_order: VecDeque::new(),
            rich_lyric_fetch_cooldown_until: HashMap::new(),
            lyrics_generation: 0,
            ipc_lyrics_cache: None,
            metadata_signature_cache: std::cell::Cell::new(None),
            cover_fetch_tx,
            cover_fetch_rx,
            cover_fetch_inflight_url: None,
            cover_fetch_last_attempt_at: None,
            lyric_fetch_tx,
            lyric_fetch_rx,
            lyric_fetch_inflight_song_id: None,
            lyric_fetch_last_attempt_at: None,
            detail_info_rx: None,
            mpris_bridge,
            mpris_last_sync_at: Instant::now(),
            mpris_last_signature: None,
            mpris_last_playback: PlaybackRuntimeState::Stopped,
            api,
            audio_player,
            graphics_picker: Picker::halfblocks(),
            save_metadata_active: false,
            save_metadata_phase: SaveMetadataPhase::SourceSelect,
            save_metadata_source_index: 0,
            save_metadata_pending_save: None,
            save_metadata_matched_online_id: None,
            save_metadata_picked_item: None,
            save_metadata_id_input: None,
            save_metadata_target: None,
            save_metadata_fetch_key: None,
            save_metadata_fetch_source: None,
            save_metadata_fetch_start: None,
            save_metadata_direct: false,
            save_metadata_remote_fetch_tx: None,
            save_metadata_remote_fetch_rx: None,
        };

        eprintln!("[PRE-T0] +{:?} struct literal done", t_pre.elapsed());


        app.playlist.sort_mode = app.config.playlist_sort_mode;
        app.playlist.sort_direction = app.config.playlist_sort_direction;
        app.local_library.sort_mode = app.config.local_sort_mode;
        app.local_library.sort_direction = app.config.local_sort_direction;

        if let Some(dir) = app.rich_lyrics_overrides_dir.clone() {
            let _ = std::fs::create_dir_all(&dir);
            crate::app::state::migrate_legacy_overrides_file(
                &cache_root.join("tmplayer_matched_overrides.json"),
                &dir,
            );
            crate::app::state::strip_override_covers(&dir);
            if app.config.cache.clean_on_startup {
                let _ = cleanup_cache_dir(&dir, &app.config.cache);
            }
        }
        eprintln!("[PRE-T0] +{:?} override migration done", t_pre.elapsed());

        app.graphics_picker = build_graphics_picker(app.config.graphics_protocol);

        app.ensure_main_cava();
        eprintln!("[PRE-T0] +{:?} ensure_main_cava done", t_pre.elapsed());


        // Apply proxy at startup if configured
        if app.config.proxy_enabled && !app.config.proxy_address.is_empty() {
            let _ = app.rebuild_http_client();
            // Test proxy availability at startup
            match app.test_proxy_available().await {
                Ok(()) => {
                    app.set_toast(app.lang_text("代理可用", "Proxy available"));
                }
                Err(e) => {
                    app.config.proxy_enabled = false;
                    let _ = app.config.save();
                    let _ = app.rebuild_http_client();
                    app.set_toast(format!(
                        "{}: {}",
                        app.lang_text("代理不可用，已关闭代理", "Proxy unavailable, disabled"),
                        e
                    ));
                }
            }
        } else if app.config.proxy_enabled && app.config.proxy_address.is_empty() {
            // Proxy enabled but no address: disable
            app.config.proxy_enabled = false;
            let _ = app.config.save();
            app.set_toast(app.lang_text(
                "代理地址为空，已关闭代理",
                "Proxy address empty, disabled",
            ));
        }
        eprintln!("[PRE-T0] +{:?} proxy test done", t_pre.elapsed());


        // Auto-scan local library directories if configured
        // 只从缓存加载（~4ms），不启动后台扫描——冷磁盘上 WalkDir 会饿死主线程
        app.local_library.library.load_from_cache();
        eprintln!("[PRE-T0] +{:?} load_from_cache done", t_pre.elapsed());

        app.home_sidebar.local_dirs = app.config.local_library_dirs.clone();
        for dir in &app.config.local_library_dirs {
            let p = std::path::PathBuf::from(dir);
            if p.is_dir() {
                app.local_library.library_dir = Some(p.clone());
                break;
            }
        }
        let flags = app.local_sort_flags();
        app.local_library.rebuild_visible(&flags);
        app.rebuild_local_copy_index();
        app.load_downloaded_songs();
        eprintln!("[PRE-T0] +{:?} pre-t0 total", t_pre.elapsed());


        if let Some(cookie) = saved_cookie {
            let t0 = std::time::Instant::now();
            eprintln!("[START-DEBUG] t0 cookie path begin");
            match app.api.validate_cookie(&cookie).await {
                Ok(true) => {
                    eprintln!(
                        "[START-DEBUG] +{:?} after validate_cookie",
                        t0.elapsed()
                    );
                    app.session_cookie = app.api.session_cookie().map(|value| value.to_string());
                    app.complete_login_flow("已恢复上次登录，正在加载推荐歌单").await;
                    eprintln!(
                        "[START-DEBUG] +{:?} after complete_login_flow (cookie path done)",
                        t0.elapsed()
                    );
                    return Ok(app);
                }
                Ok(false) => {
                    let _ = session::clear_cookie();
                }
                Err(_) => {}
            }
        }

        app.refresh_qr_login().await;
        Ok(app)
    }

    pub async fn tick(&mut self) {
        self.tick_audio().await;
        self.tick_pending_streaming_seek().await;
        self.tick_cover_fetch();
        self.tick_lyric_fetch();
        self.tick_cloud_disk_fetch();
        self.tick_recognize();
        if let Some(rp) = self.recognize_player.as_mut() {
            rp.tick().await;
        }
        self.tick_recognize_lyrics();
        self.tick_local_track_match();
        self.tick_local_scan();
        self.tick_track_comments().await;
        self.tick_track_detail_info();
        self.tick_liked_song_refresh().await;
        self.tick_cloud_upload();
        self.tick_download();
        self.tick_playlist_detail_fetch();
        self.tick_metadata_write_apply().await;
        self.tick_deferred_cloud_upload().await;
        self.apply_mpris_control_events().await;
        self.sync_mpris_exposure();
        self.tick_main_cava();
        self.tick_search_box_animation();
        self.tick_home_sidebar_animation();
        self.tick_queue_panel_animation();
        self.tick_cloud_upload_panel_animation();
        self.refresh_queue_panel_cover();
        self.refresh_player_bar_cover();
        self.tick_startup_loading();
        self.tick_fullscreen_state();
        self.tick_fullscreen_transition();
        self.tick_save_metadata_fetch();
        self.tick_spectrogram();

        if self.page == Page::Login && self.login.method == LoginMethod::Qr {
            if self.login.qr_key.trim().is_empty() {
                return;
            }

            let now = Instant::now();
            if let Some(last) = self.qr_last_poll_at {
                if now.duration_since(last) < Duration::from_millis(1400) {
                    return;
                }
            }

            self.qr_last_poll_at = Some(now);
            self.check_qr_status_and_login().await;
        }
    }

    pub fn main_should_continuous_redraw(&self) -> bool {
        if self.fullscreen_transition.is_some() {
            return true;
        }

        if self.page == Page::Loading {
            return true;
        }

        if self.page == Page::FullscreenPlayback {
            // Only redraw continuously when playing (progress bar updates) or animating
            return self.playback_state == PlaybackRuntimeState::Playing
                || self.fullscreen_state.as_ref().map_or(false, |fs| {
                    fs.cover_anim_started.is_some()
                        || fs.playlist_slide_x != fs.playlist_slide_target_x
                });
        }

        if self.download_confirm.is_some() {
            return true;
        }

        if self.save_metadata_active {
            return true;
        }

        if self.cloud_match.active {
            return true;
        }

        if self.local_match_loading {
            return true;
        }

        // 识别弹窗独立播放器播放时保持连续重绘（主播放器可能空闲）。
        if self
            .recognize_player
            .as_ref()
            .map_or(false, |rp| rp.state() == crate::app::player::AudioPlayerState::Playing)
        {
            return true;
        }

        if self.playback_state == PlaybackRuntimeState::Playing {
            // On host pages only the player-bar spectrum needs continuous
            // animation; the progress bar updates fine at the idle cadence.
            // Fullscreen is handled above and keeps its own high FPS.
            return self.main_cava.is_some();
        }

        if self.playback_state == PlaybackRuntimeState::Paused && self.main_has_spectrum_tail() {
            return self.main_cava.is_some();
        }

        if matches!(self.overlay, Some(Overlay::SearchBox)) || self.search_box_anim_height > 0 {
            return true;
        }

        let target = if self.home_sidebar.expanded { 1.0 } else { 0.0 };
        if (self.home_sidebar.anim_progress - target).abs() > 0.001 {
            return true;
        }

        let q_target = if self.queue_panel.open { 1.0 } else { 0.0 };
        if (self.queue_panel.anim_progress - q_target).abs() > 0.001 {
            return true;
        }

        let cu_target = if self.cloud_upload_panel.open { 1.0 } else { 0.0 };
        if (self.cloud_upload_panel.anim_progress - cu_target).abs() > 0.001 {
            return true;
        }

        if self.cloud_upload_panel.is_visible() {
            return true;
        }

        if self
            .download_tasks
            .iter()
            .any(|t| matches!(t.status, DownloadStatus::Resolving | DownloadStatus::Downloading))
        {
            return true;
        }

        false
    }

    pub fn main_active_fps(&self) -> u32 {
        let base = self.config.ui_fps.clamp(10, 60);
        // Host pages never need the spectrum's high FPS; cap them at ui_fps.
        if self.page != Page::FullscreenPlayback {
            return base;
        }
        if self.playback_state == PlaybackRuntimeState::Playing {
            return self.config.spectrum_hz.clamp(base, 60);
        }

        if self.playback_state == PlaybackRuntimeState::Paused && self.main_has_spectrum_tail() {
            return self.config.spectrum_hz.clamp(base, 60);
        }

        base
    }

    pub fn main_idle_fps(&self) -> u32 {
        self.config.ui_fps.clamp(4, 12)
    }

    fn main_has_spectrum_tail(&self) -> bool {
        const TAIL_EPS: f32 = 0.003;
        self.main_cava_bars.iter().any(|&v| v > TAIL_EPS)
    }

    pub async fn handle_key(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press {
            return;
        }

        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
        {
            self.should_quit = true;
            return;
        }

        if key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
            && self.settings_keybind_rebinding.is_none()
        {
            self.toggle_page_lyrics();
            return;
        }

        if self.fullscreen_transition.is_some() {
            return;
        }

        // Fullscreen playback page handles all keys itself (bypass host overlays/hotkeys)
        // Exception: when a host overlay is open (e.g. track_detail, settings, download, cloud match), route to overlay handler
        if self.page == Page::FullscreenPlayback {
            if self.track_detail.is_some() {
                self.handle_track_detail_key(key).await;
            } else if self.u_choice.is_some() || self.u_id_input.is_some() || self.u_compare.is_some() {
                self.handle_u_match_key(key).await;
            } else if self.queue_panel.is_fully_open() {
                if self.try_handle_queue_panel_playback_hotkey(key).await {
                    return;
                }
                self.handle_queue_panel_key(key).await;
            } else if self.cloud_upload_panel.is_fully_open() {
                self.handle_cloud_upload_panel_key(key);
            } else if self.cloud_match.active {
                self.handle_cloud_match_key(key).await;
            } else if self.download_confirm.is_some() {
                self.handle_download_confirm_key(key).await;
            } else if self.save_metadata_active {
                self.handle_save_metadata_key(key).await;
            } else if self.overlay.is_some() {
                self.handle_overlay_key(self.overlay.unwrap(), key).await;
            } else if keybind_matches(&self.config.keybind_cloud_upload_progress, key) {
                self.toggle_cloud_upload_panel();
            } else {
                self.handle_fullscreen_playback_key(key).await;
            }
            return;
        }

        if self.track_detail.is_some() {
            self.handle_track_detail_key(key).await;
            return;
        }

        if self.u_choice.is_some() || self.u_id_input.is_some() || self.u_compare.is_some() {
            self.handle_u_match_key(key).await;
            return;
        }

        if self.cloud_match.active {
            self.handle_cloud_match_key(key).await;
            return;
        }

        if self.recognition.active()
            && self.download_confirm.is_none()
            && !self.save_metadata_active
            && !self.cloud_upload_panel.is_fully_open()
        {
            self.handle_recognize_key(key).await;
            return;
        }

        if self.spectrogram.is_some() {
            self.handle_spectrogram_key(key).await;
            return;
        }

        if self.download_confirm.is_some() {
            self.handle_download_confirm_key(key).await;
            return;
        }

        if self.save_metadata_active {
            self.handle_save_metadata_key(key).await;
            return;
        }

        if self.queue_panel.is_fully_open() {
            if self.try_handle_queue_panel_playback_hotkey(key).await {
                return;
            }
            self.handle_queue_panel_key(key).await;
            return;
        }

        if self.cloud_upload_panel.is_fully_open() {
            self.handle_cloud_upload_panel_key(key);
            return;
        }

        let adding_local_dir = self.page == Page::Home
            && self.home_sidebar.expanded
            && self.home_sidebar.focused_section == HomeSidebarSection::LocalLibrary
            && self.home_sidebar.adding_local_dir.is_some();

        if self.page != Page::Login
            && key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('k') | KeyCode::Char('K'))
            && !matches!(self.overlay, Some(Overlay::SettingsKeybinds))
            && !adding_local_dir
        {
            self.open_keybind_settings();
            return;
        }

        if self.page != Page::Login
            && key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('i') | KeyCode::Char('I'))
            && !adding_local_dir
        {
            if let Some(track) = self.now_playing.clone() {
                let already_showing = self.track_detail.as_ref().map_or(false, |d| d.view.track.song_id == track.song_id);
                if !already_showing {
                    self.open_track_detail(track).await;
                }
            }
            return;
        }

        if self.page != Page::Login
            && key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('o') | KeyCode::Char('O'))
            && !adding_local_dir
        {
            if self.now_playing.as_ref().map_or(false, |t| t.is_local) {
                self.start_save_metadata_workflow(None).await;
            } else {
                self.set_toast("仅支持本地文件 / Local files only");
            }
            return;
        }

        // 主页 Alt+↑/↓：调整本程序音量（与全屏同源、持久化、重启保持）。
        if self.page != Page::Login
            && key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Up | KeyCode::Down)
            && !adding_local_dir
        {
            let delta = if matches!(key.code, KeyCode::Up) {
                0.05
            } else {
                -0.05
            };
            self.adjust_app_volume(delta);
            return;
        }

        if let Some(overlay) = self.overlay {
            self.handle_overlay_key(overlay, key).await;
            return;
        }

        if self.page == Page::Loading {
            return;
        }

        if keybind_matches(&self.config.keybind_cloud_match_or_upload_current, key) {
            self.handle_home_cloud_action().await;
            return;
        }

        if self.page != Page::Login
            && !adding_local_dir
            && self.try_handle_configured_hotkey(key).await
        {
            return;
        }

        match self.page {
            Page::Login => self.handle_login_key(key).await,
            Page::Loading => {}
            Page::Home => self.handle_home_key(key).await,
            Page::Playlist => self.handle_playlist_key(key).await,
            Page::Author => self.handle_author_key(key).await,
            Page::Search => self.handle_search_key(key).await,
            Page::LocalLibrary => self.handle_local_library_key(key).await,
            Page::FullscreenPlayback => {}
        }
    }

    pub async fn handle_mouse(&mut self, mouse: MouseEvent) {
        if self.page == Page::Login || self.page == Page::Loading {
            return;
        }

        if self.fullscreen_transition.is_some() {
            return;
        }

        let col = mouse.column;
        let row = mouse.row;

        match mouse.kind {
            MouseEventKind::ScrollUp => {
                if self.recognition.active() {
                    return;
                }
                self.handle_content_scroll(col, row, false).await;
            }
            MouseEventKind::ScrollDown => {
                if self.recognition.active() {
                    return;
                }
                self.handle_content_scroll(col, row, true).await;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                // 识别弹窗模态：优先处理弹窗内的进度条，其余事件不落到下层。
                if self.recognition.active() {
                    self.handle_recognize_click(col, row);
                    return;
                }
                // Fullscreen playback mouse handling
                if self.page == Page::FullscreenPlayback {
                    if self.handle_fullscreen_click(col, row).await {
                        return;
                    }
                }

                if matches!(self.overlay, Some(Overlay::SearchBox)) {
                    self.handle_search_box_click(col, row);
                    return;
                }

                if self.overlay.is_some() {
                    return;
                }

                if self.handle_content_click(col, row).await {
                    return;
                }

                if let Some(rect) = self.player_bar_hits.prev {
                    if rect.contains(col, row) {
                        self.play_previous_hotkey().await;
                        return;
                    }
                }
                if let Some(rect) = self.player_bar_hits.play_pause {
                    if rect.contains(col, row) {
                        self.toggle_play_pause_hotkey().await;
                        return;
                    }
                }
                if let Some(rect) = self.player_bar_hits.next {
                    if rect.contains(col, row) {
                        self.play_next_hotkey().await;
                        return;
                    }
                }
                if let Some(rect) = self.player_bar_hits.mode {
                    if rect.contains(col, row) {
                        self.playback_repeat_mode = self.playback_repeat_mode.next();
                        return;
                    }
                }
                if let Some(rect) = self.player_bar_hits.like {
                    if rect.contains(col, row) {
                        self.toggle_like_hotkey().await;
                        return;
                    }
                }
                if let Some(rect) = self.player_bar_hits.progress {
                    if rect.contains(col, row) {
                        let relative_x = col.saturating_sub(rect.x) as f32;
                        let ratio = if rect.width <= 1 {
                            0.0
                        } else {
                            (relative_x / (rect.width - 1) as f32).clamp(0.0, 1.0)
                        };
                        self.seek_to_ratio(ratio);
                    }
                }
                if let Some(rect) = self.player_bar_hits.page_lyrics_toggle {
                    if rect.contains(col, row) {
                        self.toggle_page_lyrics();
                        return;
                    }
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if self.recognition.active() {
                    self.handle_recognize_drag(col, row);
                } else if self.page == Page::FullscreenPlayback {
                    self.handle_fullscreen_drag(col, row);
                } else {
                    self.handle_progress_drag(col, row);
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if self.recognition.active() {
                    if let Some(ratio) = self.recognize_drag_progress_ratio.take() {
                        self.seek_recognize_to_ratio(ratio);
                    }
                    self.recognize_drag_last_seek_at = None;
                    return;
                }
                if self.page == Page::FullscreenPlayback {
                    if let Some(ratio) = self.drag_progress_ratio.take() {
                        self.seek_to_ratio(ratio);
                        self.drag_last_seek_at = Some(Instant::now());
                    }
                } else if let Some(ratio) = self.drag_progress_ratio.take() {
                    self.seek_to_ratio(ratio);
                    self.drag_last_seek_at = Some(Instant::now());
                }
            }
            _ => {}
        }
    }

    async fn handle_fullscreen_click(&mut self, col: u16, row: u16) -> bool {
        let hits = self.fullscreen_hits;

        if let Some(rect) = hits.prev {
            if rect.contains(col, row) {
                self.play_previous_hotkey().await;
                return true;
            }
        }
        if let Some(rect) = hits.play_pause {
            if rect.contains(col, row) {
                self.toggle_play_pause_hotkey().await;
                return true;
            }
        }
        if let Some(rect) = hits.next {
            if rect.contains(col, row) {
                self.play_next_hotkey().await;
                return true;
            }
        }
        if let Some(rect) = hits.repeat {
            if rect.contains(col, row) {
                self.playback_repeat_mode = self.playback_repeat_mode.next();
                return true;
            }
        }
        if let Some(rect) = hits.progress {
            if rect.contains(col, row) {
                let relative_x = col.saturating_sub(rect.x) as f32;
                let ratio = if rect.width <= 1 {
                    0.0
                } else {
                    (relative_x / (rect.width - 1) as f32).clamp(0.0, 1.0)
                };
                self.seek_to_ratio(ratio);
                return true;
            }
        }
        if let Some(rect) = hits.volume {
            if rect.contains(col, row) {
                let relative_x = col.saturating_sub(rect.x + 1) as f32;
                let inner_w = rect.width.saturating_sub(2) as f32;
                let ratio = if inner_w <= 0.0 {
                    0.0
                } else {
                    (relative_x / inner_w).clamp(0.0, 1.0)
                };
                self.set_volume(ratio);
                return true;
            }
        }
        false
    }

    fn handle_fullscreen_drag(&mut self, col: u16, row: u16) {
        let Some(rect) = self.fullscreen_hits.progress else {
            return;
        };
        if !rect.contains(col, row) {
            return;
        }
        let relative_x = col.saturating_sub(rect.x) as f32;
        let ratio = if rect.width <= 1 {
            0.0
        } else {
            (relative_x / (rect.width - 1) as f32).clamp(0.0, 1.0)
        };
        self.drag_progress_ratio = Some(ratio);
        let now = Instant::now();
        let throttle = Duration::from_millis(40);
        let should_seek = self
            .drag_last_seek_at
            .map(|last| now.saturating_duration_since(last) >= throttle)
            .unwrap_or(true);
        if should_seek {
            self.seek_to_ratio(ratio);
            self.drag_last_seek_at = Some(now);
        }
    }

    fn handle_progress_drag(&mut self, col: u16, row: u16) {
        let Some(rect) = self.player_bar_hits.progress else {
            return;
        };
        if !rect.contains(col, row) {
            return;
        }
        let relative_x = col.saturating_sub(rect.x) as f32;
        let ratio = if rect.width <= 1 {
            0.0
        } else {
            (relative_x / (rect.width - 1) as f32).clamp(0.0, 1.0)
        };
        self.drag_progress_ratio = Some(ratio);
        let now = Instant::now();
        let throttle = Duration::from_millis(40);
        let should_seek = self
            .drag_last_seek_at
            .map(|last| now.saturating_duration_since(last) >= throttle)
            .unwrap_or(true);
        if should_seek {
            self.seek_to_ratio(ratio);
            self.drag_last_seek_at = Some(now);
        }
    }

    fn seek_recognize_to_ratio(&mut self, ratio: f32) {
        if let Some(rp) = self.recognize_player.as_mut() {
            rp.seek_to_ratio(ratio);
        }
    }

    fn recognize_hit_ratio(&self, col: u16, rect: HitRect) -> f32 {
        let relative_x = col.saturating_sub(rect.x) as f32;
        if rect.width <= 1 {
            0.0
        } else {
            (relative_x / (rect.width - 1) as f32).clamp(0.0, 1.0)
        }
    }

    fn handle_recognize_click(&mut self, col: u16, row: u16) {
        let Some(rect) = self.recognize_progress_hit else {
            return;
        };
        if !rect.contains(col, row) {
            return;
        }
        self.seek_recognize_to_ratio(self.recognize_hit_ratio(col, rect));
    }

    fn handle_recognize_drag(&mut self, col: u16, row: u16) {
        let Some(rect) = self.recognize_progress_hit else {
            return;
        };
        if !rect.contains(col, row) {
            return;
        }
        let ratio = self.recognize_hit_ratio(col, rect);
        self.recognize_drag_progress_ratio = Some(ratio);
        let now = Instant::now();
        let throttle = Duration::from_millis(40);
        let should_seek = self
            .recognize_drag_last_seek_at
            .map(|last| now.saturating_duration_since(last) >= throttle)
            .unwrap_or(true);
        if should_seek {
            self.seek_recognize_to_ratio(ratio);
            self.recognize_drag_last_seek_at = Some(now);
        }
    }

    fn player_bar_contains(&self, col: u16, row: u16) -> bool {
        self.player_bar_hits
            .prev
            .map(|rect| rect.contains(col, row))
            .unwrap_or(false)
            || self
                .player_bar_hits
                .play_pause
                .map(|rect| rect.contains(col, row))
                .unwrap_or(false)
            || self
                .player_bar_hits
                .next
                .map(|rect| rect.contains(col, row))
                .unwrap_or(false)
            || self
                .player_bar_hits
                .progress
                .map(|rect| rect.contains(col, row))
                .unwrap_or(false)
    }

    async fn handle_content_scroll(&mut self, col: u16, row: u16, forward: bool) {
        if self.overlay.is_some() || self.player_bar_contains(col, row) {
            return;
        }

        match self.page {
            Page::Search => {
                if forward {
                    self.advance_search_focus().await;
                } else {
                    let _ = self.search.focus_prev();
                }
            }
            Page::Playlist => {
                if forward {
                    let _ = self.playlist.focus_next();
                } else {
                    let _ = self.playlist.focus_prev();
                }
            }
            Page::LocalLibrary => {
                if forward {
                    self.local_library.focus_next();
                } else {
                    self.local_library.focus_prev();
                }
            }
            _ => {}
        };
    }

    async fn advance_search_focus(&mut self) {
        if self.search.results.is_empty() {
            return;
        }

        if self.search.focus_next() {
            if self.search.focused_idx + 1 == self.search.results.len() {
                match self.load_more_search_results().await {
                    Ok(_) => {}
                    Err(err) => {
                        self.search.status_line = format!("加载更多失败: {}", err);
                    }
                }
            }
            return;
        }

        let before = self.search.results.len();
        match self.load_more_search_results().await {
            Ok(added) if added > 0 => {
                self.search.set_focus(before);
            }
            Ok(_) => {}
            Err(err) => {
                self.search.status_line = format!("加载更多失败: {}", err);
            }
        }
    }

    pub fn clear_player_bar_hits(&mut self) {
        self.player_bar_hits = PlayerBarHitTargets::default();
    }

    pub fn set_player_bar_hits(&mut self, hits: PlayerBarHitTargets) {
        self.player_bar_hits = hits;
    }

    pub fn clear_content_hits(&mut self) {
        self.home_sidebar_panel_hit = None;
        self.home_sidebar_playlist_hits.clear();
        self.home_tile_hits.clear();
        self.playlist_track_hits.clear();
        self.author_tile_hits.clear();
        self.search_item_hits.clear();
        self.local_library_track_hits.clear();
    }

    pub fn set_home_sidebar_panel_hit(&mut self, rect: Option<HitRect>) {
        self.home_sidebar_panel_hit = rect;
    }

    pub fn set_home_sidebar_anim_span_cells(&mut self, span_cells: u16) {
        self.home_sidebar_anim_span_cells = span_cells.max(1);
    }

    pub fn push_home_sidebar_playlist_hit(&mut self, rect: HitRect, hit: HomeSidebarHit) {
        self.home_sidebar_playlist_hits.push((rect, hit));
    }

    pub fn push_home_tile_hit(&mut self, rect: HitRect, index: usize) {
        self.home_tile_hits.push((rect, index));
    }

    pub fn push_playlist_track_hit(&mut self, rect: HitRect, index: usize) {
        self.playlist_track_hits.push((rect, index));
    }

    pub fn push_author_tile_hit(&mut self, rect: HitRect, index: usize) {
        self.author_tile_hits.push((rect, index));
    }

    pub fn push_search_item_hit(&mut self, rect: HitRect, index: usize) {
        self.search_item_hits.push((rect, index));
    }

    pub fn push_local_library_track_hit(&mut self, rect: HitRect, index: usize) {
        self.local_library_track_hits.push((rect, index));
    }

    pub fn drag_progress_ratio(&self) -> Option<f32> {
        self.drag_progress_ratio
    }

    pub fn recognize_drag_progress_ratio(&self) -> Option<f32> {
        self.recognize_drag_progress_ratio
    }

    pub fn playback_position(&self) -> Duration {
        self.audio_player.position()
    }

    pub fn ipc_cover_color(&mut self) -> String {
        let Some(bytes) = self.now_playing.as_ref().and_then(|t| t.cover.as_deref()) else {
            self.ipc_cover_color_cache = None;
            return String::new();
        };
        let hash = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            bytes.hash(&mut h);
            h.finish()
        };
        if let Some((cached_hash, color)) = &self.ipc_cover_color_cache {
            if *cached_hash == hash {
                return color.clone();
            }
        }
        let color = crate::render::dominant_color::dominant_rgb_from_image_bytes(bytes)
            .map(|(r, g, b)| format!("#{:02x}{:02x}{:02x}", r, g, b))
            .unwrap_or_default();
        self.ipc_cover_color_cache = Some((hash, color.clone()));
        color
    }

    pub fn playback_duration(&self) -> Duration {
        if let Some(duration) = self.audio_player.duration() {
            return duration;
        }

        if let Some(track) = self.now_playing.as_ref() {
            return Duration::from_millis(track.duration_ms.max(0) as u64);
        }

        Duration::from_secs(0)
    }

    /// Returns (downloaded_bytes, total_bytes) for streaming buffer progress.
    /// Returns None if not streaming or if total is unknown.
    pub fn buffer_progress(&mut self) -> Option<(u64, u64)> {
        self.audio_player.recv_progress()
    }

    pub fn now_playing_artist_text(&self) -> String {
        self.now_playing
            .as_ref()
            .map(|track| track.artist.clone())
            .unwrap_or_default()
    }

    /// NetEase song id to use for like/cloud of the currently playing track.
    /// Online tracks: their own `song_id`. Local tracks matched online: the
    /// matched online id (`scrobble_online_song_id`). Unmatched local tracks
    /// (or nothing playing): `None`.
    pub(crate) fn now_playing_online_song_id(&self) -> Option<String> {
        if self.now_playing.as_ref().map_or(false, |t| t.is_local) {
            self.scrobble_online_song_id.clone()
        } else {
            self.now_playing.as_ref().map(|t| t.song_id.clone())
        }
    }

    pub fn main_spectrum_braille_rows(&self) -> (String, String) {
        let bar_count = self.main_cava_bars.len();
        let pairs = (bar_count / 2).min(10);
        let mut top = String::with_capacity(pairs);
        let mut bottom = String::with_capacity(pairs);
        for i in 0..pairs {
            let left = self.main_cava_bars[i * 2].clamp(0.0, 1.0);
            let right = if i * 2 + 1 < bar_count {
                self.main_cava_bars[i * 2 + 1].clamp(0.0, 1.0)
            } else {
                0.0
            };
            let left_px = (left * 8.0).round() as u8;
            let right_px = (right * 8.0).round() as u8;
            let left_top = left_px.saturating_sub(4).min(4);
            let left_bottom = left_px.min(4);
            let right_top = right_px.saturating_sub(4).min(4);
            let right_bottom = right_px.min(4);
            top.push(braille_from_two_bars(left_top, right_top));
            bottom.push(braille_from_two_bars(left_bottom, right_bottom));
        }
        (top, bottom)
    }

    fn ensure_main_cava(&mut self) {
        if !crate::audio::cava::is_available() {
            self.main_cava = None;
            self.main_cava_bars.fill(0.0);
            return;
        }

        let bar_count = bar_number_to_count(self.config.bar_number);

        // Recreate cava if bar count changed
        if self.main_cava.is_some() && self.main_cava_bars.len() != bar_count {
            self.main_cava = None;
        }

        if self.main_cava.is_some() {
            return;
        }

        self.main_cava_bars = vec![0.0; bar_count];

        let cfg = CavaConfig {
            framerate_hz: self.config.spectrum_hz.max(20),
            bars: bar_count,
            channels: CavaChannels::Mono,
            reverse: false,
        };

        self.main_cava = CavaRunner::start(cfg).ok();
    }

    pub fn main_cava_bars(&self) -> &[f32] {
        &self.main_cava_bars
    }

    fn tick_main_cava(&mut self) {
        if !crate::audio::cava::is_available() {
            self.main_cava = None;
            self.main_cava_bars.fill(0.0);
            return;
        }

        let now = Instant::now();
        let interval = Duration::from_millis((1000 / self.config.spectrum_hz.max(1)) as u64);
        if now.duration_since(self.main_cava_last_tick) < interval {
            return;
        }
        self.main_cava_last_tick = now;

        self.ensure_main_cava();

        let Some(cava) = self.main_cava.as_ref() else {
            self.main_cava_bars.fill(0.0);
            return;
        };

        let bars = cava.latest_bars();
        self.main_cava_bars.fill(0.0);
        for (idx, value) in bars
            .iter()
            .copied()
            .take(self.main_cava_bars.len())
            .enumerate()
        {
            self.main_cava_bars[idx] = value.clamp(0.0, 1.0);
        }
    }

    fn set_volume(&mut self, ratio: f32) {
        let vol = ratio.clamp(0.0, 1.0);
        // In fullscreen, the volume bar controls this app's own volume
        // (rodio sink), independent of the system mixer. Elsewhere keep
        // controlling the system volume.
        if let Some(fs) = self.fullscreen_state.as_mut() {
            fs.player.volume = vol;
            drop(fs);
            self.audio_player.set_app_volume(vol);
            self.config.app_volume = vol;
            let _ = self.config.save();
            return;
        }
        if let Ok(sys) = crate::audio::system_volume::SystemVolume::try_new() {
            let current = sys.get().unwrap_or(vol);
            let delta = vol - current;
            let _ = sys.set_delta(delta);
        }
    }

    /// Adjust this app's own volume (rodio sink) by `delta`, persisting it to
    /// config so it matches the fullscreen volume and survives restart.
    fn adjust_app_volume(&mut self, delta: f32) {
        let cur = self.audio_player.app_volume();
        let v = (cur + delta).clamp(0.0, 1.0);
        self.audio_player.set_app_volume(v);
        self.config.app_volume = v;
        let _ = self.config.save();
        let pct = (v * 100.0) as u32;
        self.set_toast(format!("音量 {pct}% / Volume {pct}%"));
    }

    fn seek_to_ratio(&mut self, ratio: f32) {
        if self.now_playing.is_none() {
            return;
        }

        let fallback_total = self
            .now_playing
            .as_ref()
            .map(|track| Duration::from_millis(track.duration_ms.max(0) as u64));

        // Streaming tracks can't be seeked from the local cache file: the
        // target may not be downloaded yet. Queue the seek; the async tick
        // restarts the stream from the target byte offset.
        if self.audio_player.is_streaming() {
            // If the whole song is already cached, seek inside the local
            // `.audio` file instead of restarting the stream (no re-download).
            if let Some(track) = self.now_playing.as_ref() {
                let quality = self.config.audio_quality.as_api_level();
                if self
                    .audio_player
                    .seek_cached_file(&track.song_id, quality, ratio, fallback_total)
                    .unwrap_or(false)
                {
                    eprintln!(
                        "[STREAM-SEEK] seek via complete cache file, ratio={:.3} (no re-download)",
                        ratio
                    );
                    self.playback_state = map_audio_state(self.audio_player.state());
                    return;
                }
            }
            eprintln!("[STREAM-SEEK] seek_to_ratio -> streaming, ratio={:.3} queued", ratio);
            self.pending_streaming_seek = Some(ratio);
            self.playback_state = map_audio_state(self.audio_player.state());
            return;
        }

        match self.audio_player.seek_to_ratio(ratio, fallback_total) {
            Ok(true) => {}
            Ok(false) => {
                self.set_runtime_status(self.lang_text("尚未缓冲到该位置", "Not buffered yet"));
            }
            Err(_) => {}
        }
        self.playback_state = map_audio_state(self.audio_player.state());
    }

    /// Handles queued seeks on streaming tracks.
    ///
    /// The heavy work (URL resolution, Range restart, decode) runs in a
    /// detached task and the decoded result is sent back through a channel;
    /// this tick only drains results and swaps the audio sink. Network stalls
    /// therefore never block the main event loop.
    async fn tick_pending_streaming_seek(&mut self) {
        // Drain a completed restart.
        if let Some(rx) = self.streaming_seek_rx.take() {
            match rx.try_recv() {
                Ok(Ok(package)) => {
                    let still_current = self.now_playing.as_ref().map(|t| t.song_id.as_str())
                        == Some(package.song_id.as_str());
                    if !still_current {
                        eprintln!("[STREAM-SEEK] stale restart discarded (song changed)");
                        return; // stale restart, discard (download aborts on drop)
                    }
                    match self.audio_player.attach_streaming_decoder(package) {
                        Ok(()) => {
                            eprintln!(
                                "[STREAM-SEEK] restart attached OK, position={:?}",
                                self.audio_player.position()
                            );
                            self.playback_state = PlaybackRuntimeState::Playing;
                        }
                        Err(err) => {
                            let msg = format!(
                                "{}: {}",
                                self.lang_text("跳跃失败", "Seek failed"),
                                err
                            );
                            eprintln!("[STREAM-SEEK] attach error: {}", err);
                            self.set_runtime_status(msg.clone());
                            if let Some(fs) = self.fullscreen_state.as_mut() {
                                fs.set_toast(msg);
                            }
                        }
                    }
                }
                Ok(Err(err)) => {
                    let msg = format!(
                        "{}: {}",
                        self.lang_text("跳跃失败", "Seek failed"),
                        err
                    );
                    eprintln!("[STREAM-SEEK] restart task error: {}", err);
                    self.set_runtime_status(msg.clone());
                    if let Some(fs) = self.fullscreen_state.as_mut() {
                        fs.set_toast(msg);
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    // The spawned task ended without sending a result (panic or
                    // abort). Dropping the dead receiver lets future seeks spawn.
                    eprintln!("[STREAM-SEEK] restart task died without a result (disconnected)");
                    let msg = format!(
                        "{}: 任务中断",
                        self.lang_text("跳跃失败", "Seek failed")
                    );
                    self.set_runtime_status(msg.clone());
                    if let Some(fs) = self.fullscreen_state.as_mut() {
                        fs.set_toast(msg);
                    }
                }
                Err(TryRecvError::Empty) => {
                    // Task still running: keep the receiver for later.
                    self.streaming_seek_rx = Some(rx);
                }
            }
        }

        if self.pending_streaming_seek.is_none() {
            return;
        }
        if !self.audio_player.is_streaming() {
            self.pending_streaming_seek = None;
            return;
        }
        // Only one restart in flight at a time.
        if self.streaming_seek_rx.is_some() {
            return;
        }
        let now = Instant::now();
        if let Some(last) = self.last_streaming_seek_at {
            if now.saturating_duration_since(last) < Duration::from_millis(700) {
                return;
            }
        }
        let Some(ratio) = self.pending_streaming_seek.take() else {
            return;
        };
        self.last_streaming_seek_at = Some(now);

        let Some(track) = self.now_playing.clone() else {
            return;
        };
        let Some(total_duration) = self.audio_player.duration().or_else(|| {
            (track.duration_ms > 0).then(|| Duration::from_millis(track.duration_ms as u64))
        }) else {
            return;
        };
        let ratio = ratio.clamp(0.0, 1.0);

        let seeking_msg = self.lang_text("正在跳跃…", "Seeking…");
        self.set_runtime_status(self.lang_text("正在跳跃", "Seeking"));
        if let Some(fs) = self.fullscreen_state.as_mut() {
            fs.set_toast(seeking_msg);
        }

        // Local buffer seek: when the current online stream is an in-progress
        // full-body download, decode the seek from the local .part file instead
        // of starting a new download — the decoder blocks only until the target
        // bytes are written, so seeking lands as soon as the network catches up.
        if self.audio_player.can_local_stream_seek() {
            let local_seek_parts = self.audio_player.local_seek_parts();
            let lossless = self.audio_player.stream_is_lossless();
            let fingerprint = self.audio_player.stream_url_fingerprint();
            let progress_rx = self.audio_player.progress_receiver();
            if let (Some((state, tmp_path)), Some(fp), Some(progress_rx)) =
                (local_seek_parts, fingerprint, progress_rx)
            {
                let song_id = track.song_id.clone();
                let target = total_duration.mul_f32(ratio);
                let full_duration = total_duration;
                eprintln!(
                    "[STREAM-SEEK] spawn local seek: song_id={} ratio={:.3} target={:?} full_duration={:?} lossless={}",
                    song_id, ratio, target, full_duration, lossless,
                );
                let (tx, rx) = mpsc::channel();
                self.streaming_seek_rx = Some(rx);
                tokio::spawn(async move {
                    let result = AudioPlayer::build_local_seek_package(
                        state,
                        tmp_path,
                        song_id,
                        target,
                        ratio,
                        full_duration,
                        progress_rx,
                        fp,
                        lossless,
                    )
                    .await
                    .map_err(|e| e.to_string());
                    let _ = tx.send(result);
                });
                return;
            }
            // Any part missing (e.g. the download just finished): fall through
            // to the restart task below.
            eprintln!(
                "[STREAM-SEEK] local seek unavailable (missing parts), falling back to restart task"
            );
        }

        let mut api = self.api.clone();
        let cookie = self.api.session_cookie().map(|s| s.to_string());
        let proxy_enabled = self.config.proxy_enabled;
        let proxy_address = self.config.proxy_address.clone();
        let song_id = track.song_id.clone();
        let quality = self.config.audio_quality.as_api_level().to_string();
        // Full-body restart streams (lossless) can be cached; the cache path is
        // computed inside the detached task once the URL (and its fingerprint)
        // is known, so it is only used for the current source.
        let audio_cache_dir = resolve_cache_root(&self.config).join("audio");

        eprintln!(
            "[STREAM-SEEK] spawn restart: song_id={} ratio={:.3} target={:?} full_duration={:?} proxy_enabled={}",
            song_id,
            ratio,
            total_duration.mul_f32(ratio),
            total_duration,
            proxy_enabled,
        );

        let (tx, rx) = mpsc::channel();
        self.streaming_seek_rx = Some(rx);

        tokio::spawn(async move {
            let result = async {
                let result = api
                    .song_stream_url_with_quality(&song_id, &quality)
                    .await
                    .map_err(|e| e.to_string())?;
                let fingerprint = cache_fingerprint_for_url(&result.url);
                let target = total_duration.mul_f32(ratio);
                // Lossless formats (FLAC…) can't be decoded from the middle of
                // the file: the symphonia FLAC demuxer requires the leading
                // "fLaC" magic + STREAMINFO metadata. Force a full-body download
                // and skip via the decoder's seek table instead of a Range seek.
                let lossless = matches!(result.format_type.as_str(), "flac" | "ape" | "wav");
                let start_offset = if !lossless && result.size > 0 {
                    (result.size as f64 * ratio as f64).round() as u64
                } else {
                    0
                };
                let force_decoder_skip = lossless.then_some(target);
                eprintln!(
                    "[STREAM-SEEK] restart plan: format_type={} lossless={} start_offset={} force_decoder_skip={:?}",
                    result.format_type, lossless, start_offset, force_decoder_skip,
                );

                // When proxy is enabled, use a proxy-enabled client and rewrite
                // the CDN URL https→http so unblockneteasemusic can intercept it.
                let (stream_http, stream_url) =
                    build_stream_client(&api, proxy_enabled, &proxy_address, &result.url);

                // A lossless restart downloads the full body (start_offset=0,
                // Range is useless for FLAC/APE/WAV), so it is the complete
                // song and can be cached like a normal full download. A Range
                // restart (lossy) is only a suffix of the song and must never
                // be renamed over the complete cache file, so it stays no-cache.
                let restart_cache_path = lossless.then(|| {
                    song_cache_path(&audio_cache_dir, &song_id, &quality, &fingerprint)
                });
                let (progress_tx, progress_rx) = watch::channel::<(u64, u64)>((0, 0));
                let download = StreamingDownload::start(
                    &stream_http,
                    &stream_url,
                    restart_cache_path,
                    true, // unique tmp: never truncate a stream's active .part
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
                    song_id.clone(),
                    target,
                    total_duration,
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

    pub async fn fullscreen_tick_playback(&mut self) {
        self.tick_audio().await;
        self.tick_pending_streaming_seek().await;
        self.tick_cover_fetch();
        self.tick_lyric_fetch();
        self.apply_mpris_control_events().await;
        self.sync_mpris_exposure();
    }

    async fn apply_mpris_control_events(&mut self) {
        for event in self.mpris_bridge.drain_control_events() {
            match event {
                MprisControlEvent::Play => self.mpris_play().await,
                MprisControlEvent::Pause => self.mpris_pause(),
                MprisControlEvent::PlayPause => self.toggle_play_pause_hotkey().await,
                MprisControlEvent::Stop => {
                    self.audio_player.stop();
                    self.playback_state = PlaybackRuntimeState::Stopped;
                }
                MprisControlEvent::Next => self.play_next_hotkey().await,
                MprisControlEvent::Previous => self.play_previous_hotkey().await,
                MprisControlEvent::SeekRelativeMicros(delta) => self.mpris_seek_relative(delta),
                MprisControlEvent::SeekAbsoluteMicros(pos) => self.mpris_seek_absolute(pos),
            }
        }
    }

    async fn mpris_play(&mut self) {
        if self.now_playing.is_none() {
            return;
        }
        if self.playback_state == PlaybackRuntimeState::Stopped {
            let index = self.queue_lock().index;
            if let Some(index) = index {
                self.play_queue_index(index, false).await;
            }
            return;
        }
        if self.playback_state == PlaybackRuntimeState::Paused {
            self.audio_player.toggle_play_pause();
            self.playback_state = map_audio_state(self.audio_player.state());
        }
    }

    fn mpris_pause(&mut self) {
        if self.playback_state == PlaybackRuntimeState::Playing {
            self.audio_player.toggle_play_pause();
            self.playback_state = map_audio_state(self.audio_player.state());
        }
    }

    fn mpris_seek_relative(&mut self, delta_micros: i64) {
        let total = self.playback_duration();
        let total_micros = total.as_micros();
        if total_micros == 0 {
            return;
        }

        let current_micros = self.audio_player.position().as_micros() as i128;
        let target = (current_micros + delta_micros as i128).clamp(0, total_micros as i128);
        let ratio = (target as f64 / total_micros as f64) as f32;
        self.seek_to_ratio(ratio);
    }

    fn mpris_seek_absolute(&mut self, position_micros: i64) {
        let total = self.playback_duration();
        let total_micros = total.as_micros();
        if total_micros == 0 {
            return;
        }

        let target = (position_micros as i128).clamp(0, total_micros as i128);
        let ratio = (target as f64 / total_micros as f64) as f32;
        self.seek_to_ratio(ratio);
    }

    fn sync_mpris_exposure(&mut self) {
        let now = Instant::now();
        let signature = self
            .now_playing
            .as_ref()
            .map(mpris_metadata_signature)
            .unwrap_or(0);

        let metadata_changed = self.mpris_last_signature != Some(signature);
        let playback_changed = self.mpris_last_playback != self.playback_state;
        let periodic_tick =
            now.duration_since(self.mpris_last_sync_at) >= Duration::from_millis(900);

        if !metadata_changed && !playback_changed && !periodic_tick {
            return;
        }

        let payload = MprisSyncPayload {
            playback: self.playback_state,
            position: self.audio_player.position(),
            track: if metadata_changed {
                self.now_playing.clone()
            } else {
                None
            },
        };

        self.mpris_bridge.update(payload);
        self.mpris_last_sync_at = now;
        self.mpris_last_playback = self.playback_state;
        if metadata_changed {
            self.mpris_last_signature = Some(signature);
        }
    }

    pub fn fullscreen_metadata_signature(&self) -> u64 {
        if let Some((at, sig)) = self.metadata_signature_cache.get() {
            if at.elapsed() < std::time::Duration::from_millis(150) {
                return sig;
            }
        }
        let sig = self.compute_metadata_signature();
        self.metadata_signature_cache.set(Some((Instant::now(), sig)));
        sig
    }

    fn compute_metadata_signature(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.queue_lock().tracks.len().hash(&mut hasher);
        self.queue_lock().index.hash(&mut hasher);

        for track in &self.queue_lock().tracks {
            track.song_id.hash(&mut hasher);
            track.duration_ms.hash(&mut hasher);
        }

        if let Some(track) = self.now_playing.as_ref() {
            track.song_id.hash(&mut hasher);
            track.duration_ms.hash(&mut hasher);
            track
                .cover
                .as_ref()
                .map(|v| v.len())
                .unwrap_or(0)
                .hash(&mut hasher);
            track
                .lyrics
                .as_ref()
                .map(|v| v.len())
                .unwrap_or(0)
                .hash(&mut hasher);
            track
                .lyrics
                .as_ref()
                .and_then(|v| v.last().map(|line| line.start_ms))
                .unwrap_or(0)
                .hash(&mut hasher);
        }

        hasher.finish()
    }

    pub async fn fullscreen_toggle_play_pause(&mut self) {
        self.toggle_play_pause_hotkey().await;
    }

    pub async fn fullscreen_play_previous(&mut self) {
        self.play_previous_hotkey().await;
    }

    pub async fn fullscreen_play_next(&mut self) {
        self.play_next_hotkey().await;
    }

    pub async fn fullscreen_play_queue_index(&mut self, index: usize) {
        let len = self.queue_lock().tracks.len();
        if index < len {
            self.play_queue_index(index, false).await;
        }
    }

    pub fn fullscreen_seek_to_ratio(&mut self, ratio: f32) {
        self.seek_to_ratio(ratio);
    }

    pub fn fullscreen_toggle_repeat_mode(&mut self) {
        self.cycle_repeat_mode_hotkey();
    }

    pub async fn fullscreen_toggle_like(&mut self) {
        self.toggle_like_hotkey().await;
    }

    async fn handle_overlay_key(&mut self, overlay: Overlay, key: KeyEvent) {
        match overlay {
            Overlay::Settings => self.handle_settings_root_key(key).await,
            Overlay::SettingsGeneral => self.handle_settings_general_key(key),
            Overlay::SettingsHome => self.handle_settings_home_key(key).await,
            Overlay::SettingsDownloadNetwork => self.handle_settings_dlnet_key(key).await,
            Overlay::SettingsPlayback => self.handle_settings_playback_key(key),
            Overlay::SettingsAdvanced => self.handle_settings_advanced_key(key),
            Overlay::SettingsKeybinds => self.handle_settings_keybinds_key(key),
            Overlay::SettingsAbout => self.handle_settings_about_key(key),
            Overlay::SettingsAccount => self.handle_settings_account_key(key).await,
            Overlay::SettingsAccountPick => self.handle_settings_account_pick_key(key).await,
            Overlay::SearchBox => self.handle_search_box_key(key).await,
        }
    }

    async fn try_handle_configured_hotkey(&mut self, key: KeyEvent) -> bool {
        let Some(action) = self.keybind_action_from_event(key) else {
            return false;
        };

        if matches!(
            action,
            KeybindAction::ToggleLikeFullscreen
                | KeybindAction::FullscreenPrev
                | KeybindAction::FullscreenNext
                | KeybindAction::FullscreenTogglePlayPause
                | KeybindAction::FullscreenToggleMode
                | KeybindAction::FullscreenEq
                | KeybindAction::FullscreenEqReset
                | KeybindAction::OpenTrackDetail
                | KeybindAction::DeleteLocalDir
                | KeybindAction::AddLocalDir
                | KeybindAction::PinHomeTile
                | KeybindAction::CollectHomeTile
                | KeybindAction::ToggleLikeListRow
                | KeybindAction::CloudSongMatch
                | KeybindAction::CloudMatchOrUploadCurrent
                | KeybindAction::ListNextUp
                | KeybindAction::ListAddToQueue
                | KeybindAction::ListRefresh
                | KeybindAction::ListSort
                | KeybindAction::SaveMetadataFocused
                | KeybindAction::FullscreenLyricDisplay
                | KeybindAction::FullscreenLyricsComments
                | KeybindAction::FullscreenRename
        ) {
            return false;
        }

        // LocalLibrary works even during playback
        if matches!(action, KeybindAction::LocalLibrary) {
            if self.can_execute_global_hotkey() {
                self.trigger_keybind_action(action).await;
                return true;
            }
            return true;
        }

        if !self.can_execute_global_hotkey() {
            return true;
        }

        self.trigger_keybind_action(action).await;
        true
    }

    /// Playback-control global hotkeys (toggle mode/like, play-pause, prev/next)
    /// keep working while the queue panel is fully open; everything else still
    /// goes to the panel (which keeps P to close, direction keys to page, etc).
    async fn try_handle_queue_panel_playback_hotkey(&mut self, key: KeyEvent) -> bool {
        let Some(action) = self.keybind_action_from_event(key) else {
            return false;
        };
        if !matches!(
            action,
            KeybindAction::ToggleMode
                | KeybindAction::ToggleLikeCollapsed
                | KeybindAction::TogglePlayPause
                | KeybindAction::Prev
                | KeybindAction::Next
        ) {
            return false;
        }
        if !self.can_execute_global_hotkey() {
            return true;
        }
        self.trigger_keybind_action(action).await;
        true
    }

    fn can_execute_global_hotkey(&mut self) -> bool {
        let now = Instant::now();
        if let Some(last_at) = self.last_global_hotkey_at {
            if now.duration_since(last_at) < Duration::from_millis(GLOBAL_HOTKEY_COOLDOWN_MS) {
                return false;
            }
        }
        self.last_global_hotkey_at = Some(now);
        true
    }

    async fn trigger_keybind_action(&mut self, action: KeybindAction) {
        match action {
            KeybindAction::SearchBox => self.open_search_box(),
            KeybindAction::Fullscreen => {
                self.launch_fullscreen_requested = true;
            }
            KeybindAction::Settings => self.open_settings(),
            KeybindAction::Sidebar => self.toggle_home_sidebar().await,
            KeybindAction::PlaybackQueue => self.toggle_queue_panel(),
            KeybindAction::Quit => {
                self.should_quit = true;
            }
            KeybindAction::Prev => self.play_previous_hotkey().await,
            KeybindAction::Next => self.play_next_hotkey().await,
            KeybindAction::TogglePlayPause => self.toggle_play_pause_hotkey().await,
            KeybindAction::ToggleMode => self.cycle_repeat_mode_hotkey(),
            KeybindAction::FullscreenPrev => {}
            KeybindAction::FullscreenNext => {}
            KeybindAction::FullscreenTogglePlayPause => {}
            KeybindAction::FullscreenToggleMode => {}
            KeybindAction::FullscreenEq => {}
            KeybindAction::FullscreenEqReset => {}
            KeybindAction::ToggleLikeFullscreen => {}
            KeybindAction::ToggleLikeCollapsed => {
                if self.track_detail.is_some() {
                    let song_id = self
                        .track_detail
                        .as_ref()
                        .map(|d| d.view.track.song_id.clone());
                    if let Some(sid) = song_id {
                        self.toggle_like_song_id(sid).await;
                    }
                } else {
                    self.toggle_like_hotkey().await;
                }
            }
            KeybindAction::ToggleLikeListRow => {}
            KeybindAction::LocalLibrary => {
                self.page = Page::LocalLibrary;
                if self.local_library.library.is_empty() {
                    if let Some(dir) = self.config.local_library_dirs.first() {
                        self.scan_local_library_dir(std::path::PathBuf::from(dir)).await;
                    } else {
                        self.local_library.status_line = self
                            .lang_text("没有配置本地路径，请在主页侧边栏添加", "No local path configured, add one in home sidebar")
                            .to_string();
                    }
                } else {
                    self.start_local_track_match();
                }
            }
            KeybindAction::OpenTrackDetail => {}
            KeybindAction::DeleteLocalDir => {}
            KeybindAction::AddLocalDir => {}
            KeybindAction::PinHomeTile => {}
            KeybindAction::CollectHomeTile => {}
            KeybindAction::CloudSongMatch => {}
            KeybindAction::CloudUploadProgress => self.toggle_cloud_upload_panel(),
            KeybindAction::DownloadSong => self.download_selected_song().await,
            KeybindAction::DownloadCurrentSong => self.download_current_song().await,
            KeybindAction::CloudMatchOrUploadCurrent => {}
            KeybindAction::MatchLocalLibrary => self.manual_start_local_track_match(),
            KeybindAction::ListNextUp => {}
            KeybindAction::ListAddToQueue => {}
            KeybindAction::ListRefresh => {}
            KeybindAction::ListSort => {}
            KeybindAction::SaveMetadataFocused => {}
            KeybindAction::FullscreenLyricDisplay => {}
            KeybindAction::FullscreenLyricsComments => {}
            KeybindAction::FullscreenRename => {}
            KeybindAction::RecognizeSong => self.start_song_recognition(),
        }
    }

    async fn toggle_home_sidebar(&mut self) {
        if self.page != Page::Home || self.overlay.is_some() {
            return;
        }

        if self.home_sidebar.expanded {
            self.home_sidebar.expanded = false;
            return;
        }

        self.home_sidebar.expanded = true;

        if !self.home_sidebar.created_playlists.is_empty()
            || !self.home_sidebar.collected_playlists.is_empty()
        {
            self.home_sidebar.reset_focus();
            self.fetch_sidebar_listen_stats().await;
            self.home_sidebar.status_line = self.build_sidebar_status_line();
            self.home.status_line = self.home_sidebar.status_line.clone();
            return;
        }

        match self.load_home_sidebar_playlists().await {
            Ok(()) => {
                self.home.status_line = self.home_sidebar.status_line.clone();
                self.home_sidebar.reset_focus();
            }
            Err(err) => {
                let text = format!(
                    "{}: {}",
                    self.lang_text("主页歌单加载失败", "Failed to load home playlists"),
                    err
                );
                self.home_sidebar.status_line = text.clone();
                self.home.status_line = text;
            }
        }
    }

    pub fn toggle_queue_panel(&mut self) {
        if self.overlay.is_some() {
            return;
        }
        if self.queue_panel.open {
            self.close_queue_panel();
        } else {
            let len = self.queue_lock().tracks.len();
            if len > 0 {
                let index = self.queue_lock().index.unwrap_or(0);
                self.queue_panel.selected = index.min(len - 1);
            }
            self.queue_panel.search_active = false;
            self.queue_panel.search.clear();
            self.queue_panel.confirm_restore = false;
            self.queue_panel.scroll_offset = 0;
            self.queue_panel.open = true;
            self.queue_panel.anim_progress = 0.0;
        }
    }

    pub fn close_queue_panel(&mut self) {
        self.queue_panel.open = false;
        self.queue_panel.anim_progress = 1.0;
        self.queue_panel.search_active = false;
        self.queue_panel.search.clear();
        self.queue_panel.confirm_restore = false;
    }

    async fn handle_queue_panel_key(&mut self, key: KeyEvent) -> bool {
        if self.queue_panel.confirm_restore {
            if keybind_matches(&self.config.keybind_playback_queue, key) {
                self.queue_panel.confirm_restore = false;
                self.close_queue_panel();
                return true;
            }
            match key.code {
                KeyCode::Enter => {
                    self.queue_panel.confirm_restore = false;
                    self.restore_queue_filter();
                }
                KeyCode::Esc => {
                    self.queue_panel.confirm_restore = false;
                }
                _ => {}
            }
            return true;
        }
        if self.queue_panel.search_active {
            return self.handle_queue_panel_search_key(key).await;
        }
        if keybind_matches(&self.config.keybind_playback_queue, key) {
            self.close_queue_panel();
            return true;
        }
        if keybind_matches(&self.config.keybind_open_track_detail, key) {
            if !self.queue_panel_visible_indices().is_empty() {
                let track = {
                    let q = self.queue_lock();
                    q.tracks.get(self.queue_panel.selected).cloned()
                };
                if let Some(track) = track {
                    self.open_track_detail(track).await;
                }
            }
            return true;
        }
        match key.code {
            KeyCode::Esc => {
                let frozen = self.queue_lock().filter_frozen;
                if frozen {
                    self.queue_panel.confirm_restore = true;
                } else {
                    self.close_queue_panel();
                }
                true
            }
            KeyCode::Up => {
                self.queue_panel_move_selection(false);
                true
            }
            KeyCode::Down => {
                self.queue_panel_move_selection(true);
                true
            }
            KeyCode::PageUp | KeyCode::Left => {
                for _ in 0..5 {
                    self.queue_panel_move_selection(false);
                }
                true
            }
            KeyCode::PageDown | KeyCode::Right => {
                for _ in 0..5 {
                    self.queue_panel_move_selection(true);
                }
                true
            }
            KeyCode::Home => {
                self.queue_panel_select_first();
                true
            }
            KeyCode::End => {
                self.queue_panel_select_last();
                true
            }
            KeyCode::Char('/') => {
                self.queue_panel.search_active = true;
                self.queue_panel.search.clear();
                true
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                self.queue_panel_toggle_next_up();
                true
            }
            KeyCode::Char('d') | KeyCode::Char('D') => {
                self.queue_panel_remove_selected();
                true
            }
            KeyCode::Enter => {
                let len = self.queue_lock().tracks.len();
                if !self.queue_panel_visible_indices().is_empty()
                    && self.queue_panel.selected < len
                {
                    self.play_queue_index(self.queue_panel.selected, false).await;
                }
                true
            }
            _ => {
                if key.modifiers.contains(KeyModifiers::CONTROL) {
                    match key.code {
                        KeyCode::Up => {
                            self.queue_panel_move_item(-1);
                            true
                        }
                        KeyCode::Down => {
                            self.queue_panel_move_item(1);
                            true
                        }
                        _ => false,
                    }
                } else {
                    false
                }
            }
        }
    }

    async fn handle_queue_panel_search_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Esc => {
                self.queue_panel.search_active = false;
                self.queue_panel.search.clear();
                true
            }
            KeyCode::Enter => {
                self.queue_panel.search_active = false;
                if self.queue_panel.search.trim().is_empty() {
                    let len = self.queue_lock().tracks.len();
                    if self.queue_panel.selected < len {
                        self.play_queue_index(self.queue_panel.selected, false).await;
                    }
                } else {
                    self.confirm_queue_filter();
                }
                true
            }
            KeyCode::Up => {
                self.queue_panel_move_selection(false);
                true
            }
            KeyCode::Down => {
                self.queue_panel_move_selection(true);
                true
            }
            KeyCode::Backspace => {
                self.queue_panel.search.pop();
                true
            }
            KeyCode::Char(c) => {
                self.queue_panel.search.push(c);
                true
            }
            _ => false,
        }
    }

    /// Original queue indices visible in the panel. During active search the full
    /// queue is shown (matching tmplayer: Enter confirms and narrows the queue);
    /// once confirmed the filter is frozen and `playback_queue` itself is the
    /// narrowed list, so every index is visible.
    pub fn queue_panel_visible_indices(&mut self) -> Vec<usize> {
        let frozen = self.queue_lock().filter_frozen;
        if self.queue_panel.search_active || frozen || self.queue_panel.search.trim().is_empty() {
            self.queue_panel.filtered_cache = None;
            let len = self.queue_lock().tracks.len();
            return (0..len).collect();
        }
        let q = self.queue_panel.search.trim().to_lowercase();
        let len = self.queue_lock().tracks.len();
        if let Some((cq, clen, cached)) = &self.queue_panel.filtered_cache {
            if cq == &q && *clen == len {
                return cached.clone();
            }
        }
        let indices: Vec<usize> = self
            .queue_lock()
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                t.title.to_lowercase().contains(&q) || t.artist.to_lowercase().contains(&q)
            })
            .map(|(i, _)| i)
            .collect();
        self.queue_panel.filtered_cache = Some((q, len, indices.clone()));
        indices
    }

    fn queue_panel_move_selection(&mut self, down: bool) {
        let indices = self.queue_panel_visible_indices();
        if indices.is_empty() {
            return;
        }
        let pos = indices
            .iter()
            .position(|&i| i == self.queue_panel.selected)
            .unwrap_or(0);
        let next = if down {
            (pos + 1).min(indices.len() - 1)
        } else {
            pos.saturating_sub(1)
        };
        self.queue_panel.selected = indices[next];
    }

    fn queue_panel_select_first(&mut self) {
        if let Some(&first) = self.queue_panel_visible_indices().first() {
            self.queue_panel.selected = first;
        }
    }

    fn queue_panel_select_last(&mut self) {
        if let Some(&last) = self.queue_panel_visible_indices().last() {
            self.queue_panel.selected = last;
        }
    }

    fn queue_panel_move_item(&mut self, delta: i32) {
        if self.queue_panel.search_active || self.queue_lock().tracks.is_empty() {
            return;
        }
        let pos = self
            .queue_panel_visible_indices()
            .iter()
            .position(|&i| i == self.queue_panel.selected)
            .unwrap_or(0);
        let from = pos as i32;
        let n = self.queue_lock().tracks.len() as i32;
        let to = (from + delta).clamp(0, n - 1);
        if to == from {
            return;
        }
        self.move_queue_item(from as usize, to as usize);
    }

    /// Freeze the current panel search as the playback queue (tmplayer
    /// `apply_playlist_filter_query` semantics): the filtered result becomes the
    /// playback list, and a backup of the full queue is kept for Esc to restore.
    pub fn confirm_queue_filter(&mut self) {
        let q = self.queue_panel.search.trim().to_lowercase();
        if q.is_empty() {
            return;
        }
        let current_song_id = self.now_playing.as_ref().map(|t| t.song_id.clone());
        let mut queue = self.queue_lock();
        queue.apply_filter(&q, current_song_id.as_deref());
        let index = queue.index;
        drop(queue);
        self.queue_panel.search_active = false;
        self.queue_panel.search.clear();
        self.queue_panel.selected = index.unwrap_or(0);
    }

    /// Undo a frozen queue filter: restore the full playback queue (Esc).
    pub fn restore_queue_filter(&mut self) {
        let current_song_id = self.now_playing.as_ref().map(|t| t.song_id.clone());
        let mut queue = self.queue_lock();
        queue.restore_filter(current_song_id.as_deref());
        let index = queue.index;
        drop(queue);
        self.queue_panel.search_active = false;
        self.queue_panel.search.clear();
        self.queue_panel.selected = index.unwrap_or(0);
    }

    fn clear_queue_filter_state(&mut self) {
        self.queue_lock().clear_filter();
    }

    pub fn move_queue_item(&mut self, from: usize, to: usize) {
        let n = self.queue_lock().tracks.len();
        if from >= n || to >= n || from == to {
            return;
        }
        let mut queue = self.queue_lock();
        queue.move_item(from, to);
        drop(queue);
        let mut sel = self.queue_panel.selected;
        let adjust = |pos: &mut usize| {
            if *pos == from {
                *pos = to;
            } else if from < *pos && to >= *pos {
                *pos = pos.saturating_sub(1);
            } else if from > *pos && to <= *pos {
                *pos += 1;
            }
        };
        adjust(&mut sel);
        self.queue_panel.selected = sel;
    }

    fn queue_panel_toggle_next_up(&mut self) {
        let Some(track) = self.queue_lock().tracks.get(self.queue_panel.selected).cloned() else {
            return;
        };
        self.toggle_next_up(track);
    }

    /// Remove the track under the panel selection from the shared queue (D key).
    /// Mirrors the tmplayer playlist's RemoveFromPlaylist action.
    fn queue_panel_remove_selected(&mut self) {
        let len = self.queue_lock().tracks.len();
        if len == 0 {
            return;
        }
        let idx = self.queue_panel.selected.min(len - 1);
        self.queue_lock().remove_at(idx);
        let new_len = self.queue_lock().tracks.len();
        if new_len == 0 {
            self.queue_panel.selected = 0;
        } else if self.queue_panel.selected >= new_len {
            self.queue_panel.selected = new_len - 1;
        }
    }

    fn tick_queue_panel_animation(&mut self) {
        let target = if self.queue_panel.open { 1.0 } else { 0.0 };
        let span = self.queue_panel_anim_span_cells.max(1) as f32;
        let step = (SIDEBAR_SLIDE_STEP_CELLS / span).clamp(0.01, 1.0);
        if self.queue_panel.anim_progress < target {
            self.queue_panel.anim_progress =
                (self.queue_panel.anim_progress + step).min(target);
        } else if self.queue_panel.anim_progress > target {
            self.queue_panel.anim_progress =
                (self.queue_panel.anim_progress - step).max(target);
        }
    }

    pub fn toggle_cloud_upload_panel(&mut self) {
        if self.overlay.is_some() {
            return;
        }
        if self.cloud_upload_panel.open {
            self.close_cloud_upload_panel();
        } else {
            self.cloud_upload_panel.scroll_offset = 0;
            self.cloud_upload_panel.open = true;
            self.cloud_upload_panel.anim_progress = 1.0;
            self.cloud_upload_panel.active_tab = PanelTab::Download;
        }
    }

    pub fn close_cloud_upload_panel(&mut self) {
        self.cloud_upload_panel.open = false;
        self.cloud_upload_panel.anim_progress = 0.0;
    }

    fn handle_cloud_upload_panel_key(&mut self, key: KeyEvent) -> bool {
        if keybind_matches(&self.config.keybind_cloud_upload_progress, key) {
            self.close_cloud_upload_panel();
            return true;
        }
        match key.code {
            KeyCode::Esc => {
                self.close_cloud_upload_panel();
                true
            }
            KeyCode::Tab | KeyCode::BackTab => {
                self.cloud_upload_panel.active_tab = match self.cloud_upload_panel.active_tab {
                    PanelTab::Download => PanelTab::Upload,
                    PanelTab::Upload => PanelTab::Download,
                };
                self.cloud_upload_panel.selected = 0;
                self.cloud_upload_panel.scroll_offset = 0;
                true
            }
            KeyCode::Up => {
                self.cloud_upload_panel_move_selection(false);
                true
            }
            KeyCode::Down => {
                self.cloud_upload_panel_move_selection(true);
                true
            }
            KeyCode::PageUp | KeyCode::Left => {
                for _ in 0..5 {
                    self.cloud_upload_panel_move_selection(false);
                }
                true
            }
            KeyCode::PageDown | KeyCode::Right => {
                for _ in 0..5 {
                    self.cloud_upload_panel_move_selection(true);
                }
                true
            }
            KeyCode::Home => {
                self.cloud_upload_panel.selected = 0;
                true
            }
            KeyCode::End => {
                let len = match self.cloud_upload_panel.active_tab {
                    PanelTab::Download => self.download_tasks.len(),
                    PanelTab::Upload => self.cloud_upload_tasks.len(),
                };
                self.cloud_upload_panel.selected = len.saturating_sub(1);
                true
            }
            _ => true,
        }
    }

    fn cloud_upload_panel_move_selection(&mut self, down: bool) {
        let len = match self.cloud_upload_panel.active_tab {
            PanelTab::Download => self.download_tasks.len(),
            PanelTab::Upload => self.cloud_upload_tasks.len(),
        };
        if len == 0 {
            self.cloud_upload_panel.selected = 0;
            return;
        }
        let selected = self.cloud_upload_panel.selected;
        self.cloud_upload_panel.selected = if down {
            (selected + 1).min(len - 1)
        } else {
            selected.saturating_sub(1)
        };
        self.cloud_upload_panel_ensure_visible();
    }

    fn cloud_upload_panel_ensure_visible(&mut self) {
        let height = self.cloud_upload_panel_height();
        let selected = self.cloud_upload_panel.selected;
        let offset = self.cloud_upload_panel.scroll_offset;
        if selected < offset {
            self.cloud_upload_panel.scroll_offset = selected;
        } else if height > 0 && selected >= offset + height {
            self.cloud_upload_panel.scroll_offset = selected + 1 - height;
        }
    }

    fn cloud_upload_panel_height(&self) -> usize {
        let (_, term_h) = crossterm::terminal::size().unwrap_or((0, 0));
        let area = term_h.saturating_sub(crate::ui::player_bar::PLAYER_BAR_HEIGHT) as usize;
        (area / 2).clamp(8, area.saturating_sub(2)).saturating_sub(5).min(30)
    }

    fn tick_cloud_upload_panel_animation(&mut self) {
        let target = if self.cloud_upload_panel.open { 1.0 } else { 0.0 };
        let span = self.cloud_upload_panel_anim_span_cells.max(1) as f32;
        let step = (SIDEBAR_SLIDE_STEP_CELLS / span).clamp(0.01, 1.0);
        if self.cloud_upload_panel.anim_progress < target {
            self.cloud_upload_panel.anim_progress =
                (self.cloud_upload_panel.anim_progress + step).min(target);
        } else if self.cloud_upload_panel.anim_progress > target {
            self.cloud_upload_panel.anim_progress =
                (self.cloud_upload_panel.anim_progress - step).max(target);
        }
    }

    fn refresh_queue_panel_cover(&mut self) {
        let song_id = {
            let queue = self.queue_lock();
            let index = queue.index.unwrap_or(0);
            let Some(track) = queue.tracks.get(index) else {
                return;
            };
            track.song_id.clone()
        };
        let locked = self.queue_panel_cover_song_id.as_deref() == Some(song_id.as_str());
        if locked && self.queue_panel_cover_loaded_bytes {
            return;
        }
        let (cover, cover_url) = {
            let queue = self.queue_lock();
            let index = queue.index.unwrap_or(0);
            let Some(track) = queue.tracks.get(index) else {
                return;
            };
            (track.cover.clone(), track.cover_url.clone())
        };
        // No cover source yet: don't lock the song id, so a cover that arrives
        // later (e.g. fetched during fullscreen) gets picked up on a later tick.
        if cover.is_none() && cover_url.is_none() {
            return;
        }
        if locked {
            // Locked via URL only: upgrade to bytes as soon as they arrive.
            if let Some(bytes) = cover {
                self.queue_panel_cover.load_bytes(bytes);
                self.queue_panel_cover_loaded_bytes = true;
            }
            return;
        }
        self.queue_panel_cover_song_id = Some(song_id);
        if let Some(bytes) = cover {
            self.queue_panel_cover.load_bytes(bytes);
            self.queue_panel_cover_loaded_bytes = true;
        } else if let Some(url) = cover_url {
            self.queue_panel_cover.load(self.api.clone(), url);
            self.queue_panel_cover_loaded_bytes = false;
        }
        // No cover and no URL: keep the last rendered cover until one is
        // available, matching tmplayer's keep-old-cover fallback (never blank).
    }

    fn refresh_player_bar_cover(&mut self) {
        let song_id = match self.now_playing.as_ref() {
            Some(now) => now.song_id.clone(),
            None => return,
        };
        let locked = self.player_bar_cover_song_id.as_deref() == Some(song_id.as_str());
        if locked && self.player_bar_cover_loaded_bytes {
            return;
        }
        let (cover, cover_url) = match self.now_playing.as_ref() {
            Some(now) => (now.cover.clone(), now.cover_url.clone()),
            None => return,
        };
        // No cover source yet: don't lock the song id, so a cover that arrives
        // later (e.g. fetched during fullscreen) gets picked up on a later tick.
        if cover.is_none() && cover_url.is_none() {
            return;
        }
        if locked {
            // Locked via URL only: upgrade to bytes as soon as they arrive.
            if let Some(bytes) = cover {
                self.player_bar_cover.square_crop = true;
                self.player_bar_cover.load_bytes(bytes);
                self.player_bar_cover_loaded_bytes = true;
            }
            return;
        }
        self.player_bar_cover_song_id = Some(song_id);
        self.player_bar_cover.square_crop = true;
        if let Some(bytes) = cover {
            self.player_bar_cover.load_bytes(bytes);
            self.player_bar_cover_loaded_bytes = true;
        } else if let Some(url) = cover_url {
            self.player_bar_cover.load(self.api.clone(), url);
            self.player_bar_cover_loaded_bytes = false;
        }
    }

    async fn open_focused_home_sidebar_playlist(&mut self) {
        if self.home_sidebar.focused_section == HomeSidebarSection::LocalLibrary {
            if let Some(dir) = self.home_sidebar.local_dirs.first() {
                self.page = Page::LocalLibrary;
                self.home_sidebar.expanded = false;
                self.scan_local_library_dir(std::path::PathBuf::from(dir)).await;
            } else {
                self.home.status_line = self
                    .lang_text("按 A 添加本地路径到主页", "Press A to add a local path to home")
                    .to_string();
            }
            return;
        }

        let (playlist_id, title) = {
            let Some(item) = self.home_sidebar.focused_playlist() else {
                self.home.status_line = self
                    .lang_text("侧边栏暂无可打开歌单", "No sidebar playlist to open")
                    .to_string();
                return;
            };

            let Some(playlist_id) = item.id.clone() else {
                self.home.status_line = self
                    .lang_text(
                        "当前歌单缺少 ID，无法打开",
                        "The selected playlist has no ID",
                    )
                    .to_string();
                return;
            };

            (playlist_id, item.title.clone())
        };

        if playlist_id == CLOUD_DISK_PLAYLIST_ID {
            if let Err(e) = self.load_cloud_disk_playlist().await {
                self.home.status_line = format!(
                    "{}: {}",
                    self.lang_text("加载音乐网盘失败", "Failed to load cloud disk"),
                    e
                );
                return;
            }
            self.page = Page::Playlist;
            self.playlist_return_page = Page::Home;
            self.home_sidebar.expanded = false;
            return;
        }

        if self.is_liked_playlist(&playlist_id, Some(&title)) {
            let _ = self.refresh_liked_song_cache().await;
            self.refresh_now_playing_like_state().await;
        }

        self.home.status_line = format!("{} {}", self.lang_text("正在加载", "Loading"), title);

        match self.load_playlist_detail(&playlist_id).await {
            Ok(()) => {
                self.playlist_return_page = Page::Home;
                self.playlist_section_return_snapshot = None;
                self.home_sidebar.expanded = false;
                self.page = Page::Playlist;
                self.home.status_line = format!("{} {}", self.lang_text("已打开", "Opened"), title);
            }
            Err(err) => {
                self.home.status_line = format!(
                    "{}: {}",
                    self.lang_text("打开歌单失败", "Failed to open playlist"),
                    err
                );
            }
        }
    }

    fn keybind_action_from_event(&self, key: KeyEvent) -> Option<KeybindAction> {
        let actions = [
            KeybindAction::SearchBox,
            KeybindAction::Fullscreen,
            KeybindAction::Settings,
            KeybindAction::Sidebar,
            KeybindAction::PlaybackQueue,
            KeybindAction::Quit,
            KeybindAction::Prev,
            KeybindAction::Next,
            KeybindAction::TogglePlayPause,
            KeybindAction::ToggleMode,
            KeybindAction::FullscreenPrev,
            KeybindAction::FullscreenNext,
            KeybindAction::FullscreenTogglePlayPause,
            KeybindAction::FullscreenToggleMode,
            KeybindAction::FullscreenEq,
            KeybindAction::FullscreenEqReset,
            KeybindAction::ToggleLikeFullscreen,
            KeybindAction::ToggleLikeCollapsed,
            KeybindAction::ToggleLikeListRow,
            KeybindAction::LocalLibrary,
            KeybindAction::OpenTrackDetail,
            KeybindAction::DeleteLocalDir,
            KeybindAction::AddLocalDir,
            KeybindAction::PinHomeTile,
            KeybindAction::CollectHomeTile,
            KeybindAction::CloudSongMatch,
            KeybindAction::CloudUploadProgress,
            KeybindAction::DownloadSong,
            KeybindAction::DownloadCurrentSong,
            KeybindAction::CloudMatchOrUploadCurrent,
            KeybindAction::MatchLocalLibrary,
            KeybindAction::ListNextUp,
            KeybindAction::ListAddToQueue,
            KeybindAction::ListRefresh,
            KeybindAction::ListSort,
            KeybindAction::SaveMetadataFocused,
            KeybindAction::FullscreenLyricDisplay,
            KeybindAction::FullscreenLyricsComments,
            KeybindAction::FullscreenRename,
            KeybindAction::RecognizeSong,
        ];

        actions
            .into_iter()
            .find(|&action| keybind_matches(self.keybind_value_for_action(action), key))
    }

    fn keybind_value_for_action(&self, action: KeybindAction) -> &str {
        match action {
            KeybindAction::SearchBox => &self.config.keybind_search_box,
            KeybindAction::Fullscreen => &self.config.keybind_fullscreen,
            KeybindAction::Settings => &self.config.keybind_settings,
            KeybindAction::Sidebar => &self.config.keybind_sidebar,
            KeybindAction::PlaybackQueue => &self.config.keybind_playback_queue,
            KeybindAction::Quit => &self.config.keybind_quit,
            KeybindAction::Prev => &self.config.keybind_prev,
            KeybindAction::Next => &self.config.keybind_next,
            KeybindAction::TogglePlayPause => &self.config.keybind_toggle_play_pause,
            KeybindAction::ToggleMode => &self.config.keybind_toggle_mode,
            KeybindAction::FullscreenPrev => &self.config.keybind_fullscreen_prev,
            KeybindAction::FullscreenNext => &self.config.keybind_fullscreen_next,
            KeybindAction::FullscreenTogglePlayPause => {
                &self.config.keybind_fullscreen_toggle_play_pause
            }
            KeybindAction::FullscreenToggleMode => &self.config.keybind_fullscreen_toggle_mode,
            KeybindAction::FullscreenEq => &self.config.keybind_fullscreen_eq,
            KeybindAction::FullscreenEqReset => &self.config.keybind_fullscreen_eq_reset,
            KeybindAction::ToggleLikeFullscreen => &self.config.keybind_toggle_like_fullscreen,
            KeybindAction::ToggleLikeCollapsed => &self.config.keybind_toggle_like_collapsed,
            KeybindAction::ToggleLikeListRow => &self.config.keybind_toggle_like_list_row,
            KeybindAction::LocalLibrary => &self.config.keybind_local_library,
            KeybindAction::OpenTrackDetail => &self.config.keybind_open_track_detail,
            KeybindAction::DeleteLocalDir => &self.config.keybind_delete_local_dir,
            KeybindAction::AddLocalDir => &self.config.keybind_add_local_dir,
            KeybindAction::PinHomeTile => &self.config.keybind_pin_home_tile,
            KeybindAction::CollectHomeTile => &self.config.keybind_collect_home_tile,
            KeybindAction::CloudSongMatch => &self.config.keybind_cloud_song_match,
            KeybindAction::CloudUploadProgress => &self.config.keybind_cloud_upload_progress,
            KeybindAction::DownloadSong => &self.config.keybind_download_song,
            KeybindAction::DownloadCurrentSong => &self.config.keybind_download_current_song,
            KeybindAction::CloudMatchOrUploadCurrent => {
                &self.config.keybind_cloud_match_or_upload_current
            }
            KeybindAction::MatchLocalLibrary => &self.config.keybind_match_local_library,
            KeybindAction::ListNextUp => &self.config.keybind_list_next_up,
            KeybindAction::ListAddToQueue => &self.config.keybind_list_add_to_queue,
            KeybindAction::ListRefresh => &self.config.keybind_list_refresh,
            KeybindAction::ListSort => &self.config.keybind_list_sort,
            KeybindAction::SaveMetadataFocused => &self.config.keybind_save_metadata_focused,
            KeybindAction::FullscreenLyricDisplay => &self.config.keybind_fullscreen_lyric_display,
            KeybindAction::FullscreenLyricsComments => &self.config.keybind_fullscreen_lyrics_comments,
            KeybindAction::FullscreenRename => &self.config.keybind_fullscreen_rename,
            KeybindAction::RecognizeSong => &self.config.keybind_recognize_song,
        }
    }

    fn keybind_value_mut_for_index(&mut self, index: usize) -> Option<&mut String> {
        match index {
            0 => Some(&mut self.config.keybind_search_box),
            1 => Some(&mut self.config.keybind_fullscreen),
            2 => Some(&mut self.config.keybind_settings),
            3 => Some(&mut self.config.keybind_sidebar),
            4 => Some(&mut self.config.keybind_playback_queue),
            5 => Some(&mut self.config.keybind_quit),
            6 => Some(&mut self.config.keybind_prev),
            7 => Some(&mut self.config.keybind_next),
            8 => Some(&mut self.config.keybind_toggle_play_pause),
            9 => Some(&mut self.config.keybind_fullscreen_prev),
            10 => Some(&mut self.config.keybind_fullscreen_next),
            11 => Some(&mut self.config.keybind_fullscreen_toggle_play_pause),
            12 => Some(&mut self.config.keybind_fullscreen_toggle_mode),
            13 => Some(&mut self.config.keybind_fullscreen_eq),
            14 => Some(&mut self.config.keybind_fullscreen_eq_reset),
            15 => Some(&mut self.config.keybind_toggle_like_fullscreen),
            16 => Some(&mut self.config.keybind_toggle_mode),
            17 => Some(&mut self.config.keybind_toggle_like_collapsed),
            18 => Some(&mut self.config.keybind_local_library),
            19 => Some(&mut self.config.keybind_open_track_detail),
            20 => Some(&mut self.config.keybind_delete_local_dir),
            21 => Some(&mut self.config.keybind_add_local_dir),
            22 => Some(&mut self.config.keybind_pin_home_tile),
            23 => Some(&mut self.config.keybind_collect_home_tile),
            24 => Some(&mut self.config.keybind_toggle_like_list_row),
            25 => Some(&mut self.config.keybind_cloud_song_match),
            26 => Some(&mut self.config.keybind_cloud_upload_progress),
            27 => Some(&mut self.config.keybind_download_song),
            28 => Some(&mut self.config.keybind_download_current_song),
            29 => Some(&mut self.config.keybind_cloud_match_or_upload_current),
            30 => Some(&mut self.config.keybind_match_local_library),
            31 => Some(&mut self.config.keybind_list_next_up),
            32 => Some(&mut self.config.keybind_list_add_to_queue),
            33 => Some(&mut self.config.keybind_list_refresh),
            34 => Some(&mut self.config.keybind_list_sort),
            35 => Some(&mut self.config.keybind_save_metadata_focused),
            36 => Some(&mut self.config.keybind_fullscreen_lyric_display),
            37 => Some(&mut self.config.keybind_fullscreen_lyrics_comments),
            38 => Some(&mut self.config.keybind_fullscreen_rename),
            39 => Some(&mut self.config.keybind_recognize_song),
            _ => None,
        }
    }

    fn keybind_value_for_index(&self, index: usize) -> Option<&str> {
        match index {
            0 => Some(self.config.keybind_search_box.as_str()),
            1 => Some(self.config.keybind_fullscreen.as_str()),
            2 => Some(self.config.keybind_settings.as_str()),
            3 => Some(self.config.keybind_sidebar.as_str()),
            4 => Some(self.config.keybind_playback_queue.as_str()),
            5 => Some(self.config.keybind_quit.as_str()),
            6 => Some(self.config.keybind_prev.as_str()),
            7 => Some(self.config.keybind_next.as_str()),
            8 => Some(self.config.keybind_toggle_play_pause.as_str()),
            9 => Some(self.config.keybind_fullscreen_prev.as_str()),
            10 => Some(self.config.keybind_fullscreen_next.as_str()),
            11 => Some(self.config.keybind_fullscreen_toggle_play_pause.as_str()),
            12 => Some(self.config.keybind_fullscreen_toggle_mode.as_str()),
            13 => Some(self.config.keybind_fullscreen_eq.as_str()),
            14 => Some(self.config.keybind_fullscreen_eq_reset.as_str()),
            15 => Some(self.config.keybind_toggle_like_fullscreen.as_str()),
            16 => Some(self.config.keybind_toggle_mode.as_str()),
            17 => Some(self.config.keybind_toggle_like_collapsed.as_str()),
            18 => Some(self.config.keybind_local_library.as_str()),
            19 => Some(self.config.keybind_open_track_detail.as_str()),
            20 => Some(self.config.keybind_delete_local_dir.as_str()),
            21 => Some(self.config.keybind_add_local_dir.as_str()),
            22 => Some(self.config.keybind_pin_home_tile.as_str()),
            23 => Some(self.config.keybind_collect_home_tile.as_str()),
            24 => Some(self.config.keybind_toggle_like_list_row.as_str()),
            25 => Some(self.config.keybind_cloud_song_match.as_str()),
            26 => Some(self.config.keybind_cloud_upload_progress.as_str()),
            27 => Some(self.config.keybind_download_song.as_str()),
            28 => Some(self.config.keybind_download_current_song.as_str()),
            29 => Some(self.config.keybind_cloud_match_or_upload_current.as_str()),
            30 => Some(self.config.keybind_match_local_library.as_str()),
            31 => Some(self.config.keybind_list_next_up.as_str()),
            32 => Some(self.config.keybind_list_add_to_queue.as_str()),
            33 => Some(self.config.keybind_list_refresh.as_str()),
            34 => Some(self.config.keybind_list_sort.as_str()),
            35 => Some(self.config.keybind_save_metadata_focused.as_str()),
            36 => Some(self.config.keybind_fullscreen_lyric_display.as_str()),
            37 => Some(self.config.keybind_fullscreen_lyrics_comments.as_str()),
            38 => Some(self.config.keybind_fullscreen_rename.as_str()),
            39 => Some(self.config.keybind_recognize_song.as_str()),
            _ => None,
        }
    }

    fn find_keybind_conflict(&self, current_index: usize, binding: &str) -> Option<usize> {
        let normalized = normalize_keybind_text(binding)?;
        for other_index in 0..SETTINGS_KEYBIND_ITEMS {
            if other_index == current_index {
                continue;
            }
            let Some(other_binding) = self.keybind_value_for_index(other_index) else {
                continue;
            };
            let Some(other_normalized) = normalize_keybind_text(other_binding) else {
                continue;
            };
            if other_normalized.eq_ignore_ascii_case(normalized.as_str()) {
                return Some(other_index);
            }
        }
        None
    }

    fn keybind_name_for_index(&self, index: usize) -> &'static str {
        match index {
            0 => self.lang_text("搜索框", "Search Box"),
            1 => self.lang_text("全屏播放页", "Fullscreen"),
            2 => self.lang_text("设置弹窗", "Settings Modal"),
            3 => self.lang_text("侧边栏", "Sidebar"),
            4 => self.lang_text("播放队列", "Playback Queue"),
            5 => self.lang_text("退出应用", "Quit"),
            6 => self.lang_text("上一首", "Previous"),
            7 => self.lang_text("下一首", "Next"),
            8 => self.lang_text("播放/暂停", "Play/Pause"),
            9 => self.lang_text("全屏上一首", "Fullscreen Previous"),
            10 => self.lang_text("全屏下一首", "Fullscreen Next"),
            11 => self.lang_text("全屏暂停/播放", "Fullscreen Pause/Play"),
            12 => self.lang_text("全屏模式切换", "Fullscreen Mode Switch"),
            13 => self.lang_text("全屏页EQ", "Fullscreen EQ"),
            14 => self.lang_text("全屏EQ重置", "Fullscreen EQ Reset"),
            15 => self.lang_text("全屏收藏/取消收藏", "Fullscreen Like/Unlike"),
            16 => self.lang_text("折叠栏模式切换", "Collapsed Mode Switch"),
            17 => self.lang_text("折叠栏收藏/取消收藏", "Collapsed Like/Unlike"),
            18 => self.lang_text("本地音乐列表", "Local Library"),
            19 => self.lang_text("打开歌曲详情", "Open Track Detail"),
            20 => self.lang_text("删除本地路径", "Delete Local Dir"),
            21 => self.lang_text("添加本地路径", "Add Local Dir"),
            22 => self.lang_text("主页块置顶", "Pin Home Tile"),
             23 => self.lang_text("收藏主页歌单", "Collect Home Playlist"),
             24 => self.lang_text("列表行收藏/取消收藏", "List Row Like/Unlike"),
             25 => self.lang_text("网盘歌曲匹配纠正", "Cloud Song Match Correct"),
            26 => self.lang_text("云盘上传进度", "Cloud Upload Progress"),
            27 => self.lang_text("下载歌曲", "Download Song"),
            28 => self.lang_text("下载当前播放歌曲", "Download Current Song"),
            29 => self.lang_text("主页云盘匹配/上传", "Home Cloud Match/Upload"),
            30 => self.lang_text("本地音乐匹配", "Local Music Match"),
            31 => self.lang_text("列表设为下一首", "List Set Next Up"),
            32 => self.lang_text("列表加入队列", "List Add To Queue"),
            33 => self.lang_text("列表刷新", "List Refresh"),
            34 => self.lang_text("列表排序", "List Sort"),
            35 => self.lang_text("保存聚焦曲元数据", "Save Focused Metadata"),
            36 => self.lang_text("全屏歌词显示模式", "Fullscreen Lyric Display"),
            37 => self.lang_text("全屏歌词/评论切换", "Fullscreen Lyrics/Comments"),
            38 => self.lang_text("全屏重命名", "Fullscreen Rename"),
            39 => self.lang_text("听歌识曲", "Recognize Song"),
            _ => self.lang_text("未知", "Unknown"),
        }
    }

    fn reset_keybinds_to_default(&mut self) {
        self.config.keybind_search_box = DEFAULT_KEYBIND_SEARCH_BOX.to_string();
        self.config.keybind_fullscreen = DEFAULT_KEYBIND_FULLSCREEN.to_string();
        self.config.keybind_settings = DEFAULT_KEYBIND_SETTINGS.to_string();
        self.config.keybind_sidebar = DEFAULT_KEYBIND_SIDEBAR.to_string();
        self.config.keybind_playback_queue = DEFAULT_KEYBIND_PLAYBACK_QUEUE.to_string();
        self.config.keybind_quit = DEFAULT_KEYBIND_QUIT.to_string();
        self.config.keybind_prev = DEFAULT_KEYBIND_PREV.to_string();
        self.config.keybind_next = DEFAULT_KEYBIND_NEXT.to_string();
        self.config.keybind_toggle_play_pause = DEFAULT_KEYBIND_TOGGLE_PLAY_PAUSE.to_string();
        self.config.keybind_toggle_mode = DEFAULT_KEYBIND_TOGGLE_MODE.to_string();
        self.config.keybind_fullscreen_prev = DEFAULT_KEYBIND_FULLSCREEN_PREV.to_string();
        self.config.keybind_fullscreen_next = DEFAULT_KEYBIND_FULLSCREEN_NEXT.to_string();
        self.config.keybind_fullscreen_toggle_play_pause =
            DEFAULT_KEYBIND_FULLSCREEN_TOGGLE_PLAY_PAUSE.to_string();
        self.config.keybind_fullscreen_toggle_mode =
            DEFAULT_KEYBIND_FULLSCREEN_TOGGLE_MODE.to_string();
        self.config.keybind_fullscreen_eq = DEFAULT_KEYBIND_FULLSCREEN_EQ.to_string();
        self.config.keybind_fullscreen_eq_reset = DEFAULT_KEYBIND_FULLSCREEN_EQ_RESET.to_string();
        self.config.keybind_toggle_like_fullscreen =
            DEFAULT_KEYBIND_TOGGLE_LIKE_FULLSCREEN.to_string();
        self.config.keybind_toggle_like_collapsed =
            DEFAULT_KEYBIND_TOGGLE_LIKE_COLLAPSED.to_string();
        self.config.keybind_toggle_like_list_row = DEFAULT_KEYBIND_TOGGLE_LIKE_LIST_ROW.to_string();
        self.config.keybind_local_library = DEFAULT_KEYBIND_LOCAL_LIBRARY.to_string();
        self.config.keybind_open_track_detail = DEFAULT_KEYBIND_OPEN_TRACK_DETAIL.to_string();
        self.config.keybind_delete_local_dir = DEFAULT_KEYBIND_DELETE_LOCAL_DIR.to_string();
        self.config.keybind_add_local_dir = DEFAULT_KEYBIND_ADD_LOCAL_DIR.to_string();
        self.config.keybind_pin_home_tile = DEFAULT_KEYBIND_PIN_HOME_TILE.to_string();
        self.config.keybind_collect_home_tile = DEFAULT_KEYBIND_COLLECT_HOME_TILE.to_string();
        self.config.keybind_cloud_song_match = DEFAULT_KEYBIND_CLOUD_SONG_MATCH.to_string();
        self.config.keybind_cloud_upload_progress =
            DEFAULT_KEYBIND_CLOUD_UPLOAD_PROGRESS.to_string();
        self.config.keybind_download_song = DEFAULT_KEYBIND_DOWNLOAD_SONG.to_string();
        self.config.keybind_download_current_song =
            DEFAULT_KEYBIND_DOWNLOAD_CURRENT_SONG.to_string();
        self.config.keybind_cloud_match_or_upload_current =
            DEFAULT_KEYBIND_CLOUD_MATCH_OR_UPLOAD_CURRENT.to_string();
        self.config.keybind_match_local_library = DEFAULT_KEYBIND_MATCH_LOCAL_LIBRARY.to_string();
        self.config.keybind_list_next_up = DEFAULT_KEYBIND_LIST_NEXT_UP.to_string();
        self.config.keybind_list_add_to_queue = DEFAULT_KEYBIND_LIST_ADD_TO_QUEUE.to_string();
        self.config.keybind_list_refresh = DEFAULT_KEYBIND_LIST_REFRESH.to_string();
        self.config.keybind_list_sort = DEFAULT_KEYBIND_LIST_SORT.to_string();
        self.config.keybind_save_metadata_focused = DEFAULT_KEYBIND_SAVE_METADATA_FOCUSED.to_string();
        self.config.keybind_fullscreen_lyric_display =
            DEFAULT_KEYBIND_FULLSCREEN_LYRIC_DISPLAY.to_string();
        self.config.keybind_fullscreen_lyrics_comments =
            DEFAULT_KEYBIND_FULLSCREEN_LYRICS_COMMENTS.to_string();
        self.config.keybind_fullscreen_rename =
            DEFAULT_KEYBIND_FULLSCREEN_RENAME.to_string();
        self.config.keybind_recognize_song = DEFAULT_KEYBIND_RECOGNIZE_SONG.to_string();
    }

    pub fn keybind_label_for_index(&self, index: usize) -> String {
        let value = self.keybind_value_for_action(match index {
            0 => KeybindAction::SearchBox,
            1 => KeybindAction::Fullscreen,
            2 => KeybindAction::Settings,
            3 => KeybindAction::Sidebar,
            4 => KeybindAction::PlaybackQueue,
            5 => KeybindAction::Quit,
            6 => KeybindAction::Prev,
            7 => KeybindAction::Next,
            8 => KeybindAction::TogglePlayPause,
            9 => KeybindAction::FullscreenPrev,
            10 => KeybindAction::FullscreenNext,
            11 => KeybindAction::FullscreenTogglePlayPause,
            12 => KeybindAction::FullscreenToggleMode,
            13 => KeybindAction::FullscreenEq,
            14 => KeybindAction::FullscreenEqReset,
            15 => KeybindAction::ToggleLikeFullscreen,
            16 => KeybindAction::ToggleMode,
            17 => KeybindAction::ToggleLikeCollapsed,
            18 => KeybindAction::LocalLibrary,
            19 => KeybindAction::OpenTrackDetail,
             20 => KeybindAction::DeleteLocalDir,
             21 => KeybindAction::AddLocalDir,
             22 => KeybindAction::PinHomeTile,
             23 => KeybindAction::CollectHomeTile,
            24 => KeybindAction::ToggleLikeListRow,
            25 => KeybindAction::CloudSongMatch,
            26 => KeybindAction::CloudUploadProgress,
            27 => KeybindAction::DownloadSong,
            28 => KeybindAction::DownloadCurrentSong,
            29 => KeybindAction::CloudMatchOrUploadCurrent,
            30 => KeybindAction::MatchLocalLibrary,
             31 => KeybindAction::ListNextUp,
             32 => KeybindAction::ListAddToQueue,
             33 => KeybindAction::ListRefresh,
             34 => KeybindAction::ListSort,
             35 => KeybindAction::SaveMetadataFocused,
             36 => KeybindAction::FullscreenLyricDisplay,
             37 => KeybindAction::FullscreenLyricsComments,
             38 => KeybindAction::FullscreenRename,
            _ => KeybindAction::SearchBox,
        });
        format!("{}: {}", self.keybind_name_for_index(index), value)
    }

    async fn toggle_play_pause_hotkey(&mut self) {
        if self.now_playing.is_none() {
            self.set_runtime_status(
                self.lang_text("当前没有可控制的播放", "No controllable playback right now"),
            );
            return;
        }

        if self.playback_state == PlaybackRuntimeState::Stopped {
            let index = self.queue_lock().index;
            if let Some(index) = index {
                self.play_queue_index(index, false).await;
                return;
            }
        }

        self.audio_player.toggle_play_pause();
        self.playback_state = map_audio_state(self.audio_player.state());
    }

    async fn play_previous_hotkey(&mut self) {
        let len = self.queue_lock().tracks.len();
        if len == 0 {
            self.set_runtime_status(self.lang_text("当前播放队列为空", "Playback queue is empty"));
            return;
        }

        {
            let mut queue = self.queue_lock();
            queue.next_up_song_id = None;
            queue.next_up_copy_inserted = false;
        }
        let current = self
            .queue_lock().index
            .unwrap_or(0)
            .min(len - 1);
        let target = match self.playback_repeat_mode {
            PlaybackRepeatMode::Sequence => current.checked_sub(1),
            PlaybackRepeatMode::LoopAll => Some((current + len - 1) % len),
            PlaybackRepeatMode::LoopOne => Some(current),
            PlaybackRepeatMode::Shuffle => Some(pick_shuffle_index(len, current)),
        };

        if let Some(index) = target {
            self.play_queue_index(index, true).await;
        }
    }

    async fn play_next_hotkey(&mut self) {
        let len = self.queue_lock().tracks.len();
        if len == 0 {
            self.set_runtime_status(self.lang_text("当前播放队列为空", "Playback queue is empty"));
            return;
        }

        // If a next-up is set, play it instead of the mode-based next track.
        let next_up = self.queue_lock().next_up_song_id.take();
        if next_up.is_some() {
            self.queue_lock().next_up_copy_inserted = false;
        }
        let next_up_index = next_up.as_deref().and_then(|song_id| {
            self.queue_lock()
                .tracks
                .iter()
                .position(|t| t.song_id == song_id)
        });
        if let Some(idx) = next_up_index {
            self.play_queue_index(idx, true).await;
            return;
        }
        // Next-up track not in queue; fall through to normal logic.

        let current = self.queue_lock().index.unwrap_or(0).min(len - 1);
        let target = match self.playback_repeat_mode {
            PlaybackRepeatMode::Sequence => {
                if current + 1 < len {
                    Some(current + 1)
                } else {
                    None
                }
            }
            PlaybackRepeatMode::LoopAll => Some((current + 1) % len),
            PlaybackRepeatMode::LoopOne => Some(current),
            PlaybackRepeatMode::Shuffle => Some(pick_shuffle_index(len, current)),
        };

        if let Some(index) = target {
            self.play_queue_index(index, true).await;
        }
    }

    fn cycle_repeat_mode_hotkey(&mut self) {
        self.playback_repeat_mode = self.playback_repeat_mode.next();
        self.set_runtime_status(format!(
            "{}: {}",
            self.lang_text("播放模式", "Play Mode"),
            match self.playback_repeat_mode {
                PlaybackRepeatMode::Sequence => self.lang_text("顺序播放", "Sequence"),
                PlaybackRepeatMode::Shuffle => self.lang_text("随机播放", "Shuffle"),
                PlaybackRepeatMode::LoopAll => self.lang_text("列表循环", "Loop All"),
                PlaybackRepeatMode::LoopOne => self.lang_text("单曲循环", "Loop One"),
            }
        ));
        self.persist_playback_memory();
    }

    pub async fn execute_ipc_command(&mut self, cmd: IpcCommand) {
        match cmd {
            IpcCommand::PlayPause => {
                self.toggle_play_pause_hotkey().await;
            }
            IpcCommand::Next => {
                self.play_next_hotkey().await;
            }
            IpcCommand::Prev => {
                self.play_previous_hotkey().await;
            }
            IpcCommand::Mode => {
                self.cycle_repeat_mode_hotkey();
            }
            IpcCommand::Like => {
                self.toggle_like_hotkey().await;
            }
            IpcCommand::Stop => {
                self.audio_player.stop();
                self.playback_state = PlaybackRuntimeState::Stopped;
            }
        }
    }

    async fn refresh_now_playing_like_state(&mut self) {
        let Some(song_id) = self.now_playing_online_song_id() else {
            self.now_playing_liked = false;
            return;
        };

        self.now_playing_liked = self.liked_song_ids.contains(&song_id);

        let Ok(song_id_num) = song_id.parse::<u64>() else {
            return;
        };

        let ids_json = format!("[{song_id_num}]");
        let Ok(response) = self.api.song_like_check(&ids_json).await else {
            return;
        };

        if response_code(&response) != 200 {
            return;
        }

        let Some(liked) = parse_song_like_check_result(&response.body, &song_id) else {
            return;
        };

        self.now_playing_liked = liked;
        if liked {
            self.liked_song_ids.insert(song_id);
        } else {
            self.liked_song_ids.remove(&song_id);
        }
    }

    async fn toggle_like_hotkey(&mut self) {
        let Some(song_id) = self.now_playing_online_song_id() else {
            if self.now_playing.is_some() {
                self.set_runtime_status(self.lang_text(
                    "本地歌曲未匹配到在线歌曲，无法收藏",
                    "Local track has no online match to like",
                ));
            } else {
                self.set_runtime_status(self.lang_text(
                    "当前没有可收藏的歌曲",
                    "No song is available for like/unlike",
                ));
            }
            return;
        };
        self.toggle_like_song_id(song_id).await;
    }

    pub(crate) async fn toggle_like_song_id(&mut self, song_id: String) {
        let target = !self.liked_song_ids.contains(&song_id);
        match self.api.like_song(&song_id, target).await {
            Ok(response) => {
                let code = response
                    .body
                    .get("code")
                    .and_then(|value| value.as_i64())
                    .unwrap_or(response.status);
                if code == 200 {
                    if target {
                        self.liked_song_ids.insert(song_id.clone());
                    } else {
                        self.liked_song_ids.remove(&song_id);
                    }
                    if self.now_playing_online_song_id().as_deref() == Some(song_id.as_str()) {
                        self.now_playing_liked = target;
                    }
                    self.set_runtime_status(if target {
                        self.lang_text("已收藏当前歌曲", "Liked current song")
                            .to_string()
                    } else {
                        self.lang_text("已取消收藏当前歌曲", "Unliked current song")
                            .to_string()
                    });
                } else {
                    // 非 200：多为网易云服务端对该曲目的单曲级限制（如版权/下架状态），
                    // 非应用或网络问题，给出更明确提示。
                    if code == 500 {
                        self.set_runtime_status(format!(
                            "{}: {} ({} {})",
                            self.lang_text("收藏操作失败", "Like operation failed"),
                            code,
                            self.lang_text("服务器端拒绝该歌曲", "server rejected this song"),
                            self.lang_text("非应用或网络问题", "not an app/network issue"),
                        ));
                    } else {
                        self.set_runtime_status(format!(
                            "{}: {}",
                            self.lang_text("收藏操作失败", "Like operation failed"),
                            code
                        ));
                    }
                }
            }
            Err(err) => {
                self.set_runtime_status(format!(
                    "{}: {}",
                    self.lang_text("收藏操作失败", "Like operation failed"),
                    err
                ));
            }
        }
    }

    async fn tick_audio(&mut self) {
        let runtime = map_audio_state(self.audio_player.state());

        if self.playback_state == PlaybackRuntimeState::Playing
            && runtime == PlaybackRuntimeState::Stopped
        {
            self.play_next_after_finish().await;
            return;
        }

        self.playback_state = runtime;
    }

fn scrobble_level(&self) -> &'static str {
        self.config.audio_quality.as_api_level()
    }

    /// 播放开始上报(桌面客户端 NCBL/PLV 通道)
    async fn scrobble_v1_start(&mut self, song_id: &str, total_ms: i64) {
        let source = self.config.scrobble_source.clone();
        let level = self.scrobble_level();
        let _ = self
            .api
            .scrobble_v1_plv(song_id, &source, "", total_ms / 1000, level)
            .await;
    }

    /// 播放结束上报(桌面客户端 NCBL/PLD 通道)
    async fn scrobble_v1_end(&mut self, song_id: &str, played_secs: i64, total_ms: i64) {
        let source = self.config.scrobble_source.clone();
        let level = self.scrobble_level();
        let _ = self
            .api
            .scrobble_v1_pld(song_id, &source, "", played_secs, total_ms / 1000, level)
            .await;
    }

async fn play_next_after_finish(&mut self) {
         let len = self.queue_lock().tracks.len();
         let duration = self.scrobble_start_time.map(|start| start.elapsed().as_secs() as i64).unwrap_or(0);
         let scrobble_song_id = self.scrobble_online_song_id.clone();
         if len == 0 {
             if let Some(track) = self.now_playing.take() {
                let song_id = scrobble_song_id.as_deref().unwrap_or(&track.song_id);
                self.scrobble_v1_end(song_id, duration, track.duration_ms).await;
             }
             self.scrobble_start_time = None;
             self.scrobble_online_song_id = None;
             self.playback_state = PlaybackRuntimeState::Stopped;
             return;
         }

         // If a next-up is set, find it in the queue and play it.
         let next_up = self.queue_lock().next_up_song_id.take();
         if next_up.is_some() {
             self.queue_lock().next_up_copy_inserted = false;
         }
         let next_up_index = next_up.as_deref().and_then(|song_id| {
             self.queue_lock()
                 .tracks
                 .iter()
                 .position(|t| t.song_id == song_id)
         });
         if let Some(idx) = next_up_index {
             if let Some(track) = self.now_playing.take() {
                let song_id = scrobble_song_id.as_deref().unwrap_or(&track.song_id);
                self.scrobble_v1_end(song_id, duration, track.duration_ms).await;
             }
             self.scrobble_start_time = None;
             self.scrobble_online_song_id = None;
             self.play_queue_index(idx, false).await;
             return;
         }
         // Next-up track not in queue; fall through to repeat mode logic.

         let current = self.queue_lock().index.unwrap_or(0).min(len - 1);

         let target = match self.playback_repeat_mode {
             PlaybackRepeatMode::Sequence => {
                 if current + 1 < len {
                     Some(current + 1)
                 } else {
                     None
                 }
             }
             PlaybackRepeatMode::LoopAll => Some((current + 1) % len),
             PlaybackRepeatMode::LoopOne => Some(current),
             PlaybackRepeatMode::Shuffle => Some(pick_shuffle_index(len, current)),
         };

         if let Some(index) = target {
             if let Some(track) = self.now_playing.take() {
                let song_id = scrobble_song_id.as_deref().unwrap_or(&track.song_id);
                self.scrobble_v1_end(song_id, duration, track.duration_ms).await;
             }
             self.scrobble_start_time = None;
             self.scrobble_online_song_id = None;
             self.play_queue_index(index, false).await;
         } else {
             if let Some(track) = self.now_playing.take() {
                let song_id = scrobble_song_id.as_deref().unwrap_or(&track.song_id);
                self.scrobble_v1_end(song_id, duration, track.duration_ms).await;
             }
             self.scrobble_start_time = None;
             self.scrobble_online_song_id = None;
             self.playback_state = PlaybackRuntimeState::Stopped;
             self.set_runtime_status(self.lang_text("播放结束", "Playback finished"));
         }
     }

async fn play_queue_index(&mut self, index: usize, announce: bool) {
         let t0 = std::time::Instant::now();
         eprintln!("[START-DEBUG] play_queue_index begin index={index}");

         // A queued streaming seek belongs to the previous track.
         self.pending_streaming_seek = None;
         self.last_streaming_seek_at = None;

// Send playend for the currently playing song before switching.
          let (prev_song_id, prev_duration, prev_total_ms) = if let Some(current) = self.now_playing.as_ref() {
              let song_id = self.scrobble_online_song_id.as_deref().unwrap_or(&current.song_id).to_string();
              let duration = self.scrobble_start_time.map(|start| start.elapsed().as_secs() as i64).unwrap_or(0);
              (Some(song_id), duration, current.duration_ms)
          } else {
              (None, 0, 0)
           };
            if let Some(ref sid) = prev_song_id {
              self.scrobble_v1_end(sid, prev_duration, prev_total_ms).await;
          }
          self.scrobble_start_time = None;
          self.scrobble_online_song_id = None;

         let Some(track) = self.queue_lock().tracks.get(index).cloned() else {
             return;
         };
        if track.is_local {
            // Try to match local track to an online song (for scrobbling, like/cloud
            // sync and collapsed-bar display).
            let online_match = self
                .match_local_track_online(&track)
                .await
                .map(|(sid, cover, name, artist, album)| (sid, cover, name, artist, album));
            let online_song_id = online_match.as_ref().map(|m| m.0.clone());
            self.scrobble_online_song_id = online_song_id.clone();
            self.play_local_queue_index(index, track, announce, online_match).await;
            return;
        }

        let mut enriched = track.clone();
        // Switch UI state immediately and avoid blocking network fetches here.
        self.enrich_track_metadata(&mut enriched, false).await;
        if enriched.file_name.is_none() && self.cloud_song_ids.contains(&enriched.song_id) {
            if let Some((name, size)) = self.cloud_file_info(&enriched.song_id) {
                enriched.file_name = Some(name);
                enriched.file_size = Some(size);
            }
        }
        if let Some(slot) = self.queue_lock().tracks.get_mut(index) {
            slot.cover = enriched.cover.clone();
            slot.file_name = enriched.file_name.clone();
            slot.file_size = enriched.file_size;
        }
self.trim_non_current_cover_memory(index);
        self.now_playing = Some(enriched.clone());
        if let Some(track) = self.now_playing.as_ref() {
            let sid = track.song_id.clone();
            let dur = track.duration_ms;
            self.scrobble_v1_start(&sid, dur).await;
        }
        self.scrobble_start_time = Some(Instant::now());
        self.refresh_now_playing_like_state().await;
        self.queue_lock().index = Some(index);
        self.queue_lock().next_up_song_id = None;
        self.queue_lock().next_up_copy_inserted = false;
        self.cover_fetch_inflight_url = None;
        self.cover_fetch_last_attempt_at = None;
        self.maybe_schedule_now_playing_cover_fetch();
        self.lyric_fetch_inflight_song_id = None;
        self.lyric_fetch_last_attempt_at = None;
        self.maybe_schedule_now_playing_lyric_fetch();
        self.persist_playback_memory();

        // 在线曲目优先播放本地副本：本地库中有按 标题|歌手 匹配的本地文件时，
        // 音频源切换为本地文件，但保持在线曲目身份（封面/歌词/scrobble 仍按
        // 在线歌曲，Alt+I 详情与全屏页显示在线信息）。
        if self.config.prefer_local_copy {
            if let Some(local_path) = self
                .local_copy_paths(
                    &track.title,
                    &track.artist,
                    Some(track.duration_ms),
                    &track.album,
                )
                .first()
                .cloned()
                .filter(|p| p.is_file())
            {
                match self.audio_player.play_local_file(&track.song_id, local_path.clone()) {
                    Ok(()) => {
                        self.playback_state = PlaybackRuntimeState::Playing;
                        if announce {
                            self.set_runtime_status(format!(
                                "{}: {} - {}",
                                self.lang_text("正在播放", "Now Playing"),
                                enriched.title,
                                enriched.artist
                            ));
                        }
                        return;
                    }
                    Err(err) => {
                        eprintln!("[PREFER-LOCAL] local copy play failed: {err}");
                    }
                }
            }
        }

        let quality = self.config.audio_quality.as_api_level();
let fail = move |err, app: &mut Self| {
             app.now_playing_liked = false;
             app.playback_state = PlaybackRuntimeState::Stopped;
             app.scrobble_start_time = None;
             app.scrobble_online_song_id = None;
            app.set_runtime_status(format!(
                "{}: {}",
                app.lang_text("播放失败", "Playback failed"),
                err
            ));
        };
        // Resolve the streaming URL first so the cache can be keyed on it: a
        // proxy/source change yields a different URL, hence a different cache
        // file, so a stale cache from a previous source is never played.
        let url_result = self
            .api
            .song_stream_url_with_quality(&track.song_id, quality)
            .await;
        match url_result {
            Err(err) => {
                // URL resolution failed (e.g. offline): fall back to any
                // existing legacy cache so already-downloaded songs still play.
                match self.audio_player.play_cached_song(&track.song_id, quality, "") {
                    Ok(true) => {
                        self.playback_state = PlaybackRuntimeState::Playing;
                        if announce {
                            self.set_runtime_status(format!(
                                "{}: {} - {}",
                                self.lang_text("正在播放", "Now Playing"),
                                enriched.title,
                                enriched.artist
                            ));
                        }
                    }
                    _ => fail(err, self),
                }
            }
            Ok(result) => {
                let fingerprint = cache_fingerprint_for_url(&result.url);
                // Streaming client/URL shared by cache verification and playback.
                let (stream_http, stream_url) = build_stream_client(
                    &self.api,
                    self.config.proxy_enabled,
                    &self.config.proxy_address,
                    &result.url,
                );
                // Detect VIP trial clips: returned audio duration < full song duration
                // freeTrialInfo is unreliable (present for ALL songs, not just trials)
                let is_trial = result.time_ms > 0
                    && track.duration_ms > 0
                    && result.time_ms < track.duration_ms;

                // Verify a cached file still matches the current stream source
                // before playing it: the request URL stays the same when a
                // proxy/provider switches source, so only the served content
                // (probed as a small leading prefix) can tell them apart.
                if !is_trial && self.config.cache.verify_audio_source {
                    let fp_path = self
                        .audio_player
                        .cached_song_path(&track.song_id, quality, &fingerprint);
                    let legacy_path = self
                        .audio_player
                        .cached_song_path(&track.song_id, quality, "");
                    let cache_exists = |p: &Path| -> bool {
                        fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false)
                    };
                    let candidate = if cache_exists(&fp_path) {
                        Some(fp_path.clone())
                    } else if cache_exists(&legacy_path) {
                        Some(legacy_path.clone())
                    } else {
                        None
                    };
                    if let Some(candidate) = candidate {
                        let probe = probe_stream_source(
                            &stream_http,
                            &stream_url,
                            self.api.session_cookie(),
                        )
                        .await;
                        // A failed/empty probe (offline, proxy down) cannot be
                        // compared: fall back to the cached file.
                        let verified = match probe {
                            Ok(bytes) if !bytes.is_empty() => {
                                prefix_hash(&bytes) == file_prefix_hash(&candidate, bytes.len())
                            }
                            _ => true,
                        };
                        if verified {
                            match self
                                .audio_player
                                .play_cached_song(&track.song_id, quality, &fingerprint)
                            {
                                Ok(true) => {
                                    self.playback_state = PlaybackRuntimeState::Playing;
                                    if announce {
                                        self.set_runtime_status(format!(
                                            "{}: {} - {}",
                                            self.lang_text("正在播放", "Now Playing"),
                                            enriched.title,
                                            enriched.artist
                                        ));
                                    }
                                    return;
                                }
                                _ => {
                                    // Cached file vanished between check and
                                    // play (rare): fall through to streaming.
                                }
                            }
                        } else {
                            // The stream source changed (e.g. proxy provider
                            // switched): the cached audio is stale. Discard every
                            // cached copy of this song/quality (fingerprinted and
                            // legacy) and re-download from the current source.
                            for stale in [&fp_path, &legacy_path] {
                                let _ = fs::remove_file(stale);
                                let _ = fs::remove_file(stale.with_extension("part"));
                            }
                            eprintln!(
                                "[CACHE-VERIFY] source changed for {}, discarding stale cache {}",
                                track.song_id,
                                candidate.display()
                            );
                        }
                    }
                } else if !is_trial {
                    // Verification disabled: play the cache directly if present.
                    match self
                        .audio_player
                        .play_cached_song(&track.song_id, quality, &fingerprint)
                    {
                        Ok(true) => {
                            self.playback_state = PlaybackRuntimeState::Playing;
                            if announce {
                                self.set_runtime_status(format!(
                                    "{}: {} - {}",
                                    self.lang_text("正在播放", "Now Playing"),
                                    enriched.title,
                                    enriched.artist
                                ));
                            }
                            return;
                        }
                        _ => {}
                    }
                }

                // Song not cached (or stale) - start streaming playback while
                // prefetching in background.
                self.audio_player.stop();
                self.set_runtime_status(format!(
                    "{}: {} - {}",
                    self.lang_text("正在缓冲", "Buffering"),
                    enriched.title,
                    enriched.artist
                ));

                let cache_path = self
                    .audio_player
                    .cached_song_path(&track.song_id, quality, &fingerprint);
                let effective_cache_path = if is_trial {
                    None // VIP trial clips: skip caching
                } else {
                    Some(cache_path.clone())
                };
                let (progress_tx, progress_rx) = watch::channel::<(u64, u64)>((0, 0));
                let lossless = matches!(result.format_type.as_str(), "flac" | "ape" | "wav");
                match StreamingDownload::start(
                    &stream_http,
                    &stream_url,
                    effective_cache_path.clone(),
                    false,
                    self.api.session_cookie(),
                    progress_tx,
                    0,
                )
                .await
                {
                    Ok(download) => match download.reader() {
                        Ok(reader) => {
                            match self
                                .audio_player
                                .play_streaming(
                                    reader,
                                    &track.song_id,
                                    effective_cache_path,
                                    progress_rx,
                                    Duration::ZERO,
                                    &fingerprint,
                                    download,
                                    lossless,
                                )
                                .await
                            {
                                Ok(()) => {
                                    self.playback_state = PlaybackRuntimeState::Playing;
                                    if announce {
                                        self.set_runtime_status(format!(
                                            "{}: {} - {}",
                                            self.lang_text("正在播放", "Now Playing"),
                                            enriched.title,
                                            enriched.artist
                                        ));
                                    }
                                }
                                Err(err) => fail(err, self),
                            }
                        }
                        Err(err) => fail(err, self),
                    },
                    Err(err) => fail(err, self),
                }
            }
        }
        eprintln!(
            "[START-DEBUG] play_queue_index end +{:?} state={:?}",
            t0.elapsed(),
            self.playback_state
        );
    }

    fn refresh_rich_lyrics_overrides(&mut self) {
        let Some(dir) = self.rich_lyrics_overrides_dir.clone() else {
            return;
        };
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return;
        };
        let mut map: HashMap<PathBuf, Arc<Vec<LyricLine>>> = HashMap::new();
        let mut new_cache: HashMap<PathBuf, (SystemTime, PathBuf, Arc<Vec<LyricLine>>)> =
            HashMap::new();
        for entry in rd.flatten() {
            let entry_path = entry.path();
            if entry_path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(mtime) = entry.metadata().and_then(|m| m.modified()).ok() else {
                continue;
            };
            if let Some((stored_mtime, track_path, lyrics)) = self
                .rich_lyrics_overrides_cache
                .get(&entry_path)
            {
                if stored_mtime == &mtime {
                    if lyrics_are_rich(lyrics) {
                        map.insert(track_path.clone(), Arc::clone(lyrics));
                    }
                    new_cache.insert(
                        entry_path,
                        (mtime, track_path.clone(), Arc::clone(lyrics)),
                    );
                    continue;
                }
            }
            let Ok(raw) = std::fs::read_to_string(&entry_path) else {
                continue;
            };
            let Ok((track_path, meta)) = serde_json::from_str::<(
                PathBuf,
                crate::app::state::TrackMetadata,
            )>(&raw)
            else {
                continue;
            };
            if let Some(lyrics) = meta.lyrics {
                let arc = Arc::new(lyrics);
                if lyrics_are_rich(&arc) {
                    map.insert(track_path.clone(), Arc::clone(&arc));
                }
                new_cache.insert(entry_path, (mtime, track_path, arc));
            }
        }
        self.rich_lyrics_overrides = map;
        self.rich_lyrics_overrides_cache = new_cache;
        // eprintln!(
        //     "[DEBUG] refresh_rich_lyrics_overrides: loaded {} rich lyric overrides",
        //     self.rich_lyrics_overrides.len()
        // );
    }

    fn cache_rich_lyrics_session(&mut self, song_id: String, lyrics: Vec<LyricLine>) {
        const RICH_LYRIC_SESSION_CAP: usize = 32;
        if let Some(pos) = self.rich_lyrics_session_order.iter().position(|k| *k == song_id) {
            self.rich_lyrics_session_order.remove(pos);
        }
        self.rich_lyrics_session_order.push_back(song_id.clone());
        self.rich_lyrics_session.insert(song_id, Arc::new(lyrics));
        while self.rich_lyrics_session.len() > RICH_LYRIC_SESSION_CAP {
            if let Some(old) = self.rich_lyrics_session_order.pop_front() {
                self.rich_lyrics_session.remove(&old);
            }
        }
    }

    async fn play_local_queue_index(
        &mut self,
        index: usize,
        track: PlaybackTrack,
        announce: bool,
        online_match: Option<(String, Option<String>, String, String, String)>,
    ) {
        self.refresh_rich_lyrics_overrides();
        let (cover, lyrics) = if let Some(ref path) = track.file_path {
            (
                crate::local_library::read_cover_at_path(path).map(Arc::new),
                crate::local_library::read_lyrics_at_path(path, track.lrc_path.as_deref()),
            )
        } else {
            (None, None)
        };

        let mut effective_lyrics = lyrics;
        if self.config.lyric_display_mode
            != crate::app::state::LyricDisplayMode::Local
        {
            if let Some(path) = track.file_path.as_deref() {
                if let Some(rich) = self.rich_lyrics_overrides.get(path) {
                    effective_lyrics = Some((**rich).clone());
                }
            }
            if effective_lyrics.is_none() {
                if let Some(rich) = self.rich_lyrics_session.get(&track.song_id) {
                    effective_lyrics = Some((**rich).clone());
                }
            }
        }

        let mut now = track.clone();
        if cover.is_some() {
            now.cover = cover.clone();
        }
        if effective_lyrics.is_some() {
            now.lyrics = effective_lyrics.clone();
            self.lyrics_generation = self.lyrics_generation.wrapping_add(1);
        }
        if let Some((_, cover_url, name, artist, album)) = &online_match {
            if !name.trim().is_empty() {
                now.title = name.clone();
            }
            if !artist.trim().is_empty() {
                now.artist = artist.clone();
            }
            if !album.trim().is_empty() {
                now.album = album.clone();
            }
            if now.cover.is_none() && now.cover_url.is_none() {
                if let Some(url) = cover_url {
                    if !url.trim().is_empty() {
                        now.cover_url = Some(url.trim().to_string());
                    }
                }
            }
        }
        if let Some(slot) = self.queue_lock().tracks.get_mut(index) {
            if cover.is_some() {
                slot.cover = cover;
            }
            if effective_lyrics.is_some() {
                slot.lyrics = effective_lyrics;
            }
        }
        self.trim_non_current_cover_memory(index);

        let now_announce_title = now.title.clone();
        let now_announce_artist = now.artist.clone();
        let now_total_ms = now.duration_ms;
        self.now_playing = Some(now);
        self.refresh_now_playing_like_state().await;
        self.scrobble_start_time = Some(Instant::now());
        if let Some(ref online_id) = online_match.as_ref().map(|m| m.0.clone()) {
            self.scrobble_v1_start(online_id, now_total_ms).await;
        }
        self.queue_lock().index = Some(index);
        self.queue_lock().next_up_song_id = None;
        self.queue_lock().next_up_copy_inserted = false;
        self.lyric_fetch_inflight_song_id = None;
        self.lyric_fetch_last_attempt_at = None;
        self.maybe_schedule_now_playing_lyric_fetch();
        self.persist_playback_memory();

        if let Some(ref path) = track.file_path {
            match self.audio_player.play_local_file(&track.song_id, path.clone()) {
                Ok(()) => {
                    self.playback_state = PlaybackRuntimeState::Playing;
                    if announce {
                        self.set_runtime_status(format!(
                            "{}: {} - {}",
                            self.lang_text("正在播放", "Now Playing"),
                            now_announce_title,
                            now_announce_artist
                        ));
                    }
                }
Err(err) => {
                       self.now_playing = None;
                       self.playback_state = PlaybackRuntimeState::Stopped;
                       self.scrobble_start_time = None;
                       self.scrobble_online_song_id = None;
                    self.set_runtime_status(format!(
                        "{}: {}",
                        self.lang_text("播放失败", "Playback failed"),
                        err
                    ));
                }
            }
        }
    }

    fn cover_cache_path_for_url(&self, url: &str) -> Option<PathBuf> {
        let key = url.trim();
        if key.is_empty() {
            return None;
        }

        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        let hash = hasher.finish();
        Some(self.cover_cache_dir.join(format!("{hash:016x}.img")))
    }

    fn load_cover_from_disk_cache(&self, url: &str) -> Option<Vec<u8>> {
        let path = self.cover_cache_path_for_url(url)?;
        let bytes = fs::read(path).ok()?;
        if bytes.is_empty() {
            return None;
        }
        Some(bytes)
    }

    fn persist_cover_to_disk_cache(&self, url: &str, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }

        let Some(path) = self.cover_cache_path_for_url(url) else {
            return;
        };

        let _ = fs::create_dir_all(&self.cover_cache_dir);
        let _ = fs::write(path, bytes);
    }

    async fn fetch_cover_with_disk_cache(&self, url: &str) -> Option<Vec<u8>> {
        if let Some(bytes) = self.load_cover_from_disk_cache(url) {
            return Some(bytes);
        }

        let bytes = self.api.fetch_cover_bytes_cached(url).await.ok()?;
        if bytes.is_empty() {
            return None;
        }
        Some(bytes)
    }

    fn apply_cover_fetch_result(&mut self, result: CoverFetchResult) {
        if self.cover_fetch_inflight_url.as_deref() == Some(result.url.as_str()) {
            self.cover_fetch_inflight_url = None;
        }

        let Some(now) = self.now_playing.as_ref() else {
            return;
        };
        if now.song_id != result.song_id {
            return;
        }

        if now.cover.is_some() {
            return;
        }

        let Some(bytes) = result.bytes else {
            return;
        };

        self.persist_cover_to_disk_cache(&result.url, &bytes);
        let cover = Arc::new(bytes);
        if let Some(now_mut) = self.now_playing.as_mut() {
            now_mut.cover = Some(cover.clone());
        }

        let index = self.queue_lock().index;
        if let Some(index) = index {
            let mut queue = self.queue_lock();
            if let Some(slot) = queue.tracks.get_mut(index) {
                slot.cover = Some(cover);
            }
        }
    }

    fn maybe_schedule_now_playing_cover_fetch(&mut self) {
        let (song_id, url) = match self.now_playing.as_ref() {
            Some(now) if now.cover.is_none() => {
                let Some(url) = now.cover_url.clone() else {
                    return;
                };
                (now.song_id.clone(), url)
            }
            Some(_) => {
                self.cover_fetch_inflight_url = None;
                return;
            }
            None => {
                return;
            }
        };

        if let Some(bytes) = self.load_cover_from_disk_cache(&url) {
            let cover = Arc::new(bytes);
            if let Some(now_mut) = self.now_playing.as_mut() {
                now_mut.cover = Some(cover.clone());
            }
            let index = self.queue_lock().index;
            if let Some(index) = index {
                let mut queue = self.queue_lock();
                if let Some(slot) = queue.tracks.get_mut(index) {
                    slot.cover = Some(cover);
                }
            }
            self.cover_fetch_inflight_url = None;
            return;
        }

        if self.cover_fetch_inflight_url.as_deref() == Some(url.as_str()) {
            return;
        }

        let now_at = Instant::now();
        if let Some(last) = self.cover_fetch_last_attempt_at {
            if now_at.duration_since(last) < Duration::from_millis(COVER_FETCH_RETRY_MS) {
                return;
            }
        }

        let req = CoverFetchRequest {
            song_id,
            url: url.trim().into(),
        };
        if self.cover_fetch_tx.send(req).is_ok() {
            self.cover_fetch_inflight_url = Some(url);
            self.cover_fetch_last_attempt_at = Some(now_at);
        }
    }

    fn tick_cover_fetch(&mut self) {
        let needs_schedule = self
            .now_playing
            .as_ref()
            .map(|now| now.cover.is_none() && now.cover_url.is_some())
            .unwrap_or(false);
        if self.cover_fetch_inflight_url.is_none() && !needs_schedule {
            return;
        }

        loop {
            match self.cover_fetch_rx.try_recv() {
                Ok(result) => self.apply_cover_fetch_result(result),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }

        self.maybe_schedule_now_playing_cover_fetch();
    }

    fn apply_lyric_fetch_result(&mut self, result: LyricFetchResult) {
//         eprintln!("[DEBUG-NF] apply_lyric_fetch_result song_id={:?} resolved={:?} has_lyrics={}",
//             result.song_id, result.resolved_song_id, result.lyrics.is_some());

        if self.lyric_fetch_inflight_song_id.as_deref() == Some(result.song_id.as_str()) {
            self.lyric_fetch_inflight_song_id = None;
        }

        let mode = self.config.lyric_display_mode;
        let is_rich = result.lyrics.as_ref().is_some_and(|l| lyrics_are_rich(l));

        if mode != crate::app::state::LyricDisplayMode::Local && is_rich {
            if let Some((path, is_local, title, artist, album, duration_ms)) =
                self.find_lyrics_base_for_song_id(&result.song_id)
            {
                if is_local {
                    if let Some(lyrics) = result.lyrics.clone() {
                        self.cache_rich_lyrics_session(
                            result.song_id.clone(),
                            lyrics.clone(),
                        );
                        self.persist_host_rich_lyrics_override(
                            &path,
                            lyrics,
                            &title,
                            &artist,
                            &album,
                            duration_ms,
                        );
                    }
                }
            }
        } else if !is_rich {
            let now_at = Instant::now();
            self.rich_lyric_fetch_cooldown_until
                .retain(|_, until| now_at < *until);
            self.rich_lyric_fetch_cooldown_until.insert(
                result.song_id.clone(),
                now_at + Duration::from_millis(RICH_LYRIC_FETCH_COOLDOWN_MS),
            );
        }

        let Some(now) = self.now_playing.as_ref() else {
//             eprintln!("[DEBUG-NF] no now_playing");
            return;
        };
        if now.song_id != result.song_id {
//             eprintln!("[DEBUG-NF] song_id mismatch: now={:?} result={:?}", now.song_id, result.song_id);
            return;
        }
        let Some(lyrics) = result.lyrics else {
//             eprintln!("[DEBUG-NF] no lyrics in result");
            return;
        };
        let upgrade = mode != crate::app::state::LyricDisplayMode::Local
            && is_rich
            && now.lyrics.is_some();
        if now.lyrics.is_some() && !upgrade {
//             eprintln!("[DEBUG-NF] already has lyrics");
            return;
        }

//         eprintln!("[DEBUG-NF] applying {} lyric lines", lyrics.len());
        if let Some(now_mut) = self.now_playing.as_mut() {
            now_mut.lyrics = Some(lyrics.clone());
            self.lyrics_generation = self.lyrics_generation.wrapping_add(1);
            if let Some(ref resolved) = result.resolved_song_id {
                if now_mut.song_id.is_empty() {
                    now_mut.song_id = resolved.clone();
//                     eprintln!("[DEBUG-NF] updated song_id to {}", resolved);
                }
            }
        }
        let index = self.queue_lock().index;
        if let Some(index) = index {
            let mut queue = self.queue_lock();
            if let Some(slot) = queue.tracks.get_mut(index) {
                slot.lyrics = Some(lyrics);
                if let Some(ref resolved) = result.resolved_song_id {
                    if slot.song_id.is_empty() {
                        slot.song_id = resolved.clone();
                    }
                }
            }
        }
    }

    fn find_lyrics_base_for_song_id(
        &self,
        song_id: &str,
    ) -> Option<(PathBuf, bool, String, String, String, i64)> {
        let base = if let Some(now) = self.now_playing.as_ref().filter(|now| now.song_id == song_id) {
            Some(now.clone())
        } else {
            self.queue_lock()
                .tracks
                .iter()
                .find(|s| s.song_id == song_id)
                .cloned()
        }?;
        let path = base.file_path.clone()?;
        Some((
            path,
            base.is_local,
            base.title.clone(),
            base.artist.clone(),
            base.album.clone(),
            base.duration_ms,
        ))
    }

    fn persist_host_rich_lyrics_override(
        &mut self,
        path: &Path,
        lyrics: Vec<LyricLine>,
        title: &str,
        artist: &str,
        album: &str,
        duration_ms: i64,
    ) {
        let Some(dir) = self.rich_lyrics_overrides_dir.clone() else {
            return;
        };
        let meta = crate::app::state::TrackMetadata {
            title: title.to_string(),
            artist: artist.to_string(),
            album: album.to_string(),
            date: None,
            track_number: None,
            duration: Duration::from_millis(duration_ms.max(0) as u64),
            cover: None,
            cover_hash: None,
            cover_folder: None,
            lyrics: Some(lyrics.clone()),
            local_lyrics: None,
        };
        if !crate::app::state::write_override_entry(&dir, path, &meta) {
            return;
        }
        let arc = Arc::new(lyrics);
        self.rich_lyrics_overrides
            .insert(path.to_path_buf(), Arc::clone(&arc));
        let _ = cleanup_cache_dir(&dir, &self.config.cache);
        if let Ok(mtime) = std::fs::metadata(
            crate::app::state::override_entry_path(&dir, path),
        )
        .and_then(|m| m.modified())
        {
            self.rich_lyrics_overrides_cache.insert(
                crate::app::state::override_entry_path(&dir, path),
                (mtime, path.to_path_buf(), arc),
            );
        }
    }

    fn should_fetch_now_playing_lyrics(&self) -> bool {
        let Some(now) = self.now_playing.as_ref() else {
            return false;
        };
        if now.lyrics.is_none() {
            return true;
        }
        if self.config.lyric_display_mode
            == crate::app::state::LyricDisplayMode::Local
        {
            return false;
        }
        if !now.is_local {
            return false;
        }
        let Some(lyrics) = now.lyrics.as_ref() else {
            return false;
        };
        if lyrics_are_rich(lyrics) {
            return false;
        }
        if let Some(cooldown_until) = self.rich_lyric_fetch_cooldown_until.get(&now.song_id) {
            if Instant::now() < *cooldown_until {
                return false;
            }
        }
        true
    }

    fn maybe_schedule_now_playing_lyric_fetch(&mut self) {
        let (song_id, is_local, title, artist, duration_ms) = match self.now_playing.as_ref() {
            Some(now) if self.should_fetch_now_playing_lyrics() => {
                (now.song_id.clone(), now.is_local, now.title.clone(), now.artist.clone(), now.duration_ms)
            }
            Some(_) => {
                self.lyric_fetch_inflight_song_id = None;
                return;
            }
            None => {
                return;
            }
        };

//         eprintln!("[DEBUG-NF] maybe_schedule song_id={:?} is_local={} title={:?} artist={:?}", song_id, is_local, title, artist);

        if self.lyric_fetch_inflight_song_id.as_deref() == Some(song_id.as_str()) {
//             eprintln!("[DEBUG-NF] skip: inflight matches");
            return;
        }

        let now_at = Instant::now();
        if let Some(last) = self.lyric_fetch_last_attempt_at {
            if now_at.duration_since(last) < Duration::from_millis(LYRICS_FETCH_RETRY_MS) {
//                 eprintln!("[DEBUG-NF] skip: retry cooldown");
                return;
            }
        }

        let req = LyricFetchRequest {
            song_id: song_id.clone(),
            is_local,
            title,
            artist,
            duration_ms,
            cookie: self
                .api
                .session_cookie()
                .map(|value| value.to_string())
                .or_else(|| self.session_cookie.clone()),
        };
        if self.lyric_fetch_tx.send(req).is_ok() {
//             eprintln!("[DEBUG-NF] request sent");
            self.lyric_fetch_inflight_song_id = Some(song_id);
            self.lyric_fetch_last_attempt_at = Some(now_at);
        }
    }

    fn tick_lyric_fetch(&mut self) {
        let needs_schedule = self.should_fetch_now_playing_lyrics();
        if self.lyric_fetch_inflight_song_id.is_none() && !needs_schedule {
            return;
        }

        loop {
            match self.lyric_fetch_rx.try_recv() {
                Ok(result) => self.apply_lyric_fetch_result(result),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }

        self.maybe_schedule_now_playing_lyric_fetch();
    }

    fn trim_non_current_cover_memory(&mut self, current_index: usize) {
        let cover_cache_dir = self.cover_cache_dir.clone();
        for (idx, track) in self.queue_lock().tracks.iter_mut().enumerate() {
            if idx == current_index {
                continue;
            }

            if let (Some(bytes), Some(url)) = (track.cover.as_deref(), track.cover_url.as_deref()) {
                let mut hasher = DefaultHasher::new();
                url.hash(&mut hasher);
                let hash = hasher.finish();
                let path = cover_cache_dir.join(format!("{hash:016x}.img"));
                let _ = fs::create_dir_all(&cover_cache_dir);
                let _ = fs::write(path, bytes);
            }
            track.cover = None;
        }
    }

    async fn enrich_track_metadata(&mut self, track: &mut PlaybackTrack, allow_network: bool) {
        if track.cover.is_none() {
            if let Some(url) = track.cover_url.as_deref() {
                let bytes = if allow_network {
                    self.fetch_cover_with_disk_cache(url).await
                } else {
                    self.load_cover_from_disk_cache(url)
                };
                if let Some(bytes) = bytes {
                    track.cover = Some(Arc::new(bytes));
                }
            }
        }

        if allow_network && track.cover.is_none() {
            if let Ok(detail) = self.api.song_detail(&track.song_id).await {
                if let Some(song) = detail
                    .body
                    .get("songs")
                    .and_then(|value| value.as_array())
                    .and_then(|items| items.first())
                {
                    if let Some(cover_url) =
                        song.pointer("/al/picUrl").and_then(|value| value.as_str())
                    {
                        if let Some(bytes) = self.fetch_cover_with_disk_cache(cover_url).await {
                            track.cover = Some(Arc::new(bytes));
                        }
                    }
                }
            }
        }

        if allow_network && track.lyrics.is_none() {
            if let Ok(lyric) = self.api.lyric(&track.song_id).await {
                if let Some(raw_lrc) = lyric
                    .body
                    .pointer("/lrc/lyric")
                    .and_then(|value| value.as_str())
                {
                    track.lyrics =
                        crate::data::metadata::parse_lrc(raw_lrc).or_else(|| {
                            crate::data::metadata::parse_plain_lyrics(raw_lrc)
                        });
                }
            }
        }
    }

    async fn replace_queue_and_play(&mut self, queue: Vec<PlaybackTrack>, index: usize) {
        if queue.is_empty() {
            self.set_runtime_status(
                self.lang_text("当前页面没有可播放歌曲", "No playable songs on this page"),
            );
            return;
        }

        self.queue_lock().next_up_song_id = None;
        self.queue_lock().next_up_copy_inserted = false;
        self.clear_queue_filter_state();
        self.queue_lock().tracks = queue;
        let target = index.min(self.queue_lock().tracks.len() - 1);
        self.play_queue_index(target, true).await;
    }

    fn build_queue_from_playlist(&self) -> (Vec<PlaybackTrack>, usize) {
        let focused = self.playlist.focused_idx;
        let mut queue = Vec::new();
        let mut mapped_focus = None;

        for (idx, track) in self.playlist.tracks.iter().enumerate() {
            if let Some(item) = PlaybackTrack::from_playlist_track(track) {
                if idx == focused {
                    mapped_focus = Some(queue.len());
                }
                queue.push(item);
            }
        }

        let target = mapped_focus.unwrap_or(0);
        (queue, target)
    }

    fn build_queue_from_search(&self) -> (Vec<PlaybackTrack>, usize) {
        let focused = self.search.focused_idx;
        let mut queue = Vec::new();
        let mut mapped_focus = None;

        for (idx, item) in self.search.results.iter().enumerate() {
            if let Some(track) = PlaybackTrack::from_search_item(item) {
                if idx == focused {
                    mapped_focus = Some(queue.len());
                }
                queue.push(track);
            }
        }

        let target = mapped_focus.unwrap_or(0);
        (queue, target)
    }

    async fn play_focused_playlist_track(&mut self) {
        let Some(track) = self.playlist.tracks.get(self.playlist.focused_idx) else {
            return;
        };

        match track.kind {
            PlaylistTrackKind::Song => {
                let (queue, target) = self.build_queue_from_playlist();
                self.replace_queue_and_play(queue, target).await;
            }
            PlaylistTrackKind::Album | PlaylistTrackKind::Ep | PlaylistTrackKind::Single => {
                self.open_focused_playlist_album().await;
            }
        }
    }

    async fn play_focused_search_track(&mut self) {
        if !matches!(
            self.search.filter,
            SearchFilter::Single | SearchFilter::SongId
        ) {
            self.set_runtime_status(self.lang_text(
                "仅“单曲”搜索结果支持直接播放",
                "Only 'Single' search results support direct playback",
            ));
            return;
        }

        let (queue, target) = self.build_queue_from_search();
        self.replace_queue_and_play(queue, target).await;
    }

    async fn play_focused_author_tile(&mut self) {
        let Some(item) = self.author.tiles.get(self.author.focused_idx) else {
            return;
        };

        let (section_title, tracks, section_cover) = match item.kind {
            AuthorTileKind::HotSong => (
                self.lang_text("热门歌曲", "Hot Songs").to_string(),
                self.author.hot_songs.clone(),
                self.author
                    .hot_songs
                    .first()
                    .and_then(|track| track.cover_url.clone())
                    .or_else(|| self.author.cover.url.clone()),
            ),
            AuthorTileKind::Album => (
                self.lang_text("专辑", "Albums").to_string(),
                self.author.albums.clone(),
                self.author
                    .albums
                    .first()
                    .and_then(|track| track.cover_url.clone())
                    .or_else(|| self.author.cover.url.clone()),
            ),
            AuthorTileKind::Ep => (
                "EP".to_string(),
                self.author.eps.clone(),
                self.author
                    .eps
                    .first()
                    .and_then(|track| track.cover_url.clone())
                    .or_else(|| self.author.cover.url.clone()),
            ),
            AuthorTileKind::Single => (
                "Single".to_string(),
                self.author.singles.clone(),
                self.author
                    .singles
                    .first()
                    .and_then(|track| track.cover_url.clone())
                    .or_else(|| self.author.cover.url.clone()),
            ),
        };

        if tracks.is_empty() {
            self.set_runtime_status(self.lang_text(
                "当前分类暂无可用内容",
                "This section has no available items",
            ));
            return;
        }

        self.playlist_return_page = Page::Author;
        self.playlist_section_return_snapshot = None;
        self.playlist.id = self
            .author
            .id
            .as_ref()
            .map(|id| format!("artist:{}:{}", id, section_title));
        self.playlist.title = format!("{} · {}", self.author.title, section_title);
        self.playlist.artist = self.author.title.clone();
        self.playlist.description = self
            .lang_text(
                "按 Enter 进入专辑或播放歌曲，Esc 返回作者页",
                "Press Enter to open album or play song, Esc to return",
            )
            .to_string();
        let flags = self.playlist_sort_flags(&tracks);
        self.playlist.set_tracks(tracks, &flags);
        self.playlist.is_online_playlist = false;
        self.playlist.collect_confirm = false;
        section_cover.map(|x| self.playlist.cover.load(self.api.clone(), x));
        self.page = Page::Playlist;
    }

    async fn open_focused_playlist_album(&mut self) {
        let (album_id, title, fallback_cover_url, track_kind) = {
            let Some(track) = self.playlist.tracks.get(self.playlist.focused_idx) else {
                return;
            };

            let Some(album_id) = track.id.clone() else {
                self.set_runtime_status(self.lang_text(
                    "当前条目缺少专辑 ID，无法打开",
                    "The current item has no album ID",
                ));
                return;
            };

            (
                album_id,
                track.title.clone(),
                track.cover_url.clone(),
                track.kind,
            )
        };

        let is_author_section_album = self.playlist_return_page == Page::Author
            && matches!(
                track_kind,
                PlaylistTrackKind::Album | PlaylistTrackKind::Ep | PlaylistTrackKind::Single
            );
        let section_snapshot = if is_author_section_album {
            Some(self.playlist.clone())
        } else {
            None
        };

        match self.load_album_detail(&album_id).await {
            Ok(()) => {
                self.playlist_section_return_snapshot = section_snapshot;
                match (&self.playlist.cover.image, fallback_cover_url) {
                    (None, Some(url)) => self.playlist.cover.load(self.api.clone(), url),
                    _ => (),
                }
                self.set_runtime_status(format!(
                    "{} {}",
                    self.lang_text("已打开专辑", "Opened album"),
                    title
                ));
            }
            Err(err) => {
                self.set_runtime_status(format!(
                    "{}: {}",
                    self.lang_text("打开专辑失败", "Failed to open album"),
                    err
                ));
            }
        }
    }

    async fn open_focused_search_author(&mut self) {
        if self.search.filter != SearchFilter::Author {
            return;
        }

        let (artist_id, title, fallback_cover_url) = {
            let Some(item) = self.search.results.get(self.search.focused_idx) else {
                return;
            };

            let Some(artist_id) = item.artist_id.clone() else {
                self.search.status_line = self
                    .lang_text(
                        "当前结果缺少作者 ID，无法打开作者页",
                        "The current result has no author ID",
                    )
                    .to_string();
                return;
            };

            (artist_id, item.left_label.clone(), item.cover_url.clone())
        };

        self.search.status_line = format!("正在加载作者 {}", title);

        match self.load_author_detail(&artist_id).await {
            Ok(()) => {
                match (&self.author.cover.image, fallback_cover_url) {
                    (None, Some(url)) => self.author.cover.load(self.api.clone(), url),
                    _ => (),
                }
                self.playlist_section_return_snapshot = None;
                self.page = Page::Author;
                self.search.status_line = format!("已打开作者 {}", self.author.title);
            }
            Err(err) => {
                self.search.status_line = format!("打开作者页失败: {}", err);
            }
        }
    }

    async fn open_focused_search_album(&mut self) {
        if self.search.filter != SearchFilter::Album {
            return;
        }

        let (album_id, title, fallback_cover_url) = {
            let Some(item) = self.search.results.get(self.search.focused_idx) else {
                return;
            };

            let Some(album_id) = item.album_id.clone() else {
                self.search.status_line = self
                    .lang_text(
                        "当前结果缺少专辑 ID，无法打开专辑页",
                        "The current result has no album ID",
                    )
                    .to_string();
                return;
            };

            (
                album_id,
                item.title
                    .clone()
                    .unwrap_or_else(|| item.left_label.clone()),
                item.cover_url.clone(),
            )
        };

        self.search.status_line = format!(
            "{} {}",
            self.lang_text("正在加载专辑", "Loading album"),
            title
        );

        match self.load_album_detail(&album_id).await {
            Ok(()) => {
                self.playlist_section_return_snapshot = None;
                match (&self.playlist.cover.image, fallback_cover_url) {
                    (None, Some(url)) => self.playlist.cover.load(self.api.clone(), url),
                    _ => (),
                }
                self.playlist_return_page = Page::Search;
                self.page = Page::Playlist;
                self.search.status_line =
                    format!("{} {}", self.lang_text("已打开专辑", "Opened album"), title);
            }
            Err(err) => {
                self.search.status_line = format!(
                    "{}: {}",
                    self.lang_text("打开专辑失败", "Failed to open album"),
                    err
                );
            }
        }
    }

    async fn open_focused_search_playlist(&mut self) {
        if self.search.filter != SearchFilter::Playlist {
            return;
        }

        let (playlist_id, title, fallback_cover_url) = {
            let Some(item) = self.search.results.get(self.search.focused_idx) else {
                return;
            };

            let Some(playlist_id) = item.playlist_id.clone() else {
                self.search.status_line = self
                    .lang_text(
                        "当前结果缺少歌单 ID，无法打开歌单页",
                        "The current result has no playlist ID",
                    )
                    .to_string();
                return;
            };

            (playlist_id, item.left_label.clone(), item.cover_url.clone())
        };

        self.search.status_line = format!(
            "{} {}",
            self.lang_text("正在加载歌单", "Loading playlist"),
            title
        );

        match self.load_playlist_detail(&playlist_id).await {
            Ok(()) => {
                self.playlist_section_return_snapshot = None;
                match (&self.playlist.cover.image, fallback_cover_url) {
                    (None, Some(url)) => self.playlist.cover.load(self.api.clone(), url),
                    _ => (),
                }
                self.playlist_return_page = Page::Search;
                self.page = Page::Playlist;
                self.search.status_line = format!(
                    "{} {}",
                    self.lang_text("已打开歌单", "Opened playlist"),
                    title
                );
            }
            Err(err) => {
                self.search.status_line = format!(
                    "{}: {}",
                    self.lang_text("打开歌单失败", "Failed to open playlist"),
                    err
                );
            }
        }
    }

    async fn activate_focused_search_result(&mut self) {
        match self.search.filter {
            SearchFilter::Single => self.play_focused_search_track().await,
            SearchFilter::SongId => self.play_focused_search_track().await,
            SearchFilter::Album => self.open_focused_search_album().await,
            SearchFilter::Author => self.open_focused_search_author().await,
            SearchFilter::Playlist => self.open_focused_search_playlist().await,
        }
    }

    pub fn is_now_playing_song(&self, song_id: Option<&str>) -> bool {
        match (self.now_playing.as_ref(), song_id) {
            (Some(now), Some(song_id)) => now.song_id == song_id,
            _ => false,
        }
    }

    pub fn is_now_playing_local_track(&self, song_id: &str, file_path: &str) -> bool {
        match &self.now_playing {
            Some(now) if now.song_id == song_id => {
                now.file_path.as_ref().map(|p| p.to_string_lossy().into_owned()) == Some(file_path.to_string())
            }
            _ => false,
        }
    }

    pub fn is_next_up_song(&self, song_id: Option<&str>) -> bool {
        match (self.queue_lock().next_up_song_id.as_deref(), song_id) {
            (Some(next), Some(song_id)) => next == song_id,
            _ => false,
        }
    }

    pub fn rebuild_local_copy_index(&mut self) {
        self.local_copy_index.clear();
        for track in &self.local_library.library.tracks {
            let key = local_copy_key(&track.title, &track.artist);
            self.local_copy_index
                .entry(key)
                .or_default()
                .push(LocalCopyEntry {
                    path: track.file_path.clone(),
                    duration_ms: track.duration_ms,
                    album: track.album.clone(),
                });
        }
        for entry in self.downloaded_songs.values() {
            let path = std::path::Path::new(&entry.path);
            if path.is_file() {
                let key = local_copy_key(&entry.title, &entry.artist);
                self.local_copy_index
                    .entry(key)
                    .or_default()
                    .push(LocalCopyEntry {
                        path: std::path::PathBuf::from(&entry.path),
                        duration_ms: entry.duration_ms,
                        album: entry.album.clone(),
                    });
            }
        }
    }

    fn refresh_local_copy_after_metadata_save(&mut self, path: &std::path::Path) {
        if let Some((title, artist, album, duration_ms, bitrate_kbps, sample_rate, bit_depth, musicbrainz_track_id)) =
            crate::local_library::read_lightweight_metadata(path)
        {
            for track in self.local_library.library.tracks.iter_mut() {
                if track.file_path == path {
                    track.title = title.clone();
                    track.artist = artist.clone();
                    track.album = album.clone();
                    track.duration_ms = duration_ms;
                    track.bitrate_kbps = bitrate_kbps;
                    track.sample_rate = sample_rate;
                    track.bit_depth = bit_depth;
                    if musicbrainz_track_id.is_some() {
                        track.musicbrainz_track_id = musicbrainz_track_id.clone();
                        track.song_id = musicbrainz_track_id.clone().unwrap_or_else(|| track.song_id.clone());
                    }
                }
            }
            let mut changed = false;
            for entry in self.downloaded_songs.values_mut() {
                if std::path::Path::new(&entry.path) == path {
                    entry.title = title.clone();
                    entry.artist = artist.clone();
                    entry.album = album.clone();
                    entry.duration_ms = duration_ms;
                    changed = true;
                }
            }
            if changed {
                self.save_downloaded_songs();
            }
            self.local_library
                .library
                .update_cache_entry(path, &title, &artist, &album, duration_ms);
        }
        self.rebuild_local_copy_index();
    }

    pub fn local_copy_paths(
        &self,
        title: &str,
        artist: &str,
        duration_ms: Option<i64>,
        album: &str,
    ) -> Vec<PathBuf> {
        self.local_copy_index
            .get(&local_copy_key(title, artist))
            .into_iter()
            .flatten()
            .filter(|e| local_copy_entry_matches(e, duration_ms, album))
            .map(|e| e.path.clone())
            .collect()
    }

    pub fn has_local_copy(&self, title: &str, artist: &str, duration_ms: Option<i64>, album: &str) -> bool {
        self.local_copy_index
            .get(&local_copy_key(title, artist))
            .is_some_and(|v| v.iter().any(|e| local_copy_entry_matches(e, duration_ms, album)))
            || self.has_downloaded_copy(title, artist, duration_ms, album)
    }

    /// Resolve a local library track to its online Netease song_id embedded in
    /// the file's metadata (same matching as I / Alt+I).
    /// Returns `None` when the file carries no song id.
    /// Reads the id directly from the file metadata each call so it never goes
    /// stale vs. the in-memory `online_song_id` cache.
    pub fn local_track_matched_song_id(&self, track: &crate::local_library::LocalTrack) -> Option<String> {
        if track.song_id.is_empty() || track.song_id.starts_with("local_") {
            return None;
        }
        Some(track.song_id.clone())
    }

    /// Per-track (liked, cloud, downloaded) flags aligned with a playlist track
    /// slice, used by the flag-based list sort modes.
    fn playlist_sort_flags(&self, tracks: &[PlaylistTrack]) -> Vec<(bool, bool, bool)> {
        tracks
            .iter()
            .map(|t| {
                if t.kind != PlaylistTrackKind::Song {
                    return (false, false, false);
                }
                let liked = t
                    .id
                    .as_deref()
                    .is_some_and(|id| self.liked_song_ids.contains(id));
                let cloud = t
                    .id
                    .as_deref()
                    .is_some_and(|id| self.cloud_song_ids.contains(id));
                let downloaded = self.has_local_copy(&t.title, &t.artist, Some(t.duration_ms), &t.album);
                (liked, cloud, downloaded)
            })
            .collect()
    }

    /// Per-track (liked, cloud, downloaded) flags aligned with
    /// `local_library.library.tracks`, used by the flag-based local list sorts.
    fn local_sort_flags(&self) -> Vec<(bool, bool, bool)> {
        self.local_library
            .library
            .tracks
            .iter()
            .map(|t| {
                let matched = self.local_track_matched_song_id(t);
                let liked = matched
                    .as_deref()
                    .is_some_and(|id| self.liked_song_ids.contains(id));
                let cloud = matched
                    .as_deref()
                    .is_some_and(|id| self.cloud_song_ids.contains(id));
                (liked, cloud, true)
            })
            .collect()
    }

    /// Start the background local library matcher for tracks not yet attempted.
    /// Only runs while the local library page is open; caller decides when to
    /// refresh (scan / page entry).
    fn start_local_track_match(&mut self) {
        if self.local_match_loading {
            return;
        }
        let jobs: Vec<(String, String, String, i64, String, String)> = self
            .local_library
            .library
            .tracks
            .iter()
            .filter(|t| {
                t.song_id.starts_with("local_") && !self.local_match_started.contains(&t.song_id)
            })
            .map(|t| {
                (
                    t.song_id.clone(),
                    t.title.clone(),
                    t.artist.clone(),
                    t.duration_ms,
                    t.album.clone(),
                    t.song_id.clone(),
                )
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        for (key, _, _, _, _, _) in &jobs {
            self.local_match_started.insert(key.clone());
        }
        let (res_tx, res_rx) = mpsc::channel::<LocalMatchResult>();
        self.local_match_rx = Some(res_rx);
        self.local_match_loading = true;
        self.local_match_manual = false;
        let worker = loop_local_track_match(self.api.clone(), jobs, res_tx, LOCAL_MATCH_INTERVAL_MS);
        tokio::spawn(worker);
    }

    /// Manually re-match every local track against the online library,
    /// ignoring the persisted match cache. Throttled more conservatively than
    /// the automatic matcher to avoid hammering the API on large libraries.
    /// Shows an `x/m` progress toast while running.
    fn manual_start_local_track_match(&mut self) {
        let total = self.local_library.library.tracks.len();
        if total == 0 {
            self.set_toast(self.lang_text("本地列表为空，无曲目可匹配", "No local tracks to match"));
            return;
        }
        if self.local_match_loading {
            self.set_toast(format!(
                "{} {}/{}",
                self.lang_text("正在匹配", "Matching"),
                self.local_match_done,
                self.local_match_total
            ));
            return;
        }
        let jobs: Vec<(String, String, String, i64, String, String)> = self
            .local_library
            .library
            .tracks
            .iter()
            .map(|t| {
                (
                    t.song_id.clone(),
                    t.title.clone(),
                    t.artist.clone(),
                    t.duration_ms,
                    t.album.clone(),
                    t.song_id.clone(),
                )
            })
            .collect();
        self.local_match_started.clear();
        for (key, _, _, _, _, _) in &jobs {
            self.local_match_started.insert(key.clone());
        }
        self.local_match_total = total;
        self.local_match_done = 0;
        let (res_tx, res_rx) = mpsc::channel::<LocalMatchResult>();
        self.local_match_rx = Some(res_rx);
        self.local_match_loading = true;
        self.local_match_manual = true;
        let worker = loop_local_track_match(self.api.clone(), jobs, res_tx, MANUAL_LOCAL_MATCH_INTERVAL_MS);
        tokio::spawn(worker);
        self.set_toast(format!(
            "{} {}/{}",
            self.lang_text("正在匹配", "Matching"),
            0,
            total
        ));
    }

    /// 检查后台本地库扫描是否完成，完成则更新 tracks / counts / index
    fn tick_local_scan(&mut self) {
        let Some(rx) = self.local_scan_rx.as_mut() else {
            return;
        };
        match rx.try_recv() {
            Ok(tracks) => {
                self.local_scan_rx = None;
                self.local_library.library.tracks = tracks;
                // 重算每目录歌曲数
                self.home_sidebar.local_dir_counts.clear();
                for dir in &self.home_sidebar.local_dirs {
                    let p = std::path::Path::new(dir);
                    if p.is_dir() {
                        let count = self
                            .local_library
                            .library
                            .tracks
                            .iter()
                            .filter(|t| t.file_path.starts_with(p))
                            .count();
                        self.home_sidebar.local_dir_counts.insert(dir.clone(), count);
                    }
                }
                // 重建 visible / copy index
                let flags = self.local_sort_flags();
                self.local_library.rebuild_visible(&flags);
                self.rebuild_local_copy_index();
                eprintln!(
                    "[START-DEBUG] local scan complete: {} tracks",
                    self.local_library.library.tracks.len()
                );
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                self.local_scan_rx = None;
                eprintln!("[START-DEBUG] local scan failed");
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {}
        }
    }

    fn tick_local_track_match(&mut self) {
        let Some(mut rx) = self.local_match_rx.take() else {
            return;
        };
        loop {
            match rx.try_recv() {
                Ok(result) => {
                    if self.local_match_manual {
                        self.local_match_done = self.local_match_done.saturating_add(1);
                        self.set_toast(format!(
                            "{} {}/{}",
                            self.lang_text("正在匹配", "Matching"),
                            self.local_match_done,
                            self.local_match_total
                        ));
                    }
                    if result.failed {
                        // API busy/errored: don't cache a bogus "no match"; allow
                        // the track to be retried on the next library page entry.
                        self.local_match_started.remove(&result.key);
                        continue;
                    }
                    if let Some(sid) = result.song_id {
                        if let Some(track) = self
                            .local_library
                            .library
                            .tracks
                            .iter_mut()
                            .find(|t| t.song_id == result.key)
                        {
                            if track.song_id.starts_with("local_") {
                                let path = track.file_path.clone();
                                let _ = crate::data::metadata::write_song_id(&path, &sid);
                                track.song_id = sid.clone();
                                track.musicbrainz_track_id = Some(sid);
                            }
                        }
                    }
                }
                Err(TryRecvError::Empty) => {
                    self.local_match_rx = Some(rx);
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    self.local_match_loading = false;
                    if self.local_match_manual {
                        self.local_match_manual = false;
                        self.set_toast(format!(
                            "{} {}/{}",
                            self.lang_text("匹配完成", "Match complete"),
                            self.local_match_done,
                            self.local_match_total
                        ));
                    }
                    return;
                }
            }
        }
    }

    fn downloaded_songs_path(&self) -> std::path::PathBuf {
        let root = resolve_cache_root(&self.config);
        match &self.current_user_id {
            Some(uid) => root.join("users").join(uid).join("downloaded_songs.json"),
            None => root.join("downloaded_songs.json"),
        }
    }

    fn load_downloaded_songs(&mut self) {
        self.downloaded_songs.clear();
        let path = self.downloaded_songs_path();
        let Ok(data) = std::fs::read(&path) else {
            return;
        };
        let Ok(entries) = serde_json::from_str::<Vec<DownloadedSongEntry>>(&String::from_utf8_lossy(&data)) else {
            return;
        };
        for entry in entries {
            if std::path::Path::new(&entry.path).is_file() {
                self.downloaded_songs.insert(entry.song_id.clone(), entry);
            }
        }
    }

    fn save_downloaded_songs(&self) {
        let entries: Vec<&DownloadedSongEntry> = self.downloaded_songs.values().collect();
        match serde_json::to_string(&entries) {
            Ok(data) => {
                let _ = std::fs::write(self.downloaded_songs_path(), data);
            }
            Err(err) => eprintln!("[CNMPlayer] failed to serialize downloaded songs: {err}"),
        }
    }

    /// 若 `users/{uid}/` 下不存在某用户级缓存文件，但全局旧路径存在，则一次性迁移到用户目录。
    fn migrate_legacy_cache_file(&self, root: &std::path::Path, uid: &str, name: &str) {
        let user_file = root.join("users").join(uid).join(name);
        let legacy_file = root.join(name);
        if user_file.exists() {
            return;
        }
        if legacy_file.exists() {
            let _ = std::fs::copy(&legacy_file, &user_file);
        }
    }

    /// 激活某个用户，加载其按用户隔离的缓存（本地匹配/下载记录/主页固定块/富歌词覆盖）。
    fn activate_user_caches(&mut self, uid: &str) {
        if self.current_user_id.as_deref() == Some(uid) {
            return;
        }
        // 切换前先把上一个用户的脏数据落盘，避免丢失或串到新用户。
        if self.current_user_id.is_some() {
            self.deactivate_user_caches();
        }
        let root = resolve_cache_root(&self.config);
        let user_dir = root.join("users").join(uid);
        let _ = std::fs::create_dir_all(&user_dir);

        // 升级迁移：旧全局缓存首次进入某用户目录时复制过去。
        self.migrate_legacy_cache_file(&root, uid, "downloaded_songs.json");

        self.current_user_id = Some(uid.to_string());

        self.downloaded_songs.clear();
        self.load_downloaded_songs();

        // home_pinned 为全局共享（存于 config.toml，单一数据源），不再按用户隔离。
        let overrides_dir = user_dir.join("rich_lyrics_overrides");
        let _ = std::fs::create_dir_all(&overrides_dir);
        self.rich_lyrics_overrides_dir = Some(overrides_dir);
        self.refresh_rich_lyrics_overrides();
    }

    /// 退出当前用户：把其内存中的用户级缓存落盘，再复位为空（应用级设置保持共享）。
    fn deactivate_user_caches(&mut self) {
        let Some(_uid) = self.current_user_id.clone() else {
            return;
        };
        let root = resolve_cache_root(&self.config);

        self.save_downloaded_songs();

        self.current_user_id = None;
        self.downloaded_songs.clear();
        self.rich_lyrics_overrides.clear();
        self.rich_lyrics_overrides_dir = Some(root.join("tmplayer_matched_overrides"));
    }

    pub fn has_downloaded_copy(&self, title: &str, artist: &str, duration_ms: Option<i64>, album: &str) -> bool {
        let key = local_copy_key(title, artist);
        self.downloaded_songs.values().any(|e| {
            local_copy_key(&e.title, &e.artist) == key
                && std::path::Path::new(&e.path).is_file()
                && local_copy_entry_matches(
                    &LocalCopyEntry {
                        path: std::path::PathBuf::from(&e.path),
                        duration_ms: e.duration_ms,
                        album: e.album.clone(),
                    },
                    duration_ms,
                    album,
                )
        })
    }

/// Free function version of `App::match_local_track_online` — searches Netease for a local
/// track using 3 query strategies and scores candidates. Returns `(online_id, cover_url,
/// title, artist, album)` for the best match with score >= 40.
async fn match_local_track_online_free(
    api: &mut ApiState,
    title: &str,
    artist: &str,
    album: &str,
    duration_ms: i64,
) -> Option<(String, Option<String>, String, String, String)> {
    match Self::match_local_track_online_free_checked(api, title, artist, album, duration_ms).await {
        LocalMatchOutcome::Matched(m) => m,
        LocalMatchOutcome::ApiFailed => None,
    }
}

/// Status-aware variant of `match_local_track_online_free` for the background
/// library matcher so transient API failures can be retried instead of cached
/// as "no match".
async fn match_local_track_online_free_checked(
    api: &mut ApiState,
    title: &str,
    artist: &str,
    album: &str,
    duration_ms: i64,
) -> LocalMatchOutcome {
    fn tokens(s: &str) -> Vec<String> {
        normalize_match_key(s)
            .split_whitespace()
            .filter(|t| t.len() > 1)
            .map(|t| t.to_string())
            .collect()
    }

    fn jaccard(a: &[String], b: &[String]) -> f64 {
        if a.is_empty() && b.is_empty() { return 1.0; }
        let a_set: HashSet<&str> = a.iter().map(|s| s.as_str()).collect();
        let b_set: HashSet<&str> = b.iter().map(|s| s.as_str()).collect();
        let intersection = a_set.intersection(&b_set).count();
        let union = a_set.union(&b_set).count();
        if union == 0 { 0.0 } else { intersection as f64 / union as f64 }
    }

    fn score_result(
        title: &str,
        artist: &str,
        album: &str,
        duration_ms: i64,
        name: &str,
        artists: &[String],
        dur: i64,
        result_album: &str,
    ) -> f64 {
        let title_tokens = tokens(title);
        let result_tokens = tokens(name);
        let title_score = jaccard(&title_tokens, &result_tokens) * 40.0;

        let local_artist = normalize_match_key(artist);
        let artist_score = if artists.iter().any(|a| {
            let na = normalize_match_key(a);
            na.contains(&local_artist) || local_artist.contains(&na)
        }) {
            40.0
        } else {
            let local_tokens = tokens(artist);
            let best = artists.iter().map(|a| jaccard(&local_tokens, &tokens(a))).fold(0.0_f64, f64::max);
            best * 40.0
        };

        let diff_ms = (duration_ms - dur).abs();
        let duration_score = if diff_ms <= 3000 {
            20.0
        } else if diff_ms <= 15000 {
            20.0 * (1.0 - (diff_ms - 3000) as f64 / 12000.0)
        } else {
            0.0
        };

        // Album bonus (+15): only when both sides have known albums that are
        // normalized-equal; unknown on either side stays neutral.
        let album_score = if !result_album.is_empty()
            && !local_copy_album_unknown(result_album)
            && !local_copy_album_unknown(album)
            && normalize_match_key(result_album) == normalize_match_key(album)
        {
            15.0
        } else {
            0.0
        };

        title_score + artist_score + duration_score + album_score
    }

    let queries = vec![
        format!("{} {}", title, artist),
        title.to_string(),
        format!("{} {}", artist, title),
    ];

    let mut best: Option<(f64, i64, String, Option<String>, String, String)> = None;
    let mut healthy = false;

    for query in &queries {
        if let Ok(resp) = api.search(query, 1, 10, 0).await {
            if response_code(&resp) == 200 {
                healthy = true;
                if let Some(songs) = resp.body.get("result").and_then(|r| r.get("songs")).and_then(|v| v.as_array()) {
                    for song in songs {
                        // cloudsearch (/api/cloudsearch/pc) uses `ar`/`dt`/`al`,
                        // legacy /api/search/get used `artists`/`duration`/`album`.
                        let Some(sid) = song.get("id").and_then(|v| v.as_i64()) else {
                            continue;
                        };
                        let Some(name) = song.get("name").and_then(|v| v.as_str()) else {
                            continue;
                        };
                        let name = name.to_string();
                        let artists: Vec<String> = song
                            .get("ar")
                            .and_then(|v| v.as_array())
                            .or_else(|| song.get("artists").and_then(|v| v.as_array()))
                            .map(|arr| arr.iter().filter_map(|a| a.get("name").and_then(|n| n.as_str()).map(|s| s.to_string())).collect())
                            .unwrap_or_default();
                        let dur = song
                            .get("dt")
                            .and_then(|v| v.as_i64())
                            .or_else(|| song.get("duration").and_then(|v| v.as_i64()))
                            .unwrap_or(0);
                        let cover = song
                            .pointer("/al/picUrl")
                            .or_else(|| song.pointer("/album/picUrl"))
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string());
                        let result_album = song
                            .pointer("/al/name")
                            .or_else(|| song.pointer("/album/name"))
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string());

                        let score = score_result(
                            title,
                            artist,
                            album,
                            duration_ms,
                            &name,
                            &artists,
                            dur,
                            result_album.as_deref().unwrap_or(""),
                        );
                        let artist_str = artists.join(" / ");
                        let album_str = result_album.unwrap_or_default();

                        if score >= best.as_ref().map_or(-1.0, |b| b.0) {
                            best = Some((score, sid, name, cover, artist_str, album_str));
                        }
                    }
                }
            }
        }
        // If we already have a good match from this query, stop searching
        if best.as_ref().map_or(false, |b| b.0 >= 60.0) {
            break;
        }
    }

    if !healthy {
        return LocalMatchOutcome::ApiFailed;
    }

    LocalMatchOutcome::Matched(best.filter(|b| b.0 >= 40.0).map(|(_, sid, name, cover, artist, album)| {
        (sid.to_string(), cover, name, artist, album)
    }))
}

/// Match a local track directly by its embedded online song ID (custom tag
/// `song_id`). Invalid / failed lookups are reported as a clean "no match"
/// rather than an API failure, since the ID is authoritative for the track.
async fn match_local_track_online_by_id(
    api: &mut ApiState,
    song_id: &str,
) -> LocalMatchOutcome {
    if song_id.is_empty() {
        return LocalMatchOutcome::Matched(None);
    }
    let resp = match api.song_detail(song_id).await {
        Ok(r) => r,
        Err(_) => return LocalMatchOutcome::Matched(None),
    };
    if response_code(&resp) != 200 {
        return LocalMatchOutcome::Matched(None);
    }
    let Some(name) = resp.body.pointer("/songs/0/name").and_then(|v| v.as_str()) else {
        return LocalMatchOutcome::Matched(None);
    };
    let artist = resp
        .body
        .pointer("/songs/0/artists")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(|n| n.as_str()).map(str::to_string))
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .unwrap_or_default();
    let album = resp
        .body
        .pointer("/songs/0/album/name")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_default();
    let cover = resp
        .body
        .pointer("/songs/0/al/picUrl")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .or_else(|| {
            resp.body
                .pointer("/songs/0/album/picUrl")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        });
    LocalMatchOutcome::Matched(Some((song_id.to_string(), cover, name.to_string(), artist, album)))
}


    /// Try to match a local track to an online song by searching with multiple query strategies
    /// and scoring results. Returns (online_id, cover_url, title, artist, album) if a good match
    /// is found.
    pub(crate) async fn match_local_track_online(&mut self, track: &PlaybackTrack) -> Option<(String, Option<String>, String, String, String)> {
        // 1. song_id that is NOT a path-hash is the authoritative online ID.
        if !track.song_id.starts_with("local_") {
            return match Self::match_local_track_online_by_id(&mut self.api, &track.song_id).await {
                LocalMatchOutcome::Matched(Some(m)) => Some(m),
                _ => None,
            };
        }
        // 2. No embedded id: search, then persist the matched id back to the file.
        let matched = Self::match_local_track_online_free(
            &mut self.api,
            &track.title,
            &track.artist,
            &track.album,
            track.duration_ms,
        )
        .await;
        if let Some((sid, _, _, _, _)) = &matched {
            if let Some(t) = self
                .local_library
                .library
                .tracks
                .iter_mut()
                .find(|t| t.song_id == track.song_id)
            {
                if t.song_id.starts_with("local_") {
                    let path = t.file_path.clone();
                    let _ = crate::data::metadata::write_song_id(&path, sid);
                    t.song_id = sid.clone();
                    t.musicbrainz_track_id = Some(sid.clone());
                }
            }
        }
        matched
    }

    fn cloud_file_info(&self, song_id: &str) -> Option<(String, u64)> {
        self.home_sidebar
            .cloud_items
            .iter()
            .find(|item| item.song_id == song_id)
            .and_then(|item| {
                let name = item.file_name.clone()?;
                let size = item.file_size?;
                Some((name, size))
            })
    }

    async fn open_track_detail(&mut self, track: PlaybackTrack) {
        let (song_id, is_online, cover_url, mut track) = if !track.is_local {
            (track.song_id.clone(), true, track.cover_url.clone(), track)
        } else {
            match self.match_local_track_online(&track).await {
                Some((sid, url, online_title, online_artist, online_album)) => {
                    let merged = PlaybackTrack {
                        song_id: sid.clone(),
                        title: if online_title.is_empty() { track.title } else { online_title },
                        artist: if online_artist.is_empty() { track.artist } else { online_artist },
                        album: if online_album.is_empty() { track.album } else { online_album },
                        cover_url: url.or(track.cover_url.clone()),
                        ..track
                    };
                    (sid, true, merged.cover_url.clone(), merged)
                }
                None => (track.song_id.clone(), false, track.cover_url.clone(), track),
            }
        };
        if is_online && track.file_name.is_none() && self.cloud_song_ids.contains(&song_id) {
            if let Some((name, size)) = self.cloud_file_info(&song_id) {
                track.file_name = Some(name);
                track.file_size = Some(size);
            }
        }
        let mut cover = CoverFetchState::default();
        if let Some(bytes) = &track.cover {
            if !bytes.is_empty() {
                cover.load_bytes(bytes.clone());
            }
        }
        if cover.image.is_none() && is_online {
            let detail_url = if let Some(ref url) = cover_url {
                Some(url.clone())
            } else {
                None
            };
            if let Some(url) = detail_url {
                cover.load(self.api.clone(), url);
            } else if let Ok(detail) = self.api.song_detail(&song_id).await {
                if let Some(url) = detail.body.pointer("/songs/0/al/picUrl").and_then(|v| v.as_str()) {
                    cover.load(self.api.clone(), url.to_string());
                }
            }
        }
        let mut view = crate::track_detail::TrackDetailView::new(track);
        view.loading = is_online;
        self.track_detail = Some(TrackDetailState {
            view,
            cover,
            delete_confirm: false,
        });

        if is_online {
            self.load_track_comments_page(&song_id, 0).await;
            if let Some(ref mut detail) = self.track_detail {
                detail.view.loading = false;
            }
            let mut api = self.api.clone();
            let sid = song_id.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            self.detail_info_rx = Some(rx);
            tokio::spawn(async move {
                if let Ok(resp) = api.comment_music(&sid, 1, 0).await {
                    if response_code(&resp) == 200 {
                        let total = resp.body.get("total").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                        let _ = tx.send(DetailInfoUpdate::CommentTotal(total));
                    }
                }
                if let Ok(resp) = api.song_red_count(&sid).await {
                    if response_code(&resp) == 200 {
                        let raw = resp.body.pointer("/data/count").and_then(|v| v.as_u64())
                            .or_else(|| resp.body.get("redCount").and_then(|v| v.as_u64()));
                        let _ = tx.send(DetailInfoUpdate::RedCount(raw.map(|v| v as i64)));
                    }
                }
            });
        }
    }

    async fn load_track_comments_page(&mut self, song_id: &str, offset: usize) {
        if let Some(ref mut detail) = self.track_detail {
            detail.view.loading = true;
        }
        let mut loaded = false;
        if let Ok(resp) = self.api.comment_hot(song_id, 100, offset).await {
            if response_code(&resp) == 200 {
                if let Some(total) = resp.body.get("total").and_then(|v| v.as_u64()) {
                    if let Some(ref mut detail) = self.track_detail {
                        detail.view.hot_comments_count = total as usize;
                    }
                }
                if let Some(arr) = resp.body.get("hotComments").and_then(|v| v.as_array()) {
                    let comments: Vec<CommentItem> = arr.iter().filter_map(parse_comment_item).collect();
                    if let Some(ref mut detail) = self.track_detail {
                        detail.view.comments = comments;
                        detail.view.comment_offset = offset;
                        detail.view.focused_comment = 0;
                        detail.view.scroll_offset = 0;
                        detail.view.comments_all_loaded = false;
                        detail.view.all_comments.clear();
                        loaded = true;
                    }
                }
            }
        }
        if !loaded {
            if let Ok(resp) = self.api.comment_music(song_id, 100, offset).await {
                if response_code(&resp) == 200 {
                    if let Some(arr) = resp.body.get("comments").and_then(|v| v.as_array()) {
                        if let Some(ref mut detail) = self.track_detail {
                            detail.view.comments = arr.iter().filter_map(parse_comment_item).collect();
                            detail.view.comment_offset = offset;
                            detail.view.focused_comment = 0;
                            detail.view.scroll_offset = 0;
                            detail.view.comments_all_loaded = false;
                            detail.view.all_comments.clear();
                        }
                    }
                }
            }
        }
        if let Some(ref mut detail) = self.track_detail {
            detail.view.loading = false;
        }
    }

    async fn set_track_comments_page(&mut self, offset: usize) {
        if let Some(ref mut detail) = self.track_detail {
            if detail.view.comments_all_loaded {
                let all = &detail.view.all_comments;
                detail.view.comments = all.get(offset..offset.saturating_add(100)).unwrap_or(&[]).to_vec();
                detail.view.comment_offset = offset;
                detail.view.focused_comment = 0;
                detail.view.scroll_offset = 0;
            } else {
                let sid = detail.view.track.song_id.clone();
                self.load_track_comments_page(&sid, offset).await;
            }
        }
    }

    async fn ensure_track_detail_lyrics(&mut self) {
        let (song_id, need_fetch) = {
            let d = match self.track_detail.as_ref() {
                Some(d) => d,
                None => return,
            };
            let song_id = d.view.track.song_id.clone();
            let need_fetch = !d.view.lyrics_loaded && !d.view.lyrics_loading;
            (song_id, need_fetch)
        };
        if !need_fetch || song_id.is_empty() {
            return;
        }
        if let Some(ref mut d) = self.track_detail {
            d.view.lyrics_loading = true;
        }
        let resp = self.api.lyric(&song_id).await;
        let lyrics = match resp {
            Ok(resp) if response_code(&resp) == 200 => {
                let raw = resp.body.pointer("/lrc/lyric").and_then(|v| v.as_str()).unwrap_or("");
                let trans = resp.body.pointer("/tlyric/lyric").and_then(|v| v.as_str());
                let roma = resp.body.pointer("/romalrc/lyric").and_then(|v| v.as_str());
                parse_lrc(raw)
                    .or_else(|| parse_plain_lyrics(raw))
                    .map(|lines| merge_lyric_subtitles(lines, trans, roma))
                    .unwrap_or_default()
            }
            _ => Vec::new(),
        };
        if let Some(ref mut d) = self.track_detail {
            d.view.lyrics = lyrics;
            d.view.lyrics_loaded = true;
            d.view.lyrics_loading = false;
        }
    }

    fn open_settings(&mut self) {
        self.settings_selected = 0;
        self.settings_keybind_rebinding = None;
        self.overlay = Some(Overlay::Settings);
    }

    fn open_keybind_settings(&mut self) {
        self.settings_keybind_selected = 0;
        self.settings_keybind_rebinding = None;
        self.overlay = Some(Overlay::SettingsKeybinds);
    }

    async fn handle_search_box_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('s') | KeyCode::Char('S'))
        {
            self.close_overlay();
            return;
        }

        match key.code {
            KeyCode::Esc => {
                let was_settings_box = self.search_box_proxy_mode || self.search_box_download_path_mode;
                self.search_box_proxy_mode = false;
                self.search_box_download_path_mode = false;
                if was_settings_box {
                    self.overlay = Some(Overlay::SettingsDownloadNetwork);
                    self.search_box_anim_height = 0;
                } else {
                    self.close_overlay();
                }
            }
            KeyCode::Enter => {
                if self.search_box_proxy_mode {
                    let old_addr = self.config.proxy_address.clone();
                    let addr = self.search_box_input.trim().to_string();
                    self.config.proxy_address = addr;
                    let _ = self.config.save();
                    let _ = self.rebuild_http_client();
                    if self.config.proxy_enabled {
                        match self.test_proxy_available().await {
                            Ok(()) => {
                                self.set_toast(self.lang_text(
                                    "代理可用",
                                    "Proxy available",
                                ));
                            }
                            Err(e) => {
                                self.config.proxy_address = old_addr;
                                let _ = self.config.save();
                                let _ = self.rebuild_http_client();
                                self.set_toast(format!(
                                    "{}: {}",
                                    self.lang_text("代理不可用", "Proxy unavailable"),
                                    e
                                ));
                            }
                        }
                    }
                    self.search_box_proxy_mode = false;
                    self.search_box_anim_height = 0;
                    self.overlay = Some(Overlay::SettingsDownloadNetwork);
                } else if self.search_box_download_path_mode {
                    let path = self.search_box_input.trim().to_string();
                    self.config.download_path = path;
                    let _ = self.config.save();
                    self.search_box_download_path_mode = false;
                    self.search_box_anim_height = 0;
                    self.overlay = Some(Overlay::SettingsDownloadNetwork);
                } else {
                    self.execute_search_from_box().await;
                }
            }
            KeyCode::Backspace => {
                if self.search_box_cursor > 0 {
                    self.search_box_cursor =
                        remove_char_before(&mut self.search_box_input, self.search_box_cursor);
                }
            }
            KeyCode::Delete => {
                remove_char_at(&mut self.search_box_input, self.search_box_cursor);
            }
            KeyCode::Left => {
                if self.search_box_cursor > 0 {
                    self.search_box_cursor -= 1;
                }
            }
            KeyCode::Right => {
                let len = char_count(&self.search_box_input);
                if self.search_box_cursor < len {
                    self.search_box_cursor += 1;
                }
            }
            KeyCode::Home => {
                self.search_box_cursor = 0;
            }
            KeyCode::End => {
                self.search_box_cursor = char_count(&self.search_box_input);
            }
            KeyCode::Char(ch) => {
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
                    if char_count(&self.search_box_input) < MAX_INPUT_LEN {
                        insert_char_at(&mut self.search_box_input, self.search_box_cursor, ch);
                        self.search_box_cursor += 1;
                    }
                }
            }
            _ => {}
        }

        self.search_box_cursor = self
            .search_box_cursor
            .min(char_count(&self.search_box_input));
    }

    fn handle_search_box_click(&mut self, col: u16, row: u16) {
        let Ok((term_w, term_h)) = crossterm::terminal::size() else {
            return;
        };
        if term_w < 20 || term_h < 2 {
            return;
        }

        let visible_h = self
            .search_box_anim_height
            .min(crate::ui::search_box::TARGET_HEIGHT)
            .min(term_h);
        if visible_h < crate::ui::search_box::TARGET_HEIGHT {
            return;
        }

        let width = (term_w / 2).max(24).min(term_w.saturating_sub(2));
        let area_x = term_w.saturating_sub(width) / 2;
        let area_y = 0_u16;
        let area = HitRect {
            x: area_x,
            y: area_y,
            width,
            height: visible_h,
        };

        if !area.contains(col, row) {
            return;
        }

        let inner_x = area.x.saturating_add(1);
        let inner_y = area.y.saturating_add(1);
        let inner_w = area.width.saturating_sub(2);
        if inner_w == 0 || row != inner_y {
            return;
        }

        if col <= inner_x {
            self.search_box_cursor = 0;
            return;
        }

        let max_col = inner_x.saturating_add(inner_w).saturating_sub(1);
        if col >= max_col {
            self.search_box_cursor = char_count(&self.search_box_input);
            return;
        }

        let rel = col.saturating_sub(inner_x);
        self.search_box_cursor = char_index_for_display_column(&self.search_box_input, rel);
    }

    async fn handle_settings_root_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.close_overlay(),
            KeyCode::Char('t') | KeyCode::Char('T') => {
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
                    self.close_overlay();
                }
            }
            KeyCode::Up | KeyCode::BackTab => {
                if self.settings_selected == 0 {
                    self.settings_selected = SETTINGS_ROOT_ITEMS - 1;
                } else {
                    self.settings_selected -= 1;
                }
            }
            KeyCode::Down | KeyCode::Tab => {
                self.settings_selected = (self.settings_selected + 1) % SETTINGS_ROOT_ITEMS;
            }
            KeyCode::Enter => match self.settings_selected {
                0 => {
                    self.settings_general_selected = 0;
                    self.overlay = Some(Overlay::SettingsGeneral);
                }
                1 => {
                    self.settings_home_selected = 0;
                    self.overlay = Some(Overlay::SettingsHome);
                }
                2 => {
                    self.settings_dlnet_selected = 0;
                    self.overlay = Some(Overlay::SettingsDownloadNetwork);
                }
                3 => {
                    self.settings_playback_selected = 0;
                    self.overlay = Some(Overlay::SettingsPlayback);
                }
                4 => {
                    self.open_keybind_settings();
                }
                5 => {
                    self.settings_advanced_selected = 0;
                    self.overlay = Some(Overlay::SettingsAdvanced);
                }
                6 => {
                    self.settings_accounts = crate::data::session::list_accounts();
                    self.settings_account_selected = 0;
                    self.settings_account_menu_selected = 0;
                    self.overlay = Some(Overlay::SettingsAccount);
                }
                7 => {
                    self.overlay = Some(Overlay::SettingsAbout);
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn handle_settings_general_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.overlay = Some(Overlay::Settings),
            KeyCode::Char('t') | KeyCode::Char('T') => {
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
                    self.close_overlay();
                }
            }
            KeyCode::Left => self.apply_settings_general_delta(-1),
            KeyCode::Right | KeyCode::Enter => self.apply_settings_general_delta(1),
            KeyCode::Up | KeyCode::BackTab => {
                if self.settings_general_selected == 0 {
                    self.settings_general_selected = SETTINGS_GENERAL_ITEMS - 1;
                } else {
                    self.settings_general_selected -= 1;
                }
            }
            KeyCode::Down | KeyCode::Tab => {
                self.settings_general_selected =
                    (self.settings_general_selected + 1) % SETTINGS_GENERAL_ITEMS;
            }
            _ => {}
        }
    }

    async fn handle_settings_home_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.overlay = Some(Overlay::Settings),
            KeyCode::Char('t') | KeyCode::Char('T') => {
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
                    self.close_overlay();
                }
            }
            KeyCode::Left => self.apply_settings_home_delta(-1).await,
            KeyCode::Right | KeyCode::Enter => self.apply_settings_home_delta(1).await,
            KeyCode::Up | KeyCode::BackTab => {
                if self.settings_home_selected == 0 {
                    self.settings_home_selected = SETTINGS_HOME_ITEMS - 1;
                } else {
                    self.settings_home_selected -= 1;
                }
            }
            KeyCode::Down | KeyCode::Tab => {
                self.settings_home_selected =
                    (self.settings_home_selected + 1) % SETTINGS_HOME_ITEMS;
            }
            _ => {}
        }
    }

    async fn handle_settings_dlnet_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.overlay = Some(Overlay::Settings),
            KeyCode::Char('t') | KeyCode::Char('T') => {
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
                    self.close_overlay();
                }
            }
            KeyCode::Left => self.apply_settings_dlnet_delta(-1).await,
            KeyCode::Right | KeyCode::Enter => self.apply_settings_dlnet_delta(1).await,
            KeyCode::Up | KeyCode::BackTab => {
                if self.settings_dlnet_selected == 0 {
                    self.settings_dlnet_selected = SETTINGS_DLNET_ITEMS - 1;
                } else {
                    self.settings_dlnet_selected -= 1;
                }
            }
            KeyCode::Down | KeyCode::Tab => {
                self.settings_dlnet_selected =
                    (self.settings_dlnet_selected + 1) % SETTINGS_DLNET_ITEMS;
            }
            _ => {}
        }
    }


    fn handle_settings_playback_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.overlay = Some(Overlay::Settings),
            KeyCode::Char('t') | KeyCode::Char('T') => {
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
                    self.close_overlay();
                }
            }
            KeyCode::Left => {
                self.apply_settings_playback_delta(-1);
            }
            KeyCode::Right | KeyCode::Enter => {
                self.apply_settings_playback_delta(1);
            }
            KeyCode::Up | KeyCode::BackTab => {
                if self.settings_playback_selected == 0 {
                    self.settings_playback_selected = SETTINGS_PLAYBACK_ITEMS - 1;
                } else {
                    self.settings_playback_selected -= 1;
                }
            }
            KeyCode::Down | KeyCode::Tab => {
                self.settings_playback_selected =
                    (self.settings_playback_selected + 1) % SETTINGS_PLAYBACK_ITEMS;
            }
            _ => {}
        }
    }

    fn handle_settings_advanced_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.overlay = Some(Overlay::Settings),
            KeyCode::Char('t') | KeyCode::Char('T') => {
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
                    self.close_overlay();
                }
            }
            KeyCode::Left => {
                self.apply_settings_advanced_delta(-1);
            }
            KeyCode::Right | KeyCode::Enter => {
                self.apply_settings_advanced_delta(1);
            }
            KeyCode::Up | KeyCode::BackTab => {
                if self.settings_advanced_selected == 0 {
                    self.settings_advanced_selected = SETTINGS_ADVANCED_ITEMS - 1;
                } else {
                    self.settings_advanced_selected -= 1;
                }
            }
            KeyCode::Down | KeyCode::Tab => {
                self.settings_advanced_selected =
                    (self.settings_advanced_selected + 1) % SETTINGS_ADVANCED_ITEMS;
            }
            _ => {}
        }
    }

    fn handle_settings_keybinds_key(&mut self, key: KeyEvent) {
        if let Some(index) = self.settings_keybind_rebinding {
            match key.code {
                KeyCode::Esc => {
                    self.settings_keybind_rebinding = None;
                    self.set_runtime_status(
                        self.lang_text("已取消快捷键重绑", "Cancelled keybind rebinding"),
                    );
                }
                _ => {
                    let Some(binding) = key_event_to_keybind_text(key) else {
                        self.set_runtime_status(self.lang_text(
                            "该按键暂不支持绑定，请重试",
                            "This key is not supported for binding, please retry",
                        ));
                        return;
                    };

                    if binding == RESERVED_RESET_KEYBIND {
                        self.set_runtime_status(self.lang_text(
                            "Ctrl+Alt+R 为保留快捷键，不能重新绑定",
                            "Ctrl+Alt+R is reserved and cannot be rebound",
                        ));
                        return;
                    }

                    if let Some(conflict_index) = self.find_keybind_conflict(index, &binding) {
                        self.set_runtime_status(format!(
                            "{}: [{}] {} [{}]，{}",
                            self.lang_text("快捷键冲突", "Keybind conflict"),
                            binding,
                            self.lang_text("已用于", "is already used by"),
                            self.keybind_name_for_index(conflict_index),
                            self.lang_text("请使用其他按键", "please choose another key")
                        ));
                        return;
                    }

                    if let Some(slot) = self.keybind_value_mut_for_index(index) {
                        *slot = binding.clone();
                        let _ = self.config.save();
                        self.set_runtime_status(format!(
                            "{} [{}] {} {}",
                            self.lang_text("已将", "Bound"),
                            self.keybind_name_for_index(index),
                            self.lang_text("绑定为", "to"),
                            binding
                        ));
                    }
                    self.settings_keybind_rebinding = None;
                }
            }
            return;
        }

        if is_reserved_reset_combo(key) {
            self.reset_keybinds_to_default();
            let _ = self.config.save();
            self.set_runtime_status(
                self.lang_text("已恢复默认快捷键", "Restored default keybinds"),
            );
            return;
        }

        match key.code {
            KeyCode::Esc => {
                self.settings_keybind_rebinding = None;
                self.overlay = Some(Overlay::Settings);
            }
            KeyCode::Char('t') | KeyCode::Char('T') => {
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
                    self.settings_keybind_rebinding = None;
                    self.close_overlay();
                }
            }
            KeyCode::Left => {
                self.settings_keybind_rebinding = None;
                self.overlay = Some(Overlay::Settings);
            }
            KeyCode::Up | KeyCode::BackTab => {
                if self.settings_keybind_selected == 0 {
                    self.settings_keybind_selected = SETTINGS_KEYBIND_ITEMS - 1;
                } else {
                    self.settings_keybind_selected -= 1;
                }
            }
            KeyCode::Down | KeyCode::Tab => {
                self.settings_keybind_selected =
                    (self.settings_keybind_selected + 1) % SETTINGS_KEYBIND_ITEMS;
            }
            KeyCode::Enter => {
                let idx = self.settings_keybind_selected;
                self.settings_keybind_rebinding = Some(idx);
                self.set_runtime_status(format!(
                    "{} [{}]，{}",
                    self.lang_text("正在重绑", "Rebinding"),
                    self.keybind_name_for_index(idx),
                    self.lang_text(
                        "请按新快捷键（Esc 取消）",
                        "press a new shortcut (Esc to cancel)"
                    )
                ));
            }
            _ => {}
        }
    }

    fn handle_settings_about_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Left | KeyCode::Enter => {
                self.overlay = Some(Overlay::Settings);
            }
            KeyCode::Char('t') | KeyCode::Char('T') => {
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
                    self.close_overlay();
                }
            }
            _ => {}
        }
    }

    /// 账号操作主菜单：`[切换账号] + [登录新账号] + [退出登录]`。
    async fn handle_settings_account_key(&mut self, key: KeyEvent) {
        const TOTAL: usize = 3;
        match key.code {
            KeyCode::Esc => {
                self.overlay = Some(Overlay::Settings);
            }
            KeyCode::Char('t') | KeyCode::Char('T') => {
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
                    self.close_overlay();
                }
            }
            KeyCode::Up | KeyCode::BackTab => {
                self.settings_account_menu_selected =
                    (self.settings_account_menu_selected + TOTAL - 1) % TOTAL;
            }
            KeyCode::Down | KeyCode::Tab => {
                self.settings_account_menu_selected =
                    (self.settings_account_menu_selected + 1) % TOTAL;
            }
            KeyCode::Enter => match self.settings_account_menu_selected {
                0 => {
                    // 切换账号 → 进入账号选择页
                    self.settings_accounts = crate::data::session::list_accounts();
                    self.settings_account_selected = 0;
                    self.overlay = Some(Overlay::SettingsAccountPick);
                }
                1 => {
                    // 登录新账号
                    self.logout_to_login().await;
                }
                _ => {
                    // 退出登录（注销当前账号，从列表移除）
                    self.logout_current_account().await;
                }
            },
            _ => {}
        }
    }

    /// 账号选择页：列出已保存账号，选择后切换。
    async fn handle_settings_account_pick_key(&mut self, key: KeyEvent) {
        let total = self.settings_accounts.len();
        if total == 0 {
            return;
        }
        match key.code {
            KeyCode::Esc => {
                self.overlay = Some(Overlay::SettingsAccount);
            }
            KeyCode::Char('t') | KeyCode::Char('T') => {
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
                    self.close_overlay();
                }
            }
            KeyCode::Up | KeyCode::BackTab => {
                self.settings_account_selected =
                    (self.settings_account_selected + total - 1) % total;
            }
            KeyCode::Down | KeyCode::Tab => {
                self.settings_account_selected =
                    (self.settings_account_selected + 1) % total;
            }
            KeyCode::Enter => {
                let uid = self.settings_accounts[self.settings_account_selected].uid.clone();
                self.switch_to_account(&uid).await;
            }
            _ => {}
        }
    }

    /// 切换到已保存的某个账号（免重输凭证）。
    async fn switch_to_account(&mut self, uid: &str) {
        let Some(cookie) = crate::data::session::account_cookie(uid) else {
            self.set_toast("账号会话不存在 / Account session missing");
            self.overlay = Some(Overlay::Settings);
            return;
        };
        let nickname = self
            .settings_accounts
            .iter()
            .find(|a| a.uid == uid)
            .and_then(|a| a.nickname.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| uid.to_string());
        // 先重置当前会话（停播、清队列、落盘当前用户缓存、回登录页），再恢复目标账号。
        self.logout_to_login().await;
        match self.api.validate_cookie(&cookie).await {
            Ok(true) => {
                self.session_cookie = self.api.session_cookie().map(|v| v.to_string());
                self.complete_login_flow(&format!("已切换到用户 {}", nickname)).await;
                self.page = Page::Home;
                self.close_overlay();
            }
            Ok(false) => {
                self.set_toast("该账号登录已过期，请重新登录 / Session expired, please re-login");
                self.overlay = Some(Overlay::Settings);
            }
            Err(err) => {
                self.set_toast(format!(
                    "{}: {}",
                    self.lang_text("切换失败", "Switch failed"),
                    err
                ));
                self.overlay = Some(Overlay::Settings);
            }
        }
    }

    /// 注销当前账号：移除其会话并从账号列表删除，回到登录页。
    async fn logout_current_account(&mut self) {
        if let Some(uid) = self.current_user_id.clone() {
            let _ = crate::data::session::remove_account(&uid);
        }
        self.logout_to_login().await;
    }

    fn apply_settings_general_delta(&mut self, delta: i32) {
        match self.settings_general_selected {
            0 => {
                let themes = ["system", "latte", "frappe", "macchiato", "mocha"];
                let current = themes
                    .iter()
                    .position(|name| name.eq_ignore_ascii_case(self.config.theme.as_str()))
                    .unwrap_or(0) as i32;
                let next = (current + delta).rem_euclid(themes.len() as i32) as usize;
                let next_name = themes[next];
                if let Ok(theme) = ThemeLoader::load(next_name) {
                    self.theme = theme;
                    self.config.theme = next_name.to_string();
                    let _ = self.config.save();
                }
            }
            1 => {
                if delta != 0 {
                    self.config.transparent_background = !self.config.transparent_background;
                    let _ = self.config.save();
                }
            }
            2 => {
                if delta != 0 {
                    self.config.language = match self.config.language {
                        Language::Zh => Language::En,
                        Language::En => Language::Zh,
                    };
                    let _ = self.config.save();
                }
            }
            3 => {
                if delta != 0 {
                    let next_protocol = self.config.graphics_protocol.cycle(delta);
                    if next_protocol != self.config.graphics_protocol {
                        self.config.graphics_protocol = next_protocol;
                        self.graphics_picker = build_graphics_picker(self.config.graphics_protocol);
                        let _ = self.config.save();
                    }
                }
            }
            4 => {
                if delta != 0 {
                    self.config.show_hints = !self.config.show_hints;
                    let _ = self.config.save();
                }
            }
            _ => {}
        }
    }

    async fn apply_settings_home_delta(&mut self, delta: i32) {
        match self.settings_home_selected {
            0 => {
                if delta != 0 {
                    self.config.home_more_recommend = !self.config.home_more_recommend;
                    let _ = self.config.save();
                    if self.page == Page::Home {
                        if let Err(err) = self.load_home_recommendations().await {
                            self.home.status_line = format!(
                                "{}: {}",
                                self.lang_text(
                                    "推荐歌单刷新失败",
                                    "Failed to refresh home recommendations",
                                ),
                                err
                            );
                        }
                    }
                }
            }
            1 => {
                if delta != 0 {
                    let next_scheme = self.config.home_recommend_scheme.cycle(delta);
                    if next_scheme != self.config.home_recommend_scheme {
                        self.config.home_recommend_scheme = next_scheme;
                        self.home_recommend_offset = 0;
                        self.home_recommend_lasttime = 0;
                        let _ = self.config.save();
                        if self.page == Page::Home {
                            if let Err(err) = self.load_home_recommendations().await {
                                self.home.status_line = format!(
                                    "{}: {}",
                                    self.lang_text(
                                        "推荐歌单刷新失败",
                                        "Failed to refresh home recommendations",
                                    ),
                                    err
                                );
                            }
                        }
                    }
                }
            }
            2 => {
                if delta != 0 {
                    let values = [6u16, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 18, 20];
                    let current = self.config.home_tile_height;
                    let idx = values.iter().position(|&v| v == current).unwrap_or(4);
                    let next = (idx as i32 + delta).rem_euclid(values.len() as i32) as usize;
                    self.config.home_tile_height = values[next];
                    let _ = self.config.save();
                }
            }
            3 => {
                if delta != 0 {
                    let next_mode = self.config.sidebar_listen_mode.cycle(delta);
                    self.config.sidebar_listen_mode = next_mode;
                    let _ = self.config.save();
                }
            }
            _ => {}
        }
    }

    async fn apply_settings_dlnet_delta(&mut self, delta: i32) {
        match self.settings_dlnet_selected {
            0 => {
                if delta != 0 {
                    if !self.config.proxy_enabled {
                        // Turning ON: test proxy availability first
                        if self.config.proxy_address.is_empty() {
                            self.set_toast(self.lang_text(
                                "代理地址为空，请先设置代理地址",
                                "Proxy address is empty, set it first",
                            ));
                            return;
                        }
                        self.config.proxy_enabled = true;
                        let _ = self.config.save();
                        let _ = self.rebuild_http_client();
                        match self.test_proxy_available().await {
                            Ok(()) => {
                                self.set_toast(self.lang_text(
                                    "代理可用",
                                    "Proxy available",
                                ));
                            }
                            Err(e) => {
                                self.config.proxy_enabled = false;
                                let _ = self.config.save();
                                let _ = self.rebuild_http_client();
                                self.set_toast(format!(
                                    "{}: {}",
                                    self.lang_text("代理不可用", "Proxy unavailable"),
                                    e
                                ));
                            }
                        }
                    } else {
                        // Turning OFF: just disable
                        self.config.proxy_enabled = false;
                        let _ = self.config.save();
                        let _ = self.rebuild_http_client();
                    }
                }
            }
            1 => {
                self.search_box_proxy_mode = true;
                self.search_box_input = self.config.proxy_address.clone();
                self.search_box_cursor = char_count(&self.search_box_input);
                self.overlay = Some(Overlay::SearchBox);
            }
            2 => {
                self.search_box_download_path_mode = true;
                self.search_box_input = self.config.download_path.clone();
                self.search_box_cursor = char_count(&self.search_box_input);
                self.overlay = Some(Overlay::SearchBox);
            }
            3 => {
                if delta != 0 {
                    self.config.download_naming_pattern =
                        download_naming_cycle(&self.config.download_naming_pattern, delta);
                    let _ = self.config.save();
                }
            }
            4 => {
                if delta != 0 {
                    self.config.download_artist_separator =
                        download_artist_separator_cycle(&self.config.download_artist_separator, delta);
                    let _ = self.config.save();
                }
            }
            5 => {
                if delta != 0 {
                    self.config.download_quality =
                        self.config.download_quality.cycle(delta, self.vip_audio_unlocked);
                    let _ = self.config.save();
                }
            }
            _ => {}
        }
    }

    fn apply_settings_playback_delta(&mut self, delta: i32) {
        if delta == 0 {
            return;
        }

        match self.settings_playback_selected {
            0 => {
                if crate::audio::cava::is_available() {
                    self.config.visualize = self.config.visualize.cycle(delta);
                    let _ = self.config.save();
                } else if self.config.visualize != crate::data::config::VisualizeMode::Off {
                    self.config.visualize = crate::data::config::VisualizeMode::Off;
                    let _ = self.config.save();
                }
            }
            1 => {
                self.config.super_smooth_bar = !self.config.super_smooth_bar;
                let _ = self.config.save();
            }
            2 => {
                self.config.bars_gap = !self.config.bars_gap;
                let _ = self.config.save();
            }
            3 => {
                self.config.bar_number = cycle_bar_number(self.config.bar_number, delta);
                let _ = self.config.save();
            }
            4 => {
                self.config.bar_channels = match self.config.bar_channels {
                    BarChannels::Mono => BarChannels::Stereo,
                    BarChannels::Stereo => BarChannels::Mono,
                };
                let _ = self.config.save();
            }
            5 => {
                self.config.album_border = !self.config.album_border;
                let _ = self.config.save();
            }
            6 => {
                let next = self
                    .config
                    .audio_quality
                    .cycle(delta, self.vip_audio_unlocked);
                self.set_audio_quality(next);
            }
            7 => {
                self.config.playback_memory = !self.config.playback_memory;
                let _ = self.config.save();
                if self.config.playback_memory {
                    self.persist_playback_memory();
                } else {
                    self.clear_playback_memory();
                }
            }
            8 => {
                self.config.bar_channel_reverse = !self.config.bar_channel_reverse;
                let _ = self.config.save();
            }
            9 => {
                self.config.page_lyrics = !self.config.page_lyrics;
                let _ = self.config.save();
            }
            10 => {
                self.config.resume_last_position = !self.config.resume_last_position;
                let _ = self.config.save();
            }
            11 => {
                let values = [10u8, 15, 20, 25, 30, 35, 40, 45, 50];
                let current = self.config.lyrics_area_ratio;
                let idx = values.iter().position(|&v| v == current).unwrap_or(4);
                let next = (idx as i32 + delta).rem_euclid(values.len() as i32) as usize;
                self.config.lyrics_area_ratio = values[next];
                let _ = self.config.save();
            }
            12 => {
                self.config.prefer_local_copy = !self.config.prefer_local_copy;
                let _ = self.config.save();
            }
            13 => {
                self.config.player_bar_show_cover = !self.config.player_bar_show_cover;
                let _ = self.config.save();
            }
            _ => {}
        }
    }

    fn apply_settings_advanced_delta(&mut self, delta: i32) {
        if delta == 0 {
            return;
        }

        match self.settings_advanced_selected {
            0 => {
                // AcoustID API Key — display only for now
            }
            1 => {
                let current = self.config.kitty_cover_scale_percent;
                let values = [50u8, 75, 100, 125, 150, 200];
                let idx = values.iter().position(|&v| v == current).unwrap_or(2);
                let next = (idx as i32 + delta).rem_euclid(values.len() as i32) as usize;
                self.config.kitty_cover_scale_percent = values[next];
                let _ = self.config.save();
            }
            2 => {
                self.config.list_title_format =
                    self.config.list_title_format.cycle(delta);
                let _ = self.config.save();
            }
            3 => {
                // Default Opening Title — display only for now
            }
            _ => {}
        }
    }

    async fn handle_cloud_match_key(&mut self, key: KeyEvent) {
        if keybind_matches(&self.config.keybind_open_track_detail, key) {
            if let Some(item) = self.cloud_match.results.get(self.cloud_match.focused_idx) {
                if let Some(track) = PlaybackTrack::from_search_item(item) {
                    self.cloud_match_above_detail = false;
                    self.open_track_detail(track).await;
                }
            }
            return;
        }
        match key.code {
            KeyCode::Esc => {
                self.cloud_match.active = false;
            }
            KeyCode::Up | KeyCode::BackTab => {
                if self.cloud_match.focused_idx > 0 {
                    self.cloud_match.focused_idx -= 1;
                    self.cloud_match.ensure_focus_visible();
                }
            }
            KeyCode::Down | KeyCode::Tab => {
                let len = self.cloud_match.visible_len();
                if len > 0 && self.cloud_match.focused_idx + 1 < len {
                    self.cloud_match.focused_idx += 1;
                    self.cloud_match.ensure_focus_visible();
                }
            }
            KeyCode::Left => {
                let page_size = self.cloud_match.visible_rows.max(1);
                if self.cloud_match.focused_idx >= page_size {
                    self.cloud_match.focused_idx -= page_size;
                } else {
                    self.cloud_match.focused_idx = 0;
                }
                self.cloud_match.ensure_focus_visible();
            }
            KeyCode::Right => {
                let page_size = self.cloud_match.visible_rows.max(1);
                let len = self.cloud_match.visible_len();
                if len > 0 && self.cloud_match.focused_idx + page_size < len {
                    self.cloud_match.focused_idx += page_size;
                } else if len > 0 {
                    self.cloud_match.focused_idx = len - 1;
                }
                self.cloud_match.ensure_focus_visible();
            }
            KeyCode::Home => {
                let len = self.cloud_match.visible_len();
                if len > 0 {
                    self.cloud_match.focused_idx = 0;
                    self.cloud_match.ensure_focus_visible();
                }
            }
            KeyCode::End => {
                let len = self.cloud_match.visible_len();
                if len > 0 {
                    self.cloud_match.focused_idx = len - 1;
                    self.cloud_match.ensure_focus_visible();
                }
            }
            KeyCode::Enter => self.confirm_cloud_song_match().await,
            _ => {}
        }
    }

    async fn start_cloud_song_match(&mut self, track_override: Option<PlaybackTrack>) {
        let (sid, query) = if let Some(ref track) = track_override {
            let sid = track.song_id.clone();
            let query = format!("{} {}", track.title, track.artist).trim().to_string();
            (sid, query)
        } else {
            let Some(track) = self.playlist.tracks.get(self.playlist.focused_idx) else {
                self.set_toast(self.lang_text(
                    "当前行无歌曲可匹配",
                    "No song to match on this row",
                ));
                return;
            };
            if track.kind != PlaylistTrackKind::Song {
                return;
            }
            let Some(sid) = track.id.clone() else {
                return;
            };
            let query = format!("{} {}", track.title, track.artist).trim().to_string();
            (sid, query)
        };
        if query.is_empty() {
            self.set_toast(self.lang_text(
                "该歌曲缺少标题信息，无法匹配",
                "Song has no title to match",
            ));
            return;
        }

        let (items, total_results) = match self.api.search(&query, 1, 100, 0).await {
            Ok(resp) if response_code(&resp) == 200 => {
                let total = resp.body.pointer("/result/songCount")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                (parse_search_items(&resp, SearchFilter::Single), total)
            }
            Ok(resp) => {
                let code = response_code(&resp);
                let msg = response_message(&resp);
                self.set_toast(format!("匹配失败({code}): {msg}"));
                return;
            }
            Err(e) => {
                self.set_toast(format!("匹配搜索失败: {e}"));
                return;
            }
        };

        self.cloud_match.results = items;
        self.cloud_match.mode = CloudMatchMode::Correct;
        self.cloud_match.cloud_song_id = Some(sid);
        self.cloud_match.query = query;
        self.cloud_match.focused_idx = 0;
        self.cloud_match.scroll_offset = 0;
        self.cloud_match.status_line.clear();
        self.cloud_match.total_results = total_results;
        if self.cloud_match.results.is_empty() {
            self.set_toast(self.lang_text(
                "未找到匹配的歌曲",
                "No matching song found",
            ));
            return;
        }
        self.cloud_match_above_detail = true;
        self.cloud_match.active = true;
    }

    async fn start_local_cloud_upload(&mut self, track_override: Option<PlaybackTrack>) {
        let (file_path, title, artist, duration_ms, query) = if let Some(ref track) = track_override {
            let Some(ref fp) = track.file_path else {
                self.set_toast(self.lang_text("该歌曲无本地文件", "No local file for this song"));
                return;
            };
            let query = format!("{} {}", track.title, track.artist).trim().to_string();
            (fp.clone(), track.title.clone(), track.artist.clone(), track.duration_ms, query)
        } else {
            let vis_idx = self.local_library.focused_idx;
            let Some(actual_idx) = self.local_library.actual_index(vis_idx) else {
                self.set_toast(self.lang_text("当前行无本地歌曲", "No local song on this row"));
                return;
            };
            let Some(track) = self.local_library.library.tracks.get(actual_idx) else {
                return;
            };
            let query = format!("{} {}", track.title, track.artist).trim().to_string();
            (track.file_path.clone(), track.title.clone(), track.artist.clone(), track.duration_ms, query)
        };
        if query.is_empty() {
            self.set_toast(self.lang_text(
                "该歌曲缺少标题信息，无法匹配",
                "Song has no title to match",
            ));
            return;
        }

        let (items, total_results) = match self.api.search(&query, 1, 100, 0).await {
            Ok(resp) if response_code(&resp) == 200 => {
                let total = resp.body.pointer("/result/songCount")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                (parse_search_items(&resp, SearchFilter::Single), total)
            }
            Ok(resp) => {
                let code = response_code(&resp);
                let msg = response_message(&resp);
                self.set_toast(format!("匹配失败({code}): {msg}"));
                return;
            }
            Err(e) => {
                self.set_toast(format!("匹配搜索失败: {e}"));
                return;
            }
        };

        self.cloud_match.results = items;
        self.cloud_match.mode = CloudMatchMode::Upload;
        self.cloud_match.pending_local_file = Some(file_path);
        self.cloud_match.pending_local_title = title;
        self.cloud_match.pending_local_artist = artist;
        self.cloud_match.pending_local_duration_ms = duration_ms;
        self.cloud_match.cloud_song_id = None;
        self.cloud_match.query = query;
        self.cloud_match.focused_idx = 0;
        self.cloud_match.scroll_offset = 0;
        self.cloud_match.status_line.clear();
        self.cloud_match.total_results = total_results;
        if self.cloud_match.results.is_empty() {
            self.set_toast(self.lang_text("未找到匹配的歌曲", "No matching song found"));
            return;
        }
        self.cloud_match_above_detail = true;
        self.cloud_match.active = true;
    }

    async fn handle_home_cloud_action(&mut self) {
        let Some(track) = self.now_playing.clone() else {
            self.set_toast(self.lang_text(
                "当前没有播放的歌曲",
                "No song is currently playing",
            ));
            return;
        };
        let in_cloud = self.cloud_song_ids.contains(&track.song_id);
        if in_cloud {
            self.u_choice = Some(UChoice {
                target: UTarget::Cloud(UCloudTarget { track }),
                focused: 0,
            });
        } else if track.is_local {
            self.u_choice = Some(UChoice {
                target: UTarget::Local(ULocalTarget { track }),
                focused: 0,
            });
        } else {
            self.set_toast(self.lang_text(
                "该歌曲无云盘操作",
                "No cloud action available for this song",
            ));
        }
    }

    async fn confirm_cloud_song_match(&mut self) {
        if self.cloud_match.mode == CloudMatchMode::MetadataMatch {
            self.confirm_save_metadata_match().await;
            return;
        }
        if self.cloud_match.mode == CloudMatchMode::Upload {
            self.confirm_local_cloud_upload().await;
            return;
        }
        if self.cloud_match.mode == CloudMatchMode::MetadataWrite {
            self.confirm_metadata_write_match().await;
            return;
        }
        let Some(sid) = self.cloud_match.cloud_song_id.clone() else {
            self.cloud_match.active = false;
            return;
        };
        let Some(picked) = self.cloud_match.results.get(self.cloud_match.focused_idx) else {
            return;
        };
        let Some(asid) = picked.song_id.clone() else {
            return;
        };
        let picked_title = picked.title.clone().unwrap_or_default();
        let picked_artist = picked.artist.clone().unwrap_or_default();
        let picked_album = picked.album.clone();

        let uid = match self.resolve_current_user_id().await {
            Ok(uid) => uid,
            Err(err) => {
                self.cloud_match.status_line = err.to_string();
                return;
            }
        };

        match self.api.cloud_match(&uid, &sid, &asid).await {
            Ok(resp) if response_code(&resp) == 200 => {
                self.cloud_match.active = false;
                self.set_toast(format!(
                    "{} {} - {}",
                    self.lang_text("已匹配", "Matched"),
                    picked_title,
                    picked_artist
                ));
                self.apply_cloud_match_to_local_item(
                    &sid,
                    &picked_title,
                    &picked_artist,
                    picked_album.as_deref(),
                );
                self.start_cloud_disk_fetch(true);
            }
            Ok(resp) => {
                let code = response_code(&resp);
                let msg = response_message(&resp);
                self.cloud_match.status_line = format!("{}({}): {}", self.lang_text("匹配失败", "Match failed"), code, msg);
            }
            Err(err) => {
                self.cloud_match.status_line = err.to_string();
            }
        }
    }

    async fn confirm_save_metadata_match(&mut self) {
        let picked_song_id = self
            .cloud_match
            .results
            .get(self.cloud_match.focused_idx)
            .and_then(|r| r.song_id.clone())
            .unwrap_or_default();
        self.save_metadata_picked_item = self
            .cloud_match
            .results
            .get(self.cloud_match.focused_idx)
            .cloned();
        self.cloud_match.active = false;
        if picked_song_id.is_empty() {
            self.set_toast("该歌曲缺少在线信息 / Song has no online id");
            return;
        }
        self.save_metadata_matched_online_id = Some(picked_song_id.clone());
        self.send_save_metadata_fetch_request(
            crate::data::remote_fetch::FetchSource::Netease,
            Some(picked_song_id),
        );
    }

    async fn confirm_local_cloud_upload(&mut self) {
        let Some(path) = self.cloud_match.pending_local_file.clone() else {
            self.cloud_match.active = false;
            return;
        };
        let Some(picked) = self.cloud_match.results.get(self.cloud_match.focused_idx) else {
            return;
        };
        let song_id = picked.song_id.clone().unwrap_or_default();
        let picked_title = picked.title.clone().unwrap_or_default();
        let picked_artist = picked.artist.clone().unwrap_or_default();
        let picked_album = picked.album.clone().unwrap_or_default();
        let title = if picked_title.is_empty() {
            self.cloud_match.pending_local_title.clone()
        } else {
            picked_title
        };
        let artist = if picked_artist.is_empty() {
            self.cloud_match.pending_local_artist.clone()
        } else {
            picked_artist
        };
        let album = if picked_album.is_empty() {
            String::new()
        } else {
            picked_album
        };
        let duration_ms = self.cloud_match.pending_local_duration_ms;
        let uid = match self.resolve_current_user_id().await {
            Ok(uid) => uid,
            Err(_) => String::new(),
        };

        // 冲突处理：若所选匹配歌曲已存在于云盘，先删除旧条目再上传，避免重复。
        if !song_id.is_empty() && self.cloud_song_ids.contains(&song_id) {
            match self.api.user_cloud_del(&song_id).await {
                Ok(response) if response_code(&response) == 200 => {
                    self.start_cloud_disk_fetch(true);
                }
                Ok(response) => {
                    self.set_toast(format!(
                        "{}({}): {}",
                        self.lang_text("删除冲突云盘条目失败", "Failed to delete conflicting cloud entry"),
                        response_code(&response),
                        response_message(&response)
                    ));
                    self.cloud_match.active = false;
                    return;
                }
                Err(err) => {
                    self.set_toast(format!(
                        "{}: {}",
                        self.lang_text("删除冲突云盘条目失败", "Failed to delete conflicting cloud entry"),
                        err
                    ));
                    self.cloud_match.active = false;
                    return;
                }
            }
        }

        self.cloud_match.active = false;
        self.cloud_match.results.clear();
        self.cloud_match.status_line.clear();
        self.local_library.status_line =
            format!("{} {}...", self.lang_text("正在上传", "Uploading"), title);
        self.start_cloud_upload(path, song_id, title, artist, album, duration_ms, uid, true)
            .await;
    }

    /// Cloud upload entry point called from tmplayer bridge.
    /// Takes explicit path + picked metadata instead of reading from cloud_match state.
    pub(crate) async fn confirm_local_cloud_upload_from_picked(
        &mut self,
        path: &std::path::Path,
        picked: &PickedMetadataWrite,
        duration_ms: i64,
    ) -> Result<(), String> {
        let song_id = picked.song_id.clone();
        let title = picked.title.clone();
        let artist = picked.artist.clone();
        let album = picked.album.clone();
        let uid = self.resolve_current_user_id().await.map_err(|e| e.to_string())?;

        // 冲突处理
        if !song_id.is_empty() && self.cloud_song_ids.contains(&song_id) {
            match self.api.user_cloud_del(&song_id).await {
                Ok(response) if response_code(&response) == 200 => {
                    self.start_cloud_disk_fetch(true);
                }
                Ok(response) => {
                    return Err(format!(
                        "{}({})",
                        self.lang_text("删除冲突云盘条目失败", "Failed to delete conflicting cloud entry"),
                        response_code(&response),
                    ));
                }
                Err(err) => {
                    return Err(format!(
                        "{}: {}",
                        self.lang_text("删除冲突云盘条目失败", "Failed to delete conflicting cloud entry"),
                        err
                    ));
                }
            }
        }

        self.start_cloud_upload(path.to_path_buf(), song_id, title, artist, album, duration_ms, uid, true)
            .await;
        Ok(())
    }

    /// 处理 U 键「按歌曲ID匹配」菜单 / ID输入 / 比较确认。
    async fn handle_u_match_key(&mut self, key: KeyEvent) {
        if let Some(choice) = self.u_choice.clone() {
            match key.code {
                KeyCode::Esc => self.u_choice = None,
                KeyCode::Up | KeyCode::BackTab => {
                    if let Some(c) = self.u_choice.as_mut() {
                        c.focused = 0;
                    }
                }
                KeyCode::Down | KeyCode::Tab => {
                    if let Some(c) = self.u_choice.as_mut() {
                        c.focused = 1;
                    }
                }
                KeyCode::Enter => {
                    let target = choice.target.clone();
                    if choice.focused == 0 {
                        self.u_choice = None;
                        match &target {
                            UTarget::Cloud(t) => {
                                self.start_cloud_song_match(Some(t.track.clone())).await
                            }
                            UTarget::Local(t) => {
                                self.start_local_cloud_upload(Some(t.track.clone())).await
                            }
                        }
                    } else {
                        let mut buf = String::new();
                        if let UTarget::Local(t) = &target {
                            if let Some(fp) = &t.track.file_path {
                                if let Some(id) = self
                                    .local_library
                                    .library
                                    .tracks
                                    .iter()
                                    .find(|lt| &lt.file_path == fp)
                                    .and_then(|lt| {
                                        if !lt.song_id.starts_with("local_") {
                                            Some(lt.song_id.clone())
                                        } else {
                                            None
                                        }
                                    })
                                {
                                    buf = id;
                                }
                            }
                        }
                        self.u_id_input = Some(UIdInput { target, buf });
                        self.u_choice = None;
                    }
                }
                _ => {}
            }
            return;
        }
        if let Some(input) = self.u_id_input.clone() {
            match key.code {
                KeyCode::Esc => {
                    let target = input.target.clone();
                    self.u_id_input = None;
                    self.u_choice = Some(UChoice { target, focused: 1 });
                }
                KeyCode::Enter => {
                    let id = input.buf.trim().to_string();
                    let target = input.target.clone();
                    if id.is_empty() {
                        return;
                    }
                    self.u_id_input = None;
                    self.fetch_and_open_u_compare(target, id).await;
                }
                KeyCode::Backspace => {
                    if let Some(i) = self.u_id_input.as_mut() {
                        i.buf.pop();
                    }
                }
                KeyCode::Char(c) => {
                    if let Some(i) = self.u_id_input.as_mut() {
                        i.buf.push(c);
                    }
                }
                _ => {}
            }
            return;
        }
        if let Some(compare) = self.u_compare.clone() {
            match key.code {
                KeyCode::Esc => {
                    let target = compare.target.clone();
                    self.u_compare = None;
                    self.u_choice = Some(UChoice { target, focused: 1 });
                }
                KeyCode::Enter => self.confirm_u_compare(compare).await,
                _ => {}
            }
            return;
        }
    }

    /// 按 ID 取回歌曲并打开「原曲 vs 匹配曲」比较确认框。
    async fn fetch_and_open_u_compare(&mut self, target: UTarget, id: String) {
        let matched = match self.api.song_detail(&id).await {
            Ok(resp) if response_code(&resp) == 200 => {
                let items = resp
                    .body
                    .pointer("/songs")
                    .and_then(|v| v.as_array())
                    .map(|a| parse_song_items(a))
                    .unwrap_or_default();
                items.into_iter().next()
            }
            _ => None,
        };
        let Some(matched) = matched else {
            self.set_toast("未找到该歌曲ID / Song not found for this ID");
            self.u_choice = Some(UChoice { target, focused: 1 });
            return;
        };
        self.u_compare = Some(UCompare { target, matched });
    }

    /// 提交 U 键按ID匹配：云盘纠错或本地上传。
    async fn confirm_u_compare(&mut self, compare: UCompare) {
        match compare.target {
            UTarget::Cloud(t) => {
                let cloud_song_id = t.track.song_id;
                let Some(matched_id) = compare.matched.song_id.clone() else {
                    self.set_toast("该歌曲缺少在线信息 / Song has no online id");
                    return;
                };
                let uid = match self.resolve_current_user_id().await {
                    Ok(u) => u,
                    Err(e) => {
                        self.set_toast(format!(
                            "{}: {}",
                            self.lang_text("获取用户失败", "Failed to get user"),
                            e
                        ));
                        return;
                    }
                };
                match self.api.cloud_match(&uid, &cloud_song_id, &matched_id).await {
                    Ok(r) if response_code(&r) == 200 => {
                        let title = compare.matched.title.clone().unwrap_or_default();
                        let artist = compare.matched.artist.clone().unwrap_or_default();
                        self.apply_cloud_match_to_local_item(
                            &cloud_song_id,
                            &title,
                            &artist,
                            compare.matched.album.as_deref(),
                        );
                        self.start_cloud_disk_fetch(true);
                        self.set_toast(format!(
                            "{} {} - {}",
                            self.lang_text("已匹配", "Matched"),
                            title,
                            artist
                        ));
                        self.u_compare = None;
                    }
                    Ok(r) => {
                        self.set_toast(format!(
                            "{} ({}): {}",
                            self.lang_text("匹配失败", "Match failed"),
                            response_code(&r),
                            response_message(&r)
                        ));
                    }
                    Err(e) => {
                        self.set_toast(format!("匹配失败: {e}"));
                    }
                }
            }
            UTarget::Local(t) => {
                let Some(path) = t.track.file_path.clone() else {
                    self.set_toast("该歌曲无本地文件 / No local file for this song");
                    return;
                };
                let song_id = compare.matched.song_id.clone().unwrap_or_default();
                let picked_title = compare.matched.title.clone().unwrap_or_default();
                let picked_artist = compare.matched.artist.clone().unwrap_or_default();
                let picked_album = compare.matched.album.clone().unwrap_or_default();
                let title = if picked_title.is_empty() {
                    t.track.title
                } else {
                    picked_title
                };
                let artist = if picked_artist.is_empty() {
                    t.track.artist
                } else {
                    picked_artist
                };
                let album = if picked_album.is_empty() {
                    String::new()
                } else {
                    picked_album
                };
                let duration_ms = t.track.duration_ms;
                let uid = match self.resolve_current_user_id().await {
                    Ok(u) => u,
                    Err(_) => String::new(),
                };
                if !song_id.is_empty() && self.cloud_song_ids.contains(&song_id) {
                    match self.api.user_cloud_del(&song_id).await {
                        Ok(r) if response_code(&r) == 200 => {
                            self.start_cloud_disk_fetch(true);
                        }
                        Ok(r) => {
                            self.set_toast(format!(
                                "{} ({}): {}",
                                self.lang_text("删除冲突云盘条目失败", "Failed to delete conflicting cloud entry"),
                                response_code(&r),
                                response_message(&r)
                            ));
                            return;
                        }
                        Err(e) => {
                            self.set_toast(format!(
                                "{}: {}",
                                self.lang_text("删除冲突云盘条目失败", "Failed to delete conflicting cloud entry"),
                                e
                            ));
                            return;
                        }
                    }
                }
                self.u_compare = None;
                self.start_cloud_upload(
                    path,
                    song_id,
                    title,
                    artist,
                    album,
                    duration_ms,
                    uid,
                    true,
                )
                .await;
            }
        }
    }

    async fn confirm_metadata_write_match(&mut self) {
        let Some(picked) = self.cloud_match.results.get(self.cloud_match.focused_idx) else {
            return;
        };
        let Some(song_id) = picked.song_id.clone() else {
            return;
        };
        let picked_title = picked.title.clone().unwrap_or_default();
        let picked_artist = picked.artist.clone().unwrap_or_default();
        let picked_album = picked.album.clone().unwrap_or_default();

        self.cloud_match.active = false;
        self.cloud_match.results.clear();
        self.cloud_match.status_line.clear();

        self.picked_metadata_write = Some(PickedMetadataWrite {
            song_id,
            title: picked_title,
            artist: picked_artist,
            album: picked_album,
        });

        let Some(confirm) = self.download_confirm.take() else {
            return;
        };
        match confirm.download_action {
            crate::data::config::DownloadAction::DownloadOnly => {
                self.start_download_inner(
                    &confirm.song_id,
                    &confirm.title,
                    &confirm.artist,
                    confirm.quality.clone(),
                    Some(confirm.url.clone()),
                    confirm.format_type.clone(),
                )
                .await;
                self.open_download_panel();
            }
            crate::data::config::DownloadAction::UploadOnly => {
                self.start_upload_only_bg(confirm).await;
            }
            crate::data::config::DownloadAction::DownloadAndUpload => {
                self.start_upload_after_download(confirm).await;
            }
        }
    }

    async fn handle_search_key(&mut self, key: KeyEvent) {
        if keybind_matches(&self.config.keybind_open_track_detail, key) {
            if let Some(item) = self.search.results.get(self.search.focused_idx) {
                if let Some(track) = PlaybackTrack::from_search_item(item) {
                    self.open_track_detail(track).await;
                }
            }
            return;
        }
        if keybind_matches(&self.config.keybind_toggle_like_list_row, key) {
            if matches!(self.search.filter, SearchFilter::Single | SearchFilter::SongId) {
                if let Some(item) = self.search.results.get(self.search.focused_idx) {
                    if let Some(song_id) = item.song_id.clone() {
                        self.toggle_like_song_id(song_id).await;
                    }
                }
            }
            return;
        }
        match key.code {
            KeyCode::Esc => {
                self.page = self.search_return_page;
            }
            KeyCode::PageDown | KeyCode::Right => {
                let len = self.search.results.len();
                if len > 0 {
                    self.search.focused_idx = (self.search.focused_idx + 50).min(len - 1);
                    self.search.ensure_focus_visible();
                }
            }
            KeyCode::PageUp | KeyCode::Left => {
                if self.search.focused_idx > 0 {
                    self.search.focused_idx = self.search.focused_idx.saturating_sub(50);
                    self.search.ensure_focus_visible();
                }
            }
            KeyCode::Home => {
                let len = self.search.results.len();
                if len > 0 {
                    self.search.focused_idx = 0;
                    self.search.ensure_focus_visible();
                }
            }
            KeyCode::End => {
                let len = self.search.results.len();
                if len > 0 {
                    self.search.focused_idx = len - 1;
                    self.search.ensure_focus_visible();
                }
            }
            KeyCode::Tab | KeyCode::Down => {
                self.advance_search_focus().await;
            }
            KeyCode::BackTab | KeyCode::Up => {
                let _ = self.search.focus_prev();
            }
            KeyCode::Enter => self.activate_focused_search_result().await,
            KeyCode::Char('n') | KeyCode::Char('N') => {
                if !keybind_matches(&self.config.keybind_list_next_up, key) {
                    return;
                }
                if matches!(self.search.filter, SearchFilter::Single | SearchFilter::SongId) {
                    if let Some(item) = self.search.results.get(self.search.focused_idx) {
                        if let Some(track) = PlaybackTrack::from_search_item(item) {
                            self.toggle_next_up(track);
                        }
                    }
                }
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                if !keybind_matches(&self.config.keybind_list_add_to_queue, key) {
                    return;
                }
                if matches!(self.search.filter, SearchFilter::Single | SearchFilter::SongId) {
                    if let Some(item) = self.search.results.get(self.search.focused_idx) {
                        if let Some(track) = PlaybackTrack::from_search_item(item) {
                            self.add_track_to_queue(track);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn cycle_list_sort(&mut self) {
        match self.page {
            Page::Playlist => {
                let (new_mode, new_dir) = next_playlist_sort(
                    self.config.playlist_sort_mode,
                    self.config.playlist_sort_direction,
                );
                self.config.playlist_sort_mode = new_mode;
                self.config.playlist_sort_direction = new_dir;
                let _ = self.config.save();
                self.playlist.apply_sort(new_mode, new_dir, &self.playlist_sort_flags(&self.playlist.all_tracks));
            }
            Page::LocalLibrary => {
                let (new_mode, new_dir) = next_local_sort(
                    self.config.local_sort_mode,
                    self.config.local_sort_direction,
                );
                self.config.local_sort_mode = new_mode;
                self.config.local_sort_direction = new_dir;
                let _ = self.config.save();
                self.local_library.apply_sort(new_mode, new_dir, &self.local_sort_flags());
            }
            _ => {}
        }
    }

    async fn handle_local_library_key(&mut self, key: KeyEvent) {
        if self.cloud_match.active {
            self.handle_cloud_match_key(key).await;
            return;
        }
        if let Some(idx) = self.local_library.delete_confirm {
            match key.code {
                KeyCode::Enter => self.confirm_delete_local_track().await,
                KeyCode::Esc => self.local_library.delete_confirm = None,
                _ => {}
            }
            return;
        }
        if keybind_matches(&self.config.keybind_cloud_song_match, key) {
            let vis_idx = self.local_library.focused_idx;
            if let Some(actual_idx) = self.local_library.actual_index(vis_idx) {
                if let Some(track) = self.local_library.library.tracks.get(actual_idx) {
                    let playback = crate::local_library::build_playback_track(track);
                    self.u_choice = Some(UChoice {
                        target: UTarget::Local(ULocalTarget { track: playback }),
                        focused: 0,
                    });
                }
            }
            return;
        }
        if keybind_matches(&self.config.keybind_open_track_detail, key) {
            let vis_idx = self.local_library.focused_idx;
            if let Some(actual_idx) = self.local_library.actual_index(vis_idx) {
                if let Some(track) = self.local_library.library.tracks.get(actual_idx) {
                    let playback = crate::local_library::build_playback_track(track);
                    self.open_track_detail(playback).await;
                }
            }
            return;
        }
        if matches!(key.code, KeyCode::Char('o') | KeyCode::Char('O')) {
            if key.modifiers.contains(crossterm::event::KeyModifiers::ALT) {
                self.start_save_metadata_workflow(None).await;
            } else if keybind_matches(&self.config.keybind_save_metadata_focused, key) {
                let vis_idx = self.local_library.focused_idx;
                if let Some(actual_idx) = self.local_library.actual_index(vis_idx) {
                    if let Some(track) = self.local_library.library.tracks.get(actual_idx) {
                        let playback = crate::local_library::build_playback_track(track);
                        self.start_save_metadata_workflow(Some(playback)).await;
                    }
                }
            }
            return;
        }
        match key.code {
            KeyCode::Esc => {
                if self.local_library.search_active {
                    let flags = self.local_sort_flags();
                    self.local_library.clear_search(&flags);
                } else {
                    self.page = Page::Home;
                }
            }
            KeyCode::PageDown | KeyCode::Right => {
                let len = self.local_library.visible_len();
                if len > 0 {
                    self.local_library.focused_idx = (self.local_library.focused_idx + 50).min(len - 1);
                    self.local_library.ensure_focus_visible();
                }
            }
            KeyCode::PageUp | KeyCode::Left => {
                if self.local_library.focused_idx > 0 {
                    self.local_library.focused_idx = self.local_library.focused_idx.saturating_sub(50);
                    self.local_library.ensure_focus_visible();
                }
            }
            KeyCode::Home => {
                if self.local_library.focused_idx > 0 {
                    self.local_library.focused_idx = 0;
                    self.local_library.ensure_focus_visible();
                }
            }
            KeyCode::End => {
                let len = self.local_library.visible_len();
                if len > 0 {
                    self.local_library.focused_idx = len - 1;
                    self.local_library.ensure_focus_visible();
                }
            }
            KeyCode::Tab | KeyCode::Down => {
                let max = self.local_library.visible_len().saturating_sub(1);
                if self.local_library.focused_idx < max {
                    self.local_library.focused_idx += 1;
                }
            }
            KeyCode::BackTab | KeyCode::Up => {
                if self.local_library.focused_idx > 0 {
                    self.local_library.focused_idx -= 1;
                }
            }
            KeyCode::Enter => {
                if self.local_library.visible_len() == 0 {
                    if !self.local_library.search_active {
                        if let Some(dir) = &self.local_library.library_dir.clone() {
                            self.scan_local_library_dir(dir.clone()).await;
                        } else if !self.home_sidebar.local_dirs.is_empty() {
                            self.scan_all_local_dirs().await;
                        } else {
                            self.local_library.status_line = self
                                .lang_text("没有配置本地路径，请在主页侧边栏添加", "No local path configured, add one in home sidebar")
                                .to_string();
                        }
                    }
                } else {
                    self.play_focused_local_track().await;
                }
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                if keybind_matches(&self.config.keybind_list_refresh, key) && !self.local_library.search_active {
                    self.open_local_library_scan().await;
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                if !keybind_matches(&self.config.keybind_list_next_up, key) {
                    return;
                }
                let vis_idx = self.local_library.focused_idx;
                if let Some(actual_idx) = self.local_library.actual_index(vis_idx) {
                    if let Some(track) = self.local_library.library.tracks.get(actual_idx) {
                        let playback = PlaybackTrack {
                            song_id: track.song_id.clone(),
                            title: track.title.clone(),
                            artist: track.artist.clone(),
                            album: track.album.clone(),
                            duration_ms: track.duration_ms,
                            cover_url: None,
                            cover: None,
                            lyrics: None,
                            is_local: true,
                            file_path: Some(track.file_path.clone()),
                            lrc_path: track.lrc_path.clone(),
                            file_name: track.file_path.file_name().map(|n| n.to_string_lossy().to_string()),
                            file_size: std::fs::metadata(&track.file_path).ok().map(|m| m.len()),
                            bitrate_kbps: None,
                            sample_rate: None,
                            bit_depth: None,
                        };
                        self.toggle_next_up(playback);
                    }
                }
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                if !keybind_matches(&self.config.keybind_list_add_to_queue, key) {
                    return;
                }
                let vis_idx = self.local_library.focused_idx;
                if let Some(actual_idx) = self.local_library.actual_index(vis_idx) {
                    if let Some(track) = self.local_library.library.tracks.get(actual_idx) {
                        let playback = PlaybackTrack {
                            song_id: track.song_id.clone(),
                            title: track.title.clone(),
                            artist: track.artist.clone(),
                            album: track.album.clone(),
                            duration_ms: track.duration_ms,
                            cover_url: None,
                            cover: None,
                            lyrics: None,
                            is_local: true,
                            file_path: Some(track.file_path.clone()),
                            lrc_path: track.lrc_path.clone(),
                            file_name: track.file_path.file_name().map(|n| n.to_string_lossy().to_string()),
                            file_size: std::fs::metadata(&track.file_path).ok().map(|m| m.len()),
                            bitrate_kbps: None,
                            sample_rate: None,
                            bit_depth: None,
                        };
                        self.add_track_to_queue(playback);
                    }
                }
            }
            KeyCode::Char('s') | KeyCode::Char('S') => {
                if keybind_matches(&self.config.keybind_list_sort, key) {
                    self.cycle_list_sort();
                }
            }
            KeyCode::Char('d') | KeyCode::Char('D') => {
                if keybind_matches(&self.config.keybind_delete_local_dir, key) {
                    let vis_idx = self.local_library.focused_idx;
                    if let Some(actual_idx) = self.local_library.actual_index(vis_idx) {
                        if actual_idx < self.local_library.library.len() {
                            self.local_library.delete_confirm = Some(vis_idx);
                        }
                    }
                }
            }
            KeyCode::Char('w') | KeyCode::Char('W') => {
                let vis_idx = self.local_library.focused_idx;
                if let Some(actual_idx) = self.local_library.actual_index(vis_idx) {
                    if let Some(track) = self.local_library.library.tracks.get(actual_idx) {
                        let palette = crate::data::spectrogram::Palette::from_str(
                            &self.config.spectrogram_palette,
                        );
                        let window = crate::data::spectrogram::WindowFunction::from_str(
                            &self.config.spectrogram_window,
                        );
                        let mut state = crate::ui::spectrogram::SpectrogramState::new(
                            track.file_path.clone(),
                        );
                        state.palette = palette;
                        state.window = window;
                        self.spectrogram = Some(state);
                        self.spectrogram_rx = Some(
                            crate::ui::spectrogram::start_spectrogram_generation(
                                track.file_path.clone(),
                                palette,
                                window,
                            ),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    async fn scan_local_library_dir(&mut self, dir: std::path::PathBuf) {
        self.local_library.status_line = format!(
            "{}: {}",
            self.lang_text("正在扫描", "Scanning"),
            dir.display()
        );
        self.local_library.library.clear();
        self.local_match_started.clear();
        match self.local_library.library.scan_directory(&dir) {
            Ok(_stats) => {
                self.local_library.library_dir = Some(dir.clone());
                self.local_library.focused_idx = 0;
                let flags = self.local_sort_flags();
                self.local_library.rebuild_visible(&flags);
                self.rebuild_local_copy_index();
                self.local_library.status_line = format!(
                    "{} ({} {})",
                    dir.display(),
                    self.local_library.library.len(),
                    self.lang_text("首歌曲", "tracks")
                );
                self.refresh_local_library_cover();
                let dir_str = dir.to_string_lossy().to_string();
                let count = self.count_songs_in_dir(&dir);
                self.home_sidebar.local_dir_counts.insert(dir_str, count);
                self.rebuild_home_pinned_tiles();
                self.start_local_track_match();
            }
            Err(err) => {
                self.local_library.status_line = format!("{}: {}", self.lang_text("扫描失败", "Scan failed"), err);
            }
        }
    }

    async fn scan_all_local_dirs(&mut self) {
        self.local_library.status_line = self.lang_text("正在扫描全部目录...", "Scanning all directories...").to_string();
        self.local_library.library.clear();
        let mut total = 0;
        for dir in &self.home_sidebar.local_dirs {
            let p = std::path::PathBuf::from(dir);
            if p.is_dir() {
                match self.local_library.library.scan_directory(&p) {
                    Ok(stats) => total += stats.total,
                    Err(_err) => {}
                }
            }
        }
        // Refresh counts for all dirs
        for dir in &self.home_sidebar.local_dirs {
            let p = std::path::Path::new(dir);
            let count = self.count_songs_in_dir(p);
            self.home_sidebar.local_dir_counts.insert(dir.clone(), count);
        }
        self.local_library.library_dir = None;
        self.local_library.focused_idx = 0;
        let flags = self.local_sort_flags();
        self.local_library.rebuild_visible(&flags);
        self.rebuild_local_copy_index();
        self.refresh_local_library_cover();
        self.rebuild_home_pinned_tiles();
        self.local_library.status_line = format!(
            "{} ({} {})",
            self.lang_text("所有本地音乐", "All Local Music"),
            self.local_library.library.len(),
            self.lang_text("首歌曲", "tracks")
        );
    }

    /// Load the cover from the metadata of the most recently added local
    /// track into the local library header cover.
    fn refresh_local_library_cover(&mut self) {
        // 与主页本地块封面共用同一套选择逻辑（全量磁盘缓存 + mtime 新→旧 + 回退任意有封面），
        // 保证本地列表头封面与对应主页块封面一致。
        let dir = self
            .local_library
            .library_dir
            .as_deref()
            .and_then(|p| p.to_str());
        let Some((path, bytes)) = crate::local_library::cached_newest_cover(dir) else {
            self.local_library.cover_path = None;
            self.local_library.cover = CoverFetchState::default();
            return;
        };
        if self.local_library.cover_path.as_ref() == Some(&path) {
            return;
        }
        self.local_library.cover_path = Some(path);
        self.local_library.cover.load_bytes(Arc::new(bytes));
    }

    fn count_songs_in_dir(&self, dir: &std::path::Path) -> usize {
        walkdir::WalkDir::new(dir)
            .max_depth(3)
            .follow_links(true)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_file() && crate::local_library::is_supported(e.path()))
            .count()
    }

    async fn open_local_library_scan(&mut self) {
        if let Some(dir) = &self.local_library.library_dir.clone() {
            self.scan_local_library_dir(dir.clone()).await;
        } else if !self.home_sidebar.local_dirs.is_empty() {
            self.scan_all_local_dirs().await;
        } else {
            self.local_library.status_line = self
                .lang_text("没有配置本地路径，请在主页侧边栏添加", "No local path configured, add one in home sidebar")
                .to_string();
        }
    }

    async fn play_focused_local_track(&mut self) {
        let vis_idx = self.local_library.focused_idx;
        let Some(idx) = self.local_library.actual_index(vis_idx) else { return };
        if idx >= self.local_library.library.len() {
            return;
        }
        let tracks: Vec<PlaybackTrack> = self.local_library.library.tracks.iter().map(|local| {
            PlaybackTrack {
                song_id: local.song_id.clone(),
                title: local.title.clone(),
                artist: local.artist.clone(),
                album: local.album.clone(),
                duration_ms: local.duration_ms,
                cover_url: None,
                cover: None,
                lyrics: None,
                is_local: true,
                file_path: Some(local.file_path.clone()),
                lrc_path: local.lrc_path.clone(),
                file_name: local.file_path.file_name().map(|n| n.to_string_lossy().to_string()),
                file_size: std::fs::metadata(&local.file_path).ok().map(|m| m.len()),
                bitrate_kbps: local.bitrate_kbps,
                sample_rate: local.sample_rate,
                bit_depth: local.bit_depth,
            }
        }).collect();
        self.queue_lock().next_up_song_id = None;
        self.queue_lock().next_up_copy_inserted = false;
        self.clear_queue_filter_state();
        self.queue_lock().tracks = tracks;
        self.play_queue_index(idx, true).await;
    }

    /// Append a track to the shared playback queue (A key on playlist/search
    /// pages), keeping a dedup guard and reporting through the status line.
    fn add_track_to_queue(&mut self, track: PlaybackTrack) {
        let song_id = track.song_id.clone();
        let title = track.title.clone();
        let artist = track.artist.clone();
        let mut queue = self.queue_lock();
        let already = queue.tracks.iter().any(|t| t.song_id == song_id);
        if already {
            drop(queue);
            self.set_toast(format!(
                "{}: {} - {}",
                self.lang_text("已在播放列表中", "Already in the queue"),
                title,
                artist,
            ));
            return;
        }
        queue.tracks.push(track);
        drop(queue);
        self.set_toast(format!(
            "{}: {} - {}",
            self.lang_text("已添加到播放列表", "Added to the queue"),
            title,
            artist,
        ));
    }

    fn toggle_next_up(&mut self, track: PlaybackTrack) {
        let song_id = track.song_id.clone();
        let title = track.title.clone();
        let artist = track.artist.clone();
        let mut queue = self.queue_lock();
        if queue.next_up_song_id.as_deref() == Some(&song_id) {
            queue.next_up_song_id = None;
            if queue.next_up_copy_inserted {
                queue.next_up_copy_inserted = false;
                let start = queue
                    .index
                    .map(|i| i + 1)
                    .unwrap_or(0)
                    .min(queue.tracks.len());
                if start < queue.tracks.len() {
                    if let Some(offset) = queue.tracks[start..]
                        .iter()
                        .position(|t| t.song_id == song_id)
                    {
                        queue.tracks.remove(start + offset);
                    }
                }
            }
            drop(queue);
            self.set_runtime_status(format!(
                "{}: {} - {}",
                self.lang_text("已取消下一首播放", "Removed from play next"),
                title,
                artist,
            ));
        } else {
            if queue.next_up_copy_inserted {
                let prev = queue.next_up_song_id.clone().unwrap_or_default();
                let start = queue
                    .index
                    .map(|i| i + 1)
                    .unwrap_or(0)
                    .min(queue.tracks.len());
                if start < queue.tracks.len() {
                    if let Some(offset) = queue.tracks[start..]
                        .iter()
                        .position(|t| t.song_id == prev)
                    {
                        queue.tracks.remove(start + offset);
                    }
                }
            }
            queue.next_up_copy_inserted = !queue.tracks.iter().any(|t| t.song_id == song_id);
            if queue.next_up_copy_inserted {
                let insert_at = queue
                    .index
                    .map(|i| i + 1)
                    .unwrap_or(0)
                    .min(queue.tracks.len());
                queue.tracks.insert(insert_at, track);
            }
            queue.next_up_song_id = Some(song_id);
            drop(queue);
            self.set_runtime_status(format!(
                "{}: {} - {}",
                self.lang_text("已设置为下一首播放", "Next up"),
                title,
                artist,
            ));
        }
    }

    async fn handle_login_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::F(1) => {
                self.login.set_method(LoginMethod::Qr);
                self.refresh_qr_login().await;
            }
            KeyCode::F(2) => self.login.set_method(LoginMethod::Username),
            KeyCode::F(3) => self.login.set_method(LoginMethod::Phone),
            KeyCode::Tab | KeyCode::Down => self.login.next_focus(),
            KeyCode::BackTab | KeyCode::Up => self.login.prev_focus(),
            KeyCode::Enter => self.submit_login_action().await,
            KeyCode::Backspace => self.login.pop_char(),
            KeyCode::Char('q') | KeyCode::Char('Q') => {
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
                    self.should_quit = true;
                }
            }
            KeyCode::Char(ch) => {
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
                    self.login.push_char(ch);
                }
            }
            _ => {}
        }
    }

    async fn handle_fullscreen_playback_key(&mut self, key: KeyEvent) {
        use crate::app::state::Overlay as TmOverlay;
        use crate::app::input::{Action, map_key};

        // Hardcoded Alt+I: open track detail (same as host handler)
        if key.modifiers.contains(crossterm::event::KeyModifiers::ALT)
            && matches!(key.code, crossterm::event::KeyCode::Char('i') | crossterm::event::KeyCode::Char('I'))
        {
            if let Some(track) = self.now_playing.clone() {
                let already_showing = self.track_detail.as_ref()
                    .map_or(false, |d| d.view.track.song_id == track.song_id);
                if !already_showing {
                    self.open_track_detail(track).await;
                }
            }
            return;
        }

        let fs = match self.fullscreen_state.as_mut() {
            Some(fs) => fs,
            None => return,
        };
        let action = map_key(key, fs.overlay, &fs.config, fs.playlist_search_active);

        match action {
            Action::Quit => {
                self.exit_fullscreen_playback();
            }
            Action::OpenSettingsModal => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                fs.overlay = TmOverlay::None;
                drop(fs);
                self.open_settings();
            }
            Action::TogglePlayPause => {
                self.toggle_play_pause_hotkey().await;
            }
            Action::Prev => {
                self.play_previous_hotkey().await;
            }
            Action::Next => {
                self.play_next_hotkey().await;
            }
            Action::VolumeUp => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                let v = (fs.player.volume + 0.05).min(1.0);
                fs.player.volume = v;
                drop(fs);
                self.audio_player.set_app_volume(v);
                self.config.app_volume = v;
                let _ = self.config.save();
            }
            Action::VolumeDown => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                let v = (fs.player.volume - 0.05).max(0.0);
                fs.player.volume = v;
                drop(fs);
                self.audio_player.set_app_volume(v);
                self.config.app_volume = v;
                let _ = self.config.save();
            }
            Action::ToggleRepeatMode => {
                self.playback_repeat_mode = self.playback_repeat_mode.next();
            }
            Action::ToggleFavorite => {
                self.toggle_like_hotkey().await;
            }
            Action::SeekToFraction(r) => {
                self.seek_to_ratio(r);
            }
            Action::TogglePlaylist => {
                self.toggle_queue_panel();
            }
            Action::ToggleLyricDisplay => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                fs.lyric_display_mode = match fs.lyric_display_mode {
                    crate::app::state::LyricDisplayMode::Local => crate::app::state::LyricDisplayMode::Original,
                    crate::app::state::LyricDisplayMode::Original => crate::app::state::LyricDisplayMode::Trans,
                    crate::app::state::LyricDisplayMode::Trans => crate::app::state::LyricDisplayMode::Roma,
                    crate::app::state::LyricDisplayMode::Roma => crate::app::state::LyricDisplayMode::Local,
                };
                let mode = fs.lyric_display_mode;
                fs.set_toast(match mode {
                    crate::app::state::LyricDisplayMode::Local => "本地歌词 / Local",
                    crate::app::state::LyricDisplayMode::Original => "原文 / Original",
                    crate::app::state::LyricDisplayMode::Trans => "原文+翻译 / Original+Trans",
                    crate::app::state::LyricDisplayMode::Roma => "原文+音译 / Original+Roma",
                });
                drop(fs);
                self.config.lyric_display_mode = mode;
                let _ = self.config.save();
            }
            Action::ToggleLyricsComments => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                fs.show_comments = !fs.show_comments;
            }
            Action::CloseOverlay => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                if fs.overlay == TmOverlay::RenameConfirm {
                    fs.pending_rename = None;
                    fs.overlay = TmOverlay::None;
                } else if fs.playlist_search_active {
                    // Deactivate search first
                    fs.playlist_search_active = false;
                    fs.playlist_search.clear();
                } else if fs.playlist_filter_frozen && fs.overlay == TmOverlay::Playlist {
                    // Show restore confirm dialog
                    fs.playlist_restore_confirm = true;
                } else if fs.overlay == TmOverlay::Playlist {
                    // Slide out then close
                    fs.playlist_slide_target_x = -200;
                    fs.overlay = TmOverlay::None;
                } else {
                    fs.overlay = TmOverlay::None;
                    fs.playlist_search_active = false;
                    fs.playlist_search.clear();
                }
            }
            Action::RenameTrack => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                let Some(path) = fs.playlist.current_path().cloned() else {
                    fs.set_toast("无法获取文件路径 / No file path");
                    return;
                };
                if !path.exists() {
                    fs.set_toast("文件不存在 / File not found");
                    return;
                }
                let ext = match path.extension().and_then(|s| s.to_str()) {
                    Some(e) => e.to_string(),
                    None => {
                        fs.set_toast("无法获取文件扩展名 / No file extension");
                        return;
                    }
                };
                let track = &fs.player.track;
                let composer_separator = self.config.rename_multi_value_separator.clone();
                let composers = crate::data::metadata::read_composers(&path);
                fs.pending_rename = Some(crate::app::state::PendingRenameInfo {
                    path,
                    extension: ext,
                    title: if track.title == "Unknown" { String::new() } else { track.title.clone() },
                    artist: if track.artist == "Unknown" { String::new() } else { track.artist.clone() },
                    track_number: track.track_number,
                    selected_row: 0,
                    custom_text: String::from("{title}"),
                    composers,
                    composer_separator,
                });
                fs.overlay = TmOverlay::RenameConfirm;
            }
            Action::RenameChar(c) => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                if fs.overlay != TmOverlay::RenameConfirm {
                    return;
                }
                let Some(ref mut info) = fs.pending_rename else {
                    return;
                };
                if info.selected_row == 3 {
                    info.custom_text.push(c);
                } else if info.selected_row == 4 {
                    info.composer_separator.push(c);
                } else if c == 'y' || c == 'Y' {
                    drop(fs);
                    self.do_rename_file_from_fullscreen().await;
                } else if c == 'n' || c == 'N' {
                    let fs = self.fullscreen_state.as_mut().unwrap();
                    fs.pending_rename = None;
                    fs.overlay = TmOverlay::None;
                }
            }
            Action::RenameBackspace => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                if fs.overlay == TmOverlay::RenameConfirm {
                    if let Some(ref mut info) = fs.pending_rename {
                        if info.selected_row == 3 {
                            info.custom_text.pop();
                        } else if info.selected_row == 4 {
                            info.composer_separator.pop();
                        }
                    }
                }
            }
            Action::Confirm => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                if fs.overlay == TmOverlay::RenameConfirm {
                    drop(fs);
                    self.do_rename_file_from_fullscreen().await;
                } else if fs.overlay == TmOverlay::Playlist {
                    if fs.playlist_search_active {
                        // Apply search filter
                        fs.apply_playlist_filter();
                        fs.playlist_search_active = false;
                    } else if fs.playlist_restore_confirm {
                        // Restore full playlist
                        fs.restore_playlist_filter();
                    } else {
                        // Play selected track
                        let selected = fs.playlist_view.selected;
                        let queue_idx = if !fs.playlist_filter_frozen {
                            selected
                        } else if selected < fs.playlist_filter_indices.len() {
                            fs.playlist_filter_indices[selected]
                        } else {
                            selected
                        };
                        fs.overlay = TmOverlay::None;
                        drop(fs);
                        self.play_queue_index(queue_idx, false).await;
                    }
                }
            }
            Action::PlaylistUp => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                fs.playlist_view.move_up();
            }
            Action::PlaylistDown => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                fs.playlist_view.move_down();
            }
            Action::PlaylistPageUp => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                let page = 10.min(fs.playlist_view.items.len());
                fs.playlist_view.selected = fs.playlist_view.selected.saturating_sub(page);
            }
            Action::PlaylistPageDown => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                let page = 10.min(fs.playlist_view.items.len());
                fs.playlist_view.selected = (fs.playlist_view.selected + page)
                    .min(fs.playlist_view.items.len().saturating_sub(1));
            }
            Action::PlaylistJumpFirst => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                fs.playlist_view.selected = 0;
            }
            Action::PlaylistJumpLast => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                fs.playlist_view.selected = fs.playlist_view.items.len().saturating_sub(1);
            }
            Action::PlaylistSearchChar(c) => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                fs.playlist_search.push(c);
            }
            Action::PlaylistSearchClear => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                fs.playlist_search.pop();
            }
            Action::ActivatePlaylistSearch => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                fs.playlist_search_active = true;
                fs.playlist_search.clear();
            }
            Action::PlaylistSearchDeactivate => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                fs.playlist_search_active = false;
                fs.playlist_search.clear();
            }
            Action::OpenEqModal => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                if fs.overlay == TmOverlay::EqModal {
                    fs.overlay = TmOverlay::None;
                } else {
                    fs.overlay = TmOverlay::EqModal;
                    fs.eq_selected = 0;
                }
            }
            Action::EqResetDefault => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                if fs.overlay == TmOverlay::EqModal {
                    fs.eq = crate::app::state::EqSettings::default();
                    fs.eq_selected = 0;
                    self.sync_eq_from_fullscreen();
                }
            }
            Action::EqSetBandDb { band, db } => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                if fs.overlay == TmOverlay::EqModal {
                    let idx = band.min(crate::app::state::EQ_BANDS.saturating_sub(1));
                    fs.eq_selected = idx;
                    if idx < crate::app::state::EQ_BANDS {
                        fs.eq.bands_db[idx] = db.clamp(-12.0, 12.0);
                    }
                    self.sync_eq_from_fullscreen();
                }
            }
            Action::ModalUp => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                if fs.overlay == TmOverlay::EqModal {
                    if fs.eq_selected < crate::app::state::EQ_BANDS {
                        let v = fs.eq.bands_db[fs.eq_selected];
                        fs.eq.bands_db[fs.eq_selected] = (v + 1.0).clamp(-12.0, 12.0);
                    }
                    self.sync_eq_from_fullscreen();
                } else if fs.overlay == TmOverlay::RenameConfirm {
                    if let Some(ref mut info) = fs.pending_rename {
                        info.selected_row = if info.selected_row == 0 {
                            4
                        } else {
                            info.selected_row - 1
                        };
                    }
                } else {
                    let fs = self.fullscreen_state.as_mut().unwrap();
                    fs.playlist_view.move_up();
                }
            }
            Action::ModalDown => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                if fs.overlay == TmOverlay::EqModal {
                    if fs.eq_selected < crate::app::state::EQ_BANDS {
                        let v = fs.eq.bands_db[fs.eq_selected];
                        fs.eq.bands_db[fs.eq_selected] = (v - 1.0).clamp(-12.0, 12.0);
                    }
                    self.sync_eq_from_fullscreen();
                } else if fs.overlay == TmOverlay::RenameConfirm {
                    if let Some(ref mut info) = fs.pending_rename {
                        info.selected_row = (info.selected_row + 1) % 5;
                    }
                } else {
                    let fs = self.fullscreen_state.as_mut().unwrap();
                    fs.playlist_view.move_down();
                }
            }
            Action::ModalLeft => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                if fs.overlay == TmOverlay::EqModal {
                    let count = crate::app::state::EQ_BANDS;
                    if fs.eq_selected == 0 {
                        fs.eq_selected = count - 1;
                    } else {
                        fs.eq_selected -= 1;
                    }
                } else {
                    let fs = self.fullscreen_state.as_mut().unwrap();
                    let page = 10.min(fs.playlist_view.items.len());
                    fs.playlist_view.selected = fs.playlist_view.selected.saturating_sub(page);
                }
            }
            Action::ModalRight => {
                let fs = self.fullscreen_state.as_mut().unwrap();
                if fs.overlay == TmOverlay::EqModal {
                    let count = crate::app::state::EQ_BANDS;
                    fs.eq_selected = (fs.eq_selected + 1) % count;
                } else {
                    let fs = self.fullscreen_state.as_mut().unwrap();
                    let page = 10.min(fs.playlist_view.items.len());
                    fs.playlist_view.selected = (fs.playlist_view.selected + page)
                        .min(fs.playlist_view.items.len().saturating_sub(1));
                }
            }
            Action::OpenTrackDetail => {
                if let Some(track) = self.now_playing.clone() {
                    self.open_track_detail(track).await;
                }
            }
            Action::DownloadCurrentSong => {
                self.download_current_song().await;
            }
            Action::CloudMatchOrUploadCurrent => {
                self.handle_home_cloud_action().await;
            }
            Action::SaveMetadata => {
                self.start_save_metadata_workflow(None).await;
            }
            Action::ToggleSaveField => {
                self.toggle_save_metadata_field();
            }
            Action::CancelSave => {
                self.cancel_save_metadata();
            }
            _ => {}
        }
    }

    fn sync_eq_from_fullscreen(&mut self) {
        let eq = self.fullscreen_state.as_ref().map(|fs| fs.eq.clone()).unwrap_or_default();
        self.config.eq_bands_db = eq.bands_db;
        let _ = self.config.save();
        let _ = self.audio_player.set_eq(eq);
    }

    pub fn enter_fullscreen_playback(&mut self) {
        if self.fullscreen_transition.is_some() {
            return;
        }
        self.fullscreen_previous_page = self.page;
        let mut state = crate::ui::fullscreen_state::TmplayerUiState::new(
            self.config.clone(),
            self.theme,
            self.config.language,
            self.queue.clone(),
        );
        // Initialize fullscreen volume bar from this app's own volume.
        state.player.volume = self.audio_player.app_volume();
        self.fullscreen_state = Some(state);
        self.fullscreen_transition = Some(FullscreenTransition {
            opening: true,
            started_at: Instant::now(),
        });
    }

    pub fn exit_fullscreen_playback(&mut self) {
        if self.fullscreen_transition.is_some() {
            return;
        }
        self.page = self.fullscreen_previous_page;
        // 全屏期间封面可能才被写入 now_playing/队列槽位，而折叠栏与
        // 播放列表面板的 song_id 锁是在封面到达前设定的；重置后下一帧
        // refresh_* 会按当前封面重新加载。
        self.player_bar_cover_song_id = None;
        self.player_bar_cover_loaded_bytes = false;
        self.queue_panel_cover_song_id = None;
        self.queue_panel_cover_loaded_bytes = false;
        self.fullscreen_transition = Some(FullscreenTransition {
            opening: false,
            started_at: Instant::now(),
        });
    }

    async fn do_rename_file_from_fullscreen(&mut self) {
        use std::fs;

        let info = {
            let fs = self.fullscreen_state.as_mut().unwrap();
            fs.pending_rename.take()
        };
        let Some(info) = info else {
            if let Some(fs) = self.fullscreen_state.as_mut() {
                fs.pending_rename = None;
                fs.overlay = crate::app::state::Overlay::None;
            }
            return;
        };

        let new_name = info.new_filename();
        let old_path = &info.path;
        let parent = old_path.parent().unwrap_or(std::path::Path::new(""));
        let new_path = parent.join(&new_name);

        let close_and_toast = |fs: &mut crate::ui::fullscreen_state::TmplayerUiState, msg: String| {
            fs.pending_rename = None;
            fs.overlay = crate::app::state::Overlay::None;
            fs.set_toast(msg);
        };

        if new_path == *old_path {
            if let Some(fs) = self.fullscreen_state.as_mut() {
                close_and_toast(fs, "文件名未变化 / Filename unchanged".to_string());
            }
            return;
        }

        let final_path = if new_path.exists() {
            let stem = new_path.file_stem().and_then(|s| s.to_str()).unwrap_or("_").to_string();
            let ext = &info.extension;
            let mut counter = 1;
            loop {
                let alt = parent.join(format!("{} ({}).{}", stem, counter, ext));
                if !alt.exists() {
                    break alt;
                }
                counter += 1;
            }
        } else {
            new_path
        };

        // Rename the audio file
        let result = fs::rename(old_path, &final_path);

        let new_lrc: Option<std::path::PathBuf> = if result.is_ok() {
            // Rename a related sidecar lrc if present (best-effort, ignore failure).
            let old_lrc = crate::local_library::find_lrc_path(old_path);
            if let Some(old_lrc) = old_lrc {
                let base_new_lrc = {
                    let in_sub = old_lrc.parent().and_then(|p| {
                        if p.file_name().and_then(|s| s.to_str()) == Some("lrc") {
                            p.parent()
                        } else {
                            None
                        }
                    });
                    if let Some(lrc_dir) = in_sub {
                        let new_stem = final_path.file_stem().and_then(|s| s.to_str()).unwrap_or("_");
                        lrc_dir.join("lrc").join(format!("{new_stem}.lrc"))
                    } else {
                        final_path.with_extension("lrc")
                    }
                };
                let new_lrc = if base_new_lrc.exists() {
                    let stem = base_new_lrc.file_stem().and_then(|s| s.to_str()).unwrap_or("_").to_string();
                    let mut counter = 1;
                    loop {
                        let alt = base_new_lrc.with_file_name(format!("{} ({}).lrc", stem, counter));
                        if !alt.exists() {
                            break alt;
                        }
                        counter += 1;
                    }
                } else {
                    base_new_lrc
                };
                let _ = fs::rename(&old_lrc, &new_lrc);
                Some(new_lrc)
            } else {
                None
            }
        } else {
            None
        };

        match result {
            Ok(()) => {
                // -- Sync fullscreen mirror --
                if let Some(fs) = self.fullscreen_state.as_mut() {
                    for item in fs.playlist.items.iter_mut() {
                        if item.path == *old_path {
                            item.path = final_path.clone();
                        }
                    }
                    for item in fs.playlist_view.items.iter_mut() {
                        if item.path == *old_path {
                            item.path = final_path.clone();
                        }
                    }
                    if let Some(backup) = fs.playlist_full_backup.as_mut() {
                        for item in backup.items.iter_mut() {
                            if item.path == *old_path {
                                item.path = final_path.clone();
                            }
                        }
                    }
                    if let Some(ref mut next_up) = fs.next_up_path {
                        if *next_up == *old_path {
                            *next_up = final_path.clone();
                        }
                    }
                }

                // -- Sync shared queue --
                {
                    let mut queue = self.queue_lock();
                    for track in queue.tracks.iter_mut() {
                        if track.file_path.as_deref() == Some(old_path.as_path()) {
                            track.file_path = Some(final_path.clone());
                            track.file_name = final_path.file_name().map(|n| n.to_string_lossy().to_string());
                            track.file_size = fs::metadata(&final_path).ok().map(|m| m.len());
                        }
                    }
                    for track in queue.filter_backup.iter_mut() {
                        if track.file_path.as_deref() == Some(old_path.as_path()) {
                            track.file_path = Some(final_path.clone());
                            track.file_name = final_path.file_name().map(|n| n.to_string_lossy().to_string());
                            track.file_size = fs::metadata(&final_path).ok().map(|m| m.len());
                        }
                    }
                }

                // -- Sync now_playing --
                if let Some(track) = self.now_playing.as_mut() {
                    if track.file_path.as_deref() == Some(old_path.as_path()) {
                        track.file_path = Some(final_path.clone());
                        track.file_name = final_path.file_name().map(|n| n.to_string_lossy().to_string());
                        track.file_size = fs::metadata(&final_path).ok().map(|m| m.len());
                        track.lrc_path = new_lrc.clone();
                    }
                }

                // -- Sync local library (memory + cache) --
                for track in self.local_library.library.tracks.iter_mut() {
                    if track.file_path == *old_path {
                        track.file_path = final_path.clone();
                        if let Some(ref mut lp) = track.lrc_path {
                            if let Some(ref nl) = new_lrc {
                                *lp = nl.clone();
                            }
                        }
                    }
                }
                self.local_library
                    .library
                    .rename_cache_entry(old_path, &final_path);

                // -- Sync downloaded_songs.json --
                {
                    let mut changed = false;
                    let old_str = old_path.to_string_lossy().to_string();
                    let new_str = final_path.to_string_lossy().to_string();
                    for entry in self.downloaded_songs.values_mut() {
                        if entry.path == old_str {
                            entry.path = new_str.clone();
                            changed = true;
                        }
                    }
                    if changed {
                        self.save_downloaded_songs();
                    }
                }

                let name = final_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                if let Some(fs) = self.fullscreen_state.as_mut() {
                    close_and_toast(fs, format!("重命名成功 / Renamed: {name}"));
                }
            }
            Err(e) => {
                if let Some(fs) = self.fullscreen_state.as_mut() {
                    close_and_toast(fs, format!("重命名失败 / Rename failed: {e}"));
                }
            }
        }
    }

    pub fn tick_fullscreen_transition(&mut self) {
        let Some(t) = self.fullscreen_transition.as_ref() else {
            return;
        };
        if t.started_at.elapsed().as_secs_f32() < FULLSCREEN_TRANSITION_SECS {
            return;
        }
        if t.opening {
            self.page = Page::FullscreenPlayback;
        } else {
            self.fullscreen_state = None;
            // 关闭过渡期间折叠栏/播放列表面板的 kitty 图片传输会被过渡遮罩
            // 覆盖掉（占位符单元被改写、传输未 flush），而 protocol 内部已标记
            // "已传输" → 之后只写占位符不再重传，封面永久空白。过渡结束后在
            // 干净帧上强制用新 protocol id 重传。
            self.player_bar_cover.protocol = None;
            self.player_bar_cover.size = Size::ZERO;
            self.queue_panel_cover.protocol = None;
            self.queue_panel_cover.size = Size::ZERO;
            crate::ui::bump_cover_force_retx();
        }
        self.fullscreen_transition = None;
    }

    pub fn tick_fullscreen_state(&mut self) {
        if self.fullscreen_state.is_none() {
            return;
        }

        // Extract all needed data before mutable borrow of fullscreen_state
        let config_sig = (
            self.config.lyric_display_mode,
            self.config.visualize,
            self.config.language,
            self.config.graphics_protocol,
            self.config.transparent_background,
            self.config.lyrics_area_ratio,
            self.config.bar_number,
            self.config.bars_gap,
            self.config.super_smooth_bar,
            self.config.bar_channels,
            self.config.album_border,
        );
        let theme = self.theme;
        let bars = self.main_cava_bars.clone();

        // Build snapshot while we still have immutable access to self
        let now_playing_in_cloud = self
            .now_playing_online_song_id()
            .map_or(false, |id| self.cloud_song_ids.contains(&id));
        // Only deep-clone the whole track (incl. lyrics) when the sync signature
        // changed; the steady-state frame just hands over the identity fields
        // (is_local/cover Arc/file_path/song_id) that sync reads every frame.
        let need_full_clone = match (&self.now_playing, self.fullscreen_state.as_ref()) {
            (Some(track), Some(fs)) => fs.needs_track_reclone(track, self.lyrics_generation),
            _ => true,
        };
        let now_playing = if need_full_clone {
            self.now_playing.clone()
        } else {
            self.now_playing.as_ref().map(|t| PlaybackTrack {
                song_id: t.song_id.clone(),
                title: String::new(),
                artist: String::new(),
                album: String::new(),
                duration_ms: 0,
                cover_url: t.cover_url.clone(),
                cover: t.cover.clone(),
                lyrics: None,
                is_local: t.is_local,
                file_path: t.file_path.clone(),
                lrc_path: t.lrc_path.clone(),
                file_name: t.file_name.clone(),
                file_size: t.file_size,
                bitrate_kbps: t.bitrate_kbps,
                sample_rate: t.sample_rate,
                bit_depth: t.bit_depth,
            })
        };
        let snapshot = FullscreenPlaybackSnapshot {
            now_playing,
            now_playing_liked: self.now_playing_liked,
            now_playing_in_cloud,
            state: self.playback_state,
            repeat_mode: self.playback_repeat_mode,
            position: self.audio_player.position(),
            lyrics_generation: self.lyrics_generation,
        };

        // Now take mutable borrow
        let fs = self.fullscreen_state.as_mut().unwrap();

        // --- Fix 2: Volume cached in TmplayerUiState, updated only on VolumeUp/VolumeDown ---

        // --- Fix 3: Only sync config when relevant fields change ---
        if fs.config_signature != config_sig {
            fs.config = self.config.clone();
            fs.config_signature = config_sig;
        }
        fs.theme = theme;

        // --- Fix 11: Expire fullscreen toast (1500ms) ---
        if let Some((_, at)) = &fs.toast {
            if std::time::Instant::now().duration_since(*at) > std::time::Duration::from_millis(1500) {
                fs.toast = None;
            }
        }

        // --- Fix 12: Spectrum smoothing ---
        let smoothed = fs.spectrum_bar_smoother.apply(&bars);
        fs.spectrum.bars = smoothed;

        // Populate stereo data for oscilloscope from mono cava bars
        // Interpolate source bars to 64-element stereo arrays
        let src_len = fs.spectrum.bars.len().max(1);
        for i in 0..64usize {
            let idx = (i as f32 * src_len as f32 / 64.0) as usize;
            let idx = idx.min(src_len - 1);
            let val = fs.spectrum.bars[idx];
            fs.spectrum.stereo_left[i] = val;
            fs.spectrum.stereo_right[i] = val;
        }

        // Advance oscilloscope phases for animation
        let dt = 1.0 / 60.0;
        crate::ui::fullscreen::osc_advance_phases(&mut fs.spectrum.osc_phase_left, dt);
        crate::ui::fullscreen::osc_advance_phases(&mut fs.spectrum.osc_phase_right, dt);

        // Minimal sync: only player state + cover hash change detection
        fs.sync_from_parts_minimal(&snapshot);
    }

    async fn handle_home_key(&mut self, key: KeyEvent) {
        if self.home_sidebar.local_delete_confirm.is_some() {
            match key.code {
                KeyCode::Enter => self.confirm_delete_local_dir(),
                KeyCode::Esc => self.home_sidebar.local_delete_confirm = None,
                _ => {}
            }
            return;
        }
        if self.home_sidebar.collected_unsubscribe_confirm.is_some() {
            match key.code {
                KeyCode::Enter => {
                    self.confirm_unsubscribe_collected_playlist().await;
                }
                KeyCode::Esc => self.home_sidebar.collected_unsubscribe_confirm = None,
                _ => {}
            }
            return;
        }
        if self.home_sidebar.pin_confirm.is_some() {
            match key.code {
                KeyCode::Enter => self.confirm_add_pinned_tile(),
                KeyCode::Esc => {
                    self.home_sidebar.pin_confirm = None;
                    self.home_sidebar.pin_name_buf = None;
                }
                KeyCode::Char(c) => {
                    if let Some(ref mut buf) = self.home_sidebar.pin_name_buf {
                        buf.push(c);
                    }
                }
                KeyCode::Backspace => {
                    if let Some(ref mut buf) = self.home_sidebar.pin_name_buf {
                        buf.pop();
                    }
                }
                _ => {}
            }
            return;
        }
        if self.home.delete_confirm.is_some() {
            match key.code {
                KeyCode::Enter => self.confirm_delete_pinned_tile(),
                KeyCode::Esc => self.home.delete_confirm = None,
                _ => {}
            }
            return;
        }
        if self.home.collect_confirm.is_some() {
            match key.code {
                KeyCode::Enter => {
                    self.confirm_collect_home_tile().await;
                }
                KeyCode::Esc => self.home.collect_confirm = None,
                _ => {}
            }
            return;
        }
        if self.home_sidebar.expanded
            && keybind_matches(&self.config.keybind_delete_local_dir, key)
            && self.home_sidebar.focused_section == HomeSidebarSection::LocalLibrary
            && self.home_sidebar.adding_local_dir.is_none()
        {
            let idx = self.home_sidebar.focused_index;
            if idx >= 1 && idx <= self.home_sidebar.local_dirs.len() {
                let dir = self.home_sidebar.local_dirs[idx - 1].clone();
                self.home_sidebar.local_delete_confirm = Some(dir);
                self.home_sidebar.status_line = self
                    .lang_text(
                        "按 Enter 确认删除目录（主页对应块一并移除），Esc 取消",
                        "Press Enter to remove dir (and its home tile), Esc to cancel",
                    )
                    .to_string();
            }
            return;
        }
        if self.home_sidebar.expanded
            && keybind_matches(&self.config.keybind_delete_local_dir, key)
            && self.home_sidebar.focused_section == HomeSidebarSection::Collected
        {
            let idx = self.home_sidebar.focused_index;
            let Some(item) = self.home_sidebar.collected_playlists.get(idx).cloned() else {
                self.home_sidebar.status_line = self
                    .lang_text(
                        "该行无法取消收藏",
                        "This row cannot be unsubscribed",
                    )
                    .to_string();
                return;
            };
            if item.id.is_none() {
                self.home_sidebar.status_line = self
                    .lang_text(
                        "当前歌单缺少 ID，无法取消收藏",
                        "The selected playlist has no ID",
                    )
                    .to_string();
                return;
            }
            self.home_sidebar.collected_unsubscribe_confirm = Some(idx);
            self.home_sidebar.status_line = self
                .lang_text(
                    "按 Enter 确认取消收藏（主页对应块一并移除），Esc 取消",
                    "Press Enter to unsubscribe (and remove its home tile), Esc to cancel",
                )
                .to_string();
            return;
        }
        if self.home_sidebar.expanded
            && keybind_matches(&self.config.keybind_add_local_dir, key)
            && self.home_sidebar.adding_local_dir.is_none()
        {
            self.prepare_sidebar_pin();
            return;
        }
        if self.home_sidebar.expanded {
            if key.modifiers.contains(KeyModifiers::CONTROL) {
                match key.code {
                    KeyCode::Up => {
                        self.home_sidebar.switch_section_prev();
                        return;
                    }
                    KeyCode::Down => {
                        self.home_sidebar.switch_section_next();
                        return;
                    }
                    _ => {}
                }
            }

            match key.code {
                KeyCode::Esc => {
                    if self.home_sidebar.adding_local_dir.is_some() {
                        self.home_sidebar.adding_local_dir = None;
                    } else {
                        self.home_sidebar.expanded = false;
                    }
                }
                KeyCode::Up | KeyCode::BackTab => {
                    if self.home_sidebar.focused_section == HomeSidebarSection::LocalLibrary
                        && self.home_sidebar.adding_local_dir.is_some()
                    {
                        self.home_sidebar.adding_local_dir = None;
                    }
                    self.home_sidebar.focus_prev();
                }
                KeyCode::Down | KeyCode::Tab => self.home_sidebar.focus_next(),
                KeyCode::Enter => {
                    if self.home_sidebar.focused_section == HomeSidebarSection::LocalLibrary {
                        if let Some(buf) = self.home_sidebar.adding_local_dir.take() {
                            let trimmed = buf.trim().to_string();
                            if !trimmed.is_empty()
                                && !self.home_sidebar.local_dirs.contains(&trimmed)
                            {
                                let path = std::path::Path::new(&trimmed);
                                if !path.is_dir() {
                                    self.home_sidebar.status_line = self
                                        .lang_text("路径不存在或不是目录", "Path does not exist or is not a directory")
                                        .to_string();
                                } else {
                                    let count = self.count_songs_in_dir(path);
                                    if count > 0 {
                                        self.home_sidebar.local_dirs.push(trimmed.clone());
                                        self.home_sidebar.local_dir_counts.insert(trimmed.clone(), count);
                                        self.config.local_library_dirs = self.home_sidebar.local_dirs.clone();
                                        let _ = self.config.save();
                                        self.rebuild_home_pinned_tiles();
                                    } else {
                                        self.home_sidebar.status_line = self
                                            .lang_text("该目录下没有找到支持的音频文件", "No supported audio files found in this directory")
                                            .to_string();
                                    }
                                }
                            }
                        } else {
                            let idx = self.home_sidebar.focused_index;
                            let dirs_len = self.home_sidebar.local_dirs.len();
                            if idx == 0 {
                                self.home_sidebar.expanded = false;
                                self.page = Page::LocalLibrary;
                                self.scan_all_local_dirs().await;
                            } else if idx <= dirs_len {
                                let dir = self.home_sidebar.local_dirs[idx - 1].clone();
                                self.home_sidebar.expanded = false;
                                self.page = Page::LocalLibrary;
                                self.scan_local_library_dir(std::path::PathBuf::from(dir)).await;
                            } else {
                                self.home_sidebar.adding_local_dir = Some(String::new());
                            }
                        }
                    } else {
                        self.open_focused_home_sidebar_playlist().await;
                    }
                }
                KeyCode::Char(c) => {
                    if self.home_sidebar.focused_section == HomeSidebarSection::LocalLibrary
                        && self.home_sidebar.adding_local_dir.is_some()
                    {
                        if let Some(ref mut buf) = self.home_sidebar.adding_local_dir {
                            buf.push(c);
                        }
                    }
                }
                KeyCode::Backspace => {
                    if let Some(ref mut buf) = self.home_sidebar.adding_local_dir {
                        buf.pop();
                    }
                }
                _ => {}
            }
            return;
        }

        match key.code {
            KeyCode::Tab => self.home.focus_next(),
            KeyCode::BackTab => self.home.focus_prev(),
            KeyCode::Left => self.home.focus_left(),
            KeyCode::Right => self.home.focus_right(),
            KeyCode::Up => self.home.focus_up(),
            KeyCode::Down => self.home.focus_down(),
            KeyCode::Enter => self.enter_home_tile().await,
            KeyCode::Char('r') | KeyCode::Char('R') => {
                if !keybind_matches(&self.config.keybind_list_refresh, key) {
                    return;
                }
                self.home.status_line = self.lang_text("正在刷新...", "Refreshing...").to_string();
                match self.config.home_recommend_scheme {
                    HomeRecommendScheme::Fixed => {}
                    HomeRecommendScheme::Personalized | HomeRecommendScheme::Toplist => {
                        const MAX_HOME_RECOMMEND_OFFSET: usize = 24 * 500;
                        self.home_recommend_offset =
                            (self.home_recommend_offset + 24) % MAX_HOME_RECOMMEND_OFFSET;
                    }
                    HomeRecommendScheme::HighQuality => {}
                }
                let _ = self.load_home_recommendations().await;
            }
            KeyCode::Char(c) => {
                if keybind_matches(&self.config.keybind_pin_home_tile, key) {
                    self.move_pinned_tile_to_front();
                    return;
                }
                if keybind_matches(&self.config.keybind_collect_home_tile, key) {
                    self.start_collect_home_tile().await;
                    return;
                }
                if (c == 'd' || c == 'D')
                    && keybind_matches(&self.config.keybind_delete_local_dir, key)
                {
                    self.start_delete_pinned_tile();
                }
            }
            _ => {}
        }
    }

    async fn handle_playlist_key(&mut self, key: KeyEvent) {
        if self.cloud_match.active {
            self.handle_cloud_match_key(key).await;
            return;
        }
        if self.playlist.collect_confirm {
            match key.code {
                KeyCode::Enter => self.confirm_collect_playlist().await,
                KeyCode::Esc => self.playlist.collect_confirm = false,
                _ => {}
            }
            return;
        }
        if let Some(idx) = self.playlist.delete_confirm {
            match key.code {
                KeyCode::Enter => self.confirm_delete_playlist_track().await,
                KeyCode::Esc => self.playlist.delete_confirm = None,
                _ => {}
            }
            return;
        }
        if self.playlist.id.as_deref() == Some(CLOUD_DISK_PLAYLIST_ID)
            && keybind_matches(&self.config.keybind_cloud_song_match, key)
        {
            if let Some(track) = self.playlist.tracks.get(self.playlist.focused_idx) {
                if let Some(playback) = PlaybackTrack::from_playlist_track(track) {
                    self.u_choice = Some(UChoice {
                        target: UTarget::Cloud(UCloudTarget { track: playback }),
                        focused: 0,
                    });
                }
            }
            return;
        }
        if keybind_matches(&self.config.keybind_open_track_detail, key) {
            if let Some(track) = self.playlist.tracks.get(self.playlist.focused_idx) {
                if let Some(playback) = PlaybackTrack::from_playlist_track(track) {
                    self.open_track_detail(playback).await;
                }
            }
            return;
        }
        if keybind_matches(&self.config.keybind_collect_home_tile, key) {
            self.start_collect_playlist().await;
            return;
        }
        if keybind_matches(&self.config.keybind_toggle_like_list_row, key) {
            if let Some(track) = self.playlist.tracks.get(self.playlist.focused_idx) {
                if track.kind == PlaylistTrackKind::Song {
                    if let Some(id) = track.id.clone() {
                        self.toggle_like_song_id(id).await;
                    }
                }
            }
            return;
        }
        match key.code {
            KeyCode::Up | KeyCode::BackTab => {
                let _ = self.playlist.focus_prev();
            }
            KeyCode::Down | KeyCode::Tab => {
                let _ = self.playlist.focus_next();
            }
            KeyCode::PageDown | KeyCode::Right => {
                let _ = self.playlist.page_down();
            }
            KeyCode::PageUp | KeyCode::Left => {
                let _ = self.playlist.page_up();
            }
            KeyCode::Home => {
                let _ = self.playlist.focus_first();
            }
            KeyCode::End => {
                let _ = self.playlist.focus_last();
            }
            KeyCode::Enter => self.play_focused_playlist_track().await,
            KeyCode::Char('n') | KeyCode::Char('N') => {
                if !keybind_matches(&self.config.keybind_list_next_up, key) {
                    return;
                }
                if let Some(track) = self.playlist.tracks.get(self.playlist.focused_idx) {
                    if track.kind == PlaylistTrackKind::Song {
                        if let Some(playback) = PlaybackTrack::from_playlist_track(track) {
                            self.toggle_next_up(playback);
                        }
                    }
                }
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                if !keybind_matches(&self.config.keybind_list_add_to_queue, key) {
                    return;
                }
                if let Some(track) = self.playlist.tracks.get(self.playlist.focused_idx) {
                    if track.kind == PlaylistTrackKind::Song {
                        if let Some(playback) = PlaybackTrack::from_playlist_track(track) {
                            self.add_track_to_queue(playback);
                        }
                    }
                }
            }
            KeyCode::Char('s') | KeyCode::Char('S') => {
                if keybind_matches(&self.config.keybind_list_sort, key) {
                    self.cycle_list_sort();
                }
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                if !keybind_matches(&self.config.keybind_list_refresh, key) {
                    return;
                }
                eprintln!(
                    "[R-DEBUG] page=playlist id={:?} online={} cloud={}",
                    self.playlist.id,
                    self.playlist.is_online_playlist,
                    self.playlist.id.as_deref() == Some(CLOUD_DISK_PLAYLIST_ID)
                );
                if self.playlist.id.as_deref() == Some(CLOUD_DISK_PLAYLIST_ID) {
                    self.start_cloud_disk_fetch(true);
                } else if self.playlist.is_online_playlist {
                    if let Some(id) = self.playlist.id.clone() {
                        if let Err(err) = self.refresh_online_playlist(&id).await {
                            self.home.status_line = format!(
                                "{}: {}",
                                self.lang_text("刷新歌单失败", "Failed to refresh playlist"),
                                err
                            );
                        }
                    }
                }
            }
            KeyCode::Char('d') | KeyCode::Char('D') => {
                if keybind_matches(&self.config.keybind_delete_local_dir, key) {
                    let is_cloud =
                        self.playlist.id.as_deref() == Some(CLOUD_DISK_PLAYLIST_ID);
                    let is_user = self.playlist.is_user_playlist;
                    if (is_cloud || is_user)
                        && self.playlist.focused_idx < self.playlist.tracks.len()
                    {
                        self.playlist.delete_confirm = Some(self.playlist.focused_idx);
                    }
                }
            }
            KeyCode::Esc => {
                if !self.playlist.filter_query.is_empty() {
                    // Search was scoped to this playlist: Esc first clears the
                    // filter and returns to the full playlist (not exit).
                    self.playlist.filter_query.clear();
let flags = self.playlist_sort_flags(&self.playlist.all_tracks);
                    self.playlist.apply_sort(self.playlist.sort_mode, self.playlist.sort_direction, &flags);
                    return;
                }
                if let Some(snapshot) = self.playlist_section_return_snapshot.take() {
                    self.playlist = snapshot;
                    return;
                }
                self.page = match self.playlist_return_page {
                    Page::Author => Page::Author,
                    Page::Search => Page::Search,
                    _ => Page::Home,
                };
            }
            _ => {}
        }
    }

    async fn handle_author_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Tab => {
                let _ = self.author.focus_next();
            }
            KeyCode::BackTab => {
                let _ = self.author.focus_prev();
            }
            KeyCode::Left => self.author.focus_left(),
            KeyCode::Right => self.author.focus_right(),
            KeyCode::Up => {
                let _ = self.author.focus_up();
            }
            KeyCode::Down => {
                let _ = self.author.focus_down();
            }
            KeyCode::Enter => self.play_focused_author_tile().await,
            KeyCode::Esc => {
                self.page = Page::Search;
            }
            _ => {}
        }
    }

    async fn handle_track_detail_key(&mut self, key: KeyEvent) {
        if self.cloud_match.active && self.cloud_match_above_detail {
            self.handle_cloud_match_key(key).await;
            return;
        }
        let confirm_active = self.track_detail.as_ref().is_some_and(|d| d.delete_confirm);
        if confirm_active {
            match key.code {
                KeyCode::Enter => {
                    self.confirm_delete_track_detail().await;
                }
                KeyCode::Esc => {
                    if let Some(ref mut d) = self.track_detail {
                        d.delete_confirm = false;
                    }
                }
                _ => {}
            }
            return;
        }

        if keybind_matches("Alt+D", key) {
            let deletable = self.track_detail.as_ref().map(|d| {
                d.view.track.is_local || self.cloud_song_ids.contains(&d.view.track.song_id)
            }).unwrap_or(false);
            if deletable {
                if let Some(ref mut d) = self.track_detail {
                    d.delete_confirm = true;
                }
            } else {
                self.set_toast(
                    self.lang_text("仅支持删除云盘或本地音乐", "Only cloud disk or local tracks can be deleted")
                        .to_string(),
                );
            }
            return;
        }

        if keybind_matches(&self.config.keybind_toggle_like_collapsed, key) {
            if let Some(sid) = self.track_detail.as_ref().map(|d| d.view.track.song_id.clone()) {
                self.toggle_like_song_id(sid).await;
            }
            return;
        }
        if keybind_matches(&self.config.keybind_cloud_song_match, key) {
            if let Some(d) = self.track_detail.as_ref() {
                let track = d.view.track.clone();
                if self.cloud_song_ids.contains(&track.song_id) {
                    if self.save_metadata_active {
                        self.save_metadata_active = false;
                        self.save_metadata_pending_save = None;
                        self.save_metadata_matched_online_id = None;
                        self.save_metadata_picked_item = None;
                        self.save_metadata_phase = SaveMetadataPhase::SourceSelect;
                    }
                    if self.cloud_match.active {
                        self.cloud_match.active = false;
                    }
                    self.u_choice = Some(UChoice {
                        target: UTarget::Cloud(UCloudTarget { track }),
                        focused: 0,
                    });
                } else {
                    self.set_toast(self.lang_text(
                        "该歌曲无云盘操作",
                        "No cloud action available for this song",
                    ));
                }
            }
            return;
        }
        match key.code {
            KeyCode::Char('i') | KeyCode::Char('I') | KeyCode::Esc => {
                self.track_detail = None;
            }
            KeyCode::Up | KeyCode::BackTab => {
                let in_lyrics = self.track_detail.as_ref().is_some_and(|d| {
                    d.view.view_tab == crate::track_detail::TrackDetailTab::Lyrics
                });
                if in_lyrics {
                    if let Some(ref mut d) = self.track_detail {
                        if d.view.lyrics_scroll_offset > 0 {
                            d.view.lyrics_scroll_offset -= 1;
                        }
                    }
                } else if let Some(ref mut d) = self.track_detail {
                    if d.view.focused_comment > 0 {
                        d.view.focused_comment -= 1;
                    }
                }
            }
            KeyCode::Tab => {
                let switch_to_lyrics = self.track_detail.as_ref().is_some_and(|d| {
                    d.view.view_tab == crate::track_detail::TrackDetailTab::Comments
                });
                if let Some(ref mut d) = self.track_detail {
                    d.view.view_tab = if switch_to_lyrics {
                        crate::track_detail::TrackDetailTab::Lyrics
                    } else {
                        crate::track_detail::TrackDetailTab::Comments
                    };
                }
                if switch_to_lyrics {
                    self.ensure_track_detail_lyrics().await;
                }
            }
            KeyCode::Down => {
                let in_lyrics = self.track_detail.as_ref().is_some_and(|d| {
                    d.view.view_tab == crate::track_detail::TrackDetailTab::Lyrics
                });
                if in_lyrics {
                    if let Some(ref mut d) = self.track_detail {
                        d.view.lyrics_scroll_offset += 1;
                    }
                } else if let Some(ref mut d) = self.track_detail {
                    let last = d.view.comments.len().saturating_sub(1);
                    if d.view.focused_comment < last {
                        d.view.focused_comment += 1;
                    }
                }
            }
            KeyCode::Left => {
                if self.track_detail.as_ref().is_some_and(|d| {
                    d.view.view_tab == crate::track_detail::TrackDetailTab::Lyrics
                }) {
                    return;
                }
                if let Some(d) = self.track_detail.as_ref() {
                    if d.view.loading {
                        return;
                    }
                }
                let offset = self.track_detail.as_ref().map(|d| d.view.comment_offset).unwrap_or(0);
                if offset >= 100 {
                    self.set_track_comments_page(offset - 100).await;
                }
            }
            KeyCode::Right => {
                if self.track_detail.as_ref().is_some_and(|d| {
                    d.view.view_tab == crate::track_detail::TrackDetailTab::Lyrics
                }) {
                    return;
                }
                if let Some(d) = self.track_detail.as_ref() {
                    if d.view.loading {
                        return;
                    }
                }
                let (offset, total) = self.track_detail.as_ref().map(|d| {
                    let total = if d.view.comments_all_loaded {
                        d.view.all_comments.len()
                    } else {
                        d.view.hot_comments_count
                    };
                    (d.view.comment_offset, total)
                }).unwrap_or((0, 0));
                if offset + 100 < total {
                    self.set_track_comments_page(offset + 100).await;
                }
            }
            KeyCode::Enter => {
                if self.track_detail.as_ref().is_some_and(|d| {
                    d.view.view_tab == crate::track_detail::TrackDetailTab::Lyrics
                }) {
                    return;
                }
                let (comment_id, user_name, song_id, already_liked) = {
                    let d = match self.track_detail.as_ref() {
                        Some(d) if !d.view.comments.is_empty() => d,
                        _ => return,
                    };
                    let cix = d.view.focused_comment.min(d.view.comments.len().saturating_sub(1));
                    let c = &d.view.comments[cix];
                    (c.comment_id.clone(), c.user_name.clone(), d.view.track.song_id.clone(), d.view.liked_comment_ids.contains(&c.comment_id))
                };
                let like = !already_liked;
                let mut api = self.api.clone();
                let cid = comment_id.clone();
                tokio::spawn(async move {
                    let _ = api.comment_like(&song_id, &cid, like).await;
                });
                if let Some(ref mut d) = self.track_detail {
                    let cix = d.view.focused_comment.min(d.view.comments.len().saturating_sub(1));
                    if let Some(c) = d.view.comments.get_mut(cix) {
                        if like {
                            c.liked_count += 1;
                            d.view.liked_comment_ids.insert(comment_id.clone());
                        } else {
                            c.liked_count = c.liked_count.saturating_sub(1);
                            d.view.liked_comment_ids.remove(&comment_id);
                        }
                    }
                }
                let (zh, en) = if like {
                    (format!("已为「{}」的评论点赞", user_name), format!("Liked {}'s comment", user_name))
                } else {
                    (format!("已取消「{}」的评论点赞", user_name), format!("Unliked {}'s comment", user_name))
                };
                self.set_runtime_status(self.lang_text(&zh, &en));
            }
            _ => {}
        }
    }

    fn tick_search_box_animation(&mut self) {
        if matches!(self.overlay, Some(Overlay::SearchBox)) {
            self.search_box_anim_height =
                (self.search_box_anim_height + 1).min(SEARCH_BOX_TARGET_HEIGHT);
        } else {
            self.search_box_anim_height = 0;
        }
    }

    fn tick_home_sidebar_animation(&mut self) {
        let target = if self.home_sidebar.expanded { 1.0 } else { 0.0 };
        // Keep home sidebar speed in sync with TMPlayer sidebar (4 cells per frame).
        let span = self.home_sidebar_anim_span_cells.max(1) as f32;
        let step = (SIDEBAR_SLIDE_STEP_CELLS / span).clamp(0.01, 1.0);

        if self.home_sidebar.anim_progress < target {
            self.home_sidebar.anim_progress = (self.home_sidebar.anim_progress + step).min(target);
        } else if self.home_sidebar.anim_progress > target {
            self.home_sidebar.anim_progress = (self.home_sidebar.anim_progress - step).max(target);
        }
    }

    fn begin_startup_loading(&mut self) {
        self.page = Page::Loading;
        self.overlay = None;
        self.startup_loading_progress = 0.0;
        self.startup_loading_started_at = Some(Instant::now());
        self.startup_loading_complete_started_at = None;
        self.startup_loading_complete_requested = false;
    }

    fn finish_startup_loading(&mut self) {
        self.startup_loading_complete_requested = true;
        if self.startup_loading_complete_started_at.is_none() {
            self.startup_loading_complete_started_at = Some(Instant::now());
        }
    }

    fn tick_startup_loading(&mut self) {
        if self.page != Page::Loading {
            return;
        }

        let Some(started_at) = self.startup_loading_started_at else {
            self.startup_loading_started_at = Some(Instant::now());
            return;
        };

        let elapsed = started_at.elapsed().as_secs_f32();
        self.startup_loading_progress = startup_loading_progress_at(
            elapsed,
            self.startup_loading_complete_started_at
                .map(|completed_at| completed_at.elapsed().as_secs_f32()),
            self.startup_loading_complete_requested,
        );

        if self.startup_loading_complete_requested && elapsed >= STARTUP_LOADING_MIN_VISIBLE_SECS {
            self.page = Page::Home;
            self.startup_loading_progress = 0.0;
            self.startup_loading_started_at = None;
            self.startup_loading_complete_started_at = None;
            self.startup_loading_complete_requested = false;
        }
    }

    pub fn startup_loading_progress_for_width(&self, _bar_width: u16) -> f32 {
        if self.page != Page::Loading {
            return 0.0;
        }

        let Some(started_at) = self.startup_loading_started_at else {
            return 0.0;
        };

        startup_loading_progress_at(
            started_at.elapsed().as_secs_f32(),
            self.startup_loading_complete_started_at
                .map(|completed_at| completed_at.elapsed().as_secs_f32()),
            self.startup_loading_complete_requested,
        )
    }

    fn is_double_content_click(&mut self, page: Page, index: usize) -> bool {
        let now = Instant::now();
        let is_double = self
            .last_content_click
            .map(|(at, p, i)| {
                p == page
                    && i == index
                    && now.duration_since(at) <= Duration::from_millis(CONTENT_DOUBLE_CLICK_MS)
            })
            .unwrap_or(false);
        self.last_content_click = Some((now, page, index));
        is_double
    }

    fn home_sidebar_double_click_index(hit: HomeSidebarHit) -> usize {
        const CREATED_BASE: usize = 10_000;
        const COLLECTED_BASE: usize = 20_000;
        const LOCAL_BASE: usize = 30_000;
        match hit.section {
            HomeSidebarSection::Created => CREATED_BASE.saturating_add(hit.index),
            HomeSidebarSection::Collected => COLLECTED_BASE.saturating_add(hit.index),
            HomeSidebarSection::LocalLibrary => LOCAL_BASE.saturating_add(hit.index),
        }
    }

    async fn handle_content_click(&mut self, col: u16, row: u16) -> bool {
        match self.page {
            Page::Home => {
                if self.home_sidebar.is_visible() {
                    if let Some(panel) = self.home_sidebar_panel_hit {
                        if panel.contains(col, row) {
                            let sidebar_hit = self
                                .home_sidebar_playlist_hits
                                .iter()
                                .find(|(rect, _)| rect.contains(col, row))
                                .map(|(_, hit)| *hit);
                            if let Some(hit) = sidebar_hit {
                                if self.home_sidebar.expanded {
                                    self.home_sidebar.set_focus(hit.section, hit.index);
                                    if self.is_double_content_click(
                                        Page::Home,
                                        Self::home_sidebar_double_click_index(hit),
                                    ) {
                                        self.open_focused_home_sidebar_playlist().await;
                                    }
                                }
                                return true;
                            }
                            self.last_content_click = None;
                            return true;
                        }
                    }

                    if self.home_sidebar.expanded {
                        self.last_content_click = None;
                        return true;
                    }
                }

                let hit = self
                    .home_tile_hits
                    .iter()
                    .find(|(rect, _)| rect.contains(col, row))
                    .map(|(_, idx)| *idx);
                if let Some(idx) = hit {
                    if idx < self.home.tiles.len() {
                        self.home.focused_idx = idx;
                        if self.is_double_content_click(Page::Home, idx) {
                            self.enter_home_tile().await;
                        }
                        return true;
                    }
                }
            }
            Page::Playlist => {
                let hit = self
                    .playlist_track_hits
                    .iter()
                    .find(|(rect, _)| rect.contains(col, row))
                    .map(|(_, idx)| *idx);
                if let Some(idx) = hit {
                    if idx < self.playlist.tracks.len() {
                        self.playlist.set_focus(idx);
                        if self.is_double_content_click(Page::Playlist, idx) {
                            self.play_focused_playlist_track().await;
                        }
                        return true;
                    }
                }
            }
            Page::Author => {
                let hit = self
                    .author_tile_hits
                    .iter()
                    .find(|(rect, _)| rect.contains(col, row))
                    .map(|(_, idx)| *idx);
                if let Some(idx) = hit {
                    if idx < self.author.tiles.len() {
                        self.author.set_focus(idx);
                        if self.is_double_content_click(Page::Author, idx) {
                            self.play_focused_author_tile().await;
                        }
                        return true;
                    }
                }
            }
            Page::Search => {
                let hit = self
                    .search_item_hits
                    .iter()
                    .find(|(rect, _)| rect.contains(col, row))
                    .map(|(_, idx)| *idx);
                if let Some(idx) = hit {
                    if idx < self.search.results.len() {
                        self.search.set_focus(idx);
                        if self.is_double_content_click(Page::Search, idx) {
                            self.activate_focused_search_result().await;
                        }
                        return true;
                    }
                }
            }
            Page::LocalLibrary => {
                let hit = self
                    .local_library_track_hits
                    .iter()
                    .find(|(rect, _)| rect.contains(col, row))
                    .map(|(_, idx)| *idx);
                if let Some(actual_idx) = hit {
                    if actual_idx < self.local_library.library.len() {
                        if let Some(pos) = self.local_library.filtered_indices.iter().position(|&i| i == actual_idx) {
                            self.local_library.set_focus(pos);
                            if self.is_double_content_click(Page::LocalLibrary, actual_idx) {
                                self.play_focused_local_track().await;
                            }
                        }
                        return true;
                    }
                }
            }
            _ => {}
        }
        false
    }

    fn open_search_box(&mut self) {
        if self.page != Page::Search {
            self.search_return_page = Page::Home;
        }
        if self.page == Page::LocalLibrary {
            self.search_box_input = self.local_library.search_query.clone();
        } else if self.page == Page::Playlist {
            self.search_box_input = self.playlist.filter_query.clone();
        } else {
            self.search_box_input = self.search.query.clone();
        }
        self.search_box_cursor = char_count(&self.search_box_input);
        self.search_box_anim_height = 0;
        self.overlay = Some(Overlay::SearchBox);
    }

    fn close_overlay(&mut self) {
        self.overlay = None;
        self.search_box_anim_height = 0;
        self.search_box_proxy_mode = false;
        self.search_box_download_path_mode = false;
    }

    /// 重建 HTTP client（代理设置变更后即时生效）
    fn rebuild_http_client(&mut self) -> anyhow::Result<()> {
        let mut headers = header::HeaderMap::new();
        headers.insert(
            header::USER_AGENT,
            header::HeaderValue::from_static("Mozilla/5.0 CNMPlayer/0.1"),
        );
        headers.insert(
            header::REFERER,
            header::HeaderValue::from_static("https://music.163.com/"),
        );
        let mut builder = Client::builder()
            .default_headers(headers)
            .connect_timeout(Duration::from_secs(3));

        if self.config.proxy_enabled && !self.config.proxy_address.is_empty() {
            if let Ok(proxy) = reqwest::Proxy::http(&self.config.proxy_address) {
                builder = builder.proxy(proxy);
            }
            self.api.set_proxy(self.config.proxy_address.clone());
        } else {
            self.api.clear_proxy();
        }

        let new_client = builder.build()?;
        self.api.set_http_client(new_client);
        Ok(())
    }

    /// Test if the current proxy configuration is reachable.
    /// Sends a lightweight request through the proxy-enabled HTTP client.
    async fn test_proxy_available(&self) -> Result<(), String> {
        let client = self.api.http_client().clone();
        let resp = client
            .get("http://music.163.com/")
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status();
        if status.is_success() || status.as_u16() == 301 || status.as_u16() == 302 {
            Ok(())
        } else {
            Err(format!("HTTP {}", status))
        }
    }

    async fn execute_search_from_box(&mut self) {
        let raw_query = self.search_box_input.trim().to_string();

        if self.page == Page::LocalLibrary {
            let flags = self.local_sort_flags();
            self.local_library.perform_search(&raw_query, &flags);
            self.close_overlay();
            return;
        }

        if self.page == Page::Playlist {
            // Search is scoped to the currently open playlist (local filter),
            // matching the queue panel's in-list filtering.
            self.playlist.filter_query = raw_query;
            let flags = self.playlist_sort_flags(&self.playlist.all_tracks);
            self.playlist.apply_sort(self.playlist.sort_mode, self.playlist.sort_direction, &flags);
            self.close_overlay();
            return;
        }

        let (keywords, filter) = parse_search_input(&raw_query);
        if keywords.is_empty() && !is_followed_author_query(&keywords, filter) {
            self.search.status_line = self
                .lang_text("请输入搜索关键词", "Please enter search keywords")
                .to_string();
            return;
        }

        self.search.query = raw_query;
        if let Err(err) = self.execute_search().await {
            self.search.status_line = format!("搜索失败: {}", err);
            self.search.set_results(Vec::new());
        }
        self.playlist_section_return_snapshot = None;
        self.page = Page::Search;
        self.close_overlay();
    }

    pub fn consume_fullscreen_launch_request(&mut self) -> bool {
        std::mem::take(&mut self.launch_fullscreen_requested)
    }

    pub fn open_settings_from_fullscreen(&mut self) {
        if self.page != Page::Login {
            self.open_settings();
        }
    }

    pub async fn fullscreen_apply_config(&mut self, new_config: crate::data::config::Config) {
        let mut changed = false;
        let mut home_more_recommend_changed = false;

        if self.config.theme != new_config.theme {
            if let Ok(theme) = ThemeLoader::load(&new_config.theme) {
                self.theme = theme;
                self.config.theme = new_config.theme;
                changed = true;
            }
        }

        if self.config.transparent_background != new_config.transparent_background {
            self.config.transparent_background = new_config.transparent_background;
            changed = true;
        }

        if self.config.album_border != new_config.album_border {
            self.config.album_border = new_config.album_border;
            changed = true;
        }

        if self.config.language != new_config.language {
            self.config.language = new_config.language;
            changed = true;
        }

        if self.config.graphics_protocol != new_config.graphics_protocol {
            self.config.graphics_protocol = new_config.graphics_protocol;
            self.graphics_picker = build_graphics_picker(self.config.graphics_protocol);
            changed = true;
        }

        let clamped_quality = new_config.audio_quality.clamp_for_vip(self.vip_audio_unlocked);
        if self.config.audio_quality != clamped_quality {
            self.config.audio_quality = clamped_quality;
            changed = true;
        }

        if self.config.eq_bands_db != new_config.eq_bands_db {
            self.config.eq_bands_db = new_config.eq_bands_db;
            let _ = self
                .audio_player
                .set_eq(crate::app::state::EqSettings {
                    bands_db: new_config.eq_bands_db,
                });
            changed = true;
        }

        if self.config.playback_memory != new_config.playback_memory {
            self.config.playback_memory = new_config.playback_memory;
            changed = true;
            if self.config.playback_memory {
                self.persist_playback_memory();
            } else {
                self.clear_playback_memory();
            }
        }

        if self.config.show_hints != new_config.show_hints {
            self.config.show_hints = new_config.show_hints;
            changed = true;
        }

        if self.config.home_more_recommend != new_config.home_more_recommend {
            self.config.home_more_recommend = new_config.home_more_recommend;
            changed = true;
            home_more_recommend_changed = true;
        }

        if self.config.visualize != new_config.visualize {
            self.config.visualize = new_config.visualize;
            changed = true;
        }

        if self.config.super_smooth_bar != new_config.super_smooth_bar {
            self.config.super_smooth_bar = new_config.super_smooth_bar;
            changed = true;
        }

        if self.config.lyrics_area_ratio != new_config.lyrics_area_ratio {
            self.config.lyrics_area_ratio = new_config.lyrics_area_ratio;
            changed = true;
        }

        if self.config.lyric_display_mode != new_config.lyric_display_mode {
            self.config.lyric_display_mode = new_config.lyric_display_mode;
            changed = true;
        }

        if self.config.save_selections != new_config.save_selections {
            self.config.save_selections = new_config.save_selections;
            changed = true;
        }

        if self.config.bars_gap != new_config.bars_gap {
            self.config.bars_gap = new_config.bars_gap;
            changed = true;
        }

        if self.config.bar_number != new_config.bar_number {
            self.config.bar_number = new_config.bar_number;
            changed = true;
        }

        if self.config.bar_channels != new_config.bar_channels {
            self.config.bar_channels = new_config.bar_channels;
            changed = true;
        }

        if self.config.bar_channel_reverse != new_config.bar_channel_reverse {
            self.config.bar_channel_reverse = new_config.bar_channel_reverse;
            changed = true;
        }

        if self.config.lyrics_cover_fetch != new_config.lyrics_cover_fetch {
            self.config.lyrics_cover_fetch = new_config.lyrics_cover_fetch;
            changed = true;
        }

        if self.config.lyrics_cover_download != new_config.lyrics_cover_download {
            self.config.lyrics_cover_download = new_config.lyrics_cover_download;
            changed = true;
        }

        if self.config.audio_fingerprint != new_config.audio_fingerprint {
            self.config.audio_fingerprint = new_config.audio_fingerprint;
            changed = true;
        }

        if self.config.download_action != new_config.download_action {
            self.config.download_action = new_config.download_action;
            changed = true;
        }

        if self.config.write_metadata_after_download != new_config.write_metadata_after_download {
            self.config.write_metadata_after_download = new_config.write_metadata_after_download;
            changed = true;
        }

        if self.config.download_naming_pattern != new_config.download_naming_pattern {
            self.config.download_naming_pattern = new_config.download_naming_pattern;
            changed = true;
        }

        if self.config.download_artist_separator != new_config.download_artist_separator {
            self.config.download_artist_separator = new_config.download_artist_separator;
            changed = true;
        }

        if self.config.download_path != new_config.download_path {
            self.config.download_path = new_config.download_path;
            changed = true;
        }

        if changed {
            let _ = self.config.save();
        }

        if home_more_recommend_changed && self.page != Page::Login {
            if let Err(err) = self.load_home_recommendations().await {
                self.home.status_line = format!(
                    "{}: {}",
                    self.lang_text("推荐歌单刷新失败", "Failed to refresh home recommendations",),
                    err
                );
            }
        }
    }

    pub fn set_runtime_status(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.home.status_line = text.clone();
        self.search.status_line = text;
    }

    pub fn set_toast(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now()));
    }

    fn toggle_page_lyrics(&mut self) {
        self.config.page_lyrics = !self.config.page_lyrics;
        let _ = self.config.save();
    }

    pub fn persist_playback_memory_on_exit(&mut self) {
        self.persist_playback_memory();
    }

    fn clear_playback_memory(&self) {
        let _ = playback_session::clear();
    }

    fn persist_playback_memory(&self) {
        if !self.config.playback_memory || self.queue_lock().tracks.is_empty() {
            return;
        }

        let queue = self
            .queue_lock().tracks
            .iter()
            .map(|track| playback_session::PlaybackSessionTrack {
                song_id: track.song_id.clone(),
                title: track.title.clone(),
                artist: track.artist.clone(),
                album: track.album.clone(),
                duration_ms: track.duration_ms,
                cover_url: track.cover_url.clone(),
                is_local: track.is_local,
                file_path: track.file_path.as_ref().map(|p| p.to_string_lossy().to_string()),
                lrc_path: track.lrc_path.as_ref().map(|p| p.to_string_lossy().to_string()),
            })
            .collect::<Vec<_>>();

        let record = playback_session::PlaybackSessionRecord {
            queue,
            current_index: self.queue_lock().index,
            repeat_mode: Some(playback_repeat_mode_key(self.playback_repeat_mode).to_string()),
            updated_at: 0,
        };

        let _ = playback_session::save(&record);
    }

    async fn try_restore_playback_memory(&mut self) {
        if !self.config.playback_memory {
            return;
        }

        let Ok(Some(record)) = playback_session::load() else {
            return;
        };

        let queue = record
            .queue
            .into_iter()
            .filter_map(|track| {
                let song_id = track.song_id.trim().to_string();
                if song_id.is_empty() {
                    return None;
                }
                let is_local = track.is_local;
                let file_path = track.file_path.as_deref().map(PathBuf::from);
                let lrc_path = track.lrc_path.as_deref().map(PathBuf::from);
                let file_name = file_path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string());
                let file_size = file_path.as_ref().and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len());
                // Skip local tracks whose file no longer exists
                if is_local {
                    match &file_path {
                        Some(p) if p.is_file() => {}
                        _ => return None,
                    }
                }
                Some(PlaybackTrack {
                    song_id,
                    title: track.title,
                    artist: track.artist,
                    album: track.album,
                    duration_ms: track.duration_ms,
                    cover_url: track.cover_url,
                    cover: None,
                    lyrics: None,
                    is_local,
                    file_path,
                    lrc_path,
                    file_name,
                    file_size,
                    bitrate_kbps: None,
                    sample_rate: None,
                    bit_depth: None,
                })
            })
            .collect::<Vec<_>>();

        if queue.is_empty() {
            return;
        }

        if let Some(mode) = record
            .repeat_mode
            .as_deref()
            .and_then(playback_repeat_mode_from_key)
        {
            self.playback_repeat_mode = mode;
        }

        self.queue_lock().next_up_song_id = None;
        self.queue_lock().next_up_copy_inserted = false;
        self.clear_queue_filter_state();
        self.queue_lock().tracks = queue;
        let target = record
            .current_index
            .unwrap_or(0)
            .min(self.queue_lock().tracks.len().saturating_sub(1));
        self.play_queue_index(target, false).await;
        self.set_runtime_status(self.lang_text("已恢复播放记忆", "Playback memory restored"));
    }

    pub fn lang_text<'a>(&self, zh: &'a str, en: &'a str) -> &'a str {
        match self.config.language {
            Language::Zh => zh,
            Language::En => en,
        }
    }

    async fn refresh_vip_audio_access(&mut self) {
        let mut unlocked = false;

        if let Ok(response) = self.api.vip_info_v2().await {
            unlocked = response_indicates_vip(&response);
        }

        if !unlocked && let Ok(response) = self.api.vip_info().await {
            unlocked = response_indicates_vip(&response);
        }

        self.vip_audio_unlocked = unlocked;
        self.set_audio_quality(self.config.audio_quality);
    }

    fn set_audio_quality(&mut self, quality: AudioQuality) {
        let clamped = quality.clamp_for_vip(self.vip_audio_unlocked);
        if self.config.audio_quality != clamped {
            self.config.audio_quality = clamped;
            let _ = self.config.save();
        }
    }

    pub fn current_page_lyric_lines(&self) -> (String, String) {
        let Some(track) = self.now_playing.as_ref() else {
            return (String::new(), String::new());
        };
        let Some(lines) = track.lyrics.as_ref() else {
            return (String::new(), String::new());
        };
        if lines.is_empty() {
            return (String::new(), String::new());
        }

        let pos_ms = self.playback_position().as_millis() as u64;
        let mut idx = 0usize;
        for (line_idx, line) in lines.iter().enumerate() {
            if line.start_ms <= pos_ms {
                idx = line_idx;
            } else {
                break;
            }
        }

        let current = lines
            .get(idx)
            .map(|line| line.text.clone())
            .unwrap_or_default();
        let next = lines
            .get(idx + 1)
            .map(|line| line.text.clone())
            .unwrap_or_default();
        (current, next)
    }

    async fn logout_to_login(&mut self) {
        self.deactivate_user_caches();
        self.close_overlay();
        self.page = Page::Login;
        self.search_return_page = Page::Home;
        self.search_box_input.clear();
        self.settings_selected = 0;
        self.settings_playback_selected = 0;
        self.settings_keybind_selected = 0;
        self.settings_keybind_rebinding = None;
        self.settings_accounts = Vec::new();
        self.settings_account_selected = 0;
        self.settings_account_menu_selected = 0;
        self.session_cookie = None;
        self.api.clear_cookie();
        self.clear_playback_memory();
        self.vip_audio_unlocked = false;
        self.config.audio_quality = self.config.audio_quality.clamp_for_vip(false);

        self.login = LoginState::default();
        self.search = SearchState::default();
        self.playlist = PlaylistState::default();
        self.author = AuthorState::default();
        self.home = HomeState::default();
        self.home_sidebar = HomeSidebarState::default();
        self.playlist_section_return_snapshot = None;
        self.startup_loading_progress = 0.0;
        self.startup_loading_started_at = None;
        self.startup_loading_complete_started_at = None;
        self.startup_loading_complete_requested = false;
        self.last_global_hotkey_at = None;
        self.last_content_click = None;
        self.clear_content_hits();
        self.audio_player.stop();
        self.now_playing = None;
        self.now_playing_liked = false;
        self.liked_song_ids.clear();
        self.cloud_song_ids.clear();
        self.cloud_disk_loading = false;
        self.cloud_disk_fetch_rx = None;
        self.playlist_detail_fetch_loading = false;
        self.playlist_detail_fetch_rx = None;
        self.playlist_detail_fetch_playlist_id = None;
        self.queue_lock().next_up_song_id = None;
        self.queue_lock().next_up_copy_inserted = false;
        self.clear_queue_filter_state();
self.queue_lock().tracks.clear();
        self.queue_lock().index = None;
           self.playback_state = PlaybackRuntimeState::Stopped;
           self.scrobble_online_song_id = None;
        self.playback_repeat_mode = PlaybackRepeatMode::Sequence;

        self.refresh_qr_login().await;
    }

    async fn enter_home_tile(&mut self) {
        if self.home.tiles.is_empty() {
            return;
        }

        let focused = self.home.focused_idx.min(self.home.tiles.len() - 1);
        let title = self.home.tiles[focused].title.clone();
        let Some(playlist_id) = self.home.tiles[focused].id.clone() else {
            self.home.status_line = "当前块暂无可用歌单".to_string();
            return;
        };

        self.home.status_line = format!("正在加载 {}", title);
        let result = if let Some(rest) = playlist_id.strip_prefix("pin:pl:") {
            if rest == CLOUD_DISK_PLAYLIST_ID {
                self.load_cloud_disk_playlist().await
            } else {
                self.load_playlist_detail(rest).await
            }
        } else if let Some(dir) = playlist_id.strip_prefix("pin:local:") {
            self.home_sidebar.expanded = false;
            self.page = Page::LocalLibrary;
            if dir.is_empty() || dir == "*" {
                self.scan_all_local_dirs().await;
            } else {
                self.scan_local_library_dir(std::path::PathBuf::from(dir)).await;
            }
            self.home.status_line = format!("已打开 {}", title);
            return;
        } else if playlist_id == HOME_DAILY_RECOMMEND_TILE_ID {
            self.load_daily_recommend_playlist().await
        } else {
            self.load_playlist_detail(&playlist_id).await
        };

        match result {
            Ok(()) => {
                self.playlist_return_page = Page::Home;
                self.playlist_section_return_snapshot = None;
                self.page = Page::Playlist;
                self.home.status_line = format!("已打开 {}", title);
            }
            Err(err) => {
                self.home.status_line = format!("打开歌单失败: {}", err);
            }
        }
    }

    async fn submit_login_action(&mut self) {
        match self.login.method {
            LoginMethod::Qr => {
                if self.login.focus_index == 0 {
                    self.refresh_qr_login().await;
                } else {
                    self.check_qr_status_and_login().await;
                }
            }
            LoginMethod::Username => match self.login.focus_index {
                0 | 1 => self.login.next_focus(),
                _ => self.submit_username_login().await,
            },
            LoginMethod::Phone => match self.login.focus_index {
                0 | 1 => self.login.next_focus(),
                2 => self.send_phone_captcha().await,
                _ => self.submit_phone_login().await,
            },
        }
    }

    async fn refresh_qr_login(&mut self) {
        self.qr_last_poll_at = None;
        let key_resp = match self.api.login_qr_key().await {
            Ok(response) => response,
            Err(err) => {
                self.login.status_line = format!("二维码 key 获取失败: {}", err);
                return;
            }
        };

        let key = extract_qr_key(&key_resp);

        if key.is_empty() {
            self.login.status_line = "二维码 key 为空，请重试".to_string();
            return;
        }

        let qr_resp = match self.api.login_qr_create(&key).await {
            Ok(response) => response,
            Err(err) => {
                self.login.status_line = format!("二维码创建失败: {}", err);
                return;
            }
        };

        let qr_url = extract_qr_url(&qr_resp);

        self.login.qr_key = key;
        self.login.qr_url = qr_url.clone();
        self.login.status_line = if qr_url.is_empty() {
            "二维码已刷新，请按 Enter 轮询状态".to_string()
        } else {
            format!("二维码已刷新: {}", truncate_text(&qr_url, 48))
        };
    }

    async fn check_qr_status_and_login(&mut self) {
        if self.login.qr_key.trim().is_empty() {
            self.login.status_line = "请先按 Enter 刷新二维码".to_string();
            return;
        }

        let response = match self.api.login_qr_check(&self.login.qr_key).await {
            Ok(response) => response,
            Err(err) => {
                self.login.status_line = format!("轮询二维码失败: {}", err);
                return;
            }
        };

        let code = response_code(&response);
        match code {
            800 => {
                self.login.status_line = "二维码已过期，已自动刷新".to_string();
                self.refresh_qr_login().await;
            }
            801 => self.login.status_line = "等待扫码".to_string(),
            802 => self.login.status_line = "已扫码，等待确认".to_string(),
            803 | 200 => self.mark_login_success("二维码登录成功").await,
            _ => {
                self.login.status_line =
                    format!("二维码状态异常({}): {}", code, response_message(&response))
            }
        }
    }

    async fn submit_username_login(&mut self) {
        let username = self.login.username.trim().to_string();
        if username.is_empty() || self.login.password.trim().is_empty() {
            self.login.status_line = "请填写用户名和密码".to_string();
            return;
        }

        let response = match self.api.login_email(&username, &self.login.password).await {
            Ok(response) => response,
            Err(err) => {
                self.login.status_line = format!("登录失败: {}", err);
                return;
            }
        };

        let code = response_code(&response);
        if code == 200 {
            let nickname = response.body["profile"]["nickname"]
                .as_str()
                .unwrap_or("用户");
            self.mark_login_success(&format!("欢迎回来，{}", nickname))
                .await;
            return;
        }

        self.login.status_line = format!("登录失败({}): {}", code, response_message(&response));
    }

    async fn send_phone_captcha(&mut self) {
        let phone = self.login.phone.trim().to_string();
        if phone.is_empty() {
            self.login.status_line = "请输入手机号".to_string();
            return;
        }

        let response = match self.api.captcha_sent(&phone).await {
            Ok(response) => response,
            Err(err) => {
                self.login.status_line = format!("验证码发送失败: {}", err);
                return;
            }
        };

        let code = response_code(&response);
        if code == 200 {
            self.login.status_line = format!("验证码已发送到 {}", phone);
            return;
        }

        self.login.status_line = format!("发送失败({}): {}", code, response_message(&response));
    }

    async fn submit_phone_login(&mut self) {
        let phone = self.login.phone.trim().to_string();
        let captcha = self.login.captcha.trim().to_string();

        if phone.is_empty() || captcha.is_empty() {
            self.login.status_line = "请填写手机号和验证码".to_string();
            return;
        }

        let response = match self.api.login_phone_captcha(&phone, &captcha).await {
            Ok(response) => response,
            Err(err) => {
                self.login.status_line = format!("手机号登录失败: {}", err);
                return;
            }
        };

        let code = response_code(&response);
        if code == 200 {
            let nickname = response.body["profile"]["nickname"]
                .as_str()
                .unwrap_or("用户");
            self.mark_login_success(&format!("欢迎回来，{}", nickname))
                .await;
            return;
        }

        self.login.status_line = format!("登录失败({}): {}", code, response_message(&response));
    }

    async fn fetch_playlist_first_song_cover(&mut self, playlist_id: &str) -> Option<String> {
        let response = self.api.playlist_detail(playlist_id).await.ok()?;
        if response_code(&response) != 200 {
            return None;
        }

        response
            .body
            .pointer("/playlist/tracks")
            .and_then(|value| value.as_array())
            .and_then(|items| items.first())
            .and_then(|track| first_non_empty(track, &["/al/picUrl", "/album/picUrl"]))
            .map(|s| s.to_string())
    }

    async fn load_home_recommendations(&mut self) -> Result<()> {
        if !self.config.home_more_recommend {
            return self.load_home_fixed_only().await;
        }
        let mut daily_tile = HomeTile::placeholder_daily();
        if let Ok(response) = self.api.recommend_songs().await {
            if response_code(&response) == 200 {
                if let Some(songs) = home_daily_song_items(&response.body) {
                    if let Some(cover_url) = songs
                        .iter()
                        .find_map(|item| first_non_empty(item, &["/al/picUrl", "/album/picUrl"]))
                    {
                        daily_tile.cover.load(self.api.clone(), cover_url);
                    }
                }
            }
        }

        let mut cards = Vec::new();

        match self.config.home_recommend_scheme {
            HomeRecommendScheme::Fixed => {
                if let Ok(response) = self.api.recommend_resource().await {
                    cards = parse_recommend_cards(&response, 24);
                }

                if cards.is_empty() {
                    if let Ok(response) = self.api.personalized(24, 0).await {
                        cards = parse_personalized_cards(&response, 24);
                    }
                }
            }
            HomeRecommendScheme::Personalized => {
                if let Ok(response) = self
                    .api
                    .personalized(24, self.home_recommend_offset)
                    .await
                {
                    cards = parse_personalized_cards(&response, 24);
                }

                if cards.is_empty() {
                    self.home_recommend_offset = 0;
                    if let Ok(response) = self.api.personalized(24, 0).await {
                        cards = parse_personalized_cards(&response, 24);
                    }
                }
            }
            HomeRecommendScheme::HighQuality => {
                if let Ok(response) = self
                    .api
                    .top_playlist_highquality(24, self.home_recommend_lasttime)
                    .await
                {
                    cards = parse_playlists_cards(&response, 24);
                    if let Some(lasttime) = response.body.get("lasttime").and_then(|v| v.as_i64()) {
                        self.home_recommend_lasttime = lasttime;
                    }
                }

                if cards.is_empty() {
                    self.home_recommend_lasttime = 0;
                    if let Ok(response) = self.api.top_playlist_highquality(24, 0).await {
                        cards = parse_playlists_cards(&response, 24);
                    }
                }
            }
            HomeRecommendScheme::Toplist => {
                if let Ok(response) = self
                    .api
                    .top_playlist(24, self.home_recommend_offset)
                    .await
                {
                    cards = parse_playlists_cards(&response, 24);
                }

                if cards.is_empty() {
                    self.home_recommend_offset = 0;
                    if let Ok(response) = self.api.top_playlist(24, 0).await {
                        cards = parse_playlists_cards(&response, 24);
                    }
                }
            }
        }

        let mut tiles = Vec::with_capacity(cards.len().saturating_add(1));
        tiles.push(daily_tile);

        for card in cards {
            let pinned_title = normalize_home_pinned_title(&card.title);
            if pinned_title == Some("每日推荐") {
                continue;
            }

            let mut tile = HomeTile::from_recommendation(
                card.id,
                card.title,
                card.subtitle,
                card.cover_url,
            );

            if pinned_title == Some("私人雷达") && tile.cover.url.is_none() {
                if let Some(playlist_id) = tile.id.clone() {
                    if let Some(cover_url) =
                        self.fetch_playlist_first_song_cover(&playlist_id).await
                    {
                        tile.cover.load(self.api.clone(), cover_url);
                    }
                }
            }

            tiles.push(tile);
        }

        let mut final_tiles = if self.config.home_recommend_scheme == HomeRecommendScheme::Fixed {
            let mut prioritized = prioritize_home_tiles(
                tiles,
                self.config.home_more_recommend,
            );
            let mut pinned = self.build_home_pinned_tiles();
            pinned.append(&mut prioritized);
            pinned
        } else {
            let mut pinned = self.build_home_pinned_tiles();
            pinned.append(&mut tiles);
            pinned
        };

        if final_tiles.is_empty() {
            final_tiles.push(HomeTile::placeholder_daily());
        }
        for tile in &mut final_tiles {
            tile.load_pending_cover(&self.api);
        }
        self.home.set_tiles(final_tiles);
        malloc_trim_now();
        self.home.status_line = self
            .lang_text(
                "方向键/Tab 切换，Enter 打开歌单",
                "Use arrows/Tab to focus, Enter to open playlist",
            )
            .to_string();
        Ok(())
    }

    async fn load_home_fixed_only(&mut self) -> Result<()> {
        let mut final_tiles = self.build_home_pinned_tiles();
        for tile in &mut final_tiles {
            tile.load_pending_cover(&self.api);
        }
        self.home.set_tiles(final_tiles);
        malloc_trim_now();
        self.home.status_line = self
            .lang_text(
                "方向键/Tab 切换，Enter 打开歌单",
                "Use arrows/Tab to focus, Enter to open playlist",
            )
            .to_string();
        Ok(())
    }

    fn build_home_pinned_tiles(&self) -> Vec<HomeTile> {
        let mut tiles = Vec::new();
        for pinned in &self.config.home_pinned {
            if pinned.is_playlist() {
                let Some(id) = pinned.id.clone() else { continue };
                let cover_url = if id == CLOUD_DISK_PLAYLIST_ID {
                    pinned
                        .cover_url
                        .clone()
                        .or_else(|| self.home_sidebar.cloud_cover_url.clone())
                } else {
                    pinned.cover_url.clone()
                };
                let tile = HomeTile::from_recommendation(
                    Some(format!("pin:pl:{}", id)),
                    pinned.title.clone(),
                    pinned.subtitle.clone(),
                    cover_url,
                );
                tiles.push(tile);
            } else if pinned.is_local() {
                let subtitle = match &pinned.local_dir {
                    Some(dir) => {
                        let count = self
                            .home_sidebar
                            .local_dir_counts
                            .get(dir)
                            .copied()
                            .unwrap_or_else(|| self.count_songs_in_dir(std::path::Path::new(dir)));
                        format!("{}", count)
                    }
                    None => {
                        let total: usize = self
                            .home_sidebar
                            .local_dirs
                            .iter()
                            .map(|dir| {
                                self.home_sidebar
                                    .local_dir_counts
                                    .get(dir)
                                    .copied()
                                    .unwrap_or_else(|| {
                                        self.count_songs_in_dir(std::path::Path::new(dir))
                                    })
                            })
                            .sum();
                        if total > 0 {
                            format!("{}", total)
                        } else {
                            format!("{}", self.local_library.library.len())
                        }
                    }
                };
                let mut tile = match &pinned.local_dir {
                    Some(dir) => HomeTile::from_recommendation(
                        Some(format!("pin:local:{}", dir)),
                        pinned.title.clone(),
                        subtitle,
                        None,
                    ),
                    None => HomeTile::from_recommendation(
                        Some("pin:local:*".to_string()),
                        pinned.title.clone(),
                        subtitle,
                        None,
                    ),
                };
                if let Some(bytes) = self.pinned_local_cover(pinned.local_dir.as_deref()) {
                    tile.cover.load_bytes(Arc::new(bytes));
                }
                tiles.push(tile);
            }
        }
        tiles
    }

    fn pinned_local_cover(&self, dir: Option<&str>) -> Option<Vec<u8>> {
        // 从磁盘缓存取全量本地文件（不受当前 LocalLibrary 视图影响，避免进入某目录后
        // library.tracks 被收窄成单目录而让其他块/“所有本地音乐”块封面错乱或缺失）。
        crate::local_library::cached_newest_cover(dir).map(|(_, bytes)| bytes)
    }

    fn rebuild_home_pinned_tiles(&mut self) {
        let mut existing_covers: HashMap<String, CoverFetchState> = self
            .home
            .tiles
            .iter()
            .filter(|t| is_pinned_home_tile(t))
            .filter_map(|t| t.id.clone().map(|id| (id, t.cover.clone())))
            .collect();

        let mut tiles = self.build_home_pinned_tiles();
        for tile in &mut tiles {
            if is_pinned_home_tile(tile) {
                if let Some(id) = tile.id.as_deref() {
                    if let Some(cover) = existing_covers.remove(id) {
                        if cover.url.as_deref() == tile.cover.url.as_deref() {
                            tile.cover = cover;
                        }
                    }
                }
            }
        }
        for tile in &mut tiles {
            tile.load_pending_cover(&self.api);
        }

        let rest: Vec<HomeTile> = self
            .home
            .tiles
            .drain(..)
            .filter(|t| !is_pinned_home_tile(t))
            .collect();
        tiles.extend(rest);
        if tiles.is_empty() && self.config.home_more_recommend {
            tiles.push(HomeTile::placeholder_daily());
        }
        self.home.set_tiles(tiles);
    }

    fn prepare_sidebar_pin(&mut self) {
        let pinned = match self.home_sidebar.focused_section {
            HomeSidebarSection::Created | HomeSidebarSection::Collected => {
                let Some(item) = self.home_sidebar.focused_playlist() else {
                    self.home_sidebar.status_line = self
                        .lang_text(
                            "侧边栏暂无可添加歌单",
                            "No sidebar playlist to add",
                        )
                        .to_string();
                    return;
                };
                let Some(id) = item.id.clone() else {
                    self.home_sidebar.status_line = self
                        .lang_text(
                            "当前歌单缺少 ID，无法添加",
                            "The selected playlist has no ID",
                        )
                        .to_string();
                    return;
                };
                crate::data::config::HomePinnedTile {
                    kind: "playlist".to_string(),
                    id: Some(id),
                    title: item.title.clone(),
                    subtitle: item.creator.clone(),
                    cover_url: item.cover_url.clone(),
                    local_dir: None,
                }
            }
            HomeSidebarSection::LocalLibrary => {
                let idx = self.home_sidebar.focused_index;
                let dirs_len = self.home_sidebar.local_dirs.len();
                if idx > dirs_len {
                    self.home_sidebar.status_line = self
                        .lang_text(
                            "该行无法添加到主页",
                            "This row cannot be added to home",
                        )
                        .to_string();
                    return;
                }
                let (local_dir, title, subtitle) = if idx == 0 {
                    (
                        None,
                        self.lang_text("所有本地音乐", "All Local Music").to_string(),
                        format!("{}", self.local_library.library.len()),
                    )
                } else {
                    let dir = self.home_sidebar.local_dirs[idx - 1].clone();
                    let count = self.home_sidebar.local_dir_counts.get(&dir).copied().unwrap_or(0);
                    (Some(dir.clone()), dir.clone(), format!("{}", count))
                };
                crate::data::config::HomePinnedTile {
                    kind: "local".to_string(),
                    id: None,
                    title,
                    subtitle,
                    cover_url: None,
                    local_dir,
                }
            }
        };

        let key = pinned.unique_key();
        if self
            .config
            .home_pinned
            .iter()
            .any(|p| p.unique_key() == key)
        {
            self.home_sidebar.status_line = self
                .lang_text("该项已在主页", "Already pinned to home")
                .to_string();
            return;
        }

        self.home_sidebar.pin_confirm = Some(pinned);
        self.home_sidebar.pin_name_buf = self
            .home_sidebar
            .pin_confirm
            .as_ref()
            .map(|p| p.title.clone());
        self.home_sidebar.status_line = self
            .lang_text(
                "输入名称自定义，Enter 确认添加到主页，Esc 取消",
                "Type a custom name, Enter to add to home, Esc to cancel",
            )
            .to_string();
    }

    fn confirm_add_pinned_tile(&mut self) {
        let Some(mut pinned) = self.home_sidebar.pin_confirm.take() else {
            return;
        };
        if let Some(name) = self.home_sidebar.pin_name_buf.take() {
            let name = name.trim().to_string();
            if !name.is_empty() {
                pinned.title = name;
            }
        }
        let key = pinned.unique_key();
        if self
            .config
            .home_pinned
            .iter()
            .any(|p| p.unique_key() == key)
        {
            self.home_sidebar.status_line = self
                .lang_text("该项已在主页", "Already pinned to home")
                .to_string();
            return;
        }
        self.config.home_pinned.push(pinned);
        let _ = self.config.save();
        self.rebuild_home_pinned_tiles();
        self.home_sidebar.status_line = self
            .lang_text(
                "已添加到主页（主页按 D 移除）",
                "Added to home (press D on home to remove)",
            )
            .to_string();
        self.set_toast(self.lang_text("已添加到主页", "Added to home"));
    }

    fn move_pinned_tile_to_front(&mut self) {
        let Some(id) = self.home.tiles.get(self.home.focused_idx).and_then(|t| t.id.clone()) else {
            self.home.status_line = self
                .lang_text("当前块无法置顶", "Current tile cannot be pinned to top")
                .to_string();
            return;
        };
        let target_key = if let Some(rest) = id.strip_prefix("pin:pl:") {
            Some(format!("playlist:{}", rest))
        } else if let Some(dir) = id.strip_prefix("pin:local:") {
            let dir = if dir == "*" { String::new() } else { dir.to_string() };
            Some(format!("local:{}", dir))
        } else {
            None
        };
        let Some(target_key) = target_key else {
            self.home.status_line = self
                .lang_text("仅主页添加的块可置顶", "Only home-pinned tiles can be pinned to top")
                .to_string();
            return;
        };
        let Some(pos) = self
            .config
            .home_pinned
            .iter()
            .position(|p| p.unique_key().as_deref() == Some(target_key.as_str()))
        else {
            return;
        };
        if pos == 0 {
            return;
        }
        let tile = self.config.home_pinned.remove(pos);
        self.config.home_pinned.insert(0, tile);
        let _ = self.config.save();
        self.rebuild_home_pinned_tiles();
        self.home.status_line = self
            .lang_text("已置顶", "Pinned to top")
            .to_string();
        self.set_toast(self.lang_text("已置顶", "Pinned to top"));
    }

    fn start_delete_pinned_tile(&mut self) {
        let Some(tile) = self.home.tiles.get(self.home.focused_idx) else {
            return;
        };
        if !is_pinned_home_tile(tile) {            self.home.status_line = self
                .lang_text("仅主页添加的块可用 D 移除", "Only home-pinned tiles can be removed with D")
                .to_string();
            return;
        }
        self.home.delete_confirm = Some(self.home.focused_idx);
        self.home.status_line = self
            .lang_text(
                "按 Enter 确认移除，Esc 取消",
                "Press Enter to remove, Esc to cancel",
            )
            .to_string();
    }

    async fn start_collect_home_tile(&mut self) {
        let Some(tile) = self.home.tiles.get(self.home.focused_idx) else {
            return;
        };
        let Some(id) = tile.id.clone() else {
            self.home.status_line = self
                .lang_text("当前块无法收藏", "This tile cannot be collected")
                .to_string();
            return;
        };
        if id.starts_with("pin:") || id == HOME_DAILY_RECOMMEND_TILE_ID {
            self.home.status_line = self
                .lang_text("仅网络歌单块可用 Ctrl+D 收藏", "Only network playlist tiles can be collected with Ctrl+D")
                .to_string();
            return;
        }

        match self.api.playlist_detail(&id).await {
            Ok(response) if response_code(&response) == 200 => {
                let subscribed = response
                    .body
                    .pointer("/playlist/subscribed")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false);
                if subscribed {
                    self.home.status_line = self
                        .lang_text("该歌单已在收藏中", "This playlist is already collected")
                        .to_string();
                    self.set_toast(self.lang_text(
                        "该歌单已在收藏中",
                        "This playlist is already collected",
                    ));
                    return;
                }
            }
            Ok(response) => {
                self.home.status_line = format!(
                    "{}({}): {}",
                    self.lang_text("查询收藏状态失败", "Failed to check collect state"),
                    response_code(&response),
                    response_message(&response)
                );
                self.set_toast(format!(
                    "{}({}): {}",
                    self.lang_text("查询收藏状态失败", "Failed to check collect state"),
                    response_code(&response),
                    response_message(&response)
                ));
                return;
            }
            Err(err) => {
                self.home.status_line = format!(
                    "{}: {}",
                    self.lang_text("查询收藏状态失败", "Failed to check collect state"),
                    err
                );
                self.set_toast(format!(
                    "{}: {}",
                    self.lang_text("查询收藏状态失败", "Failed to check collect state"),
                    err
                ));
                return;
            }
        }

        self.home.collect_confirm = Some(self.home.focused_idx);
        self.home.status_line = self
            .lang_text(
                "按 Enter 确认收藏并添加主页，Esc 取消",
                "Press Enter to collect & add to home, Esc to cancel",
            )
            .to_string();
    }

    async fn confirm_collect_home_tile(&mut self) {
        let Some(idx) = self.home.collect_confirm.take() else {
            return;
        };
        let Some(tile) = self.home.tiles.get(idx).cloned() else {
            return;
        };
        let Some(id) = tile.id.clone() else {
            return;
        };
        if id.starts_with("pin:") || id == HOME_DAILY_RECOMMEND_TILE_ID {
            return;
        }

        let already_subscribed = match self.api.playlist_subscribe(&id, true).await {
            Ok(response) if response_code(&response) == 200 => false,
            Ok(response) => {
                match self.api.playlist_detail(&id).await {
                    Ok(detail) if response_code(&detail) == 200 => {
                        let subscribed = detail
                            .body
                            .pointer("/playlist/subscribed")
                            .and_then(|value| value.as_bool())
                            .unwrap_or(false);
                        if !subscribed {
                            self.home.status_line = format!(
                                "{}({}): {}",
                                self.lang_text("收藏失败", "Collect failed"),
                                response_code(&response),
                                response_message(&response)
                            );
                            return;
                        }
                        true
                    }
                    _ => {
                        self.home.status_line = format!(
                            "{}({}): {}",
                            self.lang_text("收藏失败", "Collect failed"),
                            response_code(&response),
                            response_message(&response)
                        );
                        return;
                    }
                }
            }
            Err(err) => {
                self.home.status_line = format!("{}: {}", self.lang_text("收藏失败", "Collect failed"), err);
                return;
            }
        };

        let pinned = crate::data::config::HomePinnedTile {
            kind: "playlist".to_string(),
            id: Some(id),
            title: tile.title,
            subtitle: tile.subtitle,
            cover_url: tile.cover.url,
            local_dir: None,
        };
        let key = pinned.unique_key();
        if self
            .config
            .home_pinned
            .iter()
            .any(|p| p.unique_key() == key)
        {
            self.home.status_line = self
                .lang_text("该歌单已在主页", "This playlist is already on home")
                .to_string();
            return;
        }
        self.config.home_pinned.push(pinned);
        let _ = self.config.save();
        self.rebuild_home_pinned_tiles();
        if already_subscribed {
            self.home.status_line = self
                .lang_text("已在收藏中，已添加到主页", "Already collected, added to home")
                .to_string();
            self.set_toast(
                self.lang_text("已在收藏中，已添加到主页", "Already collected, added to home"),
            );
        } else {
            self.home.status_line = self
                .lang_text("已收藏并添加到主页", "Collected and added to home")
                .to_string();
            self.set_toast(self.lang_text("已收藏并添加到主页", "Collected and added to home"));
        }
    }

    async fn start_collect_playlist(&mut self) {
        if !self.playlist.is_online_playlist {
            self.set_toast(self.lang_text(
                "仅歌单可收藏，专辑/每日推荐不支持",
                "Only playlists can be collected",
            ));
            return;
        }
        let Some(id) = self.playlist.id.clone() else {
            self.set_toast(self.lang_text("当前歌单不可收藏", "This playlist cannot be collected"));
            return;
        };

        match self.api.playlist_detail(&id).await {
            Ok(response) if response_code(&response) == 200 => {
                let subscribed = response
                    .body
                    .pointer("/playlist/subscribed")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false);
                if subscribed {
                    self.set_toast(self.lang_text(
                        "该歌单已在收藏中",
                        "This playlist is already collected",
                    ));
                    return;
                }
            }
            Ok(response) => {
                self.set_toast(format!(
                    "{}({}): {}",
                    self.lang_text("查询收藏状态失败", "Failed to check collect state"),
                    response_code(&response),
                    response_message(&response)
                ));
                return;
            }
            Err(err) => {
                self.set_toast(format!(
                    "{}: {}",
                    self.lang_text("查询收藏状态失败", "Failed to check collect state"),
                    err
                ));
                return;
            }
        }

        self.playlist.collect_confirm = true;
    }

    async fn confirm_collect_playlist(&mut self) {
        if !self.playlist.collect_confirm {
            return;
        }
        self.playlist.collect_confirm = false;
        let Some(id) = self.playlist.id.clone() else {
            return;
        };
        if !self.playlist.is_online_playlist {
            return;
        }

        match self.api.playlist_subscribe(&id, true).await {
            Ok(response) if response_code(&response) == 200 => {}
            Ok(response) => {
                self.set_toast(format!(
                    "{}({}): {}",
                    self.lang_text("收藏失败", "Collect failed"),
                    response_code(&response),
                    response_message(&response)
                ));
                return;
            }
            Err(err) => {
                self.set_toast(format!(
                    "{}: {}",
                    self.lang_text("收藏失败", "Collect failed"),
                    err
                ));
                return;
            }
        }

        if self.home_sidebar.user_id.is_some() {
            let _ = self.load_home_sidebar_playlists().await;
        }
        let title = if self.playlist.title.is_empty() {
            self.lang_text("该歌单", "the playlist").to_string()
        } else {
            self.playlist.title.clone()
        };
        self.set_toast(format!(
            "{} {}",
            self.lang_text("已收藏歌单", "Playlist collected"),
            title
        ));
    }

    fn confirm_delete_pinned_tile(&mut self) {
        let Some(idx) = self.home.delete_confirm.take() else {
            return;
        };
        let Some(id) = self.home.tiles.get(idx).and_then(|t| t.id.clone()) else {
            return;
        };
        let target_key = if let Some(rest) = id.strip_prefix("pin:pl:") {
            Some(format!("playlist:{}", rest))
        } else if let Some(dir) = id.strip_prefix("pin:local:") {
            let dir = if dir == "*" { String::new() } else { dir.to_string() };
            Some(format!("local:{}", dir))
        } else {
            None
        };
        let Some(target_key) = target_key else {
            return;
        };
        let before = self.config.home_pinned.len();
        self.config
            .home_pinned
            .retain(|p| p.unique_key().as_deref() != Some(target_key.as_str()));
        if self.config.home_pinned.len() == before {
            return;
        }
        let _ = self.config.save();
        self.rebuild_home_pinned_tiles();
        self.home.status_line = self
            .lang_text(
                "已从主页移除",
                "Removed from home",
            )
            .to_string();
        self.set_toast(self.lang_text("已从主页移除", "Removed from home"));
    }

    async fn confirm_unsubscribe_collected_playlist(&mut self) {
        let Some(idx) = self.home_sidebar.collected_unsubscribe_confirm.take() else {
            return;
        };
        let Some(item) = self.home_sidebar.collected_playlists.get(idx).cloned() else {
            return;
        };
        let Some(id) = item.id.clone() else {
            return;
        };

        match self.api.playlist_subscribe(&id, false).await {
            Ok(response) if response_code(&response) == 200 => {}
            Ok(response) => {
                self.home_sidebar.status_line = format!(
                    "{}({}): {}",
                    self.lang_text("取消收藏失败", "Unsubscribe failed"),
                    response_code(&response),
                    response_message(&response)
                );
                return;
            }
            Err(err) => {
                self.home_sidebar.status_line = format!(
                    "{}: {}",
                    self.lang_text("取消收藏失败", "Unsubscribe failed"),
                    err
                );
                return;
            }
        }

        self.home_sidebar.collected_playlists.remove(idx);
        let collected_len = self.home_sidebar.collected_playlists.len();
        self.home_sidebar.collected_focused_index = if collected_len == 0 {
            0
        } else {
            self.home_sidebar
                .collected_focused_index
                .min(collected_len.saturating_sub(1))
        };

        let target_key = format!("playlist:{}", id);
        let before = self.config.home_pinned.len();
        self.config
            .home_pinned
            .retain(|p| p.unique_key().as_deref() != Some(target_key.as_str()));
        let pinned_removed = self.config.home_pinned.len() != before;
        let _ = self.config.save();
        if pinned_removed {
            self.rebuild_home_pinned_tiles();
        }
        self.home_sidebar.status_line = self
            .lang_text(
                "已取消收藏（主页对应块一并移除）",
                "Unsubscribed (and its home tile removed)",
            )
            .to_string();
        self.set_toast(self.lang_text("已取消收藏", "Unsubscribed"));
    }

    fn confirm_delete_local_dir(&mut self) {
        let Some(removed) = self.home_sidebar.local_delete_confirm.take() else {
            return;
        };
        self.home_sidebar.local_dir_counts.remove(&removed);
        if let Some(idx) = self.home_sidebar.local_dirs.iter().position(|d| d == &removed) {
            self.home_sidebar.local_dirs.remove(idx);
        }
        if self.home_sidebar.focused_index > self.home_sidebar.local_dirs.len().saturating_add(1) {
            self.home_sidebar.focused_index = self.home_sidebar.local_dirs.len().saturating_add(1);
        }
        self.config.local_library_dirs = self.home_sidebar.local_dirs.clone();

        let target_key = format!("local:{}", removed);
        let before = self.config.home_pinned.len();
        self.config
            .home_pinned
            .retain(|p| p.unique_key().as_deref() != Some(target_key.as_str()));
        let pinned_removed = self.config.home_pinned.len() != before;

        let _ = self.config.save();
        if pinned_removed {
            self.rebuild_home_pinned_tiles();
        }
        self.home_sidebar.status_line = self
            .lang_text(
                "已删除目录（主页对应块一并移除）",
                "Directory removed (and its home tile)",
            )
            .to_string();
        self.set_toast(self.lang_text("已删除目录", "Directory removed"));
    }

    async fn confirm_delete_playlist_track(&mut self) {
        let Some(idx) = self.playlist.delete_confirm.take() else {
            return;
        };
        if idx >= self.playlist.tracks.len() {
            return;
        }
        let song_id = match self.playlist.tracks[idx].id.as_deref() {
            Some(id) if !id.is_empty() => id.to_string(),
            _ => return,
        };
        let playlist_id = match self.playlist.id.as_deref() {
            Some(id) => id.to_string(),
            None => return,
        };
        let title = self.playlist.tracks[idx].title.clone();
        let is_cloud = playlist_id == CLOUD_DISK_PLAYLIST_ID;
        if is_cloud {
            match self.api.user_cloud_del(&song_id).await {
                Ok(response) if response_code(&response) == 200 => {}
                Ok(response) => {
                    self.set_toast(format!(
                        "{}({}): {}",
                        self.lang_text("删除失败", "Delete failed"),
                        response_code(&response),
                        response_message(&response)
                    ));
                    return;
                }
                Err(err) => {
                    self.set_toast(format!(
                        "{}: {}",
                        self.lang_text("删除失败", "Delete failed"),
                        err
                    ));
                    return;
                }
            }
            self.start_cloud_disk_fetch(true);
        } else {
            match self
                .api
                .playlist_track_delete(&playlist_id, &[song_id])
                .await
            {
                Ok(response) if response_code(&response) == 200 => {}
                Ok(response) => {
                    self.set_toast(format!(
                        "{}({}): {}",
                        self.lang_text("移出失败", "Remove failed"),
                        response_code(&response),
                        response_message(&response)
                    ));
                    return;
                }
                Err(err) => {
                    self.set_toast(format!(
                        "{}: {}",
                        self.lang_text("移出失败", "Remove failed"),
                        err
                    ));
                    return;
                }
            }
        }

        self.playlist.tracks.remove(idx);
        let total = self.playlist.tracks.len();
        let tracks = self.playlist.tracks.clone();
        let flags = self.playlist_sort_flags(&tracks);
        self.playlist.set_tracks(tracks, &flags);
        if self.playlist.focused_idx >= total {
            self.playlist.focused_idx = total.saturating_sub(1);
        }
        self.set_toast(format!(
            "{}: {}",
            self.lang_text("已删除", "Deleted"),
            title
        ));
    }

    async fn confirm_delete_track_detail(&mut self) {
        let Some(d) = self.track_detail.as_ref() else {
            return;
        };
        let song_id = d.view.track.song_id.clone();
        let title = d.view.track.title.clone();
        let is_local = d.view.track.is_local;
        let file_path = d.view.track.file_path.clone();
        let lrc_path = d.view.track.lrc_path.clone();
        let in_cloud = self.cloud_song_ids.contains(&song_id);

        if in_cloud {
            match self.api.user_cloud_del(&song_id).await {
                Ok(response) if response_code(&response) == 200 => {}
                Ok(response) => {
                    self.set_toast(format!(
                        "{}({}): {}",
                        self.lang_text("删除失败", "Delete failed"),
                        response_code(&response),
                        response_message(&response)
                    ));
                    return;
                }
                Err(err) => {
                    self.set_toast(format!(
                        "{}: {}",
                        self.lang_text("删除失败", "Delete failed"),
                        err
                    ));
                    return;
                }
            }
            self.start_cloud_disk_fetch(true);
        } else if is_local {
            if let Some(ref path) = file_path {
                if let Err(e) = std::fs::remove_file(path) {
                    self.set_toast(format!(
                        "{}: {}",
                        self.lang_text("删除失败", "Delete failed"),
                        e
                    ));
                    return;
                }
                if let Some(ref lrc) = lrc_path {
                    let _ = std::fs::remove_file(lrc);
                }
                self.local_library.library.remove_cache_entry(path);
                self.local_library
                    .library
                    .tracks
                    .retain(|t| t.file_path != *path);
            }

            let is_playing = self
                .now_playing
                .as_ref()
                .map(|np| np.song_id == song_id)
                .unwrap_or(false);
            if is_playing {
                self.audio_player.stop();
                self.playback_state = PlaybackRuntimeState::Stopped;
                self.scrobble_start_time = None;
                self.scrobble_online_song_id = None;
            }
        } else {
            self.track_detail.as_mut().map(|d| d.delete_confirm = false);
            self.set_toast(
                self.lang_text("仅支持删除云盘或本地音乐", "Only cloud disk or local tracks can be deleted")
                    .to_string(),
            );
            return;
        }

        self.track_detail = None;
        self.set_toast(format!(
            "{}: {}",
            self.lang_text("已删除", "Deleted"),
            title
        ));
    }

    async fn confirm_delete_local_track(&mut self) {
        let Some(vis_idx) = self.local_library.delete_confirm.take() else {
            return;
        };
        let Some(actual_idx) = self.local_library.actual_index(vis_idx) else {
            return;
        };
        let Some(track) = self.local_library.library.tracks.get(actual_idx) else {
            return;
        };

        let file_path = track.file_path.clone();
        let lrc_path = track.lrc_path.clone();
        let title = track.title.clone();
        let song_id = track.song_id.clone();

        if let Err(e) = std::fs::remove_file(&file_path) {
            self.set_toast(format!(
                "{}: {}",
                self.lang_text("删除失败", "Delete failed"),
                e
            ));
            return;
        }
        if let Some(ref lrc) = lrc_path {
            let _ = std::fs::remove_file(lrc);
        }

        self.local_library.library.tracks.remove(actual_idx);
        self.local_library
            .library
            .remove_cache_entry(&file_path);
        let flags = self.local_sort_flags();
        self.local_library.rebuild_visible(&flags);
        self.rebuild_local_copy_index();

        let is_playing = self
            .now_playing
            .as_ref()
            .map(|np| np.song_id == song_id)
            .unwrap_or(false);
if is_playing {
self.audio_player.stop();
              self.playback_state = PlaybackRuntimeState::Stopped;
              self.scrobble_start_time = None;
              self.scrobble_online_song_id = None;
        }

        let total = self.local_library.library.len();
        if self.local_library.focused_idx >= total {
            self.local_library.focused_idx = total.saturating_sub(1);
        }
        self.set_toast(format!(
            "{}: {}",
            self.lang_text("已删除", "Deleted"),
            title
        ));
    }

    async fn load_home_sidebar_playlists(&mut self) -> Result<()> {
        self.home_sidebar.loading = true;

        let result = (async || -> Result<()> {
            let account = match self.api.user_account().await {
                Ok(v) => v,
                Err(_) => self.api.login_status().await?,
            };
            let account_code = response_code(&account);
            if account_code != 200 {
                return Err(anyhow!(
                    "{}({}): {}",
                    self.lang_text("账号信息请求失败", "Failed to fetch account profile"),
                    account_code,
                    response_message(&account)
                ));
            }

            let uid = extract_current_user_id(&account).ok_or_else(|| {
                anyhow!(self.lang_text("未找到当前用户 ID", "Current user id not found"))
            })?;
            let user_name = extract_current_user_name(&account)
                .unwrap_or_else(|| self.lang_text("当前用户", "Current User").to_string());
            let avatar_url = extract_current_user_avatar_url(&account);
            let signature = extract_current_user_signature(&account);
            let user_level = extract_current_user_level(&account);
            let vip_type = extract_current_user_vip_type(&account);

            let created_response = self
                .api
                .user_playlist_create(&uid, HOME_SIDEBAR_PLAYLIST_LIMIT, 0)
                .await?;
            let created_code = response_code(&created_response);
            if created_code != 200 {
                return Err(anyhow!(
                    "{}({}): {}",
                    self.lang_text("创建歌单请求失败", "Created playlists request failed"),
                    created_code,
                    response_message(&created_response)
                ));
            }

            let collected_response = self
                .api
                .user_playlist_collect(&uid, HOME_SIDEBAR_PLAYLIST_LIMIT, 0)
                .await?;
            let collected_code = response_code(&collected_response);
            if collected_code != 200 {
                return Err(anyhow!(
                    "{}({}): {}",
                    self.lang_text("收藏歌单请求失败", "Collected playlists request failed"),
                    collected_code,
                    response_message(&collected_response)
                ));
            }

            let created_playlists = parse_home_sidebar_playlists(&created_response);
            let collected_playlists = parse_home_sidebar_playlists(&collected_response);

            self.home_sidebar.user_id = Some(uid);
            self.home_sidebar.liked_playlist_id = extract_liked_playlist_id(&account);
            self.home_sidebar.user_name = user_name;
            self.home_sidebar.avatar_url = avatar_url;
            if let Some(url) = self.home_sidebar.avatar_url.clone() {
                self.home_sidebar
                    .avatar_cover
                    .load(self.api.clone(), url);
            }
            self.home_sidebar.signature = signature;
            self.home_sidebar.user_level = user_level;
            self.home_sidebar.vip_type = vip_type;
            // Fetch user level from dedicated endpoint (not in account response)
            if let Ok(level_resp) = self.api.user_level().await {
                if response_code(&level_resp) == 200 {
                    if let Some(lvl) = level_resp
                        .body
                        .pointer("/data/level")
                        .and_then(|v| v.as_u64())
                        .or_else(|| level_resp.body.pointer("/level").and_then(|v| v.as_u64()))
                    {
                        self.home_sidebar.user_level = lvl as u32;
                    }
                }
            }
            self.home_sidebar.created_playlists = created_playlists;
            self.home_sidebar.collected_playlists = collected_playlists;
            self.load_cloud_disk_summary().await;
            self.ensure_cloud_disk_in_created();
            self.start_cloud_disk_fetch(false);
            self.home_sidebar.clamp_focus();

            self.fetch_sidebar_listen_stats().await;
            self.home_sidebar.status_line = self.build_sidebar_status_line();

            Ok(())
        })()
        .await;

        self.home_sidebar.loading = false;
        self.ensure_cloud_disk_in_created();
        result
    }

    fn ensure_cloud_disk_in_created(&mut self) {
        let already_first = self
            .home_sidebar
            .created_playlists
            .first()
            .map(|item| item.id.as_deref() == Some(CLOUD_DISK_PLAYLIST_ID))
            .unwrap_or(false);
        if already_first {
            return;
        }
        self.home_sidebar.created_playlists.insert(
            0,
            HomeSidebarPlaylist {
                id: Some(CLOUD_DISK_PLAYLIST_ID.to_string()),
                title: self.lang_text("音乐网盘", "Cloud Disk").to_string(),
                creator: self.lang_text("网易云音乐", "Netease Cloud Music").to_string(),
                track_count: self.home_sidebar.cloud_count,
                cover_url: self.home_sidebar.cloud_cover_url.clone(),
            },
        );
    }

    async fn load_cloud_disk_summary(&mut self) {
        let (cloud_count, cloud_cover_url, used_size, total_size) = match self.api.user_cloud(1, 0).await {
            Ok(response) => {
                let count = response
                    .body
                    .get("count")
                    .and_then(|value| value.as_u64())
                    .map(|value| value as usize)
                    .unwrap_or(0);
                let cover = response
                    .body
                    .get("data")
                    .and_then(|value| value.as_array())
                    .and_then(|items| items.first())
                    .and_then(cloud_item_cover_url);
                let used = response.body.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
                let total = response.body.get("maxSize").and_then(|v| v.as_u64()).unwrap_or(0);
                (count, cover, used, total)
            }
            Err(_) => (0, None, 0, 0),
        };

        self.home_sidebar.cloud_count = cloud_count;
        self.home_sidebar.cloud_cover_url = cloud_cover_url.clone();
        self.home_sidebar.cloud_used_size = used_size;
        self.home_sidebar.cloud_total_size = total_size;

        if let Some(first) = self.home_sidebar.created_playlists.first_mut() {
            if first.id.as_deref() == Some(CLOUD_DISK_PLAYLIST_ID) {
                first.track_count = cloud_count;
                if first.cover_url.is_none() {
                    first.cover_url = cloud_cover_url;
                }
            }
        }
    }

    pub(crate) fn start_cloud_disk_fetch(&mut self, force: bool) {
        if self.cloud_disk_loading {
            return;
        }
        if !force && self.home_sidebar.cloud_loaded {
            return;
        }
        let (res_tx, res_rx) = mpsc::channel::<CloudDiskFetchResult>();
        self.cloud_disk_fetch_rx = Some(res_rx);
        self.cloud_disk_loading = true;
        let worker = loop_cloud_disk_fetch(self.api.clone(), res_tx);
        tokio::spawn(worker);
    }

    fn tick_cloud_disk_fetch(&mut self) {
        let Some(rx) = self.cloud_disk_fetch_rx.as_mut() else {
            return;
        };
        loop {
            match rx.try_recv() {
                Ok(result) => {
                    self.cloud_disk_loading = false;
                    self.cloud_disk_fetch_rx = None;
                    if let Some(items) = result.items {
                        self.apply_cloud_disk_items(items, result.song_ids);
                    }
                    return;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.cloud_disk_loading = false;
                    self.cloud_disk_fetch_rx = None;
                    return;
                }
            }
        }
    }

    /// 识别结果是否正是主播放器当前在放的那首歌（自识别）。
    /// 在线曲直接比 song_id；本地曲经匹配缓存判等。
    #[cfg(feature = "recognize")]
    fn recognition_is_self(&self, res: &crate::app::RecognitionOutcome) -> bool {
        // 只有主播放器确实在放（是声源）才算自识别；暂停/停止时听到的音频是外部源，
        // 应走 start_ms 推出的 P0 基准，否则会锚到主播放器冻结的位置导致弹窗恒落同一点。
        if self.audio_player.state() != AudioPlayerState::Playing {
            return false;
        }
        let Some(now) = self.now_playing.as_ref() else {
            return false;
        };
        if !now.is_local {
            return now.song_id == res.song_id;
        }
        let Some(path) = now.file_path.as_ref() else {
            return false;
        };
        let Some(track) = self
            .local_library
            .library
            .tracks
            .iter()
            .find(|t| t.file_path == *path)
        else {
            return false;
        };
        self.local_track_matched_song_id(track).as_deref() == Some(res.song_id.as_str())
    }

    fn tick_recognize(&mut self) {
        #[cfg(feature = "recognize")]
        {
            let Some(rx) = self.recognition_rx.as_mut() else {
                return;
            };
            loop {
                match rx.try_recv() {
                    Ok(out) => {
                        self.recognition_rx = None;
                        match out {
                            Ok(res) => {
                                eprintln!(
                                    "[RECOGNIZE-DEBUG] matched song_id={} name={} artist={} in_cloud={}",
                                    res.song_id,
                                    res.song_name,
                                    res.artist,
                                    self.cloud_song_ids.contains(&res.song_id)
                                );
                                let is_self = self.recognition_is_self(&res);
                                eprintln!(
                                    "[RECOGNIZE-NODE] main_at_result={}ms matched_start_ms={}ms diff={}ms is_self={}",
                                    self.audio_player.position().as_millis(),
                                    res.start_ms,
                                    self.audio_player.position().as_millis() as i64 - res.start_ms,
                                    is_self,
                                );
                                // 开播基准/锚点：自识别对主播放器（采集起点位置+采集时刻），
                                // 外部源对「外部源在采集起点的真实位置 P0 + 采集时刻」。
                                // P0 = start_ms − Δ − from_used，其中 Δ = 录音开始−采集开始，
                                // 使 seek_start = P0 + (解码−采集开始) = 外部源在解码时刻的真实位置，
                                // 对 onset 检测成功/失败均成立。
                                let (anchor, base_ms) = if is_self {
                                    (
                                        self.recognition_capture_started,
                                        self.recognition_capture_main_pos,
                                    )
                                } else {
                                    let delta_ms = self
                                        .recognition_capture_started
                                        .map(|cs| {
                                            res.record_started_at
                                                .saturating_duration_since(cs)
                                                .as_millis() as i64
                                        })
                                        .unwrap_or(0);
                                    let correction_ms =
                                        delta_ms + (res.from_used * 1000.0) as i64;
                                    let base = (res.start_ms - correction_ms).max(0) as u64;
                                    eprintln!(
                                        "[RECOGNIZE-BASE] start_ms={} delta_ms={} from_used={} base_ms={}",
                                        res.start_ms,
                                        delta_ms,
                                        res.from_used,
                                        base,
                                    );
                                    (self.recognition_capture_started, base)
                                };
                                self.recognition.phase = RecognitionPhase::Result;
                                self.recognition.result = Some(res.clone());
                                // 识别成功即用独立播放器自动播放，从命中位置继续。
                                if self.recognize_player.is_none() {
                                    self.recognize_player = Some(RecognizePlayer::new(
                                        &self.config,
                                        self.api.clone(),
                                    ));
                                }
                                self.recognize_player
                                    .as_mut()
                                    .expect("recognize player just created")
                                    .play(&res, anchor, base_ms);
                                self.start_recognize_lyrics_fetch(res.song_id.clone());
                            }
                            Err(e) => {
                                self.recognition.phase = RecognitionPhase::Error;
                                self.recognition.error = Some(e);
                            }
                        }
                        return;
                    }
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Disconnected) => {
                        self.recognition_rx = None;
                        return;
                    }
                }
            }
        }
    }

    /// 为识别结果曲目异步抓取歌词（一次/曲），经 mpsc 回传。
    fn start_recognize_lyrics_fetch(&mut self, song_id: String) {
        #[cfg(feature = "recognize")]
        {
            self.recognize_lyrics = Vec::new();
            self.recognize_lyrics_loading = true;
            self.recognize_lyrics_rx = None;
            self.recognize_cover = CoverFetchState::default();
            let in_cloud = self.cloud_song_ids.contains(&song_id);
            eprintln!(
                "[RECOGNIZE-DEBUG] lyrics_fetch song_id={song_id} in_cloud={in_cloud} cloud_len={}",
                self.cloud_song_ids.len()
            );
            let mut api = self.api.clone();
            let (tx, rx) = mpsc::channel::<RecognizeFetchResult>();
            self.recognize_lyrics_rx = Some(rx);
            tokio::spawn(async move {
                let sid = song_id.clone();
                let lyrics = async {
                    let resp = api.lyric(&sid).await.map_err(|e| e.to_string())?;
                    let lrc = resp.body.pointer("/lrc/lyric").and_then(|v| v.as_str());
                    eprintln!(
                        "[RECOGNIZE-DEBUG] /lyric sid={sid} has_lrc={} lrc_head={:?}",
                        lrc.is_some(),
                        lrc.map(|s| s.chars().take(60).collect::<String>())
                    );
                    let Some(raw) = lrc else {
                        return Err("无歌词".to_string());
                    };
                    let parsed = parse_lrc(raw).or_else(|| parse_plain_lyrics(raw));
                    let trans = resp
                        .body
                        .pointer("/tlyric/lyric")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                        .filter(|s| !s.trim().is_empty());
                    let roma = resp
                        .body
                        .pointer("/romalrc/lyric")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                        .filter(|s| !s.trim().is_empty());
                    parsed
                        .map(|lines| merge_lyric_subtitles(lines, trans.as_deref(), roma.as_deref()))
                        .ok_or_else(|| "无歌词".to_string())
                }
                .await;
                let cover_url = async {
                    let detail = api.song_detail(&sid).await.ok()?;
                    detail
                        .body
                        .pointer("/songs/0/al/picUrl")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                        .or_else(|| {
                            detail
                                .body
                                .pointer("/songs/0/album/picUrl")
                                .and_then(|v| v.as_str())
                                .map(str::to_string)
                        })
                }
                .await;
                let _ = tx.send(RecognizeFetchResult { lyrics, cover_url });
            });
        }
    }

    /// 排空识别弹窗歌词抓取结果。
    fn tick_recognize_lyrics(&mut self) {
        let Some(rx) = self.recognize_lyrics_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(result) => {
                match result.lyrics {
                    Ok(lines) => self.recognize_lyrics = lines,
                    Err(_) => {}
                }
                self.recognize_lyrics_loading = false;
                if let Some(url) = result.cover_url {
                    if self.recognize_cover.url.as_deref() != Some(url.as_str()) {
                        self.recognize_cover.load(self.api.clone(), url);
                    }
                }
            }
            Err(TryRecvError::Disconnected) => {
                self.recognize_lyrics_loading = false;
            }
            Err(TryRecvError::Empty) => self.recognize_lyrics_rx = Some(rx),
        }
    }

    fn start_song_recognition(&mut self) {
        #[cfg(feature = "recognize")]
        {
            use std::sync::mpsc;
            if self.recognition.active() {
                return;
            }
            // 新识别会话开始：丢弃上一轮弹窗播放器。
            self.recognition_capture_main_pos = self.audio_player.position().as_millis() as u64;
            self.recognition_capture_started = Some(Instant::now());
            eprintln!(
                "[RECOGNIZE-START] main_at_capture_start={}ms song={}",
                self.audio_player.position().as_millis(),
                self.now_playing
                    .as_ref()
                    .map(|t| t.song_id.as_str())
                    .unwrap_or(""),
            );
            self.recognize_player = None;
            self.recognize_drag_progress_ratio = None;
            self.recognize_drag_last_seek_at = None;
            self.recognize_progress_hit = None;
            self.recognize_lyrics = Vec::new();
            self.recognize_lyrics_loading = false;
            self.recognize_lyrics_rx = None;
            self.recognize_cover = CoverFetchState::default();
            let Some(sink) = crate::audio::recognize::detect_active_sink() else {
                self.recognition.phase = RecognitionPhase::Error;
                self.recognition.error = Some(
                    self.lang_text("未找到活动音频输出设备", "No active audio output device found")
                        .to_string(),
                );
                return;
            };
            let assets_dir = crate::data::assets::resolve_asset_root().join("recognize");
            let (tx, rx) = mpsc::channel::<Result<RecognitionOutcome, String>>();
            self.recognition_rx = Some(rx);
            self.recognition.phase = RecognitionPhase::Capturing;
            self.recognition.result = None;
            self.recognition.error = None;
            tokio::spawn(async move {
                let res = tokio::task::spawn_blocking(move || {
                    crate::audio::recognize::run_recognition(&sink, &assets_dir, 7)
                })
                .await;
                let out = match res {
                    Ok(Ok(r)) => Ok(RecognitionOutcome {
                        song_name: r.song_name,
                        artist: r.artist,
                        album: r.album,
                        song_id: r.song_id,
                        duration_ms: r.duration_ms,
                        start_ms: r.start_ms,
                        audio_onset: r.audio_onset,
                        record_started_at: r.record_started_at,
                        from_used: r.from_used,
                    }),
                    Ok(Err(e)) => Err(e),
                    Err(e) => Err(format!("识别任务异常: {e}")),
                };
                let _ = tx.send(out);
            });
        }
        #[cfg(not(feature = "recognize"))]
        {
            self.set_toast(
                "听歌识曲未启用（需 --features recognize 构建）/ Song recognition not enabled",
            );
        }
    }

    async fn handle_recognize_key(&mut self, key: KeyEvent) {
        match self.recognition.phase {
            RecognitionPhase::Capturing => {
                if matches!(key.code, KeyCode::Esc) {
                    self.recognition.phase = RecognitionPhase::Idle;
                    #[cfg(feature = "recognize")]
                    {
                        self.recognition_rx = None;
                    }
                }
            }
            RecognitionPhase::Result => {
                // 云盘改写确认框弹出期间，仅响应 Enter/Esc。
                if self.recognition.cloud_rewrite.is_some() {
                    match key.code {
                        KeyCode::Enter => self.confirm_recognize_cloud_rewrite().await,
                        KeyCode::Esc => self.recognition.cloud_rewrite = None,
                        _ => {}
                    }
                    return;
                }
                match key.code {
                KeyCode::Char(' ') => {
                    if let Some(rp) = self.recognize_player.as_mut() {
                        rp.toggle_play_pause();
                    }
                }
                KeyCode::Char('l') | KeyCode::Char('L') => {
                    if let Some(res) = &self.recognition.result {
                        let song_id = res.song_id.clone();
                        self.toggle_like_song_id(song_id).await;
                    }
                }
                KeyCode::Esc => {
                    self.recognize_player = None;
                    self.recognize_drag_progress_ratio = None;
                    self.recognize_drag_last_seek_at = None;
                    self.recognize_progress_hit = None;
                    self.recognize_lyrics = Vec::new();
                    self.recognize_lyrics_loading = false;
                    self.recognize_lyrics_rx = None;
                    self.recognize_cover = CoverFetchState::default();
                    self.recognition.phase = RecognitionPhase::Idle;
                    self.recognition.result = None;
                }
                _ => {
                    // O 键：主播放器播放本地文件时，把识别到歌曲的元数据写入该本地文件
                    // （直达 SaveConfirm，识别结果即元数据来源）。
                    if keybind_matches(&self.config.keybind_save_metadata_focused, key) {
                        self.start_recognize_save_metadata().await;
                        return;
                    }
                    // N 键：把所识别歌曲设为主播放器队列的下一首播放（toggle_next_up 标记语义）。
                    if keybind_matches(&self.config.keybind_list_next_up, key) {
                        if let Some(res) = self.recognition.result.clone() {
                            // 解析封面 URL：优先复用结果页已抓到的封面；未就绪则 song_detail 兜底，
                            // 使云端曲在主页播放时走正常后台封面抓取（否则 cover_url=None 永不加载封面）。
                            let cover_url = if let Some(url) = self.recognize_cover.url.clone() {
                                Some(url)
                            } else {
                                self.api
                                    .song_detail(&res.song_id)
                                    .await
                                    .ok()
                                    .and_then(|d| {
                                        d.body
                                            .pointer("/songs/0/al/picUrl")
                                            .and_then(|v| v.as_str())
                                            .map(str::to_string)
                                            .or_else(|| {
                                                d.body
                                                    .pointer("/songs/0/album/picUrl")
                                                    .and_then(|v| v.as_str())
                                                    .map(str::to_string)
                                            })
                                    })
                            };
                            let track = PlaybackTrack {
                                song_id: res.song_id,
                                title: res.song_name,
                                artist: res.artist,
                                album: res.album,
                                duration_ms: res.duration_ms,
                                cover_url,
                                cover: None,
                                lyrics: None,
                                is_local: false,
                                file_path: None,
                                lrc_path: None,
                                file_name: None,
                                file_size: None,
                                bitrate_kbps: None,
                                sample_rate: None,
                                bit_depth: None,
                            };
                            self.toggle_next_up(track);
                        }
                        return;
                    }
                    // G 键下载所识别歌曲（复用主页下载管线：预解析 URL → 确认弹窗）。
                    if keybind_matches(&self.config.keybind_download_song, key) {
                        if let Some(res) = self.recognition.result.clone() {
                            self.prepare_song_download(
                                &res.song_id,
                                &res.song_name,
                                &res.artist,
                                res.duration_ms,
                            )
                            .await;
                        }
                        return;
                    }
                    // I 键打开所识别歌曲的详情页（复用主页 open_track_detail），
                    // 不打断结果页歌曲的播放；详情页 Esc 关闭后返回结果页。
                    if keybind_matches(&self.config.keybind_open_track_detail, key) {
                        if let Some(res) = self.recognition.result.clone() {
                            let track = PlaybackTrack {
                                song_id: res.song_id,
                                title: res.song_name,
                                artist: res.artist,
                                album: res.album,
                                duration_ms: res.duration_ms,
                                cover_url: None,
                                cover: None,
                                lyrics: None,
                                is_local: false,
                                file_path: None,
                                lrc_path: None,
                                file_name: None,
                                file_size: None,
                                bitrate_kbps: None,
                                sample_rate: None,
                                bit_depth: None,
                            };
                            self.open_track_detail(track).await;
                        }
                    }
                    // U 键：主页正播放网盘音乐时，把该网盘曲目数据改写为识别到的歌曲数据
                    // （弹横向比较确认框，Enter 应用 / Esc 取消）。
                    if keybind_matches(&self.config.keybind_cloud_song_match, key) {
                        let Some(now) = self.now_playing.clone() else {
                            self.set_toast(self.lang_text(
                                "当前无播放，无法改写网盘数据",
                                "Nothing playing to rewrite cloud data",
                            ));
                            return;
                        };
                        if !self.cloud_song_ids.contains(&now.song_id) {
                            self.set_toast(self.lang_text(
                                "当前播放不是网盘音乐",
                                "Currently playing is not a cloud disk track",
                            ));
                            return;
                        }
                        if self.recognition.result.is_some() {
                            self.recognition.cloud_rewrite = Some(RecognizeCloudRewriteConfirm {
                                cloud_song_id: now.song_id,
                                cloud_title: now.title,
                                cloud_artist: now.artist,
                                cloud_album: now.album,
                                cloud_duration_ms: now.duration_ms,
                            });
                        }
                        return;
                    }
                }
                }
            },
            RecognitionPhase::Error => {
                if matches!(key.code, KeyCode::Esc | KeyCode::Enter) {
                    self.recognition.phase = RecognitionPhase::Idle;
                    self.recognition.error = None;
                }
            }
            RecognitionPhase::Idle => {}
        }
    }

    async fn handle_spectrogram_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.spectrogram = None;
                self.spectrogram_rx = None;
            }
            KeyCode::Char('f') | KeyCode::Char('p') => {
                let (file_path, new_window, new_palette) = {
                    let Some(state) = self.spectrogram.as_ref() else {
                        return;
                    };
                    let fp = state.file_path.clone();
                    let w = if key.code == KeyCode::Char('f') { state.window.next() } else { state.window };
                    let p = if key.code == KeyCode::Char('p') { state.palette.next() } else { state.palette };
                    (fp, w, p)
                };
                if let Some(ref mut state) = self.spectrogram {
                    state.window = new_window;
                    state.palette = new_palette;
                    state.image_bytes = None;
                    state.error = None;
                    state.loading = true;
                }
                self.config.spectrogram_palette = new_palette.as_str().to_string();
                self.config.spectrogram_window = new_window.as_str().to_string();
                let _ = self.config.save();
                self.spectrogram_rx = Some(
                    crate::ui::spectrogram::start_spectrogram_generation(
                        file_path, new_palette, new_window,
                    ),
                );
            }
            _ => {}
        }
    }

    fn tick_spectrogram(&mut self) {
        if self.spectrogram.is_none() {
            return;
        }
        if let Some(rx) = &self.spectrogram_rx {
            match rx.try_recv() {
                Ok(result) => {
                    match result {
                        Ok(png_bytes) => {
                            if let Some(ref mut state) = self.spectrogram {
                                state.image_bytes = Some(png_bytes);
                                state.loading = false;
                            }
                        }
                        Err(e) => {
                            if let Some(ref mut state) = self.spectrogram {
                                state.error = Some(e);
                                state.loading = false;
                            }
                        }
                    }
                    self.spectrogram_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if let Some(ref mut state) = self.spectrogram {
                        state.error = Some("spectrogram generation failed".into());
                        state.loading = false;
                    }
                    self.spectrogram_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    /// 应用识别结果页 U 键的网盘改写：把当前网盘曲目的在线数据改写为识别到的歌曲数据。
    async fn confirm_recognize_cloud_rewrite(&mut self) {
        let Some(confirm) = self.recognition.cloud_rewrite.clone() else {
            return;
        };
        let Some(res) = self.recognition.result.clone() else {
            self.recognition.cloud_rewrite = None;
            return;
        };
        let uid = match self.resolve_current_user_id().await {
            Ok(uid) => uid,
            Err(err) => {
                self.set_toast(format!(
                    "{}: {}",
                    self.lang_text("获取用户失败", "Failed to get user"),
                    err
                ));
                return;
            }
        };
        match self
            .api
            .cloud_match(&uid, &confirm.cloud_song_id, &res.song_id)
            .await
        {
            Ok(resp) if response_code(&resp) == 200 => {
                self.apply_cloud_match_to_local_item(
                    &confirm.cloud_song_id,
                    &res.song_name,
                    &res.artist,
                    Some(res.album.as_str()),
                );
                self.start_cloud_disk_fetch(true);
                self.set_toast(format!(
                    "{} {} - {}",
                    self.lang_text("已匹配", "Matched"),
                    res.song_name,
                    res.artist
                ));
                self.recognition.cloud_rewrite = None;
            }
            Ok(resp) => {
                let code = response_code(&resp);
                let msg = response_message(&resp);
                self.set_toast(format!(
                    "{} ({}): {}",
                    self.lang_text("匹配失败", "Match failed"),
                    code,
                    msg
                ));
            }
            Err(err) => {
                self.set_toast(format!("匹配失败: {err}"));
            }
        }
    }

    async fn tick_track_comments(&mut self) {
        let Some(detail) = self.track_detail.as_mut() else {
            return;
        };
        if detail.view.comments_rx.is_none() {
            return;
        }
        let failed = matches!(detail.view.drain_comments(), crate::track_detail::CommentDrain::Failed);
        if failed {
            let sid = detail.view.track.song_id.clone();
            self.load_track_comments_page(&sid, 0).await;
        }
    }

    fn tick_track_detail_info(&mut self) {
        let Some(rx) = self.detail_info_rx.as_ref() else {
            return;
        };
        loop {
            match rx.try_recv() {
                Ok(DetailInfoUpdate::CommentTotal(total)) => {
                    if let Some(ref mut d) = self.track_detail {
                        d.view.all_comments_count = total;
                    }
                }
                Ok(DetailInfoUpdate::RedCount(count)) => {
                    if let Some(ref mut d) = self.track_detail {
                        d.view.red_count = count;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.detail_info_rx = None;
                    break;
                }
            }
        }
    }

    async fn start_cloud_upload(
        &mut self,
        file_path: std::path::PathBuf,
        song_id: String,
        title: String,
        artist: String,
        album: String,
        duration_ms: i64,
        uid: String,
        keep_local: bool,
    ) {
        if self.cloud_upload_req_tx.is_none() {
            let (req_tx, req_rx) = tokio::sync::mpsc::channel::<CloudUploadRequest>(32);
            let (res_tx, res_rx) = mpsc::channel::<CloudUploadEvent>();
            self.cloud_upload_req_tx = Some(req_tx);
            self.cloud_upload_rx = Some(res_rx);
            let worker = loop_cloud_upload_queue(self.api.clone(), req_rx, res_tx);
            tokio::spawn(worker);
        }
        let id = self.cloud_upload_next_id;
        self.cloud_upload_next_id += 1;
        let file_name = file_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("song")
            .to_string();
        self.cloud_upload_tasks.push(CloudUploadTask {
            id,
            file_name,
            title: title.clone(),
            status: CloudUploadStatus::Queued,
            sent: 0,
            total: 0,
            message: String::new(),
            keep_local,
            dest_path: Some(file_path.clone()),
        });
        if let Some(tx) = self.cloud_upload_req_tx.as_ref() {
            let _ = tx
                .send(CloudUploadRequest {
                    id,
                    file_path,
                    song_id,
                    title,
                    artist,
                    album,
                    duration_ms,
                    uid,
                })
                .await;
        }
    }

    fn apply_cloud_upload_event(&mut self, event: CloudUploadEvent) {
        match event {
            CloudUploadEvent::Started { id } => {
                if let Some(task) = self
                    .cloud_upload_tasks
                    .iter_mut()
                    .find(|t| t.id == id)
                {
                    task.status = CloudUploadStatus::Running(ncm_api::CloudUploadStage::Checking);
                }
            }
            CloudUploadEvent::Stage { id, stage } => {
                if let Some(task) = self
                    .cloud_upload_tasks
                    .iter_mut()
                    .find(|t| t.id == id)
                {
                    task.status = CloudUploadStatus::Running(stage);
                }
            }
            CloudUploadEvent::Progress { id, sent, total } => {
                if let Some(task) = self
                    .cloud_upload_tasks
                    .iter_mut()
                    .find(|t| t.id == id)
                {
                    task.sent = sent;
                    task.total = total;
                }
            }
            CloudUploadEvent::Finished { id, ok, message } => {
                let title = self
                    .cloud_upload_tasks
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.title.clone());
                let Some(task) = self.cloud_upload_tasks.iter_mut().find(|t| t.id == id) else {
                    return;
                };
                task.status = if ok {
                    CloudUploadStatus::Done
                } else {
                    CloudUploadStatus::Failed
                };
                task.message = message.clone();
                if ok {
                    if !task.keep_local {
                        if let Some(dest_path) = task.dest_path.take() {
                            if let Err(e) = fs::remove_file(&dest_path) {
                                eprintln!(
                                    "[CNMPlayer] failed to remove uploaded local file {:?}: {e}",
                                    dest_path
                                );
                            }
                        }
                    }
                    let msg = format!(
                        "{} {} {}",
                        self.lang_text("已上传", "Uploaded"),
                        title.unwrap_or_default(),
                        self.lang_text("到云盘", "to cloud disk")
                    );
                    self.set_toast(msg.clone());
                    self.local_library.status_line = msg;
                    self.start_cloud_disk_fetch(true);
                } else {
                    let msg = format!(
                        "{}: {}",
                        self.lang_text("上传失败", "Upload failed"),
                        message
                    );
                    self.set_toast(msg.clone());
                    self.local_library.status_line = msg;
                }
            }
        }
    }

fn tick_cloud_upload(&mut self) {
         let Some(rx) = self.cloud_upload_rx.as_mut() else {
             return;
         };
         let mut events = Vec::new();
         let mut disconnected = false;
         loop {
             match rx.try_recv() {
                 Ok(event) => events.push(event),
                 Err(TryRecvError::Empty) => break,
                 Err(TryRecvError::Disconnected) => {
                     disconnected = true;
                     break;
                 }
             }
         }
         if disconnected {
             self.cloud_upload_rx = None;
         }
         for event in events {
             self.apply_cloud_upload_event(event);
         }
     }

    fn compute_download_file_name(
        &self,
        title: &str,
        artist: &str,
        format_type: &str,
        url: &str,
    ) -> String {
        let ext = audio_extension_from_format(format_type, url);
        let base = sanitize_file_name(&apply_download_naming_pattern(
            &self.config.download_naming_pattern,
            title,
            artist,
            &self.config.download_artist_separator,
        ));
        format!("{}.{}", base, ext)
    }

    pub(crate) async fn start_download_inner(
        &mut self,
        song_id: &str,
        title: &str,
        artist: &str,
        quality: String,
        preset_url: Option<String>,
        format_type: String,
    ) {
        if self.download_req_tx.is_none() {
            let (req_tx, req_rx) = tokio::sync::mpsc::channel::<DownloadRequest>(32);
            let (res_tx, res_rx) = mpsc::channel::<DownloadEvent>();
            self.download_req_tx = Some(req_tx);
            self.download_rx = Some(res_rx);
            let worker = loop_download_queue(self.api.clone(), req_rx, res_tx);
            tokio::spawn(worker);
        }
        let id = self.download_next_id;
        self.download_next_id += 1;
        let dest_dir = self.config.download_path.clone();
        self.download_tasks.push(DownloadTask {
            id,
            song_id: song_id.to_string(),
            title: title.to_string(),
            artist: artist.to_string(),
            status: DownloadStatus::Resolving,
            sent: 0,
            total: 0,
            message: String::new(),
            dest_path: None,
        });
        if let Some(tx) = self.download_req_tx.as_ref() {
            let _ = tx
                .send(DownloadRequest {
                    id,
                    song_id: song_id.to_string(),
                    title: title.to_string(),
                    artist: artist.to_string(),
                    album: String::new(),
                    quality,
                    dest_dir,
                    naming_pattern: self.config.download_naming_pattern.clone(),
                    artist_separator: self.config.download_artist_separator.clone(),
                    write_metadata: self.config.write_metadata_after_download
                        == crate::data::config::WriteMetadataMode::Auto,
                    proxy_enabled: self.config.proxy_enabled,
                    proxy_address: self.config.proxy_address.clone(),
                    preset_url,
                    format_type,
                })
                .await;
        }
    }

    /// Start a non-blocking download that, on completion, automatically triggers
    /// a cloud upload. Used by UploadOnly / DownloadAndUpload actions.
    ///
    /// Reuses the existing `loop_download_queue` background worker so the
    /// download appears in the B-panel Download tab (non-blocking, with progress).
    async fn start_upload_after_download(&mut self, confirm: DownloadConfirmState) {
        if self.download_req_tx.is_none() {
            let (req_tx, req_rx) = tokio::sync::mpsc::channel::<DownloadRequest>(32);
            let (res_tx, res_rx) = mpsc::channel::<DownloadEvent>();
            self.download_req_tx = Some(req_tx);
            self.download_rx = Some(res_rx);
            let worker = loop_download_queue(self.api.clone(), req_rx, res_tx);
            tokio::spawn(worker);
        }
        let id = self.download_next_id;
        self.download_next_id += 1;
        let dest_dir = self.config.download_path.clone();
        let keep_local =
            confirm.download_action == crate::data::config::DownloadAction::DownloadAndUpload;
        let write_metadata =
            self.config.write_metadata_after_download != crate::data::config::WriteMetadataMode::Off;

        // The metadata written by the download worker uses `req.song_id` to
        // fetch tags from the API. For Manual mode the picked match (stored in
        // `picked_metadata_write` by `confirm_metadata_write_match`) provides
        // the source; for Auto mode we use the song's own id.
        let metadata_song_id = if write_metadata {
            self.picked_metadata_write
                .as_ref()
                .map(|p| p.song_id.clone())
                .unwrap_or_else(|| confirm.song_id.clone())
        } else {
            confirm.song_id.clone()
        };

        // Consume picked_metadata_write now so that `apply_download_event`
        // (which also does a Manual → picked_metadata_write.take()) does not
        // double-consume it.
        if write_metadata {
            let _ = self.picked_metadata_write.take();
        }

        self.download_tasks.push(DownloadTask {
            id,
            song_id: confirm.song_id.clone(),
            title: confirm.title.clone(),
            artist: confirm.artist.clone(),
            status: DownloadStatus::Resolving,
            sent: 0,
            total: 0,
            message: String::new(),
            dest_path: None,
        });

        self.upload_after_params = Some((id, PendingUploadAfter {
            song_id: confirm.song_id.clone(),
            title: confirm.title.clone(),
            artist: confirm.artist.clone(),
            duration_ms: confirm.duration_ms,
            keep_local,
        }));

        if let Some(tx) = self.download_req_tx.as_ref() {
            let _ = tx
                .send(DownloadRequest {
                    id,
                    song_id: metadata_song_id,
                    title: confirm.title,
                    artist: confirm.artist,
                    album: String::new(),
                    quality: confirm.quality,
                    dest_dir,
                    naming_pattern: self.config.download_naming_pattern.clone(),
                    artist_separator: self.config.download_artist_separator.clone(),
                    write_metadata,
                    proxy_enabled: self.config.proxy_enabled,
                    proxy_address: self.config.proxy_address.clone(),
                    preset_url: Some(confirm.url),
                    format_type: confirm.format_type,
                })
                .await;
        }
    }

    /// UploadOnly: download + upload entirely in the background.
    /// Does NOT create a DownloadTask, so nothing appears in the B-panel
    /// Download tab.  Upload appears in the Upload tab after the background
    /// task finishes and `tick_deferred_cloud_upload` drains the channel.
    async fn start_upload_only_bg(&mut self, confirm: DownloadConfirmState) {
        let keep_local = false;
        let write_metadata =
            self.config.write_metadata_after_download != crate::data::config::WriteMetadataMode::Off;

        let dest_dir = self.config.download_path.clone();
        if dest_dir.trim().is_empty() {
            self.set_toast(
                self.lang_text("请先设置下载路径", "Please set the download path first")
                    .to_string(),
            );
            return;
        }
        let dest_path = std::path::Path::new(&dest_dir).join(&confirm.file_name);

        let metadata_song_id = if write_metadata {
            self.picked_metadata_write
                .as_ref()
                .map(|p| p.song_id.clone())
                .unwrap_or_else(|| confirm.song_id.clone())
        } else {
            confirm.song_id.clone()
        };

        // Take picked_metadata_write so `apply_download_event` (Manual path)
        // does not double-consume it.
        let picked = if write_metadata {
            self.picked_metadata_write.take()
        } else {
            None
        };

        let api = self.api.clone();
        let cloud_song_ids = self.cloud_song_ids.clone();

        let (tx, rx) = mpsc::channel::<DeferredCloudUploadResult>();
        self.deferred_cloud_upload_rx = Some(rx);

        let song_id = confirm.song_id.clone();
        let title = confirm.title.clone();
        let artist = confirm.artist.clone();

        tokio::spawn(Self::download_and_prepare_upload(
            api,
            dest_path,
            confirm.url,
            metadata_song_id,
            title.clone(),
            artist.clone(),
            confirm.quality,
            confirm.format_type,
            confirm.duration_ms,
            keep_local,
            write_metadata,
            picked,
            cloud_song_ids,
            tx,
        ));

        self.set_toast(format!(
            "{} {}",
            self.lang_text("正在准备上传", "Preparing upload"),
            title
        ));
    }

    fn apply_download_event(&mut self, event: DownloadEvent) {
        match event {
            DownloadEvent::Started { id } => {
                if let Some(task) = self.download_tasks.iter_mut().find(|t| t.id == id) {
                    task.status = DownloadStatus::Downloading;
                }
            }
            DownloadEvent::Progress { id, sent, total } => {
                if let Some(task) = self.download_tasks.iter_mut().find(|t| t.id == id) {
                    task.status = DownloadStatus::Downloading;
                    task.sent = sent;
                    task.total = total;
                }
            }
            DownloadEvent::Finished { id, ok, message } => {
                let title = self
                    .download_tasks
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.title.clone());
                let Some(task) = self.download_tasks.iter_mut().find(|t| t.id == id) else {
                    return;
                };
                task.status = if ok { DownloadStatus::Done } else { DownloadStatus::Failed };
                task.message = message.clone();
                if ok {
                    let dest_path = PathBuf::from(&message);
                    task.dest_path = Some(dest_path.clone());
                    // Read authoritative duration/album from the downloaded file for
                    // local-copy validation. Best-effort: fall back to unknown.
                    let (file_duration_ms, file_album) =
                        crate::local_library::read_lightweight_metadata(&dest_path)
                            .map(|(_, _, album, duration_ms, ..)| (duration_ms, album))
                            .unwrap_or((0, String::new()));
                    self.downloaded_songs.insert(
                        task.song_id.clone(),
                        DownloadedSongEntry {
                            song_id: task.song_id.clone(),
                            title: task.title.clone(),
                            artist: task.artist.clone(),
                            path: dest_path.to_string_lossy().to_string(),
                            duration_ms: file_duration_ms,
                            album: file_album,
                        },
                    );
                    self.save_downloaded_songs();
                    self.rebuild_local_copy_index();
                    let msg = format!(
                        "{} {}",
                        self.lang_text("已下载", "Downloaded"),
                        title.unwrap_or_default()
                    );
                    self.set_toast(msg.clone());
                    if self.config.write_metadata_after_download
                        == crate::data::config::WriteMetadataMode::Manual
                    {
                        if let Some(meta) = self.picked_metadata_write.take() {
                            self.pending_metadata_write_apply =
                                Some(PendingMetadataWriteApply { dest_path, metadata: meta });
                        }
                    }
                    // If this download was started via start_upload_after_download,
                    // spawn a background task for uid resolve + conflict delete,
                    // then enqueue the upload from the main loop via a channel.
                    if let Some((pid, params)) = self.upload_after_params.take() {
                        if pid == id {
                            let dest_path = PathBuf::from(&message);
                            let d = DeferredCloudUpload {
                                dest_path,
                                song_id: params.song_id,
                                title: params.title,
                                artist: params.artist,
                                duration_ms: params.duration_ms,
                                keep_local: params.keep_local,
                            };
                            let api = self.api.clone();
                            let cloud_song_ids = self.cloud_song_ids.clone();
                            let (tx, rx) = mpsc::channel::<DeferredCloudUploadResult>();
                            self.deferred_cloud_upload_rx = Some(rx);
                            tokio::spawn(Self::resolve_cloud_upload_prep(
                                api,
                                cloud_song_ids,
                                d,
                                tx,
                            ));
                        } else {
                            // Wrong download id — restore so it can match later.
                            self.upload_after_params = Some((pid, params));
                        }
                    }
                } else {
                    let msg = format!(
                        "{}: {}",
                        self.lang_text("下载失败", "Download failed"),
                        message
                    );
                    self.set_toast(msg.clone());
                }
            }
        }
    }

    fn tick_download(&mut self) {
        let Some(rx) = self.download_rx.as_mut() else {
            return;
        };
        let mut events = Vec::new();
        let mut disconnected = false;
        loop {
            match rx.try_recv() {
                Ok(event) => events.push(event),                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if disconnected {
            self.download_rx = None;
        }
        for event in events {
            self.apply_download_event(event);
        }
    }

    async fn tick_metadata_write_apply(&mut self) {
        let Some(apply) = self.pending_metadata_write_apply.take() else {
            return;
        };
        let req = DownloadRequest {
            id: 0,
            song_id: apply.metadata.song_id,
            title: apply.metadata.title.clone(),
            artist: apply.metadata.artist.clone(),
            album: apply.metadata.album,
            quality: String::new(),
            dest_dir: String::new(),
            naming_pattern: String::new(),
            artist_separator: String::new(),
            write_metadata: false,
            proxy_enabled: false,
            proxy_address: String::new(),
            preset_url: None,
            format_type: String::new(),
        };
        let picked_title = req.title.clone();
        let picked_artist = req.artist.clone();
        let result = write_download_metadata(&apply.dest_path, &req).await;
        match result {
            Ok(_) => {
                self.set_toast(format!(
                    "{} {} - {}",
                    self.lang_text("已写入元数据", "Metadata written"),
                    picked_title,
                    picked_artist
                ));
            }
            Err(err) => {
                self.set_toast(format!(
                    "{}: {err}",
                    self.lang_text("写入元数据失败", "Failed to write metadata")
                ));
            }
        }
    }

    /// Resolve the current user id using only an `ApiState` (no `&mut self`).
    /// Used by background upload-prep tasks that cannot access the main `App`.
    async fn resolve_uid_for_background(api: &mut ApiState) -> Result<String> {
        let account = match api.user_account().await {
            Ok(v) => v,
            Err(_) => api.login_status().await?,
        };
        let code = response_code(&account);
        if code != 200 {
            return Err(anyhow!(
                "Failed to fetch account profile ({}): {}",
                code,
                response_message(&account)
            ));
        }
        extract_current_user_id(&account).ok_or_else(|| anyhow!("Current user id not found"))
    }

    /// Resolve uid + delete conflicting cloud entry in a background task.
    /// Sends the result back to the main loop via a std mpsc channel so that
    /// `tick_deferred_cloud_upload` can call `start_cloud_upload` (which needs
    /// `&mut self`).
    async fn resolve_cloud_upload_prep(
        mut api: ApiState,
        cloud_song_ids: HashSet<String>,
        d: DeferredCloudUpload,
        tx: Sender<DeferredCloudUploadResult>,
    ) {
        // Resolve uid (network call).
        let uid = match Self::resolve_uid_for_background(&mut api).await {
            Ok(uid) => uid,
            Err(_) => String::new(),
        };

        // Delete conflicting cloud entry (network call).
        if !d.song_id.is_empty() && cloud_song_ids.contains(&d.song_id) {
            match api.user_cloud_del(&d.song_id).await {
                Ok(response) if response_code(&response) == 200 => {
                    // start_cloud_disk_fetch(true) must run on the main loop;
                    // we signal it via the ok result.
                }
                Ok(response) => {
                    let _ = tx.send(DeferredCloudUploadResult {
                        ok: false,
                        message: format!(
                            "Delete failed ({}): {}",
                            response_code(&response),
                            response_message(&response)
                        ),
                        dest_path: d.dest_path,
                        song_id: d.song_id,
                        title: d.title,
                        artist: d.artist,
                        duration_ms: d.duration_ms,
                        uid,
                        keep_local: d.keep_local,
                    });
                    return;
                }
                Err(e) => {
                    let _ = tx.send(DeferredCloudUploadResult {
                        ok: false,
                        message: format!("Delete failed: {e}"),
                        dest_path: d.dest_path,
                        song_id: d.song_id,
                        title: d.title,
                        artist: d.artist,
                        duration_ms: d.duration_ms,
                        uid,
                        keep_local: d.keep_local,
                    });
                    return;
                }
            }
        }

        let _ = tx.send(DeferredCloudUploadResult {
            ok: true,
            message: String::new(),
            dest_path: d.dest_path,
            song_id: d.song_id,
            title: d.title,
            artist: d.artist,
            duration_ms: d.duration_ms,
            uid,
            keep_local: d.keep_local,
        });
    }

    /// Background task for UploadOnly: download file, write metadata, resolve
    /// uid, delete conflicting cloud entry.  Sends result back via channel so
    /// `tick_deferred_cloud_upload` can call `start_cloud_upload` on the main
    /// thread.  Runs entirely outside the main event loop — zero UI blocking.
    async fn download_and_prepare_upload(
        api: ApiState,
        dest_path: std::path::PathBuf,
        url: String,
        song_id: String,
        title: String,
        artist: String,
        quality: String,
        format_type: String,
        duration_ms: i64,
        keep_local: bool,
        write_metadata: bool,
        picked: Option<PickedMetadataWrite>,
        cloud_song_ids: HashSet<String>,
        tx: Sender<DeferredCloudUploadResult>,
    ) {
        let fail = |message: String, dest: std::path::PathBuf, sid: String, t: String, a: String| DeferredCloudUploadResult {
            ok: false,
            message,
            dest_path: dest,
            song_id: sid,
            title: t,
            artist: a,
            duration_ms,
            uid: String::new(),
            keep_local,
        };

        // --- download file ---
        let mut api = api;
        let http = api.http_client().clone();
        let mut request = http.get(&url);
        if let Some(cookie) = api.session_cookie() {
            if !cookie.is_empty() {
                request = request.header(reqwest::header::COOKIE, cookie);
            }
        }
        request = request.header(reqwest::header::REFERER, "https://music.163.com/");
        let response = match request.send().await {
            Ok(resp) => resp,
            Err(err) => {
                let _ = tx.send(fail(format!("download failed: {err}"), dest_path.clone(), song_id.clone(), title.clone(), artist.clone()));
                return;
            }
        };
        if !response.status().is_success() {
            let _ = tx.send(fail(format!("HTTP {}", response.status()), dest_path.clone(), song_id.clone(), title.clone(), artist.clone()));
            return;
        }
        let mut response = response;
        let mut file = match tokio::fs::File::create(&dest_path).await {
            Ok(f) => f,
            Err(err) => {
                let _ = tx.send(fail(format!("create file failed: {err}"), dest_path.clone(), song_id.clone(), title.clone(), artist.clone()));
                return;
            }
        };
        loop {
            let chunk = match response.chunk().await {
                Ok(Some(c)) => c,
                Ok(None) => break,
                Err(err) => {
                    let _ = fs::remove_file(&dest_path);
                    let _ = tx.send(fail(format!("download failed: {err}"), dest_path.clone(), song_id.clone(), title.clone(), artist.clone()));
                    return;
                }
            };
            if tokio::io::AsyncWriteExt::write_all(&mut file, &chunk)
                .await
                .is_err()
            {
                let _ = fs::remove_file(&dest_path);
                let _ = tx.send(fail("write failed".into(), dest_path.clone(), song_id.clone(), title.clone(), artist.clone()));
                return;
            }
        }

        // --- write metadata ---
        if write_metadata {
            let md = picked.unwrap_or(PickedMetadataWrite {
                song_id: song_id.clone(),
                title: title.clone(),
                artist: artist.clone(),
                album: String::new(),
            });
            let req = DownloadRequest {
                id: 0,
                song_id: md.song_id,
                title: md.title,
                artist: md.artist,
                album: md.album,
                quality,
                dest_dir: String::new(),
                naming_pattern: String::new(),
                artist_separator: String::new(),
                write_metadata: false,
                proxy_enabled: false,
                proxy_address: String::new(),
                preset_url: None,
                format_type,
            };
            if let Err(e) = write_download_metadata(&dest_path, &req).await {
                eprintln!("[CNMPlayer] upload prep metadata write failed: {e}");
            }
        }

        // --- resolve uid ---
        let uid = match Self::resolve_uid_for_background(&mut api).await {
            Ok(uid) => uid,
            Err(_) => String::new(),
        };

        // --- conflict delete ---
        if !song_id.is_empty() && cloud_song_ids.contains(&song_id) {
            match api.user_cloud_del(&song_id).await {
                Ok(response) if response_code(&response) == 200 => {}
                Ok(response) => {
                    let _ = tx.send(fail(format!(
                        "delete failed ({}): {}",
                        response_code(&response),
                        response_message(&response)
                    ), dest_path.clone(), song_id.clone(), title.clone(), artist.clone()));
                    return;
                }
                Err(e) => {
                    let _ = tx.send(fail(format!("delete failed: {e}"), dest_path.clone(), song_id.clone(), title.clone(), artist.clone()));
                    return;
                }
            }
        }

        let _ = tx.send(DeferredCloudUploadResult {
            ok: true,
            message: String::new(),
            dest_path,
            song_id,
            title,
            artist,
            duration_ms,
            uid,
            keep_local,
        });
    }

    /// Process a deferred cloud upload (set by `apply_download_event` when a
    /// download started via `start_upload_after_download` finishes).  Drains
    /// the background result channel and enqueues the upload.
    async fn tick_deferred_cloud_upload(&mut self) {
        let Some(rx) = self.deferred_cloud_upload_rx.as_mut() else {
            return;
        };
        let mut results = Vec::new();
        let mut disconnected = false;
        loop {
            match rx.try_recv() {
                Ok(r) => results.push(r),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if disconnected {
            self.deferred_cloud_upload_rx = None;
        }
        for r in results {
            if !r.ok {
                self.set_toast(format!(
                    "{}: {}",
                    self.lang_text("上传准备失败", "Upload preparation failed"),
                    r.message
                ));
                continue;
            }
            let uid = r.uid;
            self.start_cloud_upload(
                r.dest_path,
                r.song_id,
                r.title,
                r.artist,
                String::new(),
                r.duration_ms,
                uid,
                r.keep_local,
            )
            .await;
            self.start_cloud_disk_fetch(true);
        }
    }

    async fn download_current_song(&mut self) {
        let Some(current) = self.now_playing.as_ref() else {
            self.set_runtime_status(
                self.lang_text("当前没有正在播放的歌曲", "No song is currently playing"),
            );
            return;
        };
        if current.is_local {
            self.set_runtime_status(
                self.lang_text("本地歌曲无需下载", "Local songs do not need downloading"),
            );
            return;
        }
        let song_id = current.song_id.clone();
        let title = current.title.clone();
        let artist = current.artist.clone();
        let duration_ms = current.duration_ms;
        self.prepare_song_download(&song_id, &title, &artist, duration_ms)
            .await;
    }

    /// Download the currently focused online song (list rows on the playlist /
    /// search / local-library cloud pages, etc). Falls back to the currently
    /// playing song when nothing on the focused row is downloadable.
    async fn download_selected_song(&mut self) {
        if let Some(track) = self.focused_online_song() {
            self.prepare_song_download(&track.song_id, &track.title, &track.artist, track.duration_ms)
                .await;
            return;
        }
        self.download_current_song().await;
    }

    fn focused_online_song(&self) -> Option<PlaybackTrack> {
        match self.page {
            Page::Playlist => {
                let track = self.playlist.tracks.get(self.playlist.focused_idx)?;
                PlaybackTrack::from_playlist_track(track)
            }
            Page::Search => {
                let item = self.search.results.get(self.search.focused_idx)?;
                PlaybackTrack::from_search_item(item)
            }
            _ => None,
        }
    }

    /// Pre-resolve the stream URL to obtain the file size, then show the
    /// download confirm dialog (download / upload / both, per the configurable
    /// action) for the given online song.
    async fn prepare_song_download(
        &mut self,
        song_id: &str,
        title: &str,
        artist: &str,
        duration_ms: i64,
    ) {
        let quality = self.config.download_quality.as_api_level().to_string();
        let url_result = match self.api.song_stream_url_with_quality(song_id, &quality).await {
            Ok(result) => result,
            Err(err) => {
                self.set_runtime_status(format!(
                    "{}: {}",
                    self.lang_text("获取下载地址失败", "Failed to get download URL"),
                    err
                ));
                return;
            }
        };

        let file_name = self.compute_download_file_name(
            title,
            artist,
            &url_result.format_type,
            &url_result.url,
        );
        self.download_confirm = Some(DownloadConfirmState {
            song_id: song_id.to_string(),
            title: title.to_string(),
            artist: artist.to_string(),
            file_name,
            file_size: url_result.size,
            quality,
            selected_quality: self.config.download_quality,
            url: url_result.url,
            format_type: url_result.format_type,
            duration_ms,
            focused_config: 0,
            download_action: self.config.download_action,
        });
    }

    /// Pre-resolve the stream URL for an online song, then show the
    /// "download + upload to cloud" confirm dialog (U key / Alt+U).
    async fn confirm_download(&mut self) {
        let Some(confirm) = self.download_confirm.as_ref() else {
            return;
        };
        let is_manual = self.config.write_metadata_after_download
            == crate::data::config::WriteMetadataMode::Manual;
        if is_manual {
            let query = format!("{} {}", confirm.title, confirm.artist).trim().to_string();
            if query.is_empty() {
                self.set_toast(self.lang_text(
                    "该歌曲缺少标题信息，无法匹配",
                    "Song has no title to match",
                ));
                return;
            }
            let (items, total_results) = match self.api.search(&query, 1, 100, 0).await {
                Ok(resp) if response_code(&resp) == 200 => {
                    let total = resp
                        .body
                        .pointer("/result/songCount")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as usize;
                    (parse_search_items(&resp, SearchFilter::Single), total)
                }
                Ok(resp) => {
                    let code = response_code(&resp);
                    let msg = response_message(&resp);
                    self.set_toast(format!("匹配失败({code}): {msg}"));
                    return;
                }
                Err(e) => {
                    self.set_toast(format!("匹配搜索失败: {e}"));
                    return;
                }
            };
            self.cloud_match.results = items;
            self.cloud_match.mode = CloudMatchMode::MetadataWrite;
            self.cloud_match.query = query;
            self.cloud_match.focused_idx = 0;
            self.cloud_match.scroll_offset = 0;
            self.cloud_match.status_line.clear();
            self.cloud_match.total_results = total_results;
            if self.cloud_match.results.is_empty() {
                self.set_toast(self.lang_text(
                    "未找到匹配的歌曲",
                    "No matching song found",
                ));
                return;
            }
            self.cloud_match_above_detail = true;
            self.cloud_match.active = true;
            return;
        }

        let confirm = self.download_confirm.take().unwrap();
        match confirm.download_action {
            crate::data::config::DownloadAction::DownloadOnly => {
                self.start_download_inner(
                    &confirm.song_id,
                    &confirm.title,
                    &confirm.artist,
                    confirm.quality.clone(),
                    Some(confirm.url.clone()),
                    confirm.format_type.clone(),
                )
                .await;
                self.open_download_panel();
            }
            crate::data::config::DownloadAction::UploadOnly => {
                self.start_upload_only_bg(confirm).await;
            }
            crate::data::config::DownloadAction::DownloadAndUpload => {
                self.start_upload_after_download(confirm).await;
            }
        }
    }

    // ---- Save metadata (O-key workflow) ----

    fn ensure_remote_fetch_worker(&mut self) {
        if self.save_metadata_remote_fetch_tx.is_some() {
            return;
        }
        let (tx, rx) = crate::data::remote_fetch::start_remote_fetch_worker();
        self.save_metadata_remote_fetch_tx = Some(tx);
        self.save_metadata_remote_fetch_rx = Some(rx);
    }

    pub async fn start_save_metadata_workflow(&mut self, target: Option<PlaybackTrack>) {
        let track = match target {
            Some(t) => t,
            None => match self.now_playing.clone() {
                Some(n) => n,
                None => {
                    self.set_toast("无法获取文件路径 / No file path");
                    return;
                }
            },
        };
        let Some(path) = track.file_path.clone() else {
            self.set_toast("无法获取文件路径 / No file path");
            return;
        };
        if !path.exists() {
            self.set_toast("文件不存在 / File not found");
            return;
        }
        self.save_metadata_target = Some(track);
        self.save_metadata_source_index = 0;
        self.save_metadata_phase = SaveMetadataPhase::SourceSelect;
        self.save_metadata_active = true;
        self.save_metadata_matched_online_id = None;
        self.save_metadata_picked_item = None;
        self.save_metadata_id_input = None;
        self.save_metadata_direct = false;
    }

    /// 听歌识曲结果页 O 键：主播放器播放本地文件时，把识别到歌曲的元数据
    /// （标题/歌手/专辑/歌词/封面）直达 SaveConfirm 弹窗写入该本地文件。
    /// 识别结果即元数据来源，跳过 SourceSelect/Fetching；确认后由
    /// confirm_save_metadata 更新本地库列表等缓存。
    pub async fn start_recognize_save_metadata(&mut self) {
        let Some(res) = self.recognition.result.clone() else {
            return;
        };
        let Some(now) = self.now_playing.clone() else {
            self.set_toast("仅支持本地文件 / Local files only");
            return;
        };
        if !now.is_local {
            self.set_toast("仅支持本地文件 / Local files only");
            return;
        }
        let Some(path) = now.file_path.clone() else {
            self.set_toast("仅支持本地文件 / Local files only");
            return;
        };
        if !path.exists() {
            self.set_toast("文件不存在 / File not found");
            return;
        }
        // 与主页 O 键「根据 id 匹配」一致：走 remote_fetch 的 FetchSource::Netease worker，
        // 由它统一获取 title/artist/album/date/lyrics/cover，而非在此直接构造 PendingSaveInfo。
        self.save_metadata_target = Some(now);
        self.save_metadata_matched_online_id = Some(res.song_id.clone());
        self.save_metadata_direct = true;
        self.save_metadata_active = true;
        self.send_save_metadata_fetch_request(
            crate::data::remote_fetch::FetchSource::Netease,
            Some(res.song_id),
        );
    }

    fn save_metadata_source_track(&self) -> Option<PlaybackTrack> {
        self.save_metadata_target
            .clone()
            .or_else(|| self.now_playing.clone())
    }

    async fn start_save_metadata_fetch(&mut self) {
        self.ensure_remote_fetch_worker();
        if self.save_metadata_source_index == 5 {
            let Some(path) = self.save_metadata_source_track().and_then(|n| n.file_path) else {
                self.set_toast("仅支持本地文件 / Local files only");
                self.save_metadata_active = false;
                return;
            };
            if path.to_string_lossy().starts_with("ncm://") {
                self.set_toast("仅支持本地文件 / Local files only");
                self.save_metadata_active = false;
                return;
            }
            match crate::data::metadata::read_metadata(&path) {
                Ok(meta) => {
                    if self
                        .now_playing
                        .as_ref()
                        .map(|n| n.file_path.as_deref())
                        .flatten()
                        == Some(path.as_path())
                    {
                        self.now_playing.as_mut().map(|n| {
                            n.title = meta.title.clone();
                            n.artist = meta.artist.clone();
                            n.album = meta.album.clone();
                            n.cover = meta.cover.clone();
                            n.lyrics = meta.lyrics.clone();
                        });
                    }
                    for track in self.local_library.library.tracks.iter_mut() {
                        if track.file_path == path {
                            track.title = meta.title.clone();
                            track.artist = meta.artist.clone();
                            track.album = meta.album.clone();
                        }
                    }
                    let flags = self.local_sort_flags();
                    self.local_library.rebuild_visible(&flags);
                    self.local_library.library.update_cache_entry(
                        &path,
                        &meta.title,
                        &meta.artist,
                        &meta.album,
                        meta.duration.as_millis() as i64,
                    );
                    self.rebuild_local_copy_index();
                    self.set_toast("已应用本地元数据 / Local metadata applied");
                }
                Err(e) => {
                    self.set_toast(format!("读取失败 / Read failed: {e}"));
                }
            }
            self.save_metadata_active = false;
            return;
        }
        let source = match self.save_metadata_source_index {
            0 => crate::data::remote_fetch::FetchSource::Auto,
            1 => crate::data::remote_fetch::FetchSource::Netease,
            3 => crate::data::remote_fetch::FetchSource::QQ,
            4 => crate::data::remote_fetch::FetchSource::KuGou,
            _ => crate::data::remote_fetch::FetchSource::Auto,
        };
        let online_id = match self.save_metadata_source_track() {
            Some(now) if !now.is_local => Some(now.song_id.clone()),
            _ => None,
        };
        self.send_save_metadata_fetch_request(source, online_id);
    }

    fn send_save_metadata_fetch_request(
        &mut self,
        source: crate::data::remote_fetch::FetchSource,
        online_id: Option<String>,
    ) -> bool {
        self.ensure_remote_fetch_worker();
        let Some(tx) = self.save_metadata_remote_fetch_tx.as_ref() else {
            self.set_toast("远程匹配服务未启动 / Remote fetch worker not started");
            self.save_metadata_active = false;
            return false;
        };
        let Some(now) = self.save_metadata_source_track() else {
            self.save_metadata_active = false;
            return false;
        };
        let path = now.file_path.clone();
        let key = crate::data::remote_fetch::TrackKey {
            path: path.clone(),
            title: now.title.clone(),
            artist: now.artist.clone(),
            album: now.album.clone(),
        };
        let has_lyrics = now.lyrics.as_ref().map_or(false, |l| !l.is_empty());
        let has_cover = now.cover.is_some();
        let duration_secs = (now.duration_ms / 1000) as u64;
        let request = crate::data::remote_fetch::RemoteFetchRequest {
            key: key.clone(),
            path: path.clone(),
            title: now.title.clone(),
            artist: now.artist.clone(),
            album: now.album.clone(),
            duration_secs,
            has_lyrics,
            has_cover,
            options: crate::data::remote_fetch::FetchOptions {
                enable_fetch: true,
                download: false,
                enable_fingerprint: false,
                acoustid_api_key: None,
            },
            online_id,
            preferred_source: source.clone(),
            skip_throttle: true,
            lyrics_override: false,
        };
        let _ = tx.send(request);
        self.save_metadata_fetch_key = Some(key);
        self.save_metadata_fetch_source = Some(source);
        self.save_metadata_fetch_start = Some(Instant::now());
        self.save_metadata_phase = SaveMetadataPhase::Fetching;
        true
    }

    async fn start_save_metadata_match(&mut self) {
        let Some(now) = self.save_metadata_source_track() else {
            self.save_metadata_active = false;
            return;
        };
        let query = format!("{} {}", now.title, now.artist).trim().to_string();
        if query.is_empty() {
            self.set_toast("该歌曲缺少标题信息，无法匹配 / Song has no title to match");
            return;
        }
        let items = match self.api.search(&query, 1, 100, 0).await {
            Ok(resp) if response_code(&resp) == 200 => {
                parse_search_items(&resp, SearchFilter::Single)
            }
            Ok(resp) => {
                let code = response_code(&resp);
                let msg = response_message(&resp);
                self.set_toast(format!("匹配失败({code}): {msg}"));
                return;
            }
            Err(e) => {
                self.set_toast(format!("匹配搜索失败: {e}"));
                return;
            }
        };
        if items.is_empty() {
            self.set_toast("未找到匹配的歌曲 / No matching song found");
            return;
        }
        self.cloud_match.results = items;
        self.cloud_match.mode = CloudMatchMode::MetadataMatch;
        self.cloud_match.query = query;
        self.cloud_match.focused_idx = 0;
        self.cloud_match.scroll_offset = 0;
        self.cloud_match.status_line.clear();
        self.cloud_match_above_detail = true;
        self.cloud_match.active = true;
    }

    fn tick_save_metadata_fetch(&mut self) {
        if !self.save_metadata_active || self.save_metadata_phase != SaveMetadataPhase::Fetching {
            return;
        }
        let Some(rx) = self.save_metadata_remote_fetch_rx.as_ref() else {
            return;
        };
        let mut results = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(result) => {
                    results.push(result);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
            }
        }
        if results.is_empty() {
            if let Some(start) = self.save_metadata_fetch_start {
                if start.elapsed() > Duration::from_secs(8) {
                    self.fail_save_metadata_fetch();
                }
            }
            return;
        }
        let has_user_result = results.iter().any(|r| r.overwrite);
        if has_user_result {
            if let Some(result) = results.into_iter().find(|r| r.overwrite) {
                let path = result.path.clone().or_else(|| {
                    self.save_metadata_fetch_key.as_ref().and_then(|k| k.path.clone())
                });
                let Some(path) = path else {
                    self.save_metadata_active = false;
                    return;
                };
                let file_meta = crate::data::metadata::read_metadata(&path).ok();
                let file_title = file_meta.as_ref().map_or_else(|| "Unknown".to_string(), |m| m.title.clone());
                let file_artist = file_meta.as_ref().map_or_else(|| "Unknown".to_string(), |m| m.artist.clone());
                let file_album = file_meta.as_ref().map_or_else(|| "Unknown".to_string(), |m| m.album.clone());
                let file_date = file_meta.as_ref().and_then(|m| m.date);
                let file_has_cover = file_meta.as_ref().map_or(false, |m| m.cover.is_some());
                let file_has_lyrics = file_meta.as_ref().and_then(|m| m.lyrics.as_ref()).map_or(false, |l| !l.is_empty());
                let file_has_trans = file_meta.as_ref().and_then(|m| m.lyrics.as_ref()).map_or(false, |l| {
                    l.iter().any(|line| line.trans.is_some() || line.roma.is_some())
                });
                let file_cover = file_meta.as_ref().and_then(|m| m.cover.clone());
                let default_sel = self.config.save_selections.clone();
                let file_song_id = crate::data::metadata::read_song_id(&path);
                let file_has_netease = crate::data::metadata::file_has_netease_comment(&path);
                let matched_song_id = self.save_metadata_matched_online_id.clone();
                self.save_metadata_pending_save = Some(crate::app::state::PendingSaveInfo {
                    path,
                    file_title,
                    file_artist,
                    file_album,
                    file_date,
                    file_has_cover,
                    file_has_lyrics,
                    file_has_trans,
                    file_has_netease,
                    file_cover,
                    file_song_id,
                    matched_title: result.title.unwrap_or_default(),
                    matched_artist: result.artist.unwrap_or_default(),
                    matched_album: result.album.unwrap_or_default(),
                    matched_date: result.date,
                    matched_cover: result.cover.map(Arc::new),
                    matched_lyrics: result.lyrics,
                    matched_song_id,
                    selections: default_sel,
                    focus: 0,
                });
                self.save_metadata_phase = SaveMetadataPhase::SaveConfirm;
            }
        } else if let Some(start) = self.save_metadata_fetch_start {
            if start.elapsed() > Duration::from_secs(8) {
                self.fail_save_metadata_fetch();
            }
        }
    }

    fn fail_save_metadata_fetch(&mut self) {
        if self.save_metadata_matched_online_id.is_some() {
            self.save_metadata_phase = SaveMetadataPhase::MatchFailed;
        } else {
            self.set_toast("匹配失败 / Match failed");
            self.save_metadata_active = false;
        }
    }

    async fn confirm_force_save_metadata(&mut self) {
        let picked = self.save_metadata_picked_item.clone();
        let path = self
            .save_metadata_fetch_key
            .as_ref()
            .and_then(|k| k.path.clone())
            .or_else(|| self.save_metadata_source_track().and_then(|t| t.file_path));
        let Some((picked, path)) = picked.zip(path) else {
            self.set_toast("匹配失败 / Match failed");
            self.save_metadata_active = false;
            return;
        };
        let file_meta = crate::data::metadata::read_metadata(&path).ok();
        let file_title = file_meta.as_ref().map_or_else(|| "Unknown".to_string(), |m| m.title.clone());
        let file_artist = file_meta.as_ref().map_or_else(|| "Unknown".to_string(), |m| m.artist.clone());
        let file_album = file_meta.as_ref().map_or_else(|| "Unknown".to_string(), |m| m.album.clone());
        let file_date = file_meta.as_ref().and_then(|m| m.date);
        let file_has_cover = file_meta.as_ref().map_or(false, |m| m.cover.is_some());
        let file_has_lyrics = file_meta.as_ref().and_then(|m| m.lyrics.as_ref()).map_or(false, |l| !l.is_empty());
        let file_has_trans = file_meta.as_ref().and_then(|m| m.lyrics.as_ref()).map_or(false, |l| {
            l.iter().any(|line| line.trans.is_some() || line.roma.is_some())
        });
        let file_cover = file_meta.as_ref().and_then(|m| m.cover.clone());
        let matched_cover = match picked.cover_url.as_deref() {
            Some(url) => self.api.fetch_cover_bytes(url).await.ok().map(Arc::new),
            None => None,
        };
        let file_song_id = crate::data::metadata::read_song_id(&path);
        let file_has_netease = crate::data::metadata::file_has_netease_comment(&path);
        let matched_song_id = self.save_metadata_matched_online_id.clone();
        self.save_metadata_pending_save = Some(crate::app::state::PendingSaveInfo {
            path,
            file_title,
            file_artist,
            file_album,
            file_date,
            file_has_cover,
            file_has_lyrics,
            file_has_trans,
            file_has_netease,
            file_cover,
            file_song_id,
            matched_title: picked.title.unwrap_or_default(),
            matched_artist: picked.artist.unwrap_or_default(),
            matched_album: picked.album.unwrap_or_default(),
            matched_date: None,
            matched_cover,
            matched_lyrics: None,
            matched_song_id,
            selections: self.config.save_selections.clone(),
            focus: 0,
        });
        self.save_metadata_phase = SaveMetadataPhase::SaveConfirm;
    }

    fn cancel_save_metadata(&mut self) {
        self.save_metadata_matched_online_id = None;
        self.save_metadata_picked_item = None;
        if self.save_metadata_phase == SaveMetadataPhase::SaveConfirm {
            if let Some(info) = self.save_metadata_pending_save.as_ref() {
                self.config.save_selections = info.selections.clone();
                let _ = self.config.save();
            }
            self.save_metadata_pending_save = None;
            if self.save_metadata_direct {
                // 识别页直达 SaveConfirm：取消直接结束，返回识别结果页（不进选源页）。
                self.save_metadata_direct = false;
                self.save_metadata_active = false;
            } else {
                self.save_metadata_phase = SaveMetadataPhase::SourceSelect;
            }
        } else {
            self.save_metadata_active = false;
        }
    }

    fn toggle_save_metadata_field(&mut self) {
        if self.save_metadata_phase != SaveMetadataPhase::SaveConfirm {
            return;
        }
        if let Some(info) = self.save_metadata_pending_save.as_mut() {
            match info.focus {
                0 => info.selections.title = !info.selections.title,
                1 => info.selections.artist = !info.selections.artist,
                2 => info.selections.album = !info.selections.album,
                3 => info.selections.date = !info.selections.date,
                4 => {
                    info.selections.lyrics = !info.selections.lyrics;
                    if !info.selections.lyrics {
                        info.selections.include_trans = false;
                    }
                }
                5 => info.selections.cover = !info.selections.cover,
                6 => {
                    if info.selections.lyrics {
                        info.selections.include_trans = !info.selections.include_trans;
                    }
                }
                7 => info.selections.song_id = !info.selections.song_id,
                8 => info.selections.netease_mark = !info.selections.netease_mark,
                _ => {}
            }
        }
    }

    async fn confirm_save_metadata(&mut self) {
        let matched_online_id = self.save_metadata_matched_online_id.take();
        self.save_metadata_picked_item = None;
        let Some(info) = self.save_metadata_pending_save.take() else {
            self.save_metadata_active = false;
            return;
        };
        if !info.selections.any() {
            self.set_toast("未选择任何字段 / No fields selected");
            self.save_metadata_active = false;
            return;
        }
        let title = if info.selections.title { Some(info.matched_title.as_str()) } else { None };
        let artist = if info.selections.artist { Some(info.matched_artist.as_str()) } else { None };
        let album = if info.selections.album { Some(info.matched_album.as_str()) } else { None };
        let date = if info.selections.date { info.matched_date } else { None };
        let cover = if info.selections.cover { info.matched_cover.as_deref().map(|b| b.as_slice()) } else { None };
        let lyrics = if info.selections.lyrics { info.matched_lyrics.as_deref() } else { None };
        let include_trans = info.selections.include_trans;
        let song_id = if info.selections.song_id {
            matched_online_id.as_deref()
        } else {
            None
        };
        let netease_comment = if info.selections.netease_mark {
            match &matched_online_id {
                Some(id) => self.build_netease_comment_for_song(id, &info.path).await,
                None => None,
            }
        } else {
            None
        };
        match crate::data::metadata::save_metadata_to_file(
            &info.path, title, artist, album, date, cover, lyrics, include_trans, song_id, netease_comment.as_deref(),
        ) {
            Ok(()) => {
                self.set_toast(format!("已保存元数据 / Metadata saved"));
                self.refresh_local_copy_after_metadata_save(&info.path);
                if let Some(id) = matched_online_id {
                    if let Some(track) = self
                        .local_library
                        .library
                        .tracks
                        .iter_mut()
                        .find(|t| t.file_path == info.path)
                    {
                        if track.song_id.starts_with("local_") {
                            track.song_id = id.clone();
                            track.musicbrainz_track_id = Some(id);
                        }
                    }
                }
                if let Some(np) = self.now_playing.as_mut() {
                    if np.file_path.as_deref() == Some(info.path.as_path()) {
                        if info.selections.title {
                            np.title = info.matched_title.clone();
                        }
                        if info.selections.artist {
                            np.artist = info.matched_artist.clone();
                        }
                        if info.selections.album {
                            np.album = info.matched_album.clone();
                        }
                    }
                }
                {
                    let mut queue = self.queue_lock();
                    for track in queue.tracks.iter_mut() {
                        if track.file_path.as_deref() == Some(info.path.as_path()) {
                            if info.selections.title {
                                track.title = info.matched_title.clone();
                            }
                            if info.selections.artist {
                                track.artist = info.matched_artist.clone();
                            }
                            if info.selections.album {
                                track.album = info.matched_album.clone();
                            }
                        }
                    }
                }
            }
            Err(e) => {
                self.set_toast(format!("保存失败: {} / Save failed: {}", e, e));
            }
        }
        self.config.save_selections = info.selections;
        let _ = self.config.save();
        self.save_metadata_direct = false;
        self.save_metadata_active = false;
    }

    /// 抓取歌曲详情与流信息，构建完整网易云 163 key comment。
    /// 返回 `163 key(Don't modify):<base64>` 字符串；失败时返回 None（不写入 comment）。
    async fn build_netease_comment_for_song(&mut self, song_id: &str, path: &std::path::Path) -> Option<String> {
        let detail = self.api.song_detail(song_id).await.ok()?;
        let song = detail.body.pointer("/songs/0")?;

        let music_id = song
            .get("id")
            .and_then(|v| v.as_i64())
            .unwrap_or(song_id.parse().ok()?);
        let music_name = song.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let artist: Vec<serde_json::Value> = song
            .get("ar")
            .or_else(|| song.get("artists"))
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .map(|ar| {
                        serde_json::json!([
                            ar.get("name").and_then(|n| n.as_str()).unwrap_or(""),
                            ar.get("id").and_then(|i| i.as_i64()).unwrap_or(0),
                        ])
                    })
                    .collect()
            })
            .unwrap_or_default();
        let album_obj = song.get("album").or_else(|| song.get("al"));
        let album_id = album_obj
            .and_then(|a| a.get("id").and_then(|v| v.as_i64()))
            .unwrap_or(0);
        let album = album_obj
            .and_then(|a| a.get("name").and_then(|v| v.as_str()))
            .unwrap_or("")
            .to_string();
        let album_pic_doc_id = album_obj
            .and_then(|a| a.get("pic").and_then(|v| v.as_i64()))
            .unwrap_or(0);
        let album_pic = song
            .get("al")
            .and_then(|a| a.get("picUrl").and_then(|v| v.as_str()))
            .or_else(|| {
                song.get("album")
                    .and_then(|a| a.get("picUrl").and_then(|v| v.as_str()))
            })
            .unwrap_or("")
            .replace("http://", "https://")
            .to_string();
        let duration = song.get("dt").and_then(|v| v.as_i64()).unwrap_or(0);
        let mv_id = song.get("mv").and_then(|v| v.as_i64()).unwrap_or(0);
        let alias: Vec<String> = song
            .get("alias")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        let trans_names: Vec<String> = song
            .get("transNames")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default();

        // 流信息：仅取 mp3DocId（尽力获取，失败用默认/扩展名兜底）。
        // bitrate/format 须反映本地文件而非在线流（官方 163 key 取本地文件值）。
        let mut mp3_doc_id = String::new();
        if let Ok(stream) = self.api.song_url(song_id).await {
            if let Some(entry) = stream.body.pointer("/data/0") {
                mp3_doc_id = entry
                    .get("md5")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .or_else(|| {
                        entry
                            .get("dfsId")
                            .and_then(|v| v.as_i64())
                            .map(|v| v.to_string())
                    })
                    .or_else(|| entry.get("mp3DocId").and_then(|v| v.as_str()).map(str::to_string))
                    .unwrap_or_default();
            }
        }
        // format：本地容器扩展名（flac/ogg/mp3）。
        let format = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_lowercase())
            .unwrap_or_default();
        // bitrate：本地文件实际码率（bps）。lofty 的 overall_bitrate() 返回 kbps。
        let bitrate: i64 = lofty::read_from_path(path)
            .ok()
            .and_then(|t| {
                use lofty::file::AudioFile;
                t.properties().overall_bitrate()
            })
            .map(|kbps| kbps as i64 * 1000)
            .unwrap_or(0);

        let payload = format!(
            "{{\"musicId\":{},\"musicName\":{},\"artist\":{},\"albumId\":{},\"album\":{},\"albumPicDocId\":{},\"albumPic\":{},\"bitrate\":{},\"mp3DocId\":{},\"duration\":{},\"mvId\":{},\"alias\":{},\"transNames\":{},\"format\":{}}}",
            music_id,
            serde_json::to_string(&music_name).unwrap_or_else(|_| "\"\"".to_string()),
            serde_json::to_string(&artist).unwrap_or_else(|_| "[]".to_string()),
            album_id,
            serde_json::to_string(&album).unwrap_or_else(|_| "\"\"".to_string()),
            album_pic_doc_id,
            serde_json::to_string(&album_pic).unwrap_or_else(|_| "\"\"".to_string()),
            bitrate,
            serde_json::to_string(&mp3_doc_id).unwrap_or_else(|_| "\"\"".to_string()),
            duration,
            mv_id,
            serde_json::to_string(&alias).unwrap_or_else(|_| "[]".to_string()),
            serde_json::to_string(&trans_names).unwrap_or_else(|_| "[]".to_string()),
            serde_json::to_string(&format).unwrap_or_else(|_| "\"\"".to_string()),
        );
        crate::data::metadata::build_netease_comment(&payload)
    }

    async fn handle_save_metadata_key(&mut self, key: KeyEvent) {
        if let Some(buf) = self.save_metadata_id_input.clone() {
            match key.code {
                KeyCode::Esc => self.save_metadata_id_input = None,
                KeyCode::Backspace => {
                    if let Some(i) = self.save_metadata_id_input.as_mut() {
                        i.pop();
                    }
                }
                KeyCode::Enter => {
                    let id = buf.trim().to_string();
                    if id.is_empty() {
                        return;
                    }
                    self.save_metadata_id_input = None;
                    self.save_metadata_matched_online_id = Some(id.clone());
                    self.send_save_metadata_fetch_request(
                        crate::data::remote_fetch::FetchSource::Netease,
                        Some(id),
                    );
                }
                KeyCode::Char(c) => {
                    if let Some(i) = self.save_metadata_id_input.as_mut() {
                        i.push(c);
                    }
                }
                _ => {}
            }
            return;
        }
        match self.save_metadata_phase {
            SaveMetadataPhase::SourceSelect => match key.code {
                KeyCode::Esc => {
                    self.save_metadata_active = false;
                }
                KeyCode::Up | KeyCode::BackTab => {
                    self.save_metadata_source_index = if self.save_metadata_source_index == 0 {
                        5
                    } else {
                        self.save_metadata_source_index - 1
                    };
                }
                KeyCode::Down | KeyCode::Tab => {
                    self.save_metadata_source_index = (self.save_metadata_source_index + 1) % 6;
                }
                KeyCode::Enter => {
                    match self.save_metadata_source_index {
                        1 => self.start_save_metadata_match().await,
                        2 => {
                            let buf = self
                                .save_metadata_source_track()
                                .and_then(|t| t.file_path)
                                .and_then(|fp| {
                                    self.local_library
                                        .library
                                        .tracks
                                        .iter()
                                        .find(|lt| &lt.file_path == &fp)
                                        .and_then(|lt| {
                                            if !lt.song_id.starts_with("local_") {
                                                Some(lt.song_id.clone())
                                            } else {
                                                None
                                            }
                                        })
                                })
                                .unwrap_or_default();
                            self.save_metadata_id_input = Some(buf);
                        }
                        _ => self.start_save_metadata_fetch().await,
                    }
                }
                _ => {}
            },
            SaveMetadataPhase::Fetching => {
                if matches!(key.code, KeyCode::Esc) {
                    self.save_metadata_active = false;
                }
            }
            SaveMetadataPhase::MatchFailed => match key.code {
                KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => {
                    self.confirm_force_save_metadata().await;
                }
                KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {
                    self.set_toast("匹配失败 / Match failed");
                    self.save_metadata_matched_online_id = None;
                    self.save_metadata_picked_item = None;
                    self.save_metadata_active = false;
                }
                _ => {}
            },
            SaveMetadataPhase::SaveConfirm => match key.code {
                KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {
                    self.cancel_save_metadata();
                }
                KeyCode::Up | KeyCode::BackTab => {
                    if let Some(info) = self.save_metadata_pending_save.as_mut() {
                        info.focus = if info.focus == 0 { 8 } else { info.focus - 1 };
                    }
                }
                KeyCode::Down | KeyCode::Tab => {
                    if let Some(info) = self.save_metadata_pending_save.as_mut() {
                        info.focus = (info.focus + 1) % 9;
                    }
                }
                KeyCode::Char(' ') | KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => {
                    if matches!(key.code, KeyCode::Char(' ') | KeyCode::Tab) {
                        self.toggle_save_metadata_field();
                    } else {
                        self.confirm_save_metadata().await;
                    }
                }
                _ => {}
            },
        }
    }

    async fn handle_download_confirm_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Enter => self.confirm_download().await,
            KeyCode::Esc => {
                self.download_confirm = None;
            }
            KeyCode::Up | KeyCode::BackTab => {
                if let Some(ref mut confirm) = self.download_confirm {
                    if confirm.focused_config > 0 {
                        confirm.focused_config -= 1;
                    }
                }
            }
            KeyCode::Down | KeyCode::Tab => {
                if let Some(ref mut confirm) = self.download_confirm {
                    if confirm.focused_config < 2 {
                        confirm.focused_config += 1;
                    }
                }
            }
            KeyCode::Left | KeyCode::Right => {
                let delta = if key.code == KeyCode::Right { 1 } else { -1 };
                let focus = self
                    .download_confirm
                    .as_ref()
                    .map(|c| c.focused_config)
                    .unwrap_or(0);
                match focus {
                    0 => {
                        // Quality: cycle and re-fetch URL + size
                        let (song_id, new_quality) = {
                            let Some(confirm) = self.download_confirm.as_mut() else {
                                return;
                            };
                            confirm.selected_quality = confirm
                                .selected_quality
                                .cycle(delta, self.vip_audio_unlocked);
                            (
                                confirm.song_id.clone(),
                                confirm.selected_quality,
                            )
                        };
                        let level = new_quality.as_api_level().to_string();
                        match self.api.song_stream_url_with_quality(&song_id, &level).await {
                            Ok(result) => {
                                let new_file_name = self.compute_download_file_name(
                                    &self.download_confirm.as_ref().unwrap().title,
                                    &self.download_confirm.as_ref().unwrap().artist,
                                    &result.format_type,
                                    &result.url,
                                );
                                if let Some(confirm) = self.download_confirm.as_mut() {
                                    confirm.quality = level;
                                    confirm.file_size = result.size;
                                    confirm.url = result.url;
                                    confirm.format_type = result.format_type;
                                    confirm.file_name = new_file_name;
                                }
                            }
                            Err(err) => {
                                if let Some(confirm) = self.download_confirm.as_mut() {
                                    confirm.file_size = 0;
                                }
                                self.set_toast(format!(
                                    "{}: {}",
                                    self.lang_text("获取下载地址失败", "Failed to get download URL"),
                                    err
                                ));
                            }
                        }
                    }
                    1 => {
                        // Write metadata
                        self.config.write_metadata_after_download = self
                            .config
                            .write_metadata_after_download
                            .cycle(delta);
                        let _ = self.config.save();
                    }
                    2 => {
                        // Download action
                        self.config.download_action = self.config.download_action.cycle(delta);
                        if let Some(ref mut confirm) = self.download_confirm {
                            confirm.download_action = self.config.download_action;
                        }
                        let _ = self.config.save();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Download the confirmed online song, write metadata (per mode), upload to
    /// cloud, then remove the local file if not keeping it.
    fn open_download_panel(&mut self) {
        if self.cloud_upload_panel.open {
            self.cloud_upload_panel.active_tab = PanelTab::Download;
        } else if !self.cloud_upload_panel.open
            && self.overlay.is_none()
            && self.page != Page::Loading
        {
            self.cloud_upload_panel.scroll_offset = 0;
            self.cloud_upload_panel.open = true;
            self.cloud_upload_panel.anim_progress = 1.0;
            self.cloud_upload_panel.active_tab = PanelTab::Download;
        }
    }

fn start_playlist_detail_fetch(&mut self, playlist_id: &str, ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        let (res_tx, res_rx) = mpsc::channel::<PlaylistTrackFetchResult>();
        self.playlist_detail_fetch_rx = Some(res_rx);
        self.playlist_detail_fetch_loading = true;
        self.playlist_detail_fetch_playlist_id = Some(playlist_id.to_string());
        let worker = loop_playlist_track_fetch(self.api.clone(), res_tx, ids);
        tokio::spawn(worker);
    }

    fn tick_playlist_detail_fetch(&mut self) {
        let Some(rx) = self.playlist_detail_fetch_rx.as_mut() else {
            return;
        };
        loop {
            match rx.try_recv() {
                Ok(result) => {
                    self.playlist_detail_fetch_loading = false;
                    self.playlist_detail_fetch_rx = None;
                    if let Some(tracks) = result.tracks {
                        self.apply_playlist_detail_tracks(tracks);
                    }
                    self.playlist_detail_fetch_playlist_id = None;
                    return;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.playlist_detail_fetch_loading = false;
                    self.playlist_detail_fetch_rx = None;
                    self.playlist_detail_fetch_playlist_id = None;
                    return;
                }
            }
        }
    }

    fn apply_playlist_detail_tracks(&mut self, tracks: Vec<PlaylistTrack>) {
        if self
            .playlist_detail_fetch_playlist_id
            .as_deref()
            != self.playlist.id.as_deref()
        {
            return;
        }

        let focus = self.playlist.focused_idx;
        let scroll = self.playlist.scroll_offset;
        let filter = self.playlist.filter_query.clone();

        let flags = self.playlist_sort_flags(&tracks);
        self.playlist.set_tracks(tracks, &flags);

        if !filter.trim().is_empty() {
            self.playlist.filter_query = filter;
            let flags = self.playlist_sort_flags(&self.playlist.all_tracks);
            self.playlist.apply_sort(self.playlist.sort_mode, self.playlist.sort_direction, &flags);
        }

        self.playlist.focused_idx = focus.min(self.playlist.tracks.len().saturating_sub(1));
        self.playlist.scroll_offset = scroll;
        self.playlist.ensure_focus_visible();
    }

    fn apply_cloud_disk_items(&mut self, items: Vec<CloudItem>, song_ids: HashSet<String>) {
        self.home_sidebar.cloud_items = items;
        self.home_sidebar.cloud_count = self.home_sidebar.cloud_items.len();
        self.home_sidebar.cloud_loaded = true;
        self.cloud_song_ids = song_ids;
        self.home_sidebar.cloud_cover_url = self
            .home_sidebar
            .cloud_items
            .first()
            .and_then(|item| item.cover_url.clone());
        if let Some(first) = self.home_sidebar.created_playlists.first_mut() {
            if first.id.as_deref() == Some(CLOUD_DISK_PLAYLIST_ID) {
                first.track_count = self.home_sidebar.cloud_count;
                if first.cover_url.is_none() {
                    first.cover_url = self.home_sidebar.cloud_cover_url.clone();
                }
            }
        }
        let mut pinned_changed = false;
        if let Some(pinned) = self
            .config
            .home_pinned
            .iter_mut()
            .find(|p| p.is_playlist() && p.id.as_deref() == Some(CLOUD_DISK_PLAYLIST_ID))
        {
            if let Some(cloud_url) = self.home_sidebar.cloud_cover_url.clone() {
                if pinned.cover_url.as_deref() != Some(cloud_url.as_str()) {
                    pinned.cover_url = Some(cloud_url);
                    pinned_changed = true;
                }
            }
            if pinned_changed {
                let _ = self.config.save();
            }
            self.rebuild_home_pinned_tiles();
        }
        self.home_sidebar.clamp_focus();
        if self.playlist.id.as_deref() == Some(CLOUD_DISK_PLAYLIST_ID) {
            self.rebuild_open_cloud_disk_playlist();
        }
    }

    fn apply_cloud_match_to_local_item(
        &mut self,
        sid: &str,
        title: &str,
        artist: &str,
        album: Option<&str>,
    ) {
        let Some(item) = self.home_sidebar.cloud_items.iter_mut().find(|item| item.song_id == sid)
        else {
            return;
        };
        if !title.is_empty() {
            item.title = title.to_string();
        }
        if !artist.is_empty() {
            item.artist = artist.to_string();
        }
        if let Some(album) = album {
            if !album.is_empty() {
                item.album = album.to_string();
            }
        }
        if self.playlist.id.as_deref() == Some(CLOUD_DISK_PLAYLIST_ID) {
            self.rebuild_open_cloud_disk_playlist();
        }
    }

    fn rebuild_open_cloud_disk_playlist(&mut self) {
        let focus = self.playlist.focused_idx;
        let scroll = self.playlist.scroll_offset;
        let filter = self.playlist.filter_query.clone();

        let tracks: Vec<PlaylistTrack> = self
            .home_sidebar
            .cloud_items
            .iter()
            .map(CloudItem::to_playlist_track)
            .collect();
        let flags = self.playlist_sort_flags(&tracks);
        self.playlist.set_tracks(tracks, &flags);
        if !filter.trim().is_empty() {
            self.playlist.filter_query = filter;
            let flags = self.playlist_sort_flags(&self.playlist.all_tracks);
            self.playlist.apply_sort(self.playlist.sort_mode, self.playlist.sort_direction, &flags);
        }

        self.playlist.focused_idx = focus.min(self.playlist.tracks.len().saturating_sub(1));
        self.playlist.scroll_offset = scroll;
        self.playlist.ensure_focus_visible();
    }

    pub(crate) async fn resolve_current_user_id(&mut self) -> Result<String> {
        if let Some(uid) = self.home_sidebar.user_id.as_ref() {
            return Ok(uid.clone());
        }

        let account = match self.api.user_account().await {
            Ok(v) => v,
            Err(_) => self.api.login_status().await?,
        };
        let code = response_code(&account);
        if code != 200 {
            return Err(anyhow!(
                "{}({}): {}",
                self.lang_text("账号信息请求失败", "Failed to fetch account profile"),
                code,
                response_message(&account)
            ));
        }

        let uid = extract_current_user_id(&account).ok_or_else(|| {
            anyhow!(self.lang_text("未找到当前用户 ID", "Current user id not found"))
        })?;

        self.home_sidebar.user_id = Some(uid.clone());
        self.home_sidebar.liked_playlist_id = extract_liked_playlist_id(&account);
        if let Some(name) = extract_current_user_name(&account) {
            self.home_sidebar.user_name = name;
        }
        if let Some(url) = extract_current_user_avatar_url(&account) {
            self.home_sidebar.avatar_url = Some(url.clone());
            self.home_sidebar.avatar_cover.load(self.api.clone(), url);
        }
        let signature = extract_current_user_signature(&account);
        if !signature.is_empty() {
            self.home_sidebar.signature = signature;
        }
        let level = extract_current_user_level(&account);
        if level > 0 {
            self.home_sidebar.user_level = level;
        }
        self.home_sidebar.vip_type = extract_current_user_vip_type(&account);

        Ok(uid)
    }

    async fn tick_liked_song_refresh(&mut self) {
        if self.liked_song_ids.is_empty() {
            return;
        }
        if let Some(last) = self.last_liked_song_cache_at {
            if last.elapsed() < LIKED_SONG_REFRESH_PERIODIC {
                return;
            }
        }
        self.last_liked_song_cache_at = Some(Instant::now());
        let _ = self.refresh_liked_song_cache().await;
    }

    async fn refresh_liked_song_cache(&mut self) -> Result<()> {
        let uid = self.resolve_current_user_id().await?;
        let response = self.api.likelist(&uid).await?;
        let code = response_code(&response);
        if code != 200 {
            return Err(anyhow!(
                "{}({}): {}",
                self.lang_text("喜爱列表请求失败", "Failed to fetch liked songs"),
                code,
                response_message(&response)
            ));
        }

        self.liked_song_ids = parse_likelist_song_ids(&response.body);
        self.last_liked_song_cache_at = Some(Instant::now());
        eprintln!(
            "[R-DEBUG] refresh_liked_song_cache ok: parsed {} ids",
            self.liked_song_ids.len()
        );
        self.refresh_now_playing_like_state().await;
        Ok(())
    }

    /// 冷却门控的喜爱集合刷新：距上次成功刷新未超过 `min_interval` 且集合非空时跳过，
    /// 避免歌单打开/搜索/周期 tick 频繁打 likelist 接口。
    async fn refresh_liked_song_cache_if_stale(&mut self, min_interval: Duration) -> bool {
        if !self.liked_song_ids.is_empty() {
            if let Some(last) = self.last_liked_song_cache_at {
                if last.elapsed() < min_interval {
                    return false;
                }
            }
        }
        let _ = self.refresh_liked_song_cache().await;
        true
    }

    fn is_liked_playlist(&self, playlist_id: &str, title: Option<&str>) -> bool {
        if self
            .home_sidebar
            .liked_playlist_id
            .as_deref()
            .map(|id| id == playlist_id)
            .unwrap_or(false)
        {
            return true;
        }

        let title = title.unwrap_or_default().trim();
        !title.is_empty()
            && (title.contains("我喜欢的音乐")
                || title.to_ascii_lowercase().contains("liked songs"))
    }

    async fn refresh_online_playlist(&mut self, playlist_id: &str) -> Result<()> {
        let focus = self.playlist.focused_idx;
        let scroll = self.playlist.scroll_offset;
        let filter = self.playlist.filter_query.clone();

        self.load_playlist_detail(playlist_id).await?;

        if !filter.trim().is_empty() {
            self.playlist.filter_query = filter;
            let flags = self.playlist_sort_flags(&self.playlist.all_tracks);
            self.playlist.apply_sort(self.playlist.sort_mode, self.playlist.sort_direction, &flags);
        }

        self.playlist.focused_idx = focus.min(self.playlist.tracks.len().saturating_sub(1));
        self.playlist.scroll_offset = scroll;
        self.playlist.ensure_focus_visible();
        Ok(())
    }

    async fn load_playlist_detail(&mut self, playlist_id: &str) -> Result<()> {
        let response = self.api.playlist_detail(playlist_id).await?;
        let code = response_code(&response);
        if code != 200 {
            return Err(anyhow!(
                "请求失败({}): {}",
                code,
                response_message(&response)
            ));
        }

        let playlist = response
            .body
            .get("playlist")
            .ok_or_else(|| anyhow!("歌单数据缺失"))?;

        let title = playlist
            .get("name")
            .and_then(|value| value.as_str())
            .unwrap_or("未命名歌单")
            .to_string();

        let _ = self.refresh_liked_song_cache_if_stale(LIKED_SONG_REFRESH_ON_OPEN).await;
        eprintln!(
            "[R-DEBUG] load_playlist_detail: liked={} id={playlist_id} title={title}",
            self.is_liked_playlist(playlist_id, Some(&title))
        );

        let artist = playlist
            .pointer("/creator/nickname")
            .and_then(|value| value.as_str())
            .unwrap_or("网易云音乐")
            .to_string();

        let description = first_non_empty(
            playlist,
            &["/description", "/copywriter", "/creator/signature"],
        )
        .unwrap_or_else(|| "暂无简介".to_string());

        let cover_url = first_non_empty(playlist, &["/coverImgUrl", "/picUrl"]);

        let track_count = playlist
            .get("trackCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;

        let inline_tracks = if track_count > 0 {
            playlist
                .get("tracks")
                .and_then(|value| value.as_array())
                .map(|items| parse_tracks(items))
                .unwrap_or_default()
                .into_iter()
                .take(100)
                .collect()
        } else {
            Vec::new()
        };

        self.playlist.id = Some(playlist_id.to_string());
        self.playlist.title = title;
        self.playlist.artist = artist;
        self.playlist.description = description;
        let flags = self.playlist_sort_flags(&inline_tracks);
        self.playlist.set_tracks(inline_tracks, &flags);
        self.playlist.is_online_playlist = true;
        self.playlist.is_user_playlist = false;
        self.playlist.collect_confirm = false;
        self.playlist.delete_confirm = None;

        // Detect if this playlist belongs to the current user
        if let Some(creator_id) = playlist
            .pointer("/creator/userId")
            .and_then(|v| v.as_i64())
            .map(|v| v.to_string())
        {
            if let Some(ref uid) = self.home_sidebar.user_id {
                self.playlist.is_user_playlist = creator_id == *uid;
            }
        }

        if let Some(url) = cover_url.as_ref() {
            let mut pinned_changed = false;
            for pinned in &mut self.config.home_pinned {
                if pinned.is_playlist() && pinned.id.as_deref() == Some(playlist_id) {
                    if pinned.cover_url.as_deref() != Some(url.as_str()) {
                        pinned.cover_url = Some(url.clone());
                        pinned_changed = true;
                    }
                    break;
                }
            }
            if pinned_changed {
                let _ = self.config.save();
                self.rebuild_home_pinned_tiles();
            }
        }

        cover_url.map(|x| self.playlist.cover.load(self.api.clone(), x));

        let ids: Vec<String> = playlist
            .get("trackIds")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|t| t.get("id").and_then(|v| v.as_i64()))
                    .map(|id| id.to_string())
                    .collect()
            })
            .unwrap_or_default();
        if ids.len() > self.playlist.all_tracks.len() {
            self.start_playlist_detail_fetch(playlist_id, ids);
        }
        Ok(())
    }

    async fn load_daily_recommend_playlist(&mut self) -> Result<()> {
        let response = self.api.recommend_songs().await?;
        let code = response_code(&response);
        if code != 200 {
            return Err(anyhow!(
                "请求失败({}): {}",
                code,
                response_message(&response)
            ));
        }

        let songs = home_daily_song_items(&response.body).ok_or_else(|| {
            anyhow!(self.lang_text("每日推荐数据缺失", "Daily recommendations are missing"))
        })?;

        let tracks = parse_tracks(songs);
        if tracks.is_empty() {
            return Err(anyhow!(
                self.lang_text("每日推荐为空", "Daily recommendations are empty")
            ));
        }

        let cover_url = tracks.iter().find_map(|track| track.cover_url.clone());

        self.playlist.id = Some(HOME_DAILY_RECOMMEND_TILE_ID.to_string());
        self.playlist.title = self
            .lang_text("每日推荐", "Daily Recommendations")
            .to_string();
        self.playlist.artist = self
            .lang_text("网易云音乐", "Netease Cloud Music")
            .to_string();
        self.playlist.description = self
            .lang_text(
                "来自网易云每日推荐歌曲，按 Enter 播放",
                "Daily songs from Netease. Press Enter to play",
            )
            .to_string();
        let flags = self.playlist_sort_flags(&tracks);
        self.playlist.set_tracks(tracks, &flags);
        self.playlist.is_online_playlist = false;
        self.playlist.collect_confirm = false;
        cover_url.map(|x| self.playlist.cover.load(self.api.clone(), x));
        Ok(())
    }

    async fn load_album_detail(&mut self, album_id: &str) -> Result<()> {
        let response = self.api.album(album_id).await?;
        let code = response_code(&response);
        if code != 200 {
            return Err(anyhow!(
                "请求失败({}): {}",
                code,
                response_message(&response)
            ));
        }

        let album = response
            .body
            .get("album")
            .or_else(|| response.body.pointer("/data/album"))
            .ok_or_else(|| anyhow!("专辑数据缺失"))?;

        let title = album
            .get("name")
            .and_then(|value| value.as_str())
            .unwrap_or("未命名专辑")
            .to_string();

        let artist = first_non_empty(album, &["/artist/name", "/artists/0/name"])
            .unwrap_or_else(|| "网易云音乐".to_string());

        let description =
            first_non_empty(album, &["/description", "/company", "/type", "/subType"])
                .unwrap_or_else(|| self.lang_text("暂无简介", "No description").to_string());

        let cover_url = first_non_empty(album, &["/picUrl", "/blurPicUrl"]);

        let mut tracks = response
            .body
            .get("songs")
            .or_else(|| response.body.pointer("/data/songs"))
            .and_then(|value| value.as_array())
            .map(|items| parse_tracks(items))
            .unwrap_or_default();

        if let Some(album_cover_url) = cover_url.as_ref() {
            for track in &mut tracks {
                let missing_song_cover = track
                    .cover_url
                    .as_deref()
                    .map(|value| value.trim().is_empty())
                    .unwrap_or(true);
                if missing_song_cover {
                    track.cover_url = Some(album_cover_url.clone());
                }
            }
        }

        self.playlist.id = Some(album_id.to_string());
        self.playlist.title = title;
        self.playlist.artist = artist;
        self.playlist.description = description;
        let flags = self.playlist_sort_flags(&tracks);
        self.playlist.set_tracks(tracks, &flags);
        self.playlist.is_online_playlist = false;
        self.playlist.collect_confirm = false;
        cover_url.map(|x| self.playlist.cover.load(self.api.clone(), x));
        Ok(())
    }

    async fn load_cloud_disk_playlist(&mut self) -> Result<()> {
        if self.home_sidebar.cloud_items.is_empty() {
            let response = self.api.user_cloud(CLOUD_DISK_FIRST_BATCH, 0).await?;
            let code = response_code(&response);
            if code != 200 {
                return Err(anyhow!(
                    "请求失败({}): {}",
                    code,
                    response_message(&response)
                ));
            }
            let items: Vec<CloudItem> = response
                .body
                .get("data")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(CloudItem::from_value).collect())
                .unwrap_or_default();
            self.home_sidebar.cloud_items = items;
            self.home_sidebar.cloud_count = self.home_sidebar.cloud_items.len();
            self.cloud_song_ids.clear();
            for item in &self.home_sidebar.cloud_items {
                if !item.song_id.is_empty() {
                    self.cloud_song_ids.insert(item.song_id.clone());
                }
            }
            if self.home_sidebar.cloud_cover_url.is_none() {
                self.home_sidebar.cloud_cover_url = self
                    .home_sidebar
                    .cloud_items
                    .first()
                    .and_then(|item| item.cover_url.clone());
            }
        }
        self.load_playlist_from_cloud();
        self.start_cloud_disk_fetch(true);
        Ok(())
    }

    fn load_playlist_from_cloud(&mut self) {
        let tracks = self
            .home_sidebar
            .cloud_items
            .iter()
            .map(CloudItem::to_playlist_track)
            .collect::<Vec<_>>();
        let cover_url = tracks.iter().find_map(|track| track.cover_url.clone());

        self.playlist.id = Some(CLOUD_DISK_PLAYLIST_ID.to_string());
        self.playlist.title = self
            .lang_text("音乐网盘", "Cloud Disk")
            .to_string();
        self.playlist.artist = self
            .lang_text("网易云音乐", "Netease Cloud Music")
            .to_string();
        self.playlist.description = self
            .lang_text(
                "来自你的网易云音乐网盘，按 Enter 播放",
                "Songs from your Netease cloud disk. Press Enter to play",
            )
            .to_string();
        let flags = self.playlist_sort_flags(&tracks);
        self.playlist.set_tracks(tracks, &flags);
        self.playlist.is_online_playlist = false;
        self.playlist.collect_confirm = false;
        cover_url.map(|x| self.playlist.cover.load(self.api.clone(), x));
    }

    async fn load_author_detail(&mut self, artist_id: &str) -> Result<()> {
        let detail = self.api.artist_detail(artist_id).await.ok();
        let desc = self.api.artist_desc(artist_id).await.ok();
        let top_song = self.api.artist_top_song(artist_id).await.ok();
        let album = self.api.artist_album(artist_id, 60, 0).await.ok();

        if detail.is_none() && desc.is_none() && top_song.is_none() && album.is_none() {
            return Err(anyhow!("作者数据获取失败"));
        }

        let mut title = String::new();
        let mut description = String::new();
        let mut cover_url = None;

        if let Some(response) = detail.as_ref() {
            if response_code(response) == 200 {
                title = first_non_empty(
                    &response.body,
                    &["/data/artist/name", "/artist/name", "/data/name"],
                )
                .unwrap_or_default();
                cover_url = first_non_empty(
                    &response.body,
                    &[
                        "/data/artist/avatarUrl",
                        "/data/artist/cover",
                        "/artist/picUrl",
                        "/artist/img1v1Url",
                        "/artist/avatarUrl",
                    ],
                );
                description = first_non_empty(
                    &response.body,
                    &["/data/artist/briefDesc", "/artist/briefDesc"],
                )
                .unwrap_or_default();
            }
        }

        if title.is_empty() {
            if let Some(response) = top_song.as_ref() {
                if let Some(first_song) = response
                    .body
                    .get("songs")
                    .and_then(|value| value.as_array())
                    .and_then(|songs| songs.first())
                {
                    title = parse_artists(first_song).unwrap_or_default();
                }
            }
        }

        if let Some(response) = desc.as_ref() {
            if response_code(response) == 200 {
                if let Some(text) =
                    first_non_empty(&response.body, &["/briefDesc", "/data/briefDesc"])
                {
                    if !text.trim().is_empty() {
                        description = text;
                    }
                }

                if description.trim().is_empty() {
                    if let Some(text) = first_non_empty_intro_text(&response.body) {
                        description = text;
                    }
                }
            }
        }

        if title.trim().is_empty() {
            title = self.lang_text("未知作者", "Unknown Author").to_string();
        }

        if description.trim().is_empty() {
            description = self
                .lang_text("暂无作者简介", "No author description yet")
                .to_string();
        }

        let mut hot_songs = Vec::new();
        let mut albums = Vec::new();
        let mut eps = Vec::new();
        let mut singles = Vec::new();

        if let Some(response) = top_song.as_ref() {
            if response_code(response) == 200 {
                if let Some(items) = response
                    .body
                    .get("songs")
                    .and_then(|value| value.as_array())
                {
                    hot_songs = parse_tracks(items);
                }
            }
        }

        if let Some(response) = album.as_ref() {
            if response_code(response) == 200 {
                let album_items = response
                    .body
                    .get("hotAlbums")
                    .and_then(|value| value.as_array())
                    .or_else(|| {
                        response
                            .body
                            .pointer("/artist/albums")
                            .and_then(|value| value.as_array())
                    });

                if let Some(items) = album_items {
                    for item in items {
                        let Some(name) = item.get("name").and_then(|value| value.as_str()) else {
                            continue;
                        };

                        let size = item
                            .get("size")
                            .and_then(|value| value.as_i64())
                            .unwrap_or_default();

                        let kind = artist_album_kind(item);
                        let cover_url = first_non_empty(item, &["/picUrl", "/blurPicUrl"]);
                        let track = PlaylistTrack {
                            kind: match kind {
                                AuthorTileKind::HotSong => PlaylistTrackKind::Song,
                                AuthorTileKind::Album => PlaylistTrackKind::Album,
                                AuthorTileKind::Ep => PlaylistTrackKind::Ep,
                                AuthorTileKind::Single => PlaylistTrackKind::Single,
                            },
                            id: parse_value_as_string(item.get("id")),
                            title: name.to_string(),
                            artist: first_non_empty(item, &["/artist/name", "/artists/0/name"])
                                .unwrap_or_else(|| title.clone()),
                            album: name.to_string(),
                            cover_url,
                            duration_ms: 0,
                            duration: format!("{} {}", size, self.lang_text("首", "tracks")),
                            file_name: None,
                            file_size: None,
                            fee: None,
                        };

                        match kind {
                            AuthorTileKind::HotSong | AuthorTileKind::Album => albums.push(track),
                            AuthorTileKind::Ep => eps.push(track),
                            AuthorTileKind::Single => singles.push(track),
                        }
                    }
                }
            }
        }

        let hot_count = hot_songs.len();
        let album_count = albums.len();
        let ep_count = eps.len();
        let single_count = singles.len();

        let mut tiles = vec![
            AuthorTile::from_album(
                &self.api,
                self.lang_text("热门歌曲", "Hot Songs").to_string(),
                format!("{} {}", hot_count, self.lang_text("首", "tracks")),
                hot_songs
                    .first()
                    .and_then(|track| track.cover_url.clone())
                    .or_else(|| cover_url.clone()),
                AuthorTileKind::HotSong,
            ),
            AuthorTile::from_album(
                &self.api,
                self.lang_text("专辑", "Albums").to_string(),
                format!("{} {}", album_count, self.lang_text("张", "items")),
                albums
                    .first()
                    .and_then(|track| track.cover_url.clone())
                    .or_else(|| cover_url.clone()),
                AuthorTileKind::Album,
            ),
            AuthorTile::from_album(
                &self.api,
                "EP".to_string(),
                format!("{} {}", ep_count, self.lang_text("张", "items")),
                eps.first()
                    .and_then(|track| track.cover_url.clone())
                    .or_else(|| cover_url.clone()),
                AuthorTileKind::Ep,
            ),
            AuthorTile::from_album(
                &self.api,
                "Single".to_string(),
                format!("{} {}", single_count, self.lang_text("张", "items")),
                singles
                    .first()
                    .and_then(|track| track.cover_url.clone())
                    .or_else(|| cover_url.clone()),
                AuthorTileKind::Single,
            ),
        ];

        if tiles.is_empty() {
            tiles.push(AuthorTile::placeholder());
        }

        self.author.id = Some(artist_id.to_string());
        self.author.title = title;
        self.author.artist = match self.config.language {
            Language::Zh => format!(
                "热门 {} · 专辑 {} · EP {} · Single {}",
                hot_count, album_count, ep_count, single_count
            ),
            Language::En => format!(
                "Hot {} · Albums {} · EP {} · Singles {}",
                hot_count, album_count, ep_count, single_count
            ),
        };
        self.author.description = description;
        cover_url.map(|x| self.author.cover.load(self.api.clone(), x));
        self.author.set_tiles(tiles);
        self.author.hot_songs = hot_songs;
        self.author.albums = albums;
        self.author.eps = eps;
        self.author.singles = singles;
        self.author.focused_idx = 0;

        Ok(())
    }

    async fn execute_search(&mut self) -> Result<()> {
        let (keywords, filter) = parse_search_input(&self.search.query);
        let followed_author_query = is_followed_author_query(&keywords, filter);
        if keywords.is_empty() && !followed_author_query {
            self.search.status_line = "请输入搜索关键词".to_string();
            self.search.set_results(Vec::new());
            return Ok(());
        }

        self.search.filter = filter;
        self.search.next_offset = 0;
        self.search.has_more = true;

        if filter == SearchFilter::SongId {
            let response = self.api.song_detail(&keywords).await?;
            let code = response_code(&response);
            if code != 200 {
                return Err(anyhow!(
                    "请求失败({}): {}",
                    code,
                    response_message(&response)
                ));
            }
            self.search.has_more = false;
            let items = response
                .body
                .pointer("/songs")
                .and_then(|v| v.as_array())
                .map(|a| parse_song_items(a))
                .unwrap_or_default();
            let count = items.len();
            self.search.set_results(items);
            self.search.status_line =
                format!("{} 搜索完成，共 {} 条", filter.display_name(), count);
            let _ = self
                .refresh_liked_song_cache_if_stale(LIKED_SONG_REFRESH_ON_OPEN)
                .await;
            return Ok(());
        }

        let response = if followed_author_query {
            self.api.artist_sublist(SEARCH_RESULT_PAGE_SIZE, 0).await?
        } else {
            self.api
                .search(&keywords, filter.search_type(), SEARCH_RESULT_PAGE_SIZE, 0)
                .await?
        };
        let code = response_code(&response);
        if code != 200 {
            return Err(anyhow!(
                "请求失败({}): {}",
                code,
                response_message(&response)
            ));
        }

        let items = if followed_author_query {
            let page = parse_followed_author_page(&response);
            let count = page.items.len();
            let next_offset = page.fetched_count;
            let has_more = followed_author_has_more(&page, next_offset);
            self.search.set_results(page.items);
            self.search.next_offset = next_offset;
            self.search.has_more = has_more;
            self.search.status_line =
                format!("{} 搜索完成，共 {} 条", filter.display_name(), count);
            return Ok(());
        } else {
            parse_search_items(&response, filter)
        };
        let count = items.len();
        self.search.set_results(items);
        self.search.status_line = format!("{} 搜索完成，共 {} 条", filter.display_name(), count);
        let _ = self.refresh_liked_song_cache_if_stale(LIKED_SONG_REFRESH_ON_OPEN).await;
        Ok(())
    }

    async fn load_more_search_results(&mut self) -> Result<usize> {
        if !self.search.has_more {
            return Ok(0);
        }

        let (keywords, filter) = parse_search_input(&self.search.query);
        let followed_author_query = is_followed_author_query(&keywords, filter);
        if keywords.is_empty() && !followed_author_query {
            return Ok(0);
        }
        if filter == SearchFilter::SongId {
            return Ok(0);
        }

        let response = if followed_author_query {
            self.api
                .artist_sublist(SEARCH_RESULT_PAGE_SIZE, self.search.next_offset)
                .await?
        } else {
            self.api
                .search(
                    &keywords,
                    filter.search_type(),
                    SEARCH_RESULT_PAGE_SIZE,
                    self.search.next_offset,
                )
                .await?
        };
        let code = response_code(&response);
        if code != 200 {
            return Err(anyhow!(
                "请求失败({}): {}",
                code,
                response_message(&response)
            ));
        }

        if followed_author_query {
            let mut page = parse_followed_author_page(&response);
            let fetched_count = page.fetched_count;
            let added = page.items.len();
            self.search.results.append(&mut page.items);
            self.search.next_offset = self.search.next_offset.saturating_add(fetched_count);
            self.search.has_more = followed_author_has_more(&page, self.search.next_offset);

            if added == 0 {
                if self.search.has_more {
                    self.search.status_line = format!(
                        "{} 已加载 {} 条",
                        filter.display_name(),
                        self.search.results.len()
                    );
                } else {
                    self.search.status_line = format!(
                        "{} 搜索结果已全部加载，共 {} 条",
                        filter.display_name(),
                        self.search.results.len()
                    );
                }
                return Ok(0);
            }

            self.search.status_line = format!(
                "{} 已加载 {} 条",
                filter.display_name(),
                self.search.results.len()
            );
            return Ok(added);
        }

        let items = parse_search_items(&response, filter);
        let added = self.search.append_results(items);

        if added == 0 {
            self.search.has_more = false;
            self.search.status_line = format!(
                "{} 搜索结果已全部加载，共 {} 条",
                filter.display_name(),
                self.search.results.len()
            );
            return Ok(0);
        }

        self.search.status_line = format!(
            "{} 已加载 {} 条",
            filter.display_name(),
            self.search.results.len()
        );
        Ok(added)
    }

    async fn mark_login_success(&mut self, text: &str) {
        self.session_cookie = self.api.session_cookie().map(|value| value.to_string());
        self.complete_login_flow(text).await;
    }

    /// 登录后（或切换到已保存账号后）的公共初始化流程，并把当前账号写入会话存储。
    async fn complete_login_flow(&mut self, text: &str) {
        // 保存启动时已计算的本地目录计数，重置后恢复（避免重复 WalkDir）
        let saved_dir_counts = std::mem::take(&mut self.home_sidebar.local_dir_counts);

        // 并行网络调用：VIP 检查 + (账号解析+喜爱列表) 两条独立管线
        let api_vip = self.api.clone();
        let api_acct = self.api.clone();
        let (vip_result, acct_result) = tokio::join!(
            async move {
                let mut api = api_vip;
                let mut unlocked = false;
                if let Ok(response) = api.vip_info_v2().await {
                    unlocked = response_indicates_vip(&response);
                }
                if !unlocked {
                    if let Ok(response) = api.vip_info().await {
                        unlocked = response_indicates_vip(&response);
                    }
                }
                unlocked
            },
            async move {
                let mut api = api_acct;
                let account = match api.user_account().await {
                    Ok(v) if response_code(&v) == 200 => v,
                    _ => match api.login_status().await {
                        Ok(v) if response_code(&v) == 200 => v,
                        _ => return None,
                    },
                };
                let uid = extract_current_user_id(&account)?;
                let name = extract_current_user_name(&account);
                // 并行取喜爱列表
                let like_ids = match api.likelist(&uid).await {
                    Ok(resp) if response_code(&resp) == 200 => {
                        parse_likelist_song_ids(&resp.body)
                    }
                    _ => std::collections::HashSet::new(),
                };
                Some((uid, name, like_ids))
            }
        );

        self.vip_audio_unlocked = vip_result;
        self.set_audio_quality(self.config.audio_quality);

        self.home_sidebar = HomeSidebarState::default();
        self.home_sidebar.local_dirs = self.config.local_library_dirs.clone();
        self.home_sidebar.local_dir_counts = saved_dir_counts;
        self.cloud_song_ids.clear();
        self.cloud_disk_loading = false;
        self.cloud_disk_fetch_rx = None;

        if let Some((uid, name, like_ids)) = acct_result {
            self.home_sidebar.user_id = Some(uid.clone());
            if let Some(n) = name {
                self.home_sidebar.user_name = n;
            }
            self.liked_song_ids = like_ids;
            self.last_liked_song_cache_at = Some(Instant::now());
            self.activate_user_caches(&uid);
            if let Some(cookie) = self.session_cookie.clone() {
                let _ = crate::data::session::save_account(
                    &uid,
                    &cookie,
                    Some(self.home_sidebar.user_name.as_str()),
                    self.home_sidebar.avatar_url.as_deref(),
                );
            }
        }

        self.refresh_now_playing_like_state().await;
        self.playlist_detail_fetch_loading = false;
        self.playlist_detail_fetch_rx = None;
        self.playlist_detail_fetch_playlist_id = None;
        self.playlist_section_return_snapshot = None;
        self.home.status_line = text.to_string();
        self.begin_startup_loading();
        // 侧边栏听歌统计改为后台 spawn，不阻塞启动
        let api_listen = self.api.clone();
        let listen_mode = self.config.sidebar_listen_mode;
        let listen_handle = tokio::spawn(async move {
            let mut api = api_listen;
            let (duration_min, song_count) = match listen_mode {
                crate::data::config::SidebarListenMode::Today => {
                    let d = match api.listen_data_realtime_report("week").await {
                        Ok(resp) => {
                            let today = chrono::Local::now().format("%Y-%m-%d").to_string();
                            resp.body.pointer("/data/listenTimeDistributionBlock/durationDetails")
                                .and_then(|v| v.as_array())
                                .and_then(|arr| {
                                    arr.iter().find(|item| {
                                        item.get("period").and_then(|p| p.as_str()).map(|p| p == today).unwrap_or(false)
                                    }).and_then(|item| item.get("duration")).and_then(|d| d.as_i64())
                                }).unwrap_or(0)
                        }
                        Err(_) => 0,
                    };
                    let c = match api.listen_data_today_song().await {
                        Ok(resp) => resp.body.pointer("/data/songDTOs").and_then(|v| v.as_array()).map(|arr| arr.len()).unwrap_or(0),
                        Err(_) => 0,
                    };
                    (d, c)
                }
                crate::data::config::SidebarListenMode::Week => {
                    let d = match api.listen_data_realtime_report("week").await {
                        Ok(resp) => resp.body.pointer("/data/listenTimeDistributionBlock/durationDetails")
                            .and_then(|v| v.as_array())
                            .map(|arr| arr.iter().filter_map(|item| item.get("duration").and_then(|d| d.as_i64())).sum())
                            .unwrap_or(0),
                        Err(_) => 0,
                    };
                    (d, 0)
                }
                crate::data::config::SidebarListenMode::Month => {
                    let d = match api.listen_data_realtime_report("month").await {
                        Ok(resp) => resp.body.pointer("/data/listenTimeDistributionBlock/durationDetails")
                            .and_then(|v| v.as_array())
                            .map(|arr| arr.iter().filter_map(|item| item.get("duration").and_then(|d| d.as_i64())).sum())
                            .unwrap_or(0),
                        Err(_) => 0,
                    };
                    (d, 0)
                }
                crate::data::config::SidebarListenMode::Year => {
                    let d = match api.listen_data_year_report().await {
                        Ok(resp) => {
                            let current_year = chrono::Local::now().format("%Y").to_string();
                            resp.body.pointer("/data/yearItems").and_then(|v| v.as_array())
                                .and_then(|arr| arr.iter().find(|item| {
                                    item.get("year").and_then(|y| y.as_i64()).map(|y| y.to_string() == current_year).unwrap_or(false)
                                }).and_then(|item| item.get("playDuration")).and_then(|d| d.as_i64()))
                                .map(|secs| secs / 60).unwrap_or(0)
                        }
                        Err(_) => 0,
                    };
                    (d, 0)
                }
            };
            (duration_min, song_count)
        });
        self.start_cloud_disk_fetch(false);
        if let Err(err) = self.load_home_recommendations().await {
            self.home.status_line = format!("{}，推荐歌单加载失败: {}", text, err);
        }
        // 回收听歌统计结果
        if let Ok((duration_min, song_count)) = listen_handle.await {
            self.home_sidebar.api_listen_duration_min = duration_min;
            self.home_sidebar.api_today_song_count = song_count;
        }
        self.finish_startup_loading();
        self.try_restore_playback_memory().await;
    }
}

fn playback_repeat_mode_key(mode: PlaybackRepeatMode) -> &'static str {
    match mode {
        PlaybackRepeatMode::Sequence => "sequence",
        PlaybackRepeatMode::Shuffle => "shuffle",
        PlaybackRepeatMode::LoopAll => "loop_all",
        PlaybackRepeatMode::LoopOne => "loop_one",
    }
}

fn playback_repeat_mode_from_key(value: &str) -> Option<PlaybackRepeatMode> {
    match value {
        "sequence" => Some(PlaybackRepeatMode::Sequence),
        "shuffle" => Some(PlaybackRepeatMode::Shuffle),
        "loop_all" => Some(PlaybackRepeatMode::LoopAll),
        "loop_one" => Some(PlaybackRepeatMode::LoopOne),
        _ => None,
    }
}

fn startup_loading_progress_at(
    elapsed: f32,
    complete_elapsed: Option<f32>,
    complete_requested: bool,
) -> f32 {
    if elapsed <= 0.0 {
        return 0.0;
    }

    // Monotonic non-linear loading using a cubic-bezier-like y curve.
    let t = (elapsed / STARTUP_LOADING_FILL_SECS).clamp(0.0, 1.0);
    let eased = cubic_bezier_y(t, 0.08, 0.98);
    let base = eased.min(0.96);

    if !complete_requested {
        return base;
    }

    let complete_t =
        (complete_elapsed.unwrap_or(0.0) / STARTUP_LOADING_COMPLETE_RAMP_SECS).clamp(0.0, 1.0);
    let complete_eased = cubic_bezier_y(complete_t, 0.25, 1.0);
    (base + (1.0 - base) * complete_eased).clamp(0.0, 1.0)
}

fn cubic_bezier_y(t: f32, p1y: f32, p2y: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    let a = 3.0 * inv * inv * t * p1y;
    let b = 3.0 * inv * t * t * p2y;
    let c = t * t * t;
    (a + b + c).clamp(0.0, 1.0)
}

fn mpris_metadata_signature(track: &PlaybackTrack) -> u64 {
    let mut hasher = DefaultHasher::new();
    track.song_id.hash(&mut hasher);
    track.duration_ms.hash(&mut hasher);
    track
        .cover
        .as_ref()
        .map(|bytes| bytes.len())
        .unwrap_or(0)
        .hash(&mut hasher);
    track
        .cover_url
        .as_deref()
        .unwrap_or_default()
        .hash(&mut hasher);
    track
        .lyrics
        .as_ref()
        .map(|lines| lines.len())
        .unwrap_or(0)
        .hash(&mut hasher);
    track
        .lyrics
        .as_ref()
        .and_then(|lines| lines.last().map(|line| line.start_ms))
        .unwrap_or(0)
        .hash(&mut hasher);
    hasher.finish()
}

fn map_audio_state(state: AudioPlayerState) -> PlaybackRuntimeState {
    match state {
        AudioPlayerState::Playing => PlaybackRuntimeState::Playing,
        AudioPlayerState::Paused => PlaybackRuntimeState::Paused,
        AudioPlayerState::Stopped => PlaybackRuntimeState::Stopped,
    }
}

fn braille_from_two_bars(left: u8, right: u8) -> char {
    const LEFT_BITS: [u8; 4] = [6, 2, 1, 0];
    const RIGHT_BITS: [u8; 4] = [7, 5, 4, 3];

    let mut dots = 0u8;
    for idx in 0..left.min(4) {
        dots |= 1 << LEFT_BITS[idx as usize];
    }
    for idx in 0..right.min(4) {
        dots |= 1 << RIGHT_BITS[idx as usize];
    }

    if dots == 0 {
        ' '
    } else {
        char::from_u32(0x2800 + dots as u32).unwrap_or(' ')
    }
}

fn pick_shuffle_index(len: usize, current: usize) -> usize {
    if len <= 1 {
        return 0;
    }

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as usize;
    let mut index = now % len;
    if index == current {
        index = (index + 1) % len;
    }
    index
}

pub(crate) fn response_code(response: &ApiResponse) -> i64 {
    response
        .body
        .get("code")
        .and_then(|value| value.as_i64())
        .unwrap_or(response.status)
}

pub(crate) fn response_message(response: &ApiResponse) -> String {
    if let Some(message) = response.body.get("msg").and_then(|value| value.as_str()) {
        return message.to_string();
    }
    if let Some(message) = response
        .body
        .get("message")
        .and_then(|value| value.as_str())
    {
        return message.to_string();
    }
    "未知错误".to_string()
}

fn truncate_text(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (index, ch) in text.chars().enumerate() {
        if index >= max_chars {
            out.push_str("...");
            return out;
        }
        out.push(ch);
    }
    out
}

fn extract_qr_key(response: &ApiResponse) -> String {
    for pointer in ["/data/unikey", "/data/uniKey", "/unikey", "/uniKey"] {
        if let Some(value) = response
            .body
            .pointer(pointer)
            .and_then(|value| value.as_str())
        {
            if !value.trim().is_empty() {
                return value.to_string();
            }
        }
    }
    String::new()
}

fn extract_qr_url(response: &ApiResponse) -> String {
    for pointer in ["/data/qrurl", "/data/qrUrl", "/qrurl", "/qrUrl"] {
        if let Some(value) = response
            .body
            .pointer(pointer)
            .and_then(|value| value.as_str())
        {
            if !value.trim().is_empty() {
                return value.to_string();
            }
        }
    }
    String::new()
}

fn char_count(text: &str) -> usize {
    text.chars().count()
}

fn byte_index_for_char(text: &str, char_index: usize) -> usize {
    if char_index == 0 {
        return 0;
    }

    text.char_indices()
        .nth(char_index)
        .map(|(idx, _)| idx)
        .unwrap_or(text.len())
}

fn insert_char_at(text: &mut String, char_index: usize, ch: char) {
    let byte_index = byte_index_for_char(text, char_index);
    text.insert(byte_index, ch);
}

fn remove_char_before(text: &mut String, char_index: usize) -> usize {
    if char_index == 0 {
        return 0;
    }

    let start = byte_index_for_char(text, char_index - 1);
    let end = byte_index_for_char(text, char_index);
    if start < end && end <= text.len() {
        text.drain(start..end);
    }
    char_index.saturating_sub(1)
}

fn remove_char_at(text: &mut String, char_index: usize) {
    let start = byte_index_for_char(text, char_index);
    let end = byte_index_for_char(text, char_index + 1);
    if start < end && end <= text.len() {
        text.drain(start..end);
    }
}

fn char_index_for_display_column(text: &str, column: u16) -> usize {
    let mut width = 0usize;
    let target = column as usize;
    let mut index = 0usize;

    for ch in text.chars() {
        let ch_width = ch.width().unwrap_or(1).max(1);
        if width + ch_width > target {
            break;
        }
        width += ch_width;
        index += 1;
    }

    index
}

struct RecommendCard {
    id: Option<String>,
    title: String,
    subtitle: String,
    cover_url: Option<String>,
}

fn home_daily_song_items(body: &Value) -> Option<&[Value]> {
    body.pointer("/data/dailySongs")
        .and_then(|value| value.as_array().map(Vec::as_slice))
        .or_else(|| {
            body.get("dailySongs")
                .and_then(|value| value.as_array().map(Vec::as_slice))
        })
        .or_else(|| {
            body.pointer("/recommend")
                .and_then(|value| value.as_array().map(Vec::as_slice))
        })
        .or_else(|| {
            body.pointer("/data/recommend")
                .and_then(|value| value.as_array().map(Vec::as_slice))
        })
}

fn normalize_home_pinned_title(title: &str) -> Option<&'static str> {
    let compact: String = title.chars().filter(|ch| !ch.is_whitespace()).collect();

    if compact.contains("私人雷达") && !compact.contains("欧美") {
        return Some("私人雷达");
    }
    if compact.contains("每日推荐") {
        return Some("每日推荐");
    }

    None
}

fn is_pinned_home_tile(tile: &HomeTile) -> bool {
    tile.id
        .as_deref()
        .map(|id| id.starts_with("pin:pl:") || id.starts_with("pin:local:"))
        .unwrap_or(false)
}

fn prioritize_home_tiles(
    mut tiles: Vec<HomeTile>,
    show_more: bool,
) -> Vec<HomeTile> {
    let mut pinned = Vec::with_capacity(HOME_PINNED_TITLES.len());

    for target in HOME_PINNED_TITLES {
        if let Some(index) = tiles
            .iter()
            .position(|tile| normalize_home_pinned_title(&tile.title) == Some(target))
        {
            let mut tile = tiles.remove(index);
            tile.title = target.to_string();
            tile.subtitle.clear();
            pinned.push(tile);
            continue;
        }

        if target == "每日推荐" {
            pinned.push(HomeTile::placeholder_daily());
        } else {
            pinned.push(HomeTile::from_recommendation(
                None,
                target.to_string(),
                String::new(),
                None,
            ));
        }
    }

    pinned.extend(tiles);

    if !show_more && pinned.len() > HOME_PINNED_TITLES.len() {
        pinned.truncate(HOME_PINNED_TITLES.len());
    }

    if pinned.is_empty() {
        pinned.push(HomeTile::placeholder_daily());
    }

    pinned
}

fn parse_recommend_cards(response: &ApiResponse, limit: usize) -> Vec<RecommendCard> {
    response
        .body
        .get("recommend")
        .and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let title = item
                        .get("name")
                        .and_then(|value| value.as_str())?
                        .to_string();
                    let subtitle = first_non_empty(item, &["/copywriter", "/creator/nickname"])
                        .unwrap_or_else(|| "推荐歌单".to_string());
                    Some(RecommendCard {
                        id: parse_value_as_string(item.get("id")),
                        title,
                        subtitle,
                        cover_url: first_non_empty(item, &["/picUrl", "/coverImgUrl"]),
                    })
                })
                .take(limit.max(1))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_personalized_cards(response: &ApiResponse, limit: usize) -> Vec<RecommendCard> {
    response
        .body
        .get("result")
        .and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let title = item
                        .get("name")
                        .and_then(|value| value.as_str())?
                        .to_string();
                    let subtitle = first_non_empty(item, &["/copywriter", "/creator/nickname"])
                        .unwrap_or_else(|| "推荐歌单".to_string());
                    Some(RecommendCard {
                        id: parse_value_as_string(item.get("id")),
                        title,
                        subtitle,
                        cover_url: first_non_empty(item, &["/picUrl", "/coverImgUrl"]),
                    })
                })
                .take(limit.max(1))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_playlists_cards(response: &ApiResponse, limit: usize) -> Vec<RecommendCard> {
    response
        .body
        .get("playlists")
        .and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let title = item
                        .get("name")
                        .and_then(|value| value.as_str())?
                        .to_string();
                    let subtitle = first_non_empty(
                        item,
                        &["/copywriter", "/description", "/creator/nickname"],
                    )
                    .unwrap_or_else(|| "推荐歌单".to_string());
                    Some(RecommendCard {
                        id: parse_value_as_string(item.get("id")),
                        title,
                        subtitle,
                        cover_url: first_non_empty(item, &["/coverImgUrl", "/picUrl"]),
                    })
                })
                .take(limit.max(1))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_home_sidebar_playlists(response: &ApiResponse) -> Vec<HomeSidebarPlaylist> {
    let Some(items) = response
        .body
        .get("playlist")
        .and_then(|value| value.as_array())
        .or_else(|| {
            response
                .body
                .pointer("/data/list")
                .and_then(|value| value.as_array())
        })
        .or_else(|| {
            response
                .body
                .pointer("/data/playlist")
                .and_then(|value| value.as_array())
        })
    else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(title) = item.get("name").and_then(|value| value.as_str()) else {
            continue;
        };

        let track_count = item
            .get("trackCount")
            .and_then(|value| value.as_u64())
            .map(|value| value as usize)
            .or_else(|| {
                item.get("trackCount")
                    .and_then(|value| value.as_i64())
                    .map(|value| value.max(0) as usize)
            })
            .unwrap_or(0);

        out.push(HomeSidebarPlaylist {
            id: parse_value_as_string(item.get("id")),
            title: title.to_string(),
            creator: item
                .pointer("/creator/nickname")
                .and_then(|value| value.as_str())
                .unwrap_or("Unknown User")
                .to_string(),
            track_count,
            cover_url: first_non_empty(item, &["/coverImgUrl", "/coverUrl", "/picUrl"]).map(|s| s.to_string()),
        });
    }

    out
}

fn extract_current_user_id(response: &ApiResponse) -> Option<String> {
    for pointer in [
        "/profile/userId",
        "/data/profile/userId",
        "/account/id",
        "/data/account/id",
    ] {
        if let Some(value) = response.body.pointer(pointer) {
            if let Some(id) = parse_value_as_string(Some(value)) {
                if !id.trim().is_empty() {
                    return Some(id);
                }
            }
        }
    }

    None
}

fn extract_liked_playlist_id(response: &ApiResponse) -> Option<String> {
    for pointer in [
        "/profile/playlistId",
        "/data/profile/playlistId",
        "/profile/likesPlaylistId",
        "/data/profile/likesPlaylistId",
    ] {
        if let Some(value) = response.body.pointer(pointer) {
            if let Some(id) = parse_value_as_string(Some(value)) {
                if !id.trim().is_empty() {
                    return Some(id);
                }
            }
        }
    }

    None
}

fn extract_current_user_name(response: &ApiResponse) -> Option<String> {
    for pointer in [
        "/profile/nickname",
        "/data/profile/nickname",
        "/account/userName",
        "/data/account/userName",
    ] {
        if let Some(name) = response
            .body
            .pointer(pointer)
            .and_then(|value| value.as_str())
        {
            let name = name.trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }

    None
}

fn extract_current_user_avatar_url(response: &ApiResponse) -> Option<String> {
    for pointer in ["/profile/avatarUrl", "/data/profile/avatarUrl"] {
        if let Some(url) = response
            .body
            .pointer(pointer)
            .and_then(|value| value.as_str())
        {
            let url = url.trim();
            if !url.is_empty() {
                return Some(url.to_string());
            }
        }
    }
    None
}

fn extract_current_user_signature(response: &ApiResponse) -> String {
    for pointer in ["/profile/signature", "/data/profile/signature"] {
        if let Some(sig) = response
            .body
            .pointer(pointer)
            .and_then(|value| value.as_str())
        {
            let sig = sig.trim();
            if !sig.is_empty() {
                return sig.to_string();
            }
        }
    }
    String::new()
}

fn extract_current_user_level(response: &ApiResponse) -> u32 {
    for pointer in ["/profile/level", "/data/profile/level"] {
        if let Some(level) = response
            .body
            .pointer(pointer)
            .and_then(|value| value.as_u64())
        {
            return level as u32;
        }
    }
    0
}

fn extract_current_user_vip_type(response: &ApiResponse) -> u32 {
    for pointer in ["/profile/vipType", "/data/profile/vipType", "/account/vipType", "/data/account/vipType"] {
        if let Some(vip) = response
            .body
            .pointer(pointer)
            .and_then(|value| value.as_u64())
        {
            return vip as u32;
        }
    }
    0
}

pub(crate) fn parse_comment_item(value: &Value) -> Option<CommentItem> {
    let comment_id = value.get("commentId").and_then(|v| v.as_i64()).map(|v| v.to_string()).unwrap_or_default();
    let user_name = value
        .pointer("/user/nickname")
        .and_then(|v| v.as_str())
        .unwrap_or("匿名用户")
        .to_string();
    let content = value.get("content")?.as_str()?.to_string();
    let time = value.get("time").and_then(|v| v.as_i64()).unwrap_or(0);
    let liked_count = value.get("likedCount").and_then(|v| v.as_i64()).unwrap_or(0);
    let avatar_url = value
        .pointer("/user/avatarUrl")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let liked = value.get("liked").and_then(|v| v.as_bool()).unwrap_or(false);
    Some(CommentItem {
        comment_id,
        user_name,
        content,
        time,
        liked_count,
        avatar_url,
        liked,
    })
}

fn parse_tracks(items: &[Value]) -> Vec<PlaylistTrack> {
    let mut tracks = Vec::new();

    for item in items {
        let Some(title) = item.get("name").and_then(|value| value.as_str()) else {
            continue;
        };

        let artist = parse_artists(item)
            .unwrap_or_else(|| "Unknown Artist".to_string())
            .trim()
            .to_string();
        let duration_ms = item
            .get("dt")
            .and_then(|value| value.as_i64())
            .or_else(|| item.get("duration").and_then(|value| value.as_i64()))
            .unwrap_or(0);

        tracks.push(PlaylistTrack {
            kind: PlaylistTrackKind::Song,
            id: parse_value_as_string(item.get("id")),
            title: title.to_string(),
            artist,
            album: item
                .pointer("/al/name")
                .and_then(|value| value.as_str())
                .unwrap_or("Unknown Album")
                .to_string(),
            cover_url: first_non_empty(item, &["/al/picUrl", "/album/picUrl"]),
            duration_ms,
            duration: format_duration(duration_ms),
            file_name: None,
            file_size: None,
            fee: item.get("fee").and_then(|v| v.as_i64()),
        });
    }

    tracks
}

fn cloud_item_cover_url(item: &Value) -> Option<String> {
    first_non_empty(item, &["/simpleSong/al/picUrl"]).or_else(|| {
        item.get("coverId")
            .and_then(|v| parse_value_as_string(Some(v)))
            .map(|cover_id| format!("https://p1.music.126.net/{cover_id}.jpg"))
    })
}

/// Lean in-memory representation of a cloud-disk track. Parsed once during
/// fetch so the UI never holds the full raw serde_json::Value tree.
#[derive(Debug, Clone, Default)]
pub(crate) struct CloudItem {
    pub(crate) song_id: String,
    pub(crate) title: String,
    pub(crate) artist: String,
    pub(crate) album: String,
    pub(crate) duration_ms: i64,
    pub(crate) cover_url: Option<String>,
    pub(crate) file_name: Option<String>,
    pub(crate) file_size: Option<u64>,
}

impl CloudItem {
    fn from_value(item: &Value) -> Option<Self> {
        let song_id = item
            .get("songId")
            .and_then(|v| parse_value_as_string(Some(v)))
            .filter(|id| !id.is_empty())?;

        let title = first_non_empty(item, &["/simpleSong/name", "/songName"])
            .unwrap_or_else(|| "Unknown Song".to_string());
        let artist = item
            .pointer("/simpleSong/ar")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                    .collect::<Vec<_>>()
                    .join(" / ")
            })
            .filter(|s| !s.is_empty())
            .or_else(|| {
                item.get("artist")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_else(|| "Unknown Artist".to_string());
        let album = first_non_empty(item, &["/simpleSong/al/name", "/album"])
            .unwrap_or_else(|| "Unknown Album".to_string());
        let duration_ms = item
            .pointer("/simpleSong/dt")
            .and_then(|value| value.as_i64())
            .unwrap_or(0);
        let cover_url = cloud_item_cover_url(item);
        let file_name = item
            .get("fileName")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let file_size = item
            .get("fileSize")
            .and_then(|v| v.as_u64())
            .filter(|&s| s > 0);

        Some(CloudItem {
            song_id,
            title,
            artist,
            album,
            duration_ms,
            cover_url,
            file_name,
            file_size,
        })
    }

    fn to_playlist_track(&self) -> PlaylistTrack {
        PlaylistTrack {
            kind: PlaylistTrackKind::Song,
            id: Some(self.song_id.clone()),
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            cover_url: self.cover_url.clone(),
            duration_ms: self.duration_ms,
            duration: format_duration(self.duration_ms),
            file_name: self.file_name.clone(),
            file_size: self.file_size,
            fee: None,
        }
    }
}

fn parse_song_like_check_result(body: &Value, song_id: &str) -> Option<bool> {
    if let Some(value) = body.pointer(&format!("/data/{song_id}")) {
        if let Some(liked) = parse_song_like_check_flag(value) {
            return Some(liked);
        }
    }

    for pointer in [
        "/data/0/liked",
        "/songs/0/liked",
        "/data/songs/0/liked",
        "/liked",
    ] {
        if let Some(value) = body.pointer(pointer) {
            if let Some(liked) = parse_song_like_check_flag(value) {
                return Some(liked);
            }
        }
    }

    if let Some(obj) = body.get("data").and_then(|value| value.as_object()) {
        for value in obj.values() {
            if let Some(liked) = parse_song_like_check_flag(value) {
                return Some(liked);
            }
        }
    }

    None
}

fn parse_song_like_check_flag(value: &Value) -> Option<bool> {
    if let Some(flag) = value.as_bool() {
        return Some(flag);
    }

    if let Some(flag) = value.as_i64() {
        return match flag {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
    }

    if let Some(flag) = value.as_u64() {
        return match flag {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
    }

    if let Some(flag) = value.as_str() {
        return match flag.trim().to_ascii_lowercase().as_str() {
            "0" | "false" => Some(false),
            "1" | "true" => Some(true),
            _ => None,
        };
    }

    None
}

fn parse_likelist_song_ids(body: &Value) -> HashSet<String> {
    let mut out = HashSet::new();
    let arrays = [
        body.pointer("/ids").and_then(|value| value.as_array()),
        body.pointer("/data/ids").and_then(|value| value.as_array()),
        body.pointer("/data").and_then(|value| value.as_array()),
    ];

    for maybe_arr in arrays {
        let Some(arr) = maybe_arr else {
            continue;
        };

        for item in arr {
            if let Some(value) = item
                .as_i64()
                .map(|value| value.to_string())
                .or_else(|| item.as_u64().map(|value| value.to_string()))
                .or_else(|| item.as_str().map(|value| value.trim().to_string()))
            {
                if !value.is_empty() {
                    out.insert(value);
                }
            }
        }
    }

    out
}

fn first_non_empty_intro_text(value: &Value) -> Option<String> {
    value
        .get("introduction")
        .and_then(|item| item.as_array())
        .and_then(|items| {
            items
                .iter()
                .find_map(|intro| first_non_empty(intro, &["/txt", "/ti"]))
        })
}

fn artist_album_kind(item: &Value) -> AuthorTileKind {
    let type_text = item
        .get("type")
        .and_then(|value| value.as_str())
        .unwrap_or_default();
    let sub_type_text = item
        .get("subType")
        .and_then(|value| value.as_str())
        .unwrap_or_default();

    let type_lower = type_text.to_ascii_lowercase();
    let sub_type_lower = sub_type_text.to_ascii_lowercase();

    let is_single = type_lower.contains("single")
        || sub_type_lower.contains("single")
        || type_text.contains("单曲")
        || sub_type_text.contains("单曲");
    if is_single {
        return AuthorTileKind::Single;
    }

    let is_ep =
        type_lower.contains("ep") || sub_type_lower.contains("ep") || type_text.contains("EP");
    if is_ep {
        return AuthorTileKind::Ep;
    }

    AuthorTileKind::Album
}

fn parse_search_input(raw: &str) -> (String, SearchFilter) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (String::new(), SearchFilter::Single);
    }

    let lower = trimmed.to_ascii_lowercase();

    for (suffix, filter) in [
        ("@single", SearchFilter::Single),
        ("@id", SearchFilter::SongId),
        ("@album", SearchFilter::Album),
        ("@author", SearchFilter::Author),
        ("@artist", SearchFilter::Author),
        ("@list", SearchFilter::Playlist),
    ] {
        if lower.ends_with(suffix) {
            let cut = trimmed.len().saturating_sub(suffix.len());
            let stripped = &trimmed[..cut];
            return (stripped.trim().to_string(), filter);
        }
    }

    (trimmed.to_string(), SearchFilter::Single)
}

fn is_followed_author_query(keywords: &str, filter: SearchFilter) -> bool {
    filter == SearchFilter::Author && keywords.trim().is_empty()
}

struct FollowedAuthorPage {
    items: Vec<SearchItem>,
    fetched_count: usize,
    has_more: Option<bool>,
    total_count: Option<usize>,
}

fn parse_followed_author_page(response: &ApiResponse) -> FollowedAuthorPage {
    let items = response
        .body
        .get("data")
        .and_then(|value| value.as_array())
        .or_else(|| {
            response
                .body
                .get("artists")
                .and_then(|value| value.as_array())
        })
        .or_else(|| {
            response
                .body
                .pointer("/result/artists")
                .and_then(|value| value.as_array())
        });

    let fetched_count = items.map(|values| values.len()).unwrap_or_default();
    let parsed_items = items
        .map(|values| parse_author_items(values))
        .unwrap_or_default();

    let has_more = ["/hasMore", "/more", "/data/hasMore", "/result/hasMore"]
        .iter()
        .find_map(|pointer| {
            response
                .body
                .pointer(pointer)
                .and_then(|value| value.as_bool())
        });
    let total_count = ["/count", "/data/count", "/result/count"]
        .iter()
        .find_map(|pointer| parse_usize_value(response.body.pointer(pointer)));

    FollowedAuthorPage {
        items: parsed_items,
        fetched_count,
        has_more,
        total_count,
    }
}

fn followed_author_has_more(page: &FollowedAuthorPage, next_offset: usize) -> bool {
    if page.fetched_count == 0 {
        return false;
    }

    if let Some(has_more) = page.has_more {
        return has_more;
    }

    if let Some(total_count) = page.total_count {
        return next_offset < total_count;
    }

    page.fetched_count >= SEARCH_RESULT_PAGE_SIZE
}

fn parse_usize_value(value: Option<&Value>) -> Option<usize> {
    let value = value?;
    if let Some(number) = value.as_u64() {
        return Some(number as usize);
    }
    if let Some(number) = value.as_i64() {
        if number >= 0 {
            return Some(number as usize);
        }
    }
    if let Some(text) = value.as_str() {
        return text.trim().parse::<usize>().ok();
    }
    None
}

pub(crate) fn parse_search_items(response: &ApiResponse, filter: SearchFilter) -> Vec<SearchItem> {
    let Some(result) = response.body.get("result") else {
        return Vec::new();
    };

    match filter {
        SearchFilter::Single => result
            .get("songs")
            .and_then(|value| value.as_array())
            .map(|items| parse_song_items(items))
            .unwrap_or_default(),
        SearchFilter::SongId => Vec::new(),
        SearchFilter::Album => result
            .get("albums")
            .and_then(|value| value.as_array())
            .map(|items| parse_album_items(items))
            .unwrap_or_default(),
        SearchFilter::Author => result
            .get("artists")
            .and_then(|value| value.as_array())
            .map(|items| parse_author_items(items))
            .unwrap_or_default(),
        SearchFilter::Playlist => result
            .get("playlists")
            .and_then(|value| value.as_array())
            .map(|items| parse_playlist_items(items))
            .unwrap_or_default(),
    }
}

pub(crate) fn parse_song_items(items: &[Value]) -> Vec<SearchItem> {
    let mut out = Vec::new();

    for item in items {
        let Some(name) = item.get("name").and_then(|value| value.as_str()) else {
            continue;
        };
        let artist = parse_artists(item).unwrap_or_else(|| "Unknown Artist".to_string());
        let duration = item
            .get("dt")
            .and_then(|value| value.as_i64())
            .or_else(|| item.get("duration").and_then(|value| value.as_i64()))
            .unwrap_or(0);

        out.push(SearchItem {
            left_label: format!("{} - {}", name, artist),
            right_label: format_duration(duration),
            type_tag: None,
            song_id: parse_value_as_string(item.get("id")),
            album_id: None,
            playlist_id: None,
            artist_id: None,
            title: Some(name.to_string()),
            artist: Some(artist),
            album: first_non_empty(item, &["/al/name", "/album/name"]),
            cover_url: first_non_empty(item, &["/al/picUrl", "/album/picUrl"]),
            duration_ms: Some(duration),
            fee: item.get("fee").and_then(|v| v.as_i64()),
        });
    }

    out
}

fn parse_album_items(items: &[Value]) -> Vec<SearchItem> {
    let mut out = Vec::new();

    for item in items {
        let Some(name) = item.get("name").and_then(|value| value.as_str()) else {
            continue;
        };

        let artist = item
            .pointer("/artist/name")
            .and_then(|value| value.as_str())
            .unwrap_or("Unknown Artist");
        let size = item
            .get("size")
            .and_then(|value| value.as_i64())
            .unwrap_or_default();

        out.push(SearchItem {
            left_label: format!("{} - {}", name, artist),
            right_label: format!("{} 首", size),
            type_tag: Some("@album".to_string()),
            song_id: None,
            album_id: parse_value_as_string(item.get("id")),
            playlist_id: None,
            artist_id: None,
            title: Some(name.to_string()),
            artist: Some(artist.to_string()),
            album: Some(name.to_string()),
            cover_url: first_non_empty(item, &["/picUrl", "/blurPicUrl"]),
            duration_ms: None,
            fee: None,
        });
    }

    out
}

fn parse_author_items(items: &[Value]) -> Vec<SearchItem> {
    let mut out = Vec::new();

    for item in items {
        let Some(name) = item.get("name").and_then(|value| value.as_str()) else {
            continue;
        };

        let album_size = item
            .get("albumSize")
            .and_then(|value| value.as_i64())
            .unwrap_or_default();

        out.push(SearchItem {
            left_label: name.to_string(),
            right_label: format!("{} 张专辑", album_size),
            type_tag: Some("@author".to_string()),
            song_id: None,
            album_id: None,
            playlist_id: None,
            artist_id: parse_value_as_string(item.get("id")),
            title: None,
            artist: Some(name.to_string()),
            album: None,
            cover_url: first_non_empty(item, &["/picUrl", "/img1v1Url", "/avatarUrl"]),
            duration_ms: None,
            fee: None,
        });
    }

    out
}

fn parse_playlist_items(items: &[Value]) -> Vec<SearchItem> {
    let mut out = Vec::new();

    for item in items {
        let Some(name) = item.get("name").and_then(|value| value.as_str()) else {
            continue;
        };

        let creator = item
            .pointer("/creator/nickname")
            .and_then(|value| value.as_str())
            .unwrap_or("Unknown User");
        let count = item
            .get("trackCount")
            .and_then(|value| value.as_i64())
            .unwrap_or_default();

        out.push(SearchItem {
            left_label: format!("{} - {}", name, creator),
            right_label: format!("{} 首", count),
            type_tag: Some("@list".to_string()),
            song_id: None,
            album_id: None,
            playlist_id: parse_value_as_string(item.get("id")),
            artist_id: None,
            title: None,
            artist: None,
            album: None,
            cover_url: first_non_empty(item, &["/coverImgUrl", "/picUrl"]),
            duration_ms: None,
            fee: None,
        });
    }

    out
}

pub(crate) fn parse_artists(track: &Value) -> Option<String> {
    let artists = track
        .get("ar")
        .and_then(|value| value.as_array())
        .or_else(|| track.get("artists").and_then(|value| value.as_array()))?;

    let names: Vec<String> = artists
        .iter()
        .filter_map(|item| item.get("name").and_then(|value| value.as_str()))
        .map(|name| name.to_string())
        .collect();

    if names.is_empty() {
        None
    } else {
        Some(names.join(" / "))
    }
}

pub(crate) fn format_duration(duration_ms: i64) -> String {
    let total = (duration_ms.max(0) / 1000) as u64;
    let mm = total / 60;
    let ss = total % 60;
    format!("{:02}:{:02}", mm, ss)
}

pub(crate) fn parse_value_as_string(value: Option<&Value>) -> Option<String> {
    let value = value?;
    if let Some(text) = value.as_str() {
        if !text.trim().is_empty() {
            return Some(text.to_string());
        }
    }
    if let Some(number) = value.as_i64() {
        return Some(number.to_string());
    }
    None
}

pub(crate) fn first_non_empty(value: &Value, pointers: &[&str]) -> Option<String> {
    for pointer in pointers {
        if let Some(text) = value.pointer(pointer).and_then(|item| item.as_str()) {
            let text = text.trim();
            if !text.is_empty() {
                return Some(text.to_string());
            }
        }
    }
    None
}

fn response_indicates_vip(response: &ApiResponse) -> bool {
    let code = response
        .body
        .get("code")
        .and_then(|value| value.as_i64())
        .unwrap_or(response.status);
    if code != 200 {
        return false;
    }

    let root = response.body.get("data").unwrap_or(&response.body);
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;

    for pointer in [
        "/redVipLevel",
        "/redplusLevel",
        "/musicPackage/vipCode",
        "/associator/vipCode",
        "/musicVipLevel",
    ] {
        if root
            .pointer(pointer)
            .and_then(|value| value.as_i64())
            .unwrap_or(0)
            > 0
        {
            return true;
        }
    }

    for pointer in [
        "/vipStatus",
        "/musicPackage/isSign",
        "/associator/isSign",
        "/isVip",
    ] {
        if root
            .pointer(pointer)
            .and_then(|value| value.as_bool())
            .unwrap_or(false)
        {
            return true;
        }
    }

    let music_expire = root
        .pointer("/musicPackage/expireTime")
        .and_then(|value| value.as_i64())
        .unwrap_or(0);
    if music_expire > now_ms {
        return true;
    }

    let associator_expire = root
        .pointer("/associator/expireTime")
        .and_then(|value| value.as_i64())
        .unwrap_or(0);
    if associator_expire > now_ms {
        return true;
    }

    false
}

fn cycle_bar_number(current: BarNumber, delta: i32) -> BarNumber {
    let options = [
        BarNumber::Auto,
        BarNumber::N16,
        BarNumber::N32,
        BarNumber::N48,
        BarNumber::N64,
        BarNumber::N80,
        BarNumber::N96,
    ];
    let current_idx = options
        .iter()
        .position(|item| *item == current)
        .unwrap_or(0) as i32;
    let next = (current_idx + delta).rem_euclid(options.len() as i32) as usize;
    options[next]
}

fn bar_number_to_count(n: BarNumber) -> usize {
    match n {
        BarNumber::Auto => 20,
        BarNumber::N16 => 16,
        BarNumber::N32 => 32,
        BarNumber::N48 => 48,
        BarNumber::N64 => 64,
        BarNumber::N80 => 80,
        BarNumber::N96 => 96,
    }
}

fn keybind_matches(binding: &str, key: KeyEvent) -> bool {
    let Some(expected) = normalize_keybind_text(binding) else {
        return false;
    };
    let Some(actual) = key_event_to_keybind_text(key) else {
        return false;
    };
    expected.eq_ignore_ascii_case(actual.as_str())
}

fn is_reserved_reset_combo(key: KeyEvent) -> bool {
    key_event_to_keybind_text(key)
        .map(|value| value.eq_ignore_ascii_case(RESERVED_RESET_KEYBIND))
        .unwrap_or(false)
}

fn key_event_to_keybind_text(key: KeyEvent) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();

    if key.modifiers.contains(KeyModifiers::CONTROL) {
        parts.push("Ctrl");
    }
    if key.modifiers.contains(KeyModifiers::ALT) {
        parts.push("Alt");
    }

    let include_shift = key.modifiers.contains(KeyModifiers::SHIFT)
        && !matches!(key.code, KeyCode::Char(ch) if ch.is_ascii_alphabetic());
    if include_shift {
        parts.push("Shift");
    }

    let key_token = key_code_to_keybind_token(key.code)?;
    let mut out = parts.join("+");
    if !out.is_empty() {
        out.push('+');
    }
    out.push_str(&key_token);
    Some(out)
}

fn normalize_keybind_text(raw: &str) -> Option<String> {
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut key_token: Option<String> = None;

    for token in raw.split('+') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }

        if token.eq_ignore_ascii_case("ctrl") || token.eq_ignore_ascii_case("control") {
            ctrl = true;
            continue;
        }
        if token.eq_ignore_ascii_case("alt") {
            alt = true;
            continue;
        }
        if token.eq_ignore_ascii_case("shift") {
            shift = true;
            continue;
        }
        if token.eq_ignore_ascii_case("backtab") {
            shift = true;
        }

        if key_token.is_some() {
            return None;
        }
        key_token = normalize_keybind_token(token);
        key_token.as_ref()?;
    }

    let key_token = key_token?;
    let mut parts: Vec<&str> = Vec::new();
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }

    let mut out = parts.join("+");
    if !out.is_empty() {
        out.push('+');
    }
    out.push_str(&key_token);
    Some(out)
}

fn normalize_keybind_token(token: &str) -> Option<String> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }

    let lower = token.to_ascii_lowercase();
    match lower.as_str() {
        "esc" | "escape" => return Some("Esc".to_string()),
        "enter" | "return" => return Some("Enter".to_string()),
        "space" | "spacebar" => return Some("Space".to_string()),
        "tab" | "backtab" => return Some("Tab".to_string()),
        "left" => return Some("Left".to_string()),
        "right" => return Some("Right".to_string()),
        "up" => return Some("Up".to_string()),
        "down" => return Some("Down".to_string()),
        "home" => return Some("Home".to_string()),
        "end" => return Some("End".to_string()),
        "pageup" | "pgup" => return Some("PageUp".to_string()),
        "pagedown" | "pgdown" | "pgdn" => return Some("PageDown".to_string()),
        "insert" | "ins" => return Some("Insert".to_string()),
        "delete" | "del" => return Some("Delete".to_string()),
        "backspace" | "bs" => return Some("Backspace".to_string()),
        "plus" => return Some("Plus".to_string()),
        _ => {}
    }

    if let Some(rest) = lower.strip_prefix('f') {
        if let Ok(num) = rest.parse::<u8>() {
            if num > 0 {
                return Some(format!("F{}", num));
            }
        }
    }

    let mut chars = token.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }

    if ch == ' ' {
        return Some("Space".to_string());
    }
    if ch == '+' {
        return Some("Plus".to_string());
    }
    if ch.is_control() {
        return None;
    }
    if ch.is_ascii_alphabetic() {
        return Some(ch.to_ascii_uppercase().to_string());
    }
    Some(ch.to_string())
}

fn key_code_to_keybind_token(code: KeyCode) -> Option<String> {
    match code {
        KeyCode::Backspace => Some("Backspace".to_string()),
        KeyCode::Enter => Some("Enter".to_string()),
        KeyCode::Left => Some("Left".to_string()),
        KeyCode::Right => Some("Right".to_string()),
        KeyCode::Up => Some("Up".to_string()),
        KeyCode::Down => Some("Down".to_string()),
        KeyCode::Home => Some("Home".to_string()),
        KeyCode::End => Some("End".to_string()),
        KeyCode::PageUp => Some("PageUp".to_string()),
        KeyCode::PageDown => Some("PageDown".to_string()),
        KeyCode::Tab => Some("Tab".to_string()),
        KeyCode::BackTab => Some("Tab".to_string()),
        KeyCode::Delete => Some("Delete".to_string()),
        KeyCode::Insert => Some("Insert".to_string()),
        KeyCode::F(n) if n > 0 => Some(format!("F{}", n)),
        KeyCode::Char(' ') => Some("Space".to_string()),
        KeyCode::Char('+') => Some("Plus".to_string()),
        KeyCode::Char(ch) => {
            if ch.is_control() {
                return None;
            }
            if ch.is_ascii_alphabetic() {
                return Some(ch.to_ascii_uppercase().to_string());
            }
            Some(ch.to_string())
        }
        KeyCode::Esc => Some("Esc".to_string()),
        _ => None,
    }
}

fn placeholder_cover_ascii(width: u16, height: u16, ch: char) -> String {
    if width == 0 || height == 0 {
        return String::new();
    }

    let row = ch.to_string().repeat(width as usize);
    let mut out = String::new();
    for _ in 0..height {
        out.push_str(&row);
        out.push('\n');
    }
    out
}
