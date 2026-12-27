// 基础配置与终端外观
mod color;
mod config;
mod spinner;
mod startup;
mod ui;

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

    // Config 存在时先读一次插件，让插件主题也能作用到启动横幅/欢迎语；
    // 首次启动时 Config/plugins 还不存在，这次得到的是空注册表。
    let pre = plugins::Registry::load();
    let initial_palette = color::pick_palette();
    let palette = pre.palette(initial_palette);
    let banner = pre.banner(startup::BANNER).to_string();
    let welcome = pre.welcome().to_string();
    startup::print_splash(&banner, palette, &welcome);

    if let Err(e) = startup::initialize(palette) {
        println!("（{e}）");
    }

    // 初始化会创建 Config/plugins 与示例插件，重新读取一次再进入菜单
    let registry = plugins::Registry::load();
    let palette = registry.palette(palette);
    let banner = registry.banner(startup::BANNER).to_string();

    if let Err(e) = menu::run(&banner, palette, &registry) {
        eprintln!("菜单运行出错: {e}");
    }
}
