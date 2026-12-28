use std::sync::mpsc;

use crate::color::{self, Palette};
use crate::github;
use crate::plugins::MenuCategory;
use crate::server::{self, Account, ServerConfig};

pub(super) enum Row {
    Category(usize),
    Item(usize, usize),
    Quit,
}

/// 根据各分类的展开状态，算出当前要显示的行（分类行 + 已展开分类的子项 + 退出）
pub(super) fn visible_rows(cats: &[MenuCategory], expanded: &[bool]) -> Vec<Row> {
    let mut rows = Vec::new();
    for (ci, cat) in cats.iter().enumerate() {
        rows.push(Row::Category(ci));
        if expanded.get(ci).copied().unwrap_or(false) {
            for (ii, _) in cat.items.iter().enumerate() {
                rows.push(Row::Item(ci, ii));
            }
        }
    }
    rows.push(Row::Quit);
    rows
}

/// 配色选择器状态：当前高亮的是第几个选项（0 = 跟随封面，1.. = 内置配色）
#[derive(Clone, Copy)]
pub(super) struct PickerState {
    pub(super) selected: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AuthMode {
    Login,
    Register,
}

impl AuthMode {
    pub(super) fn toggle(self) -> Self {
        match self {
            AuthMode::Login => AuthMode::Register,
            AuthMode::Register => AuthMode::Login,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LoginFocus {
    Username,
    Password,
}

/// 账号登录/注册界面状态：输入内容 + 当前模式 + 后台请求状态
#[derive(Clone)]
pub(super) struct LoginDialog {
    pub(super) mode: AuthMode,
    pub(super) focus: LoginFocus,
    pub(super) username: String,
    pub(super) password: String,
    pub(super) message: String,
    pub(super) pending: bool,
    pub(super) seq: u64,
}

impl LoginDialog {
    pub(super) fn new(prefill_username: Option<&str>) -> Self {
        Self {
            mode: AuthMode::Login,
            focus: LoginFocus::Username,
            username: prefill_username.unwrap_or("").to_string(),
            password: String::new(),
            message: String::new(),
            pending: false,
            seq: 0,
        }
    }
}

/// 后台登录/注册线程返回的结果
pub(super) struct AuthOutcome {
    pub(super) seq: u64,
    pub(super) result: Result<Account, String>,
}

/// 后台下载更新线程返回的结果
pub(super) struct DownloadOutcome {
    pub(super) result: Result<std::path::PathBuf, String>,
}

/// 启动时账号服务器健康检查结果
pub(super) enum ServerHealthOutcome {
    Unconfigured,
    Online(server::HealthInfo),
    Offline(String),
}

pub(super) fn spawn_health_check(
    cfg: &ServerConfig,
    tx: &mpsc::Sender<ServerHealthOutcome>,
) -> bool {
    if cfg.url.trim().is_empty() {
        let _ = tx.send(ServerHealthOutcome::Unconfigured);
        return true;
    }
    let cfg = cfg.clone();
    let tx = tx.clone();
    std::thread::Builder::new()
        .name("phosphor-server-health".into())
        .spawn(move || {
            let outcome = match server::health(&cfg) {
                Ok(info) => ServerHealthOutcome::Online(info),
                Err(e) => ServerHealthOutcome::Offline(e.message),
            };
            let _ = tx.send(outcome);
        })
        .is_ok()
}

pub(super) fn spawn_sync_achievements(
    account: &Account,
    stats: &crate::achievements::Stats,
    tx: &mpsc::Sender<Result<server::AchievementSync, String>>,
) -> bool {
    let account = account.clone();
    let stats = stats.clone();
    let tx = tx.clone();
    std::thread::Builder::new()
        .name("phosphor-achievements-sync".into())
        .spawn(move || {
            let result = server::sync_achievements(&account, &stats).map_err(|e| e.message);
            let _ = tx.send(result);
        })
        .is_ok()
}

pub(super) fn spawn_leaderboard(
    account: &Account,
    stats: &crate::achievements::Stats,
    tx: &mpsc::Sender<Result<String, String>>,
) -> bool {
    let account = account.clone();
    let stats = stats.clone();
    let tx = tx.clone();
    std::thread::Builder::new()
        .name("phosphor-leaderboard".into())
        .spawn(move || {
            let result = server::sync_achievements(&account, &stats)
                .and_then(|sync| {
                    let board = server::fetch_leaderboard(&account, 20)?;
                    Ok(server::format_leaderboard_page(&sync, &board, &account.username))
                })
                .map_err(|e| e.message);
            let _ = tx.send(result);
        })
        .is_ok()
}

pub(super) fn spawn_crash_report(
    account: &Account,
    message: String,
    backtrace: String,
    tx: &mpsc::Sender<Result<u64, String>>,
) -> bool {
    let account = account.clone();
    let tx = tx.clone();
    std::thread::Builder::new()
        .name("phosphor-crash-report".into())
        .spawn(move || {
            let result = server::report_crash(&account, &message, &backtrace)
                .map(|r| r.id)
                .map_err(|e| e.message);
            let _ = tx.send(result);
        })
        .is_ok()
}

/// 读取本机 crash.log 末尾最多 max_chars 个字符，用于手动崩溃上报。
pub(super) fn read_crash_log(max_chars: usize) -> Option<(String, String)> {
    let path = crate::config::config_dir()?.join("crash.log");
    let text = std::fs::read_to_string(path).ok()?;
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let count = text.chars().count();
    let tail: String = if count > max_chars {
        text.chars().skip(count - max_chars).collect()
    } else {
        text.to_string()
    };
    let first = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("本地崩溃日志")
        .trim();
    let message: String = format!("手动上报：{first}").chars().take(120).collect();
    Some((message, tail))
}

pub(super) fn spawn_update_check(
    tx: &mpsc::Sender<Result<github::UpdateCheck, github::GitHubError>>,
) -> bool {
    let tx = tx.clone();
    std::thread::Builder::new()
        .name("phosphor-update-check".into())
        .spawn(move || {
            let _ = tx.send(github::check_update(crate::version::APP_VERSION));
        })
        .is_ok()
}

pub(super) fn picker_option_count() -> usize {
    1 + color::PALETTES.len()
}

/// 打开配色选择器时默认停在当前生效的选项上
pub(super) fn current_picker_index(follow_cover: bool, palette: &Palette) -> usize {
    if follow_cover {
        return 0;
    }
    color::PALETTES
        .iter()
        .position(|p| p.name == palette.name)
        .map(|i| i + 1)
        .unwrap_or(0)
}
