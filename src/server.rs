//! Phosphor 服务器客户端：账号登录/注册、会话保存、检查更新与下载更新包。
//! 服务器地址配置在 Config/server.json，账号会话保存在 Config/account.json。

use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use reqwest::blocking::Client;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::config;

/// 开源版本不内置任何服务器地址。
/// 需要账号登录 / 检查更新时，请设置环境变量 `PHOSPHOR_SERVER_URL`，
/// 或在 `Config/server.json` 中填写 `"url": "https://your-server.example"`。
pub const DEFAULT_SERVER_URL: &str = "";

#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub url: String,
}

#[derive(Clone, Debug)]
pub struct Account {
    pub username: String,
    pub token: String,
    pub expires_at: i64,
    pub server_url: String,
}

#[derive(Clone, Debug)]
pub struct UpdateInfo {
    pub version: String,
    pub notes: String,
    pub size: i64,
    pub sha256: String,
    pub mandatory: bool,
    pub download_url: String,
}

#[derive(Clone, Debug)]
pub struct UpdateCheck {
    pub current: String,
    pub update_available: bool,
    pub latest: Option<UpdateInfo>,
}

#[derive(Clone, Debug)]
pub struct ServerError {
    pub message: String,
    pub status: Option<u16>,
    pub code: Option<String>,
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl ServerError {
    fn local(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: None,
            code: None,
        }
    }

    pub fn is_unauthorized(&self) -> bool {
        self.status == Some(401)
            || self
                .code
                .as_deref()
                .map(|c| c == "unauthorized")
                .unwrap_or(false)
    }
}

fn normalize_url(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}

fn server_config_path() -> Option<PathBuf> {
    config::config_dir().map(|d| d.join("server.json"))
}

fn account_path() -> Option<PathBuf> {
    config::config_dir().map(|d| d.join("account.json"))
}

/// 首次启动时生成 Config/server.json（不覆盖已有文件）
pub fn ensure_default_config() -> std::io::Result<()> {
    let dir = config::ensure_config_dir()?;
    let file = dir.join("server.json");
    if !file.exists() {
        let body = json!({
            "url": DEFAULT_SERVER_URL,
        });
        fs::write(&file, serde_json::to_string_pretty(&body).unwrap_or_default())?;
    }
    Ok(())
}

/// 读取服务器配置：环境变量 PHOSPHOR_SERVER_URL > Config/server.json > 空地址（未配置）
pub fn load_config() -> ServerConfig {
    if let Ok(url) = std::env::var("PHOSPHOR_SERVER_URL") {
        let url = normalize_url(&url);
        if !url.is_empty() {
            return ServerConfig { url };
        }
    }
    if let Some(path) = server_config_path() {
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(v) = serde_json::from_str::<Value>(&text) {
                if let Some(url) = v.get("url").and_then(Value::as_str) {
                    let url = normalize_url(url);
                    if !url.is_empty() {
                        return ServerConfig { url };
                    }
                }
            }
        }
    }
    ServerConfig {
        url: DEFAULT_SERVER_URL.to_string(),
    }
}

/// 读取本机保存的登录会话；如果配置文件里的服务器地址已经变了，旧会话作废
pub fn load_account(cfg: &ServerConfig) -> Option<Account> {
    let path = account_path()?;
    let text = fs::read_to_string(path).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let username = v.get("username")?.as_str()?.to_string();
    let token = v.get("token")?.as_str()?.to_string();
    let server_url = normalize_url(v.get("server_url")?.as_str()?);
    let expires_at = v.get("expires_at").and_then(Value::as_i64).unwrap_or(0);
    if username.is_empty() || token.is_empty() || server_url != normalize_url(&cfg.url) {
        return None;
    }
    Some(Account {
        username,
        token,
        expires_at,
        server_url,
    })
}

pub fn save_account(account: &Account) -> Result<(), ServerError> {
    let path = account_path()
        .ok_or_else(|| ServerError::local("找不到 Config 目录，无法保存登录状态"))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| ServerError::local(format!("创建配置目录失败：{e}")))?;
    }
    let body = json!({
        "username": account.username,
        "token": account.token,
        "expires_at": account.expires_at,
        "server_url": account.server_url,
    });
    fs::write(
        &path,
        serde_json::to_string_pretty(&body).unwrap_or_default(),
    )
    .map_err(|e| ServerError::local(format!("保存登录状态失败：{e}")))
}

pub fn clear_account() {
    if let Some(path) = account_path() {
        let _ = fs::remove_file(path);
    }
}

fn http_client() -> Result<Client, ServerError> {
    Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|e| ServerError::local(format!("创建 HTTP 客户端失败：{e}")))
}

fn parse_error(status: u16, body: &str) -> ServerError {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        let message = v
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format_api_fallback(status));
        let code = v.get("code").and_then(Value::as_str).map(str::to_string);
        return ServerError {
            message,
            status: Some(status),
            code,
        };
    }
    ServerError {
        message: format!("{}（HTTP {status}）", format_api_fallback(status)),
        status: Some(status),
        code: None,
    }
}

fn format_api_fallback(status: u16) -> String {
    match status {
        400 => "请求参数不正确".to_string(),
        401 => "未登录或登录已过期".to_string(),
        404 => "请求的接口或资源不存在".to_string(),
        409 => "数据冲突".to_string(),
        500 => "服务器内部出错".to_string(),
        _ => format!("服务器返回错误（HTTP {status}）"),
    }
}

fn read_json(resp: reqwest::blocking::Response) -> Result<Value, ServerError> {
    let status = resp.status().as_u16();
    let text = resp
        .text()
        .map_err(|e| ServerError::local(format!("读取服务器响应失败：{e}")))?;
    if !(200..300).contains(&status) {
        return Err(parse_error(status, &text));
    }
    serde_json::from_str::<Value>(&text)
        .map_err(|e| ServerError::local(format!("服务器返回了无效 JSON：{e}")))
}

fn net_error(e: reqwest::Error) -> ServerError {
    if e.is_timeout() {
        ServerError::local("连接服务器超时，请检查服务器地址和网络")
    } else if e.is_connect() {
        ServerError::local("无法连接到服务器，请确认服务器已启动且地址正确")
    } else {
        ServerError::local(format!("网络请求失败：{e}"))
    }
}

fn account_from_value(v: &Value, server_url: &str) -> Result<Account, ServerError> {
    let token = v
        .get("token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ServerError::local("服务器响应缺少 token"))?
        .to_string();
    let username = v
        .get("username")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let expires_at = v.get("expires_at").and_then(Value::as_i64).unwrap_or(0);
    Ok(Account {
        username,
        token,
        expires_at,
        server_url: normalize_url(server_url),
    })
}

fn require_server_url(url: &str) -> Result<(), ServerError> {
    if normalize_url(url).is_empty() {
        return Err(ServerError::local(
            "尚未配置服务器地址：请设置环境变量 PHOSPHOR_SERVER_URL，或在 Config/server.json 中填写 url",
        ));
    }
    Ok(())
}

fn auth_request(
    cfg: &ServerConfig,
    endpoint: &str,
    username: &str,
    password: &str,
) -> Result<Account, ServerError> {
    require_server_url(&cfg.url)?;
    let url = format!("{}/api/{}", normalize_url(&cfg.url), endpoint);
    let client = http_client()?;
    let resp = client
        .post(&url)
        .json(&json!({
            "username": username.trim(),
            "password": password,
        }))
        .send()
        .map_err(net_error)?;
    let v = read_json(resp)?;
    account_from_value(&v, &cfg.url)
}

pub fn register(
    cfg: &ServerConfig,
    username: &str,
    password: &str,
) -> Result<Account, ServerError> {
    auth_request(cfg, "register", username, password)
}

pub fn login(
    cfg: &ServerConfig,
    username: &str,
    password: &str,
) -> Result<Account, ServerError> {
    auth_request(cfg, "login", username, password)
}

pub fn logout(account: &Account) -> Result<(), ServerError> {
    require_server_url(&account.server_url)?;
    let url = format!("{}/api/logout", normalize_url(&account.server_url));
    let client = http_client()?;
    let resp = client
        .post(&url)
        .bearer_auth(&account.token)
        .send()
        .map_err(net_error)?;
    let _ = read_json(resp)?;
    Ok(())
}

pub fn check_update(account: &Account, current_version: &str) -> Result<UpdateCheck, ServerError> {
    require_server_url(&account.server_url)?;
    let url = format!(
        "{}/api/updates/latest",
        normalize_url(&account.server_url)
    );
    let client = http_client()?;
    let resp = client
        .get(&url)
        .query(&[
            ("channel", "stable".to_string()),
            ("current", current_version.trim().to_string()),
        ])
        .bearer_auth(&account.token)
        .send()
        .map_err(net_error)?;
    let v = read_json(resp)?;
    let current = v
        .get("current")
        .and_then(Value::as_str)
        .unwrap_or(current_version)
        .to_string();
    let update_available = v
        .get("update_available")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let latest = v
        .get("latest")
        .filter(|x| x.is_object())
        .map(|x| update_info_from_value(x))
        .transpose()?;
    Ok(UpdateCheck {
        current,
        update_available,
        latest,
    })
}

fn update_info_from_value(v: &Value) -> Result<UpdateInfo, ServerError> {
    let field = |key: &str| -> Result<String, ServerError> {
        v.get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| ServerError::local(format!("更新信息缺少字段 {key}")))
    };
    let download_url = field("download_url")?;
    Ok(UpdateInfo {
        version: field("version")?,
        notes: v.get("notes").and_then(Value::as_str).unwrap_or("").to_string(),
        size: v.get("size").and_then(Value::as_i64).unwrap_or(0),
        sha256: field("sha256")?,
        mandatory: v.get("mandatory").and_then(Value::as_bool).unwrap_or(false),
        download_url,
    })
}

fn join_url(base: &str, path: &str) -> String {
    if path.starts_with("http://") || path.starts_with("https://") {
        path.to_string()
    } else {
        format!("{}/{}", normalize_url(base), path.trim_start_matches('/'))
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// 下载更新包到 Config/updates/，校验 sha256 后返回保存路径
pub fn download_update(
    account: &Account,
    info: &UpdateInfo,
    dest_dir: &std::path::Path,
) -> Result<PathBuf, ServerError> {
    let url = join_url(&account.server_url, &info.download_url);
    require_server_url(&url)?;
    let client = Client::builder()
        .timeout(Duration::from_secs(180))
        .build()
        .map_err(|e| ServerError::local(format!("创建 HTTP 客户端失败：{e}")))?;
    let resp = client
        .get(&url)
        .bearer_auth(&account.token)
        .send()
        .map_err(net_error)?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let text = resp.text().unwrap_or_default();
        return Err(parse_error(status, &text));
    }
    let bytes = resp
        .bytes()
        .map_err(|e| ServerError::local(format!("下载更新包失败：{e}")))?;
    let actual = sha256_hex(&bytes);
    if !info.sha256.eq_ignore_ascii_case(&actual) {
        return Err(ServerError::local(format!(
            "更新包校验失败：sha256 不匹配（期望 {}，实际 {}）",
            info.sha256, actual
        )));
    }
    fs::create_dir_all(dest_dir)
        .map_err(|e| ServerError::local(format!("创建更新目录失败：{e}")))?;
    let path = dest_dir.join(format!("Phosphor-v{}.exe", info.version));
    fs::write(&path, &bytes).map_err(|e| ServerError::local(format!("写入更新文件失败：{e}")))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_and_join_urls() {
        assert_eq!(normalize_url(" http://a:1/ "), "http://a:1");
        assert_eq!(
            join_url("http://a:1/", "/api/updates/download/0.2.0?channel=stable"),
            "http://a:1/api/updates/download/0.2.0?channel=stable"
        );
        assert_eq!(
            join_url("http://a:1", "https://cdn.example/x.exe"),
            "https://cdn.example/x.exe"
        );
    }

    #[test]
    fn sha256_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn parses_update_response_fields() {
        let v = json!({
            "ok": true,
            "current": "0.1.0",
            "channel": "stable",
            "update_available": true,
            "latest": {
                "channel": "stable",
                "version": "0.2.0",
                "notes": "新模块",
                "size": 123,
                "sha256": "abcd",
                "mandatory": false,
                "published_at": 1700000000,
                "download_url": "/api/updates/download/0.2.0?channel=stable"
            }
        });
        let latest = update_info_from_value(v.get("latest").unwrap()).unwrap();
        assert_eq!(latest.version, "0.2.0");
        assert_eq!(latest.notes, "新模块");
        assert_eq!(latest.size, 123);
        assert!(!latest.mandatory);
    }

    #[test]
    fn empty_server_url_is_rejected_without_network() {
        let err = auth_request(
            &ServerConfig { url: String::new() },
            "login",
            "user",
            "password",
        )
        .unwrap_err();
        assert!(err.message.contains("尚未配置服务器地址"));
        assert!(err.message.contains("PHOSPHOR_SERVER_URL"));
        assert!(require_server_url("   ").is_err());
        assert!(require_server_url("http://127.0.0.1:7878").is_ok());
    }

    #[test]
    fn parse_error_uses_server_json_message() {
        let err = parse_error(401, r#"{"ok":false,"code":"unauthorized","error":"登录已过期"}"#);
        assert_eq!(err.message, "登录已过期");
        assert!(err.is_unauthorized());
    }
}
