use super::Query;
use crate::error::Result;
use crate::request::{ApiClient, ApiResponse, CryptoType};
use crate::util::config::choose_user_agent;
use serde_json::json;

impl ApiClient {
    /// 听歌打卡
    /// 对应 /api/feedback/weblog
    pub async fn scrobble(&self, query: &Query) -> Result<ApiResponse> {
        let source = query.get_or("source", "list");
        let source_id = query.get_or("sourceid", "");
        let end = query.get_or("end", "playend");
        let time = query.get_or("time", "0").parse::<i64>().unwrap_or(0);
        let domain = query.domain.as_deref().unwrap_or("https://clientlog.music.163.com");
        let data = json!({
            "logs": serde_json::to_string(&json!([{
                "action": "play",
                "json": {
                    "download": 0,
                    "end": end,
                    "id": query.get_or("id", "0"),
                    "sourceId": source_id,
                    "time": time,
                    "type": "song",
                    "wifi": 0,
                    "source": source,
                    "mainsite": "1",
                    "mainsiteWeb": "1",
                    "content": format!("id={}", source_id),
                }
            }])).unwrap_or_default()
        });
        let mut q = query.clone();
        q.domain = Some(domain.to_string());
        q.ua = Some(choose_user_agent("eapi", "mac").to_string());
        self.request(
            "/api/feedback/weblog",
            data,
            q.to_option(CryptoType::Eapi),
        )
        .await
    }

    /// 播放开始上报 → 进「最近播放」
    pub async fn scrobble_startplay(&self, query: &Query) -> Result<ApiResponse> {
        let _source = query.get_or("source", "list");
        let source_id = query.get_or("sourceid", "");
        let domain = query.domain.as_deref().unwrap_or("https://clientlog.music.163.com");
        let data = json!({
            "logs": serde_json::to_string(&json!([{
                "action": "startplay",
                "json": {
                    "id": query.get_or("id", "0"),
                    "type": "song",
                    "mainsite": "1",
                    "mainsiteWeb": "1",
                    "content": format!("id={}", source_id),
                }
            }])).unwrap_or_default()
        });
        let mut q = query.clone();
        q.domain = Some(domain.to_string());
        q.ua = Some(choose_user_agent("eapi", "mac").to_string());
        self.request(
            "/api/feedback/weblog",
            data,
            q.to_option(CryptoType::Eapi),
        )
        .await
    }
}
