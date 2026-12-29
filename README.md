# Phosphor

Phosphor 是一个赛博风 Rust 终端整合包 / 模块切换器：全屏 TUI 菜单、实时音频可视化、歌词同步、Braille 点阵视觉模块、DLL 原生插件系统、成就与限时配色。

> 开源版本**不内置任何服务器地址**、账号或密钥。`Config/`、`target/` 与本地构建配置均已被 `.gitignore` 排除，不会提交到仓库。

## 功能

### 主菜单
- 启动时随机选择配色方案；优先恢复上次保存的配色，节日期间可能自动启用当天限定配色
- ASCII 横幅 + 荧光渐变、分类折叠菜单（方向键展开 / 收起），`Q` / `Esc` 退出
- 主菜单右侧迷你频谱与歌词同步显示
- 内置 8 套配色，也可跟随播放歌曲的专辑封面自动取色（过滤过暗颜色并提亮）
- 主菜单按 `C` 随时切换配色；无操作 60 秒自动进入闲置屏保轮播

### 自定义配色工坊
- 在配色选择器（按 `C`）里按 `N` 或选择「＋ 新建自定义配色」打开配色工坊
- 自定义名称与三个渐变色标（`↑↓` 选行，`←→` 调色，`Shift+←→` 大步，`Tab` 切换 R/G/B 通道，`Ctrl+S` 或选「保存并应用」保存）
- 保存后立即应用并写入 `Config/palettes.json`，同时记入 `Config/config.toml` 的 `palette` 项，下次启动自动恢复
- 自定义配色在列表里按 `E` 编辑、按 `D` 删除（最多保存 24 套）

### 内置模块（15 个）
| 分类 | 模块 | 说明 |
| --- | --- | --- |
| 视觉特效 | 3D 渲染器 | 终端 Braille 点阵实时光照渲染 |
| 视觉特效 | 曲速星环 | 音频驱动的曲速隧道 / 螺旋星云 / 声纹曼陀罗 |
| 视觉特效 | 赛博之眼 | 8 瓣点阵虹膜、机械瞳孔、扫描线与 HUD 遥测 |
| 视觉特效 | 3D 线框展台 | 旋转的多面体 / 超立方体 / 龙形线框，纯 3D 驱动 |
| 视觉特效 | 霓虹城市飞越 | 程序化 3D 线框都市、透视网格与霓虹飞行光轨 |
| 视觉特效 | 图片转终端艺术 | 本地图片转 Braille 点阵画，支持抖动、配色映射与扫描生成 |
| 视觉特效 | 音乐频谱 | WASAPI 回环采集 + FFT 实时频谱 |
| 视觉特效 | 数字雨 | Matrix 风格多配色字符雨，可调速度和密度 |
| 视觉特效 | 代码瀑布 | 代码瀑布 / 二进制流双模式，黑客工作台氛围 |
| 模拟互动 | Lenia 连续生命 / 粒子星云 | 连续元胞自动机与流向场粒子，支持鼠标涂抹 / 吸引 |
| 模拟互动 | 落沙沙盒 | 半方块像素的沙粒与流体模拟 |
| 实用工具 | 系统监视器 | CPU / 内存 / 磁盘 / 网络实时 Braille 曲线 |
| 实用工具 | 终端时钟 | 大字点阵时钟、日期与今日 / 本月 / 今年进度 |
| 实用工具 | 多模块分屏画廊 | 2×2 赛博驾驶舱 / 左右双屏，多模块同屏实时运行 |
| 实用工具 | 闲置屏保轮播 | 无操作自动轮播赛博之眼 / 曲速星环 / 3D 线框 / 数字雨，任意键返回 |

内置分类固定为：`视觉特效`、`模拟互动`、`实用工具`、`外观设置`、`在线服务`；插件条目可追加自己的分类。

### 弹窗与右下角小提示
- 主菜单按 `?` 打开「快捷键与帮助」居中弹窗，按 `Enter` / `Esc` / `Space` / `Q` 关闭
- 发现新版本、隐藏彩蛋解锁、插件配置错误、更新下载失败时弹出模态提示
- 配色切换、登录 / 退出、成就解锁、更新检查与下载完成时，右下角弹出自动消失的小提示（最多同时堆叠 3 条，底边进度条显示剩余时间）

### 成就与彩蛋
- 内置 7 个成就徽章与隐藏玩法；未解锁的徽章不会提前显示名称或解锁条件
- 进度保存在 `Config/achievements.json`，可在「外观设置 → 成就徽章」查看已解锁内容
- 隐藏内容请自行探索，这里不剧透

### 插件系统
- 插件只支持 DLL 原生插件：把 `.dll` 放到可执行文件同目录的 `Config/plugins/`；旧的 `.json` 插件文件已停用并被忽略
- 插件通过 `phosphor_plugin_manifest` 导出 UTF-8 JSON manifest，可自定义分类、菜单条目、主题覆盖、热键与动作
- 动作支持：内置模块、文本阅读、外部命令、打开链接、DLL 调用、DLL 自绘全屏模块、插件中心、成就徽章页面
- 支持模块依赖：`requires` / `depends_on` / `dependencies`（字符串或数组）
  - 插件级依赖缺失：跳过整个插件并报错
  - 条目级依赖缺失：只跳过该条目并报错
  - 支持依赖链、循环依赖检测、目标禁用报错，错误写入 `Config/plugins/errors.log`
- 首次启动会在 `Config/plugins/` 生成 `README.txt`（DLL 插件 ABI、manifest 字段与 Rust 模板），不再生成 JSON 示例插件

### GitHub 更新与插件分发
新版本检查、下载与插件分发全部走 GitHub 仓库 [`HGfds29/Phosphor`](https://github.com/HGfds29/Phosphor)，不再经过账号服务器：

- **检查更新**：主菜单「在线服务 → 检查更新（GitHub）」读取仓库 Latest Release，自动选择 Windows `.exe` 附件，发现新版本后按 `U` 下载到 `Config/updates/`
- **插件中心**：主菜单「在线服务 → 插件中心（GitHub）」读取仓库 `main` 分支的 [`plugin-repo/index.json`](plugin-repo/index.json)，支持浏览、从 GitHub 安装 / 更新 / 卸载 DLL 插件
- 安全限制：插件只允许从 GitHub 域名下载，文件名禁止路径穿越，仅接受 `.dll`，限制 20 MB，支持 `sha256` 校验
- **自动发布**：推送到 `main` 且更新了 `src/version.rs` 时，GitHub Actions 在 `windows-latest` 执行 `cargo build --release --locked`，自动创建 tag `v<APP_VERSION>` 的 Release 并上传 `Phosphor.exe`
- 版本号取自 `src/version.rs` 的 `APP_VERSION`；发布资产命名为 `Phosphor.exe`，更新器会自动选择
- 本仓库的 [`plugin-repo/`](plugin-repo/) 是官方插件仓库（当前 5 个插件全部为 DLL）；新增插件只需上传 `.dll` 并更新 `index.json`，完整 DLL 官方插件发布流程与 ABI 说明见 [`plugin-repo/PUBLISHING.md`](plugin-repo/PUBLISHING.md)

### 账号服务器（可选：账号登录、成就排行榜、崩溃上报）
开源仓库不包含服务器地址。账号与云端功能需要自行配置 Phosphor-Server：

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

优先级：环境变量 `PHOSPHOR_SERVER_URL` > `Config/server.json` > 未配置。登录界面只显示服务器是否已配置，不会展示真实地址。账号服务器负责登录 / 注册 / 登出、成就同步与排行榜、崩溃上报，不参与更新与插件分发。

- 每次启动都会请求 `/api/health` 检测服务器在线状态并给出右下角提示
- 未登录且未关闭提示时，启动后右下角显示登录提示：`Y` 进入登录界面、`N` 本次关闭、`P` 永久不再显示（记录在 `Config/login_prompt.json`）
- 主菜单「在线服务 → 成就排行榜」会先把本机成就同步到账号，再显示全球排行榜与自己的名次（需登录）
- 主菜单「在线服务 → 崩溃上报」会上传 `Config/crash.log`（需登录）；登录状态下发生 panic 也会自动上报
- 积分规则：徽章 × 1000 + 已体验模块 × 100 + min(累计运行次数, 9999)

### 在线服务菜单远程配置（服务器锁定）
「在线服务」分类的入口、文案、顺序与开关由 Phosphor Server 统一下发，本地和插件都不能随便修改：

- 服务端接口：`GET /api/online-menu`，返回 `{ ok, md5, config }`（公开只读）
- 客户端缓存：`Config/online_menu.json` + `Config/online_menu.md5`
- 每次启动先校验本地缓存 MD5；本地缓存损坏、被改动或与服务端 MD5 不一致时，自动从服务器重新拉取并覆盖缓存
- 服务端修改配置后，客户端下次启动或后台轮询（约 30 秒）时自动生效，无需重新打包客户端
- 插件不能向「在线服务」分类添加条目，也不能声明登录 / 排行榜 / 崩溃上报 / 插件中心 / 检查更新等在线动作
- 服务端管理命令（在 Phosphor-Server 目录执行）：`phosphor-server online-menu show`、`online-menu set <config.json>`、`online-menu reset`

## 版本号

版本号定义在 `src/version.rs` 的 `APP_VERSION`，共 5 段：`Major.Minor.Patch.Hotfix.Build`

- `Major`：主版本，大重写或不兼容改动
- `Minor`：次级大更新
- `Patch`：中型更新
- `Hotfix`：同一补丁分支内的迭代、小修复
- `Build`：内部构建计数器（四位补零，每次构建 / 发布递增）

## 构建与运行

环境要求：
- Rust（edition 2024，建议最新 stable 工具链）
- Windows 10/11（音频采集、SMTC 媒体信息与网易云进度读取依赖 Windows）
- 推荐使用 Windows Terminal（`wt.exe`），显示效果与字体渲染更好

```powershell
cargo build --release
.\target\release\Phosphor.exe
```

首次启动会在 exe 同目录创建 `Config/`（`config.toml`、`server.json`、`plugins/`），自定义配色保存在 `Config/palettes.json`。

## 操作
- 主菜单：方向键 / `W` `S` 移动，`Enter` 进入，`←` `→` / `Space` 折叠展开，`C` 打开配色选择器（`N` 新建自定义配色、`E` 编辑自定义配色、`D` 删除），`?` 打开帮助弹窗，`U` 下载已发现的新版本，`Q` / `Esc` 退出
- 模块内一般：`Q` / `Esc` 返回主菜单
- 3D 线框展台 / Lenia 等模块支持鼠标互动（Lenia：左键涂抹 / 右键擦除，粒子星云模式左键吸引 / 右键推开）；具体按键见各模块顶部提示

## 隐私与开源注意
- 不要提交 `Config/` 目录：其中的 `server.json` 与 `account.json` 可能包含服务器地址和登录令牌
- 仓库不包含任何真实服务器地址、账号、密码、令牌或云端部署信息
- `Config/`、`target/`、`debug.log`、本地 `.cargo/` 配置均已加入 `.gitignore`

## 许可证
MIT，详见 [LICENSE](LICENSE)。