# Phosphor 官方插件源码

本目录保存 `plugin-repo/` 中全部官方 **DLL 插件**的可复现 Rust 源码；Phosphor 已停用 JSON 插件，官方插件一律以 `.dll` 形式分发。

| 目录 | 产物 | 说明 |
|---|---|---|
| `star-sandbox/` | `star_sandbox.dll` | 星沙锻造场：两个 Braille 自绘全屏模块（旋涡星系、引力星沙）+ 原生 invoke |
| `cyber-quotes/` | `cyber_quotes.dll` | 赛博语录：嵌入 manifest，提供文本阅读条目 |
| `dev-toolbox/` | `dev_toolbox.dll` | 开发工具箱：嵌入 manifest，重新分类内置模块 + GitHub 快捷入口 |
| `sys-admin-kit/` | `sys_admin_kit.dll` | 极客运维箱：嵌入 manifest，运维快捷动作与热键 |
| `neon-ronin/` | `neon_ronin.dll` | 霓虹浪人主题：嵌入 manifest，全局主题覆盖与快捷入口 |

四个声明式 DLL 插件（`cyber-quotes`、`dev-toolbox`、`sys-admin-kit`、`neon-ronin`）没有自定义 Rust 逻辑：`src/lib.rs` 只导出 `phosphor_plugin_abi_version` 和 `phosphor_plugin_manifest`，manifest 取自各自目录的 `manifest.json`（UTF-8 JSON 文本）。如需修改菜单、主题或文案，改对应 `manifest.json` 后重新编译即可。

## 构建与发布

每个插件目录都是独立 Cargo workspace（`crate-type = ["cdylib"]`），不改动主程序 `Cargo.toml` 与 `src/version.rs`。

```powershell
# 原生自绘插件（带外部依赖）
cd plugin-src\star-sandbox
cargo test --offline
cargo build --release --offline
Copy-Item .\target\release\star_sandbox.dll ..\..\plugin-repo\star_sandbox.dll -Force

# 四个嵌入 manifest 的 DLL 插件（无外部依赖）
$plugins = @(
  @('cyber-quotes', 'cyber_quotes'),
  @('dev-toolbox', 'dev_toolbox'),
  @('sys-admin-kit', 'sys_admin_kit'),
  @('neon-ronin', 'neon_ronin')
)
foreach ($p in $plugins) {
  Push-Location "plugin-src\$($p[0])"
  cargo build --release --offline
  Pop-Location
  Copy-Item "plugin-src\$($p[0])\target\release\$($p[1]).dll" "plugin-repo\$($p[1]).dll" -Force
}
```

复制到 `plugin-repo/` 后，运行 `python plugin-src/validate_plugins.py` 校验索引、SHA-256 与 PE 头，并按 `plugin-repo/PUBLISHING.md` 更新 `plugin-repo/index.json` 的 `sha256`。

`star-sandbox` 的集成测试默认加载 `target/<profile>/star_sandbox.dll`，也可通过环境变量指定待测二进制：

```powershell
$env:STAR_SANDBOX_DLL = (Resolve-Path .\target\release\star_sandbox.dll).Path
cargo test --offline
```