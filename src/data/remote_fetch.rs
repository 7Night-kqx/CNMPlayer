use crate::app::state::LyricLine;
use crate::data::metadata::{merge_lyric_subtitles, parse_lrc, parse_plain_lyrics};
#[cfg(not(target_os = "windows"))]
use chromaprint::Chromaprint;
use image::GenericImageView;
use serde::Deserialize;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

const LAST_ATTEMPT_MAX: usize = 2048;
const LAST_ATTEMPT_PRUNE_TO: usize = 1536;
const MAX_REMOTE_COVER_BYTES: usize = 5 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchSource {
    Auto,
    Netease,
    QQ,
    KuGou,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TrackKey {
    pub path: Option<PathBuf>,
    pub title: String,
    pub artist: String,
    pub album: String,
}

#[derive(Debug, Clone)]
pub struct FetchOptions {
    pub enable_fetch: bool,
    pub download: bool,
    pub enable_fingerprint: bool,
    pub acoustid_api_key: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LyricSet {
    pub lyric: String,
    pub trans: Option<String>,
    pub roma: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RemoteFetchRequest {
    pub key: TrackKey,
    pub path: Option<PathBuf>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: u64,
    pub has_lyrics: bool,
    pub has_cover: bool,
    pub options: FetchOptions,
    pub online_id: Option<String>,
    pub preferred_source: FetchSource,
    pub skip_throttle: bool,
    pub lyrics_override: bool,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct RemoteFetchResult {
    pub key: TrackKey,
    pub path: Option<PathBuf>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub date: Option<i32>,
    pub track_number: Option<i32>,
    pub lyrics: Option<Vec<LyricLine>>,
    pub cover: Option<Vec<u8>>,
    pub cover_hash: Option<u64>,
    pub cover_folder: Option<PathBuf>,
    pub overwrite: bool,
    pub lyrics_override: bool,
}


pub fn start_remote_fetch_worker() -> (Sender<RemoteFetchRequest>, Receiver<RemoteFetchResult>) {
    let (tx, rx) = mpsc::channel::<RemoteFetchRequest>();
    let (res_tx, res_rx) = mpsc::channel::<RemoteFetchResult>();

    std::thread::spawn(move || worker_loop(rx, res_tx));
    (tx, res_rx)
}

fn worker_loop(rx: Receiver<RemoteFetchRequest>, res_tx: Sender<RemoteFetchResult>) {
    let debounce = Duration::from_millis(700);
    let throttle = Duration::from_secs(120);
    let mut pending: Option<RemoteFetchRequest> = None;
    let mut last_attempt: HashMap<TrackKey, Instant> = HashMap::new();

    loop {
        let mut req = match pending.take() {
            Some(r) => r,
            None => match rx.recv() {
                Ok(r) => r,
                Err(_) => break,
            },
        };

        loop {
            match rx.recv_timeout(debounce) {
                Ok(r) => {
                    req = r;
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }

        let now = Instant::now();
        if !req.skip_throttle && !req.lyrics_override {
            if let Some(last) = last_attempt.get(&req.key) {
                if now.duration_since(*last) < throttle {
                    continue;
                }
            }
        }
        let skip_throttle = req.skip_throttle;
        last_attempt.insert(req.key.clone(), now);
        prune_last_attempt_map(&mut last_attempt);

        if let Some(mut res) = process_request(req) {
            if skip_throttle {
                res.overwrite = true;
            }
            let _ = res_tx.send(res);
        }
    }
}

fn prune_last_attempt_map(last_attempt: &mut HashMap<TrackKey, Instant>) {
    if last_attempt.len() <= LAST_ATTEMPT_MAX {
        return;
    }

    let remove_count = last_attempt
        .len()
        .saturating_sub(LAST_ATTEMPT_PRUNE_TO.max(1));
    if remove_count == 0 {
        return;
    }

    let mut pairs: Vec<(TrackKey, Instant)> =
        last_attempt.iter().map(|(k, v)| (k.clone(), *v)).collect();
    pairs.sort_by_key(|(_, at)| *at);

    for (key, _) in pairs.into_iter().take(remove_count) {
        last_attempt.remove(&key);
    }
}

pub(crate) fn process_request(req: RemoteFetchRequest) -> Option<RemoteFetchResult> {
    if !req.options.enable_fetch {
        return None;
    }

    let mut title = req.title.clone();
    let mut artist = req.artist.clone();
    let mut album = req.album.clone();
    let mut duration_secs = req.duration_secs;
    let mut release_mbid: Option<String> = None;

    let mut out = RemoteFetchResult {
        key: req.key.clone(),
        path: req.path.clone(),
        title: None,
        artist: None,
        album: None,
        date: None,
        track_number: None,
        lyrics: None,
        cover: None,
        cover_hash: None,
        cover_folder: None,
        overwrite: false,
        lyrics_override: req.lyrics_override,
    };

    let metadata_missing = is_unknown(&artist) && is_unknown(&album);
    let need_lyrics = req.skip_throttle || req.lyrics_override || !req.has_lyrics;
    let need_cover = req.skip_throttle || !req.has_cover;

    let mut kugou_hash: Option<String> = None;
    let mut source_matched = false;

    match req.preferred_source {
        FetchSource::Auto => {
            // AcoustID 指纹(Chromaprint C 库)仅非 Windows 平台可用。
            #[cfg(not(target_os = "windows"))]
            if metadata_missing && req.options.enable_fingerprint && (need_lyrics || need_cover) {
                if let (Some(path), Some(key)) =
                    (req.path.as_deref(), req.options.acoustid_api_key.as_deref())
                {
                    if let Some((fp, fp_dur)) = chromaprint_fingerprint(path) {
                        if duration_secs == 0 {
                            duration_secs = fp_dur as u64;
                        }
                        if let Some(ac) = acoustid_lookup(key, &fp, fp_dur as u32) {
                            if let Some(t) = ac.title {
                                if is_unknown(&title) {
                                    title = t.clone();
                                }
                                out.title = Some(t);
                            }
                            if let Some(a) = ac.artist {
                                if is_unknown(&artist) {
                                    artist = a.clone();
                                }
                                out.artist = Some(a);
                            }
                            if let Some(al) = ac.album {
                                if is_unknown(&album) {
                                    album = al.clone();
                                }
                                out.album = Some(al);
                            }
                            if out.date.is_none() {
                                out.date = ac.date;
                            }
                            if out.track_number.is_none() {
                                out.track_number = ac.track_number;
                            }
                            if let Some(mbid) = ac.release_mbid {
                                release_mbid = Some(mbid);
                            }
                        }
                    }
                }
            }

            let netease_id: Option<String> = if duration_secs > 0 && !is_unknown(&title) && !is_unknown(&artist) {
                req.online_id.clone().or_else(|| {
                    let (id, ne_title, ne_artist, ne_album, ne_date, ne_track) = netease_search(&title, &artist)?;
                    source_matched = true;
                    if let Some(t) = ne_title {
                        if out.title.as_deref().map_or(true, |v| is_unknown(v)) {
                            out.title = Some(t);
                        }
                    }
                    if let Some(a) = ne_artist {
                        if out.artist.as_deref().map_or(true, |v| is_unknown(v)) {
                            out.artist = Some(a);
                        }
                    }
                    if let Some(al) = ne_album {
                        if out.album.as_deref().map_or(true, |a| is_unknown(a)) {
                            out.album = Some(al);
                        }
                    }
                    if out.date.is_none() {
                        out.date = ne_date;
                    }
                    if out.track_number.is_none() {
                        out.track_number = ne_track;
                    }
                    Some(id)
                })
            } else {
                req.online_id.clone()
            };

            // online_id 已存在（精确/在线匹配）时上面不会走 netease_search，日期需从详情补充。
            if out.date.is_none() {
                if let Some(id) = netease_id.as_ref() {
                    if let Some(detail) = netease_song_detail(id) {
                        out.date = song_detail_year(&detail);
                    }
                }
            }

            if need_lyrics {
                let mut lyric_set = netease_id.as_deref().and_then(netease_fetch);
                if lyric_set.as_ref().map(|s| s.lyric.trim().is_empty()).unwrap_or(true) {
                    if duration_secs > 0 && !is_unknown(&title) && !is_unknown(&artist) {
                        if let Some(lrc) = lrclib_fetch(&title, &artist, &album, duration_secs) {
                            lyric_set = Some(LyricSet {
                                lyric: lrc,
                                trans: None,
                                roma: None,
                            });
                        }
                    }
                }

                if let Some(ls) = lyric_set {
                    if let Some(lines) = parse_lrc(&ls.lyric).or_else(|| parse_plain_lyrics(&ls.lyric)) {
                        out.lyrics = Some(merge_lyric_subtitles(lines, ls.trans.as_deref(), ls.roma.as_deref()));
                    }
                    if req.options.download {
                        if let Some(path) = req.path.as_deref() {
                            let _ = save_lrc(path, &ls.lyric);
                        }
                    }
                }
            }

            if need_cover {
                if let Some(id) = netease_id.as_ref() {
                    if let Some((bytes, content_type)) = netease_cover_fetch(id) {
                        let cover_hash = hash_bytes(&bytes);
                        if let Some(path) = req.path.as_deref() {
                            if let Some(folder) = path.parent() {
                                out.cover_folder = Some(folder.to_path_buf());
                            }
                        }
                        if req.options.download {
                            if let Some(path) = req.path.as_deref() {
                                let _ = save_cover(path, &bytes, Some(&content_type));
                            }
                        }
                        out.cover_hash = Some(cover_hash);
                        out.cover = Some(bytes);
                    }
                }

                if out.cover.is_none() {
                    if let Some((mbid, mb_date)) = release_mbid
                        .clone()
                        .map(|id| (id, None))
                        .or_else(|| musicbrainz_release_id(&title, &artist, &album))
                    {
                        if out.date.is_none() {
                            out.date = mb_date;
                        }
                        if let Some((bytes, content_type)) = cover_art_archive_fetch(&mbid) {
                            let cover_hash = hash_bytes(&bytes);
                            if let Some(path) = req.path.as_deref() {
                                if let Some(folder) = path.parent() {
                                    out.cover_folder = Some(folder.to_path_buf());
                                }
                            }

                            if req.options.download {
                                if let Some(path) = req.path.as_deref() {
                                    let _ = save_cover(path, &bytes, content_type.as_deref());
                                }
                            }

                            out.cover_hash = Some(cover_hash);
                            out.cover = Some(bytes);
                        }
                    }
                }
            }
        }

        FetchSource::Netease => {
            eprintln!("[DEBUG] FetchSource=Netease title={:?} artist={:?} need_lyrics={} need_cover={}", title, artist, need_lyrics, need_cover);
            if duration_secs > 0 && !is_unknown(&title) && !is_unknown(&artist) {
                if let Some(id) = req.online_id.clone().or_else(|| {
                    let (id, _, _, ne_album, ne_date, ne_track) = netease_search(&title, &artist)?;
                    if let Some(al) = ne_album {
                        if out.album.as_deref().map_or(true, |a| is_unknown(a)) {
                            out.album = Some(al);
                        }
                    }
                    if out.date.is_none() { out.date = ne_date; }
                    if out.track_number.is_none() { out.track_number = ne_track; }
                    Some(id)
                }) {
                    source_matched = true;
                    if let Some(detail) = netease_song_detail(&id) {
                        if let Some(n) = detail.get("name").and_then(|v| v.as_str()) {
                            out.title = Some(n.to_string());
                        }
                        if let Some(artists) = detail.get("artists").and_then(|v| v.as_array()) {
                            let names: Vec<&str> = artists
                                .iter()
                                .filter_map(|a| a.get("name").and_then(|v| v.as_str()))
                                .collect();
                            if !names.is_empty() {
                                out.artist = Some(names.join("/"));
                            }
                        }
                        if let Some(al) = detail
                            .get("album")
                            .and_then(|a| a.get("name"))
                            .and_then(|v| v.as_str())
                        {
                            out.album = Some(al.to_string());
                        }
                        if out.date.is_none() {
                            out.date = song_detail_year(&detail);
                        }
                        eprintln!(
                            "[DEBUG] netease_song_detail date: {:?} (detail={:?})",
                            out.date,
                            detail.get("publishTime").and_then(|v| v.as_i64())
                        );
                    } else {
                        eprintln!("[DEBUG] netease_song_detail returned None for id={:?}", id);
                    }
                    if out.date.is_none() {
                        // 详情未拿到日期时回退 netease_search（与 Auto 同源，可靠性有保证）。
                        if let Some((_, _, _, _, ne_date, _)) = netease_search(&title, &artist) {
                            out.date = ne_date;
                            eprintln!("[DEBUG] netease fallback search date: {:?}", ne_date);
                        }
                    }
                    if need_lyrics {
                        if let Some(ls) = netease_fetch(&id) {
                            if let Some(lines) = parse_lrc(&ls.lyric).or_else(|| parse_plain_lyrics(&ls.lyric)) {
                                out.lyrics = Some(merge_lyric_subtitles(lines, ls.trans.as_deref(), ls.roma.as_deref()));
                            }
                            if req.options.download {
                                if let Some(path) = req.path.as_deref() {
                                    let _ = save_lrc(path, &ls.lyric);
                                }
                            }
                        }
                    }

                    if need_cover {
                        if let Some((bytes, content_type)) = netease_cover_fetch(&id) {
                            eprintln!("[DEBUG] Netease cover fetched: {} bytes", bytes.len());
                            let cover_hash = hash_bytes(&bytes);
                            if let Some(path) = req.path.as_deref() {
                                if let Some(folder) = path.parent() {
                                    out.cover_folder = Some(folder.to_path_buf());
                                }
                            }
                            if req.options.download {
                                if let Some(path) = req.path.as_deref() {
                                    let _ = save_cover(path, &bytes, Some(&content_type));
                                }
                            }
                            out.cover_hash = Some(cover_hash);
                            out.cover = Some(bytes);
                        } else {
                            eprintln!("[DEBUG] Netease cover fetch returned None for id={:?}", id);
                        }
                    }
                }
            }
        }

        FetchSource::QQ => {
            eprintln!("[DEBUG] FetchSource=QQ title={:?} artist={:?} need_lyrics={} need_cover={}", title, artist, need_lyrics, need_cover);
            if duration_secs > 0 && !is_unknown(&title) && !is_unknown(&artist) {
                if let Some((songmid, songid, s_title, s_artist, s_album, albummid)) = qq_search(&title, &artist) {
                    source_matched = true;
                    eprintln!("[DEBUG] QQ search songmid={:?} songid={:?} title={s_title:?} artist={s_artist:?} album={s_album:?} albummid={:?}", songmid, songid, albummid);
                    if let Some(t) = s_title {
                        if out.title.as_deref().map_or(true, |v| is_unknown(v)) {
                            out.title = Some(t);
                        }
                    }
                    if let Some(a) = s_artist {
                        if out.artist.as_deref().map_or(true, |v| is_unknown(v)) {
                            out.artist = Some(a);
                        }
                    }
                    if let Some(al) = s_album {
                        if out.album.as_deref().map_or(true, |a| is_unknown(a)) {
                            out.album = Some(al);
                        }
                    }

                    if let Some((qq_date, qq_track)) = qq_song_detail(&songmid) {
                        if out.date.is_none() {
                            out.date = qq_date;
                        }
                        if out.track_number.is_none() {
                            out.track_number = qq_track;
                        }
                    }

                    if need_lyrics {
                        if let Some(ls) = qq_lyric_fetch(songid, &songmid) {
                            if let Some(lines) = parse_lrc(&ls.lyric).or_else(|| parse_plain_lyrics(&ls.lyric)) {
                                out.lyrics = Some(merge_lyric_subtitles(lines, ls.trans.as_deref(), ls.roma.as_deref()));
                            }
                            if req.options.download {
                                if let Some(path) = req.path.as_deref() {
                                    let _ = save_lrc(path, &ls.lyric);
                                }
                            }
                        }
                    }

                    if need_cover {
                        if let Some(am) = albummid {
                            if let Some((bytes, content_type)) = qq_cover_fetch(&am) {
                                eprintln!("[DEBUG] QQ cover fetched: {} bytes", bytes.len());
                                let cover_hash = hash_bytes(&bytes);
                                if let Some(path) = req.path.as_deref() {
                                    if let Some(folder) = path.parent() {
                                        out.cover_folder = Some(folder.to_path_buf());
                                    }
                                }
                                if req.options.download {
                                    if let Some(path) = req.path.as_deref() {
                                        let _ = save_cover(path, &bytes, Some(&content_type));
                                    }
                                }
                                out.cover_hash = Some(cover_hash);
                                out.cover = Some(bytes);
                            } else {
                                eprintln!("[DEBUG] QQ cover fetch returned None for albummid={:?}", am);
                            }
                        }
                    }
                }
            }
        }

        FetchSource::KuGou => {
            eprintln!("[DEBUG] FetchSource=KuGou title={:?} artist={:?} need_lyrics={} need_cover={}", title, artist, need_lyrics, need_cover);
            if duration_secs > 0 && !is_unknown(&title) && !is_unknown(&artist) {
                kugou_hash = kugou_search(&title, &artist);
                source_matched = kugou_hash.is_some();
                eprintln!("[DEBUG] KuGou search hash={:?}", kugou_hash);
            }
            if let Some(ref hash) = kugou_hash {
                if let Some((s_title, s_artist, s_album, s_date)) = kugou_song_info(hash) {
                    if is_unknown(&title) {
                        title = s_title.clone();
                    }
                    if is_unknown(&artist) {
                        artist = s_artist.clone();
                    }
                    if let Some(ref al) = s_album {
                        if is_unknown(&album) {
                            album = al.clone();
                        }
                    }
                    if !s_title.is_empty() {
                        if out.title.as_deref().map_or(true, |v| is_unknown(v)) {
                            out.title = Some(s_title);
                        }
                    }
                    if !s_artist.is_empty() {
                        if out.artist.as_deref().map_or(true, |v| is_unknown(v)) {
                            out.artist = Some(s_artist);
                        }
                    }
                    if let Some(al) = s_album {
                        if out.album.as_deref().map_or(true, |a| is_unknown(a)) {
                            out.album = Some(al);
                        }
                    }
                    if out.date.is_none() {
                        out.date = s_date;
                    }
                }

                if need_lyrics {
                    if let Some(lrc) = kugou_lyric_fetch(hash) {
                        if let Some(lines) = parse_lrc(&lrc).or_else(|| parse_plain_lyrics(&lrc)) {
                            out.lyrics = Some(lines);
                        }
                        if req.options.download {
                            if let Some(path) = req.path.as_deref() {
                                let _ = save_lrc(path, &lrc);
                            }
                        }
                    }
                }

                if need_cover {
                    if let Some((bytes, content_type)) = kugou_cover_fetch(hash) {
                        eprintln!("[DEBUG] KuGou cover fetched: {} bytes", bytes.len());
                        let cover_hash = hash_bytes(&bytes);
                        if let Some(path) = req.path.as_deref() {
                            if let Some(folder) = path.parent() {
                                out.cover_folder = Some(folder.to_path_buf());
                            }
                        }
                        if req.options.download {
                            if let Some(path) = req.path.as_deref() {
                                let _ = save_cover(path, &bytes, Some(&content_type));
                            }
                        }
                        out.cover_hash = Some(cover_hash);
                        out.cover = Some(bytes);
                    } else {
                        eprintln!("[DEBUG] KuGou cover fetch returned None for hash={:?}", hash);
                    }
                }
            }
        }
    }

    let changed = out.title.is_some()
        || out.artist.is_some()
        || out.album.is_some()
        || out.date.is_some()
        || out.lyrics.is_some()
        || out.cover.is_some()
        || (source_matched && req.preferred_source != FetchSource::Auto);
    if changed { Some(out) } else { None }
}

fn is_unknown(s: &str) -> bool {
    let t = s.trim();
    t.is_empty()
        || t.eq_ignore_ascii_case("unknown")
        || t.eq_ignore_ascii_case("unknown album")
        || t.eq_ignore_ascii_case("unknown artist")
        || t.eq_ignore_ascii_case("unknown title")
}

fn lrclib_fetch(title: &str, artist: &str, album: &str, duration_secs: u64) -> Option<String> {
    let agent = "tmplayer/0.1.0 (https://github.com)";
    let album_param = if is_unknown(album) { "" } else { album };
    let result = http_agent()
        .get("https://lrclib.net/api/get")
        .header("User-Agent", agent)
        .query("track_name", title)
        .query("artist_name", artist)
        .query("album_name", album_param)
        .query("duration", duration_secs.to_string())
        .call();
    let resp = match result {
        Ok(r) => r,
        Err(e) => {
//             eprintln!("[DEBUG] lrclib_fetch: HTTP error for title={:?} artist={:?}: {}", title, artist, e);
            return None;
        }
    };

    if resp.status() != 200 {
//         eprintln!("[DEBUG] lrclib_fetch: status={} for title={:?} artist={:?}", resp.status(), title, artist);
        return None;
    }

    let body: LrclibResponse = resp.into_body().read_json().ok()?;
    if let Some(s) = body.synced_lyrics {
        if !s.trim().is_empty() {
            return Some(s);
        }
    }
    if let Some(p) = body.plain_lyrics {
        if !p.trim().is_empty() {
            return Some(p);
        }
    }
    None
}

#[derive(Debug, Deserialize)]
struct LrclibResponse {
    #[serde(default, rename = "syncedLyrics")]
    synced_lyrics: Option<String>,
    #[serde(default, rename = "plainLyrics")]
    plain_lyrics: Option<String>,
}

pub fn netease_fetch(online_id: &str) -> Option<LyricSet> {
    let resp = http_agent()
        .get("https://music.163.com/api/song/lyric")
        .query("id", online_id)
        .query("lv", "-1")
        .query("kv", "-1")
        .query("tv", "-1")
        .query("rv", "-1")
        .call()
        .ok()?;

    if resp.status() != 200 {
        return None;
    }

    let body: serde_json::Value = resp.into_body().read_json().ok()?;
    let lyric = body
        .get("lrc")
        .and_then(|l| l.get("lyric"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty())?;
    let trans = body
        .get("tlyric")
        .and_then(|l| l.get("lyric"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty());
    let roma = body
        .get("romalrc")
        .and_then(|l| l.get("lyric"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty());
    Some(LyricSet { lyric, trans, roma })
}

fn netease_search(
    title: &str,
    artist: &str,
) -> Option<(
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i32>,
    Option<i32>,
)> {
    let keywords = if artist.is_empty() {
        title.to_string()
    } else {
        format!("{} {}", title, artist)
    };
    let resp = http_agent()
        .get("https://music.163.com/api/search/get")
        .query("s", &keywords)
        .query("type", "1")
        .query("limit", "5")
        .query("offset", "0")
        .call()
        .ok()?;
    if resp.status() != 200 {
        return None;
    }
    let body: serde_json::Value = resp.into_body().read_json().ok()?;
    let songs = body.get("result")?.get("songs")?.as_array()?;
    let song = songs.first()?;
    let id = song.get("id")?.as_i64()?.to_string();
    let song_title = song.get("name").and_then(|n| n.as_str()).map(|s| s.to_string());
    let song_artist = song
        .get("artists")
        .and_then(|a| a.as_array())
        .map(|arr| {
            let names: Vec<&str> = arr
                .iter()
                .filter_map(|x| x.get("name").and_then(|v| v.as_str()))
                .collect();
            if names.is_empty() {
                String::new()
            } else {
                names.join("/")
            }
        })
        .filter(|s| !s.is_empty());
    let album = song.get("album")
        .and_then(|a| a.get("name"))
        .and_then(|n| n.as_str())
        .map(|n| n.to_string());
    // 优先单曲发布年份，回退专辑发布年份（搜索接口歌曲节点可能无 publishTime）。
    let date = song.get("publishTime")
        .and_then(|t| t.as_i64())
        .or_else(|| {
            song.get("album")
                .and_then(|a| a.get("publishTime"))
                .and_then(|t| t.as_i64())
        })
        .map(|ms| {
            let secs = ms / 1000;
            let days = secs / 86400;
            let mut y = 1970i64;
            let mut d = days;
            loop {
                let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
                let diy = if leap { 366 } else { 365 };
                if d < diy { break; }
                d -= diy;
                y += 1;
            }
            y as i32
        })
        .filter(|&d| d > 1900 && d < 2100);
    let track_number = song.get("no").and_then(|n| n.as_i64()).map(|n| n as i32);
//     eprintln!("[DEBUG] netease_search: id={id:?}, title={song_title:?}, artist={song_artist:?}, album={album:?}, date={date:?}, track={track_number:?}");
    Some((id, song_title, song_artist, album, date, track_number))
}

// 从歌曲详情提取发布年份（毫秒 → 年），优先单曲 publishTime，回退专辑 publishTime。
pub(crate) fn song_detail_year(detail: &serde_json::Value) -> Option<i32> {
    let ms = detail
        .get("publishTime")
        .and_then(|v| v.as_i64())
        .or_else(|| {
            detail
                .get("album")
                .and_then(|a| a.get("publishTime"))
                .and_then(|v| v.as_i64())
        })?;
    let secs = ms / 1000;
    let days = secs / 86400;
    let mut y = 1970i64;
    let mut d = days;
    loop {
        let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let diy = if leap { 366 } else { 365 };
        if d < diy { break; }
        d -= diy;
        y += 1;
    }
    let y32 = y as i32;
    (y32 > 1900 && y32 < 2100).then_some(y32)
}

fn netease_song_detail(online_id: &str) -> Option<serde_json::Value> {
    let url = format!(
        "https://music.163.com/api/song/detail/?id={}&ids=[{}]",
        online_id, online_id
    );
    let resp = http_agent().post(&url).send(&[] as &[u8]).ok()?;
    if resp.status() != 200 {
        return None;
    }
    let body: serde_json::Value = resp.into_body().read_json().ok()?;
    let songs = body.get("songs")?.as_array()?;
    songs.first().cloned()
}

fn netease_cover_fetch(online_id: &str) -> Option<(Vec<u8>, String)> {
    let detail = netease_song_detail(online_id)?;
    let pic_url = detail.get("album")?.get("picUrl")?.as_str()?;

    let resp = http_agent().get(pic_url).call().ok()?;
    if resp.status() != 200 {
        return None;
    }

    let content_length = resp
        .headers()
        .get("Content-Length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if let Some(n) = content_length {
        if n > MAX_REMOTE_COVER_BYTES as u64 {
            return None;
        }
    }

    let content_type = resp
        .headers()
        .get("Content-Type")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_string());

    let mut reader = resp
        .into_body()
        .into_reader()
        .take(MAX_REMOTE_COVER_BYTES as u64 + 1);
    let mut bytes = Vec::with_capacity(64 * 1024);
    reader.read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() || bytes.len() > MAX_REMOTE_COVER_BYTES {
        return None;
    }

    if let Ok(img) = image::load_from_memory(&bytes) {
        let max_dim = 500u32;
        let (w, h) = img.dimensions();
        let (nw, nh) = if w > max_dim || h > max_dim {
            if w > h {
                (max_dim, (h * max_dim / w).max(1))
            } else {
                ((w * max_dim / h).max(1), max_dim)
            }
        } else {
            (w, h)
        };
        let resized = img.resize_exact(nw, nh, image::imageops::FilterType::Triangle);
        let mut buf = std::io::Cursor::new(Vec::new());
        resized
            .write_to(&mut buf, image::ImageFormat::Jpeg)
            .ok()?;
        let ct = content_type.unwrap_or_else(|| "image/jpeg".to_string());
        Some((buf.into_inner(), ct))
    } else {
        let ct = content_type.unwrap_or_else(|| "image/jpeg".to_string());
        Some((bytes, ct))
    }
}

fn musicbrainz_release_id(title: &str, artist: &str, album: &str) -> Option<(String, Option<i32>)> {
    if is_unknown(title) || is_unknown(artist) {
        return None;
    }

    let mut query = format!(
        "recording:\"{}\" AND artist:\"{}\"",
        sanitize_mb(title),
        sanitize_mb(artist)
    );
    if !is_unknown(album) {
        query.push_str(&format!(" AND release:\"{}\"", sanitize_mb(album)));
    }

    let agent = "tmplayer/0.1.0 (https://github.com)";
    let resp = http_agent()
        .get("https://musicbrainz.org/ws/2/recording/")
        .header("User-Agent", agent)
        .query("query", &query)
        .query("fmt", "json")
        .query("limit", "1")
        .query("inc", "releases")
        .call()
        .ok()?;

    if resp.status() != 200 {
        return None;
    }

    let body: MbRecordingResponse = resp.into_body().read_json().ok()?;
    let rec = body.recordings?.into_iter().next()?;
    if let Some(mut releases) = rec.releases {
        if let Some(r) = releases.pop() {
            let date = r.date.as_ref().and_then(|d| d[..4].parse::<i32>().ok());
            return Some((r.id, date));
        }
    }
    None
}

fn sanitize_mb(s: &str) -> String {
    s.replace('"', " ").trim().to_string()
}

#[derive(Debug, Deserialize)]
struct MbRecordingResponse {
    recordings: Option<Vec<MbRecording>>,
}

#[derive(Debug, Deserialize)]
struct MbRecording {
    #[serde(default)]
    releases: Option<Vec<MbRelease>>,
}

#[derive(Debug, Deserialize)]
struct MbRelease {
    id: String,
    date: Option<String>,
}

fn cover_art_archive_fetch(release_id: &str) -> Option<(Vec<u8>, Option<String>)> {
    let agent = "tmplayer/0.1.0 (https://github.com)";
    let url = format!(
        "https://coverartarchive.org/release/{}/front-500",
        release_id
    );
    let resp = http_agent()
        .get(&url)
        .header("User-Agent", agent)
        .call()
        .ok()?;
    if resp.status() != 200 {
        return None;
    }
    let content_length = resp
        .headers()
        .get("Content-Length")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    if let Some(n) = content_length {
        if n > MAX_REMOTE_COVER_BYTES as u64 {
            return None;
        }
    }
    let content_type = resp
        .headers()
        .get("Content-Type")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.to_string());
    let mut reader = resp
        .into_body()
        .into_reader()
        .take(MAX_REMOTE_COVER_BYTES as u64 + 1);
    let mut bytes = Vec::with_capacity(64 * 1024);
    reader.read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() || bytes.len() > MAX_REMOTE_COVER_BYTES {
        return None;
    }
    Some((bytes, content_type))
}

#[derive(Debug, Deserialize)]
struct AcoustidResponse {
    status: String,
    results: Option<Vec<AcoustidResult>>,
}

#[derive(Debug, Deserialize)]
struct AcoustidResult {
    recordings: Option<Vec<AcoustidRecording>>,
}

#[derive(Debug, Deserialize)]
struct AcoustidRecording {
    title: Option<String>,
    artists: Option<Vec<AcoustidArtist>>,
    releases: Option<Vec<AcoustidRelease>>,
    position: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct AcoustidArtist {
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AcoustidRelease {
    id: Option<String>,
    title: Option<String>,
    date: Option<String>,
}

struct AcoustidLookup {
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    date: Option<i32>,
    track_number: Option<i32>,
    release_mbid: Option<String>,
}

fn acoustid_lookup(api_key: &str, fingerprint: &str, duration_secs: u32) -> Option<AcoustidLookup> {
    if api_key.trim().is_empty() {
        return None;
    }

    let agent = "tmplayer/0.1.0 (https://github.com)";
    let resp = http_agent()
        .get("https://api.acoustid.org/v2/lookup")
        .header("User-Agent", agent)
        .query("client", api_key)
        .query("meta", "recordings+releases")
        .query("duration", duration_secs.to_string())
        .query("fingerprint", fingerprint)
        .query("format", "json")
        .call()
        .ok()?;

    if resp.status() != 200 {
        return None;
    }

    let body: AcoustidResponse = resp.into_body().read_json().ok()?;
    if body.status != "ok" {
        return None;
    }
    let result = body.results?.into_iter().next()?;
    let rec = result.recordings?.into_iter().next()?;

    let title = rec.title;
    let artist = rec.artists.and_then(|mut a| a.pop()).and_then(|a| a.name);
    let track_number = rec.position.map(|p| p as i32);
    let (album, date, release_mbid) = if let Some(mut releases) = rec.releases {
        if let Some(r) = releases.pop() {
            let y = r.date.as_ref().and_then(|d| d[..4].parse::<i32>().ok());
            (r.title, y, r.id)
        } else {
            (None, None, None)
        }
    } else {
        (None, None, None)
    };

    Some(AcoustidLookup {
        title,
        artist,
        album,
        date,
        track_number,
        release_mbid,
    })
}

#[cfg(not(target_os = "windows"))]
fn chromaprint_fingerprint(path: &Path) -> Option<(String, u32)> {
    let file = std::fs::File::open(path).ok()?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let hint = Hint::new();
    let format_opts: FormatOptions = Default::default();
    let metadata_opts: MetadataOptions = Default::default();
    let decoder_opts: DecoderOptions = Default::default();

    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &format_opts, &metadata_opts)
        .ok()?;
    let mut format = probed.format;

    let track = format.default_track()?;
    if track.codec_params.codec == symphonia::core::codecs::CODEC_TYPE_NULL {
        return None;
    }

    let track_id = track.id;
    let channels = track
        .codec_params
        .channels
        .map(|c| c.count() as u16)
        .unwrap_or(2)
        .max(1);
    let sample_rate = track.codec_params.sample_rate.unwrap_or(44100).max(1);

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &decoder_opts)
        .ok()?;

    let mut chroma = Chromaprint::new();
    if !chroma.start(sample_rate as i32, channels as i32) {
        return None;
    }

    let mut total_frames: u64 = 0;
    let mut sample_buf: Option<SampleBuffer<i16>> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(_) => break,
        };

        if packet.track_id() != track_id {
            continue;
        }

        match decoder.decode(&packet) {
            Ok(audio_buf) => {
                if sample_buf.is_none() {
                    let spec = *audio_buf.spec();
                    let duration = audio_buf.capacity() as u64;
                    sample_buf = Some(SampleBuffer::<i16>::new(duration, spec));
                }
                if let Some(sb) = &mut sample_buf {
                    sb.copy_interleaved_ref(audio_buf);
                    let samples = sb.samples();
                    if !chroma.feed(samples) {
                        return None;
                    }
                    let frames = samples.len() as u64 / channels as u64;
                    total_frames = total_frames.saturating_add(frames);
                }
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(_) => break,
        }
    }

    if !chroma.finish() {
        return None;
    }

    let fp = chroma.fingerprint()?;
    let duration_secs = (total_frames as f64 / sample_rate as f64).round() as u32;
    Some((fp, duration_secs))
}

fn qq_headers() -> [(&'static str, &'static str); 2] {
    [
        ("Referer", "https://y.qq.com/"),
        ("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Safari/537.36"),
    ]
}

fn qq_search(
    title: &str,
    artist: &str,
) -> Option<(
    String,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
)> {
    if is_unknown(title) && is_unknown(artist) {
        return None;
    }
    let keyword = if is_unknown(artist) {
        title.to_string()
    } else {
        format!("{} {}", title, artist)
    };
    let mut agent = http_agent()
        .get("https://c.y.qq.com/soso/fcgi-bin/client_search_cp")
        .query("w", &keyword)
        .query("format", "json")
        .query("p", "1")
        .query("n", "5")
        .query("cr", "1")
        .query("t", "0");
    for (k, v) in qq_headers() {
        agent = agent.header(k, v);
    }
    let resp = agent.call().ok()?;
    if resp.status() != 200 {
        return None;
    }
    let body: serde_json::Value = resp.into_body().read_json().ok()?;
    let song = body
        .get("data")?
        .get("song")?
        .get("list")?
        .as_array()?
        .first()?;
    let songmid = song.get("songmid")?.as_str()?.to_string();
    let songid = song.get("songid").and_then(|v| v.as_i64());
    let songname = song
        .get("songname")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty());
    let singer = song
        .get("singer")
        .and_then(|v| v.as_array())
        .map(|arr| {
            let names: Vec<&str> = arr
                .iter()
                .filter_map(|x| x.get("name").and_then(|v| v.as_str()))
                .collect();
            if names.is_empty() {
                String::new()
            } else {
                names.join("/")
            }
        })
        .filter(|s| !s.is_empty());
    let album = song
        .get("albumname")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let albummid = song
        .get("albummid")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    Some((songmid, songid, songname, singer, album, albummid))
}

fn qq_song_detail(songmid: &str) -> Option<(Option<i32>, Option<i32>)> {
    let payload = serde_json::json!({
        "comm": { "ct": 24, "cv": 0 },
        "songinfo": {
            "module": "music.pf_song_detail_svr",
            "method": "get_song_detail_yqq",
            "param": { "song_mid": songmid }
        }
    });
    let mut agent = http_agent().post("https://u.y.qq.com/cgi-bin/musicu.fcg");
    for (k, v) in qq_headers() {
        agent = agent.header(k, v);
    }
    let resp = agent.send_json(payload).ok()?;
    if resp.status() != 200 {
        return None;
    }
    let body: serde_json::Value = resp.into_body().read_json().ok()?;
    let track_info = body.get("songinfo")?.get("data")?.get("track_info")?;
    let date = track_info
        .get("album")
        .and_then(|a| a.get("time_public"))
        .and_then(|t| t.as_str())
        .and_then(|s| s.get(0..4))
        .and_then(|y| y.parse::<i32>().ok())
        .filter(|&d| d > 1900 && d < 2100);
    let track_number = track_info
        .get("index_album")
        .and_then(|n| n.as_i64())
        .map(|n| n as i32);
    Some((date, track_number))
}

fn qq_lyric_fetch(songid: Option<i64>, songmid: &str) -> Option<LyricSet> {
    if let Some(id) = songid {
        if let Some(ls) = qq_get_play_lyric(id) {
            return Some(ls);
        }
        eprintln!("[DEBUG] qq_get_play_lyric failed for songid={}, falling back to fcg_query_lyric_new", id);
    }
    let lrc = qq_plain_lyric(songmid)?;
    Some(LyricSet { lyric: lrc, trans: None, roma: None })
}

fn qq_get_play_lyric(songid: i64) -> Option<LyricSet> {
    let payload = serde_json::json!({
        "music.musichallSong.PlayLyricInfo.GetPlayLyricInfo": {
            "module": "music.musichallSong.PlayLyricInfo",
            "method": "GetPlayLyricInfo",
            "param": { "trans": 1, "songID": songid }
        }
    });
    let mut agent = http_agent().post("https://u.y.qq.com/cgi-bin/musicu.fcg");
    for (k, v) in qq_headers() {
        agent = agent.header(k, v);
    }
    let resp = agent.send_json(payload).ok()?;
    if resp.status() != 200 {
        eprintln!("[DEBUG] qq_get_play_lyric: HTTP {} for songid={}", resp.status(), songid);
        return None;
    }
    let body: serde_json::Value = resp.into_body().read_json().ok()?;
    let node = body.get("music.musichallSong.PlayLyricInfo.GetPlayLyricInfo")?;
    if node.get("code").and_then(|c| c.as_i64()) != Some(0) {
        eprintln!("[DEBUG] qq_get_play_lyric: code={:?} songid={}", node.get("code"), songid);
        return None;
    }
    let data = node.get("data")?;
    let lyric = decode_b64_json(data.get("lyric"))?;
    let trans = decode_b64_json(data.get("trans"));
    let roma = decode_b64_json(data.get("roma"));
    Some(LyricSet { lyric, trans, roma })
}

fn decode_b64_json(v: Option<&serde_json::Value>) -> Option<String> {
    let b64 = v?.as_str()?;
    if b64.is_empty() {
        return None;
    }
    use base64::Engine;
    let decoded = base64::engine::general_purpose::STANDARD.decode(b64.as_bytes()).ok()?;
    let s = String::from_utf8(decoded).ok()?;
    if s.trim().is_empty() {
        None
    } else {
        Some(s)
    }
}

fn qq_plain_lyric(songmid: &str) -> Option<String> {
    let pcachetime = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis()
        .to_string();
    let mut agent = http_agent()
        .get("https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg")
        .query("callback", "MusicJsonCallback_lrc")
        .query("pcachetime", &pcachetime)
        .query("songmid", songmid)
        .query("g_tk", "5381")
        .query("jsonpCallback", "MusicJsonCallback_lrc")
        .query("loginUin", "0")
        .query("hostUin", "0")
        .query("format", "jsonp")
        .query("inCharset", "utf8")
        .query("outCharset", "utf8")
        .query("notice", "0")
        .query("platform", "yqq")
        .query("needNewCode", "0");
    for (k, v) in qq_headers() {
        agent = agent.header(k, v);
    }
    let resp = agent.call().ok()?;
    if resp.status() != 200 {
        eprintln!("[DEBUG] qq_lyric_fetch: HTTP {} for songmid={:?}", resp.status(), songmid);
        return None;
    }
    let mut text = String::new();
    resp.into_body().into_reader().read_to_string(&mut text).ok()?;
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end <= start {
        eprintln!("[DEBUG] qq_lyric_fetch: no JSON object found, raw={:?}", &text[..text.len().min(120)]);
        return None;
    }
    let body: serde_json::Value = match serde_json::from_str(&text[start..=end]) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[DEBUG] qq_lyric_fetch: JSON parse error: {e}, raw={:?}", &text[start..text.len().min(200)]);
            return None;
        }
    };
    if body.get("retcode").and_then(|c| c.as_i64()) != Some(0) {
        eprintln!("[DEBUG] qq_lyric_fetch: retcode={:?} songmid={:?}", body.get("retcode"), songmid);
    }
    let lyric_b64 = match body.get("lyric").and_then(|v| v.as_str()) {
        Some(s) => s,
        None => {
            eprintln!("[DEBUG] qq_lyric_fetch: missing lyric field, retcode={:?} songmid={:?}", body.get("retcode"), songmid);
            return None;
        }
    };
    use base64::Engine;
    let decoded = match base64::engine::general_purpose::STANDARD.decode(lyric_b64.as_bytes()) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("[DEBUG] qq_lyric_fetch: base64 decode error: {e}, songmid={:?}", songmid);
            return None;
        }
    };
    String::from_utf8(decoded).ok()
}

fn qq_cover_fetch(albummid: &str) -> Option<(Vec<u8>, String)> {
    let url = format!("https://y.gtimg.cn/music/photo_new/T002R500x500M000{albummid}.jpg");
    let resp = http_agent().get(&url).call().ok()?;
    if resp.status() != 200 {
        return None;
    }

    let content_length = resp
        .headers()
        .get("Content-Length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if let Some(n) = content_length {
        if n > MAX_REMOTE_COVER_BYTES as u64 {
            return None;
        }
    }

    let content_type = resp
        .headers()
        .get("Content-Type")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_string());

    let mut reader = resp
        .into_body()
        .into_reader()
        .take(MAX_REMOTE_COVER_BYTES as u64 + 1);
    let mut bytes = Vec::with_capacity(64 * 1024);
    reader.read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() || bytes.len() > MAX_REMOTE_COVER_BYTES {
        return None;
    }

    if let Ok(img) = image::load_from_memory(&bytes) {
        let max_dim = 500u32;
        let (w, h) = img.dimensions();
        let (nw, nh) = if w > max_dim || h > max_dim {
            if w > h {
                (max_dim, (h * max_dim / w).max(1))
            } else {
                ((w * max_dim / h).max(1), max_dim)
            }
        } else {
            (w, h)
        };
        let resized = img.resize_exact(nw, nh, image::imageops::FilterType::Triangle);
        let mut buf = std::io::Cursor::new(Vec::new());
        resized
            .write_to(&mut buf, image::ImageFormat::Jpeg)
            .ok()?;
        let ct = content_type.unwrap_or_else(|| "image/jpeg".to_string());
        Some((buf.into_inner(), ct))
    } else {
        let ct = content_type.unwrap_or_else(|| "image/jpeg".to_string());
        Some((bytes, ct))
    }
}

fn kugou_search(title: &str, artist: &str) -> Option<String> {
    if is_unknown(title) && is_unknown(artist) {
        return None;
    }
    let keyword = if is_unknown(artist) {
        title.to_string()
    } else {
        format!("{} {}", title, artist)
    };
    let resp = http_agent()
        .get("http://mobilecdn.kugou.com/api/v3/search/song")
        .query("format", "json")
        .query("keyword", &keyword)
        .query("page", "1")
        .query("pagesize", "5")
        .query("showtype", "1")
        .call()
        .ok()?;
    if resp.status() != 200 {
        return None;
    }
    let body: serde_json::Value = resp.into_body().read_json().ok()?;
    let info = body.get("data")?.get("info")?.as_array()?;
    let song = info.first()?;
    song.get("hash")?.as_str().map(|s| s.to_string())
}

fn kugou_song_info(hash: &str) -> Option<(String, String, Option<String>, Option<i32>)> {
    let resp = http_agent()
        .get("http://m.kugou.com/app/i/getSongInfo.php")
        .query("cmd", "playInfo")
        .query("hash", hash)
        .call()
        .ok()?;
    if resp.status() != 200 {
        return None;
    }
    let body: serde_json::Value = resp.into_body().read_json().ok()?;
    let song_name = body.get("songName")?.as_str()?.to_string();
    let author_name = body.get("author_name")?.as_str()?.to_string();
    let album_id = body.get("albumid").and_then(|v| v.as_i64());
    let album_img = body.get("album_img").and_then(|v| v.as_str()).map(|s| s.to_string());

    let (album_name, pub_date) = if let Some(aid) = album_id {
        if aid != 0 {
            kugou_album_info(&aid.to_string())
                .unwrap_or((None, None))
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    Some((song_name, author_name, album_name, pub_date))
}

fn kugou_album_info(album_id: &str) -> Option<(Option<String>, Option<i32>)> {
    let resp = http_agent()
        .get("http://mobilecdn.kugou.com/api/v3/album/info")
        .query("albumid", album_id)
        .query("plat", "0")
        .query("pagesize", "100")
        .query("area_code", "1")
        .call()
        .ok()?;
    if resp.status() != 200 {
        return None;
    }
    let body: serde_json::Value = resp.into_body().read_json().ok()?;
    let data = body.get("data")?;
    let album_name = data.get("albumname").and_then(|v| v.as_str()).map(|s| s.to_string());
    let pub_date = data
        .get("publishtime")
        .and_then(|v| v.as_str())
        .and_then(|s| s[..4].parse::<i32>().ok());
    Some((album_name, pub_date))
}

fn kugou_lyric_fetch(hash: &str) -> Option<String> {
    let resp = http_agent()
        .get("http://krcs.kugou.com/search")
        .query("ver", "1")
        .query("man", "yes")
        .query("client", "mobi")
        .query("hash", hash)
        .call()
        .ok()?;
    if resp.status() != 200 {
        return None;
    }
    let body: serde_json::Value = resp.into_body().read_json().ok()?;
    let candidates = body.get("candidates")?.as_array()?;
    let best = candidates.iter().max_by_key(|c| {
        c.get("score").and_then(|v| v.as_i64()).unwrap_or(0)
    })?;
    let lyric_id = best.get("id")?.as_i64()?;
    let access_key = best.get("accesskey")?.as_str()?;

    let resp = http_agent()
        .get("http://lyrics.kugou.com/download")
        .query("ver", "1")
        .query("client", "pc")
        .query("id", lyric_id.to_string())
        .query("accesskey", access_key)
        .query("fmt", "lrc")
        .query("charset", "utf8")
        .call()
        .ok()?;
    if resp.status() != 200 {
        return None;
    }
    let body: serde_json::Value = resp.into_body().read_json().ok()?;
    let content = body.get("content")?.as_str()?;
    use base64::Engine;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(content.as_bytes())
        .ok()?;
    String::from_utf8(decoded).ok()
}

fn kugou_cover_fetch(hash: &str) -> Option<(Vec<u8>, String)> {
    let resp = http_agent()
        .get("http://m.kugou.com/app/i/getSongInfo.php")
        .query("cmd", "playInfo")
        .query("hash", hash)
        .call()
        .ok()?;
    if resp.status() != 200 {
        eprintln!("[DEBUG] kugou_cover_fetch: status={}", resp.status());
        return None;
    }
    let body: serde_json::Value = resp.into_body().read_json().ok()?;
    let album_img_raw = body.get("album_img");
    eprintln!("[DEBUG] kugou_cover_fetch: album_img raw={:?}", album_img_raw);
    let album_img = match album_img_raw {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(other) => {
            eprintln!("[DEBUG] kugou_cover_fetch: album_img non-string type={:?}", other);
            return None;
        }
        None => {
            eprintln!("[DEBUG] kugou_cover_fetch: album_img missing");
            return None;
        }
    };
    let pic_url = album_img.replace("/{size}/", "/");
    eprintln!("[DEBUG] kugou_cover_fetch: pic_url={:?}", pic_url);

    let resp = http_agent().get(&pic_url).call().ok()?;
    if resp.status() != 200 {
        return None;
    }

    let content_length = resp
        .headers()
        .get("Content-Length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if let Some(n) = content_length {
        if n > MAX_REMOTE_COVER_BYTES as u64 {
            return None;
        }
    }

    let content_type = resp
        .headers()
        .get("Content-Type")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_string());

    let mut reader = resp
        .into_body()
        .into_reader()
        .take(MAX_REMOTE_COVER_BYTES as u64 + 1);
    let mut bytes = Vec::with_capacity(64 * 1024);
    reader.read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() || bytes.len() > MAX_REMOTE_COVER_BYTES {
        return None;
    }

    if let Ok(img) = image::load_from_memory(&bytes) {
        let max_dim = 500u32;
        let (w, h) = img.dimensions();
        let (nw, nh) = if w > max_dim || h > max_dim {
            if w > h {
                (max_dim, (h * max_dim / w).max(1))
            } else {
                ((w * max_dim / h).max(1), max_dim)
            }
        } else {
            (w, h)
        };
        let resized = img.resize_exact(nw, nh, image::imageops::FilterType::Triangle);
        let mut buf = std::io::Cursor::new(Vec::new());
        resized
            .write_to(&mut buf, image::ImageFormat::Jpeg)
            .ok()?;
        let ct = content_type.unwrap_or_else(|| "image/jpeg".to_string());
        Some((buf.into_inner(), ct))
    } else {
        let ct = content_type.unwrap_or_else(|| "image/jpeg".to_string());
        Some((bytes, ct))
    }
}

fn save_lrc(audio_path: &Path, lrc: &str) -> std::io::Result<()> {
    let Some(folder) = audio_path.parent() else {
        return Ok(());
    };
    let Some(stem) = audio_path.file_stem().and_then(|s| s.to_str()) else {
        return Ok(());
    };
    let dir = folder.join("lrc");
    std::fs::create_dir_all(&dir)?;
    let p = dir.join(format!("{stem}.lrc"));
    std::fs::write(p, lrc.as_bytes())
}

fn save_cover(audio_path: &Path, bytes: &[u8], content_type: Option<&str>) -> std::io::Result<()> {
    let Some(folder) = audio_path.parent() else {
        return Ok(());
    };
    let Some(stem) = audio_path.file_stem().and_then(|s| s.to_str()) else {
        return Ok(());
    };

    let ext = match content_type {
        Some(ct) if ct.contains("png") => "png",
        Some(ct) if ct.contains("jpeg") || ct.contains("jpg") => "jpg",
        _ => "jpg",
    };

    let dir = folder.join("cover");
    std::fs::create_dir_all(&dir)?;
    let p = dir.join(format!("{stem}.{ext}"));
    std::fs::write(p, bytes)
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

fn http_agent() -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(3)))
        .build();
    ureq::Agent::new_with_config(config)
}
