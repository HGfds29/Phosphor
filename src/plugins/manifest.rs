//! DLL manifest 解析：条目、热键、动作与颜色字段。

use crossterm::event::KeyCode;
use serde_json::Value;

use crate::color::{Palette, Rgb};

use super::model::{Action, BuiltinModule, Hotkey, MenuItem};

pub(super) struct ParsedItem {
    pub(super) category: String,
    pub(super) item: MenuItem,
}

pub(super) fn parse_item(v: &Value, dll_index: Option<usize>) -> Result<ParsedItem, String> {
    let obj = v.as_object().ok_or("条目必须是对象")?;
    let name = str_field(obj, "name")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("缺少 name")?
        .to_string();
    let desc = str_field(obj, "desc").unwrap_or("").trim().to_string();
    let category = str_field(obj, "category")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("插件")
        .to_string();
    if category == crate::online_menu::ONLINE_CATEGORY {
        return Err("「在线服务」分类由服务器统一下发并锁定，插件不能添加或修改".into());
    }
    let action_val = obj.get("action").ok_or("缺少 action")?;
    let action = parse_action(action_val, &name, dll_index)?;
    let id = str_field(obj, "id")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());
    let requires = parse_deps(obj)?;
    Ok(ParsedItem {
        category,
        item: MenuItem {
            id,
            requires,
            name,
            desc,
            action,
        },
    })
}

/// 解析依赖声明：requires / depends_on / dependencies 任选其一，支持字符串或字符串数组。
pub(super) fn parse_deps(
    obj: &serde_json::Map<String, Value>,
) -> Result<Vec<String>, String> {
    let mut deps = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for key in ["requires", "depends_on", "dependencies"] {
        let Some(value) = obj.get(key) else {
            continue;
        };
        let push = |raw: &str, deps: &mut Vec<String>, seen: &mut std::collections::HashSet<String>| {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_ascii_lowercase()) {
                deps.push(trimmed.to_string());
            }
        };
        match value {
            Value::String(s) => push(s, &mut deps, &mut seen),
            Value::Array(arr) => {
                for (idx, v) in arr.iter().enumerate() {
                    let s = v
                        .as_str()
                        .ok_or_else(|| format!("{key}[{idx}] 必须是字符串"))?;
                    push(s, &mut deps, &mut seen);
                }
            }
            _ => return Err(format!("{key} 必须是字符串或字符串数组")),
        }
    }
    Ok(deps)
}

pub(super) fn parse_hotkey(v: &Value, dll_index: Option<usize>) -> Result<Hotkey, String> {
    let obj = v.as_object().ok_or("热键必须是对象")?;
    let raw_key = str_field(obj, "key")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("缺少 key")?;
    let key = normalize_hotkey(raw_key)
        .ok_or_else(|| format!("不支持的按键「{raw_key}」（支持单字符 / f1~f12 / enter / tab / space / backspace）"))?;
    let action_val = obj.get("action").ok_or("缺少 action")?;
    let fallback_name = format!("{raw_key} 热键");
    let action = parse_action(action_val, &fallback_name, dll_index)?;
    let name = str_field(obj, "name")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&fallback_name)
        .to_string();
    Ok(Hotkey { key, name, action })
}

fn parse_action(v: &Value, default_title: &str, dll_index: Option<usize>) -> Result<Action, String> {
    let obj = v.as_object().ok_or("action 必须是对象")?;
    let ty = str_field(obj, "type")
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if matches!(
        ty.as_str(),
        "plugin_center"
            | "plugin_store"
            | "leaderboard"
            | "ranking"
            | "crash_report"
            | "crash"
            | "server_login"
            | "server_logout"
            | "check_update"
    ) {
        return Err("在线服务模块由服务器统一下发并锁定，插件不能自定义这些动作".into());
    }
    match ty.as_str() {
        "builtin" => {
            let module = str_field(obj, "module")
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let m = match module.as_str() {
                "music_spectrum" | "spectrum" | "music" => BuiltinModule::MusicSpectrum,
                "render3d" | "3d" | "render" => BuiltinModule::Render3d,
                "falling_sand" | "sand" => BuiltinModule::FallingSand,
                "hyperdrive" | "warp" | "star" | "tunnel" => BuiltinModule::Hyperdrive,
                "cyber_eye" | "eye" | "iris" => BuiltinModule::CyberEye,
                "sysmon" | "sys_monitor" | "monitor" => BuiltinModule::SysMonitor,
                "matrix_rain" | "matrix" | "rain" => BuiltinModule::MatrixRain,
                "clock" => BuiltinModule::Clock,
                "wireframe" | "wire" => BuiltinModule::Wireframe,
                "code_stream" | "code" | "binary" => BuiltinModule::CodeStream,
                "neon_city" | "city" | "neon" => BuiltinModule::NeonCity,
                "lenia" | "nebula" | "particles" => BuiltinModule::Lenia,
                "image_art" | "image" | "art" | "picture" => BuiltinModule::ImageArt,
                "split_view" | "split" | "multiview" => BuiltinModule::SplitView,
                "screensaver" | "screensave" => BuiltinModule::Screensaver,
                _ => return Err(format!("未知内置模块「{module}」")),
            };
            Ok(Action::Builtin(m))
        }
        "text" => {
            let content = str_field(obj, "content")
                .ok_or("text 动作缺少 content")?
                .to_string();
            let title = str_field(obj, "title")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(default_title)
                .to_string();
            Ok(Action::Text { title, content })
        }
        "command" => {
            let command = str_field(obj, "command")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("command 动作缺少 command")?
                .to_string();
            Ok(Action::Command { command })
        }
        "url" => {
            let url = str_field(obj, "url")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("url 动作缺少 url")?
                .to_string();
            if !(url.starts_with("http://")
                || url.starts_with("https://")
                || url.starts_with("mailto:"))
            {
                return Err("url 必须以 http:// / https:// / mailto: 开头".into());
            }
            Ok(Action::Url { url })
        }
        "achievements" | "badges" => Ok(Action::Achievements),
        "dll" => {
            let plugin = dll_index
                .ok_or("manifest 未绑定 DLL，不能使用 dll 动作；dll 动作只能由 DLL 插件 manifest 提供")?;
            let id = str_field(obj, "id")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("dll 动作缺少 id")?
                .to_string();
            Ok(Action::Dll { plugin, action: id })
        }
        "dll_module" => {
            let plugin = dll_index.ok_or(
                "manifest 未绑定 DLL，不能使用 dll_module 动作；dll_module 只能由 DLL 插件 manifest 提供",
            )?;
            let id = str_field(obj, "id")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("dll_module 动作缺少 id")?
                .to_string();
            Ok(Action::DllModule {
                plugin,
                action: id,
            })
        }
        _ => Err(format!("未知 action.type「{ty}」")),
    }
}

pub(super) fn str_field<'a>(obj: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str)
}

pub(super) fn parse_hex_color(s: &str) -> Option<Rgb> {
    let hex = s.trim().strip_prefix('#').unwrap_or(s.trim());
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    Some(Rgb::from_hex(v))
}

pub(super) fn custom_palette(name: &str, stops: Vec<Rgb>) -> &'static Palette {
    let name: &'static str = Box::leak(format!("{name} 自定义").into_boxed_str());
    let stops: &'static [Rgb] = Box::leak(stops.into_boxed_slice());
    Box::leak(Box::new(Palette { name, stops }))
}

/// 规范化按键名：单字符统一小写，f1~f12 统一小写
fn normalize_hotkey(raw: &str) -> Option<String> {
    let s = raw.trim().to_ascii_lowercase();
    if s == "space" || s == "enter" || s == "tab" || s == "backspace" {
        return Some(s);
    }
    if let Some(n) = s.strip_prefix('f') {
        if let Ok(num) = n.parse::<u8>() {
            if (1..=12).contains(&num) && n == num.to_string() {
                return Some(s);
            }
        }
        return None;
    }
    let mut chars = s.chars();
    let c = chars.next()?;
    if chars.next().is_none() && c.is_ascii_graphic() {
        Some(s)
    } else {
        None
    }
}

pub(super) fn key_matches(key: &str, code: &KeyCode) -> bool {
    match code {
        KeyCode::F(n) => key == format!("f{n}"),
        KeyCode::Enter => key == "enter",
        KeyCode::Tab => key == "tab",
        KeyCode::Backspace => key == "backspace",
        KeyCode::Char(' ') => key == "space",
        KeyCode::Char(c) => {
            let lower = c.to_ascii_lowercase();
            key.chars().count() == 1 && key.starts_with(lower)
        }
        _ => false,
    }
}
