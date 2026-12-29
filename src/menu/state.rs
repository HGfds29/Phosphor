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

/// 配色选择器选项（0 = 跟随封面，中间为内置/自定义配色，最后为新建配色工坊入口）
#[derive(Clone, Copy)]
pub(super) enum PickerItem {
    FollowCover,
    Palette {
        palette: &'static Palette,
        custom_index: Option<usize>,
    },
    NewCustom,
}

pub(super) fn picker_items() -> Vec<PickerItem> {
    let mut items = vec![PickerItem::FollowCover];
    for p in color::PALETTES {
        items.push(PickerItem::Palette {
            palette: p,
            custom_index: None,
        });
    }
    for (i, p) in color::custom_palettes().into_iter().enumerate() {
        items.push(PickerItem::Palette {
            palette: p,
            custom_index: Some(i),
        });
    }
    items.push(PickerItem::NewCustom);
    items
}

#[cfg(test)]
pub(super) fn picker_option_count() -> usize {
    picker_items().len()
}

/// 打开配色选择器时默认停在当前生效的选项上
pub(super) fn current_picker_index(follow_cover: bool, palette: &Palette) -> usize {
    if follow_cover {
        return 0;
    }
    picker_items()
        .iter()
        .position(|item| {
            matches!(item, PickerItem::Palette { palette: p, .. } if p.name == palette.name)
        })
        .unwrap_or(0)
}

/// 配色工坊编辑器状态
#[derive(Clone)]
pub(super) struct PaletteEditor {
    pub(super) name: String,
    pub(super) stops: [color::Rgb; 3],
    /// 0 = 名称，1..=3 = 三个色标，4 = 保存并应用
    pub(super) row: usize,
    /// 当前正在调整的通道：0=R，1=G，2=B
    pub(super) channel: usize,
    /// 正在编辑现有的第几套自定义配色；None 表示新建
    pub(super) edit_index: Option<usize>,
    pub(super) error: String,
}

impl PaletteEditor {
    pub(super) const ROWS: usize = 5;
    pub(super) const SAVE_ROW: usize = 4;
    pub(super) const MAX_NAME_CHARS: usize = crate::color::MAX_PALETTE_NAME_CHARS;

    pub(super) fn sample_three_stops(stops: &[color::Rgb]) -> [color::Rgb; 3] {
        [
            color::gradient(stops, 0.0),
            color::gradient(stops, 0.5),
            color::gradient(stops, 1.0),
        ]
    }

    pub(super) fn new(
        edit_index: Option<usize>,
        name: String,
        stops: [color::Rgb; 3],
    ) -> Self {
        Self {
            name,
            stops,
            row: if edit_index.is_some() { 1 } else { 0 },
            channel: 0,
            edit_index,
            error: String::new(),
        }
    }

    pub(super) fn current_stops(&self) -> Vec<color::Rgb> {
        self.stops.to_vec()
    }

    pub(super) fn move_row(&mut self, delta: isize) {
        let rows = Self::ROWS as isize;
        self.row = ((self.row as isize + delta).rem_euclid(rows)) as usize;
    }

    pub(super) fn cycle_channel(&mut self, delta: isize) {
        self.channel = ((self.channel as isize + delta).rem_euclid(3)) as usize;
    }

    pub(super) fn push_name_char(&mut self, c: char) {
        if self.row != 0 || self.name.chars().count() >= Self::MAX_NAME_CHARS {
            return;
        }
        if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '·') {
            self.name.push(c);
            self.error.clear();
        }
    }

    pub(super) fn backspace_name(&mut self) {
        if self.row == 0 {
            self.name.pop();
            self.error.clear();
        }
    }

    pub(super) fn adjust_channel(&mut self, delta: i32) {
        if !(1..=3).contains(&self.row) {
            return;
        }
        let stop = &mut self.stops[self.row - 1];
        let value = match self.channel {
            0 => &mut stop.r,
            1 => &mut stop.g,
            _ => &mut stop.b,
        };
        *value = (*value as i32 + delta).clamp(0, 255) as u8;
    }

    /// 色标 / 返回值的十六进制，便于界面显示
    pub(super) fn stop_hex(&self, index: usize) -> String {
        color::rgb_hex(self.stops[index])
    }

    /// 按 ↑↓ / Tab 用的字段提示
    pub(super) fn channel_label(&self) -> &'static str {
        match self.channel {
            0 => "R",
            1 => "G",
            _ => "B",
        }
    }

    /// 取当前行对应的色标（仅 1..=3 行有效）
    #[cfg(test)]
    pub(super) fn selected_stop(&self) -> Option<usize> {
        (1..=3).contains(&self.row).then_some(self.row - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Rgb;

    #[test]
    fn palette_editor_edits_name_and_channels() {
        let mut ed = PaletteEditor::new(
            None,
            "自定义配色 1".into(),
            [Rgb::new(10, 20, 30), Rgb::new(40, 50, 60), Rgb::new(70, 80, 90)],
        );
        ed.name.clear();
        ed.push_name_char('星');
        ed.push_name_char('夜');
        ed.push_name_char('!'); // 非法字符被忽略
        assert_eq!(ed.name, "星夜");
        ed.backspace_name();
        assert_eq!(ed.name, "星");
        ed.move_row(1);
        assert_eq!(ed.row, 1);
        assert_eq!(ed.selected_stop(), Some(0));
        ed.adjust_channel(-16);
        assert_eq!(ed.stops[0].r, 0);
        ed.cycle_channel(1);
        assert_eq!(ed.channel, 1);
        ed.adjust_channel(255);
        assert_eq!(ed.stops[0].g, 255);
        ed.move_row(3);
        assert_eq!(ed.row, PaletteEditor::SAVE_ROW);
    }
}
