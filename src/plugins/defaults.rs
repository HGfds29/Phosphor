//! 默认插件目录内容：README 与示例插件。

use std::fs;
use std::path::Path;

/// 在 Config/plugins 不存在默认文件时写入说明与示例插件（不覆盖已有文件）
pub(crate) fn ensure_default_files(dir: &Path) -> std::io::Result<()> {
    let readme = dir.join("README.txt");
    // 旧版生成的说明没有 DLL 章节：只自动升级我们自己生成的那份，不覆盖用户自己写的 README
    let should_write_readme = if readme.exists() {
        fs::read_to_string(&readme)
            .map(|cur| {
                cur.starts_with("Phosphor 插件说明")
                    && !cur.contains("phosphor_plugin_module_render")
                    && !cur.contains("在线服务菜单由服务器统一下发")
            })
            .unwrap_or(false)
    } else {
        true
    };
    if should_write_readme {
        fs::write(&readme, PLUGIN_README)?;
    }
    let example = dir.join("example.json");
    if example.exists() {
        // 只升级我们自己生成的旧版示例（分类还叫“插件”的那种），不覆盖用户改过的内容
        if let Ok(cur) = fs::read_to_string(&example) {
            if cur.contains("\"id\": \"example\"")
                && cur.contains("\"category\": \"插件\"")
                && cur.contains("看看如何自定义主题和菜单")
            {
                fs::write(&example, DEFAULT_EXAMPLE)?;
            }
        }
    } else {
        fs::write(&example, DEFAULT_EXAMPLE)?;
    }
    Ok(())
}

pub(crate) const DEFAULT_EXAMPLE: &str = r##"{
  "schema": 1,
  "id": "example",
  "name": "示例插件",
  "version": "1.0.0",
  "author": "Phosphor",
  "description": "展示自定义菜单、文本阅读和命令行动作；不需要时可直接把 enabled 改成 false 或删除本文件",
  "enabled": true,
  "items": [
    {
      "category": "帮助与示例",
      "name": "插件说明",
      "desc": "看看如何自定义主题和菜单",
      "action": {
        "type": "text",
        "title": "插件说明",
        "content": "Phosphor 插件放在 exe 目录的 Config/plugins/ 下，每个 .json 文件一个插件。\n\n可以自定义：\n· 主题配色（theme.palette 或 theme.colors）\n· 顶部标题、标语、欢迎语、横幅、菜单标题\n· 是否显示歌词面板（theme.show_lyrics）\n· 菜单分类和条目（items）\n· 全局热键（hotkeys）\n\n条目动作支持：builtin / text / command / url。\n详细字段和示例见同目录 README.txt。\n\n按 Q / Esc 返回主菜单。"
      }
    },
    {
      "category": "帮助与示例",
      "name": "命令行示例",
      "desc": "在终端执行命令并暂停查看输出",
      "action": {
        "type": "command",
        "command": "echo Hello from Phosphor plugin! && ver"
      }
    }
  ],
  "hotkeys": [
    {
      "key": "f2",
      "name": "插件示例命令",
      "action": {
        "type": "command",
        "command": "echo Hotkey F2 from Phosphor plugin!"
      }
    }
  ]
}
"##;

pub(crate) const PLUGIN_README: &str = r##"Phosphor 插件说明
=================

把插件文件放进本目录（与 Phosphor.exe 同级的 Config/plugins/），重启 Phosphor 后生效。
支持 .json 声明式插件和 .dll 原生插件，按文件名排序加载，后面的插件会覆盖前面的同名主题字段，
菜单条目会按 category 合并：分类名相同就追加，否则新建分类排在末尾。
一个 .json 文件 = 一个插件；一个 .dll 文件 = 一个原生插件（manifest 格式同 JSON 插件）。
之后按播放器/主题需要修改 example.json，或复制它改个文件名即可；DLL 插件写法见第六节。

一、插件顶层字段
----------------
{
  "schema": 1,               // 固定 1
  "id": "my-plugin",         // 唯一标识（可选，默认文件名）
  "name": "我的插件",         // 显示名（可选，同时用作自定义配色名）
  "version": "1.0.0",        // 可选
  "author": "",              // 可选
  "description": "",         // 可选
  "enabled": true,           // false 时整个插件忽略（默认 true）
  "requires": [],            // 可选：依赖的插件 id / 模块 id / 内置能力；别名 depends_on、dependencies
  "theme": { ... },          // 可选，见下
  "items": [ ... ],          // 可选，菜单条目
  "hotkeys": [ ... ]         // 可选，全局热键
}

插件顶层写了 requires / depends_on / dependencies 时，整个插件依赖目标模块：
缺少依赖（目标不存在、被禁用、加载失败或形成循环依赖）会跳过整个插件并写入 errors.log。

二、theme（主题/界面自定义）
----------------------------
"theme": {
  "palette": "aurora",       // 内置配色名或别名；留空/不写=每次启动随机配色
  "colors": ["#ff00aa", "#00ffcc", "#ffffff"],  // 可选：2~8 个渐变色标，写了就覆盖 palette
  "banner": "  ____  ...",   // 可选：自定义顶部 ASCII 横幅（多行用 \n；建议每行 <= 54 列，别挤掉歌词）
  "title": "PHOSPHOR",       // 可选：顶边标题，默认 PHOSPHOR
  "tagline": "终端整合包  ·  Rust Terminal Suite", // 可选：标语行 ◆ 后面的文字
  "menu_title": "模块导航",  // 可选：菜单分隔线标题
  "welcome": "Welcome to Phosphor!", // 可选：启动欢迎语
  "show_lyrics": true        // 可选：false 隐藏横幅右侧三行歌词面板
}

内置配色名 / 别名：
  荧光绿  neon-green / green
  赛博青紫  cyber / cyberpunk
  熔岩      lava
  极光      aurora
  冰蓝      ice
  日落      sunset
  紫罗兰    violet
  黄金      gold

三、items（菜单条目）
---------------------
{
  "category": "工具",        // 可选，默认 "插件"；同名分类会合并
  "id": "my-module",         // 可选：本模块的 id，供其它条目/插件依赖（重复会报错并跳过后者）
  "requires": [],            // 可选：依赖的插件 id / 模块 id / 内置能力；别名 depends_on、dependencies
  "name": "系统信息",        // 必填
  "desc": "查看系统信息",    // 可选，条目右侧说明
  "action": { ... }          // 必填，支持下面六种：
}

1) 挂内置模块（可改名、换分类、做快捷入口）
   { "type": "builtin", "module": "music_spectrum" }   // 可选：music_spectrum / render3d / falling_sand / hyperdrive（warp / star / tunnel） / cyber_eye（eye / iris）
                                                       //       sysmon（monitor）/ matrix_rain（matrix / rain）/ clock / wireframe（wire）/ code_stream（code / binary）
                                                       //       neon_city（city / neon）/ lenia（nebula / particles）/ image_art（image / art / picture）/ split_view（split）/ screensaver

2) 全屏阅读文本（支持滚动）
   { "type": "text", "title": "标题（可选，默认条目名）", "content": "支持\n换行" }

3) 执行命令（Windows 下通过 cmd /C 执行；结束后按 Enter 返回菜单）
   { "type": "command", "command": "systeminfo" }

4) 打开网址/邮箱（调用系统默认浏览器）
   { "type": "url", "url": "https://example.com" }

5) 调用 DLL 插件的原生函数（只能写在 DLL 的 manifest 里，JSON 插件里使用会报错）
   { "type": "dll", "id": "my-action" }

6) DLL 自绘全屏模块（只能写在 DLL 的 manifest 里；画面、动画、按键全由插件决定）
   { "type": "dll_module", "id": "clock" }

7) 查看成就与彩蛋页面
   { "type": "achievements" }

在线服务（「在线服务」分类）由账号服务器统一下发并锁定：
· 在线服务菜单由服务器统一下发，入口、文案、顺序、开关不能由本地插件或用户修改
· 客户端把服务器配置缓存到 Config/online_menu.json 和 Config/online_menu.md5
· 使用 MD5 校验本地缓存；校验不对或与服务器不一致时会从服务器重新拉取
· 插件不能向「在线服务」分类添加条目，也不能使用登录/排行/崩溃上报/插件中心/更新等在线模块动作
· 更新与插件仍走 GitHub 仓库 HGfds29/Phosphor；登录 / 排行 / 崩溃上报走 Phosphor 账号服务器

四、模块 id 与依赖（附属模块）
------------------------------
可以把一个插件或条目做成另一个模块的附属模块，用 requires / depends_on / dependencies 声明依赖：

· 插件级依赖（写在插件顶层）：缺依赖时整个插件不加载，写入 errors.log，主菜单底栏显示错误数。
    {
      "id": "addon", "name": "附属插件",
      "requires": ["base"],
      "items": [ ... ]
    }

· 条目级依赖（写在 items 条目里）：缺依赖时只跳过该条目，其它条目照常加载并报错。
    {
      "category": "扩展", "id": "chapter-2", "name": "续章",
      "requires": ["base", "base-module"],
      "action": { "type": "text", "content": "..." }
    }

· 依赖目标可以是：
  1) 另一个插件的 id（顶层 "id" 字段，默认是文件名）
  2) 另一个条目的 "id"（dll / json 插件均可）
  3) 内置能力：music_spectrum（别名 music / spectrum）、render3d（3d / render）、
     falling_sand（sand）、hyperdrive（warp / star / tunnel）、cyber_eye（eye / iris）、
     sysmon（monitor）、matrix_rain（matrix / rain）、clock、wireframe（wire）、code_stream（code / binary）、
     neon_city（city / neon）、lenia（nebula / particles）、image_art（image / art / picture）、split_view（split / multiview）、screensaver、
     server（online）、server_login、server_logout、leaderboard（ranking）、crash_report（crash）、check_update、plugin_center（plugin_store）、achievements（badges）、palette_picker
· 支持依赖链和任意文件顺序；找不到依赖、依赖插件被禁用/加载失败、循环依赖都会报错。
· 只有依赖全部满足的插件/条目才会出现在菜单里；错误详情见 Config/plugins/errors.log。

五、hotkeys（全局热键）
-----------------------
{
  "key": "f2",               // 支持单字符（字母/数字/符号）、f1~f12、enter、tab、space、backspace
  "name": "示例命令",         // 可选，按 ? 时显示的说明
  "action": { ... }          // 同 items 的 action
}

在主菜单按 ? 可以查看当前所有插件热键。注意别把单字符热键绑到 Q / Esc / 方向键 / Enter /
WASD / HJKL / [ / ] / \ / ? 等菜单自带按键上，否则会优先触发你的插件。热键字母不区分大小写。

五、DLL 原生插件
----------------
把编译好的 .dll 放进本目录即可，Phosphor 会用 LoadLibrary 加载它，并调用以下 C ABI 导出函数：

  uint32_t phosphor_plugin_abi_version(void);
      必须返回 1（当前 ABI 版本）。返回其它值或缺少此导出会被拒绝加载。

  const char* phosphor_plugin_manifest(void);
      返回 UTF-8 JSON 字符串，字段与上面的 JSON 插件完全一致（theme / items / hotkeys）。
      字符串在进程生命周期内保持有效；返回 NULL 视为失败。

  const char* phosphor_plugin_invoke(const char* action_id);   // 可选
      当菜单项/热键触发 {"type":"dll","id":"xxx"} 时调用，参数是 action_id。
      返回一个 UTF-8 字符串作为菜单底栏提示（返回空串会显示“已执行”）；返回 NULL 会报错。
      返回值只需在下次调用前有效，Phosphor 会立刻拷贝。
      这个函数在菜单的原始模式（raw mode + alternate screen）下运行，可以直接绘制自己的全屏界面，
      返回后 Phosphor 会整屏清空重绘菜单。

  ---- 自定义全屏模块（{"type":"dll_module","id":"xxx"} 使用）----

  const char* phosphor_plugin_module_render(const char* action_id, const char* ctx_json);
      必需（模块动作）。宿主约 30fps 调用一次，返回一帧完整画面的 UTF-8 字符串，可包含任意 ANSI 转义序列。
      宿主把这一帧放进同步更新序列一次性写出，只在进入模块和窗口缩放时清屏，平时不清屏（避免闪烁）。
      插件应自己铺满整屏并在帧内移动光标；返回 NULL 视为渲染失败，会退回主菜单并在底栏提示错误。
      ctx_json 每帧传入：
      {
        "type": "module_context",
        "action_id": "clock",
        "plugin": "my-plugin.dll",
        "version": "0.3.1.0.0011",
        "cols": 120, "rows": 30, "time_ms": 1234,
        "palette": { "name": "熔岩", "stops": [[r,g,b],[r,g,b],...] },
        "theme": { "title": "...", "tagline": "...", "menu_title": "...", "welcome": "..." }
      }

  int32_t phosphor_plugin_module_event(const char* action_id, const char* event_json);  // 可选
      宿主转发按键/窗口缩放事件；返回 0 继续运行，返回非 0 退出模块回到主菜单。
      Esc 始终由宿主接管直接退出，不会转发给插件。
      事件格式：
      { "type": "key", "key": "a", "ctrl": false, "shift": false, "alt": false }
      { "type": "key", "key": "up", "ctrl": false, "shift": false, "alt": false }
      方向键：up/down/left/right；其他命名键：enter/tab/back_tab/backspace/delete/insert/home/end/
      page_up/page_down/f1~f12/other；普通字符 key 就是字符本身（空格是 " "，大写字母带 shift=true）。
      { "type": "resize", "cols": 100, "rows": 30 }

  void phosphor_plugin_module_close(const char* action_id);   // 可选
      模块退出时调用（正常退出、插件要求退出或渲染失败都会调用），用于释放状态。

  插件可以自由在 manifest 的 items 里用任意 category 添加自己的分类和模块，
  分类/条目名称、说明、徽章类型、模块画面都由插件看 manifest 和渲染帧决定。

Rust 插件模板（Cargo.toml 中 crate-type = ["cdylib"]，edition 2024）：

  use std::cell::RefCell;
  use std::ffi::{c_char, CStr, CString};
  use std::sync::OnceLock;

  static MANIFEST: OnceLock<CString> = OnceLock::new();
  thread_local! {
      static LAST: RefCell<CString> = RefCell::new(CString::new("").unwrap());
  }

  fn out(msg: String) -> *const c_char {
      LAST.with(|cell| {
          *cell.borrow_mut() = CString::new(msg).unwrap_or_default();
          cell.borrow().as_ptr()
      })
  }

  #[unsafe(no_mangle)]
  pub extern "C" fn phosphor_plugin_abi_version() -> u32 { 1 }

  #[unsafe(no_mangle)]
  pub extern "C" fn phosphor_plugin_manifest() -> *const c_char {
      MANIFEST.get_or_init(|| CString::new(r#"{
        "schema": 1, "id": "demo-dll", "name": "DLL 示例",
        "items": [
          {
            "category": "插件", "name": "打个招呼", "desc": "调用 DLL 原生函数",
            "action": { "type": "dll", "id": "hello" }
          },
          {
            "category": "我的分类", "name": "自绘模块", "desc": "插件自己画全屏",
            "action": { "type": "dll_module", "id": "clock" }
          }
        ]
      }"#).unwrap()).as_ptr()
  }

  #[unsafe(no_mangle)]
  pub extern "C" fn phosphor_plugin_invoke(action_id: *const c_char) -> *const c_char {
      let id = unsafe { CStr::from_ptr(action_id) }.to_string_lossy();
      out(if id == "hello" { "你好，来自 DLL！".into() } else { format!("未知动作：{id}") })
  }

  #[unsafe(no_mangle)]
  pub extern "C" fn phosphor_plugin_module_render(
      _action_id: *const c_char,
      ctx_json: *const c_char,
  ) -> *const c_char {
      let ctx = unsafe { CStr::from_ptr(ctx_json) }.to_string_lossy();
      // 示例：用 ANSI 清屏并在左上角打印上下文；真模块可在这里画任意界面
      out(format!("\x1b[2J\x1b[H 我的 DLL 模块\n {ctx}\n 按 Q 退出"))
  }

  #[unsafe(no_mangle)]
  pub extern "C" fn phosphor_plugin_module_event(
      _action_id: *const c_char,
      event_json: *const c_char,
  ) -> i32 {
      let ev = unsafe { CStr::from_ptr(event_json) }.to_string_lossy();
      if ev.contains("\"key\":\"q\"") || ev.contains("\"key\":\"Q\"") { 1 } else { 0 }
  }

  #[unsafe(no_mangle)]
  pub extern "C" fn phosphor_plugin_module_close(_action_id: *const c_char) {}

注意：
· DLL 与本程序共享同一进程，插件里的 panic/崩溃会直接带崩 Phosphor；请在导出函数内自行兜底，
  不要 panic 跨过 extern "C" 边界。
· 只把可信的 DLL 放进 Config/plugins/，加载的 DLL 会以完整权限运行。

六、加载失败怎么办
------------------
解析失败的条目会被跳过，其余内容继续生效；本目录会生成 errors.log 记录具体原因。
DLL 缺少导出、ABI 版本不对、manifest 解析失败也会写进 errors.log，并在主菜单底部提示错误数量。
依赖缺失同样会报错：插件顶层依赖缺失会跳过整个插件，条目依赖缺失只跳过该条目。
"##;
