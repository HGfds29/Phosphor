//! 配置目录与初始化：exe 目录下的 Config 文件夹（含 plugins 插件目录）

use std::io;
use std::path::PathBuf;

/// 默认配置文件内容
const DEFAULT_CONFIG: &str = r#"# Phosphor 配置文件（首次运行时自动生成）
version = "0.2.2.4.0008"

# 配色方案：random 表示每次启动随机
palette = "random"

# 插件放在 Config/plugins/*.json，详见 Config/plugins/README.txt
"#;

/// 当前 exe 所在目录
pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(|p| p.to_path_buf())
}

/// 配置文件夹路径：<exe 目录>\Config
pub fn config_dir() -> Option<PathBuf> {
    exe_dir().map(|d| d.join("Config"))
}

/// 插件目录路径：<exe 目录>\Config\plugins
pub fn plugins_dir() -> Option<PathBuf> {
    config_dir().map(|d| d.join("plugins"))
}

/// 确保 Config 文件夹存在（不存在就创建）
pub fn ensure_config_dir() -> io::Result<PathBuf> {
    let dir = config_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "找不到 exe 所在目录"))?;
    if !dir.exists() {
        std::fs::create_dir_all(&dir)?;
    }
    Ok(dir)
}

/// 确保默认配置文件存在（不存在就写入默认内容）
pub fn ensure_config_file() -> io::Result<PathBuf> {
    let dir = ensure_config_dir()?;
    let file = dir.join("config.toml");
    if !file.exists() {
        std::fs::write(&file, DEFAULT_CONFIG)?;
    }
    Ok(file)
}

/// 确保插件目录存在，并生成插件 README 与示例插件（不覆盖已有文件）
pub fn ensure_plugins_dir() -> io::Result<PathBuf> {
    let dir = plugins_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "找不到 exe 所在目录"))?;
    if !dir.exists() {
        std::fs::create_dir_all(&dir)?;
    }
    crate::plugins::ensure_default_files(&dir)?;
    Ok(dir)
}

/// 启动初始化：准备配置目录、默认配置文件和插件目录
pub fn init() -> io::Result<()> {
    ensure_config_file()?;
    ensure_plugins_dir()?;
    crate::server::ensure_default_config()?;
    Ok(())
}