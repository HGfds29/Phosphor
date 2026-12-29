//! Phosphor 官方 DLL 插件：霓虹浪人主题。
//! 只导出 ABI 版本和 manifest，全局主题覆盖与快捷入口全部由嵌入的 JSON manifest 声明。

use std::ffi::{CString, c_char};
use std::sync::OnceLock;

static MANIFEST: OnceLock<CString> = OnceLock::new();

#[unsafe(no_mangle)]
pub extern "C" fn phosphor_plugin_abi_version() -> u32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn phosphor_plugin_manifest() -> *const c_char {
    MANIFEST
        .get_or_init(|| CString::new(include_str!("../manifest.json")).unwrap_or_default())
        .as_ptr()
}