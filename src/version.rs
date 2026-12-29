//! 对外展示与上报的应用版本号。
//!
//! Cargo 只允许三段 SemVer，所以界面标题、登录/更新检查实际使用的版本号
//! 统一放在这里，避免各处回退到 `CARGO_PKG_VERSION`。
//!
//! 版本号共 5 段：`Major.Minor.Patch.Hotfix.Build`
//! - `Major`：主版本，大重写或不兼容改动
//! - `Minor`：次级大更新
//! - `Patch`：中型更新
//! - `Hotfix`：同一补丁分支内的迭代、小修复
//! - `Build`：内部构建计数器（四位补零，每次构建/发布递增）

pub const APP_VERSION: &str = "0.3.3.0.0017";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_five_numeric_segments() {
        assert_eq!(APP_VERSION, "0.3.3.0.0017");
        let parts: Vec<&str> = APP_VERSION.split('.').collect();
        assert_eq!(parts.len(), 5);
        assert!(parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())));
    }
}