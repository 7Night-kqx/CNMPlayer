use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use ncm_api::{ApiClient, ApiResponse, DeviceInfo, Query};
use reqwest::Client;

pub(crate) const MAX_COVER_IMAGE_BYTES: usize = 5 * 1024 * 1024;
const COVER_FETCH_TIMEOUT: Duration = Duration::from_secs(8);

pub(crate) struct SongUrlResult {
    pub url: String,
    pub is_free_trial: bool,
    /// Duration of the returned audio clip in ms (from API `time` field).
    /// May differ from `track.duration_ms` for VIP trial clips.
    pub time_ms: i64,
    /// Size of the returned audio file in bytes (from API `size` field).
    pub size: u64,
    /// Actual encoding format from API `type` field (e.g. "flac", "mp3"),
    /// authoritative over the CDN URL extension.
    pub format_type: String,
}

#[derive(Clone)]
pub struct ApiState {
    client: ApiClient,
    cookie: Option<String>,
    http: Client,
    cover_cache_dir: Option<PathBuf>,
}

impl ApiState {
    pub fn new(
        cookie: Option<String>,
        http: Client,
        cover_cache_dir: Option<PathBuf>,
        device: DeviceInfo,
    ) -> Result<Self> {
        let mut client = ApiClient::new(cookie.clone(), http.clone());
        client.set_device(device);

        Ok(Self {
            client,
            cookie,
            http,
            cover_cache_dir,
        })
    }

    pub fn session_cookie(&self) -> Option<&str> {
        self.cookie.as_deref()
    }

    /// Get the HTTP client for streaming playback.
    pub fn http_client(&self) -> &Client {
        &self.http
    }

    pub fn set_cookie(&mut self, cookie: String) {
        self.cookie = Some(cookie.clone());
        self.client.set_cookie(cookie);
    }

    pub fn clear_cookie(&mut self) {
        self.cookie = None;
        self.client.set_cookie(String::new());
    }

    /// 替换内部 HTTP client（用于代理设置变更后重建）
    pub fn set_http_client(&mut self, client: Client) {
        self.http = client.clone();
        self.client.set_http_client(client);
    }

    /// 设置反向代理（API URL https→http 改写）
    pub fn set_proxy(&mut self, proxy_url: String) {
        self.client.set_proxy(proxy_url);
    }

    /// 清除代理设置
    pub fn clear_proxy(&mut self) {
        self.client.clear_proxy();
    }

    pub async fn validate_cookie(&mut self, cookie: &str) -> Result<bool> {
        let query = Query::new().cookie(cookie);
        let response = self.client.login_status(&query).await?;
        let code = response
            .body
            .get("code")
            .and_then(|value| value.as_i64())
            .unwrap_or(response.status);

        if code == 200 {
            self.set_cookie(cookie.to_string());
            self.capture_cookie(&response);
            return Ok(true);
        }

        Ok(false)
    }

    pub async fn login_status(&mut self) -> Result<ApiResponse> {
        let query = self.query_with_cookie();
        let response = self.client.login_status(&query).await?;
        self.capture_cookie(&response);
        Ok(response)
    }

    pub async fn user_account(&mut self) -> Result<ApiResponse> {
        let query = self.query_with_cookie();
        let response = self.client.user_account(&query).await?;
        self.capture_cookie(&response);
        Ok(response)
    }

    pub async fn user_playlist_create(
        &mut self,
        uid: &str,
        limit: usize,
        offset: usize,
    ) -> Result<ApiResponse> {
        let query = self
            .query_with_cookie()
            .param("uid", uid)
            .param("limit", &limit.max(1).to_string())
            .param("offset", &offset.to_string());
        let response = self.client.user_playlist_create(&query).await?;
        Ok(response)
    }

    pub async fn user_playlist_collect(
        &mut self,
        uid: &str,
        limit: usize,
        offset: usize,
    ) -> Result<ApiResponse> {
        let query = self
            .query_with_cookie()
            .param("uid", uid)
            .param("limit", &limit.max(1).to_string())
            .param("offset", &offset.to_string());
        let response = self.client.user_playlist_collect(&query).await?;
        Ok(response)
    }

    pub async fn user_cloud(&mut self, limit: usize, offset: usize) -> Result<ApiResponse> {
        let query = self
            .query_with_cookie()
            .param("limit", &limit.max(1).to_string())
            .param("offset", &offset.to_string());
        let response = self.client.user_cloud(&query).await?;
        Ok(response)
    }

    pub async fn cloud_match(
        &mut self,
        uid: &str,
        sid: &str,
        asid: &str,
    ) -> Result<ApiResponse> {
        let query = self
            .query_with_cookie()
            .param("uid", uid)
            .param("sid", sid)
            .param("asid", asid);
        let response = self.client.cloud_match(&query).await?;
        Ok(response)
    }

    pub async fn cloud_upload_song(
        &mut self,
        file_name: &str,
        file_data: Vec<u8>,
        bitrate: &str,
        ext: &str,
        uid: &str,
        song_id: &str,
        song_title: &str,
        artist: &str,
        album: &str,
        stage: Option<&(dyn Fn(ncm_api::CloudUploadStage) + Send + Sync)>,
        progress: Option<std::sync::Arc<dyn Fn(usize, usize) + Send + Sync>>,
    ) -> Result<ApiResponse> {
        let query = self.query_with_cookie();
        let response = self
            .client
            .cloud_upload_song(
                &query,
                file_name,
                file_data,
                bitrate,
                ext,
                uid,
                song_id,
                song_title,
                artist,
                album,
                stage,
                progress,
            )
            .await?;
        Ok(response)
    }

    pub async fn playlist_subscribe(&mut self, id: &str, subscribe: bool) -> Result<ApiResponse> {
        let query = self
            .query_with_cookie()
            .param("id", id)
            .param("t", if subscribe { "1" } else { "0" });
        let response = self.client.playlist_subscribe(&query).await?;
        Ok(response)
    }

    pub async fn user_cloud_del(&mut self, song_id: &str) -> Result<ApiResponse> {
        let query = self.query_with_cookie().param("id", song_id);
        let response = self.client.user_cloud_del(&query).await?;
        Ok(response)
    }

    pub async fn playlist_track_delete(
        &mut self,
        playlist_id: &str,
        track_ids: &[String],
    ) -> Result<ApiResponse> {
        let ids_csv = track_ids.join(",");
        let query = self
            .query_with_cookie()
            .param("id", playlist_id)
            .param("ids", &ids_csv);
        let response = self.client.playlist_track_delete(&query).await?;
        Ok(response)
    }

    pub async fn login_email(&mut self, email: &str, password: &str) -> Result<ApiResponse> {
        let query = Query::new()
            .param("email", email)
            .param("password", password);
        let response = self.client.login(&query).await?;
        self.capture_cookie(&response);
        Ok(response)
    }

    pub async fn captcha_sent(&mut self, phone: &str) -> Result<ApiResponse> {
        let query = Query::new().param("phone", phone);
        let response = self.client.captcha_sent(&query).await?;
        Ok(response)
    }

    pub async fn login_phone_captcha(&mut self, phone: &str, captcha: &str) -> Result<ApiResponse> {
        let query = Query::new().param("phone", phone).param("captcha", captcha);
        let response = self.client.login_cellphone(&query).await?;
        self.capture_cookie(&response);
        Ok(response)
    }

    pub async fn login_qr_key(&mut self) -> Result<ApiResponse> {
        let query = Query::new();
        let response = self.client.login_qr_key(&query).await?;
        Ok(response)
    }

    pub async fn login_qr_create(&mut self, key: &str) -> Result<ApiResponse> {
        let query = Query::new().param("key", key);
        let response = self.client.login_qr_create(&query).await?;
        Ok(response)
    }

    pub async fn login_qr_check(&mut self, key: &str) -> Result<ApiResponse> {
        let query = Query::new().param("key", key);
        let response = self.client.login_qr_check(&query).await?;
        self.capture_cookie(&response);
        Ok(response)
    }

    pub async fn recommend_resource(&mut self) -> Result<ApiResponse> {
        let query = self.query_with_cookie();
        let response = self.client.recommend_resource(&query).await?;
        Ok(response)
    }

    pub async fn recommend_songs(&mut self) -> Result<ApiResponse> {
        let query = self.query_with_cookie();
        let response = self.client.recommend_songs(&query).await?;
        Ok(response)
    }

    pub async fn personalized(&mut self, limit: usize, offset: usize) -> Result<ApiResponse> {
        let limit = limit.max(1).to_string();
        let offset = offset.to_string();
        let query = self
            .query_with_cookie()
            .param("limit", &limit)
            .param("offset", &offset);
        let response = self.client.personalized(&query).await?;
        Ok(response)
    }

    pub async fn top_playlist(&mut self, limit: usize, offset: usize) -> Result<ApiResponse> {
        let limit = limit.max(1).to_string();
        let offset = offset.to_string();
        let query = self
            .query_with_cookie()
            .param("cat", "全部")
            .param("order", "hot")
            .param("limit", &limit)
            .param("offset", &offset);
        let response = self.client.top_playlist(&query).await?;
        Ok(response)
    }

    pub async fn top_playlist_highquality(
        &mut self,
        limit: usize,
        lasttime: i64,
    ) -> Result<ApiResponse> {
        let limit = limit.max(1).to_string();
        let lasttime = lasttime.to_string();
        let query = self
            .query_with_cookie()
            .param("cat", "全部")
            .param("limit", &limit)
            .param("before", &lasttime);
        let response = self.client.top_playlist_highquality(&query).await?;
        Ok(response)
    }

    pub async fn playlist_detail(&mut self, id: &str) -> Result<ApiResponse> {
        let query = self.query_with_cookie().param("id", id).param("n", "100");
        let response = self.client.playlist_detail(&query).await?;
        Ok(response)
    }

    pub async fn playlist_track_all(&mut self, id: &str, limit: usize, offset: usize) -> Result<ApiResponse> {
        let query = self.query_with_cookie()
            .param("id", id)
            .param("limit", &limit.to_string())
            .param("offset", &offset.to_string());
        let response = self.client.playlist_track_all(&query).await?;
        Ok(response)
    }

    pub async fn album(&mut self, id: &str) -> Result<ApiResponse> {
        let query = self.query_with_cookie().param("id", id);
        let response = self.client.album(&query).await?;
        Ok(response)
    }

    pub async fn artist_detail(&mut self, id: &str) -> Result<ApiResponse> {
        let query = self.query_with_cookie().param("id", id);
        let response = self.client.artist_detail(&query).await?;
        Ok(response)
    }

    pub async fn artist_desc(&mut self, id: &str) -> Result<ApiResponse> {
        let query = self.query_with_cookie().param("id", id);
        let response = self.client.artist_desc(&query).await?;
        Ok(response)
    }

    pub async fn artist_top_song(&mut self, id: &str) -> Result<ApiResponse> {
        let query = self.query_with_cookie().param("id", id);
        let response = self.client.artist_top_song(&query).await?;
        Ok(response)
    }

    pub async fn artist_album(
        &mut self,
        id: &str,
        limit: usize,
        offset: usize,
    ) -> Result<ApiResponse> {
        let query = self
            .query_with_cookie()
            .param("id", id)
            .param("limit", &limit.max(1).to_string())
            .param("offset", &offset.to_string());
        let response = self.client.artist_album(&query).await?;
        Ok(response)
    }

    pub async fn artist_sublist(&mut self, limit: usize, offset: usize) -> Result<ApiResponse> {
        let query = self
            .query_with_cookie()
            .param("limit", &limit.max(1).to_string())
            .param("offset", &offset.to_string());
        let response = self.client.artist_sublist(&query).await?;
        Ok(response)
    }

    pub async fn song_detail(&mut self, song_id: &str) -> Result<ApiResponse> {
        let query = self.query_with_cookie().param("ids", song_id);
        let response = self.client.song_detail(&query).await?;
        Ok(response)
    }

    pub async fn lyric(&mut self, song_id: &str) -> Result<ApiResponse> {
        let query = self.query_with_cookie().param("id", song_id);
        let response = self.client.lyric(&query).await?;
        Ok(response)
    }

    pub async fn like_song(&mut self, song_id: &str, like: bool) -> Result<ApiResponse> {
        let query = self
            .query_with_cookie()
            .param("id", song_id)
            .param("like", if like { "true" } else { "false" });
        let response = self.client.like(&query).await?;
        Ok(response)
    }

    pub async fn likelist(&mut self, uid: &str) -> Result<ApiResponse> {
        let query = self.query_with_cookie().param("uid", uid);
        let response = self.client.likelist(&query).await?;
        Ok(response)
    }

    pub async fn song_like_check(&mut self, ids_json: &str) -> Result<ApiResponse> {
        let query = self.query_with_cookie().param("ids", ids_json);
        let response = self.client.song_like_check(&query).await?;
        Ok(response)
    }

    pub async fn song_red_count(&mut self, song_id: &str) -> Result<ApiResponse> {
        let query = self.query_with_cookie().param("id", song_id);
        let response = self.client.song_red_count(&query).await?;
        Ok(response)
    }

    pub async fn song_url(&mut self, song_id: &str) -> Result<ApiResponse> {
        let query = self
            .query_with_cookie()
            .param("id", song_id)
            .param("br", "320000");
        let response = self.client.song_url(&query).await?;
        Ok(response)
    }

    pub async fn song_url_v1(&mut self, song_id: &str, level: &str) -> Result<ApiResponse> {
        let query = self
            .query_with_cookie()
            .param("id", song_id)
            .param("level", level);
        let response = self.client.song_url_v1(&query).await?;
        Ok(response)
    }

    pub async fn song_stream_url_with_quality(
        &mut self,
        song_id: &str,
        level: &str,
    ) -> Result<SongUrlResult> {
        let response = self.song_url_v1(song_id, level).await?;
        if let Some(entry) = response.body.pointer("/data/0") {
            if let Some(url) = entry
                .get("url")
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                let is_free_trial = entry.get("freeTrialInfo").is_some();
                let time_ms = entry
                    .get("time")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let size = entry
                    .get("size")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
let format_type = entry
                    .get("type")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_lowercase())
                    .unwrap_or_else(|| "mp3".to_string());
                eprintln!(
                    "[RECOGNIZE-DEBUG] song_stream_url song_id={song_id} level={level} via=v1 url={url} format={format_type} size={size} trial={is_free_trial}"
                );
                return Ok(SongUrlResult {
                    url: url.to_string(),
                    is_free_trial,
                    time_ms,
                    size,
                    format_type: format_type.clone(),
                });
            }
        }

        // Keep backward compatibility for songs that only expose legacy stream URLs.
        let fallback = self.song_url(song_id).await?;
        if let Some(entry) = fallback.body.pointer("/data/0") {
            if let Some(url) = entry
                .get("url")
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                let is_free_trial = entry.get("freeTrialInfo").is_some();
                let time_ms = entry
                    .get("time")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let size = entry
                    .get("size")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let format_type = entry
                    .get("type")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_lowercase())
                    .unwrap_or_else(|| "mp3".to_string());
                eprintln!(
                    "[RECOGNIZE-DEBUG] song_stream_url song_id={song_id} level={level} via=fallback url={url} format={format_type} size={size} trial={is_free_trial}"
                );
                return Ok(SongUrlResult {
                    url: url.to_string(),
                    is_free_trial,
                    time_ms,
                    size,
                    format_type,
                });
            }
        }

        eprintln!(
            "[RECOGNIZE-DEBUG] song_stream_url song_id={song_id} level={level} NOT_FOUND"
        );
        Err(anyhow!(
            "song stream url not found for id {} at level {}",
            song_id,
            level
        ))
    }

    pub async fn vip_info(&mut self) -> Result<ApiResponse> {
        let query = self.query_with_cookie();
        let response = self.client.vip_info(&query).await?;
        Ok(response)
    }

    pub async fn vip_info_v2(&mut self) -> Result<ApiResponse> {
        let query = self.query_with_cookie();
        let response = self.client.vip_info_v2(&query).await?;
        Ok(response)
    }

    pub async fn user_level(&mut self) -> Result<ApiResponse> {
        let query = self.query_with_cookie();
        let response = self.client.user_level(&query).await?;
        Ok(response)
    }

    pub async fn listen_data_today_song(&mut self) -> Result<ApiResponse> {
        let query = self.query_with_cookie();
        let response = self.client.listen_data_today_song(&query).await?;
        Ok(response)
    }

    pub async fn listen_data_realtime_report(&mut self, period: &str) -> Result<ApiResponse> {
        let mut query = self.query_with_cookie();
        query = query.param("type", period);
        let response = self.client.listen_data_realtime_report(&query).await?;
        Ok(response)
    }

    pub async fn listen_data_year_report(&mut self) -> Result<ApiResponse> {
        let query = self.query_with_cookie();
        let response = self.client.listen_data_year_report(&query).await?;
        Ok(response)
    }

    /// 播放开始上报(桌面客户端 NCBL/PLV 通道) —— cookie 注入 os=pc
    pub async fn scrobble_v1_plv(
        &mut self,
        song_id: &str,
        source: &str,
        source_id: &str,
        total_secs: i64,
        level: &str,
    ) -> Result<ApiResponse> {
        let cookie = self.scrobble_v1_cookie();
        let query = Query::new()
            .cookie(&cookie)
            .param("id", song_id)
            .param("total", &total_secs.to_string())
            .param("source", source)
            .param("sourceid", source_id)
            .param("bitrate", "320")
            .param("level", level);
        let response = self.client.scrobble_v1_plv(&query).await;
        match &response {
            Ok(r) => {
                let code = r.body.get("code").and_then(|v| v.as_i64()).unwrap_or(r.status);
                let file = r.body.get("_fileName").and_then(|v| v.as_str()).unwrap_or("?");
                let ok = code == 200;
                eprintln!(
                    "[scrobble] NCBL PLV {} song_id={} source={} sourceid={} total={}s file={} code={}",
                    if ok { "OK" } else { "FAIL" },
                    song_id, source, source_id, total_secs, file, code
                );
            }
            Err(e) => {
                eprintln!("[scrobble] NCBL PLV ERROR song_id={} err={}", song_id, e);
            }
        }
        response.map_err(|e| anyhow::Error::msg(e.to_string()))
    }

    /// 播放结束上报(桌面客户端 NCBL/PLD 通道) —— cookie 注入 os=pc
    pub async fn scrobble_v1_pld(
        &mut self,
        song_id: &str,
        source: &str,
        source_id: &str,
        played_secs: i64,
        total_secs: i64,
        level: &str,
    ) -> Result<ApiResponse> {
        let cookie = self.scrobble_v1_cookie();
        let query = Query::new()
            .cookie(&cookie)
            .param("id", song_id)
            .param("time", &played_secs.to_string())
            .param("total", &total_secs.to_string())
            .param("source", source)
            .param("sourceid", source_id)
            .param("bitrate", "320")
            .param("level", level);
        let response = self.client.scrobble_v1_pld(&query).await;
        match &response {
            Ok(r) => {
                let code = r.body.get("code").and_then(|v| v.as_i64()).unwrap_or(r.status);
                let file = r.body.get("_fileName").and_then(|v| v.as_str()).unwrap_or("?");
                let ok = code == 200;
                eprintln!(
                    "[scrobble] NCBL PLD {} song_id={} source={} sourceid={} played={}s total={}s file={} code={}",
                    if ok { "OK" } else { "FAIL" },
                    song_id, source, source_id, played_secs, total_secs, file, code
                );
            }
            Err(e) => {
                eprintln!("[scrobble] NCBL PLD ERROR song_id={} err={}", song_id, e);
            }
        }
        response.map_err(|e| anyhow::Error::msg(e.to_string()))
    }

    fn scrobble_v1_cookie(&self) -> String {
        let mut cookie = self.cookie.clone().unwrap_or_default();
        if !cookie.is_empty() {
            cookie.push_str("; os=pc");
        } else {
            cookie.push_str("os=pc");
        }
        cookie
    }

    pub async fn search(
        &mut self,
        keywords: &str,
        search_type: i32,
        limit: usize,
        offset: usize,
    ) -> Result<ApiResponse> {
        let query = self
            .query_with_cookie()
            .param("keywords", keywords)
            .param("type", &search_type.to_string())
            .param("limit", &limit.max(1).to_string())
            .param("offset", &offset.to_string());
        let response = self.client.search(&query).await?;
        Ok(response)
    }

    pub async fn fetch_cover_bytes(&self, url: &str) -> Result<Vec<u8>> {
        let url = url.trim();
        if url.is_empty() {
            return Ok(Vec::new());
        }

        let mut url = url.to_string();
        if url.starts_with("http://") && url.contains("music.126.net") {
            url = format!("https://{}", &url["http://".len()..]);
        }
        if !url.contains("param=") {
            if url.contains('?') {
                url.push_str("&param=500y500");
            } else {
                url.push_str("?param=500y500");
            }
        }

        let response = self
            .http
            .get(&url)
            .timeout(COVER_FETCH_TIMEOUT)
            .send()
            .await?;
        let mut response = response.error_for_status()?;

        if let Some(content_len) = response.content_length() {
            if content_len > MAX_COVER_IMAGE_BYTES as u64 {
                return Err(anyhow!(
                    "cover image exceeds {} byte limit",
                    MAX_COVER_IMAGE_BYTES
                ));
            }
        }

        let mut bytes = Vec::with_capacity(64 * 1024);
        while let Some(chunk) = response.chunk().await? {
            if chunk.is_empty() {
                continue;
            }

            if bytes.len().saturating_add(chunk.len()) > MAX_COVER_IMAGE_BYTES {
                return Err(anyhow!(
                    "cover image exceeds {} byte limit",
                    MAX_COVER_IMAGE_BYTES
                ));
            }

            bytes.extend_from_slice(&chunk);
        }

        let bytes = Ok::<Vec<u8>, anyhow::Error>(bytes)
            .with_context(|| format!("download cover image failed: {}", url))?;

        Ok(bytes)
    }

    fn cover_cache_path_for_url(&self, url: &str) -> Option<PathBuf> {
        let key = url.trim();
        if key.is_empty() {
            return None;
        }

        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        let hash = hasher.finish();
        Some(
            self.cover_cache_dir
                .as_ref()?
                .join(format!("{hash:016x}.img")),
        )
    }

    pub async fn fetch_cover_bytes_cached(&self, url: &str) -> Result<Vec<u8>> {
        let path = self.cover_cache_path_for_url(url);
        if let Some(path) = path.as_ref() {
            if let Ok(bytes) = std::fs::read(path) {
                if !bytes.is_empty() {
                    return Ok(bytes);
                }
            }
        }

        let bytes = self.fetch_cover_bytes(url).await?;
        if !bytes.is_empty() {
            if let Some(path) = path.as_ref() {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(path, &bytes);
            }
        }
        Ok(bytes)
    }

    pub async fn comment_hot(&mut self, song_id: &str, limit: usize, offset: usize) -> Result<ApiResponse> {
        let query = self
            .query_with_cookie()
            .param("id", song_id)
            .param("limit", &limit.to_string())
            .param("offset", &offset.to_string())
            .param("type", "0");
        let response = self.client.comment_hot(&query).await?;
        self.capture_cookie(&response);
        Ok(response)
    }

    pub async fn comment_music(&mut self, song_id: &str, limit: usize, offset: usize) -> Result<ApiResponse> {
        let query = self
            .query_with_cookie()
            .param("id", song_id)
            .param("limit", &limit.to_string())
            .param("offset", &offset.to_string());
        let response = self.client.comment_music(&query).await?;
        self.capture_cookie(&response);
        Ok(response)
    }

    pub async fn comment_like(&mut self, song_id: &str, comment_id: &str, like: bool) -> Result<ApiResponse> {
        let query = self
            .query_with_cookie()
            .param("id", song_id)
            .param("cid", comment_id)
            .param("t", if like { "1" } else { "0" })
            .param("type", "0");
        let response = self.client.comment_like(&query).await?;
        self.capture_cookie(&response);
        Ok(response)
    }

    fn query_with_cookie(&self) -> Query {
        if let Some(cookie) = self.cookie.as_deref() {
            return Query::new().cookie(cookie);
        }
        Query::new()
    }

    fn capture_cookie(&mut self, response: &ApiResponse) {
        if response.cookie.is_empty() {
            return;
        }

        let merged = response.cookie.join("; ");
        self.cookie = Some(merged.clone());
        self.client.set_cookie(merged);
    }
}
