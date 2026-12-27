use std::sync::mpsc;

use crate::color::{self, Palette};
use crate::plugins::MenuCategory;
use crate::server::{self, Account};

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
    pub(super) next_check_update: bool,
}

impl LoginDialog {
    pub(super) fn new(prefill_username: Option<&str>, next_check_update: bool) -> Self {
        Self {
            mode: AuthMode::Login,
            focus: LoginFocus::Username,
            username: prefill_username.unwrap_or("").to_string(),
            password: String::new(),
            message: if next_check_update {
                "请先登录，登录成功后将自动检查更新".to_string()
            } else {
                String::new()
            },
            pending: false,
            seq: 0,
            next_check_update,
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

pub(super) fn spawn_update_check(
    account: &Account,
    tx: &mpsc::Sender<Result<server::UpdateCheck, server::ServerError>>,
) -> bool {
    let acct = account.clone();
    let tx = tx.clone();
    std::thread::Builder::new()
        .name("phosphor-update-check".into())
        .spawn(move || {
            let _ = tx.send(server::check_update(&acct, env!("CARGO_PKG_VERSION")));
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
