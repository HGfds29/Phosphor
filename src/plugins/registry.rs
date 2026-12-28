//! 插件注册表：读取 `Config/plugins`、合并菜单/主题/热键、管理 DLL 调用。

use std::collections::HashSet;
use std::ffi::CStr;
use std::fs;
use std::path::Path;

use crossterm::event::KeyCode;
use libloading::Library;
use serde_json::Value;

use crate::color::{self, Palette};
use crate::config;

use super::dll::{
    DLL_PLUGIN_ABI_VERSION, DllInvokeFn, DllManifestFn, DllModuleCloseFn, DllModuleEventFn,
    DllModuleRenderFn, DllVersionFn, LoadedPlugin,
};
use super::manifest::{
    ParsedItem, custom_palette, key_matches, parse_deps, parse_hex_color, parse_hotkey, parse_item,
    str_field,
};
use super::model::{Action, BuiltinModule, Hotkey, MenuCategory, MenuItem};

/// 加载结果：菜单结构 + 主题覆盖 + 热键 + 错误信息
pub(crate) struct Registry {
    pub categories: Vec<MenuCategory>,
    pub hotkeys: Vec<Hotkey>,
    pub errors: Vec<String>,
    pub plugins: Vec<String>,
    palette: Option<&'static Palette>,
    banner: Option<String>,
    title: Option<String>,
    tagline: Option<String>,
    menu_title: Option<String>,
    welcome: Option<String>,
    show_lyrics: Option<bool>,
    /// 已加载的 DLL 插件；Library 必须保留到 Registry 销毁，否则函数指针失效
    dlls: Vec<LoadedPlugin>,
    /// 已提供的依赖 id：内置模块 + 已成功加载的插件 id / 模块 id
    provided: HashSet<String>,
}

/// 内置模块的模块 id 与依赖别名，始终可被插件依赖
fn builtin_providers() -> HashSet<String> {
    [
        "music_spectrum",
        "render3d",
        "falling_sand",
        "hyperdrive",
        "cyber_eye",
        "sysmon",
        "matrix_rain",
        "clock",
        "wireframe",
        "code_stream",
        "neon_city",
        "lenia",
        "image_art",
        "split_view",
        "screensaver",
        "achievements",
        "plugin_center",
        "server",
        "server_login",
        "server_logout",
        "leaderboard",
        "crash_report",
        "check_update",
        "palette_picker",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

/// 统一依赖名：内置模块别名折叠成规范 id，其余按插件/模块 id 小写匹配
fn canonical_dep(dep: &str) -> String {
    match dep.trim().to_ascii_lowercase().as_str() {
        "spectrum" | "music" => "music_spectrum".into(),
        "3d" | "render" => "render3d".into(),
        "sand" => "falling_sand".into(),
        "warp" | "star" | "tunnel" => "hyperdrive".into(),
        "eye" | "iris" | "cybereye" => "cyber_eye".into(),
        "monitor" | "sys_monitor" | "system_monitor" => "sysmon".into(),
        "matrix" | "rain" => "matrix_rain".into(),
        "wire" => "wireframe".into(),
        "code" | "binary" | "code_fall" => "code_stream".into(),
        "city" | "neon" => "neon_city".into(),
        "nebula" | "particles" => "lenia".into(),
        "image" | "art" | "picture" => "image_art".into(),
        "split" | "multiview" => "split_view".into(),
        "plugin_store" => "plugin_center".into(),
        "badges" => "achievements".into(),
        "online" => "server".into(),
        other => other.to_string(),
    }
}

fn builtin_item(id: &str, name: &str, desc: &str, action: Action) -> MenuItem {
    MenuItem {
        id: Some(id.into()),
        requires: Vec::new(),
        name: name.into(),
        desc: desc.into(),
        action,
    }
}

/// 默认工具栏目（内置模块，永远存在）
/// 分类按用户目的组织：看效果 → 玩模拟 → 用工具 → 改外观 → 在线功能 → 帮助示例
pub(crate) fn builtin_categories() -> Vec<MenuCategory> {
    vec![
        MenuCategory {
            name: "视觉特效".into(),
            items: vec![
                builtin_item(
                    "render3d",
                    "3D 渲染器",
                    "终端里的实时光照渲染",
                    Action::Builtin(BuiltinModule::Render3d),
                ),
                builtin_item(
                    "hyperdrive",
                    "曲速星环",
                    "音频驱动的 3D 星流虫洞、螺旋星云与声纹曼陀罗",
                    Action::Builtin(BuiltinModule::Hyperdrive),
                ),
                builtin_item(
                    "cyber_eye",
                    "赛博之眼",
                    "8 瓣点阵虹膜、机械瞳孔与 HUD 遥测的赛博义眼",
                    Action::Builtin(BuiltinModule::CyberEye),
                ),
                builtin_item(
                    "wireframe",
                    "3D 线框展台",
                    "旋转的多面体 / 超立方体 / 龙形线框，不需要音频",
                    Action::Builtin(BuiltinModule::Wireframe),
                ),
                builtin_item(
                    "neon_city",
                    "霓虹城市飞越",
                    "程序化 3D 线框都市、透视网格与霓虹飞行光轨",
                    Action::Builtin(BuiltinModule::NeonCity),
                ),
                builtin_item(
                    "image_art",
                    "图片转终端艺术",
                    "本地图片转 Braille 点阵画，支持抖动、配色映射与扫描生成",
                    Action::Builtin(BuiltinModule::ImageArt),
                ),
                builtin_item(
                    "music_spectrum",
                    "音乐频谱",
                    "终端音频频谱可视化，随音乐律动",
                    Action::Builtin(BuiltinModule::MusicSpectrum),
                ),
                builtin_item(
                    "matrix_rain",
                    "数字雨",
                    "Matrix 风格多配色字符雨，可调速度和密度",
                    Action::Builtin(BuiltinModule::MatrixRain),
                ),
                builtin_item(
                    "code_stream",
                    "代码瀑布",
                    "代码瀑布 / 二进制流双模式，黑客工作台氛围",
                    Action::Builtin(BuiltinModule::CodeStream),
                ),
            ],
        },
        MenuCategory {
            name: "模拟互动".into(),
            items: vec![
                builtin_item(
                    "lenia",
                    "Lenia 连续生命 / 粒子星云",
                    "连续元胞自动机与流向场粒子，支持鼠标涂抹 / 吸引",
                    Action::Builtin(BuiltinModule::Lenia),
                ),
                builtin_item(
                    "falling_sand",
                    "落沙沙盒",
                    "彩色沙粒与流体模拟",
                    Action::Builtin(BuiltinModule::FallingSand),
                ),
            ],
        },
        MenuCategory {
            name: "实用工具".into(),
            items: vec![
                builtin_item(
                    "sysmon",
                    "系统监视器",
                    "CPU / 内存 / 磁盘 / 网络实时 Braille 曲线",
                    Action::Builtin(BuiltinModule::SysMonitor),
                ),
                builtin_item(
                    "clock",
                    "终端时钟",
                    "大字点阵时钟、日期与今日 / 本月 / 今年进度",
                    Action::Builtin(BuiltinModule::Clock),
                ),
                builtin_item(
                    "split_view",
                    "多模块分屏画廊",
                    "2×2 赛博驾驶舱 / 左右双屏，多模块同屏实时运行",
                    Action::Builtin(BuiltinModule::SplitView),
                ),
                builtin_item(
                    "screensaver",
                    "闲置屏保轮播",
                    "赛博之眼 / 曲速星环 / 3D 线框 / 数字雨自动轮播",
                    Action::Builtin(BuiltinModule::Screensaver),
                ),
            ],
        },
        MenuCategory {
            name: "外观设置".into(),
            items: vec![
                builtin_item(
                    "palette_picker",
                    "配色方案",
                    "手动切换主题或跟随专辑封面取色",
                    Action::PalettePicker,
                ),
                builtin_item(
                    "achievements",
                    "成就与彩蛋",
                    "查看模块探索徽章、隐藏配色与特殊日期彩蛋",
                    Action::Achievements,
                ),
            ],
        },
        MenuCategory {
            name: "在线服务".into(),
            items: vec![
                builtin_item(
                    "plugin_center",
                    "插件中心（GitHub）",
                    "从 GitHub 浏览、安装、更新、卸载 JSON / DLL 插件",
                    Action::PluginCenter,
                ),
                builtin_item(
                    "check_update",
                    "检查更新（GitHub）",
                    "从 GitHub Releases 获取新版本，不再经过服务器",
                    Action::CheckUpdate,
                ),
                builtin_item(
                    "server_login",
                    "账号登录",
                    "登录或注册 Phosphor 账号（解锁成就排行与崩溃上报）",
                    Action::ServerLogin,
                ),
                builtin_item(
                    "leaderboard",
                    "成就排行榜",
                    "同步本机成就到账号并查看全球排行榜（需登录）",
                    Action::Leaderboard,
                ),
                builtin_item(
                    "crash_report",
                    "崩溃上报",
                    "上传本地崩溃日志；登录状态下崩溃会自动上报（需登录）",
                    Action::CrashReport,
                ),
                builtin_item(
                    "server_logout",
                    "退出登录",
                    "清除本机保存的登录状态",
                    Action::ServerLogout,
                ),
            ],
        },
    ]
}

struct PendingSource {
    label: String,
    src: String,
    dll_index: Option<usize>,
}

struct PluginSpec {
    label: String,
    dll_index: Option<usize>,
    root: Value,
    plugin_key: String,
    raw_id: String,
    display_name: String,
    deps: Vec<String>,
    items: Vec<ItemEntry>,
    active: bool,
}

enum ItemEntry {
    Valid(ItemSpec),
    Invalid { index: usize, reason: String },
}

struct ItemSpec {
    index: usize,
    category: String,
    item: MenuItem,
    deps: Vec<String>,
    status: ItemStatus,
}

enum ItemStatus {
    Pending,
    Active,
    Failed(String),
}

impl Registry {
    pub(crate) fn empty() -> Self {
        Self {
            categories: builtin_categories(),
            hotkeys: Vec::new(),
            errors: Vec::new(),
            plugins: Vec::new(),
            palette: None,
            banner: None,
            title: None,
            tagline: None,
            menu_title: None,
            welcome: None,
            show_lyrics: None,
            dlls: Vec::new(),
            provided: builtin_providers(),
        }
    }

    /// 读取 `<exe>/Config/plugins/` 下的 *.json 与 *.dll；目录不存在时返回仅有内置菜单的空注册表。
    pub(crate) fn load() -> Self {
        let mut reg = Registry::empty();
        let Some(dir) = config::plugins_dir() else {
            return reg;
        };
        let Ok(rd) = fs::read_dir(&dir) else {
            return reg;
        };
        let mut files: Vec<_> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.extension()
                    .and_then(|s| s.to_str())
                    .map(|s| {
                        s.eq_ignore_ascii_case("json") || s.eq_ignore_ascii_case("dll")
                    })
                    .unwrap_or(false)
            })
            .collect();
        files.sort();
        let mut pending = Vec::new();
        for path in files {
            let label = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "plugin.json".to_string());
            let is_dll = path
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case("dll"))
                .unwrap_or(false);
            if is_dll {
                if let Some((index, manifest)) = reg.prepare_dll(&path, &label) {
                    pending.push(PendingSource {
                        label,
                        src: manifest,
                        dll_index: Some(index),
                    });
                }
            } else {
                match fs::read_to_string(&path) {
                    Ok(src) => pending.push(PendingSource {
                        label,
                        src,
                        dll_index: None,
                    }),
                    Err(e) => reg.errors.push(format!("{label}: 读取失败：{e}")),
                }
            }
        }
        reg.apply_sources(pending);
        if !reg.errors.is_empty() {
            let _ = fs::write(dir.join("errors.log"), reg.errors.join("\n") + "\n");
        }
        reg
    }

    /// 加载一个 DLL 插件：检查 ABI 版本，读取 manifest（与 JSON 插件同 schema），
    /// 再通过 `apply_sources` 注册菜单/主题/热键；manifest 里的 `{"type":"dll","id":"..."}`
    /// 动作会绑到这个 DLL 的 phosphor_plugin_invoke 上。
    #[cfg(test)]
    pub(super) fn load_dll(&mut self, path: &Path, label: &str) {
        if let Some((index, manifest)) = self.prepare_dll(path, label) {
            self.apply_sources(vec![PendingSource {
                label: label.to_string(),
                src: manifest,
                dll_index: Some(index),
            }]);
        }
    }

    /// 加载 DLL 本体并取得 manifest，返回 (DLL 索引, manifest JSON 文本)。
    fn prepare_dll(&mut self, path: &Path, label: &str) -> Option<(usize, String)> {
        let lib = match unsafe { Library::new(path) } {
            Ok(l) => l,
            Err(e) => {
                self.errors.push(format!("{label}: DLL 加载失败：{e}"));
                return None;
            }
        };
        let version = {
            match unsafe { lib.get::<DllVersionFn>(b"phosphor_plugin_abi_version\0") } {
                Ok(sym) => unsafe { (*sym)() },
                Err(e) => {
                    self.errors.push(format!(
                        "{label}: 不是 Phosphor DLL 插件（缺少 phosphor_plugin_abi_version）：{e}"
                    ));
                    return None;
                }
            }
        };
        if version != DLL_PLUGIN_ABI_VERSION {
            self.errors.push(format!(
                "{label}: DLL 插件 ABI 版本 {version} 不受支持（当前支持 {DLL_PLUGIN_ABI_VERSION}）"
            ));
            return None;
        }
        let manifest_ptr = {
            match unsafe { lib.get::<DllManifestFn>(b"phosphor_plugin_manifest\0") } {
                Ok(sym) => unsafe { (*sym)() },
                Err(e) => {
                    self.errors.push(format!(
                        "{label}: DLL 插件缺少 phosphor_plugin_manifest：{e}"
                    ));
                    return None;
                }
            }
        };
        if manifest_ptr.is_null() {
            self.errors
                .push(format!("{label}: phosphor_plugin_manifest 返回了空指针"));
            return None;
        }
        let manifest = unsafe { CStr::from_ptr(manifest_ptr) }
            .to_string_lossy()
            .into_owned();
        let invoke = match unsafe { lib.get::<DllInvokeFn>(b"phosphor_plugin_invoke\0") } {
            Ok(sym) => Some(*sym),
            Err(_) => None,
        };
        let module_render =
            match unsafe { lib.get::<DllModuleRenderFn>(b"phosphor_plugin_module_render\0") } {
                Ok(sym) => Some(*sym),
                Err(_) => None,
            };
        let module_event =
            match unsafe { lib.get::<DllModuleEventFn>(b"phosphor_plugin_module_event\0") } {
                Ok(sym) => Some(*sym),
                Err(_) => None,
            };
        let module_close =
            match unsafe { lib.get::<DllModuleCloseFn>(b"phosphor_plugin_module_close\0") } {
                Ok(sym) => Some(*sym),
                Err(_) => None,
            };
        let index = self.dlls.len();
        self.dlls.push(LoadedPlugin {
            label: label.to_string(),
            _lib: lib,
            invoke,
            module_render,
            module_event,
            module_close,
        });
        Some((index, manifest))
    }

    /// 调用某个 DLL 插件的动作；索引失效时给出可见错误提示
    pub(crate) fn invoke_dll(&self, plugin: usize, action: &str) -> String {
        match self.dlls.get(plugin) {
            Some(p) => p.call(action),
            None => format!("DLL 插件 #{plugin} 未加载"),
        }
    }

    /// 渲染 DLL 自定义模块的一帧；失败返回给菜单底栏显示的错误文本
    pub(crate) fn render_dll_module(
        &self,
        plugin: usize,
        action: &str,
        ctx_json: &str,
    ) -> Result<String, String> {
        match self.dlls.get(plugin) {
            Some(p) => p.render_module(action, ctx_json),
            None => Err(format!("DLL 插件 #{plugin} 未加载")),
        }
    }

    /// 向 DLL 自定义模块转发事件；返回非 0 表示插件要求退出模块
    pub(crate) fn event_dll_module(
        &self,
        plugin: usize,
        action: &str,
        event_json: &str,
    ) -> Result<i32, String> {
        match self.dlls.get(plugin) {
            Some(p) => p.send_module_event(action, event_json),
            None => Err(format!("DLL 插件 #{plugin} 未加载")),
        }
    }

    /// 模块结束（正常退出或渲染失败）时通知插件清理状态
    pub(crate) fn close_dll_module(&self, plugin: usize, action: &str) {
        if let Some(p) = self.dlls.get(plugin) {
            p.close_module(action);
        }
    }

    pub(crate) fn dll_plugin_label(&self, plugin: usize) -> &str {
        self.dlls
            .get(plugin)
            .map(|p| p.label.as_str())
            .unwrap_or("")
    }

    /// 从内存里的（文件名，JSON 文本）列表构建，测试用；不写 errors.log。
    #[cfg(test)]
    pub(crate) fn from_sources(sources: Vec<(String, String)>) -> Self {
        let mut reg = Registry::empty();
        let pending = sources
            .into_iter()
            .map(|(label, src)| PendingSource {
                label,
                src,
                dll_index: None,
            })
            .collect();
        reg.apply_sources(pending);
        reg
    }

    #[cfg(test)]
    pub(super) fn apply_source(&mut self, label: &str, src: &str) {
        self.apply_sources(vec![PendingSource {
            label: label.to_string(),
            src: src.to_string(),
            dll_index: None,
        }]);
    }

    #[cfg(test)]
    pub(super) fn apply_source_inner(&mut self, label: &str, src: &str, dll_index: Option<usize>) {
        self.apply_sources(vec![PendingSource {
            label: label.to_string(),
            src: src.to_string(),
            dll_index,
        }]);
    }

    /// 解析一批来源并按依赖关系激活：
    /// - 插件顶层 requires / depends_on / dependencies：缺依赖则整个插件跳过并报错；
    /// - 条目 id 可被其它插件/条目依赖；条目 requires 缺依赖时只跳过该条目并报错；
    /// - 依赖解析与文件顺序无关，支持依赖链；循环依赖、禁用或无依赖的插件都会留下错误。
    fn apply_sources(&mut self, sources: Vec<PendingSource>) {
        let mut specs: Vec<PluginSpec> = Vec::new();
        for source in sources {
            let root: Value = match serde_json::from_str(&source.src) {
                Ok(v) => v,
                Err(e) => {
                    self.errors.push(format!("{}: JSON 解析失败：{e}", source.label));
                    continue;
                }
            };
            let Some(obj) = root.as_object() else {
                self.errors
                    .push(format!("{}: 顶层必须是 JSON 对象", source.label));
                continue;
            };
            if obj.get("enabled").and_then(Value::as_bool) == Some(false) {
                continue;
            }
            let stem = Path::new(&source.label)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&source.label)
                .to_string();
            let display_name = str_field(obj, "name")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&stem)
                .to_string();
            let raw_id = str_field(obj, "id")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&stem)
                .to_string();
            let plugin_key = raw_id.to_ascii_lowercase();
            let deps = match parse_deps(obj) {
                Ok(d) => d,
                Err(e) => {
                    self.errors.push(format!(
                        "{}: 依赖声明无效：{e}，插件已跳过",
                        source.label
                    ));
                    continue;
                }
            };
            let mut items = Vec::new();
            if let Some(arr) = obj.get("items").and_then(Value::as_array) {
                for (idx, raw_item) in arr.iter().enumerate() {
                    match parse_item(raw_item, source.dll_index) {
                        Ok(parsed) => {
                            let deps = parsed.item.requires.clone();
                            items.push(ItemEntry::Valid(ItemSpec {
                                index: idx,
                                category: parsed.category,
                                item: parsed.item,
                                deps,
                                status: ItemStatus::Pending,
                            }));
                        }
                        Err(e) => items.push(ItemEntry::Invalid { index: idx, reason: e }),
                    }
                }
            }
            specs.push(PluginSpec {
                label: source.label,
                dll_index: source.dll_index,
                root,
                plugin_key,
                raw_id,
                display_name,
                deps,
                items,
                active: false,
            });
        }

        let mut providers = self.provided.clone();
        loop {
            let mut changed = false;
            for spec in specs.iter_mut() {
                if spec.active {
                    continue;
                }
                if spec
                    .deps
                    .iter()
                    .all(|d| providers.contains(&canonical_dep(d)))
                {
                    spec.active = true;
                    providers.insert(spec.plugin_key.clone());
                    changed = true;
                }
            }
            for spec in specs.iter_mut() {
                if !spec.active {
                    continue;
                }
                for entry in spec.items.iter_mut() {
                    let ItemEntry::Valid(item) = entry else {
                        continue;
                    };
                    if !matches!(item.status, ItemStatus::Pending) {
                        continue;
                    }
                    if !item
                        .deps
                        .iter()
                        .all(|d| providers.contains(&canonical_dep(d)))
                    {
                        continue;
                    }
                    if let Some(id) = &item.item.id {
                        if providers.contains(id) {
                            item.status =
                                ItemStatus::Failed(format!("模块 id「{id}」与已有模块或内置能力冲突"));
                            changed = true;
                            continue;
                        }
                        providers.insert(id.clone());
                    }
                    item.status = ItemStatus::Active;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        for spec in specs {
            if !spec.active {
                let missing: Vec<String> = spec
                    .deps
                    .iter()
                    .filter(|d| !providers.contains(&canonical_dep(d)))
                    .map(|d| d.as_str().to_string())
                    .collect();
                if missing.is_empty() {
                    self.errors.push(format!(
                        "{}: 依赖条件未满足（可能存在循环依赖），插件已跳过",
                        spec.label
                    ));
                } else {
                    self.errors.push(format!(
                        "{}: 缺少依赖模块「{}」（未启用、加载失败或循环依赖），插件已跳过",
                        spec.label,
                        missing.join("」「")
                    ));
                }
                continue;
            }

            if let Some(schema) = spec.root.get("schema").and_then(Value::as_u64) {
                if schema > 1 {
                    self.errors.push(format!(
                        "{}: schema={schema} 高于当前支持的 v1，已尽力解析",
                        spec.label
                    ));
                }
            }
            self.plugins
                .push(format!("{} ({})", spec.display_name, spec.raw_id));
            self.provided.insert(spec.plugin_key.clone());

            if let Some(theme) = spec.root.get("theme").and_then(Value::as_object) {
                self.apply_theme(&spec.label, &spec.display_name, theme);
            }

            for entry in spec.items {
                match entry {
                    ItemEntry::Invalid { index, reason } => self
                        .errors
                        .push(format!("{}: items[{index}] 已跳过：{reason}", spec.label)),
                    ItemEntry::Valid(item) => match item.status {
                        ItemStatus::Active => {
                            if let Some(id) = item.item.id.clone() {
                                self.provided.insert(id);
                            }
                            self.push_item(ParsedItem {
                                category: item.category,
                                item: item.item,
                            });
                        }
                        ItemStatus::Failed(reason) => self.errors.push(format!(
                            "{}: items[{}] 已跳过：{reason}",
                            spec.label, item.index
                        )),
                        ItemStatus::Pending => {
                            let dep = item
                                .deps
                                .iter()
                                .find(|d| !providers.contains(&canonical_dep(d)))
                                .cloned()
                                .unwrap_or_else(|| "未知".into());
                            self.errors.push(format!(
                                "{}: items[{}] 已跳过：缺少依赖模块「{dep}」",
                                spec.label, item.index
                            ));
                        }
                    },
                }
            }

            if let Some(hotkeys) = spec.root.get("hotkeys").and_then(Value::as_array) {
                for (idx, hk) in hotkeys.iter().enumerate() {
                    match parse_hotkey(hk, spec.dll_index) {
                        Ok(parsed) => self.hotkeys.push(parsed),
                        Err(e) => self
                            .errors
                            .push(format!("{}: hotkeys[{idx}] 已跳过：{e}", spec.label)),
                    }
                }
            }
        }
    }

    fn apply_theme(
        &mut self,
        label: &str,
        display_name: &str,
        theme: &serde_json::Map<String, Value>,
    ) {
        let mut custom_applied = false;
        if let Some(colors) = theme.get("colors").and_then(Value::as_array) {
            if colors.is_empty() {
                // 空数组视为未设置
            } else {
                let mut stops = Vec::new();
                let mut valid = true;
                for v in colors {
                    match v.as_str().and_then(parse_hex_color) {
                        Some(c) => stops.push(c),
                        None => {
                            valid = false;
                            break;
                        }
                    }
                }
                if !valid || stops.len() < 2 || stops.len() > 8 {
                    self.errors.push(format!(
                        "{label}: theme.colors 需要 2~8 个 #RRGGBB 颜色，已忽略"
                    ));
                } else {
                    self.palette = Some(custom_palette(display_name, stops));
                    custom_applied = true;
                }
            }
        }
        if !custom_applied {
            if let Some(name) = str_field(theme, "palette") {
                if !name.trim().is_empty() {
                    match color::find_palette(name) {
                        Some(p) => self.palette = Some(p),
                        None => self
                            .errors
                            .push(format!("{label}: 未知配色「{name}」，可用配色见插件 README")),
                    }
                }
            }
        }

        if let Some(v) = str_field(theme, "banner") {
            let t = v.trim_matches('\n').to_string();
            if !t.trim().is_empty() {
                self.banner = Some(t);
            }
        }
        if let Some(v) = str_field(theme, "title") {
            let t = v.trim();
            if !t.is_empty() {
                self.title = Some(t.to_string());
            }
        }
        if let Some(v) = str_field(theme, "tagline") {
            let t = v.trim();
            if !t.is_empty() {
                self.tagline = Some(t.to_string());
            }
        }
        if let Some(v) = str_field(theme, "menu_title") {
            let t = v.trim();
            if !t.is_empty() {
                self.menu_title = Some(t.to_string());
            }
        }
        if let Some(v) = str_field(theme, "welcome") {
            let t = v.trim();
            if !t.is_empty() {
                self.welcome = Some(t.to_string());
            }
        }
        if let Some(v) = theme.get("show_lyrics").and_then(Value::as_bool) {
            self.show_lyrics = Some(v);
        }
    }

    fn push_item(&mut self, parsed: ParsedItem) {
        if let Some(cat) = self
            .categories
            .iter_mut()
            .find(|c| c.name == parsed.category)
        {
            cat.items.push(parsed.item);
        } else {
            self.categories.push(MenuCategory {
                name: parsed.category,
                items: vec![parsed.item],
            });
        }
    }

    pub(crate) fn palette(&self, fallback: &'static Palette) -> &'static Palette {
        self.palette.unwrap_or(fallback)
    }

    pub(crate) fn banner<'a>(&'a self, fallback: &'a str) -> &'a str {
        self.banner.as_deref().unwrap_or(fallback)
    }

    pub(crate) fn title(&self) -> &str {
        self.title.as_deref().unwrap_or("PHOSPHOR")
    }

    pub(crate) fn tagline(&self) -> &str {
        self.tagline.as_deref().unwrap_or("终端整合包  ·  Rust Terminal Suite")
    }

    pub(crate) fn menu_title(&self) -> &str {
        self.menu_title.as_deref().unwrap_or("模块导航")
    }

    pub(crate) fn welcome(&self) -> &str {
        self.welcome.as_deref().unwrap_or("Welcome to Phosphor!")
    }

    pub(crate) fn show_lyrics(&self) -> bool {
        self.show_lyrics.unwrap_or(true)
    }

    /// 查找匹配当前按键的插件热键（字母不区分大小写）
    pub(crate) fn hotkey_for(&self, code: &KeyCode) -> Option<&Hotkey> {
        self.hotkeys.iter().find(|h| key_matches(&h.key, code))
    }
}
