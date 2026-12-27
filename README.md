# Phosphor

Phosphor 是一个赛博风 Rust 终端整合包 / 模块切换器：全屏 TUI 菜单、实时音频可视化、歌词同步、点阵视觉模块、插件系统（JSON / DLL）以及可选的账号与更新服务接入。

> 开源版本**不内置任何服务器地址**、账号或密钥。`Config/`、`target/` 与本地构建配置均已被 `.gitignore` 排除，不会提交到仓库。

## 功能

### 主菜单
- 启动时随机选择配色方案，ASCII 横幅 + 荧光渐变
- 分类折叠菜单（方向键展开 / 收起），`Q` / `Esc` 退出
- 主菜单右侧迷你频谱与歌词同步显示
- 内置 8 套配色，也可跟随播放歌曲的专辑封面自动取色（过滤过暗颜色并提亮）
- 支持在主菜单切换当前配色方案

### 内置模块
| 分类 | 模块 | 说明 |
| --- | --- | --- |
| 音频 | 音乐频谱 | WASAPI 回环采集 + FFT 实时频谱 |
| 视觉 | 3D 渲染器 | 终端 Braille 点阵实时光照渲染 |
| 视觉 | 曲速星环 | 音频驱动的曲速隧道 / 螺旋星云 / 声纹曼陀罗 |
| 视觉 | 赛博之眼 | 8 瓣点阵虹膜、机械瞳孔、扫描线与 HUD 遥测 |
| 模拟 | 落沙沙盒 | 半方块像素的沙粒与流体模拟 |
| 在线 | 账号登录 / 检查更新 / 退出登录 | 可选，需要自行配置服务器地址 |
| 外观 | 配色方案 | 手动切换或跟随专辑封面取色 |

### 插件系统
- 在可执行文件同目录的 `Config/plugins/` 放置 JSON 或 DLL 插件
- 插件可自定义分类、菜单条目、主题覆盖、热键与动作
- 动作支持：内置模块、文本阅读、外部命令、打开链接、DLL 调用、DLL 自绘全屏模块
- 支持模块依赖：`requires` / `depends_on` / `dependencies`（字符串或数组）
  - 插件级依赖缺失：跳过整个插件并报错
  - 条目级依赖缺失：只跳过该条目并报错
  - 支持依赖链、循环依赖检测、目标禁用报错，错误写入 `Config/plugins/errors.log`
- 首次启动会在 `Config/plugins/` 生成 `README.txt` 与示例插件

### 服务器配置（可选）
开源仓库不包含服务器地址。需要登录或检查更新时，任选一种方式配置：

1. 设置环境变量 `PHOSPHOR_SERVER_URL`（优先级最高），例如：

```powershell
$env:PHOSPHOR_SERVER_URL = "https://your-server.example"
```

2. 编辑可执行文件同目录的 `Config/server.json`：

```json
{
  "url": "https://your-server.example"
}
```

优先级：环境变量 `PHOSPHOR_SERVER_URL` > `Config/server.json` > 未配置。登录界面只显示服务器是否已配置，不会展示真实地址。

## 构建与运行

环境要求：
- Rust（edition 2024，建议最新 stable 工具链）
- Windows 10/11（音频采集、SMTC 媒体信息与网易云进度读取依赖 Windows）
- 推荐使用 Windows Terminal（`wt.exe`），显示效果与字体渲染更好

```powershell
cargo build --release
.\target\release\Phosphor.exe
```

首次启动会在 exe 同目录创建 `Config/`（`config.toml`、`server.json`、`plugins/`）。

## 操作
- 主菜单：方向键 / `W` `S` 移动，`Enter` 进入，`←` `→` / `Space` 折叠展开，`C` 打开配色方案，`Q` / `Esc` 退出
- 模块内一般：`Q` / `Esc` 返回主菜单；赛博之眼支持 `Space` 暂停、`H` 切换 HUD；曲速星环支持 `Tab` 切换模式、`1/2/3` 直选、`Space` 暂停

## 隐私与开源注意
- 不要提交 `Config/` 目录：其中的 `server.json` 与 `account.json` 可能包含服务器地址和登录令牌
- 仓库不包含任何真实服务器地址、账号、密码、令牌或云端部署信息
- `Config/`、`target/`、`debug.log`、本地 `.cargo/` 配置均已加入 `.gitignore`

## 许可证
MIT，详见 [LICENSE](LICENSE)。
