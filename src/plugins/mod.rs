//! Phosphor 插件系统：只读取 `<exe>/Config/plugins/*.dll`，动态扩展菜单、主题与热键。
//!
//! 旧的 `.json` 插件文件已停用并被忽略；所有插件都是 DLL，通过稳定 C ABI 导出
//! `phosphor_plugin_manifest`（UTF-8 JSON 文本）、原生动作与自绘全屏模块。

pub mod exec;

mod defaults;
mod dll;
mod manifest;
mod model;
mod registry;
#[cfg(test)]
mod tests;

pub(crate) use defaults::ensure_default_files;
pub(crate) use model::{Action, BuiltinModule, MenuCategory, MenuItem};
pub(crate) use registry::Registry;
#[cfg(test)]
pub(crate) use registry::builtin_categories;
