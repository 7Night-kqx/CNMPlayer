use super::Query;
use crate::error::{NcmError, Result};
use crate::request::{ApiClient, ApiResponse};
use crate::util::ncbl::{
    build_cookie_str, build_file_name, build_meta_json, build_pld, build_plv, build_records,
    encrypt_ncbl, extract_context_with, NcblCtx, NcblSong, NcblSource,
};
use reqwest::header::{ACCEPT_ENCODING, ACCEPT_LANGUAGE, COOKIE, REFERER, USER_AGENT};
use serde_json::json;
use std::sync::atomic::{AtomicU32, Ordering};

/// 上传文件名序列号(进程内递增)
static NCBL_SEQ: AtomicU32 = AtomicU32::new(0);

impl ApiClient {
    /// 解析查询参数到歌曲/来源结构
    fn ncbl_song_source(&self, query: &Query) -> (NcblSong, NcblSource) {
        let id = query.get_or("id", "0");
        let total = query
            .get("total")
            .or_else(|| query.get("time"))
            .unwrap_or("0")
            .parse::<u64>()
            .unwrap_or(0);
        let bitrate = query.get_or("bitrate", "320").parse::<u32>().unwrap_or(320);
        let level = query.get_or("level", "exhigh");
        let source_id = {
            let v = query.get_or("sourceid", "");
            if v.is_empty() { query.get_or("sourceId", "") } else { v }
        };
        let source_id = if source_id.is_empty() { id.clone() } else { source_id };
        let source = query.get_or("source", "list");

        let ctx = self.ncbl_ctx(query);
        let song = NcblSong {
            id: id.clone(),
            bitrate,
            level: level.to_string(),
            time: total,
            vip_type: ctx.auth.vip_type.clone(),
        };
        let src = NcblSource {
            id: source_id,
            ty: "track".to_string(),
            name: source,
        };
        (song, src)
    }

    /// 从查询 cookie 提取设备/认证上下文,并用持久设备身份覆盖 deviceId/model 等
    fn ncbl_ctx(&self, query: &Query) -> NcblCtx {
        let cookie = query
            .cookie
            .as_deref()
            .or(self.cookie.as_deref())
            .unwrap_or("");
        extract_context_with(cookie, self.device.as_ref())
    }

    /// 上传一条 NCBL 加密记录(PLV 或 PLD)
    async fn ncbl_upload(&self, ctx: &NcblCtx, records: &[(u64, &str, String)]) -> Result<ApiResponse> {
        let meta = build_meta_json(ctx);
        let body = build_records(records).into_bytes();
        let payload = encrypt_ncbl(&meta, &body);
        if payload.is_empty() {
            return Err(NcmError::Crypto("ncbl encrypt failed".to_string()));
        }

        let seq = NCBL_SEQ.fetch_add(1, Ordering::Relaxed);
        let file_name = build_file_name(seq);
        let part = reqwest::multipart::Part::bytes(payload.clone())
            .file_name(file_name.clone())
            .mime_str("multipart/form-data")
            .map_err(|e| NcmError::Unknown(format!("mime error: {e}")))?;
        let form = reqwest::multipart::Form::new().part("file", part);

        let ua = format!(
            "Mozilla/5.0 (Windows NT 10.0; WOW64) AppleWebKit/537.36 (KHTML, like Gecko) Safari/537.36 Chrome/91.0.4472.164 NeteaseMusicDesktop/{}",
            ctx.app.version
        );
        let cookie_str = build_cookie_str(ctx);
        let url = "https://clientlog3.music.163.com/api/clientlog/encrypt/upload?multiupload=true";

        eprintln!(
            "[ncbl] upload file={} deviceId={} model={} NMTID={} os={} osver={}",
            file_name,
            ctx.device.id,
            ctx.device.model,
            ctx.device.ti,
            ctx.device.system_type,
            ctx.device.system_version
        );

        let resp = self
            .client
            .post(url)
            .multipart(form)
            .header(REFERER, "https://music.163.com/di")
            .header(USER_AGENT, ua)
            .header(ACCEPT_ENCODING, "gzip, deflate")
            .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.8")
            .header(COOKIE, cookie_str)
            .send()
            .await?;

        let status = resp.status().as_u16() as i64;
        let body: serde_json::Value = resp.json().await.unwrap_or(serde_json::Value::Null);

        // 成功判定: code==200 且 data.successfiles 含文件名
        let success = body.get("code").and_then(|v| v.as_i64()) == Some(200)
            && body
                .get("data")
                .and_then(|d| d.get("successfiles"))
                .and_then(|f| f.as_array())
                .map(|arr| arr.iter().any(|v| v.as_str() == Some(&file_name)))
                .unwrap_or(false);

        if !success {
            eprintln!(
                "[ncbl] upload FAIL file={} status={} code={:?} body={}",
                file_name,
                status,
                body.get("code").and_then(|v| v.as_i64()),
                body
            );
        }

        let mut resp_body = body;
        resp_body["_fileName"] = json!(file_name);
        Ok(ApiResponse {
            status,
            body: resp_body,
            cookie: vec![],
        })
    }

    /// 播放开始上报: PLV (桌面客户端格式)
    /// 参数: id, total, sourceid/sourceId, source, bitrate, level
    pub async fn scrobble_v1_plv(&self, query: &Query) -> Result<ApiResponse> {
        let (song, source) = self.ncbl_song_source(query);
        let ctx = self.ncbl_ctx(query);
        let ts = chrono::Utc::now().timestamp();
        let record = build_plv(&ctx, &song, &source);
        let records = vec![(ts as u64, "_plv", record)];
        self.ncbl_upload(&ctx, &records).await
    }

    /// 播放结束上报: PLD (桌面客户端格式)
    /// 参数: id, time(实际播放秒), total, sourceid/sourceId, source, bitrate, level
    pub async fn scrobble_v1_pld(&self, query: &Query) -> Result<ApiResponse> {
        let played = query.get_or("time", "0").parse::<u64>().unwrap_or(0);
        let (song, source) = self.ncbl_song_source(query);
        let ctx = self.ncbl_ctx(query);
        let ts = chrono::Utc::now().timestamp();
        let record = build_pld(&ctx, &song, &source, played);
        let records = vec![(ts as u64, "_pld", record)];
        self.ncbl_upload(&ctx, &records).await
    }
}