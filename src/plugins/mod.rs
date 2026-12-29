//! Phosphor 插件系统：读取 `<exe>/Config/plugins/*.json` 与 `*.dll`，动态扩展菜单、主题与热键。
//!
//! 设计目标：JSON 插件纯声明式、无需编译、离线可用；DLL 插件通过稳定 C ABI 提供原生动作与自绘模块。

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
