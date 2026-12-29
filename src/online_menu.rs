//! 在线服务菜单远程配置：服务器统一下发入口、文案、顺序与开关；
//! 本地缓存 `Config/online_menu.json` + `Config/online_menu.md5`，MD5 不一致时从服务器重新拉取。

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::Duration;

use serde_json::{Value, json};

use crate::config;
use crate::md5::md5_hex;
use crate::plugins::{Action, MenuCategory, MenuItem, Registry};
use crate::server::{self, ServerConfig};

pub(crate) const ONLINE_CATEGORY: &str = "在线服务";
const MENU_FILE: &str = "online_menu.json";
const MD5_FILE: &str = "online_menu.md5";

#[derive(Clone, Debug)]
pub(crate) struct OnlineMenuData {
    pub md5: String,
    pub raw: Value,
    pub items: Vec<MenuItem>,
}

struct NormalizedMenu {
    raw: Value,
    items: Vec<MenuItem>,
}

fn allowed_action(action: &str) -> Option<(&'static str, &'static str)> {
    match action.trim() {
        "plugin_center" | "plugin_store" => Some(("plugin_center", "plugin_center")),
        "check_update" | "update" => Some(("check_update", "check_update")),
        "server_login" | "login" => Some(("server_login", "server_login")),
        "server_logout" | "logout" => Some(("server_logout", "server_logout")),
        "leaderboard" | "ranking" => Some(("leaderboard", "leaderboard")),
        "crash_report" | "crash" => Some(("crash_report", "crash_report")),
        _ => None,
    }
}

fn action_for_id(id: &str) -> Option<Action> {
    match id {
        "plugin_center" => Some(Action::PluginCenter),
        "check_update" => Some(Action::CheckUpdate),
        "server_login" => Some(Action::ServerLogin),
        "server_logout" => Some(Action::ServerLogout),
        "leaderboard" => Some(Action::Leaderboard),
        "crash_report" => Some(Action::CrashReport),
        _ => None,
    }
}

fn default_specs() -> Vec<(&'static str, &'static str, &'static str, &'static str)> {
    vec![
        (
            "plugin_center",
            "插件中心（GitHub）",
            "从 GitHub 浏览、安装、更新、卸载 DLL 插件",
            "plugin_center",
        ),
        (
            "check_update",
            "检查更新（GitHub）",
            "从 GitHub Releases 获取新版本，不再经过服务器",
            "check_update",
        ),
        (
            "server_login",
            "账号登录",
            "登录或注册 Phosphor 账号（解锁成就排行与崩溃上报）",
            "server_login",
        ),
        (
            "leaderboard",
            "成就排行榜",
            "同步本机成就到账号并查看全球排行榜（需登录）",
            "leaderboard",
        ),
        (
            "crash_report",
            "崩溃上报",
            "上传本地崩溃日志；登录状态下崩溃会自动上报（需登录）",
            "crash_report",
        ),
        (
            "server_logout",
            "退出登录",
            "清除本机保存的登录状态",
            "server_logout",
        ),
    ]
}

fn default_raw_config() -> Value {
    let items: Vec<Value> = default_specs()
        .into_iter()
        .map(|(id, name, desc, action)| {
            json!({
                "id": id,
                "name": name,
                "desc": desc,
                "action": action,
                "enabled": true,
            })
        })
        .collect();
    json!({ "items": items })
}

pub(crate) fn default_items() -> Vec<MenuItem> {
    default_specs()
        .into_iter()
        .filter_map(|(id, name, desc, action)| {
            Some(MenuItem {
                id: Some(id.to_string()),
                requires: Vec::new(),
                name: name.to_string(),
                desc: desc.to_string(),
                action: action_for_id(action)?,
            })
        })
        .collect()
}

fn clean_text(raw: &str, field: &str, label: &str, max_chars: usize) -> Result<String, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err(format!("{label} 的 {field} 不能为空"));
    }
    if text.chars().any(|c| c.is_control()) {
        return Err(format!("{label} 的 {field} 不能包含换行或控制字符"));
    }
    if text.chars().count() > max_chars {
        return Err(format!("{label} 的 {field} 最多 {max_chars} 个字符"));
    }
    Ok(text.to_string())
}

/// 校验配置：只允许 6 个已知在线服务模块，id 与 action 必须匹配；顺序、文案、开关可变。
fn validate_config(input: &Value) -> Result<NormalizedMenu, String> {
    let obj = input
        .as_object()
        .ok_or_else(|| "在线菜单配置顶层必须是 JSON 对象".to_string())?;
    let items = obj
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| "在线菜单配置缺少 items 数组".to_string())?;
    if items.len() > 32 {
        return Err("在线菜单 items 最多 32 项".to_string());
    }
    let mut seen = HashSet::new();
    let mut normalized_items = Vec::new();
    let mut menu_items = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        let label = format!("items[{idx}]");
        let item = item
            .as_object()
            .ok_or_else(|| format!("{label} 必须是 JSON 对象"))?;
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("{label} 缺少 id"))?;
        let action_raw = item
            .get("action")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{label} 缺少 action"))?;
        let (action_id, canonical_action) = allowed_action(action_raw)
            .ok_or_else(|| format!("{label} 使用了未知 action「{action_raw}」"))?;
        if id != action_id {
            return Err(format!(
                "{label} 的 id「{id}」与 action「{action_raw}」不匹配（在线模块动作不可替换）"
            ));
        }
        if !seen.insert(id.to_string()) {
            return Err(format!("{label} 的 id「{id}」重复"));
        }
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{label} 缺少 name"))
            .and_then(|s| clean_text(s, "name", &label, 60))?;
        let desc = match item.get("desc") {
            None => String::new(),
            Some(Value::String(s)) if s.trim().is_empty() => String::new(),
            Some(Value::String(s)) => clean_text(s, "desc", &label, 160)?,
            Some(_) => return Err(format!("{label} 的 desc 必须是字符串")),
        };
        let enabled = match item.get("enabled") {
            None => true,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(format!("{label} 的 enabled 必须是布尔值")),
        };
        normalized_items.push(json!({
            "id": id,
            "name": name,
            "desc": desc,
            "action": canonical_action,
            "enabled": enabled,
        }));
        if enabled {
            let action = action_for_id(id).ok_or_else(|| format!("{label} 使用了未知模块「{id}」"))?;
            menu_items.push(MenuItem {
                id: Some(id.to_string()),
                requires: Vec::new(),
                name,
                desc,
                action,
            });
        }
    }
    Ok(NormalizedMenu {
        raw: json!({ "items": normalized_items }),
        items: menu_items,
    })
}

fn cache_dir() -> Result<PathBuf, String> {
    config::config_dir().ok_or_else(|| "无法定位 Config 目录".to_string())
}

pub(crate) fn load_local_cache() -> Result<OnlineMenuData, String> {
    let dir = cache_dir()?;
    load_local_cache_from(&dir)
}

fn load_local_cache_from(dir: &Path) -> Result<OnlineMenuData, String> {
    let menu_path = dir.join(MENU_FILE);
    let md5_path = dir.join(MD5_FILE);
    let bytes = fs::read(&menu_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "本地缓存不存在".to_string()
        } else {
            format!("读取本地在线菜单失败：{e}")
        }
    })?;
    let expected = fs::read_to_string(&md5_path)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "本地 MD5 文件不存在".to_string()
            } else {
                format!("读取本地 MD5 失败：{e}")
            }
        })?
        .trim()
        .to_ascii_lowercase();
    let actual = md5_hex(&bytes);
    if expected.len() != 32 || expected != actual {
        return Err(format!(
            "本地在线菜单 MD5 校验失败（本地 {actual}，记录 {expected}）"
        ));
    }
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("本地在线菜单 JSON 解析失败：{e}"))?;
    let norm = validate_config(&value)?;
    let canonical = serde_json::to_string(&norm.raw).map_err(|e| e.to_string())?;
    if canonical.as_bytes() != bytes.as_slice() {
        return Err("本地在线菜单不是规范格式，需要从服务器重新拉取".to_string());
    }
    Ok(OnlineMenuData {
        md5: actual,
        raw: norm.raw,
        items: norm.items,
    })
}

pub(crate) fn save_cache(data: &OnlineMenuData) -> Result<(), String> {
    let dir = cache_dir()?;
    save_cache_to(&dir, data)
}

fn save_cache_to(dir: &Path, data: &OnlineMenuData) -> Result<(), String> {
    let menu_path = dir.join(MENU_FILE);
    let md5_path = dir.join(MD5_FILE);
    fs::create_dir_all(dir).map_err(|e| format!("创建 Config 目录失败：{e}"))?;
    let compact = serde_json::to_string(&data.raw).map_err(|e| e.to_string())?;
    let md5 = md5_hex(compact.as_bytes());
    fs::write(&menu_path, compact.as_bytes()).map_err(|e| format!("写入在线菜单缓存失败：{e}"))?;
    fs::write(&md5_path, md5.as_bytes()).map_err(|e| format!("写入 MD5 缓存失败：{e}"))?;
    Ok(())
}

fn fetch_remote(cfg: &ServerConfig) -> Result<OnlineMenuData, String> {
    let remote = server::fetch_online_menu(cfg).map_err(|e| e.message)?;
    let norm = validate_config(&remote.config)?;
    let compact = serde_json::to_string(&norm.raw).map_err(|e| e.to_string())?;
    let actual = md5_hex(compact.as_bytes());
    if !actual.eq_ignore_ascii_case(remote.md5.trim()) {
        return Err(format!(
            "服务器下发的 MD5 不一致（服务器 {}，实际 {}）",
            remote.md5.trim(),
            actual
        ));
    }
    Ok(OnlineMenuData {
        md5: actual,
        raw: norm.raw,
        items: norm.items,
    })
}

static CURRENT_ITEMS: OnceLock<RwLock<Vec<MenuItem>>> = OnceLock::new();

/// 在线服务菜单后台同步事件：有效的新菜单与校验失败/回退提示。
pub(crate) enum OnlineMenuEvent {
    Data(OnlineMenuData),
    Notice(String),
}

struct PendingLocalError {
    message: String,
    existed: bool,
}

static PENDING_LOCAL_ERROR: OnceLock<Mutex<Option<PendingLocalError>>> = OnceLock::new();

fn set_pending_local_error(err: Option<PendingLocalError>) {
    let lock = PENDING_LOCAL_ERROR.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = err;
    }
}

fn take_pending_local_error() -> Option<PendingLocalError> {
    PENDING_LOCAL_ERROR
        .get()
        .and_then(|lock| lock.lock().ok().and_then(|mut guard| guard.take()))
}

pub(crate) fn current_items() -> Vec<MenuItem> {
    CURRENT_ITEMS
        .get()
        .map(|lock| lock.read().map(|v| v.clone()).unwrap_or_else(|_| default_items()))
        .unwrap_or_else(default_items)
}

pub(crate) fn set_current_items(items: Vec<MenuItem>) {
    let lock = CURRENT_ITEMS.get_or_init(|| RwLock::new(default_items()));
    if let Ok(mut guard) = lock.write() {
        *guard = items;
    }
}

fn local_existed() -> bool {
    cache_dir()
        .ok()
        .map(|dir| dir.join(MENU_FILE).exists())
        .unwrap_or(false)
}

/// 启动阶段只读取并校验本地缓存（不访问网络），保证横幅与初始化动画立即显示。
/// 本地缓存缺失、损坏或 MD5 不符时先使用内置默认菜单，随后后台刷新线程会从服务器重新拉取并覆盖缓存。
pub(crate) fn init_local_at_startup() {
    let existed = local_existed();
    match load_local_cache() {
        Ok(local) => {
            set_current_items(local.items);
            set_pending_local_error(None);
        }
        Err(local_err) => {
            set_current_items(default_items());
            set_pending_local_error(Some(PendingLocalError {
                message: local_err,
                existed,
            }));
        }
    }
}

/// 后台定时从服务器检查在线服务菜单更新；有变化时保存本地并通过 channel 通知菜单刷新。
/// 进入菜单后先立刻同步一次，之后每 30 秒检查一次。
/// 若启动时本地缓存无效，首次同步成功后用服务器配置替换内置默认菜单，失败则提示并使用默认菜单。
pub(crate) fn spawn_refresh_loop(
    tx: &std::sync::mpsc::Sender<OnlineMenuEvent>,
) -> bool {
    let cfg = server::load_config();
    let pending_error = take_pending_local_error();
    if cfg.url.trim().is_empty() {
        if let Some(local) = pending_error {
            let _ = tx.send(OnlineMenuEvent::Notice(format!(
                "在线服务菜单校验失败（{}），且无法从服务器拉取（尚未配置账号服务器地址），已使用内置默认菜单",
                local.message
            )));
        }
        return false;
    }
    let tx = tx.clone();
    std::thread::Builder::new()
        .name("phosphor-online-menu".into())
        .spawn(move || {
            let mut pending_error = pending_error;
            loop {
                if let Some(local) = pending_error.take() {
                    match fetch_remote(&cfg) {
                        Ok(remote) => {
                            let save_err = save_cache(&remote).err();
                            let _ = tx.send(OnlineMenuEvent::Data(remote));
                            if let Some(e) = save_err {
                                let _ = tx.send(OnlineMenuEvent::Notice(format!(
                                    "本地在线菜单校验失败且保存缓存失败：{e}"
                                )));
                            } else if local.existed {
                                let _ = tx.send(OnlineMenuEvent::Notice(format!(
                                    "{}，已从服务器重新拉取在线服务菜单",
                                    local.message
                                )));
                            }
                        }
                        Err(remote_err) => {
                            let _ = tx.send(OnlineMenuEvent::Notice(format!(
                                "在线服务菜单校验失败（{}），且无法从服务器拉取（{remote_err}），已使用内置默认菜单",
                                local.message
                            )));
                        }
                    }
                } else if let Ok(remote) = fetch_remote(&cfg) {
                    let local_md5 = load_local_cache().ok().map(|d| d.md5);
                    if local_md5.as_deref() != Some(remote.md5.as_str()) {
                        let _ = save_cache(&remote);
                        if tx.send(OnlineMenuEvent::Data(remote)).is_err() {
                            break;
                        }
                    }
                }
                std::thread::sleep(Duration::from_secs(30));
            }
        })
        .is_ok()
}

fn replace_registry_items(registry: &mut Registry, items: &[MenuItem]) {
    if let Some(cat) = registry
        .categories
        .iter_mut()
        .find(|c| c.name == ONLINE_CATEGORY)
    {
        cat.items = items.to_vec();
    } else {
        registry.categories.push(MenuCategory {
            name: ONLINE_CATEGORY.to_string(),
            items: items.to_vec(),
        });
    }
}

/// 把服务器下发的在线菜单条目应用到注册表（只替换锁定的「在线服务」分类）。
pub(crate) fn apply_to_registry(registry: &mut Registry, data: &OnlineMenuData) {
    set_current_items(data.items.clone());
    replace_registry_items(registry, &data.items);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid_and_md5_is_stable() {
        let norm = validate_config(&default_raw_config()).unwrap();
        assert_eq!(norm.items.len(), 6);
        assert_eq!(norm.raw["items"].as_array().unwrap().len(), 6);
        let compact = serde_json::to_string(&norm.raw).unwrap();
        let md5 = md5_hex(compact.as_bytes());
        assert_eq!(md5.len(), 32);
        assert_eq!(
            md5_hex(serde_json::to_string(&validate_config(&default_raw_config()).unwrap().raw).unwrap().as_bytes()),
            md5
        );
    }

    #[test]
    fn validate_allows_reorder_label_disable_but_rejects_swap_and_unknown() {
        let cfg = json!({
            "items": [
                { "id": "crash_report", "name": "上传日志", "desc": "出问题就上报", "action": "crash", "enabled": true },
                { "id": "server_login", "name": "登录", "action": "login", "enabled": false }
            ]
        });
        let norm = validate_config(&cfg).unwrap();
        assert_eq!(norm.raw["items"][0]["action"], "crash_report");
        assert_eq!(norm.items.len(), 1);
        assert_eq!(norm.items[0].id.as_deref(), Some("crash_report"));
        assert_eq!(norm.items[0].name, "上传日志");
        assert!(matches!(norm.items[0].action, Action::CrashReport));

        assert!(validate_config(&json!({
            "items": [{ "id": "crash_report", "name": "x", "action": "server_login" }]
        }))
        .is_err());
        assert!(validate_config(&json!({
            "items": [{ "id": "evil", "name": "x", "action": "command" }]
        }))
        .is_err());
        assert!(validate_config(&json!({
            "items": [{ "id": "leaderboard", "name": "x", "action": "leaderboard", "enabled": "yes" }]
        }))
        .is_err());
    }

    #[test]
    fn apply_to_registry_replaces_only_online_category() {
        let mut reg = Registry::empty();
        let before_other: usize = reg
            .categories
            .iter()
            .filter(|c| c.name != ONLINE_CATEGORY)
            .map(|c| c.items.len())
            .sum();
        let cfg = json!({ "items": [
            { "id": "leaderboard", "name": "云端排行", "desc": "新文案", "action": "leaderboard" }
        ] });
        let norm = validate_config(&cfg).unwrap();
        let data = OnlineMenuData {
            md5: md5_hex(b"{}"),
            raw: norm.raw,
            items: norm.items,
        };
        replace_registry_items(&mut reg, &data.items);
        let online = reg
            .categories
            .iter()
            .find(|c| c.name == ONLINE_CATEGORY)
            .unwrap();
        assert_eq!(online.items.len(), 1);
        assert_eq!(online.items[0].name, "云端排行");
        let after_other: usize = reg
            .categories
            .iter()
            .filter(|c| c.name != ONLINE_CATEGORY)
            .map(|c| c.items.len())
            .sum();
        assert_eq!(before_other, after_other);
    }

    #[test]
    #[ignore = "需要运行中的 Phosphor Server，并设置 PHOSPHOR_SERVER_URL"]
    fn live_online_menu_md5_cache_and_refetch_flow() {
        let cfg = server::load_config();
        let remote = fetch_remote(&cfg).expect("从服务器拉取在线服务菜单失败");
        assert_eq!(remote.md5.len(), 32);
        assert!(!remote.items.is_empty());
        let dir = std::env::temp_dir().join(format!("phosphor-online-menu-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        save_cache_to(&dir, &remote).expect("写入本地缓存失败");
        let loaded = load_local_cache_from(&dir).expect("本地缓存应通过 MD5 校验");
        assert_eq!(loaded.md5, remote.md5);
        assert_eq!(loaded.raw, remote.raw);

        // 模拟本地缓存被篡改：MD5 校验必须失败，然后重新从服务器拉取覆盖
        let menu_path = dir.join(MENU_FILE);
        let mut bytes = fs::read(&menu_path).unwrap();
        bytes[0] = b' ';
        fs::write(&menu_path, bytes).unwrap();
        let err = load_local_cache_from(&dir).expect_err("篡改后的本地缓存应校验失败");
        assert!(err.contains("MD5") || err.contains("规范格式"), "err={err}");
        let refetched = fetch_remote(&cfg).expect("重新拉取失败");
        save_cache_to(&dir, &refetched).unwrap();
        let restored = load_local_cache_from(&dir).expect("重新拉取后本地缓存应恢复");
        assert_eq!(restored.md5, remote.md5);
        let _ = fs::remove_dir_all(&dir);
    }
}