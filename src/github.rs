//! GitHub 分发：新版本检查/下载与插件仓库索引/下载都直接走 GitHub，不再经过 Phosphor 服务器。
//!
//! 更新读取仓库的 Latest Release，插件目录读取仓库 `plugin-repo/index.json`。

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::blocking::Client;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub(crate) const GITHUB_REPO: &str = "HGfds29/Phosphor";
pub(crate) const GITHUB_BRANCH: &str = "main";
pub(crate) const PLUGIN_INDEX_PATH: &str = "plugin-repo/index.json";
const API_BASE: &str = "https://api.github.com";
const MAX_UPDATE_BYTES: usize = 200 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(crate) struct UpdateInfo {
    pub version: String,
    pub notes: String,
    pub size: i64,
    pub sha256: Option<String>,
    pub mandatory: bool,
    pub download_url: String,
    pub asset_name: String,
}

#[derive(Clone, Debug)]
pub(crate) struct UpdateCheck {
    pub current: String,
    pub update_available: bool,
    pub latest: Option<UpdateInfo>,
}

#[derive(Clone, Debug)]
pub(crate) struct GitHubError {
    pub message: String,
    pub status: Option<u16>,
}

impl std::fmt::Display for GitHubError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl GitHubError {
    pub(crate) fn local(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: None,
        }
    }
}

pub(crate) fn plugin_index_url() -> String {
    format!(
        "https://raw.githubusercontent.com/{}/{}/{}",
        GITHUB_REPO, GITHUB_BRANCH, PLUGIN_INDEX_PATH
    )
}

pub(crate) fn releases_latest_url() -> String {
    format!("{API_BASE}/repos/{GITHUB_REPO}/releases/latest")
}

fn user_agent() -> String {
    format!("Phosphor/{}", crate::version::APP_VERSION)
}

fn github_token() -> Option<String> {
    std::env::var("PHOSPHOR_GITHUB_TOKEN")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub(crate) fn http_client(timeout_secs: u64) -> Result<Client, GitHubError> {
    Client::builder()
        .connect_timeout(Duration::from_secs(timeout_secs.min(15)))
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| GitHubError::local(format!("创建 HTTP 客户端失败：{e}")))
}

fn net_error(e: reqwest::Error, what: &str) -> GitHubError {
    if e.is_timeout() {
        GitHubError::local(format!("{what}超时，请检查网络连接"))
    } else if e.is_connect() {
        GitHubError::local(format!("{what}失败：无法连接 GitHub，请检查网络"))
    } else {
        GitHubError::local(format!("{what}失败：{e}"))
    }
}

fn parse_http_error(status: u16, body: &str) -> GitHubError {
    let api_msg = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_string));
    let message = match status {
        404 => "GitHub 资源不存在（仓库、Release 或插件索引可能还没发布）".to_string(),
        403 if api_msg
            .as_deref()
            .map(|m| m.to_ascii_lowercase().contains("rate limit"))
            .unwrap_or(false) =>
        {
            "GitHub API 请求过于频繁，可设置环境变量 PHOSPHOR_GITHUB_TOKEN 提高限额".to_string()
        }
        _ => match api_msg {
            Some(m) => format!("GitHub 返回错误（HTTP {status}）：{m}"),
            None => format!("GitHub 返回错误（HTTP {status}）"),
        },
    };
    GitHubError {
        message,
        status: Some(status),
    }
}

fn github_get_json(url: &str) -> Result<Value, GitHubError> {
    if !url.starts_with("https://api.github.com/") {
        return Err(GitHubError::local("只允许访问 GitHub API 地址"));
    }
    let client = http_client(10)?;
    let mut req = client
        .get(url)
        .header("User-Agent", user_agent())
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(token) = github_token() {
        req = req.bearer_auth(token);
    }
    let resp = req.send().map_err(|e| net_error(e, "访问 GitHub "))?;
    let status = resp.status().as_u16();
    let text = resp
        .text()
        .map_err(|e| GitHubError::local(format!("读取 GitHub 响应失败：{e}")))?;
    if !(200..300).contains(&status) {
        return Err(parse_http_error(status, &text));
    }
    serde_json::from_str(&text)
        .map_err(|e| GitHubError::local(format!("GitHub 返回了无效 JSON：{e}")))
}

/// 只允许从 GitHub 自己的域名下载，避免插件索引/更新响应把客户端引到别的站
pub(crate) fn is_github_download_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.starts_with("https://github.com/")
        || trimmed.starts_with("https://raw.githubusercontent.com/")
        || trimmed.starts_with("https://objects.githubusercontent.com/")
        || trimmed.starts_with("https://release-assets.githubusercontent.com/")
}

/// 下载 GitHub 公开文件并限制最大字节数
pub(crate) fn download_bytes(url: &str, max_bytes: usize) -> Result<Vec<u8>, GitHubError> {
    if !is_github_download_url(url) {
        return Err(GitHubError::local(
            "下载地址不是 GitHub 域名，已拒绝（只允许 GitHub 分发）",
        ));
    }
    // 更新包可能有几 MB 到几十 MB，GitHub 在国内网络下可能很慢（实测 8 MB 约 5 分钟），
    // 连接超时仍由 http_client 限制为 15 秒，整体下载给足 30 分钟。
    let client = http_client(1800)?;
    let resp = client
        .get(url.trim())
        .header("User-Agent", user_agent())
        .send()
        .map_err(|e| net_error(e, "下载"))?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let text = resp.text().unwrap_or_default();
        return Err(parse_http_error(status, &text));
    }
    if let Some(len) = resp.content_length() {
        if len as usize > max_bytes {
            return Err(GitHubError::local(format!(
                "文件过大（{} 字节，上限 {} 字节）",
                len, max_bytes
            )));
        }
    }
    let bytes = resp
        .bytes()
        .map_err(|e| GitHubError::local(format!("读取下载内容失败：{e}")))?;
    if bytes.len() > max_bytes {
        return Err(GitHubError::local(format!(
            "文件过大（{} 字节，上限 {} 字节）",
            bytes.len(),
            max_bytes
        )));
    }
    Ok(bytes.to_vec())
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// 解析版本号数字段：去掉 v 前缀，非数字段按 0 处理，缺失段补 0
pub(crate) fn version_parts(v: &str) -> Vec<u64> {
    v.trim()
        .trim_start_matches(['v', 'V'])
        .split('-')
        .next()
        .unwrap_or("")
        .split('.')
        .map(|p| p.parse::<u64>().unwrap_or(0))
        .collect()
}

pub(crate) fn compare_versions(a: &str, b: &str) -> Ordering {
    let pa = version_parts(a);
    let pb = version_parts(b);
    let len = pa.len().max(pb.len());
    for i in 0..len {
        let x = pa.get(i).copied().unwrap_or(0);
        let y = pb.get(i).copied().unwrap_or(0);
        match x.cmp(&y) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    Ordering::Equal
}

fn release_asset(v: &Value) -> Option<&Value> {
    let assets = v.get("assets")?.as_array()?;
    assets
        .iter()
        .filter(|a| {
            let name = a.get("name").and_then(Value::as_str).unwrap_or("");
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".exe")
                && a.get("browser_download_url")
                    .and_then(Value::as_str)
                    .map(|u| u.starts_with("https://github.com/"))
                    .unwrap_or(false)
        })
        .max_by_key(|a| {
            let name = a
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let mut score = 0i32;
            if name.starts_with("phosphor") {
                score += 4;
            }
            if name.contains("win") {
                score += 2;
            }
            if name.contains("x64") || name.contains("x86_64") {
                score += 1;
            }
            score
        })
}

fn update_info_from_release(v: &Value, version: &str) -> Result<UpdateInfo, GitHubError> {
    let asset = release_asset(v)
        .ok_or_else(|| GitHubError::local("最新 Release 没有可用的 Windows .exe 附件"))?;
    let download_url = asset
        .get("browser_download_url")
        .and_then(Value::as_str)
        .ok_or_else(|| GitHubError::local("Release 附件缺少 browser_download_url"))?
        .to_string();
    let asset_name = asset
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Phosphor.exe")
        .to_string();
    let size = asset.get("size").and_then(Value::as_u64).unwrap_or(0) as i64;
    let sha256 = asset
        .get("digest")
        .and_then(Value::as_str)
        .map(|d| d.trim_start_matches("sha256:").to_ascii_lowercase())
        .filter(|d| d.len() == 64 && d.chars().all(|c| c.is_ascii_hexdigit()));
    let notes = v
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Ok(UpdateInfo {
        version: version.to_string(),
        notes,
        size,
        sha256,
        mandatory: false,
        download_url,
        asset_name,
    })
}

pub(crate) fn parse_release(v: &Value, current_version: &str) -> Result<UpdateCheck, GitHubError> {
    let tag = v
        .get("tag_name")
        .and_then(Value::as_str)
        .or_else(|| v.get("name").and_then(Value::as_str))
        .map(|s| s.trim().trim_start_matches(['v', 'V']).to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| GitHubError::local("Release 缺少 tag_name 版本号"))?;
    let current = current_version.trim().to_string();
    let available = compare_versions(&tag, &current) == Ordering::Greater;
    let latest = if available {
        Some(update_info_from_release(v, &tag)?)
    } else {
        None
    };
    Ok(UpdateCheck {
        current,
        update_available: available,
        latest,
    })
}

/// 从 GitHub 仓库的 Latest Release 检查更新（无需登录服务器）
pub(crate) fn check_update(current_version: &str) -> Result<UpdateCheck, GitHubError> {
    let v = github_get_json(&releases_latest_url())?;
    parse_release(&v, current_version)
}

fn safe_version_part(v: &str) -> String {
    let s: String = v
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    if s.is_empty() { "unknown".into() } else { s }
}

/// 从 GitHub Release 下载更新 exe 到 Config/updates/，若资产带 digest 则校验 sha256
pub(crate) fn download_update(
    info: &UpdateInfo,
    dest_dir: &Path,
) -> Result<PathBuf, GitHubError> {
    let bytes = download_bytes(&info.download_url, MAX_UPDATE_BYTES)?;
    if let Some(expected) = info.sha256.as_deref() {
        let actual = sha256_hex(&bytes);
        if !expected.eq_ignore_ascii_case(&actual) {
            return Err(GitHubError::local(format!(
                "更新包校验失败：sha256 不匹配（期望 {expected}，实际 {actual}）"
            )));
        }
    }
    fs::create_dir_all(dest_dir)
        .map_err(|e| GitHubError::local(format!("创建更新目录失败：{e}")))?;
    let file_name = format!("Phosphor-v{}.exe", safe_version_part(&info.version));
    let path = dest_dir.join(file_name);
    let tmp = dest_dir.join("Phosphor-update.download");
    fs::write(&tmp, &bytes)
        .map_err(|e| GitHubError::local(format!("写入更新文件失败：{e}")))?;
    if path.exists() {
        let _ = fs::remove_file(&path);
    }
    fs::rename(&tmp, &path).map_err(|e| GitHubError::local(format!("保存更新文件失败：{e}")))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compares_five_part_versions_numerically() {
        assert_eq!(compare_versions("0.2.0.0.0000", "0.1.9.9.9999"), Ordering::Greater);
        assert_eq!(compare_versions("v0.2.0.0.0001", "0.2.0.0.0000"), Ordering::Greater);
        assert_eq!(compare_versions("0.2.0.0.0000", "0.2.0.0.0000"), Ordering::Equal);
        assert_eq!(compare_versions("0.2.0", "0.2.0.0.0000"), Ordering::Equal);
        assert_eq!(compare_versions("0.2.0.1.0000", "0.2.0.0.9999"), Ordering::Greater);
    }

    #[test]
    fn parses_github_release_with_digest_and_asset() {
        let digest = "a".repeat(64);
        let v = json!({
            "tag_name": "v0.3.0.0.0000",
            "body": "新模块\n修复若干问题",
            "assets": [
                { "name": "notes.txt", "size": 10, "browser_download_url": "https://github.com/HGfds29/Phosphor/releases/download/v0.3.0/notes.txt" },
                { "name": "Phosphor.exe", "size": 123456, "digest": format!("sha256:{digest}"), "browser_download_url": "https://github.com/HGfds29/Phosphor/releases/download/v0.3.0/Phosphor.exe" }
            ]
        });
        let check = parse_release(&v, "0.2.0.0.0000").unwrap();
        assert!(check.update_available);
        let latest = check.latest.unwrap();
        assert_eq!(latest.version, "0.3.0.0.0000");
        assert_eq!(latest.size, 123456);
        assert_eq!(latest.sha256.as_deref(), Some(digest.as_str()));
        assert_eq!(latest.asset_name, "Phosphor.exe");
        assert!(latest.download_url.starts_with("https://github.com/"));
        assert!(latest.notes.contains("新模块"));

        let same = parse_release(&v, "0.3.0.0.0000").unwrap();
        assert!(!same.update_available);
        assert!(same.latest.is_none());
    }

    #[test]
    fn release_without_exe_asset_is_rejected_only_when_newer() {
        let v = json!({
            "tag_name": "v0.3.0.0.0000",
            "assets": [ { "name": "source.zip", "browser_download_url": "https://github.com/HGfds29/Phosphor/releases/download/x/source.zip" } ]
        });
        assert!(parse_release(&v, "0.2.0.0.0000").is_err());
        assert!(parse_release(&v, "0.3.0.0.0000").is_ok());
    }

    #[test]
    fn only_github_download_hosts_are_allowed() {
        assert!(is_github_download_url(
            "https://github.com/HGfds29/Phosphor/releases/download/v1/Phosphor.exe"
        ));
        assert!(is_github_download_url(
            "https://raw.githubusercontent.com/HGfds29/Phosphor/main/plugin-repo/index.json"
        ));
        assert!(!is_github_download_url("https://example.com/evil.exe"));
        assert!(!is_github_download_url("http://github.com/file"));
        assert!(!is_github_download_url("https://github.com.evil.com/file"));
    }

    #[test]
    fn sha256_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn plugin_index_url_points_to_github_raw() {
        let url = plugin_index_url();
        assert!(url.starts_with("https://raw.githubusercontent.com/HGfds29/Phosphor/main/"));
        assert!(url.ends_with("plugin-repo/index.json"));
    }

    #[test]
    #[ignore = "需要联网访问 GitHub 真实 Release 和插件索引"]
    fn live_github_update_check_and_plugin_index() {
        let check = check_update("0.2.0.0.0000").expect("在线检查更新失败");
        assert!(check.update_available, "应检测到比 0.2.0.0.0000 更新的 Release");
        let latest = check.latest.expect("应返回最新版本信息");
        assert_eq!(latest.asset_name, "Phosphor.exe");
        assert!(latest.size > 0);
        assert!(latest.sha256.as_deref().map(|s| s.len() == 64).unwrap_or(false));

        let raw = download_bytes(&plugin_index_url(), 2 * 1024 * 1024)
            .expect("在线下载插件索引失败");
        let text = String::from_utf8(raw).expect("插件索引不是 UTF-8");
        let parsed: Value = serde_json::from_str(&text).expect("插件索引不是合法 JSON");
        assert!(parsed.get("plugins").and_then(Value::as_array).is_some());
    }
}