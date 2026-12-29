// 基础配置与终端外观
mod achievements;
mod color;
mod config;
mod github;
mod md5;
mod online_menu;
mod spinner;
mod startup;
mod ui;
mod version;

// 菜单与插件系统
mod menu;
mod plugins;

// 音频、播放状态与歌词
mod audio;
mod cover;
mod lyrics;
mod lyrics_view;
mod netease;
mod netease_cdp;
mod playback;
mod smtc;

// 可视化模块与在线服务
mod modules;
mod server;

fn main() {
    color::enable_ansi();
    // 加载用户自定义配色（Config/palettes.json）
    let _ = color::load_custom_palettes();

    // Config 存在时先读一次插件，让插件主题也能作用到启动横幅/欢迎语；
    // 首次启动时 Config/plugins 还不存在，这次得到的是空注册表。
    let pre = plugins::Registry::load();
    // 特殊日期优先使用限定配色；其次使用用户上次保存的配色；否则随机挑一套
    let (month, day) = modules::clock::local_month_day();
    let seasonal = color::seasonal_palette_for(month, day);
    let preferred = config::palette_preference().and_then(|name| color::find_palette(&name));
    let initial_palette = seasonal.or(preferred).unwrap_or_else(color::pick_palette);
    let palette = pre.palette(initial_palette);
    let banner = pre.banner(startup::BANNER).to_string();
    let welcome = pre.welcome().to_string();
    startup::print_splash(&banner, palette, &welcome);

    let startup_state = match startup::initialize(palette, seasonal) {
        Ok(state) => state,
        Err(e) => {
            println!("（{e}）");
            // 初始化失败时仍尽量加载当前可用的插件与配色进入菜单
            let registry = plugins::Registry::load();
            let palette = registry.palette(palette);
            startup::StartupState { registry, palette }
        }
    };
    let palette = startup_state.palette;
    let registry = startup_state.registry;
    let banner = registry.banner(startup::BANNER).to_string();

    if let Err(e) = menu::run(&banner, palette, registry) {
        eprintln!("菜单运行出错: {e}");
    }
}