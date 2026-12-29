//! 在线插件中心：从 GitHub 读取插件索引，只下载 DLL 插件到 Config/plugins，并支持卸载。
//! 旧的 JSON 插件已停用；插件分发完全走 GitHub，不再经过 Phosphor 服务器。

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::queue;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use serde_json::Value;

use crate::color::{gradient_cycle, Palette, Rgb};
use crate::github;
use crate::ui::{
    draw_too_small, display_width, fg, gradient_rule_plain, put_at, queue_clear_screen,
    terminal_cols_rows, truncate_width,
};

use super::braille::BG;

const MIN_COLS: usize = 50;
const MIN_ROWS: usize = 16;
const WHITE: Rgb = Rgb::new(240, 248, 255);
const MAX_PLUGIN_BYTES: usize = 20 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PluginEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub category: String,
    pub description: String,
    pub file: String,
    pub url: String,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct Catalog {
    plugins: Vec<PluginEntry>,
    skipped: usize,
}

fn safe_plugin_file_name(file: &str) -> bool {
    if file.is_empty() || file.len() > 80 {
        return false;
    }
    if file.contains('/') || file.contains('\\') || file.contains("..") {
        return false;
    }
    if !file
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return false;
    }
    let lower = file.to_ascii_lowercase();
    lower.ends_with(".dll") && !lower.starts_with('.')
}

fn parse_catalog(text: &str) -> Result<Catalog, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("插件索引不是有效 JSON：{e}"))?;
    let arr = v
        .get("plugins")
        .and_then(Value::as_array)
        .ok_or_else(|| "插件索引缺少 plugins 数组".to_string())?;
    let mut cat = Catalog::default();
    for item in arr {
        let field = |k: &str| {
            item.get(k)
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_string()
        };
        let id = field("id");
        let name = field("name");
        let file = field("file");
        let url = field("url");
        let sha = field("sha256");
        let sha = if sha.len() == 64 && sha.chars().all(|c| c.is_ascii_hexdigit()) {
            Some(sha.to_ascii_lowercase())
        } else {
            None
        };
        let valid = !id.is_empty()
            && !name.is_empty()
            && safe_plugin_file_name(&file)
            && github::is_github_download_url(&url)
            && (url.to_ascii_lowercase().ends_with(".dll")
                || url.contains("/releases/download/"));
        if !valid {
            cat.skipped += 1;
            continue;
        }
        let version = {
            let v = field("version");
            if v.is_empty() { "1.0.0".into() } else { v }
        };
        let author = {
            let a = field("author");
            if a.is_empty() { "unknown".into() } else { a }
        };
        let category = {
            let c = field("category");
            if c.is_empty() { "社区".into() } else { c }
        };
        cat.plugins.push(PluginEntry {
            id,
            name,
            version,
            author,
            category,
            description: field("description"),
            file,
            url,
            sha256: sha,
        });
    }
    Ok(cat)
}

fn fetch_catalog() -> Result<Catalog, String> {
    let bytes =
        github::download_bytes(&github::plugin_index_url(), 1024 * 1024).map_err(|e| e.message)?;
    let text = String::from_utf8(bytes).map_err(|_| "插件索引不是 UTF-8 文本".to_string())?;
    parse_catalog(&text)
}

fn validate_payload(file: &str, bytes: &[u8], sha256: Option<&str>) -> Result<(), String> {
    if let Some(expected) = sha256 {
        let actual = github::sha256_hex(bytes);
        if !expected.eq_ignore_ascii_case(&actual) {
            return Err(format!(
                "sha256 校验失败（期望 {expected}，实际 {actual}）"
            ));
        }
    }
    let lower = file.to_ascii_lowercase();
    if !lower.ends_with(".dll") {
        return Err("只支持 DLL 插件，JSON 插件已停用".into());
    }
    if bytes.len() < 2 || &bytes[..2] != b"MZ" {
        return Err("下载到的 DLL 不是有效的 Windows PE 文件".into());
    }
    Ok(())
}

fn install_entry(entry: &PluginEntry, dir: &Path) -> Result<PathBuf, String> {
    if !safe_plugin_file_name(&entry.file) {
        return Err("插件文件名不安全".into());
    }
    let bytes = github::download_bytes(&entry.url, MAX_PLUGIN_BYTES).map_err(|e| e.message)?;
    validate_payload(&entry.file, &bytes, entry.sha256.as_deref())?;
    fs::create_dir_all(dir).map_err(|e| format!("创建插件目录失败：{e}"))?;
    let target = dir.join(&entry.file);
    let tmp = dir.join(format!(".{}.part", entry.file));
    fs::write(&tmp, &bytes).map_err(|e| format!("写入插件失败：{e}"))?;
    if target.exists() {
        if let Err(e) = fs::remove_file(&target) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("替换旧插件失败（DLL 可能正被占用）：{e}"));
        }
    }
    fs::rename(&tmp, &target).map_err(|e| format!("保存插件失败：{e}"))?;
    Ok(target)
}

fn uninstall_entry(entry: &PluginEntry, dir: &Path) -> Result<bool, String> {
    if !safe_plugin_file_name(&entry.file) {
        return Err("插件文件名不安全".into());
    }
    let target = dir.join(&entry.file);
    if !target.exists() {
        return Ok(false);
    }
    fs::remove_file(&target).map_err(|e| format!("删除插件失败（DLL 可能正被占用）：{e}"))?;
    Ok(true)
}

enum LoadState {
    Loading,
    Ready(Catalog),
    Error(String),
}

struct Ui {
    state: LoadState,
    selected: usize,
    scroll: usize,
    status: String,
    changed: bool,
}

impl Ui {
    fn new() -> Self {
        Self {
            state: LoadState::Loading,
            selected: 0,
            scroll: 0,
            status: String::new(),
            changed: false,
        }
    }

    fn entries(&self) -> &[PluginEntry] {
        match &self.state {
            LoadState::Ready(c) => &c.plugins,
            _ => &[],
        }
    }

    fn clamp_selection(&mut self, visible: usize) {
        let n = self.entries().len();
        if n == 0 {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        if self.selected >= n {
            self.selected = n - 1;
        }
        if visible > 0 {
            if self.selected < self.scroll {
                self.scroll = self.selected;
            } else if self.selected >= self.scroll + visible {
                self.scroll = self.selected + 1 - visible;
            }
        }
    }
}

fn plugins_dir() -> PathBuf {
    crate::config::plugins_dir().unwrap_or_else(|| PathBuf::from("Config").join("plugins"))
}

fn draw_frame(
    out: &mut impl Write,
    palette: &Palette,
    ui: &Ui,
    cols: usize,
    tty_rows: usize,
    time: f32,
    force_clear: bool,
) -> io::Result<()> {
    if cols < MIN_COLS || tty_rows < MIN_ROWS {
        return draw_too_small(out, cols, tty_rows, palette, MIN_COLS, MIN_ROWS);
    }
    let cols = cols.max(MIN_COLS);
    let rows = tty_rows.max(MIN_ROWS);
    let inner_w = cols - 2;
    let content_top = 3usize;
    let list_rows = rows.saturating_sub(6);
    let accent = palette.stops[palette.stops.len() / 2];
    let mid = palette.stops[palette.stops.len() / 3];
    let dim = Rgb::mix(palette.stops[0], BG, 0.35);
    let phase = -time * 0.05;
    let title = " PHOSPHOR // GitHub 插件中心 ";

    let mut buf: Vec<u8> = Vec::with_capacity(32768);
    queue!(buf, BeginSynchronizedUpdate)?;
    if force_clear {
        queue_clear_screen(&mut buf)?;
    }
    write!(buf, "\x1b[48;2;{};{};{}m", BG.r, BG.g, BG.b)?;
    let blank = " ".repeat(cols);
    for y in 0..rows {
        put_at(&mut buf, 0, y, &blank);
    }
    let corner = gradient_cycle(palette.stops, phase);
    put_at(&mut buf, 0, 0, &format!("{}╔", fg(corner)));
    put_at(&mut buf, 1, 0, &gradient_rule_plain(cols - 2, '═', palette.stops, phase));
    put_at(&mut buf, cols - 1, 0, &format!("{}╗", fg(corner)));
    put_at(&mut buf, 0, rows - 1, &format!("{}╚", fg(corner)));
    put_at(&mut buf, 1, rows - 1, &gradient_rule_plain(cols - 2, '═', palette.stops, phase));
    put_at(&mut buf, cols - 1, rows - 1, &format!("{}╝", fg(corner)));
    for y in 1..rows - 1 {
        let col = gradient_cycle(palette.stops, y as f32 / rows as f32 + phase);
        put_at(&mut buf, 0, y, &format!("{}║", fg(col)));
        put_at(&mut buf, cols - 1, y, &format!("{}║", fg(col)));
    }
    put_at(&mut buf, 3, 0, &format!("{}{}", fg(accent), title));
    let ver = format!(" v{} ", crate::version::APP_VERSION);
    let ver_w = display_width(&ver);
    let ver_x = cols.saturating_sub(ver_w + 2);
    if ver_x > 3 + display_width(title) + 1 {
        put_at(&mut buf, ver_x, 0, &format!("{}{}", fg(mid), ver));
    }

    let info = match &ui.state {
        LoadState::Loading => "正在从 GitHub 获取插件列表…".to_string(),
        LoadState::Ready(c) => {
            let skipped = if c.skipped > 0 {
                format!(" · 忽略 {} 条无效条目", c.skipped)
            } else {
                String::new()
            };
            format!(
                "分发源：GitHub · {}/plugin-repo · 仅 DLL · 共 {} 个插件{}",
                github::GITHUB_REPO,
                c.plugins.len(),
                skipped
            )
        }
        LoadState::Error(e) => format!("加载失败：{e}"),
    };
    put_at(
        &mut buf,
        2,
        1,
        &format!("{}{}", fg(WHITE), truncate_width(&info, inner_w.saturating_sub(4))),
    );
    let sep = Rgb::mix(mid, dim, 0.45);
    put_at(&mut buf, 1, 2, &format!("{}{}", fg(sep), "─".repeat(inner_w)));

    match &ui.state {
        LoadState::Loading => {
            const SPIN: [char; 4] = ['◐', '◓', '◑', '◒'];
            let sp = SPIN[(time * 8.0) as usize % SPIN.len()];
            let msg = format!("{sp} 正在请求 raw.githubusercontent.com …");
            put_at(
                &mut buf,
                4,
                content_top + list_rows / 2,
                &format!("{}{}", fg(accent), msg),
            );
        }
        LoadState::Error(e) => {
            put_at(
                &mut buf,
                4,
                content_top,
                &format!("{}{}", fg(Rgb::new(255, 120, 120)), truncate_width(e, inner_w.saturating_sub(6))),
            );
            put_at(
                &mut buf,
                4,
                content_top + 1,
                &format!(
                    "{}{}",
                    fg(dim),
                    "请确认仓库已推送 plugin-repo/index.json，或检查网络 / GitHub 限流"
                ),
            );
            put_at(
                &mut buf,
                4,
                content_top + 2,
                &format!("{}按 R 重新加载 · Q/Esc 返回", fg(dim)),
            );
        }
        LoadState::Ready(cat) => {
            if cat.plugins.is_empty() {
                put_at(
                    &mut buf,
                    4,
                    content_top + 1,
                    &format!("{}GitHub 插件索引里暂时没有可用插件", fg(dim)),
                );
            } else {
                let dir = plugins_dir();
                let start = ui.scroll.min(cat.plugins.len().saturating_sub(1));
                let mut y = content_top;
                for (i, p) in cat.plugins.iter().enumerate().skip(start).take(list_rows) {
                    let installed = dir.join(&p.file).exists();
                    let selected = i == ui.selected;
                    let marker = if selected { "▶ " } else { "  " };
                    let state = if installed { "[已安装]" } else { "[未安装]" };
                    let line = format!(
                        "{marker}{state} {} v{} · {} · {}",
                        p.name, p.version, p.category, p.author
                    );
                    let line = truncate_width(&line, inner_w.saturating_sub(4));
                    let col = if selected {
                        accent
                    } else if installed {
                        mid
                    } else {
                        WHITE
                    };
                    put_at(&mut buf, 2, y, &format!("{}{}", fg(col), line));
                    y += 1;
                }
            }
        }
    }

    let detail = if !ui.status.is_empty() {
        format!(" {}", ui.status)
    } else if let LoadState::Ready(_) = &ui.state {
        match ui.entries().get(ui.selected) {
            Some(p) => format!(" {}：{}", p.name, p.description),
            None => String::new(),
        }
    } else {
        String::new()
    };
    put_at(
        &mut buf,
        2,
        rows - 3,
        &format!("{}{}", fg(accent), truncate_width(&detail, inner_w.saturating_sub(2))),
    );
    let hint = " ↑↓ 选择   Enter 安装/更新 DLL   U / Delete 卸载   R 刷新   Q/Esc 返回   安装后菜单自动刷新";
    put_at(
        &mut buf,
        2,
        rows - 2,
        &format!("{}{}", fg(dim), truncate_width(hint, inner_w.saturating_sub(2))),
    );

    write!(buf, "\x1b[0m")?;
    queue!(buf, EndSynchronizedUpdate)?;
    out.write_all(&buf)?;
    out.flush()
}

fn spawn_fetch(tx: mpsc::Sender<Result<Catalog, String>>) {
    let _ = std::thread::Builder::new()
        .name("phosphor-plugin-catalog".into())
        .spawn(move || {
            let _ = tx.send(fetch_catalog());
        });
}

/// 运行插件中心（阻塞直到用户返回）。返回 true 表示插件文件有变动，菜单应重新加载插件。
pub fn run(out: &mut impl Write, palette: &Palette) -> io::Result<bool> {
    let mut viewport = terminal_cols_rows()?;
    let mut ui = Ui::new();
    let start = Instant::now();
    let mut force_clear = true;
    let (tx, rx) = mpsc::channel();
    spawn_fetch(tx.clone());

    loop {
        let actual = terminal_cols_rows()?;
        if actual != viewport {
            viewport = actual;
            force_clear = true;
        }
        let time = start.elapsed().as_secs_f32();
        let list_rows = viewport.1.saturating_sub(6);
        ui.clamp_selection(list_rows);
        if let Ok(res) = rx.try_recv() {
            match res {
                Ok(cat) => {
                    ui.status = if cat.plugins.is_empty() {
                        "插件索引为空".into()
                    } else {
                        String::new()
                    };
                    ui.state = LoadState::Ready(cat);
                }
                Err(e) => ui.state = LoadState::Error(e),
            }
            force_clear = true;
        }
        draw_frame(out, palette, &ui, viewport.0, viewport.1, time, force_clear)?;
        force_clear = false;

        if event::poll(Duration::from_millis(50))? {
            loop {
                match event::read()? {
                    Event::Resize(c, r) => {
                        let next = ((c as usize).max(1), (r as usize).max(1));
                        if next != viewport {
                            viewport = next;
                            force_clear = true;
                        }
                    }
                    Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                            return Ok(ui.changed);
                        }
                        KeyCode::Up | KeyCode::Char('w') | KeyCode::Char('k') => {
                            if ui.selected > 0 {
                                ui.selected -= 1;
                            }
                            ui.status.clear();
                        }
                        KeyCode::Down | KeyCode::Char('s') | KeyCode::Char('j') => {
                            if ui.selected + 1 < ui.entries().len() {
                                ui.selected += 1;
                            }
                            ui.status.clear();
                        }
                        KeyCode::Char('r') | KeyCode::Char('R') => {
                            ui.state = LoadState::Loading;
                            ui.status = "正在重新加载插件索引…".into();
                            spawn_fetch(tx.clone());
                            force_clear = true;
                        }
                        KeyCode::Enter => {
                            if let Some(entry) = ui.entries().get(ui.selected).cloned() {
                                ui.status = format!("正在从 GitHub 下载 {} v{}…", entry.name, entry.version);
                                draw_frame(out, palette, &ui, viewport.0, viewport.1, time, true)?;
                                let dir = plugins_dir();
                                match install_entry(&entry, &dir) {
                                    Ok(path) => {
                                        ui.changed = true;
                                        ui.status = format!("已安装：{} → {}", entry.name, path.display());
                                    }
                                    Err(e) => ui.status = format!("安装失败：{e}"),
                                }
                                force_clear = true;
                            }
                        }
                        KeyCode::Char('u') | KeyCode::Char('U') | KeyCode::Delete => {
                            if let Some(entry) = ui.entries().get(ui.selected).cloned() {
                                let dir = plugins_dir();
                                match uninstall_entry(&entry, &dir) {
                                    Ok(true) => {
                                        ui.changed = true;
                                        ui.status = format!("已卸载：{}", entry.name);
                                    }
                                    Ok(false) => ui.status = "该插件尚未安装".into(),
                                    Err(e) => ui.status = format!("卸载失败：{e}"),
                                }
                                force_clear = true;
                            }
                        }
                        _ => {}
                    },
                    _ => {}
                }
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::PALETTES;
    use serde_json::json;

    fn sample_catalog_text() -> String {
        json!({
            "schema": 1,
            "plugins": [
                {
                    "id": "old-json",
                    "name": "旧 JSON 插件",
                    "version": "1.0.0",
                    "file": "old_json.json",
                    "url": "https://raw.githubusercontent.com/HGfds29/Phosphor/main/plugin-repo/old_json.json"
                },
                {
                    "id": "evil",
                    "name": "坏插件",
                    "file": "../evil.dll",
                    "url": "https://example.com/evil.dll"
                },
                {
                    "id": "dll-demo",
                    "name": "DLL 示例",
                    "version": "2.0.0",
                    "author": "HGfds29",
                    "category": "原生视觉",
                    "description": "原生 DLL 插件",
                    "file": "demo.dll",
                    "url": "https://github.com/HGfds29/Phosphor/releases/download/v1/demo.dll",
                    "sha256": "a".repeat(64)
                }
            ]
        })
        .to_string()
    }

    #[test]
    fn parses_catalog_and_filters_unsafe_and_json_entries() {
        let cat = parse_catalog(&sample_catalog_text()).unwrap();
        assert_eq!(cat.plugins.len(), 1);
        assert_eq!(cat.skipped, 2);
        let dll = &cat.plugins[0];
        assert_eq!(dll.id, "dll-demo");
        assert_eq!(dll.file, "demo.dll");
        assert_eq!(dll.category, "原生视觉");
        assert_eq!(dll.sha256.as_ref().unwrap().len(), 64);
        assert!(dll.url.starts_with("https://github.com/"));
    }

    #[test]
    fn safe_file_name_only_allows_dll() {
        assert!(!safe_plugin_file_name("foo.json"));
        assert!(safe_plugin_file_name("my-plugin_1.dll"));
        assert!(safe_plugin_file_name("MY-PLUGIN.DLL"));
        assert!(!safe_plugin_file_name("../foo.dll"));
        assert!(!safe_plugin_file_name("a/b.dll"));
        assert!(!safe_plugin_file_name("a\\b.dll"));
        assert!(!safe_plugin_file_name("evil.exe"));
        assert!(!safe_plugin_file_name(".hidden.dll"));
        assert!(!safe_plugin_file_name("中文.dll"));
    }

    #[test]
    fn validate_payload_accepts_only_dll_and_checks_sha256() {
        let dll_ok = b"MZ\x90\x00";
        let json_ok = br#"{"id":"x","name":"X"}"#;
        assert!(validate_payload("x.json", json_ok, None).is_err());
        assert!(validate_payload("x.dll", b"nope", None).is_err());
        assert!(validate_payload("x.dll", dll_ok, None).is_ok());
        let sha = github::sha256_hex(dll_ok);
        assert!(validate_payload("x.dll", dll_ok, Some(&sha)).is_ok());
        assert!(validate_payload("x.dll", dll_ok, Some(&"0".repeat(64))).is_err());
    }

    #[test]
    fn repository_catalog_is_valid_and_hashes_match() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("plugin-repo");
        let text = fs::read_to_string(root.join("index.json")).unwrap();
        let cat = parse_catalog(&text).unwrap();
        assert_eq!(cat.skipped, 0, "plugin-repo/index.json 不应有被跳过的条目");
        assert!(!cat.plugins.is_empty());
        for entry in &cat.plugins {
            assert!(entry.file.ends_with(".dll"), "官方插件必须是 DLL：{}", entry.file);
            let bytes = fs::read(root.join(&entry.file)).unwrap();
            let actual = github::sha256_hex(&bytes);
            assert_eq!(entry.sha256.as_deref(), Some(actual.as_str()), "{} 的 sha256 不匹配", entry.file);
            assert!(validate_payload(&entry.file, &bytes, entry.sha256.as_deref()).is_ok());
        }
    }

    #[test]
    fn uninstall_dll_plugin_locally() {
        let dir = std::env::temp_dir().join(format!(
            "phosphor_plugin_center_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let body = b"MZ\x90\x00";
        let entry = PluginEntry {
            id: "local-test".into(),
            name: "Local".into(),
            version: "1".into(),
            author: "t".into(),
            category: "t".into(),
            description: "".into(),
            file: "local_test.dll".into(),
            url: "https://raw.githubusercontent.com/HGfds29/Phosphor/main/plugin-repo/local_test.dll".into(),
            sha256: Some(github::sha256_hex(body)),
        };
        // 不走网络的写入路径验证：直接写文件后卸载
        let target = dir.join(&entry.file);
        fs::write(&target, body).unwrap();
        assert!(uninstall_entry(&entry, &dir).unwrap());
        assert!(!target.exists());
        assert!(!uninstall_entry(&entry, &dir).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn draw_frame_renders_loading_ready_error_and_tiny() {
        let pal = &PALETTES[1];
        let mut ui = Ui::new();
        let mut out = Vec::new();
        draw_frame(&mut out, pal, &ui, 90, 26, 0.0, true).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("GitHub 插件中心"));
        assert!(text.contains("正在从 GitHub 获取插件列表"));

        let cat = parse_catalog(&sample_catalog_text()).unwrap();
        ui.state = LoadState::Ready(cat);
        let mut out2 = Vec::new();
        draw_frame(&mut out2, pal, &ui, 90, 26, 0.0, true).unwrap();
        let text2 = String::from_utf8_lossy(&out2);
        assert!(text2.contains("DLL 示例"));
        assert!(text2.contains("未安装"));
        assert!(text2.contains("仅 DLL"));

        ui.state = LoadState::Error("网络断了".into());
        let mut out3 = Vec::new();
        draw_frame(&mut out3, pal, &ui, 90, 26, 0.0, true).unwrap();
        let text3 = String::from_utf8_lossy(&out3);
        assert!(text3.contains("网络断了"));
        assert!(text3.contains("按 R 重新加载"));

        let mut tiny = Vec::new();
        draw_frame(&mut tiny, pal, &ui, 20, 8, 0.0, true).unwrap();
        assert!(String::from_utf8_lossy(&tiny).contains("窗口太小"));
    }
}