//! DLL 原生插件 ABI：函数指针类型、已加载插件包装与调用。

use std::ffi::{CStr, CString};
use std::os::raw::c_char;

use libloading::Library;

/// DLL 插件 ABI 版本，插件导出函数必须返回这个数
pub(super) const DLL_PLUGIN_ABI_VERSION: u32 = 1;

pub(super) type DllVersionFn = unsafe extern "C" fn() -> u32;
pub(super) type DllManifestFn = unsafe extern "C" fn() -> *const c_char;
pub(super) type DllInvokeFn = unsafe extern "C" fn(*const c_char) -> *const c_char;
pub(super) type DllModuleRenderFn =
    unsafe extern "C" fn(*const c_char, *const c_char) -> *const c_char;
pub(super) type DllModuleEventFn = unsafe extern "C" fn(*const c_char, *const c_char) -> i32;
pub(super) type DllModuleCloseFn = unsafe extern "C" fn(*const c_char);

pub(super) struct LoadedPlugin {
    pub(super) label: String,
    pub(super) _lib: Library,
    pub(super) invoke: Option<DllInvokeFn>,
    pub(super) module_render: Option<DllModuleRenderFn>,
    pub(super) module_event: Option<DllModuleEventFn>,
    pub(super) module_close: Option<DllModuleCloseFn>,
}

impl LoadedPlugin {
    /// 调用插件的 phosphor_plugin_invoke，返回给菜单底栏显示的文本
    pub(super) fn call(&self, action: &str) -> String {
        let Some(invoke) = self.invoke else {
            return format!("DLL 插件 {} 没有导出 phosphor_plugin_invoke", self.label);
        };
        let Ok(c_id) = CString::new(action) else {
            return "DLL 动作 id 含 NUL 字符，无法调用".to_string();
        };
        let ptr = unsafe { invoke(c_id.as_ptr()) };
        if ptr.is_null() {
            return format!("DLL 插件 {} 的 {} 返回了空指针", self.label, action);
        }
        // 约定：DLL 返回的字符串在下次调用前有效，宿主立即拷贝成 String
        let msg = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned();
        if msg.trim().is_empty() {
            format!("DLL 插件 {} 已执行 {}", self.label, action)
        } else {
            msg
        }
    }

    /// 调用 phosphor_plugin_module_render(action_id, ctx_json)，返回一帧原始 ANSI 文本
    pub(super) fn render_module(&self, action: &str, ctx_json: &str) -> Result<String, String> {
        let Some(render) = self.module_render else {
            return Err(format!(
                "DLL 插件 {} 没有导出 phosphor_plugin_module_render，无法运行模块 {action}",
                self.label
            ));
        };
        let id = CString::new(action).map_err(|_| "模块动作 id 含 NUL 字符".to_string())?;
        let ctx = CString::new(ctx_json).map_err(|_| "模块上下文含 NUL 字符".to_string())?;
        let ptr = unsafe { render(id.as_ptr(), ctx.as_ptr()) };
        if ptr.is_null() {
            return Err(format!(
                "DLL 插件 {} 的模块 {} 渲染返回了空指针",
                self.label, action
            ));
        }
        Ok(unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned())
    }

    /// 转发按键/缩放事件；插件未导出事件函数时返回 0（继续运行）
    pub(super) fn send_module_event(&self, action: &str, event_json: &str) -> Result<i32, String> {
        let Some(handler) = self.module_event else {
            return Ok(0);
        };
        let id = CString::new(action).map_err(|_| "模块动作 id 含 NUL 字符".to_string())?;
        let ev = CString::new(event_json).map_err(|_| "模块事件含 NUL 字符".to_string())?;
        Ok(unsafe { handler(id.as_ptr(), ev.as_ptr()) })
    }

    pub(super) fn close_module(&self, action: &str) {
        let Some(close) = self.module_close else {
            return;
        };
        let Ok(id) = CString::new(action) else {
            return;
        };
        unsafe { close(id.as_ptr()) };
    }
}
