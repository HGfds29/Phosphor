//! Phosphor 官方 DLL 插件：星沙锻造场（Star Sandbox）。
//!
//! 提供两个 Braille 自绘全屏模块（旋涡星系 galaxy、引力星沙 gravity）和一个原生 invoke 动作。
//! 所有 extern "C" 导出均用 catch_unwind 包裹，不允许 panic 跨越 C ABI 边界。

mod canvas;
mod galaxy;
mod gravity;

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;

use canvas::Rgb;
use galaxy::GalaxyState;
use gravity::GravityState;

static MANIFEST: OnceLock<CString> = OnceLock::new();

thread_local! {
    static LAST_OUT: RefCell<CString> = RefCell::new(CString::new("").unwrap());
    static MODULES: RefCell<HashMap<String, ActiveModule>> = RefCell::new(HashMap::new());
}

enum ActiveModule {
    Galaxy(GalaxyState),
    Gravity(GravityState),
}

struct FrameContext {
    cols: usize,
    rows: usize,
    time_ms: u64,
    palette_name: String,
    stops: Vec<Rgb>,
}

fn parse_ctx(ctx_ptr: *const c_char) -> FrameContext {
    let default_stops: Vec<Rgb> = vec![(0, 245, 212), (0, 187, 249), (155, 93, 229), (241, 91, 181)];
    if ctx_ptr.is_null() {
        return FrameContext {
            cols: 100,
            rows: 30,
            time_ms: 0,
            palette_name: "默认".into(),
            stops: default_stops,
        };
    }
    let raw = unsafe { CStr::from_ptr(ctx_ptr) }.to_string_lossy();
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return FrameContext {
            cols: 100,
            rows: 30,
            time_ms: 0,
            palette_name: "默认".into(),
            stops: default_stops,
        };
    };
    let cols = v.get("cols").and_then(|x| x.as_u64()).unwrap_or(100) as usize;
    let rows = v.get("rows").and_then(|x| x.as_u64()).unwrap_or(30) as usize;
    let time_ms = v.get("time_ms").and_then(|x| x.as_u64()).unwrap_or(0);
    let palette_name = v
        .get("palette")
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
        .unwrap_or("默认")
        .to_string();
    let mut stops = Vec::new();
    if let Some(arr) = v
        .get("palette")
        .and_then(|p| p.get("stops"))
        .and_then(|s| s.as_array())
    {
        for item in arr {
            if let Some(rgb) = item.as_array()
                && rgb.len() == 3
            {
                let r = rgb[0].as_u64().unwrap_or(128) as u8;
                let g = rgb[1].as_u64().unwrap_or(128) as u8;
                let b = rgb[2].as_u64().unwrap_or(128) as u8;
                stops.push((r, g, b));
            }
        }
    }
    if stops.is_empty() {
        stops = default_stops;
    }
    FrameContext {
        cols: cols.clamp(20, 500),
        rows: rows.clamp(10, 200),
        time_ms,
        palette_name,
        stops,
    }
}

fn out_ptr(msg: String) -> *const c_char {
    LAST_OUT.with(|cell| {
        *cell.borrow_mut() = CString::new(msg).unwrap_or_default();
        cell.borrow().as_ptr()
    })
}

fn cstr_lossy<'a>(ptr: *const c_char) -> std::borrow::Cow<'a, str> {
    if ptr.is_null() {
        std::borrow::Cow::Borrowed("")
    } else {
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy()
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn phosphor_plugin_abi_version() -> u32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn phosphor_plugin_manifest() -> *const c_char {
    MANIFEST
        .get_or_init(|| {
            CString::new(
                r##"{
  "schema": 1,
  "id": "star-sandbox",
  "name": "星沙锻造场",
  "version": "1.0.0",
  "author": "HGfds29",
  "description": "原生 Braille 自绘视觉插件：旋涡星系与引力星沙，支持实时交互并跟随主菜单调色板变色",
  "enabled": true,
  "items": [
    {
      "category": "星沙锻造场",
      "id": "star-sandbox-galaxy",
      "name": "旋涡星系",
      "desc": "原生 DLL 自绘 Braille 星系：差分自转、倾角调节与超新星爆发（F8 直达）",
      "action": { "type": "dll_module", "id": "galaxy" }
    },
    {
      "category": "星沙锻造场",
      "id": "star-sandbox-gravity",
      "name": "引力星沙",
      "desc": "交互式 N 体引力沙盒：准星发射星体、单核/双核切换与 G 值调节",
      "action": { "type": "dll_module", "id": "gravity" }
    },
    {
      "category": "星沙锻造场",
      "id": "star-sandbox-about",
      "name": "引擎自检",
      "desc": "调用 DLL 原生函数，返回插件版本与运行状态",
      "action": { "type": "dll", "id": "about" }
    }
  ],
  "hotkeys": [
    {
      "key": "f8",
      "name": "旋涡星系（星沙锻造场）",
      "action": { "type": "dll_module", "id": "galaxy" }
    }
  ]
}"##
                .to_string(),
            )
            .unwrap_or_default()
        })
        .as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn phosphor_plugin_invoke(action_id: *const c_char) -> *const c_char {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let id = cstr_lossy(action_id);
        if id == "about" {
            "星沙锻造场 v1.0.0 · 原生 Braille 引擎在线（2 个自绘模块：旋涡星系 / 引力星沙）".to_string()
        } else {
            format!("星沙锻造场：未识别的原生动作「{id}」")
        }
    }));
    match result {
        Ok(msg) => out_ptr(msg),
        Err(_) => out_ptr("星沙锻造场：动作执行异常已拦截".to_string()),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn phosphor_plugin_module_render(
    action_id: *const c_char,
    ctx_json: *const c_char,
) -> *const c_char {
    let fallback = "\x1b[1;1H模块状态异常，请按 Esc 返回主菜单。".to_string();
    let result = catch_unwind(AssertUnwindSafe(|| {
        let id = cstr_lossy(action_id).to_string();
        let ctx = parse_ctx(ctx_json);
        let mut rendered = None;
        MODULES.with(|cell| {
            let mut map = cell.borrow_mut();
            match id.as_str() {
                "galaxy" => {
                    let state = map
                        .entry(id.clone())
                        .or_insert_with(|| ActiveModule::Galaxy(GalaxyState::new()));
                    if let ActiveModule::Galaxy(g) = state {
                        rendered = Some(g.render(&ctx));
                    }
                }
                "gravity" => {
                    let state = map
                        .entry(id.clone())
                        .or_insert_with(|| ActiveModule::Gravity(GravityState::new()));
                    if let ActiveModule::Gravity(g) = state {
                        rendered = Some(g.render(&ctx));
                    }
                }
                _ => {}
            }
        });
        rendered.unwrap_or_else(|| format!("\x1b[1;1H未知模块：{id}（按 Esc 返回）"))
    }));
    out_ptr(result.unwrap_or_else(|_| fallback))
}

#[unsafe(no_mangle)]
pub extern "C" fn phosphor_plugin_module_event(
    action_id: *const c_char,
    event_json: *const c_char,
) -> i32 {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let id = cstr_lossy(action_id).to_string();
        let ev = cstr_lossy(event_json);
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&ev) else {
            return 0;
        };
        if v.get("type").and_then(|t| t.as_str()) != Some("key") {
            return 0;
        }
        let key = v.get("key").and_then(|k| k.as_str()).unwrap_or("");
        let shift = v.get("shift").and_then(|s| s.as_bool()).unwrap_or(false);
        if key.eq_ignore_ascii_case("q") {
            return 1;
        }
        let mut handled_exit = 0;
        MODULES.with(|cell| {
            let mut map = cell.borrow_mut();
            match map.get_mut(&id) {
                Some(ActiveModule::Galaxy(g)) => {
                    if g.event(key, shift) != 0 {
                        handled_exit = 1;
                    }
                }
                Some(ActiveModule::Gravity(g)) => {
                    if g.event(key, shift) != 0 {
                        handled_exit = 1;
                    }
                }
                None => {}
            }
        });
        handled_exit
    }));
    result.unwrap_or(1)
}

#[unsafe(no_mangle)]
pub extern "C" fn phosphor_plugin_module_close(action_id: *const c_char) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let id = cstr_lossy(action_id).to_string();
        MODULES.with(|cell| {
            cell.borrow_mut().remove(&id);
        });
    }));
}
