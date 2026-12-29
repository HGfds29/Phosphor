# Phosphor 官方插件发布指南

本文说明如何把 **JSON 声明式插件** 和 **DLL 原生插件** 发布到 Phosphor 官方 GitHub 插件中心。

当前官方分发源固定为：

- 仓库：`HGfds29/Phosphor`
- 分支：`main`
- 索引：`plugin-repo/index.json`
- 客户端读取地址：`https://raw.githubusercontent.com/HGfds29/Phosphor/main/plugin-repo/index.json`

目前没有单独的 `official` 字段；只要插件文件放在本目录的 `plugin-repo/` 下，并且出现在 `index.json` 中，就会作为官方插件出现在客户端的「在线服务 → 插件中心（GitHub）」里。

---

## 一、发布 JSON 插件

### 1. 准备插件文件

把 `.json` 插件放到 `plugin-repo/你的插件.json`，一个文件就是一个插件。最小结构示例：

```json
{
  "schema": 1,
  "id": "my-plugin",
  "name": "我的插件",
  "version": "1.0.0",
  "author": "HGfds29",
  "description": "一句话说明",
  "enabled": true,
  "items": [
    {
      "category": "工具",
      "id": "my-module",
      "name": "示例功能",
      "desc": "在菜单里显示的说明",
      "action": {
        "type": "text",
        "title": "示例功能",
        "content": "内容支持 \n 换行。"
      }
    }
  ]
}
```

完整字段说明以客户端生成的 `Config/plugins/README.txt` 为准，支持主题覆盖、菜单条目、全局热键、依赖（`requires` / `depends_on` / `dependencies`）以及 `builtin` / `text` / `command` / `url` / `achievements` 等动作。

### 2. 计算 SHA-256

```powershell
Get-FileHash -Algorithm SHA256 .\plugin-repo\你的插件.json
```

把输出结果转成 **64 位小写十六进制**，填到索引的 `sha256` 字段。建议官方插件必须填写；文件内容更新后要同步更新该值，否则客户端安装时会报哈希校验失败。

### 3. 更新 `plugin-repo/index.json`

在 `plugins` 数组里增加一条：

```json
{
  "id": "my-plugin",
  "name": "我的插件",
  "version": "1.0.0",
  "author": "HGfds29",
  "category": "工具",
  "description": "一句话说明",
  "file": "my_plugin.json",
  "url": "https://raw.githubusercontent.com/HGfds29/Phosphor/main/plugin-repo/my_plugin.json",
  "sha256": "64位小写十六进制SHA-256"
}
```

### 4. 索引字段与校验规则

| 字段 | 说明 |
|---|---|
| `id` | 必填，插件唯一标识 |
| `name` | 必填，客户端显示名 |
| `version` | 建议填写，留空时客户端按 `1.0.0` 显示 |
| `author` | 建议填写，留空显示 `unknown` |
| `category` | 建议填写，留空显示 `社区` |
| `description` | 插件说明 |
| `file` | 必填，下载后的文件名，只能是安全的 `.json` / `.dll` 文件名 |
| `url` | 必填，必须是 GitHub 域名，且以 `.json`、`.dll` 结尾或包含 `/releases/download/` |
| `sha256` | 可选但推荐，必须是 64 位十六进制；格式不对会被当作未提供 |

安全限制：

- `file` 最长 80 字符，不能包含 `/`、`\`、`..`，不能以 `.` 开头，只能包含字母、数字、`_`、`-`、`.`
- 下载地址只允许 `github.com`、`raw.githubusercontent.com`、`objects.githubusercontent.com`、`release-assets.githubusercontent.com`
- 单文件上限 **20 MB**
- JSON 插件顶层必须是对象；DLL 文件必须带 Windows PE 的 `MZ` 头
- 插件不能向「在线服务」分类添加条目，也不能使用登录、排行榜、崩溃上报、插件中心、检查更新等在线动作
- 插件自带版本号和 Phosphor 客户端版本号相互独立，不需要修改 `src/version.rs`

### 5. 更新插件

1. 替换 `plugin-repo/` 里的插件文件
2. 提高插件自己的 `version`
3. 重新计算 `sha256`
4. 更新 `plugin-repo/index.json` 并推送到 `main`

用户在插件中心按 `R` 刷新后，选中插件按 Enter 即可安装或覆盖更新。

---

## 二、发布 DLL 原生插件

DLL 插件适合实现原生逻辑、外部调用或自定义全屏渲染模块。Phosphor 使用 `LoadLibrary` 加载 DLL，所以必须是 **Windows 平台对应的架构（通常为 x64）**。

### 1. 放置与分发方式

两种方式任选其一：

1. **直接放在插件仓库**：`plugin-repo/你的插件.dll`，索引里的 `url` 使用 raw 链接：
   ```json
   "file": "my_plugin.dll",
   "url": "https://raw.githubusercontent.com/HGfds29/Phosphor/main/plugin-repo/my_plugin.dll"
   ```
2. **上传为 GitHub Release 附件**：索引 `url` 使用 Release 下载地址，例如：
   ```json
   "url": "https://github.com/HGfds29/Phosphor/releases/download/<tag>/my_plugin.dll"
   ```
   这类地址包含 `/releases/download/`，客户端会接受。

DLL 同样受 20 MB 大小限制，并建议填写 `sha256`。

### 2. DLL 必须导出的 C ABI 函数

#### 必需导出

```c
uint32_t phosphor_plugin_abi_version(void);
```

必须返回 `1`（当前 ABI 版本）。缺少该导出或返回其他版本号会被客户端拒绝加载。

```c
const char* phosphor_plugin_manifest(void);
```

返回 UTF-8 JSON 字符串，字段格式和 JSON 插件完全一致（`schema` / `id` / `name` / `version` / `theme` / `items` / `hotkeys` / `requires` 等）。返回的指针必须在进程生命周期内有效；返回 `NULL` 视为加载失败。

#### 可选导出：普通原生动作

```c
const char* phosphor_plugin_invoke(const char* action_id);
```

当 manifest 中的条目或热键使用下面动作时调用：

```json
{ "type": "dll", "id": "hello" }
```

- `action_id` 是 JSON 里的 `id`
- 返回 UTF-8 字符串会在主菜单底部提示
- 返回 `NULL` 会报错
- 返回值只需在下次调用前有效，Phosphor 会立即拷贝
- 这个函数在菜单原始模式（raw mode + alternate screen）下执行，可以直接绘制自己的全屏界面；返回后 Phosphor 会清屏并重绘菜单

#### 可选导出：DLL 自绘全屏模块

manifest 中使用：

```json
{ "type": "dll_module", "id": "clock" }
```

对应导出：

```c
const char* phosphor_plugin_module_render(const char* action_id, const char* ctx_json);
int32_t phosphor_plugin_module_event(const char* action_id, const char* event_json); // 可选
void phosphor_plugin_module_close(const char* action_id);                            // 可选
```

- `phosphor_plugin_module_render` 约 30fps 调用一次，返回一帧完整 UTF-8 画面，可包含 ANSI 转义序列
- 宿主只在进入模块和窗口缩放时清屏，平时不清屏，插件需要自己铺满画面并移动光标
- 返回 `NULL` 视为渲染失败，会退回主菜单
- `event_json` 包含按键或窗口缩放事件，`phosphor_plugin_module_event` 返回 `0` 继续运行，返回非 `0` 退出模块；`Esc` 始终由宿主接管
- 模块退出、渲染失败或插件要求退出时会调用 `phosphor_plugin_module_close`
- 每帧传入的 `ctx_json` 包含 `action_id`、`plugin`、`version`、`cols`、`rows`、`time_ms`、`palette`（`name` + `stops`）和 `theme`（`title` / `tagline` / `menu_title` / `welcome`）

事件格式示例：

```json
{ "type": "key", "key": "a", "ctrl": false, "shift": false, "alt": false }
{ "type": "key", "key": "up", "ctrl": false, "shift": false, "alt": false }
{ "type": "resize", "cols": 100, "rows": 30 }
```

方向键：`up/down/left/right`；其他命名键：`enter/tab/back_tab/backspace/delete/insert/home/end/page_up/page_down/f1~f12/other`；普通字符的 `key` 就是字符本身（空格为 `" "`，大写字母带 `shift=true`）。

注意：`dll` 和 `dll_module` 动作只能写在 DLL 的 manifest 里，JSON 插件使用会被拒绝。

### 3. Rust DLL 最小模板

`Cargo.toml`：

```toml
[package]
name = "phosphor-my-plugin"
version = "1.0.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]
```

`src/lib.rs`：

```rust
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
pub extern "C" fn phosphor_plugin_abi_version() -> u32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn phosphor_plugin_manifest() -> *const c_char {
    MANIFEST
        .get_or_init(|| {
            CString::new(
                r#"{
                  "schema": 1,
                  "id": "my-dll-plugin",
                  "name": "我的 DLL 插件",
                  "version": "1.0.0",
                  "author": "HGfds29",
                  "items": [
                    {
                      "category": "原生插件",
                      "name": "打个招呼",
                      "desc": "调用 DLL 原生函数",
                      "action": { "type": "dll", "id": "hello" }
                    },
                    {
                      "category": "原生插件",
                      "name": "自绘模块",
                      "desc": "由 DLL 自己渲染全屏画面",
                      "action": { "type": "dll_module", "id": "demo" }
                    }
                  ]
                }"#,
            )
            .unwrap()
        })
        .as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn phosphor_plugin_invoke(action_id: *const c_char) -> *const c_char {
    let id = unsafe { CStr::from_ptr(action_id) }.to_string_lossy();
    out(if id == "hello" {
        "你好，来自 DLL！".into()
    } else {
        format!("未知动作：{id}")
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn phosphor_plugin_module_render(
    _action_id: *const c_char,
    ctx_json: *const c_char,
) -> *const c_char {
    let ctx = unsafe { CStr::from_ptr(ctx_json) }.to_string_lossy();
    out(format!("\x1b[2J\x1b[H 我的 DLL 模块\n{ctx}\n按 Q 退出"))
}

#[unsafe(no_mangle)]
pub extern "C" fn phosphor_plugin_module_event(
    _action_id: *const c_char,
    event_json: *const c_char,
) -> i32 {
    let ev = unsafe { CStr::from_ptr(event_json) }.to_string_lossy();
    if ev.contains("\"key\":\"q\"") || ev.contains("\"key\":\"Q\"") {
        1
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn phosphor_plugin_module_close(_action_id: *const c_char) {}
```

编译：

```powershell
cargo build --release
```

产物位于 `target\release\phosphor_my_plugin.dll`（文件名以 Cargo 包名为准），复制到 `plugin-repo/` 或作为 Release 附件上传即可。

> 如果使用较旧的 Rust 工具链（不支持 edition 2024 的 `#[unsafe(no_mangle)]`），请改用 `#[no_mangle]`，并保持 `extern "C"` 导出签名不变。

### 4. 本地验证

发布前建议先在本机测试：

1. 把 DLL 复制到 Phosphor.exe 同级的 `Config/plugins/`
2. 启动 Phosphor
3. 检查是否出现在菜单里
4. 查看 `Config/plugins/errors.log` 是否有加载错误

常见加载错误：

- 缺少 `phosphor_plugin_abi_version`：不是 Phosphor DLL 插件，或导出名拼错
- ABI 版本不受支持：`phosphor_plugin_abi_version()` 返回值不是 `1`
- 缺少 `phosphor_plugin_manifest` 或返回空指针
- manifest JSON 解析失败或字段不合法
- 依赖缺失：插件顶层依赖缺失会跳过整个插件，条目级依赖缺失只跳过对应条目

### 5. 发布 DLL 插件

1. 把 DLL 放到 `plugin-repo/`，或上传到 GitHub Release 附件
2. 计算 SHA-256：
   ```powershell
   Get-FileHash -Algorithm SHA256 .\plugin-repo\你的插件.dll
   ```
3. 在 `plugin-repo/index.json` 添加 DLL 条目：

```json
{
  "id": "my-dll-plugin",
  "name": "我的 DLL 插件",
  "version": "1.0.0",
  "author": "HGfds29",
  "category": "原生插件",
  "description": "演示原生调用与自绘全屏模块",
  "file": "my_plugin.dll",
  "url": "https://raw.githubusercontent.com/HGfds29/Phosphor/main/plugin-repo/my_plugin.dll",
  "sha256": "64位小写十六进制SHA-256"
}
```

4. 提交并推送到 `main`
5. 在客户端「在线服务 → 插件中心（GitHub）」按 `R` 刷新，选中插件按 Enter 安装

> 打开插件中心时 Phosphor 会先卸载当前已加载的 DLL，再进入插件中心，因此可以在插件中心里覆盖更新 DLL；如果文件仍被外部程序占用，替换会失败并给出提示。

---

## 三、发布前检查清单

- [ ] JSON/DLL 文件名安全，符合 `.json` / `.dll` 命名规则
- [ ] 文件大小不超过 20 MB
- [ ] 索引里的 `id`、`name`、`version`、`file`、`url` 完整
- [ ] `url` 是 GitHub 域名，且能被客户端下载
- [ ] 已填写正确的 64 位 `sha256`
- [ ] JSON 顶层是对象；DLL 带 `MZ` 头并导出必需 ABI 函数
- [ ] 插件没有修改「在线服务」分类或使用受限在线动作
- [ ] 已在本地 `Config/plugins/` 验证加载，`errors.log` 无错误
- [ ] 已推送 `plugin-repo/` 和 `plugin-repo/index.json` 到 `main`

## 四、DLL 安全提醒

DLL 插件和 Phosphor 运行在同一个进程里，拥有完整权限：

- 只发布、也只安装可信来源的 DLL
- 导出函数内不要 panic，尤其是不要跨越 `extern "C"` 边界 panic
- 插件崩溃会直接导致 Phosphor 崩溃
- 发布前先在干净环境测试，避免依赖缺失的运行库导致加载失败