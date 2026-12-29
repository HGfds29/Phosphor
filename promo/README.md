# Phosphor 宣传片（Python 程序化动画）

用纯 Python 程序化绘制的 Phosphor 1080p 概念宣传片，包含主菜单演示、模块展示、生态介绍与片尾，以及一段程序化合成的电子配乐。

## 成品

- `Phosphor_Promo.mp4` — 1920×1080 / 30 FPS / 约 35 秒 / H.264 + AAC 宣传片
- `Phosphor_Promo_Poster.png` — 片尾主视觉海报
- `stills/` — 从动画中导出的产品画面与海报静帧
  - `product_menu.png`
  - `product_warp_ring.png`
  - `product_cyber_eye.png`
  - `product_wireframe.png`
  - `product_system_monitor.png`

> 画面为 Python 程序化绘制的风格化产品演示，配色取自 Phosphor 内置「赛博青紫」等主题，并非真实运行截图。

## 依赖

```powershell
python -m pip install pillow imageio-ffmpeg numpy
```

`imageio-ffmpeg` 自带 ffmpeg 编码器二进制，无需单独安装 ffmpeg。

## 重新生成

```powershell
cd promo
python render_promo.py --preview     # 只渲染样张到 preview/
python render_promo.py --audio-only  # 只合成配乐 WAV
python render_promo.py --full        # 渲染完整 MP4（约 3–5 分钟）
```

## 结构

- `render_promo.py`：全部画面、动效、字幕、粒子/点阵/3D 线框/数字雨与配乐合成逻辑
- 视频节奏按 108 BPM、35.35 秒编排，场景切换点与音乐拍点对齐
- 场景顺序：标题揭示 → 全屏 TUI 主菜单 → 6 个特色模块 → 生态能力（插件 / 配色工坊 / 成就 / 在线服务）→ 片尾与 GitHub 地址
- 配乐由 NumPy 合成（底鼓 / 军鼓 / 踩镲 / 贝斯 / 琶音 / Pad / 过渡 Riser），无外部音频素材
