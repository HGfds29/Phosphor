# Phosphor 插件仓库

Phosphor 客户端里的「插件中心（GitHub）」会读取本目录的 [`index.json`](index.json)，把列表里的插件下载到 `Config/plugins/`。

完整的 JSON / DLL 官方插件发布流程、ABI 说明、Rust DLL 模板和检查清单见 [`PUBLISHING.md`](PUBLISHING.md)。

## 新增插件

1. 把 `.json` 声明式插件或 `.dll` 原生插件放到本目录（DLL 也可以作为 GitHub Release 附件发布）。
2. 在 `index.json` 的 `plugins` 数组里加一条记录：

```json
{
  "id": "my-plugin",
  "name": "我的插件",
  "version": "1.0.0",
  "author": "your-name",
  "category": "社区",
  "description": "一句话说明",
  "file": "my_plugin.json",
  "url": "https://raw.githubusercontent.com/HGfds29/Phosphor/main/plugin-repo/my_plugin.json",
  "sha256": "64 位小写十六进制 SHA-256，可省略"
}
```

规则：

- `file` 只能是安全的 `.json` / `.dll` 文件名（不能有路径分隔符、`..`、隐藏文件）。
- `url` 必须是 GitHub 域名（`github.com` / `raw.githubusercontent.com` 等），JSON 可以直接用 raw 链接，DLL 建议放到 Release 附件。
- 客户端会校验 JSON 顶层是对象、DLL 带 `MZ` 头，并在提供了 `sha256` 时校验文件哈希。
- 插件格式（分类、条目、依赖、主题、DLL 导出函数）详见客户端生成在 `Config/plugins/README.txt` 的完整说明。