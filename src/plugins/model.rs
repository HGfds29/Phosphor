//! 插件数据模型：动作、菜单分类、菜单条目与热键。

/// 插件可以重新挂到菜单里的内置模块
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BuiltinModule {
    MusicSpectrum,
    Render3d,
    FallingSand,
    Hyperdrive,
    CyberEye,
    SysMonitor,
    MatrixRain,
    Clock,
    Wireframe,
    CodeStream,
    NeonCity,
    Lenia,
    ImageArt,
    SplitView,
    Screensaver,
}

/// 插件菜单项或热键触发的动作
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Builtin(BuiltinModule),
    Text { title: String, content: String },
    Command { command: String },
    Url { url: String },
    /// 打开主菜单内的配色方案选择器
    PalettePicker,
    /// 调用 DLL 插件导出的 phosphor_plugin_invoke(action_id)
    Dll { plugin: usize, action: String },
    /// 运行 DLL 自定义全屏模块：插件负责每帧画面和按键逻辑，宿主只负责刷新与转发事件
    DllModule { plugin: usize, action: String },
    /// 打开 Phosphor 服务器账号登录/注册界面
    ServerLogin,
    /// 退出当前服务器账号（清除本机保存的登录状态）
    ServerLogout,
    /// 从 GitHub Releases 检查更新
    CheckUpdate,
    /// 打开 GitHub 在线插件中心
    PluginCenter,
    /// 查看成就徽章与彩蛋说明
    Achievements,
    /// 登录后同步成就并查看排行榜
    Leaderboard,
    /// 登录后上传本地崩溃日志
    CrashReport,
}

impl Action {
    /// 菜单条目右侧的小标签
    pub(crate) fn badge(&self) -> &'static str {
        match self {
            Action::Builtin(_) => " 内置 ",
            Action::Text { .. } => " 阅读 ",
            Action::Command { .. } => " 命令 ",
            Action::Url { .. } => " 链接 ",
            Action::PalettePicker => " 配色 ",
            Action::Dll { .. } => " DLL ",
            Action::DllModule { .. } => " 模块 ",
            Action::ServerLogin => " 登录 ",
            Action::ServerLogout => " 登出 ",
            Action::CheckUpdate => " 更新 ",
            Action::PluginCenter => " 商店 ",
            Action::Achievements => " 成就 ",
            Action::Leaderboard => " 排行 ",
            Action::CrashReport => " 上报 ",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct MenuItem {
    /// 可选模块标识，供其它模块通过 requires / depends_on 依赖
    pub id: Option<String>,
    /// 依赖的插件 id、模块 id 或内置能力名；缺依赖时该条目会被跳过并报错
    pub requires: Vec<String>,
    pub name: String,
    pub desc: String,
    pub action: Action,
}

#[derive(Clone, Debug)]
pub(crate) struct MenuCategory {
    pub name: String,
    pub items: Vec<MenuItem>,
}

#[derive(Clone, Debug)]
pub(crate) struct Hotkey {
    pub key: String,
    pub name: String,
    pub action: Action,
}
