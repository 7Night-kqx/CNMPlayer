use crate::app::PlaybackTrack;
use crate::app::state::LyricLine;
use anyhow::Result;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::{Accessor, ItemKey};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

const CACHE_VERSION: u32 = 4;
const CACHE_FILE: &str = "library-v1.json";

static SUPPORTED_EXTENSIONS: &[&str] = &["mp3", "flac", "ogg", "wav", "m4a", "aac", "opus", "wma"];

const MAX_COVER_BYTES: u64 = 8 * 1024 * 1024;

pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| SUPPORTED_EXTENSIONS.contains(&e.to_lowercase().as_str()))
        .unwrap_or(false)
}

pub(crate) fn get_mtime(path: &Path) -> Option<u64> {
    let meta = fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    modified.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

fn get_added(path: &Path) -> u64 {
    let meta = fs::metadata(path).ok();
    let t = meta
        .as_ref()
        .and_then(|m| m.created().ok())
        .or_else(|| meta.as_ref().and_then(|m| m.modified().ok()));
    t.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CacheEntry {
    path: String,
    mtime: u64,
    title: String,
    artist: String,
    album: String,
    duration_millis: u64,
    #[serde(default)]
    bitrate_kbps: Option<u32>,
    #[serde(default)]
    sample_rate: Option<u32>,
    #[serde(default)]
    bit_depth: Option<u32>,
    #[serde(default)]
    musicbrainz_track_id: Option<String>,
}

fn cache_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    let dir = PathBuf::from(home).join(".cache/cnmplayer");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn cache_path() -> PathBuf {
    cache_dir().join(CACHE_FILE)
}

fn load_cache() -> Option<HashMap<String, CacheEntry>> {
    let path = cache_path();
    if !path.exists() {
        return None;
    }
    let content = fs::read_to_string(path).ok()?;
    #[derive(Serialize, Deserialize)]
    struct CacheFile {
        version: u32,
        entries: Vec<CacheEntry>,
    }
    let file: CacheFile = serde_json::from_str(&content).ok()?;
    if file.version != CACHE_VERSION {
        return None;
    }
    Some(file.entries.into_iter().map(|e| (e.path.clone(), e)).collect())
}

pub(crate) fn save_cache(entries: &[CacheEntry]) -> Result<()> {
    #[derive(Serialize, Deserialize)]
    struct CacheFile {
        version: u32,
        entries: Vec<CacheEntry>,
    }
    let file = CacheFile {
        version: CACHE_VERSION,
        entries: entries.to_vec(),
    };
    let json = serde_json::to_string(&file)?;
    fs::write(cache_path(), &json)?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct LocalTrack {
    pub song_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: i64,
    pub file_path: PathBuf,
    pub lrc_path: Option<PathBuf>,
    pub mtime: u64,
    pub added: u64,
    pub bitrate_kbps: Option<u32>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u32>,
    /// MUSICBRAINZ_TRACKID 原始值（优先用作 song_id）。
    pub musicbrainz_track_id: Option<String>,
}

pub(crate) fn read_lightweight_metadata(path: &Path) -> Option<(String, String, String, i64, Option<u32>, Option<u32>, Option<u32>, Option<String>)> {
    let tagged = lofty::read_from_path(path).ok()?;
    let properties = tagged.properties();
    let duration_ms = properties.duration().as_millis() as i64;
    let bitrate_kbps = properties.overall_bitrate();
    let sample_rate = properties.sample_rate();
    let bit_depth = properties.bit_depth().map(|b| b as u32);
    let musicbrainz_track_id = tagged
        .primary_tag()
        .and_then(|t| t.get_string(ItemKey::MusicBrainzRecordingId))
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .map(str::to_string)
        .or_else(|| {
            tagged
                .primary_tag()
                .and_then(|t| crate::data::metadata::netease_id_from_163_tag(t))
        });

    let (title, artist, album) = if let Some(tag) = tagged.primary_tag() {
        (
            tag.title().map(|s| s.to_string()).unwrap_or_else(|| {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Unknown")
                    .to_string()
            }),
            tag.artist()
                .map(|s| s.to_string())
                .unwrap_or_else(|| "Unknown Artist".to_string()),
            tag.album()
                .map(|s| s.to_string())
                .unwrap_or_else(|| "Unknown Album".to_string()),
        )
    } else {
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Unknown");
        (name.to_string(), "Unknown Artist".to_string(), "Unknown Album".to_string())
    };

    Some((title, artist, album, duration_ms, bitrate_kbps, sample_rate, bit_depth, musicbrainz_track_id))
}

fn resolve_song_id(path: &Path, musicbrainz_id: Option<&str>) -> String {
    if let Some(id) = musicbrainz_id {
        return id.to_string();
    }
    let path_str = path.to_string_lossy().to_string();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path_str.hash(&mut hasher);
    let hash = hasher.finish();
    format!("local_{:016x}", hash)
}

pub(crate) fn find_lrc_path(path: &Path) -> Option<PathBuf> {
    let lrc = path.with_extension("lrc");
    if lrc.exists() {
        return Some(lrc);
    }
    if let (Some(folder), Some(stem)) = (
        path.parent(),
        path.file_stem().and_then(|s| s.to_str()),
    ) {
        let lrc_in_sub = folder.join("lrc").join(format!("{stem}.lrc"));
        if lrc_in_sub.exists() {
            return Some(lrc_in_sub);
        }
    }
    None
}

fn read_local_track(path: &Path, mtime: u64, added: u64) -> Option<LocalTrack> {
    let (title, artist, album, duration_ms, bitrate_kbps, sample_rate, bit_depth, musicbrainz_track_id) = read_lightweight_metadata(path)?;
    let song_id = resolve_song_id(path, musicbrainz_track_id.as_deref());
    let lrc_path = find_lrc_path(path);

    Some(LocalTrack {
        song_id,
        title,
        artist,
        album,
        duration_ms,
        file_path: path.to_path_buf(),
        lrc_path,
        mtime,
        added,
        bitrate_kbps,
        sample_rate,
        bit_depth,
        musicbrainz_track_id,
    })
}

pub fn read_cover_at_path(path: &Path) -> Option<Vec<u8>> {
    let tagged = lofty::read_from_path(path).ok()?;
    cover_from_tagged(&tagged)
}

pub fn read_cover_for_track(track: &LocalTrack) -> Option<Vec<u8>> {
    read_cover_at_path(&track.file_path)
}

/// 返回磁盘缓存里全部本地音频路径，按修改时间降序（新的在前）。
/// 缓存始终是全部目录的并集，不受 LocalLibrary 页当前视图影响。
pub fn cached_files_by_mtime() -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = load_cache()
        .unwrap_or_default()
        .into_values()
        .map(|e| std::path::PathBuf::from(e.path))
        .collect();
    v.sort_by_key(|p| get_mtime(p).unwrap_or(0));
    v.reverse();
    v
}

/// 在 dir（None=全部目录）里找“最新修改且带内嵌封面”的音频文件，返回其路径与封面字节。
/// 与本地列表头封面共用，保证主页本地块与本地列表封面一致。
pub fn cached_newest_cover(dir: Option<&str>) -> Option<(std::path::PathBuf, Vec<u8>)> {
    for path in cached_files_by_mtime() {
        if let Some(dir) = dir {
            if !path.starts_with(dir) {
                continue;
            }
        }
        if let Some(bytes) = read_cover_at_path(&path) {
            return Some((path, bytes));
        }
    }
    None
}

fn cover_from_tagged(tagged: &lofty::file::TaggedFile) -> Option<Vec<u8>> {
    if let Some(t) = tagged.primary_tag() {
        if let Some(bytes) = cover_bytes_from_tag(t) {
            return Some(bytes);
        }
    }
    for t in tagged.tags() {
        if let Some(bytes) = cover_bytes_from_tag(t) {
            return Some(bytes);
        }
    }
    None
}

fn cover_bytes_from_tag(tag: &lofty::tag::Tag) -> Option<Vec<u8>> {
    let pic = tag.pictures().first()?;
    let bytes = pic.data();
    if bytes.is_empty() || bytes.len() as u64 > MAX_COVER_BYTES {
        return None;
    }
    Some(bytes.to_vec())
}

pub fn read_lyrics_at_path(path: &Path, lrc_path: Option<&Path>) -> Option<Vec<LyricLine>> {
    if let Ok(meta) = crate::data::metadata::read_metadata(path) {
        if let Some(lyrics) = meta.lyrics {
            return Some(lyrics);
        }
    }
    if let Some(lrc) = lrc_path {
        if let Ok(content) = fs::read_to_string(lrc) {
            if let Some(lines) = crate::data::metadata::parse_lrc(&content)
                .or_else(|| crate::data::metadata::parse_plain_lyrics(&content))
            {
                return Some(lines);
            }
        }
    }
    None
}

pub fn read_lyrics_for_track(track: &LocalTrack) -> Option<Vec<LyricLine>> {
    read_lyrics_at_path(&track.file_path, track.lrc_path.as_deref())
}

pub fn build_playback_track(track: &LocalTrack) -> PlaybackTrack {
    let cover = read_cover_for_track(track).map(Arc::new);
    let lyrics = read_lyrics_for_track(track);
    let file_name = track
        .file_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string());
    let file_size = std::fs::metadata(&track.file_path)
        .ok()
        .map(|m| m.len());
    PlaybackTrack {
        song_id: track.song_id.clone(),
        title: track.title.clone(),
        artist: track.artist.clone(),
        album: track.album.clone(),
        duration_ms: track.duration_ms,
        cover_url: None,
        cover,
        lyrics,
        is_local: true,
        file_path: Some(track.file_path.clone()),
        lrc_path: track.lrc_path.clone(),
        file_name,
        file_size,
        bitrate_kbps: track.bitrate_kbps,
        sample_rate: track.sample_rate,
        bit_depth: track.bit_depth,
    }
}

#[derive(Debug, Default)]
pub struct ScanStats {
    pub total: usize,
    pub cached: usize,
    pub new: usize,
}

#[derive(Debug, Default)]
pub struct LocalLibrary {
    pub tracks: Vec<LocalTrack>,
}

impl LocalLibrary {
    pub fn new() -> Self {
        Self { tracks: Vec::new() }
    }

    pub fn scan_directory(&mut self, dir: &Path) -> Result<ScanStats> {
        let items: Vec<_> = WalkDir::new(dir)
            .follow_links(true)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_file() && is_supported(e.path()))
            .map(|e| {
                let path = e.path().to_path_buf();
                let mtime = get_mtime(&path).unwrap_or(0);
                let added = get_added(&path);
                (path, mtime, added)
            })
            .collect();

        let cache_map = load_cache().unwrap_or_default();
        let start_id = self.tracks.len();
        let cached_count = items
            .iter()
            .filter(|(path, mtime, _added)| {
                let path_str = path.to_string_lossy();
                cache_map
                    .get(path_str.as_ref())
                    .map_or(false, |e| e.mtime == *mtime)
            })
            .count();

        let new_tracks: Vec<Option<LocalTrack>> = items
            .par_iter()
            .map(|(path, mtime, added)| {
                let path_str = path.to_string_lossy();
                if let Some(entry) = cache_map.get(path_str.as_ref()) {
                    if entry.mtime == *mtime {
                        // Cache hit — reconstruct from cache without re-reading file
                        let song_id = resolve_song_id(path, entry.musicbrainz_track_id.as_deref());
                        let lrc_path = find_lrc_path(path);
                        return Some(LocalTrack {
                            song_id,
                            title: entry.title.clone(),
                            artist: entry.artist.clone(),
                            album: entry.album.clone(),
                            duration_ms: entry.duration_millis as i64,
                            file_path: path.to_path_buf(),
                            lrc_path,
                            mtime: *mtime,
                            added: *added,
                            bitrate_kbps: entry.bitrate_kbps,
                            sample_rate: entry.sample_rate,
                            bit_depth: entry.bit_depth,
                            musicbrainz_track_id: entry.musicbrainz_track_id.clone(),
                        });
                    }
                }
                read_local_track(path, *mtime, *added)
            })
            .collect();

        for track in new_tracks.into_iter().flatten() {
            self.tracks.push(track);
        }

        // Save all entries we know about (merge new with existing cache)
        let mut all_entries: HashMap<String, CacheEntry> = cache_map;
        for t in &self.tracks[start_id..] {
            let mtime = get_mtime(&t.file_path).unwrap_or(0);
            let path_str = t.file_path.to_string_lossy().to_string();
            all_entries.insert(
                path_str.clone(),
                CacheEntry {
                    path: path_str,
                    mtime,
                    title: t.title.clone(),
                    artist: t.artist.clone(),
                    album: t.album.clone(),
                    duration_millis: t.duration_ms.max(0) as u64,
                    bitrate_kbps: t.bitrate_kbps,
                    sample_rate: t.sample_rate,
                    bit_depth: t.bit_depth,
                    musicbrainz_track_id: t.musicbrainz_track_id.clone(),
                },
            );
        }
        let entries: Vec<CacheEntry> = all_entries.into_values().collect();
        if !entries.is_empty() {
            let _ = save_cache(&entries);
        }

        let total = self.tracks.len() - start_id;
        Ok(ScanStats {
            total,
            cached: cached_count,
            new: total.saturating_sub(cached_count),
        })
    }

    pub fn get(&self, index: usize) -> Option<&LocalTrack> {
        self.tracks.get(index)
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    /// 仅从缓存文件加载 tracks（无 WalkDir / stat），用于冷启动快速显示
    pub fn load_from_cache(&mut self) {
        let Some(cache_map) = load_cache() else {
            return;
        };
        for entry in cache_map.values() {
            let path = PathBuf::from(&entry.path);
            let song_id = resolve_song_id(&path, entry.musicbrainz_track_id.as_deref());
            self.tracks.push(LocalTrack {
                song_id,
                title: entry.title.clone(),
                artist: entry.artist.clone(),
                album: entry.album.clone(),
                duration_ms: entry.duration_millis as i64,
                file_path: path,
                lrc_path: None, // 冷启动跳过 stat()，后台扫描补全
                mtime: entry.mtime,
                added: 0,
                bitrate_kbps: entry.bitrate_kbps,
                sample_rate: entry.sample_rate,
                bit_depth: entry.bit_depth,
                musicbrainz_track_id: entry.musicbrainz_track_id.clone(),
            });
        }
    }

    /// 后台扫描目录，返回新 tracks（不修改 self）
    pub fn scan_directory_background(dir: &Path) -> (Vec<LocalTrack>, HashMap<String, CacheEntry>) {
        let items: Vec<_> = WalkDir::new(dir)
            .follow_links(true)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_file() && is_supported(e.path()))
            .map(|e| {
                let path = e.path().to_path_buf();
                let mtime = get_mtime(&path).unwrap_or(0);
                let added = get_added(&path);
                (path, mtime, added)
            })
            .collect();

        let cache_map = load_cache().unwrap_or_default();

        let new_tracks: Vec<Option<LocalTrack>> = items
            .par_iter()
            .map(|(path, mtime, added)| {
                let path_str = path.to_string_lossy();
                if let Some(entry) = cache_map.get(path_str.as_ref()) {
                    if entry.mtime == *mtime {
                        let song_id = resolve_song_id(path, entry.musicbrainz_track_id.as_deref());
                        let lrc_path = find_lrc_path(path);
                        return Some(LocalTrack {
                            song_id,
                            title: entry.title.clone(),
                            artist: entry.artist.clone(),
                            album: entry.album.clone(),
                            duration_ms: entry.duration_millis as i64,
                            file_path: path.to_path_buf(),
                            lrc_path,
                            mtime: *mtime,
                            added: *added,
                            bitrate_kbps: entry.bitrate_kbps,
                            sample_rate: entry.sample_rate,
                            bit_depth: entry.bit_depth,
                            musicbrainz_track_id: entry.musicbrainz_track_id.clone(),
                        });
                    }
                }
                read_local_track(path, *mtime, *added)
            })
            .collect();

        let tracks: Vec<LocalTrack> = new_tracks.into_iter().flatten().collect();

        // 构建更新后的缓存
        let mut all_entries: HashMap<String, CacheEntry> = cache_map;
        for t in &tracks {
            let mtime = get_mtime(&t.file_path).unwrap_or(0);
            let path_str = t.file_path.to_string_lossy().to_string();
            all_entries.insert(
                path_str.clone(),
                CacheEntry {
                    path: path_str,
                    mtime,
                    title: t.title.clone(),
                    artist: t.artist.clone(),
                    album: t.album.clone(),
                    duration_millis: t.duration_ms.max(0) as u64,
                    bitrate_kbps: t.bitrate_kbps,
                    sample_rate: t.sample_rate,
                    bit_depth: t.bit_depth,
                    musicbrainz_track_id: t.musicbrainz_track_id.clone(),
                },
            );
        }

        (tracks, all_entries)
    }

    pub fn clear(&mut self) {
        self.tracks.clear();
    }

    pub fn remove_cache_entry(&self, path: &Path) {
        let path_str = path.to_string_lossy().to_string();
        if let Some(mut entries) = load_cache() {
            entries.remove(&path_str);
            let remaining: Vec<CacheEntry> = entries.into_values().collect();
            let _ = save_cache(&remaining);
        }
    }

    pub fn rename_cache_entry(&self, old_path: &Path, new_path: &Path) {
        let old_str = old_path.to_string_lossy().to_string();
        let new_str = new_path.to_string_lossy().to_string();
        if old_str == new_str {
            return;
        }
        let Some(mut entries) = load_cache() else {
            return;
        };
        let Some(mut entry) = entries.remove(&old_str) else {
            return;
        };
        entry.path = new_str.clone();
        entry.mtime = get_mtime(new_path).unwrap_or(entry.mtime);
        entries.insert(new_str, entry);
        let all: Vec<CacheEntry> = entries.into_values().collect();
        let _ = save_cache(&all);
    }

    /// Update the cached metadata for a single path (title/artist/album/duration).
    /// Inserts a new entry when the path is not yet cached. The mtime is refreshed
    /// to the file's current value so a subsequent scan hits the cache.
    pub fn update_cache_entry(&self, path: &Path, title: &str, artist: &str, album: &str, duration_ms: i64) {
        let path_str = path.to_string_lossy().to_string();
        let Some(mut entries) = load_cache() else {
            return;
        };
        let entry = entries.entry(path_str).or_insert_with(|| CacheEntry {
            path: path.to_string_lossy().to_string(),
            mtime: 0,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            duration_millis: 0,
            bitrate_kbps: None,
            sample_rate: None,
            bit_depth: None,
            musicbrainz_track_id: None,
        });
        entry.title = title.to_string();
        entry.artist = artist.to_string();
        entry.album = album.to_string();
        entry.duration_millis = duration_ms.max(0) as u64;
        entry.mtime = get_mtime(path).unwrap_or(entry.mtime);
        let all: Vec<CacheEntry> = entries.into_values().collect();
        let _ = save_cache(&all);
    }
}


