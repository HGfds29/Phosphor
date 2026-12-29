//! Phosphor 服务器客户端：账号登录/注册、会话保存、检查更新与下载更新包。
//! 服务器地址配置在 Config/server.json，账号会话保存在 Config/account.json。

use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::blocking::Client;
use serde_json::{Value, json};

use crate::achievements::Stats;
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

impl Account {
    /// expires_at 为 0 视为不限期；否则必须晚于当前时间
    pub fn is_valid(&self) -> bool {
        self.expires_at == 0 || self.expires_at > now_unix_secs()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HealthInfo {
    pub name: String,
    pub version: String,
}

#[derive(Clone, Debug)]
pub struct RemoteOnlineMenu {
    pub md5: String,
    pub config: Value,
}

#[derive(Clone, Debug)]
pub struct AchievementSync {
    pub username: String,
    pub score: u64,
    pub badges: u32,
    pub total_badges: u32,
    pub modules: u32,
    pub total_runs: u64,
    pub rank: u64,
    pub total_players: u64,
}

#[derive(Clone, Debug)]
pub struct LeaderboardEntry {
    pub rank: u64,
    pub username: String,
    pub score: u64,
    pub badges: u32,
    pub modules: u32,
    pub total_runs: u64,
}

#[derive(Clone, Debug)]
pub struct Leaderboard {
    pub total_players: u64,
    pub entries: Vec<LeaderboardEntry>,
    pub me: Option<LeaderboardEntry>,
}

#[derive(Clone, Debug)]
pub struct CrashReceipt {
    pub id: u64,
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
    if expires_at > 0 && expires_at <= now_unix_secs() {
        return None;
    }
    Some(Account {
        username,
        token,
        expires_at,
        server_url,
    })
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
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
    http_client_secs(8)
}

fn http_client_secs(timeout_secs: u64) -> Result<Client, ServerError> {
    Client::builder()
        .connect_timeout(Duration::from_secs(timeout_secs.min(5)))
        .timeout(Duration::from_secs(timeout_secs))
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

/// 健康检查：每次启动检查账号服务器是否在线。
pub fn health(cfg: &ServerConfig) -> Result<HealthInfo, ServerError> {
    require_server_url(&cfg.url)?;
    let url = format!("{}/api/health", normalize_url(&cfg.url));
    let resp = http_client_secs(5)?
        .get(&url)
        .send()
        .map_err(net_error)?;
    let v = read_json(resp)?;
    if v.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(ServerError::local("服务器健康检查未通过"));
    }
    Ok(HealthInfo {
        name: v
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("Phosphor Server")
            .to_string(),
        version: v
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or("?")
            .to_string(),
    })
}

/// 拉取服务器统一下发的在线服务菜单配置与 MD5 校验值。
pub fn fetch_online_menu(cfg: &ServerConfig) -> Result<RemoteOnlineMenu, ServerError> {
    require_server_url(&cfg.url)?;
    let url = format!("{}/api/online-menu", normalize_url(&cfg.url));
    let resp = http_client_secs(5)?
        .get(&url)
        .send()
        .map_err(net_error)?;
    let v = read_json(resp)?;
    if v.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(ServerError::local("服务器未返回有效的在线菜单配置"));
    }
    let md5 = v
        .get("md5")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| ServerError::local("服务器在线菜单缺少 md5"))?
        .trim()
        .to_string();
    let config = v
        .get("config")
        .cloned()
        .ok_or_else(|| ServerError::local("服务器在线菜单缺少 config"))?;
    Ok(RemoteOnlineMenu { md5, config })
}

fn field_u64(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// 登录后把本机成就数据同步到服务器，返回积分与排名。
pub fn sync_achievements(
    account: &Account,
    stats: &Stats,
) -> Result<AchievementSync, ServerError> {
    require_server_url(&account.server_url)?;
    let url = format!(
        "{}/api/achievements/sync",
        normalize_url(&account.server_url)
    );
    let resp = http_client()?
        .post(&url)
        .bearer_auth(&account.token)
        .json(&json!({
            "stats": stats.to_value(),
            "version": crate::version::APP_VERSION,
        }))
        .send()
        .map_err(net_error)?;
    let v = read_json(resp)?;
    Ok(AchievementSync {
        username: v
            .get("username")
            .and_then(Value::as_str)
            .unwrap_or(&account.username)
            .to_string(),
        score: field_u64(&v, "score"),
        badges: field_u64(&v, "badges") as u32,
        total_badges: field_u64(&v, "total_badges") as u32,
        modules: field_u64(&v, "modules") as u32,
        total_runs: field_u64(&v, "total_runs"),
        rank: field_u64(&v, "rank").max(1),
        total_players: field_u64(&v, "total_players").max(1),
    })
}

fn parse_leaderboard_entry(v: &Value) -> Option<LeaderboardEntry> {
    let username = v.get("username")?.as_str()?.to_string();
    Some(LeaderboardEntry {
        rank: field_u64(v, "rank").max(1),
        username,
        score: field_u64(v, "score"),
        badges: field_u64(v, "badges") as u32,
        modules: field_u64(v, "modules") as u32,
        total_runs: field_u64(v, "total_runs"),
    })
}

/// 登录后获取成就排行榜（包含总人数与自己的名次）。
pub fn fetch_leaderboard(account: &Account, limit: u32) -> Result<Leaderboard, ServerError> {
    require_server_url(&account.server_url)?;
    let url = format!(
        "{}/api/leaderboard?limit={}",
        normalize_url(&account.server_url),
        limit.clamp(1, 100)
    );
    let resp = http_client()?
        .get(&url)
        .bearer_auth(&account.token)
        .send()
        .map_err(net_error)?;
    let v = read_json(resp)?;
    let entries = v
        .get("entries")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_leaderboard_entry).collect())
        .unwrap_or_default();
    let me = v
        .get("me")
        .filter(|x| !x.is_null())
        .and_then(parse_leaderboard_entry);
    Ok(Leaderboard {
        total_players: field_u64(&v, "total_players"),
        entries,
        me,
    })
}

/// 生成给 text_viewer 的排行榜页面。
pub fn format_leaderboard_page(
    sync: &AchievementSync,
    board: &Leaderboard,
    username: &str,
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "成就排行榜 · 共 {} 位玩家\n\n",
        board.total_players.max(sync.total_players)
    ));
    out.push_str(&format!(
        "我的账号：{} · 排名 #{} / {} · {} 分\n",
        username, sync.rank, sync.total_players, sync.score
    ));
    out.push_str(&format!(
        "徽章 {}/{} · 已体验模块 {} 个 · 累计运行 {} 次\n\n",
        sync.badges, sync.total_badges, sync.modules, sync.total_runs
    ));
    out.push_str("名次   玩家                  积分    徽章    模块    运行次数\n");
    out.push_str("────────────────────────────────────────────────────────────\n");
    if board.entries.is_empty() {
        out.push_str("还没有人上榜，快多体验几个模块冲榜吧。\n");
    } else {
        for e in &board.entries {
            let mark = if e.username.eq_ignore_ascii_case(username) {
                " ← 我"
            } else {
                ""
            };
            out.push_str(&format!(
                " #{:<3}  {:<18}  {:>6}  {:>2}/7    {:>3}     {:>6}{}\n",
                e.rank, e.username, e.score, e.badges, e.modules, e.total_runs, mark
            ));
        }
    }
    if let Some(me) = &board.me {
        let in_top = board
            .entries
            .iter()
            .any(|e| e.username.eq_ignore_ascii_case(&me.username));
        if !in_top {
            out.push_str(&format!(
                "\n我的名次：#{}  {} · {} 分 · {}/7 徽章 · {} 模块 · {} 次运行\n",
                me.rank, me.username, me.score, me.badges, me.modules, me.total_runs
            ));
        }
    }
    out.push_str("\n积分规则：徽章 × 1000 + 模块 × 100 + 运行次数（最多计 9999）\n");
    out
}

/// 登录后上报一条崩溃信息（自动 panic 上报 / 手动上传 crash.log）。
pub fn report_crash(
    account: &Account,
    message: &str,
    backtrace: &str,
) -> Result<CrashReceipt, ServerError> {
    require_server_url(&account.server_url)?;
    let url = format!("{}/api/crash", normalize_url(&account.server_url));
    let resp = http_client()?
        .post(&url)
        .bearer_auth(&account.token)
        .json(&json!({
            "message": message,
            "backtrace": backtrace,
            "version": crate::version::APP_VERSION,
            "os": std::env::consts::OS,
        }))
        .send()
        .map_err(net_error)?;
    let v = read_json(resp)?;
    Ok(CrashReceipt {
        id: field_u64(&v, "id"),
    })
}

/// 如果本机已登录且配置了服务器，就上报崩溃；未登录或未配置时返回 None。
pub fn report_crash_if_logged_in(
    message: &str,
    backtrace: &str,
) -> Option<Result<CrashReceipt, ServerError>> {
    let cfg = load_config();
    if normalize_url(&cfg.url).is_empty() {
        return None;
    }
    let account = load_account(&cfg)?;
    Some(report_crash(&account, message, backtrace))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_url_trims_spaces_and_slash() {
        assert_eq!(normalize_url(" http://a:1/ "), "http://a:1");
        assert_eq!(normalize_url("https://x.example///"), "https://x.example");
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

    #[test]
    fn account_validity_checks_expiry() {
        let base = Account {
            username: "u".into(),
            token: "t".into(),
            expires_at: 0,
            server_url: "http://127.0.0.1:7878".into(),
        };
        assert!(base.is_valid());
        assert!(Account { expires_at: now_unix_secs() + 60, ..base.clone() }.is_valid());
        assert!(!Account { expires_at: now_unix_secs() - 1, ..base }.is_valid());
    }

    #[test]
    fn health_sync_and_crash_require_server_url_without_network() {
        let cfg = ServerConfig { url: String::new() };
        assert!(health(&cfg).unwrap_err().message.contains("尚未配置服务器地址"));
        let acct = Account {
            username: "u".into(),
            token: "t".into(),
            expires_at: 0,
            server_url: String::new(),
        };
        assert!(sync_achievements(&acct, &Stats::default()).is_err());
        assert!(fetch_leaderboard(&acct, 20).is_err());
        assert!(report_crash(&acct, "boom", "").is_err());
        assert!(fetch_online_menu(&cfg).unwrap_err().message.contains("尚未配置服务器地址"));
    }

    #[test]
    fn leaderboard_parsing_and_page_formatting() {
        let v = json!({
            "ok": true,
            "total_players": 2,
            "entries": [
                { "rank": 1, "username": "alice", "score": 5412, "badges": 4, "modules": 4, "total_runs": 12 },
                { "rank": 2, "username": "bob", "score": 1101, "badges": 1, "modules": 1, "total_runs": 1 }
            ],
            "me": { "rank": 2, "username": "bob", "score": 1101, "badges": 1, "modules": 1, "total_runs": 1 }
        });
        let entries: Vec<_> = v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(parse_leaderboard_entry)
            .collect();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].username, "alice");
        assert_eq!(entries[1].rank, 2);
        let board = Leaderboard {
            total_players: 2,
            entries,
            me: parse_leaderboard_entry(&v["me"]),
        };
        let sync = AchievementSync {
            username: "bob".into(),
            score: 1101,
            badges: 1,
            total_badges: 7,
            modules: 1,
            total_runs: 1,
            rank: 2,
            total_players: 2,
        };
        let page = format_leaderboard_page(&sync, &board, "bob");
        assert!(page.contains("成就排行榜 · 共 2 位玩家"));
        assert!(page.contains("alice"));
        assert!(page.contains("← 我"));
        assert!(page.contains("我的账号：bob · 排名 #2 / 2"));
        assert!(page.contains("积分规则"));
    }

    #[test]
    #[ignore = "需要运行中的 Phosphor Server，并设置 PHOSPHOR_SERVER_URL"]
    fn live_server_cloud_flow() {
        let cfg = load_config();
        let info = health(&cfg).expect("服务器健康检查失败");
        assert!(!info.version.is_empty());
        let username = format!("cloud_test_{}", now_unix_secs() % 100_000_000);
        let account = auth_request(&cfg, "register", &username, "secret123").expect("注册失败");
        assert!(account.is_valid());
        let stats = Stats {
            used_modules: ["clock", "cyber_eye", "matrix_rain", "lenia"]
                .into_iter()
                .map(String::from)
                .collect(),
            total_runs: 7,
            konami: true,
            ..Stats::default()
        };
        let sync = sync_achievements(&account, &stats).expect("同步成就失败");
        assert_eq!(sync.username, username);
        assert_eq!(sync.modules, 4);
        assert_eq!(sync.badges, 3); // first_light + explorer + konami
        assert_eq!(sync.score, 3 * 1000 + 4 * 100 + 7);
        let board = fetch_leaderboard(&account, 20).expect("获取排行榜失败");
        assert!(board.entries.iter().any(|e| e.username == username));
        assert_eq!(board.me.as_ref().map(|e| e.username.as_str()), Some(username.as_str()));
        let receipt = report_crash(&account, "集成测试崩溃上报", "test backtrace").expect("崩溃上报失败");
        assert!(receipt.id > 0);
    }
}