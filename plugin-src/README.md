# Phosphor 官方插件源码

本目录保存 `plugin-repo/` 中原生 DLL 插件的可复现 Rust 源码；JSON 声明式插件直接放在 `plugin-repo/` 下。

## star-sandbox（星沙锻造场）

- 源码：`plugin-src/star-sandbox/`
- 独立 Cargo workspace（`crate-type = ["cdylib"]`），不改动主程序 `Cargo.toml` 与 `src/version.rs`
- 两个自绘全屏 Braille 模块：`galaxy`（旋涡星系）、`gravity`（引力星沙），以及原生 invoke 动作 `about`

构建与发布产物：

```powershell
cd plugin-src\star-sandbox
cargo test --offline
cargo build --release --offline
Copy-Item .\target\release\star_sandbox.dll ..\..\plugin-repo\star_sandbox.dll -Force
```

复制到 `plugin-repo/` 后，按 `plugin-repo/PUBLISHING.md` 重新计算 SHA-256 并更新 `plugin-repo/index.json`。

集成测试默认加载 `target/<profile>/star_sandbox.dll`，也可通过环境变量指定待测二进制：

```powershell
$env:STAR_SANDBOX_DLL = (Resolve-Path .\target\release\star_sandbox.dll).Path
cargo test --offline
```
