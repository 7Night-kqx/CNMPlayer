use super::Query;
use crate::error::{NcmError, Result};
/// 云盘上传歌曲（客户端直传流程）
/// 对应 Node.js module/cloud_upload_token.js + cloud_upload_complete.js
///
/// 流程: 检查 -> (需要上传则) 申请 token -> NOS 直传 -> 提交云盘信息 -> 发布。
/// 文件二进制由调用者负责读取并传入（纯库不读文件系统）。
use crate::request::{ApiClient, ApiResponse};
use md5::{Digest, Md5};

/// 云盘上传流程阶段（供调用方展示进度）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudUploadStage {
    Checking,
    Allocating,
    Uploading,
    Info,
    Pub,
    Matching,
}

/// 从上传/发布响应中提取云盘条目的真实歌曲 ID。
/// songId 可能存在于 `/privateCloud/songId`（嵌套）或顶层 `/songId`，
/// 且可能是字符串或数字。check 步骤返回的 songId 是文件哈希，不应拿来作为云盘 ID。
fn extract_cloud_song_id(body: &serde_json::Value) -> Option<String> {
    for path in ["/privateCloud/songId", "/songId"] {
        if let Some(v) = body.pointer(path) {
            let id = match v {
                serde_json::Value::String(s) => Some(s.clone()),
                serde_json::Value::Number(n) => Some(n.to_string()),
                _ => None,
            };
            if let Some(s) = id {
                if !s.is_empty() {
                    return Some(s);
                }
            }
        }
    }
    None
}

impl ApiClient {
    /// 上传歌曲到音乐云盘
    ///
    /// 参数:
    /// - `file_name`: 原始文件名（如 "song.mp3"）
    /// - `file_data`: 音频文件的完整二进制数据
    /// - `bitrate`: 码率（如 "320000"；用于上传检查去重）
    /// - `ext`: 文件扩展名（如 "mp3" / "flac"）
    /// - `uid`: 当前登录用户 ID（用于上传后匹配纠正；可为空则跳过匹配）
    /// - `song_id`: 匹配到的在线歌曲 ID（用于上传后 `/api/cloud/user/song/match` 纠正，可为空）
    /// - `song_title` / `artist` / `album`: 提交到云盘的歌曲信息
    /// - `stage`: 阶段回调（同步调用，不跨 await 持有）
    /// - `progress`: 字节进度回调 `(已发送, 总量)`，用于 NOS 直传流式上报（`Arc<dyn Fn>`，流闭包逐块克隆调用）
    ///
    /// 若上传检查返回 `needUpload=false`（文件已存在于云盘），跳过 NOS 直传，
    /// 直接进入信息提交与发布步骤。
    pub async fn cloud_upload_song(
        &self,
        query: &Query,
        file_name: &str,
        file_data: Vec<u8>,
        bitrate: &str,
        ext: &str,
        uid: &str,
        song_id: &str,
        song_title: &str,
        artist: &str,
        album: &str,
        stage: Option<&(dyn Fn(CloudUploadStage) + Send + Sync)>,
        progress: Option<std::sync::Arc<dyn Fn(usize, usize) + Send + Sync>>,
    ) -> Result<ApiResponse> {
        let md5 = hex::encode(Md5::digest(&file_data));
        let file_size = file_data.len().to_string();

        // Step 1: 上传检查
        if let Some(f) = stage {
            f(CloudUploadStage::Checking);
        }
        let mut check_query = query.clone();
        check_query.params.clear();
        let check_query = check_query
            .param("bitrate", bitrate)
            .param("ext", ext)
            .param("fileSize", &file_size)
            .param("md5", &md5)
            .param("songId", "0");
        let check_res = self.cloud_upload_token_check(&check_query).await?;
        let check_body = &check_res.body;
        eprintln!("[cloud_upload] check status={} body={}", check_res.status, check_body);
        let need_upload = check_body["needUpload"].as_bool().unwrap_or(true);
        let check_song_id = check_body["songId"].as_str().unwrap_or_default().to_string();

        // Step 2: 申请 token（无论是否直传都需要 resourceId 提交信息）
        if let Some(f) = stage {
            f(CloudUploadStage::Allocating);
        }
        let mut alloc_query = query.clone();
        alloc_query.params.clear();
        let alloc_query = alloc_query.param("md5", &md5).param("filename", file_name);
        let alloc_res = self.cloud_upload_token_alloc(&alloc_query).await?;
        let result = &alloc_res.body["result"];
        eprintln!("[cloud_upload] alloc status={} body={}", alloc_res.status, alloc_res.body);
        let object_key_raw = result["objectKey"].as_str().unwrap_or_default();
        let object_key = object_key_raw.replace('/', "%2F");
        let token = result["token"].as_str().unwrap_or_default().to_string();
        let resource_id = match &result["resourceId"] {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Number(n) => n.to_string(),
            _ => String::new(),
        };
        eprintln!("[cloud_upload] resourceId={} objectKey={}", resource_id, object_key_raw);

        // Step 2b: 需要上传时，LBS 解析上传服务器地址后直传 NOS（分块流式，逐块上报字节进度）
        if need_upload {
            if let Some(f) = stage {
                f(CloudUploadStage::Uploading);
            }
            if object_key.is_empty() || token.is_empty() {
                return Err(NcmError::Unknown("上传 token 分配失败".to_string()));
            }

            let bucket = "jd-musicrep-privatecloud-audio-public";
            let mut upload_host = "https://nosup-hz1.127.net".to_string();
            let lbs_url = format!(
                "https://wanproxy.127.net/lbs?version=1.0&bucketname={}",
                bucket
            );
            if let Ok(lbs_res) = self.client.get(&lbs_url).send().await {
                if let Ok(lbs_body) = lbs_res.json::<serde_json::Value>().await {
                    if let Some(lbs_host) = lbs_body["upload"][0].as_str() {
                        if !lbs_host.is_empty() {
                            upload_host = if lbs_host.starts_with("http://")
                                || lbs_host.starts_with("https://")
                            {
                                lbs_host.to_string()
                            } else {
                                format!("https://{}", lbs_host)
                            };
                        }
                    }
                }
            }

            let upload_url = format!(
                "{}/{}/{}?offset=0&complete=true&version=1.0",
                upload_host, bucket, object_key
            );
            eprintln!("[cloud_upload] upload_host={} objectKey={} upload_url={}", upload_host, object_key, upload_url);

            let chunk_size = 64 * 1024;
            let total = file_data.len();
            let stream = futures_util::stream::unfold((file_data, 0usize), move |(data, pos)| {
                let progress = progress.clone();
                async move {
                    if pos >= data.len() {
                        None
                    } else {
                        let end = (pos + chunk_size).min(data.len());
                        let chunk = data[pos..end].to_vec();
                        if let Some(p) = progress.as_ref() {
                            p(end, total);
                        }
                        Some((
                            Ok::<_, std::io::Error>(bytes::Bytes::from(chunk)),
                            (data, end),
                        ))
                    }
                }
            });
            let body = reqwest::Body::wrap_stream(stream);

            let put_res = self
                .client
                .post(&upload_url)
                .header("x-nos-token", &token)
                .header("Content-MD5", &md5)
                .header("Content-Type", "audio/mpeg")
                .header("Content-Length", total.to_string())
                .body(body)
                .send()
                .await
                .map_err(NcmError::Http)?;

            if !put_res.status().is_success() {
                let put_status = put_res.status();
                let put_body = put_res.text().await.unwrap_or_default();
                eprintln!("[cloud_upload] nos POST failed status={} body={}", put_status, put_body);
                return Err(NcmError::Unknown(format!(
                    "文件直传失败: HTTP {}\n{}",
                    put_status,
                    put_body
                )));
            }
            eprintln!("[cloud_upload] nos POST ok");
        }

        // Step 3: 提交云盘信息（songid 取上传检查返回的自动匹配 ID，非手动匹配 ID）
        if let Some(f) = stage {
            f(CloudUploadStage::Info);
        }
        let effective_song_id = if check_song_id.is_empty() {
            song_id.to_string()
        } else {
            check_song_id
        };
        let mut complete_query = query.clone();
        complete_query.params.clear();
        let complete_query = complete_query
            .param("md5", &md5)
            .param("songId", &effective_song_id)
            .param("filename", file_name)
            .param("song", song_title)
            .param("artist", artist)
            .param("album", album)
            .param("bitrate", bitrate)
            .param("resourceId", &resource_id);
        let info_res = self.cloud_upload_complete_info(&complete_query).await?;
        eprintln!("[cloud_upload] info status={} body={}", info_res.status, info_res.body);
        let info_code = info_res.body["code"].as_i64().unwrap_or(-1);
        if info_code != 200 && info_code != 201 {
            return Err(NcmError::Unknown(format!(
                "云盘信息提交失败: code={} msg={}",
                info_code,
                info_res.body["message"].as_str().unwrap_or_default()
            )));
        }

        // Step 4: 发布（songid 以信息提交返回的为准，缺失时回退输入值）
        if let Some(f) = stage {
            f(CloudUploadStage::Pub);
        }
        let final_song_id = info_res.body["songId"]
            .as_str()
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or(effective_song_id);
        let mut pub_query = query.clone();
        pub_query.params.clear();
        let pub_query = pub_query.param("songId", &final_song_id);
        let pub_res = self.cloud_upload_complete_pub(&pub_query).await?;
        eprintln!("[cloud_upload] pub status={} body={}", pub_res.status, pub_res.body);

        // Step 5: 手动匹配纠正（best-effort，失败不影响已上传结果）
        if !song_id.trim().is_empty() && !uid.trim().is_empty() {
            if let Some(f) = stage {
                f(CloudUploadStage::Matching);
            }
            // 云盘条目的真实 ID 取自 pub/info 响应的 privateCloud.songId（数字 ID）；
            // Step 1 check 返回的 songId 是文件哈希，不是有效云盘 ID，不能用作 sid。
            let cloud_song_id = extract_cloud_song_id(&pub_res.body)
                .or_else(|| extract_cloud_song_id(&info_res.body))
                .filter(|s| !s.is_empty())
                .unwrap_or(final_song_id.clone());
            eprintln!(
                "[cloud_upload] match using sid={} asid={}",
                cloud_song_id, song_id
            );
            let mut match_query = query.clone();
            match_query.params.clear();
            let match_query = match_query
                .param("uid", uid)
                .param("sid", &cloud_song_id)
                .param("asid", song_id);
            match self.cloud_match(&match_query).await {
                Ok(match_res) => eprintln!(
                    "[cloud_upload] match status={} body={}",
                    match_res.status, match_res.body
                ),
                Err(err) => eprintln!("[cloud_upload] match failed: {}", err),
            }
        }

        Ok(ApiResponse {
            status: pub_res.status,
            body: pub_res.body,
            cookie: pub_res.cookie,
        })
    }
}
