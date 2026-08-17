use crate::data::assets;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// 单个已保存账号的会话记录，key 为用户 uid。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountRecord {
    pub cookie: String,
    pub nickname: Option<String>,
    pub avatar_url: Option<String>,
    pub updated_at: i64,
}

/// 供 UI 展示的账号信息（不暴露 cookie）。
#[derive(Debug, Clone)]
pub struct AccountInfo {
    pub uid: String,
    pub nickname: Option<String>,
    pub avatar_url: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct AccountStore {
    /// uid -> account record
    accounts: HashMap<String, AccountRecord>,
    #[serde(default)]
    last_active_uid: Option<String>,
}

/// 兼容旧版单会话文件 `auth/session.toml`。
#[derive(Debug, Serialize, Deserialize, Default)]
struct LegacySessionRecord {
    cookie: String,
}

/// 读取全部已保存账号（不含 cookie，供列表展示）。
pub fn list_accounts() -> Vec<AccountInfo> {
    let store = load_store();
    store
        .accounts
        .into_iter()
        .map(|(uid, record)| AccountInfo {
            uid,
            nickname: record.nickname,
            avatar_url: record.avatar_url,
            updated_at: record.updated_at,
        })
        .collect()
}

/// 返回指定账号的 cookie。
pub fn account_cookie(uid: &str) -> Option<String> {
    load_store().accounts.get(uid).map(|r| r.cookie.clone())
}

/// 保存（或更新）某个账号的会话，并设为最近登录。
pub fn save_account(
    uid: &str,
    cookie: &str,
    nickname: Option<&str>,
    avatar_url: Option<&str>,
) -> Result<()> {
    let mut store = load_store();
    store.accounts.insert(
        uid.to_string(),
        AccountRecord {
            cookie: cookie.to_string(),
            nickname: nickname.map(str::to_string),
            avatar_url: avatar_url.map(str::to_string),
            updated_at: now_unix(),
        },
    );
    store.last_active_uid = Some(uid.to_string());
    save_store(&store)
}

/// 只更新最近登录标记（不写入/删除账号数据）。
pub fn set_last_active_uid(uid: &str) -> Result<()> {
    let mut store = load_store();
    store.last_active_uid = Some(uid.to_string());
    save_store(&store)
}

/// 移除某个账号的会话。
pub fn remove_account(uid: &str) -> Result<()> {
    let mut store = load_store();
    store.accounts.remove(uid);
    if store.last_active_uid.as_deref() == Some(uid) {
        store.last_active_uid = store.accounts.keys().next().cloned();
    }
    save_store(&store)
}

/// 返回最近活跃账号的 cookie（用于启动自动恢复）。无则 None。
pub fn load_cookie() -> Result<Option<String>> {
    let store = load_store();
    Ok(store
        .last_active_uid
        .as_deref()
        .and_then(|uid| store.accounts.get(uid))
        .map(|r| r.cookie.clone())
        .or_else(|| migrate_legacy_cookie()))
}

/// 把旧的单会话 `auth/session.toml` 并入账号存储（无 last_active 时作为账号）。
/// 仅返回迁移出的 cookie，不负责写入账号（调用方登录后自会 save_account）。
fn migrate_legacy_cookie() -> Option<String> {
    let path = legacy_session_path();
    if !path.is_file() {
        return None;
    }
    let raw = fs::read_to_string(&path).ok()?;
    let record: LegacySessionRecord = toml::from_str(&raw).unwrap_or_default();
    let cookie = record.cookie.trim().to_string();
    if cookie.is_empty() {
        return None;
    }
    // 迁移后删除旧文件，避免重复迁移。
    let _ = fs::remove_file(&path);
    Some(cookie)
}

/// 旧的单会话 cookie 已不再单独写入，兼容占位（保留 API 以免遗留调用方编译失败）。
pub fn save_cookie(_cookie: &str) -> Result<()> {
    Ok(())
}

/// 不再使用单会话 clear（账号存储由 remove_account 管理）。兼容占位。
pub fn clear_cookie() -> Result<()> {
    Ok(())
}

fn load_store() -> AccountStore {
    let path = accounts_path();
    if !path.is_file() {
        return AccountStore::default();
    }
    let raw = match fs::read_to_string(&path) {
        Ok(r) => r,
        Err(_) => return AccountStore::default(),
    };
    toml::from_str(&raw).unwrap_or_default()
}

fn save_store(store: &AccountStore) -> Result<()> {
    let path = accounts_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("mkdir {}", parent.display()))?;
    }
    let raw = toml::to_string_pretty(store).unwrap_or_default();
    fs::write(&path, raw).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

fn accounts_path() -> PathBuf {
    assets::resolve_asset_path(Path::new("auth/accounts.toml"))
}

fn legacy_session_path() -> PathBuf {
    assets::resolve_asset_path(Path::new("auth/session.toml"))
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_secs() as i64)
        .unwrap_or_default()
}