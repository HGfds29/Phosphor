# Phosphor 官方插件发布指南（DLL-only）

Phosphor 已**停用 JSON 插件**：`Config/plugins/` 里的 `.json` 文件不会再被加载，客户端插件中心也只接受 `.dll`。

所有官方插件都以 Windows x64 DLL 形式发布。DLL 通过稳定的 C ABI 导出函数，其中 `phosphor_plugin_manifest()` 返回一段 UTF-8 JSON 文本作为 manifest（菜单、主题、热键等声明仍写在 JSON 里，但它必须由 DLL 导出，不能作为独立 `.json` 插件文件分发）。

---

## 一、官方插件的分发方式

官方插件索引固定在仓库 `main` 分支：

```text
plugin-repo/index.json
```

客户端通过以下地址读取索引：

```text
https://raw.githubusercontent.com/HGfds29/Phosphor/main/plugin-repo/index.json
```

插件下载地址只允许 GitHub 域名：

- `github.com`
- `raw.githubusercontent.com`
- `objects.githubusercontent.com`
- `release-assets.githubusercontent.com`

分发限制：

- 只接受 `.dll` 文件
- 文件名最长 80 字符，不能有 `/`、`\`、`..`，不能以 `.` 开头，只能包含字母、数字、`_`、`-`、`.`
- 单插件最大 20 MB
- URL 必须以 `.dll` 结尾或包含 `/releases/download/`
- 官方索引条目必须提供 64 位小写十六进制 `sha256`

`plugin-repo/index.json` 格式：

```json
{
  "schema": 1,
  "plugins": [
    {
      "id": "my-plugin",
      "name": "我的插件",
      "version": "1.0.0",
      "author": "your-name",
      "category": "社区",
      "description": "一句话说明",
      "file": "my_plugin.dll",
      "url": "https://raw.githubusercontent.com/HGfds29/Phosphor/main/plugin-repo/my_plugin.dll",
      "sha256": "64 位小写十六进制 SHA-256"
    }
  ]
}
```

字段说明：

| 字段 | 必填 | 说明 |
|---|---|---|
| `id` | 是 | 插件唯一标识（小写字母/数字/短横线） |
| `name` | 是 | 插件中心显示名 |
| `version` | 建议 | 语义化版本，客户端缺省显示 `1.0.0` |
| `author` | 建议 | 作者名，缺省显示 `unknown` |
| `category` | 建议 | 插件分类，缺省显示 `社区` |
| `description` | 否 | 插件中心详情行说明 |
| `file` | 是 | 下载保存到 `Config/plugins/` 的文件名，必须以 `.dll` 结尾 |
| `url` | 是 | GitHub 域名下载链接；可以放在 `plugin-repo/` 或 GitHub Release 附件 |
| `sha256` | 官方必填 | DLL 文件的 SHA-256，用于客户端下载校验 |

> `.json` 条目会被客户端插件中心直接跳过，不计入可用插件。

---

## 二、DLL 必须导出的 C ABI

DLL 必须与 Phosphor 同为 **Windows x64**。所有导出函数建议使用 `extern "C"`，并且不要 panic 跨过 C ABI 边界。

### 1. 必需导出

```c
uint32_t phosphor_plugin_abi_version(void);
```

必须返回 `1`（当前 ABI 版本）。返回其它值、或者没有该导出，插件会被拒绝加载并写入 `Config/plugins/errors.log`。

```c
const char* phosphor_plugin_manifest(void);
```

返回 UTF-8 JSON 字符串作为 manifest。返回的指针必须在进程生命周期内保持有效；返回 `NULL` 会导致加载失败。

### 2. 可选导出：原生动作

```c
const char* phosphor_plugin_invoke(const char* action_id);
```

当 manifest 的菜单项/热键触发 `{"type":"dll","id":"xxx"}` 时调用，`action_id` 是 `"xxx"`。

- 返回 UTF-8 字符串作为菜单底栏提示；返回空串显示"已执行"
- 返回 `NULL` 视为失败
- 返回值只需在下次调用前有效，Phosphor 会立刻拷贝
- 该函数在原始模式（raw mode + alternate screen）下运行；如果自行绘制了全屏界面，返回后宿主会整屏清空重绘菜单

### 3. 可选导出：DLL 自绘全屏模块

当 manifest 的菜单项/热键触发 `{"type":"dll_module","id":"xxx"}` 时使用，必须导出 `phosphor_plugin_module_render`：

```c
const char* phosphor_plugin_module_render(const char* action_id, const char* ctx_json);
```

- 宿主约 30fps 调用一次，返回一帧完整画面的 UTF-8 字符串，可包含任意 ANSI 转义序列
- 宿主把这一帧放进同步更新序列一次性写出；只在进入模块和窗口缩放时清屏，平时不清屏
- 插件应自己铺满整屏并在帧内移动光标；返回 `NULL` 视为渲染失败，退回主菜单并在底栏提示错误

`ctx_json` 每帧传入，示例：

```json
{
  "type": "module_context",
  "action_id": "clock",
  "plugin": "my_plugin.dll",
  "version": "0.3.3.0.0017",
  "cols": 120,
  "rows": 30,
  "time_ms": 1234,
  "palette": { "name": "熔岩", "stops": [[255, 0, 128], [0, 255, 200]] },
  "theme": { "title": "...", "tagline": "...", "menu_title": "...", "welcome": "..." }
}
```

可选导出按键/缩放事件与退出清理：

```c
int32_t phosphor_plugin_module_event(const char* action_id, const char* event_json);
void phosphor_plugin_module_close(const char* action_id);
```

- `event` 返回 `0` 继续运行，返回非 `0` 退出模块回到主菜单
- `Esc` 始终由宿主接管，不会转发给插件
- 事件格式：
  - `{ "type": "key", "key": "a", "ctrl": false, "shift": false, "alt": false }`
  - 方向键：`up/down/left/right`；其他命名键：`enter/tab/back_tab/backspace/delete/insert/home/end/page_up/page_down/f1~f12/other`
  - 普通字符 `key` 就是字符本身；空格是 `" "`；大写字母带 `shift=true`
  - `{ "type": "resize", "cols": 100, "rows": 30 }`

`phosphor_plugin_module_close` 在模块退出（正常退出、插件要求退出或渲染失败）时调用，用于释放模块状态。

---

## 三、manifest 字段

manifest 是 DLL 导出的 JSON 文本，顶层必须是对象。完整字段说明也会生成在客户端 `Config/plugins/README.txt`，这里列出发布官方插件最常用的部分：

```json
{
  "schema": 1,
  "id": "my-plugin",
  "name": "我的插件",
  "version": "1.0.0",
  "author": "your-name",
  "description": "插件说明",
  "enabled": true,
  "requires": [],
  "theme": { ... },
  "items": [ ... ],
  "hotkeys": [ ... ]
}
```

### theme

```json
"theme": {
  "palette": "aurora",
  "colors": ["#00f5d4", "#00bbf9", "#9b5de5", "#f15bb5"],
  "banner": "多行 ASCII 横幅，建议每行 <= 54 列",
  "title": "PHOSPHOR",
  "tagline": "终端整合包  ·  Rust Terminal Suite",
  "menu_title": "模块导航",
  "welcome": "Welcome to Phosphor!",
  "show_lyrics": true
}
```

- `theme.colors` 为 2~8 个 `#RRGGBB` 色标；写了就覆盖 `theme.palette`
- `theme.palette` 可用内置配色名或别名（`neon-green` / `cyber` / `lava` / `aurora` / `ice` / `sunset` / `violet` / `gold` 及中文名）
- 插件主题只在插件启用时生效，不会注册进配色选择器；禁用/卸载插件后消失

### items

```json
{
  "category": "我的分类",
  "id": "my-module",
  "requires": [],
  "name": "条目名",
  "desc": "条目说明",
  "action": { "type": "text", "title": "标题", "content": "内容" }
}
```

动作类型：

| type | 说明 | 额外字段 |
|---|---|---|
| `builtin` | 打开内置模块 | `module`：`music_spectrum` / `render3d` / `falling_sand` / `hyperdrive` / `cyber_eye` / `sysmon` / `matrix_rain` / `clock` / `wireframe` / `code_stream` / `neon_city` / `lenia` / `image_art` / `split_view` / `screensaver` |
| `text` | 全屏阅读文本（可滚动） | `title`（可选）、`content` |
| `command` | 在 Windows `cmd /C` 执行命令，结束后按 Enter 返回 | `command` |
| `url` | 打开浏览器 / 邮件 | `url` |
| `dll` | 调用本 DLL 的 `phosphor_plugin_invoke(action_id)` | `id` |
| `dll_module` | 运行本 DLL 的自绘全屏模块 | `id` |
| `achievements` | 打开成就徽章页面 | 无 |

限制：

- 不能向 `在线服务` 分类添加条目
- 不能使用在线锁定动作：`plugin_center` / `plugin_store` / `leaderboard` / `ranking` / `crash_report` / `crash` / `server_login` / `server_logout` / `check_update`
- 条目 `id` 不能与内置模块 id 冲突，也不能重复；重复或冲突的条目会被跳过并报错

### 依赖（附属模块）

在插件顶层或条目里写 `requires` / `depends_on` / `dependencies`（字符串或字符串数组）：

```json
{ "id": "addon", "requires": ["base"], "items": [ ... ] }
```

- 插件级依赖缺失：跳过整个插件并写入 `Config/plugins/errors.log`
- 条目级依赖缺失：只跳过该条目并报错
- 依赖目标可以是：其它插件 `id`、其它条目的 `id`、内置模块/内置能力名
- 支持依赖链与任意文件加载顺序；循环依赖也会报错

### hotkeys

```json
{ "key": "f9", "name": "运维面板", "action": { "type": "url", "url": "https://example.com" } }
```

- 支持单字符（字母/数字/符号）、`f1`~`f12`、`enter`、`tab`、`space`、`backspace`
- 不要占用主菜单按键：`Q` / `Esc` / 方向键 / `Enter` / `WASD` / `HJKL` / `[` / `]` / `\` / `?` 等

---

## 四、Rust DLL 模板

### 最小插件（只用 manifest 声明菜单/主题）

`Cargo.toml`：

```toml
[package]
name = "my-plugin"
version = "1.0.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[workspace]

[profile.release]
opt-level = 3
lto = true
codegen-units = 1
strip = true
```

`src/lib.rs`：

```rust
use std::ffi::{CString, c_char};
use std::sync::OnceLock;

static MANIFEST: OnceLock<CString> = OnceLock::new();

#[unsafe(no_mangle)]
pub extern "C" fn phosphor_plugin_abi_version() -> u32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn phosphor_plugin_manifest() -> *const c_char {
    MANIFEST
        .get_or_init(|| CString::new(include_str!("../manifest.json")).unwrap_or_default())
        .as_ptr()
}
```

把 manifest 放进同目录 `manifest.json`，构建：

```powershell
cargo build --release --offline
```

产物为 `target\release\my_plugin.dll`。

### 带原生动作与自绘模块的插件

参考本仓库官方插件源码 `plugin-src/star-sandbox/`：它导出完整 ABI（`phosphor_plugin_invoke`、`phosphor_plugin_module_render`、`phosphor_plugin_module_event`、`phosphor_plugin_module_close`），并用 thread-local 输出缓冲区返回字符串、用 `OnceLock` 持有 manifest。

关键注意点：

- 所有字符串返回值只保证到下次调用前有效，Phosphor 会立即拷贝
- 模块渲染每帧返回完整 ANSI 画面；使用同步更新序列，不要整屏闪烁
- 不要在 `extern "C"` 导出函数里让 panic 跨边界；可参考 `star-sandbox` 用 `catch_unwind` 包裹
- 只把可信 DLL 放进 `Config/plugins/`：DLL 与 Phosphor 同进程、以完整权限运行，崩溃会带崩主程序

---

## 五、本地验证

修改 `plugin-repo/` 或插件源码后，在仓库根目录运行：

```powershell
python plugin-src/validate_plugins.py
```

检查内容：

- `index.json` 的插件 ID 唯一性、必填字段
- 文件名安全规则与 `.dll` 扩展名
- URL 域名白名单与 `.dll` / Release 下载路径
- 本地 `plugin-repo/<file>` 存在、大小 <= 20 MB
- `sha256` 为 64 位小写十六进制且与实际文件一致
- DLL 有 `MZ` 头、有效 PE 签名、x64 架构
- 若 `plugin-src/<id>/manifest.json` 存在，再校验 manifest 的条目、动作、热键、主题色标、依赖与 ID 冲突

验证插件本身能否被客户端解析/调用：

1. 将 DLL 复制到客户端测试目录的 `Config/plugins/`
2. 启动 Phosphor，确认菜单出现插件条目、无 `Config/plugins/errors.log` 错误；或在源码仓库运行相关单元测试
3. 对自绘模块实际进入并测试按键、窗口缩放、退出清理

---

## 六、发布步骤

1. **编译**：在 `plugin-src/<你的插件>/` 下执行 `cargo build --release --offline`，确认产物为 x64 DLL。
2. **放置文件**：把 DLL 复制到 `plugin-repo/<file>.dll`；如果放在 GitHub Release 附件，URL 使用 Release 下载地址。
3. **计算 SHA-256**：

   ```powershell
   (Get-FileHash .\plugin-repo\my_plugin.dll -Algorithm SHA256).Hash.ToLower()
   ```

4. **更新索引**：在 `plugin-repo/index.json` 的 `plugins` 数组追加条目，填写 `file`、`url` 与上一步得到的 `sha256`。
5. **自检**：

   ```powershell
   python plugin-src/validate_plugins.py
   ```

   必须输出 `校验通过`。
6. **提交并推送**到 `HGfds29/Phosphor` 的 `main` 分支。
7. **客户端验证**：在 Phosphor 主菜单打开「在线服务 → 插件中心（GitHub）」，确认列表出现该 DLL 插件，安装后菜单加载正常、无报错。

> 更新已有插件时：递增 manifest 中的 `version`，重新编译 DLL，更新 `index.json` 的 `sha256`（必要时更新 Release 附件），并确认客户端能覆盖安装。

---

## 七、安全提醒

- 插件分发只走 GitHub，不要把下载地址指向其他域名
- 官方索引必须填写真实 `sha256`，防止下载文件被替换
- 插件名称、简介与 manifest 不要暴露服务器地址、账号、令牌或个人路径
- 写入 manifest 的 `command` 动作会在用户机器上执行命令，发布前确认命令安全、可预期、无破坏性

---

## 八、发布检查清单

- [ ] 源码在 `plugin-src/<插件名>/`，可离线复现构建
- [ ] DLL 为 Windows x64，导出 `phosphor_plugin_abi_version`（返回 1）与 `phosphor_plugin_manifest`
- [ ] 如需 `dll` / `dll_module` 动作，已导出对应函数并处理退出清理
- [ ] 所有 `extern "C"` 导出函数不会 panic 跨边界
- [ ] `file` 和 `url` 都是 `.dll`（或 GitHub Release 下载地址），文件名安全
- [ ] `index.json` 的 `version` / `sha256` 与 DLL 一致
- [ ] `python plugin-src/validate_plugins.py` 校验通过
- [ ] 客户端插件中心安装、加载、卸载测试通过
- [ ] manifest / 插件信息已脱敏，不含服务器地址、密钥或个人路径