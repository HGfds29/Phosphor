# Phosphor 插件仓库

Phosphor 客户端里的「插件中心（GitHub）」会读取本目录的 [`index.json`](index.json)，把列表里的 **DLL 插件**下载到 `Config/plugins/`。客户端已停用 JSON 插件，本目录不再提供或接受 `.json` 插件文件。

完整的 DLL 官方插件发布流程、ABI 说明、Rust 模板和检查清单见 [`PUBLISHING.md`](PUBLISHING.md)。

## 当前官方插件

| 名称 | ID | 说明 |
|---|---|---|
| 赛博语录 | `cyber-quotes` | 赛博朋克 / 极客风格台词阅读页（`cyber_quotes.dll`） |
| 开发工具箱 | `dev-toolbox` | 内置模块重新分类与 GitHub 快捷入口（`dev_toolbox.dll`） |
| 星沙锻造场 | `star-sandbox` | 原生 Braille 自绘「旋涡星系」（F8）与「引力星沙」，跟随主调色板变色（`star_sandbox.dll`） |
| 极客运维箱 | `sys-admin-kit` | 网络 / 端口 / 进程 / 系统信息排查、DNS 刷新、hosts 打开、指令速查与文档直达（F9 / F10，`sys_admin_kit.dll`） |
| 霓虹浪人主题 | `neon-ronin` | 全局主题覆盖：青紫霓虹渐变与点阵横幅，附视觉快捷入口（F6）；卸载并重启后恢复（`neon_ronin.dll`） |

> 所有官方插件源码都在 [`../plugin-src/`](../plugin-src/)；安装主题类插件后需重启生效，卸载并重启即可恢复原主题。

## 本地自检

修改本目录插件或 `index.json` 后、提交前运行：

```powershell
python plugin-src/validate_plugins.py
```

脚本会核对索引字段、文件名安全规则、URL 域名白名单、SHA-256、文件大小、DLL `MZ`/PE x64 头，以及（存在源码 manifest 时的）动作、热键、内置模块、条目 ID 冲突和主题色标规则。

## 新增插件

1. 把编译好的 `.dll` 放到本目录（也可以作为 GitHub Release 附件发布）。
2. 在 `index.json` 的 `plugins` 数组里加一条记录：

```json
{
  "id": "my-plugin",
  "name": "我的插件",
  "version": "1.0.0",
  "author": "your-name",
  "category": "社区",
  "description": "一句话说明",
  "file": "my_plugin.dll",
  "url": "https://raw.githubusercontent.com/HGfds29/Phosphor/main/plugin-repo/my_plugin.dll",
  "sha256": "64 位小写十六进制 SHA-256，可省略"
}
```

规则：

- `file` 只能是安全的 `.dll` 文件名（不能有路径分隔符、`..`、隐藏文件）；`.json` 条目会被客户端直接跳过。
- `url` 必须是 GitHub 域名（`github.com` / `raw.githubusercontent.com` 等），以 `.dll` 结尾或包含 `/releases/download/`。
- 客户端会校验 DLL 带 `MZ` 头，并在提供了 `sha256` 时校验文件哈希。
- DLL 必须导出 `phosphor_plugin_abi_version`（返回 1）和 `phosphor_plugin_manifest`（返回 UTF-8 JSON manifest）；完整字段与 Rust 模板见客户端生成的 `Config/plugins/README.txt` 和 [`PUBLISHING.md`](PUBLISHING.md)。