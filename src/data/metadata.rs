use crate::app::state::{LyricLine, TrackMetadata};
use anyhow::Result;
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFile, TaggedFileExt};
use lofty::ogg::VorbisComments;
use lofty::picture::{Picture, PictureType};
use lofty::tag::{Accessor, ItemKey, ItemValue, Tag, TagExt, TagItem, TagType};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::Arc;

const MAX_LOCAL_COVER_BYTES: u64 = 8 * 1024 * 1024;

/// 网易云客户端写入本地文件的「163 key」加密标识（存于 Comment 字段）。
/// 格式：`163 key(Don't modify):<base64>`，AES-128-ECB，固定密钥（早已公开）。
const NETEASE_163_KEY: [u8; 16] = *b"#14ljk_!\\]&0U<'(";
const NETEASE_163_PREFIX: &str = "163 key(Don't modify):";

fn aes128_ecb_decrypt(data: &[u8], key: &[u8; 16]) -> Option<Vec<u8>> {
    use aes::cipher::{BlockDecryptMut, KeyInit};
    use aes::cipher::block_padding::Pkcs7;
    let mut buf = data.to_vec();
    let cipher = ecb::Decryptor::<aes::Aes128>::new(key.into());
    cipher
        .decrypt_padded_mut::<Pkcs7>(&mut buf)
        .ok()
        .map(|slice| slice.to_vec())
}

fn aes128_ecb_encrypt(data: &[u8], key: &[u8; 16]) -> Option<Vec<u8>> {
    use aes::cipher::{BlockEncryptMut, KeyInit};
    use aes::cipher::block_padding::Pkcs7;
    let padded_len = data.len().div_ceil(16) * 16 + 16;
    let mut buf = vec![0u8; padded_len];
    buf[..data.len()].copy_from_slice(data);
    let cipher = ecb::Encryptor::<aes::Aes128>::new(key.into());
    let n = cipher
        .encrypt_padded_mut::<Pkcs7>(&mut buf, data.len())
        .ok()?
        .len();
    buf.truncate(n);
    Some(buf)
}

/// 从 lofty 的 Comment 项中提取网易云 163 key 的密文（base64）。
fn netease_163_base64_from_tag(tag: &Tag) -> Option<String> {
    tag.items().find_map(|item| {
        if item.key() != ItemKey::Comment {
            return None;
        }
        let text = item.value().text()?;
        let text = text.trim();
        text.strip_prefix(NETEASE_163_PREFIX).map(str::to_string)
    })
}

/// 本地文件 comment 中是否含网易云 163 key 数据。
pub fn file_has_netease_comment(path: &Path) -> bool {
    let Ok(tagged) = lofty::read_from_path(path) else {
        return false;
    };
    let Some(tag) = tagged.primary_tag() else {
        return false;
    };
    netease_163_base64_from_tag(tag).is_some()
}

pub fn purge_invalid_language_items(tag: &mut Tag) {
    for key in [ItemKey::Lyrics, ItemKey::UnsyncLyrics, ItemKey::Comment] {
        let _ = tag
            .take_filter(key, |item| !item.lang().iter().all(u8::is_ascii_alphabetic))
            .collect::<Vec<_>>();
    }
}

pub fn read_metadata(path: &Path) -> Result<TrackMetadata> {
    let mut meta = TrackMetadata::default();

    let tagged = lofty::read_from_path(path)?;
    let properties = tagged.properties();
    meta.duration = properties.duration();

    if let Some(tag) = tagged.primary_tag() {
        if let Some(t) = tag.title() {
            meta.title = t.to_string();
        }
        if let Some(a) = tag.artist() {
            meta.artist = a.to_string();
        }
        if let Some(al) = tag.album() {
            meta.album = al.to_string();
        }
        meta.date = tag.date().map(|d| d.year as i32);
        meta.track_number = tag.track().map(|t| t as i32);
    }

    // Embedded cover (prefer any embedded picture across all tags; best-effort)
    if meta.cover.is_none() {
        if let Some((bytes, hash)) = read_embedded_cover(&tagged) {
            meta.cover_hash = Some(hash);
            meta.cover = Some(Arc::new(bytes));
            meta.cover_folder = path.parent().map(|p| p.to_path_buf());
        }
    }

    // Per-track cover in subfolder: <dir>/cover/<stem>.(jpg|png)
    if meta.cover.is_none() {
        if let Some((bytes, hash)) = read_cover_for_audio(path) {
            meta.cover_hash = Some(hash);
            meta.cover = Some(Arc::new(bytes));
            meta.cover_folder = path.parent().map(|p| p.to_path_buf());
        }
    }

    // Fallback: local folder cover image near the audio file.
    if meta.cover.is_none() {
        let folder = path.parent().unwrap_or(Path::new("."));
        if let Some((bytes, hash)) = read_cover_from_folder(folder) {
            meta.cover_hash = Some(hash);
            meta.cover = Some(Arc::new(bytes));
            meta.cover_folder = Some(folder.to_path_buf());
        }
    }

    // fallback title from filename
    if meta.title == "Unknown" {
        if let Some(name) = path.file_stem().and_then(|s| s.to_str()) {
            meta.title = name.to_string();
        }
    }

    // Embedded lyrics first; fallback to local .lrc.
    let local_lyrics = read_embedded_lyrics(&tagged).or_else(|| read_lrc_for_audio(path));
    meta.local_lyrics = local_lyrics.clone();
    meta.lyrics = local_lyrics;

    Ok(meta)
}

/// Split a tag value that may hold multiple names into a deduplicated list.
/// Common multi-value delimiters include `/`, `,`, `;`, `、` and the ID3 null
/// separator. Single values pass through unchanged.
pub fn split_multi_value(raw: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for part in raw.split(['/', ',', '\0', ';', '、']) {
        let part = part.trim();
        if !part.is_empty() && !found.iter().any(|c| c == part) {
            found.push(part.to_string());
        }
    }
    found
}

/// Read the composer(s) for an audio file, best-effort. Tags may store
/// multiple composers in one string separated by common delimiters; they are
/// split and re-joined as a list. Returns an empty vec when unknown.
pub fn read_composers(path: &Path) -> Vec<String> {
    let Ok(tagged) = lofty::read_from_path(path) else {
        return Vec::new();
    };
    let mut found: Vec<String> = Vec::new();
    for tag in tagged.tags() {
        if let Some(raw) = tag.get_string(ItemKey::Composer) {
            for part in split_multi_value(raw) {
                if !found.contains(&part) {
                    found.push(part);
                }
            }
        }
    }
    found
}

/// 读取本地文件元数据中的网易云歌曲 ID（存于 MusicBrainzRecordingId 字段）。
/// 网易云 song id 是纯数字，故仅当该字段全为 ASCII 数字时才视为 ID，
/// 避免误读真实元数据（如真实 MusicBrainz ID 是 UUID）。
/// 若无该字段，回退解密文件 Comment 中的 163 key 取 `musicId`。
pub fn read_song_id(path: &Path) -> Option<String> {
    let Ok(tagged) = lofty::read_from_path(path) else {
        return None;
    };
    let tag = tagged.primary_tag()?;
    if let Some(value) = tag
        .get_string(ItemKey::MusicBrainzRecordingId)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
    {
        return Some(value.to_string());
    }
    netease_id_from_163_tag(tag)
}

/// 解密 Comment 中网易云 163 key，返回 `musicId`（纯数字）。
pub fn netease_id_from_163_tag(tag: &Tag) -> Option<String> {
    let b64 = netease_163_base64_from_tag(tag)?;
    use base64::Engine;
    let ct = base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()?;
    let pt = aes128_ecb_decrypt(&ct, &NETEASE_163_KEY)?;
    let text = String::from_utf8_lossy(&pt);
    // 明文形如 `music:{...}`，取 musicId。
    let json = text.strip_prefix("music:").unwrap_or(&text);
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let id = value.get("musicId")?;
    let id = id.as_i64().map(|v| v.to_string()).or_else(|| id.as_str().map(str::to_string))?;
    if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
        Some(id)
    } else {
        None
    }
}

/// 把网易云歌曲 ID 写入本地文件元数据（存于 MusicBrainzRecordingId 字段）。
pub fn write_song_id(path: &Path, song_id: &str) -> anyhow::Result<()> {
    let mut tagged = lofty::read_from_path(path)?;
    if tagged.primary_tag_mut().is_none() {
        let tag_type = tagged.primary_tag_type();
        tagged.insert_tag(lofty::tag::Tag::new(tag_type));
    }
    let tag = tagged
        .primary_tag_mut()
        .ok_or_else(|| anyhow::anyhow!("no tag found"))?;
    tag.take(ItemKey::MusicBrainzRecordingId).for_each(drop);
    tag.insert_unchecked(TagItem::new(
        ItemKey::MusicBrainzRecordingId,
        ItemValue::Text(song_id.to_string()),
    ));
    tagged.save_to_path(path, WriteOptions::default())?;
    Ok(())
}

/// 构建网易云 163 key comment 值：`music:{...}` → AES-128-ECB → base64。
/// `payload` 应为形如 `{"musicId":..., ...}` 的 JSON 对象。
pub fn build_netease_comment(json: &str) -> Option<String> {
    use base64::Engine;
    let mut json = json.to_string();
    if !json.starts_with("music:") {
        json = format!("music:{}", json);
    }
    let ct = aes128_ecb_encrypt(json.as_bytes(), &NETEASE_163_KEY)?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&ct);
    Some(format!("{}{}", NETEASE_163_PREFIX, b64))
}

fn read_embedded_cover(tagged: &TaggedFile) -> Option<(Vec<u8>, u64)> {
    // Try primary tag first, then other tags.
    if let Some(t) = tagged.primary_tag() {
        if let Some((b, h)) = read_cover_from_tag(t) {
            return Some((b, h));
        }
    }
    for t in tagged.tags() {
        if let Some((b, h)) = read_cover_from_tag(t) {
            return Some((b, h));
        }
    }
    None
}

fn read_cover_from_tag(tag: &Tag) -> Option<(Vec<u8>, u64)> {
    let pic = tag.pictures().first()?;
    let bytes = pic.data();
    if bytes.is_empty() || bytes.len() as u64 > MAX_LOCAL_COVER_BYTES {
        return None;
    }
    let hash = hash_bytes(bytes);
    Some((bytes.to_vec(), hash))
}

pub fn read_cover_from_folder(dir: &Path) -> Option<(Vec<u8>, u64)> {
    // Common filenames used by many players.
    // Keep this list small and predictable.
    let candidates = [
        "cover", "folder", "front", "album", "artwork", "Cover", "Folder", "Front",
    ];
    let exts = ["jpg", "jpeg", "png"];

    for base in candidates {
        for ext in exts {
            let p = dir.join(format!("{base}.{ext}"));
            if let Some(cover) = read_cover_file(&p) {
                return Some(cover);
            }
        }
    }
    None
}

fn read_cover_for_audio(audio_path: &Path) -> Option<(Vec<u8>, u64)> {
    let Some(folder) = audio_path.parent() else {
        return None;
    };
    let Some(stem) = audio_path.file_stem().and_then(|s| s.to_str()) else {
        return None;
    };
    let exts = ["jpg", "jpeg", "png"];
    let cover_dir = folder.join("cover");
    for ext in exts {
        let p = cover_dir.join(format!("{stem}.{ext}"));
        if let Some(cover) = read_cover_file(&p) {
            return Some(cover);
        }
    }
    None
}

fn read_cover_file(path: &Path) -> Option<(Vec<u8>, u64)> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }

    let len = metadata.len();
    if len == 0 || len > MAX_LOCAL_COVER_BYTES {
        return None;
    }

    let bytes = fs::read(path).ok()?;
    if bytes.is_empty() {
        return None;
    }

    let hash = hash_bytes(&bytes);
    Some((bytes, hash))
}

pub fn read_embedded_lyrics(tagged: &TaggedFile) -> Option<Vec<LyricLine>> {
    // Try primary tag first, then other tags.
    if let Some(t) = tagged.primary_tag() {
        if let Some(lines) = read_lyrics_from_tag(t) {
            return Some(lines);
        }
    }
    for t in tagged.tags() {
        if let Some(lines) = read_lyrics_from_tag(t) {
            return Some(lines);
        }
    }
    None
}

fn read_lyrics_from_tag(tag: &Tag) -> Option<Vec<LyricLine>> {
    let raw = tag
        .get_string(ItemKey::Lyrics)
        .or_else(|| tag.get_string(ItemKey::UnsyncLyrics))?
        .trim();
    if raw.is_empty() {
        return None;
    }

    // If it's LRC-like, parse timestamps.
    if let Some(parsed) = parse_lrc(raw) {
        return Some(parsed);
    }

    // Otherwise treat it as unsynchronized lyrics: show first 1-2 lines statically.
    let mut non_empty = raw.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = non_empty.next()?.to_string();
    let second = non_empty.next().map(|s| s.to_string());

    let mut out = Vec::new();
    out.push(LyricLine {
        start_ms: 0,
        text: first,
        trans: None,
        roma: None,
    });
    if let Some(s2) = second {
        out.push(LyricLine {
            start_ms: u64::MAX,
            text: s2,
            trans: None,
            roma: None,
        });
    }
    Some(out)
}

pub fn read_lrc_for_audio(audio_path: &Path) -> Option<Vec<LyricLine>> {
    let mut candidates = Vec::new();
    candidates.push(audio_path.with_extension("lrc"));

    if let (Some(folder), Some(stem)) = (
        audio_path.parent(),
        audio_path.file_stem().and_then(|s| s.to_str()),
    ) {
        candidates.push(folder.join("lrc").join(format!("{stem}.lrc")));
    }

    for p in candidates {
        if let Ok(content) = fs::read_to_string(&p) {
            if let Some(lines) = parse_lrc(&content).or_else(|| parse_plain_lyrics(&content)) {
                return Some(lines);
            }
        }
    }
    None
}

pub fn parse_lrc(content: &str) -> Option<Vec<LyricLine>> {
    let mut out: Vec<LyricLine> = Vec::new();

    for raw in content.lines() {
        let mut s = raw.trim();
        if s.is_empty() {
            continue;
        }

        // Collect leading [..] tags; keep all time tags, ignore metadata tags like [ti:]
        let mut times: Vec<u64> = Vec::new();
        while let Some(rest) = s.strip_prefix('[') {
            let Some(end) = rest.find(']') else {
                break;
            };
            let tag = &rest[..end];
            if let Some(ms) = parse_lrc_time_tag(tag) {
                times.push(ms);
            }
            s = &rest[end + 1..];
        }

        if times.is_empty() {
            continue;
        }

        let text = s.trim().to_string();
        for t in times {
            out.push(LyricLine {
                start_ms: t,
                text: text.clone(),
                trans: None,
                roma: None,
            });
        }
    }

    if out.is_empty() {
        return None;
    }
    out.sort_by_key(|l| l.start_ms);
    Some(out)
}

pub fn parse_plain_lyrics(content: &str) -> Option<Vec<LyricLine>> {
    let mut non_empty = content.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = non_empty.next()?.to_string();
    let second = non_empty.next().map(|s| s.to_string());

    let mut out = Vec::new();
    out.push(LyricLine {
        start_ms: 0,
        text: first,
        trans: None,
        roma: None,
    });
    if let Some(s2) = second {
        out.push(LyricLine {
            start_ms: u64::MAX,
            text: s2,
            trans: None,
            roma: None,
        });
    }
    Some(out)
}

/// Parse an LRC string into sorted (start_ms, text) pairs, skipping metadata
/// headers like [by:], [offset:], etc.
pub fn parse_lrc_pairs(content: &str) -> Vec<(u64, String)> {
    let mut out: Vec<(u64, String)> = Vec::new();
    for raw in content.lines() {
        let mut s = raw.trim();
        if s.is_empty() {
            continue;
        }
        let mut times: Vec<u64> = Vec::new();
        while let Some(rest) = s.strip_prefix('[') {
            let Some(end) = rest.find(']') else {
                break;
            };
            let tag = &rest[..end];
            if let Some(ms) = parse_lrc_time_tag(tag) {
                times.push(ms);
            }
            s = &rest[end + 1..];
        }
        if times.is_empty() {
            continue;
        }
        let text = s.trim().to_string();
        for t in times {
            out.push((t, text.clone()));
        }
    }
    out.sort_by_key(|(t, _)| *t);
    out
}

/// Attach translation/romanization text to matching lyric lines by timestamp.
/// Each subtitle LRC is matched to the closest original line within `threshold_ms`.
pub fn merge_lyric_subtitles(
    mut lines: Vec<LyricLine>,
    trans: Option<&str>,
    roma: Option<&str>,
) -> Vec<LyricLine> {
    let threshold = 1500u64;
    let trans_pairs = trans.map(parse_lrc_pairs).unwrap_or_default();
    let roma_pairs = roma.map(parse_lrc_pairs).unwrap_or_default();

    let nearest = |pairs: &[(u64, String)], t: u64| -> Option<String> {
        if pairs.is_empty() {
            return None;
        }
        let pos = pairs.partition_point(|(pt, _)| *pt <= t);
        let mut best: Option<(u64, &str)> = None;
        for i in [pos.checked_sub(1), Some(pos)]
            .into_iter()
            .flatten()
        {
            if let Some((pt, txt)) = pairs.get(i) {
                let diff = pt.abs_diff(t);
                if diff <= threshold {
                    if best.map_or(true, |(bd, _)| diff < bd) {
                        best = Some((diff, txt));
                    }
                }
            }
        }
        best.map(|(_, txt)| txt.to_string())
    };

    for line in lines.iter_mut() {
        if line.trans.is_none() {
            line.trans = nearest(&trans_pairs, line.start_ms);
        }
        if line.roma.is_none() {
            line.roma = nearest(&roma_pairs, line.start_ms);
        }
    }
    lines
}

fn parse_lrc_time_tag(tag: &str) -> Option<u64> {
    let (mm_s, rest) = tag.split_once(':')?;
    let mm: u64 = mm_s.trim().parse().ok()?;

    let rest = rest.trim();
    let (ss_s, frac_s) = if let Some((a, b)) = rest.split_once('.') {
        (a, Some(b))
    } else {
        (rest, None)
    };
    let ss: u64 = ss_s.trim().parse().ok()?;
    if ss >= 60 {
        // be lenient but avoid obvious non-timestamps
        return None;
    }

    let mut ms: u64 = 0;
    if let Some(frac) = frac_s {
        let frac = frac.trim();
        let digits: String = frac
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .take(3)
            .collect();
        if digits.is_empty() {
            ms = 0;
        } else if digits.len() == 1 {
            ms = digits.parse::<u64>().ok()? * 100;
        } else if digits.len() == 2 {
            ms = digits.parse::<u64>().ok()? * 10;
        } else {
            ms = digits.parse::<u64>().ok()?;
        }
    }

    Some(mm * 60_000 + ss * 1_000 + ms)
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

pub fn lyrics_have_trans(lines: &[LyricLine]) -> bool {
    lines.iter().any(|l| l.trans.as_deref().is_some_and(|t| !t.is_empty()))
}

pub fn format_lrc(lyrics: &[LyricLine], include_trans: bool) -> String {
    let mut out = String::new();
    for line in lyrics {
        let total_ms = line.start_ms;
        let mins = total_ms / 60_000;
        let secs = (total_ms % 60_000) / 1_000;
        let frac = total_ms % 1_000;
        let text = if include_trans {
            match line.trans.as_deref() {
                Some(t) if !t.is_empty() => format!("{} {}", line.text, t),
                _ => line.text.clone(),
            }
        } else {
            line.text.clone()
        };
        out.push_str(&format!("[{:02}:{:02}.{:03}] {}\n", mins, secs, frac, text));
    }
    out
}

pub fn save_metadata_to_file(
    path: &Path,
    title: Option<&str>,
    artist: Option<&str>,
    album: Option<&str>,
    date: Option<i32>,
    cover: Option<&[u8]>,
    lyrics: Option<&[LyricLine]>,
    include_trans: bool,
    song_id: Option<&str>,
    netease_comment: Option<&str>,
) -> Result<()> {
    // eprintln!("[DEBUG] save_metadata_to_file: path={:?}, title={:?}, artist={:?}, album={:?}, date={:?}, cover={}, lyrics={}",
    //     path, title, artist, album, date, cover.is_some(), lyrics.is_some());
    // FLAC 走格式专用 VorbisComments 写分支以写出官方小写 `comment`（通用 Tag 写回会固定大写 "COMMENT"）。
    let is_flac = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("flac"))
        .unwrap_or(false);
    let mut tagged = lofty::read_from_path(path)?;
    let tag = tagged.primary_tag_mut().ok_or_else(|| anyhow::anyhow!("no tag found"))?;

    if let Some(t) = title {
        if !t.is_empty() && !t.starts_with("Unknown") {
            eprintln!("[DEBUG] save_metadata_to_file: setting title={:?}", t);
            tag.set_title(t.to_string());
        }
    }
    if let Some(a) = artist {
        if !a.is_empty() && !a.starts_with("Unknown") {
            eprintln!("[DEBUG] save_metadata_to_file: setting artist={:?}", a);
            tag.set_artist(a.to_string());
        }
    }
    if let Some(al) = album {
        if !al.is_empty() && !al.starts_with("Unknown") {
            eprintln!("[DEBUG] save_metadata_to_file: setting album={:?}", al);
            tag.set_album(al.to_string());
        }
    }
    if let Some(y) = date {
        eprintln!("[DEBUG] save_metadata_to_file: setting date={:?} (removing old date/year first)", y);
        tag.remove_key(ItemKey::RecordingDate);
        tag.remove_key(ItemKey::Year);
        tag.insert_text(ItemKey::RecordingDate, y.to_string());
    }
    if let Some(bytes) = cover {
        eprintln!("[DEBUG] save_metadata_to_file: setting cover ({} bytes), removing old covers first", bytes.len());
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
    if let Some(lyr) = lyrics {
        eprintln!("[DEBUG] save_metadata_to_file: setting lyrics ({} lines), first_line={:?}",
            lyr.len(), lyr.first().map(|l| &l.text));
        let lrc = format_lrc(lyr, include_trans);
        eprintln!("[DEBUG] save_metadata_to_file: lyrics LRC length={} bytes",
            lrc.len());
        // Remove any existing lyrics first to avoid duplicates.
        tag.remove_key(ItemKey::Lyrics);
        tag.remove_key(ItemKey::UnsyncLyrics);
        // Try Lyrics first (writes LYRICS for Vorbis). If unsupported (ID3v2), fall back to UnsyncLyrics.
        if !tag.insert_text(ItemKey::Lyrics, lrc.clone()) {
            tag.insert_text(ItemKey::UnsyncLyrics, lrc);
        }
    }

    if let Some(id) = song_id {
        if !id.is_empty() {
            tag.take(ItemKey::MusicBrainzRecordingId).for_each(drop);
            tag.insert_unchecked(TagItem::new(
                ItemKey::MusicBrainzRecordingId,
                ItemValue::Text(id.to_string()),
            ));
        }
    }

    // flac 专用：把保留的非 163 comment 与新 163 comment 暂存，稍后写入小写 `comment`。
    let mut flac_comment: Option<String> = None;
    let mut flac_kept_comments: Vec<String> = Vec::new();

    if let Some(comment) = netease_comment {
        if !comment.is_empty() {
            // 仅保留非 163 key 的既有 comment，移除旧的 163 key comment。
            let kept = tag
                .take(ItemKey::Comment)
                .filter(|item| {
                    item.value()
                        .text()
                        .map(|t| !t.trim().starts_with(NETEASE_163_PREFIX))
                        .unwrap_or(true)
                })
                .collect::<Vec<_>>();
            if is_flac {
                flac_comment = Some(comment.to_string());
                for item in kept {
                    if let Some(t) = item.value().text() {
                        flac_kept_comments.push(t.to_string());
                    }
                }
            } else {
                for item in kept {
                    tag.insert_unchecked(item);
                }
                tag.insert_unchecked(TagItem::new(
                    ItemKey::Comment,
                    ItemValue::Text(comment.to_string()),
                ));
            }
        }
    }

    purge_invalid_language_items(tag);

    if is_flac && flac_comment.is_some() {
        // flac 专用：把主 tag 转为 VorbisComments，写出与官方一致的小写 `comment` 一次写回。
        // 通用 Tag 的 ItemKey::Comment 写回会经 map_key 固定映射大写 "COMMENT"，与官方小写
        // `comment` 并存造成重复（见 Ava Max - Salt.flac）。此处从 tagged 移除主 tag 并整体转换，
        // 其余字段（title/artist/album/date/cover/lyrics/song_id）经 From<Tag> 合并保留。
        let primary = tagged
            .remove(TagType::VorbisComments)
            .ok_or_else(|| anyhow::anyhow!("no vorbis comments tag"))?;
        let mut vorbis: VorbisComments = primary.into();
        // 清掉所有既有 comment（大小写不敏感），再写回非 163 的保留项与新的 163 key。
        for _ in vorbis.remove("comment") {}
        for kept in flac_kept_comments {
            vorbis.push("comment".to_string(), kept);
        }
        if let Some(cmt) = flac_comment {
            vorbis.insert("comment".to_string(), cmt);
        }
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)?;
        vorbis.save_to(&mut file, WriteOptions::default())?;
        eprintln!("[DEBUG] save_metadata_to_file: flac vorbis save_to done");
        return Ok(());
    }

    eprintln!("[DEBUG] save_metadata_to_file: calling save_to_path");
    let save_result = tagged.save_to_path(path, WriteOptions::default());
    eprintln!("[DEBUG] save_metadata_to_file: save_to_path result={:?}", save_result);
    save_result?;
    Ok(())
}
