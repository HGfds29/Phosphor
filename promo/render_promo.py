#!/usr/bin/env python3
"""
Phosphor promotional film generator.
Pure Python (Pillow + NumPy) procedural animation, with synthesized soundtrack.

Usage:
    python render_promo.py --preview     # render sample stills for QA
    python render_promo.py --full        # render full 1080p30 MP4 with audio
    python render_promo.py --audio-only  # render soundtrack WAV only
"""
from __future__ import annotations

import argparse
import math
import os
import random
import subprocess
import sys
import time
import wave
from functools import lru_cache
from pathlib import Path
from typing import Iterable

import numpy as np
from PIL import Image, ImageChops, ImageDraw, ImageEnhance, ImageFilter, ImageFont

# ---------------------------------------------------------------------------
# Global film settings
# ---------------------------------------------------------------------------
W, H = 1920, 1080
FPS = 30
BPM = 108.0
BEAT = 60.0 / BPM
INTRO_T = 0.0
MENU_T = 8 * BEAT          # 4.444s
FEATURE_T = 18 * BEAT      # 10.000s
ECO_T = 42 * BEAT          # 23.333s
FINALE_T = 52 * BEAT       # 28.889s
FADE_T = 62 * BEAT         # 34.444s
DURATION = 35.35
FRAME_COUNT = int(math.ceil(DURATION * FPS))
FEATURE_LEN = 4 * BEAT     # 2.222s each

HERE = Path(__file__).resolve().parent
OUT_MP4 = HERE / "Phosphor_Promo.mp4"
OUT_WAV = HERE / "Phosphor_Promo_Audio.wav"
OUT_POSTER = HERE / "Phosphor_Promo_Poster.png"

# Palette (from Phosphor's "赛博青紫")
CYAN = (0, 235, 255)
VIOLET = (122, 92, 255)
PINK = (255, 62, 200)
LIME = (57, 255, 20)
ICE = (232, 248, 255)
DIM = (126, 148, 178)
DARK = (4, 7, 14)
TEAL = (0, 212, 255)
YELLOW = (255, 209, 102)
RED = (255, 78, 98)

FONTS_DIR = Path(r"C:\Windows\Fonts")
FONT_FILES = {
    "display": FONTS_DIR / "bahnschrift.ttf",
    "cn": FONTS_DIR / "msyhbd.ttc",
    "cn_regular": FONTS_DIR / "msyh.ttc",
    "mono": FONTS_DIR / "consolab.ttf",
    "mono_regular": FONTS_DIR / "cascadiacode.ttf",
}
VARIATIONS = {
    "display": "Bold SemiCondensed",
    "display_bold": "Bold",
    "display_semi": "SemiBold SemiCondensed",
    "display_light": "Light SemiCondensed",
}
ASCII_BANNER = [
    r" ______  __  __   ______   ______   ______  __  __   ______   ______    ",
    r"/\  == \/\ \_\ \ /\  __ \ /\  ___\ /\  == \/\ \_\ \ /\  __ \ /\  == \   ",
    r"\ \  _-/\ \  __ \\ \ \/\ \\ \___  \\ \  _-/\ \  __ \\ \ \/\ \\ \  __<   ",
    r" \ \_\   \ \_\ \_\\ \_____\\/\_____\\ \_\   \ \_\ \_\\ \_____\\ \_\ \_\ ",
    r"  \/_/    \/_/\/_/ \/_____/ \/_____/ \/_/    \/_/\/_/ \/_____/ \/_/ /_/ ",
]


# ---------------------------------------------------------------------------
# Math / color / easing helpers
# ---------------------------------------------------------------------------
def clamp(v: float, lo: float = 0.0, hi: float = 1.0) -> float:
    return max(lo, min(hi, v))


def lerp(a: float, b: float, t: float) -> float:
    return a + (b - a) * t


def lerp_color(a: tuple[int, int, int], b: tuple[int, int, int], t: float) -> tuple[int, int, int]:
    t = clamp(t)
    return (
        int(lerp(a[0], b[0], t)),
        int(lerp(a[1], b[1], t)),
        int(lerp(a[2], b[2], t)),
    )


def clamp_color(c: Iterable[float]) -> tuple[int, int, int]:
    return tuple(int(clamp(v, 0, 255)) for v in c)  # type: ignore[return-value]


def scale_color(c: tuple[int, int, int], k: float) -> tuple[int, int, int]:
    return clamp_color((c[0] * k, c[1] * k, c[2] * k))


def mix_color(c: tuple[int, int, int], target: tuple[int, int, int], t: float) -> tuple[int, int, int]:
    return lerp_color(c, target, t)


def ease_out_cubic(x: float) -> float:
    x = clamp(x)
    return 1 - (1 - x) ** 3


def ease_in_cubic(x: float) -> float:
    x = clamp(x)
    return x ** 3


def ease_in_out(x: float) -> float:
    x = clamp(x)
    return x * x * (3 - 2 * x)


def ease_out_back(x: float) -> float:
    x = clamp(x)
    c1 = 1.70158
    c3 = c1 + 1
    return 1 + c3 * (x - 1) ** 3 + c1 * (x - 1) ** 2


def smooth_pulse(t: float, speed: float = 1.0, phase: float = 0.0) -> float:
    return 0.5 + 0.5 * math.sin(t * speed * math.tau + phase)


def hash01(*args: float) -> float:
    v = math.sin(sum((i + 1) * 127.1 * a for i, a in enumerate(args))) * 43758.5453123
    return v - math.floor(v)


def gradient_color(stops: list[tuple[int, int, int]], t: float) -> tuple[int, int, int]:
    t = clamp(t) * (len(stops) - 1)
    i = int(t)
    if i >= len(stops) - 1:
        return stops[-1]
    return lerp_color(stops[i], stops[i + 1], t - i)


# ---------------------------------------------------------------------------
# Fonts and cached sprites
# ---------------------------------------------------------------------------
@lru_cache(maxsize=128)
def get_font(kind: str, size: int) -> ImageFont.FreeTypeFont:
    if kind.startswith("display"):
        path = FONT_FILES["display"]
    else:
        path = FONT_FILES[kind]
    f = ImageFont.truetype(str(path), size)
    var = VARIATIONS.get(kind)
    if var:
        try:
            f.set_variation_by_name(var)
        except Exception:
            pass
    return f


def text_size(text: str, font: ImageFont.FreeTypeFont, tracking: float = 0) -> tuple[int, int]:
    if not text:
        return 0, 0
    widths = [font.getlength(ch) for ch in text]
    w = sum(widths) + tracking * max(0, len(text) - 1)
    asc, desc = font.getmetrics()
    return int(math.ceil(w)), asc + desc


_draw_text_tracking = None


def draw_tracked(
    draw: ImageDraw.ImageDraw,
    xy: tuple[float, float],
    text: str,
    font: ImageFont.FreeTypeFont,
    fill,
    tracking: float = 0,
    anchor: str = "l",
) -> float:
    """Draw text with tracking; returns total advance width."""
    x, y = xy
    if tracking == 0:
        draw.text((x, y), text, font=font, fill=fill, anchor=anchor)
        return font.getlength(text)
    widths = [font.getlength(ch) for ch in text]
    total = sum(widths) + tracking * max(0, len(text) - 1)
    if anchor.startswith("m"):
        x -= total / 2
    elif anchor.startswith("r"):
        x -= total
    for ch, cw in zip(text, widths):
        draw.text((x, y), ch, font=font, fill=fill)
        x += cw + tracking
    return total


@lru_cache(maxsize=128)
def text_mask(text: str, kind: str, size: int, tracking: int = 0) -> Image.Image:
    font = get_font(kind, size)
    if tracking == 0:
        bbox = font.getbbox(text)
        w = max(1, int(math.ceil(font.getlength(text))) + 4)
        asc, desc = font.getmetrics()
        h = asc + desc + 4
        mask = Image.new("L", (w, h), 0)
        d = ImageDraw.Draw(mask)
        d.text((2, 2), text, font=font, fill=255)
        b = mask.getbbox()
        return mask.crop(b) if b else mask
    widths = [font.getlength(ch) for ch in text]
    total = int(math.ceil(sum(widths) + tracking * max(0, len(text) - 1))) + 8
    asc, desc = font.getmetrics()
    mask = Image.new("L", (max(1, total), asc + desc + 8), 0)
    d = ImageDraw.Draw(mask)
    x = 4.0
    for ch, cw in zip(text, widths):
        d.text((x, 4), ch, font=font, fill=255)
        x += cw + tracking
    b = mask.getbbox()
    return mask.crop(b) if b else mask


@lru_cache(maxsize=64)
def gradient_rgb(w: int, h: int, stops: tuple[tuple[int, int, int], ...], direction: str = "h") -> Image.Image:
    w, h = max(1, w), max(1, h)
    n = w if direction == "h" else h
    u = np.linspace(0, 1, n)
    stops_arr = np.array(stops, dtype=np.float32)
    pos = np.linspace(0, 1, len(stops))
    arr = np.zeros((n, 3), dtype=np.float32)
    for c in range(3):
        arr[:, c] = np.interp(u, pos, stops_arr[:, c]) ** 2.2
    arr = np.clip(arr ** (1 / 2.2), 0, 255).astype(np.uint8)
    if direction == "h":
        line = np.repeat(arr[None, :, :], h, axis=0)
    else:
        line = np.repeat(arr[:, None, :], w, axis=1)
    return Image.fromarray(line, "RGB")


@lru_cache(maxsize=64)
def make_sprite(
    text: str,
    kind: str,
    size: int,
    stops: tuple[tuple[int, int, int], ...],
    tracking: int = 0,
    glow_radius: int = 18,
    glow_gain: float = 1.25,
    direction: str = "h",
) -> dict:
    mask = text_mask(text, kind, size, tracking)
    mw, mh = mask.size
    grad = gradient_rgb(mw, mh, stops, direction)
    pad = glow_radius * 3
    cw, ch = mw + pad * 2, mh + pad * 2
    main = Image.new("RGBA", (cw, ch), (0, 0, 0, 0))
    main.paste(grad, (pad, pad))
    main.putalpha(ImageChops.offset(mask, pad, pad)) if False else None
    alpha_layer = Image.new("L", (cw, ch), 0)
    alpha_layer.paste(mask, (pad, pad))
    main.putalpha(alpha_layer)
    glow_rgb = Image.new("RGB", (cw, ch), (0, 0, 0))
    glow_rgb.paste(grad, (pad, pad), mask)
    glow = glow_rgb.filter(ImageFilter.GaussianBlur(glow_radius))
    if glow_gain != 1.0:
        glow = ImageEnhance.Brightness(glow).enhance(glow_gain)
    return {"main": main, "glow": glow, "w": mw, "h": mh, "pad": pad, "cw": cw, "ch": ch}


def paste_sprite(
    base: Image.Image,
    sp: dict,
    x: float,
    y: float,
    alpha: float = 1.0,
    center: bool = False,
    glow_alpha: float = 1.0,
) -> None:
    if alpha <= 0.01:
        return
    pad = sp["pad"]
    if center:
        x -= sp["w"] / 2
        y -= sp["h"] / 2
    px, py = int(round(x - pad)), int(round(y - pad))
    cw, ch = sp["cw"], sp["ch"]
    # clip to frame
    bx0, by0 = max(0, px), max(0, py)
    bx1, by1 = min(W, px + cw), min(H, py + ch)
    if bx0 >= bx1 or by0 >= by1:
        return
    src_box = (bx0 - px, by0 - py, bx1 - px, by1 - py)
    reg = base.crop((bx0, by0, bx1, by1))
    glow = sp["glow"].crop(src_box)
    if glow_alpha * alpha < 0.999:
        glow = ImageEnhance.Brightness(glow).enhance(glow_alpha * alpha)
    reg = ImageChops.screen(reg, glow)
    main = sp["main"].crop(src_box)
    if alpha < 0.999:
        a = main.getchannel("A").point(lambda v: int(v * alpha))
        main.putalpha(a)
    reg.paste(main, (0, 0), main)
    base.paste(reg, (bx0, by0))


def lowres_glow(base: Image.Image, paint_fn, blur: float = 5.0, scale: int = 4, gain: float = 1.0):
    """Paint glow shapes on a 1/scale canvas, blur, upscale and screen onto base."""
    gw, gh = W // scale, H // scale
    gl = Image.new("RGB", (gw, gh), (0, 0, 0))
    gd = ImageDraw.Draw(gl)
    paint_fn(gd, 1.0 / scale)
    gl = gl.filter(ImageFilter.GaussianBlur(blur))
    if gain != 1.0:
        gl = ImageEnhance.Brightness(gl).enhance(gain)
    gl = gl.resize((W, H), Image.BILINEAR)
    return ImageChops.screen(base, gl)


def panel_glow(panel: Image.Image, paint_fn, blur: float = 5.0, scale: int = 4, gain: float = 1.0):
    pw, ph = panel.size
    gl = Image.new("RGB", (pw // scale, ph // scale), (0, 0, 0))
    gd = ImageDraw.Draw(gl)
    paint_fn(gd, 1.0 / scale)
    gl = gl.filter(ImageFilter.GaussianBlur(blur))
    if gain != 1.0:
        gl = ImageEnhance.Brightness(gl).enhance(gain)
    gl = gl.resize((pw, ph), Image.BILINEAR)
    return ImageChops.screen(panel, gl)


# ---------------------------------------------------------------------------
# Background and global overlay
# ---------------------------------------------------------------------------
@lru_cache(maxsize=1)
def bg_base() -> Image.Image:
    arr = np.zeros((H, W, 3), dtype=np.float32)
    top = np.array([3, 5, 12], dtype=np.float32)
    bot = np.array([7, 12, 25], dtype=np.float32)
    t = np.linspace(0, 1, H)[:, None, None]
    arr[:] = top * (1 - t) + bot * t
    # soft cyan/violet nebula spots
    yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)
    for cx, cy, r, col, strength in [
        (W * 0.18, H * 0.22, 480, (0, 80, 120), 0.55),
        (W * 0.85, H * 0.32, 520, (80, 30, 130), 0.50),
        (W * 0.55, H * 0.95, 600, (0, 50, 60), 0.32),
    ]:
        d = ((xx - cx) ** 2 + (yy - cy) ** 2) / (r * r)
        g = np.exp(-d * 2.2) * strength
        arr += g[:, :, None] * np.array(col, dtype=np.float32)
    arr = np.clip(arr, 0, 255).astype(np.uint8)
    return Image.fromarray(arr, "RGB")


@lru_cache(maxsize=1)
def overlay_scanlines() -> Image.Image:
    ov = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    d = ImageDraw.Draw(ov)
    for y in range(0, H, 3):
        d.line([(0, y), (W, y)], fill=(0, 0, 0, 24))
    # vignette
    yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)
    nx = (xx - W / 2) / (W / 2)
    ny = (yy - H / 2) / (H / 2)
    d2 = (nx * nx + ny * ny) ** 1.5
    alpha = np.clip((d2 - 0.35) * 90, 0, 120).astype(np.uint8)
    vig = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    vig.putalpha(Image.fromarray(alpha, "L"))
    ov = Image.alpha_composite(ov, vig)
    return ov


@lru_cache(maxsize=1)
def overlay_frame() -> Image.Image:
    ov = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    d = ImageDraw.Draw(ov)
    c = (120, 225, 255, 40)
    m, l = 34, 26
    # corner brackets
    for x, y, sx, sy in [(m, m, 1, 1), (W - m, m, -1, 1), (m, H - m, 1, -1), (W - m, H - m, -1, -1)]:
        d.line([(x, y), (x + sx * l, y)], fill=c, width=2)
        d.line([(x, y), (x, y + sy * l)], fill=c, width=2)
    return ov


DUST = [
    (
        random.Random(77 + i).uniform(0, W),
        random.Random(771 + i).uniform(0, H),
        random.Random(177 + i).uniform(0.8, 2.8),
        random.Random(277 + i).uniform(0.15, 0.55),
        random.Random(377 + i).uniform(0, math.tau),
    )
    for i in range(80)
]


def make_background(t: float, accent: tuple[int, int, int] = CYAN, horizon: float = 780.0) -> Image.Image:
    img = bg_base().copy()
    d = ImageDraw.Draw(img)
    cx = W / 2
    # perspective floor grid
    grid_col = mix_color((10, 20, 36), accent, 0.14)
    grid_col2 = mix_color((16, 30, 52), accent, 0.22)
    for k in range(-16, 17):
        bx = cx + k * 190
        d.line([(cx + k * 18, horizon), (bx, H + 40)], fill=grid_col, width=1)
    shift = (t * 0.06) % 1.0
    for j in range(16):
        z = (j / 16.0 + shift) % 1.0
        y = horizon + (H - horizon + 60) * (z ** 2.3)
        d.line([(0, y), (W, y)], fill=grid_col2 if j % 3 == 0 else grid_col, width=1)
    # horizon glow line
    d.line([(0, horizon), (W, horizon)], fill=mix_color((10, 20, 36), accent, 0.25), width=1)
    # drifting dust particles
    for x0, y0, r, spd, ph in DUST:
        x = (x0 + math.sin(t * spd + ph) * 45 + t * 8 * spd) % W
        y = (y0 - t * 14 * spd) % H
        bright = 0.35 + 0.35 * math.sin(t * 1.2 + ph)
        col = mix_color((70, 100, 130), accent, 0.25 * bright)
        rr = r * (0.8 + 0.2 * bright)
        d.ellipse((x - rr, y - rr, x + rr, y + rr), fill=scale_color(col, 0.9))
    return img


def finish_frame(frame: Image.Image, t: float, do_grid: bool = True) -> Image.Image:
    # global frame corners
    frame_rgba = frame.convert("RGBA")
    frame_rgba = Image.alpha_composite(frame_rgba, overlay_scanlines())
    if do_grid:
        frame_rgba = Image.alpha_composite(frame_rgba, overlay_frame())
    # global fade in / out
    fade = 0.0
    if t < 0.5:
        fade = 1 - ease_out_cubic(t / 0.5)
    if t > DURATION - 1.0:
        fade = ease_in_cubic((t - (DURATION - 1.0)) / 0.95)
    if fade > 0.002:
        black = Image.new("RGBA", (W, H), (0, 0, 0, int(255 * clamp(fade))))
        frame_rgba = Image.alpha_composite(frame_rgba, black)
    return frame_rgba.convert("RGB")


# ---------------------------------------------------------------------------
# Scene 1 — cold open / title reveal
# ---------------------------------------------------------------------------
_INTRO_PARTICLES = [
    (
        random.Random(1000 + i).uniform(0, math.tau),
        random.Random(2000 + i).uniform(180, 720),
        random.Random(3000 + i).uniform(0.4, 1.3),
        random.Random(4000 + i).uniform(2.0, 4.5),
    )
    for i in range(110)
]


def draw_intro(t: float) -> Image.Image:
    dur = MENU_T
    local = t - INTRO_T
    accent = CYAN
    frame = make_background(t, accent)

    # central radial halo ring (lowres glow)
    cx, cy = W / 2, 448

    def glow_paint(gd: ImageDraw.ImageDraw, s: float):
        p = smooth_pulse(t, 1.4) * 0.4 + 0.6
        for r, col, w in [(360, (0, 70, 110), 14), (300, (40, 25, 90), 10)]:
            gd.ellipse(((cx - r) * s, (cy - r * 0.58) * s, (cx + r) * s, (cy + r * 0.58) * s), outline=col, width=max(1, int(w * p * s)))

    main_glow = Image.new("RGB", (W // 4, H // 4), (0, 0, 0))
    gd = ImageDraw.Draw(main_glow)
    glow_paint(gd, 0.25)
    frame = ImageChops.screen(frame, main_glow.filter(ImageFilter.GaussianBlur(5)).resize((W, H), Image.BILINEAR))

    d = ImageDraw.Draw(frame)

    # rotating orbital arcs around the title
    for k in range(3):
        rr = 410 + k * 46
        a0 = math.degrees(t * (0.5 + k * 0.2) + k * 1.7)
        bbox = (cx - rr, cy - rr * 0.52, cx + rr, cy + rr * 0.52)
        col = mix_color((20, 45, 65), CYAN if k % 2 == 0 else VIOLET, 0.38)
        d.arc(bbox, a0, a0 + 54 + k * 22, fill=col, width=2)

    # terminal prompt line, then it dissolves into the wordmark
    prompt = "> phosphor --init"
    prompt_alpha = 1.0 - clamp((local - 0.55) / 0.35)
    if prompt_alpha > 0.01:
        shown = prompt[: int(clamp(local / 0.55) * len(prompt)) + 1]
        mono = get_font("mono", 34)
        x = cx - 250
        col = clamp_color(lerp_color((8, 12, 24), LIME, prompt_alpha))
        draw_tracked(d, (x, 330), shown, mono, col, tracking=1)
        if int(local * 5) % 2 == 0:
            tw = mono.getlength(shown)
            d.rectangle((x + tw + 4, 334, x + tw + 18, 376), fill=LIME)

    # title reveal
    title_in = clamp((local - 0.85) / 0.8)
    if title_in > 0:
        a = ease_out_cubic(title_in)
        sp = make_sprite(
            "PHOSPHOR",
            "display",
            236,
            ((0, 235, 255), (122, 92, 255), (255, 62, 200)),
            tracking=16,
            glow_radius=24,
            glow_gain=1.35,
        )
        ty = cy - sp["h"] / 2 - 16 + (1 - a) * 26
        # glitch strips during initial reveal
        if local < 1.8:
            glitch_amp = (1 - clamp((local - 1.25) / 0.55)) * 26
            base_y = ty
            # main sprite plus shifted strips
            paste_sprite(frame, sp, cx - sp["w"] / 2, base_y, alpha=a)
            if glitch_amp > 1:
                for j in range(5):
                    yy = base_y + (sp["h"] * (0.15 + 0.16 * j)) % sp["h"]
                    hh = 10 + j * 4
                    shift = math.sin(local * 95 + j * 2.3) * glitch_amp
                    strip = sp["main"].crop((0, int(sp["pad"] + (yy - base_y)), sp["cw"], int(sp["pad"] + (yy - base_y) + hh)))
                    frame.paste(strip, (int(cx - sp["w"] / 2 + shift - sp["pad"]), int(yy)), strip)
        else:
            paste_sprite(frame, sp, cx - sp["w"] / 2, ty, alpha=1.0)

    # horizontal flare line
    line_p = clamp((local - 1.15) / 0.8)
    if line_p > 0:
        lw = ease_out_cubic(line_p) * 760
        ly = cy + 164
        d.line([(cx - lw, ly), (cx + lw, ly)], fill=CYAN, width=2)
        d.line([(cx - lw * 0.55, ly + 6), (cx + lw * 0.55, ly + 6)], fill=scale_color(VIOLET, 0.9), width=1)
        mid = 90
        d.rectangle((cx - mid, ly - 2, cx + mid, ly + 2), fill=ICE)

    # Chinese subtitle + English kicker
    sub_p = clamp((local - 1.55) / 0.7)
    if sub_p > 0:
        a = ease_out_cubic(sub_p)
        y_off = (1 - a) * 18
        sp_cn = make_sprite("赛博风 Rust 终端整合包", "cn", 46, (ICE, (185, 235, 255)), tracking=8, glow_radius=12, glow_gain=0.7)
        paste_sprite(frame, sp_cn, cx - sp_cn["w"] / 2, cy + 206 + y_off, alpha=a, glow_alpha=0.9)
        sp_en = make_sprite("TERMINAL  REIMAGINED", "display_semi", 24, ((0, 220, 255), (122, 92, 255)), tracking=12, glow_radius=8, glow_gain=0.6)
        paste_sprite(frame, sp_en, cx - sp_en["w"] / 2, cy + 286 + y_off, alpha=a * 0.95)

    # bottom hint line, like a terminal status bar
    hint_a = clamp((local - 2.2) / 0.6)
    if hint_a > 0:
        mono = get_font("mono_regular", 18)
        txt = "FULLSCREEN TUI  ·  AUDIO REACTIVE  ·  BRAILLE ENGINE  ·  PLUGINS  ·  OPEN SOURCE"
        draw_tracked(d, (cx, 1000), txt, mono, scale_color(DIM, 0.85 * hint_a), tracking=2, anchor="m")

    # burst particles at title reveal
    burst = clamp((local - 0.8) / 1.7)
    if 0 < burst < 1:
        for ang, rad, sz, spd in _INTRO_PARTICLES:
            r = rad * ease_out_cubic(burst) * spd * 0.6
            px = cx + math.cos(ang) * r * 1.5
            py = cy + math.sin(ang) * r * 0.65
            col = gradient_color([CYAN, VIOLET, PINK], hash01(ang, 2.0))
            a = (1 - burst) * 0.9
            rr = sz * (0.7 + 0.5 * (1 - burst))
            c = scale_color(col, a)
            d.ellipse((px - rr, py - rr, px + rr, py + rr), fill=c)
    return frame


# ---------------------------------------------------------------------------
# Scene 2 — product shot: fullscreen TUI menu
# ---------------------------------------------------------------------------
MENU_ITEMS = [
    ("▾", "视觉特效", True),
    ("›", "3D 渲染器", False),
    ("›", "曲速星环", False),
    ("›", "赛博之眼", False),
    ("›", "3D 线框展台", False),
    ("›", "霓虹城市飞越", False),
    ("›", "图片转终端艺术", False),
    ("›", "音乐频谱", False),
    ("›", "数字雨", False),
    ("›", "代码瀑布", False),
    ("▾", "模拟互动", True),
    ("›", "Lenia 连续生命 / 粒子星云", False),
    ("›", "落沙沙盒", False),
    ("▾", "实用工具", True),
    ("›", "系统监视器", False),
    ("›", "终端时钟", False),
    ("›", "多模块分屏画廊", False),
    ("›", "闲置屏保轮播", False),
    ("▾", "外观设置", True),
    ("›", "配色方案", False),
    ("›", "成就徽章", False),
    ("▸", "在线服务", True),
]

MENU_PALETTES = [
    ("赛博青紫", (CYAN, VIOLET, PINK)),
    ("荧光绿", ((14, 107, 92), (57, 255, 20), (232, 255, 240))),
    ("熔岩", ((90, 15, 15), (255, 77, 0), (255, 209, 102))),
    ("极光", ((11, 72, 107), (44, 239, 166), (138, 124, 255))),
    ("赛博青紫", (CYAN, VIOLET, PINK)),
]


def menu_palette_at(local: float):
    seg = 1.15
    idx = int(local / seg) % (len(MENU_PALETTES) - 1)
    u = (local % seg) / seg
    a = MENU_PALETTES[idx]
    b = MENU_PALETTES[idx + 1]
    k = ease_in_out(clamp((u - 0.78) / 0.22))
    cols = [lerp_color(a[1][i], b[1][i], k) for i in range(3)]
    name = b[0] if k > 0.35 else a[0]
    return name, cols


def draw_menu_scene(t: float) -> Image.Image:
    local = t - MENU_T
    name, cols = menu_palette_at(local)
    accent = cols[2]
    frame = make_background(t, accent, horizon=850)
    d = ImageDraw.Draw(frame)

    # headline
    hd_in = ease_out_cubic(clamp(local / 0.45))
    y_off = (1 - hd_in) * 24
    draw_tracked(d, (138, 94 + y_off), "01 / FULLSCREEN TUI", get_font("mono", 20), cols[1], tracking=4)
    hd = make_sprite("开场，即主场。", "cn", 72, (ICE, (200, 240, 255)), tracking=4, glow_radius=14, glow_gain=0.6)
    paste_sprite(frame, hd, 136, 126 + y_off, alpha=hd_in)
    # right pills
    pill_font = get_font("cn", 22)
    pills = ["15 个内置模块", "8 套内置配色", "JSON / DLL 插件"]
    px = W - 140
    for idx, label in enumerate(reversed(pills)):
        tw = text_size(label, pill_font)[0]
        pw = tw + 46
        px -= pw
        py = 134
        pill_a = clamp((local - 0.15 - idx * 0.1) / 0.35)
        if pill_a > 0:
            c = mix_color((16, 24, 42), cols[1], 0.25)
            d.rounded_rectangle((px, py, px + pw, py + 42), radius=21, fill=scale_color(c, pill_a), outline=scale_color(cols[0], 0.6 * pill_a), width=1)
            d.text((px + pw / 2, py + 21), label, font=pill_font, fill=scale_color(ICE, 0.92 * pill_a), anchor="mm")
        px -= 14

    # terminal window geometry
    win_in = ease_out_cubic(clamp((local - 0.12) / 0.55))
    wx = 128
    wy = 224 + (1 - win_in) * 60
    ww, wh = W - 256, 784
    # window glow
    gl = Image.new("RGB", (W // 4, H // 4), (0, 0, 0))
    gd = ImageDraw.Draw(gl)
    gd.rounded_rectangle((wx / 4, wy / 4, (wx + ww) / 4, (wy + wh) / 4), radius=8, outline=scale_color(cols[1], 0.6), width=3)
    gl = gl.filter(ImageFilter.GaussianBlur(5)).resize((W, H), Image.BILINEAR)
    frame = ImageChops.screen(frame, gl)
    d = ImageDraw.Draw(frame)

    # window body + title bar
    d.rounded_rectangle((wx, wy, wx + ww, wy + wh), radius=18, fill=(5, 8, 16), outline=cols[1], width=1)
    d.rounded_rectangle((wx + 1, wy + 1, wx + ww - 1, wy + 56), radius=17, fill=(11, 16, 30))
    d.rectangle((wx + 1, wy + 40, wx + ww - 1, wy + 56), fill=(11, 16, 30))
    d.line([(wx, wy + 56), (wx + ww, wy + 56)], fill=scale_color(cols[0], 0.35), width=1)
    for i, cc in enumerate([(255, 95, 86), (255, 189, 46), (39, 201, 63)]):
        d.ellipse((wx + 24 + i * 26, wy + 21, wx + 38 + i * 26, wy + 35), fill=scale_color(cc, 0.9 * win_in))
    draw_tracked(d, (wx + ww / 2, wy + 28), "Phosphor.exe — Windows Terminal", get_font("mono_regular", 19), (160, 176, 200), tracking=1, anchor="m")

    # window content
    cx0 = wx + 42
    cy0 = wy + 82
    # ASCII banner rendered char by char with cycling gradient
    banner_font = get_font("mono", 16)
    for li, line in enumerate(ASCII_BANNER):
        x = cx0
        y = cy0 + li * 20
        for ci, ch in enumerate(line):
            if ch != " ":
                gc = gradient_color(cols, (ci / max(1, len(line))) * 0.82 + li * 0.025 + local * 0.035)
                d.text((x, y), ch, font=banner_font, fill=gc)
            x += banner_font.getlength(ch)

    # status line under banner
    status_font = get_font("mono_regular", 17)
    sy = cy0 + 104
    d.text((cx0, sy), "● SYSTEM ONLINE", font=status_font, fill=cols[2])
    d.text((cx0 + 190, sy), "  //  15 MODULES LOADED  //  ALL SYSTEMS NOMINAL", font=status_font, fill=(85, 105, 130))
    d.line([(cx0, sy + 27), (wx + 760, sy + 27)], fill=scale_color(cols[1], 0.25), width=1)

    # left menu list
    list_top = sy + 36
    row_h = 23
    menu_font = get_font("cn", 19)
    menu_font_cat = get_font("cn", 20)
    # selection moves through the visual category items
    targets = [1, 2, 3, 3, 4, 5]
    step = 0.62
    si = int(clamp(local / step, 0, len(targets) - 1))
    if si < len(targets) - 1:
        frac = ease_in_out(clamp((local - si * step) / 0.22))
        sel_row = lerp(targets[si], targets[si + 1], frac)
    else:
        sel_row = float(targets[-1])
    for row, (arrow, label, is_cat) in enumerate(MENU_ITEMS):
        ry = list_top + row * row_h
        row_alpha = win_in
        # highlight
        if abs(sel_row - row) < 0.75 and not is_cat:
            hl = 1 - abs(sel_row - row) / 0.75
            hc = mix_color((14, 20, 36), cols[1], 0.22 * hl)
            d.rounded_rectangle((cx0 - 10, ry - 2, cx0 + 636, ry + row_h - 2), radius=6, fill=scale_color(hc, row_alpha), outline=scale_color(cols[0], 0.45 * hl), width=1)
            d.rectangle((cx0 - 10, ry + 4, cx0 - 6, ry + row_h - 8), fill=scale_color(cols[2], hl))
        if is_cat:
            col = cols[2] if arrow == "▾" else (120, 140, 165)
            if arrow == "▾":
                d.line([(cx0 + 5, ry + 9), (cx0 + 13, ry + 17), (cx0 + 21, ry + 9)], fill=scale_color(col, 0.95), width=3)
            else:
                d.line([(cx0 + 8, ry + 5), (cx0 + 16, ry + 13), (cx0 + 8, ry + 21)], fill=scale_color(col, 0.8), width=3)
            d.text((cx0 + 32, ry), label, font=menu_font_cat, fill=scale_color(ICE, 0.9 if arrow == "▾" else 0.55))
        else:
            d.ellipse((cx0 + 30, ry + 8, cx0 + 35, ry + 13), fill=(90, 112, 140))
            d.text((cx0 + 46, ry), label, font=menu_font, fill=(170, 186, 210))
            if abs(sel_row - row) < 0.75 and row == int(round(sel_row)):
                d.polygon([(cx0 + 8, ry + 4), (cx0 + 8, ry + 17), (cx0 + 20, ry + 10)], fill=cols[2])

    # layout separator
    sep_x = wx + 760
    d.line([(sep_x, cy0), (sep_x, wy + wh - 42)], fill=scale_color(cols[0], 0.18), width=1)

    # right panel: now playing + lyrics + spectrum
    rx = sep_x + 36
    ry0 = cy0 + 4
    d.text((rx, ry0), "NOW PLAYING", font=get_font("mono", 18), fill=cols[0])
    # album tile
    art = (rx, ry0 + 34, rx + 138, ry0 + 172)
    d.rounded_rectangle(art, radius=14, fill=(10, 15, 28), outline=scale_color(cols[1], 0.6), width=1)
    for k in range(4):
        rr = 26 + k * 16 + math.sin(local * 2.2 + k) * 4
        gcol = gradient_color(cols, k / 4 + local * 0.05)
        d.ellipse((rx + 69 - rr, ry0 + 103 - rr, rx + 69 + rr, ry0 + 103 + rr), outline=scale_color(gcol, 0.7), width=2)
    d.ellipse((rx + 60, ry0 + 94, rx + 78, ry0 + 112), fill=cols[2])
    d.text((rx + 158, ry0 + 42), "PHOSPHOR // DEMO TRACK", font=get_font("mono", 20), fill=ICE)
    d.text((rx + 158, ry0 + 76), "NEON HORIZON", font=get_font("cn", 28), fill=gradient_color(cols, 0.35 + 0.1 * math.sin(local)))
    d.text((rx + 158, ry0 + 120), "LIVE AUDIO REACTIVE VISUAL", font=get_font("mono_regular", 17), fill=(100, 122, 150))
    # progress bar
    pb_w = 460
    pb_x, pb_y = rx + 158, ry0 + 156
    d.rounded_rectangle((pb_x, pb_y, pb_x + pb_w, pb_y + 5), radius=2, fill=(24, 34, 52))
    prog = 0.22 + 0.012 * (local * 30 % 60)
    prog = min(0.96, prog)
    d.rounded_rectangle((pb_x, pb_y, pb_x + pb_w * prog, pb_y + 5), radius=2, fill=gradient_color(cols, 0.5))
    d.ellipse((pb_x + pb_w * prog - 4, pb_y - 3, pb_x + pb_w * prog + 6, pb_y + 8), fill=ICE)

    # lyrics
    lyrics = [
        ("闪烁的霓虹 照亮终端", False),
        ("让每一帧 都有回声", True),
        ("穿梭在数据星环之间", False),
        ("Phosphor — 点亮此刻", False),
    ]
    ly = ry0 + 236
    active_idx = int(local / 0.9) % len(lyrics)
    for i, (line, _) in enumerate(lyrics):
        active = i == active_idx
        fnt = get_font("cn", 27) if active else get_font("cn_regular", 24)
        if active:
            sp_line = make_sprite(line, "cn", 27, tuple(cols), tracking=1, glow_radius=8, glow_gain=0.55)
            paste_sprite(frame, sp_line, rx, ly + (i * 42 if i > active_idx else i * 42))
        else:
            col = (165, 182, 205) if i < active_idx else (95, 112, 136)
            d.text((rx, ly + i * 42), line, font=fnt, fill=col)
        if active:
            d.rectangle((rx - 16, ly + i * 42 + 12, rx - 10, ly + i * 42 + 26), fill=cols[2])

    # spectrum bars
    spec_y = wy + wh - 56
    spec_x = rx
    bars = 44
    bar_w = 9
    gap = 4
    for i in range(bars):
        u = i / bars
        hgt = 12 + (math.sin(local * 7.5 + i * 0.65) * 0.5 + 0.5) * 46 * (0.45 + 0.55 * math.sin(math.pi * u) ** 1.4)
        hgt += 10 * abs(math.sin(local * 13 + i * 1.7))
        col = gradient_color(cols, u * 0.9 + local * 0.08)
        bx = spec_x + i * (bar_w + gap)
        d.rounded_rectangle((bx, spec_y - hgt, bx + bar_w, spec_y), radius=2, fill=scale_color(col, 0.88))
        d.rectangle((bx, spec_y - hgt, bx + bar_w, spec_y - hgt + 3), fill=ICE)

    # bottom palette chips inside window
    footer_y = wy + wh - 30
    d.line([(wx + 24, footer_y - 12), (wx + ww - 24, footer_y - 12)], fill=scale_color(cols[0], 0.15), width=1)
    d.text((wx + 46, footer_y - 2), "↑↓ 选择   ←→ 展开   C 配色   ? 帮助   Q 退出", font=get_font("cn_regular", 18), fill=(112, 130, 154))
    # palette swatch pill right
    sw_text = f"配色 · {name}"
    sw_font = get_font("cn", 18)
    sw_w = text_size(sw_text, sw_font)[0] + 68
    sw_x = wx + ww - 42 - sw_w
    d.rounded_rectangle((sw_x, footer_y - 10, sw_x + sw_w, footer_y + 16), radius=13, fill=(13, 20, 35), outline=scale_color(cols[0], 0.4))
    for i, c in enumerate(cols):
        d.ellipse((sw_x + 12 + i * 15, footer_y - 3, sw_x + 24 + i * 15, footer_y + 9), fill=c)
    d.text((sw_x + 58, footer_y + 3), sw_text, font=sw_font, fill=ICE, anchor="lm")

    # toast popup bottom-right inside window when palette changes
    change_window = 1.15
    since_change = local % change_window
    toast_a = 1 - clamp((since_change - 0.75) / 0.4)
    if toast_a > 0.02 and local > 0.8:
        tw, th = 252, 44
        tx, ty = wx + ww - tw - 70, wy + wh - th - 92
        ty += int((1 - ease_out_cubic(clamp(since_change / 0.2))) * 18)
        d.rounded_rectangle((tx, ty, tx + tw, ty + th), radius=10, fill=(8, 13, 24), outline=scale_color(cols[0], 0.7 * toast_a), width=1)
        d.rectangle((tx + 1, ty + 34, tx + 1 + (tw - 2) * (1 - since_change / change_window), ty + 37), fill=scale_color(cols[2], toast_a))
        d.text((tx + 18, ty + 20), "✦", font=get_font("cn", 18), fill=scale_color(cols[2], toast_a))
        d.text((tx + 44, ty + 20), f"配色已切换 · {name}", font=get_font("cn", 19), fill=scale_color(ICE, toast_a), anchor="lm")

    # callout labels around window
    tag_font = get_font("mono", 17)
    tags = [
        ("AUDIO REACTIVE LYRICS", (wx + ww - 370, wy - 40), cols[1], 0.35),
        ("15 BUILT-IN MODULES", (wx - 4, wy + wh + 14), cols[1], 0.7),
        ("8 PALETTES + CUSTOM STUDIO", (wx + 540, wy + wh + 14), cols[2], 0.95),
    ]
    for text, (tx, ty), col, delay in tags:
        ta = clamp((local - delay) / 0.4)
        if ta > 0:
            draw_tracked(d, (tx, ty + (1 - ta) * 8), text, tag_font, scale_color(col, 0.85 * ta), tracking=2)
            d.line([(tx, ty - 4), (tx + 180, ty - 4)], fill=scale_color(col, 0.3 * ta), width=1)
    return frame


# ---------------------------------------------------------------------------
# Feature visual generators (draw in local panel coordinates)
# ---------------------------------------------------------------------------
def _panel_gradient(w: int, h: int, top=(5, 9, 18), bottom=(9, 15, 30)) -> Image.Image:
    arr = np.zeros((h, w, 3), dtype=np.float32)
    t = np.linspace(0, 1, h)[:, None, None]
    arr[:] = np.array(top, dtype=np.float32) * (1 - t) + np.array(bottom, dtype=np.float32) * t
    return Image.fromarray(np.clip(arr, 0, 255).astype(np.uint8), "RGB")


def _local_glow(panel: Image.Image, paint_fn, blur=4.0, gain=1.0):
    return panel_glow(panel, paint_fn, blur=blur, scale=4, gain=gain)


def _rounded_mask(w: int, h: int, radius: int) -> Image.Image:
    mask = Image.new("L", (w, h), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, w - 1, h - 1), radius=radius, fill=255)
    return mask


@lru_cache(maxsize=32)
def _rounded_mask_cached(w: int, h: int, radius: int) -> Image.Image:
    return _rounded_mask(w, h, radius)


def vis_warp(w: int, h: int, t: float, mini: bool = False) -> Image.Image:
    img = _panel_gradient(w, h, (3, 6, 16), (8, 8, 28))
    d = ImageDraw.Draw(img)
    cx, cy = w * 0.5, h * 0.5
    R = min(w, h) * 0.48
    # tunnel stars
    n_stars = 80 if mini else 260
    for i in range(n_stars):
        ang = hash01(i, 1.7) * math.tau
        speed = 0.35 + hash01(i, 2.9) * 0.5
        z = (hash01(i, 3.3) + t * speed) % 1.0
        r = 24 + (z ** 2.1) * R * 1.45
        px = cx + math.cos(ang) * r
        py = cy + math.sin(ang) * r
        if 0 <= px < w and 0 <= py < h:
            size = (0.8 + z * 2.2) * (0.7 if mini else 1.0)
            col = gradient_color([CYAN, ICE, VIOLET], 0.25 + 0.55 * z)
            d.ellipse((px - size, py - size, px + size, py + size), fill=scale_color(col, 0.35 + 0.65 * z))
            if z > 0.55 and not mini:
                d.line([(px, py), (cx + math.cos(ang) * r * 0.94, cy + math.sin(ang) * r * 0.94)], fill=scale_color(col, 0.2 * z), width=1)
    # radial spectrum ring
    bars = 48 if mini else 112
    r0 = R * 0.58
    glow = Image.new("RGB", (w // 4, h // 4), (0, 0, 0))
    gd = ImageDraw.Draw(glow)
    for i in range(bars):
        a = i / bars * math.tau + t * 0.14
        beat = 0.5 + 0.5 * math.sin(t * 7.2 + i * 0.44)
        amp = (0.25 + 0.75 * abs(math.sin(i * 0.77 + t * 2.2))) * (0.55 + 0.45 * beat)
        r1 = r0 + amp * R * 0.32
        col = gradient_color([CYAN, VIOLET, PINK], (i / bars + t * 0.08) % 1.0)
        x0, y0 = cx + math.cos(a) * r0, cy + math.sin(a) * r0
        x1, y1 = cx + math.cos(a) * r1, cy + math.sin(a) * r1
        d.line([(x0, y0), (x1, y1)], fill=col, width=3 if mini else 5)
        d.ellipse((x1 - 2, y1 - 2, x1 + 2, y1 + 2), fill=ICE)
        gd.line([((x0) / 4, (y0) / 4), ((x1) / 4, (y1) / 4)], fill=scale_color(col, 0.8), width=2)
    # rings
    for k in range(7 if mini else 13):
        rr = (k * R * 0.11 + (t * R * 0.08)) % (R * 0.88)
        if rr < 10:
            continue
        alpha = 0.2 + 0.55 * (1 - rr / (R * 0.88))
        col = gradient_color([CYAN, VIOLET, PINK], (k / 13 + t * 0.05) % 1.0)
        d.ellipse((cx - rr, cy - rr, cx + rr, cy + rr), outline=scale_color(col, alpha), width=2 if k % 3 == 0 else 1)
        gd.ellipse(((cx - rr) / 4, (cy - rr) / 4, (cx + rr) / 4, (cy + rr) / 4), outline=scale_color(col, 0.35), width=1)
    # core
    for k in range(4):
        rr = R * (0.16 + k * 0.04) + math.sin(t * 4 + k) * 3
        d.ellipse((cx - rr, cy - rr, cx + rr, cy + rr), outline=scale_color(ICE, 0.5 - k * 0.1), width=2)
    d.ellipse((cx - 5, cy - 5, cx + 5, cy + 5), fill=ICE)
    if not mini:
        d.text((28, 18), "WARP RING // AUDIO REACTIVE", font=get_font("mono", 18), fill=scale_color(CYAN, 0.85))
        d.text((w - 28, 18), "FFT  ·  48 kHz", font=get_font("mono", 18), fill=scale_color(PINK, 0.7), anchor="ra")
    img = ImageChops.screen(img, glow.filter(ImageFilter.GaussianBlur(4)).resize((w, h), Image.BILINEAR))
    return img


def vis_eye(w: int, h: int, t: float, mini: bool = False) -> Image.Image:
    img = _panel_gradient(w, h, (3, 6, 12), (6, 12, 22))
    d = ImageDraw.Draw(img)
    cx, cy = w * 0.5, h * 0.52
    scale = min(w, h) * 0.43
    dot = 5 if not mini else 4
    step = 9 if not mini else 8
    spin = t * 0.34
    # sparse sclera grid + petal dots
    for gy in range(int(cy - scale), int(cy + scale), step):
        for gx in range(int(cx - scale * 1.15), int(cx + scale * 1.15), step):
            dx = (gx - cx) / scale
            dy = (gy - cy) / scale
            r = math.hypot(dx, dy)
            if r > 0.94:
                continue
            phi = math.atan2(dy, dx) - spin
            c = abs(math.cos(4.0 * phi))
            petal = 0.14 + 0.74 * (c ** 0.75) - 0.17 * (c ** 18)
            pupil = 0.295 + 0.012 * math.sin(t * 3.2)
            if r < pupil:
                # mechanical pupil: sparse ring dots
                ring = pupil - r
                if ring < 0.035 and (int((phi + spin) * 32) % 2 == 0):
                    d.ellipse((gx - dot / 2, gy - dot / 2, gx + dot / 2, gy + dot / 2), fill=scale_color(CYAN, 0.55))
                continue
            if r < petal:
                # illuminated dot-matrix iris
                pattern = (int(phi * 6) + int(r * 16)) % 2
                if pattern == 0 or r < petal * 0.86:
                    shimmer = 0.72 + 0.28 * math.sin(t * 4 + r * 18 - phi * 3)
                    edge = clamp((petal - r) / 0.12)
                    bright = 0.35 + 0.65 * edge
                    col = gradient_color([ICE, CYAN, VIOLET], clamp((r - pupil) / max(0.05, petal - pupil)) * 0.8 + 0.1 * math.sin(t + phi))
                    col = scale_color(col, bright * shimmer)
                    if pattern == 0:
                        d.ellipse((gx - dot / 2 - 0.5, gy - dot / 2 - 0.5, gx + dot / 2 + 0.5, gy + dot / 2 + 0.5), fill=col)
                    else:
                        d.rectangle((gx - dot / 2, gy - dot / 2, gx + dot / 2, gy + dot / 2), fill=scale_color(col, 0.72))
            elif r < 0.88 and ((int(gx / step) + int(gy / step)) % 3 == 0):
                col = scale_color(lerp_color((20, 42, 62), CYAN, 0.3 * (1 - r)), 0.55)
                d.ellipse((gx - dot / 3, gy - dot / 3, gx + dot / 3, gy + dot / 3), fill=col)
    # HUD rings & ticks
    for rr, col, width in [(scale * 1.06, (0, 150, 190), 2), (scale * 1.13, (70, 54, 130), 1)]:
        d.ellipse((cx - rr, cy - rr, cx + rr, cy + rr), outline=col, width=width)
    for i in range(60):
        a = i / 60 * math.tau + t * 0.08
        r0 = scale * 1.16
        r1 = r0 + (10 if i % 5 == 0 else 5)
        d.line([(cx + math.cos(a) * r0, cy + math.sin(a) * r0), (cx + math.cos(a) * r1, cy + math.sin(a) * r1)], fill=scale_color(CYAN, 0.55 if i % 5 == 0 else 0.28), width=2 if i % 5 == 0 else 1)
    # scanning line
    scan_y = cy + math.sin(t * 1.5) * scale * 0.8
    for k in range(5):
        y = scan_y + k * 2
        if abs(y - cy) < scale * 0.95:
            d.line([(cx - scale, y), (cx + scale, y)], fill=scale_color(CYAN, 0.32 - k * 0.05), width=1)
    # HUD readouts
    if not mini:
        mono = get_font("mono", 18)
        d.text((w * 0.045, 28), "IRIS-08 // TRACKING", font=mono, fill=scale_color(CYAN, 0.85))
        d.text((w * 0.045, 54), "PUPIL STABLE  ·  DOT MATRIX", font=mono, fill=scale_color(DIM, 0.75))
        d.text((w - w * 0.045, 28), "SCAN 98.2%", font=mono, fill=scale_color(PINK, 0.8), anchor="ra")
    # corner brackets
    for bx, by, sx, sy in [(w * 0.05, h * 0.15, 1, 1), (w * 0.95, h * 0.15, -1, 1), (w * 0.05, h * 0.86, 1, -1), (w * 0.95, h * 0.86, -1, -1)]:
        d.line([(bx, by), (bx + sx * 28, by)], fill=scale_color(CYAN, 0.35), width=2)
        d.line([(bx, by), (bx, by + sy * 28)], fill=scale_color(CYAN, 0.35), width=2)
    # lowres glow around iris
    gl = Image.new("RGB", (w // 4, h // 4), (0, 0, 0))
    gd = ImageDraw.Draw(gl)
    gd.ellipse(((cx - scale * 0.8) / 4, (cy - scale * 0.8) / 4, (cx + scale * 0.8) / 4, (cy + scale * 0.8) / 4), outline=(0, 120, 170), width=3)
    gl = gl.filter(ImageFilter.GaussianBlur(5)).resize((w, h), Image.BILINEAR)
    img = ImageChops.screen(img, gl)
    return img


def _rotate_3d(points: np.ndarray, ax: float, ay: float, az: float) -> np.ndarray:
    ca, sa = math.cos(ax), math.sin(ax)
    cb, sb = math.cos(ay), math.sin(ay)
    cc, sc = math.cos(az), math.sin(az)
    rx = np.array([[1, 0, 0], [0, ca, -sa], [0, sa, ca]], dtype=np.float32)
    ry = np.array([[cb, 0, sb], [0, 1, 0], [-sb, 0, cb]], dtype=np.float32)
    rz = np.array([[cc, -sc, 0], [sc, cc, 0], [0, 0, 1]], dtype=np.float32)
    return points @ (rz @ ry @ rx).T


def vis_wireframe(w: int, h: int, t: float, mini: bool = False) -> Image.Image:
    img = _panel_gradient(w, h, (4, 6, 14), (8, 10, 24))
    d = ImageDraw.Draw(img)
    cx, cy = w * 0.5, h * 0.50
    scale = min(w, h) * 0.155
    # floor grid
    for k in range(-8, 9):
        y0 = h * 0.7
        d.line([(w / 2 + k * 18, y0), (w / 2 + k * 130, h)], fill=(14, 24, 44), width=1)
    for j in range(1, 8):
        y = h * 0.7 + (h * 0.3) * (j / 8) ** 1.7
        d.line([(0, y), (w, y)], fill=(12, 20, 38), width=1)

    phi = (1 + math.sqrt(5)) / 2
    verts_ico = np.array(
        [
            [-1, phi, 0], [1, phi, 0], [-1, -phi, 0], [1, -phi, 0],
            [0, -1, phi], [0, 1, phi], [0, -1, -phi], [0, 1, -phi],
            [phi, 0, -1], [phi, 0, 1], [-phi, 0, -1], [-phi, 0, 1],
        ],
        dtype=np.float32,
    )
    # use nearest-neighbor-ish edges by distance
    edges = []
    for i in range(len(verts_ico)):
        dists = np.linalg.norm(verts_ico - verts_ico[i], axis=1)
        for j in range(i + 1, len(verts_ico)):
            if dists[j] < 2.1:
                edges.append((i, j))
    cube = np.array([[-1, -1, -1], [1, -1, -1], [1, 1, -1], [-1, 1, -1], [-1, -1, 1], [1, -1, 1], [1, 1, 1], [-1, 1, 1]], dtype=np.float32)
    cube_edges = [(0,1),(1,2),(2,3),(3,0),(4,5),(5,6),(6,7),(7,4),(0,4),(1,5),(2,6),(3,7)]

    def project(pts: np.ndarray, rs: float, cam: float = 4.6):
        f = cam / (cam + pts[:, 2])
        px = cx + pts[:, 0] * f * rs
        py = cy + pts[:, 1] * f * rs
        return np.stack([px, py], axis=1)

    def draw_mesh(pts3: np.ndarray, edge_list, col_a, col_b, rs_scale=1.0, width_mul=1.0, alpha_mul=1.0):
        p = project(pts3, scale * rs_scale)
        zs = pts3[:, 2]
        for i, j in edge_list:
            zmid = (zs[i] + zs[j]) / 2
            depth = clamp(0.5 - zmid * 0.5, 0, 1)
            col = gradient_color([scale_color(col_a, 0.28), col_a, col_b, ICE], clamp((i + j) / 24 + t * 0.1) % 1.0)
            col = scale_color(col, (0.35 + 0.65 * depth) * alpha_mul)
            wdt = max(1, int((2 if depth > 0.4 else 1) * width_mul))
            d.line([(p[i, 0], p[i, 1]), (p[j, 0], p[j, 1])], fill=col, width=wdt)
        for idx in range(len(p)):
            depth = clamp(0.5 - zs[idx] * 0.5, 0, 1)
            rr = (2.5 + 2.5 * depth) * (0.65 if mini else 1.0)
            d.ellipse((p[idx, 0] - rr, p[idx, 1] - rr, p[idx, 0] + rr, p[idx, 1] + rr), fill=scale_color(ICE, 0.45 + 0.55 * depth * alpha_mul))

    # main icosahedron
    ico_rot = _rotate_3d(verts_ico, t * 0.55 + 0.35, t * 0.72, t * 0.18)
    # inner cube counter-rotating
    cube_rot = _rotate_3d(cube * 0.55, -t * 0.4, t * 0.55 + 0.3, t * 0.2)
    # add glow lines on low-res layer
    gl = Image.new("RGB", (w // 4, h // 4), (0, 0, 0))
    gd = ImageDraw.Draw(gl)
    p_glow = project(ico_rot, scale)
    for i, j in edges:
        gd.line([(p_glow[i, 0] / 4, p_glow[i, 1] / 4), (p_glow[j, 0] / 4, p_glow[j, 1] / 4)], fill=(0, 120, 160), width=1)
    gl = gl.filter(ImageFilter.GaussianBlur(4)).resize((w, h), Image.BILINEAR)
    img = ImageChops.screen(img, gl)
    d = ImageDraw.Draw(img)
    draw_mesh(ico_rot, edges, CYAN, PINK, 1.0, 1.0)
    draw_mesh(cube_rot, cube_edges, VIOLET, CYAN, 0.94, 0.8, 0.75)
    # orbit ring
    ring_r = min(w, h) * 0.34
    for k in range(40 if not mini else 24):
        a = k / (40 if not mini else 24) * math.tau + t * 0.6
        px = cx + math.cos(a) * ring_r
        py = cy + math.sin(a) * ring_r * 0.32
        col = scale_color(VIOLET if k % 2 else CYAN, 0.25 + 0.45 * (0.5 + 0.5 * math.sin(a + t)))
        d.ellipse((px - 2, py - 2, px + 2, py + 2), fill=col)
    if not mini:
        mono = get_font("mono", 18)
        d.text((28, 18), "WIREFRAME STAGE // 3D", font=mono, fill=scale_color(CYAN, 0.85))
        d.text((w - 28, 18), f"ROT {int((t * 42) % 360):03d}°", font=mono, fill=scale_color(PINK, 0.75), anchor="ra")
    return img


_RAIN_CHARS = "01<>/\\[]{}()=+-*#ABCDEFXYZ phosphor"


def vis_rain(w: int, h: int, t: float, mini: bool = False) -> Image.Image:
    img = Image.new("RGB", (w, h), (2, 7, 7))
    d = ImageDraw.Draw(img)
    font = get_font("mono", 19 if not mini else 13)
    col_w = 24 if not mini else 17
    row_h = 25 if not mini else 17
    cols = w // col_w + 2
    rows = h // row_h + 4
    palette = [(57, 255, 20), (0, 235, 255), (122, 92, 255), (255, 62, 200), (170, 255, 210)]
    # subtle vertical gradient columns
    for c in range(cols):
        seed = hash01(c, 2.1)
        speed = 9.0 + seed * 11.0
        head = ((t * speed + seed * 1000) % (h + rows * row_h)) - rows * row_h * 0.3
        trail = 10 + int(seed * 9)
        col_base = palette[int(seed * len(palette)) % len(palette)]
        x = c * col_w + 4
        for k in range(trail):
            cy = head - k * row_h
            if cy < -row_h or cy > h:
                continue
            if k == 0:
                col = scale_color(ICE, 1.0)
            else:
                fade = (1 - k / trail) ** 1.6
                col = scale_color(col_base, 0.15 + 0.78 * fade)
            ch = _RAIN_CHARS[int(hash01(c, k, int(t * 7 + k * 0.3)) * len(_RAIN_CHARS)) % len(_RAIN_CHARS)]
            d.text((x, cy), ch, font=font, fill=col)
    # foreground scan glass
    if not mini:
        d.rectangle((0, 0, w, 44), fill=(2, 7, 7))
        d.text((28, 16), "DIGITAL RAIN // MATRIX MODE", font=get_font("mono", 18), fill=scale_color(LIME, 0.85))
        d.text((w - 28, 16), "SPEED 1.0  ·  DENSITY 0.78", font=get_font("mono", 18), fill=scale_color(CYAN, 0.65), anchor="ra")
    return img


def _wave_value(seed: int, t: float, x: float) -> float:
    return (
        0.45
        + 0.22 * math.sin(x * 2.4 + t * 1.3 + seed)
        + 0.14 * math.sin(x * 6.1 - t * 2.1 + seed * 1.7)
        + 0.10 * math.sin(x * 13.0 + t * 3.4 + seed * 0.6)
        + 0.09 * math.sin(x * 21.0 - t * 4.6 + seed * 2.2)
    )


def vis_monitor(w: int, h: int, t: float, mini: bool = False) -> Image.Image:
    img = _panel_gradient(w, h, (4, 8, 14), (6, 12, 22))
    d = ImageDraw.Draw(img)
    mono = get_font("mono", 18 if not mini else 12)
    if not mini:
        d.text((32, 20), "PHOSPHOR // SYSTEM MONITOR", font=mono, fill=scale_color(CYAN, 0.9))
        d.text((w - 32, 20), "BRAILLE ENGINE", font=mono, fill=scale_color(DIM, 0.8), anchor="ra")
    # 2x2 charts
    pad_x, pad_top, gap = w * 0.04, h * 0.13, 18
    cw = (w - pad_x * 2 - gap) / 2
    ch = (h - pad_top - h * 0.05 - gap) / 2
    charts = [
        ("CPU", CYAN, 37, 0.0),
        ("MEM", VIOLET, 62, 1.9),
        ("DISK", LIME, 48, 3.1),
        ("NET", PINK, 126, 4.7),
    ]
    for idx, (label, col, value, seed) in enumerate(charts):
        x0 = pad_x + (idx % 2) * (cw + gap)
        y0 = pad_top + (idx // 2) * (ch + gap)
        x1, y1 = x0 + cw, y0 + ch
        d.rounded_rectangle((x0, y0, x1, y1), radius=10, fill=(5, 10, 18), outline=scale_color(col, 0.28), width=1)
        d.text((x0 + 16, y0 + 12), label, font=get_font("mono", 20 if not mini else 14), fill=scale_color(col, 0.95))
        if label == "NET":
            val_txt = f"{value + int(8 * math.sin(t * 2.2))} KB/s"
        else:
            val_txt = f"{value}%"
        d.text((x1 - 16, y0 + 10), val_txt, font=get_font("display_semi", 32 if not mini else 22), fill=ICE, anchor="ra")
        # chart grid lines
        gx0, gy0, gx1, gy1 = x0 + 16, y0 + 54 * (1 if not mini else 0.8), x1 - 16, y1 - 16
        for k in range(1, 4):
            yy = gy0 + (gy1 - gy0) * k / 4
            d.line([(gx0, yy), (gx1, yy)], fill=(15, 28, 46), width=1)
        n = 70 if not mini else 40
        pts = []
        for k in range(n):
            u = k / (n - 1)
            x = gx0 + (gx1 - gx0) * u
            base = value / 100.0 if label != "NET" else 0.38
            vv = clamp(base * 0.7 + (_wave_value(seed, t, u * 6.5) - 0.45) * 0.46 + base * 0.25, 0.05, 0.95)
            y = gy1 - (gy1 - gy0) * vv
            pts.append((x, y))
        # fill underneath with very dark tint
        poly = pts + [(gx1, gy1), (gx0, gy1)]
        d.polygon(poly, fill=scale_color(col, 0.13))
        d.line(pts, fill=col, width=3 if not mini else 2)
        # endpoint
        ex, ey = pts[-1]
        d.ellipse((ex - 4, ey - 4, ex + 4, ey + 4), fill=ICE)
        # braille-ish tick marks on right edge
        for k in range(5):
            d.ellipse((x1 - 10, y0 + 60 + k * 10 * (1 if not mini else 0.7), x1 - 6, y0 + 64 + k * 10 * (1 if not mini else 0.7)), fill=scale_color(col, 0.4))
    # glow pass
    gl = Image.new("RGB", (w // 4, h // 4), (0, 0, 0))
    gd = ImageDraw.Draw(gl)
    gd.rounded_rectangle((w * 0.04 / 4, h * 0.13 / 4, (w * 0.96) / 4, (h * 0.95) / 4), radius=2, outline=(0, 90, 120), width=2)
    gl = gl.filter(ImageFilter.GaussianBlur(4)).resize((w, h), Image.BILINEAR)
    img = ImageChops.screen(img, gl)
    return img


def vis_split(w: int, h: int, t: float, mini: bool = False) -> Image.Image:
    img = _panel_gradient(w, h, (4, 7, 15), (5, 9, 20))
    d = ImageDraw.Draw(img)
    gap = 16
    cw = (w - 36 - gap) // 2
    ch = (h - 62 - gap) // 2
    panels = [
        (vis_warp, 0.0, "01 // WARP RING"),
        (vis_eye, 1.3, "02 // CYBER EYE"),
        (vis_rain, 2.7, "03 // DIGITAL RAIN"),
        (vis_wireframe, 4.0, "04 // WIREFRAME"),
    ]
    d.text((22, 14), "SPLIT GALLERY // 2×2 COCKPIT", font=get_font("mono", 18), fill=scale_color(CYAN, 0.85))
    for i, (fn, off, label) in enumerate(panels):
        px = 18 + (i % 2) * (cw + gap)
        py = 46 + (i // 2) * (ch + gap)
        sub = fn(cw, ch, t + off, mini=True)
        mask = _rounded_mask_cached(cw, ch, 12)
        img.paste(sub, (px, py), mask)
        d = ImageDraw.Draw(img)
        d.rounded_rectangle((px, py, px + cw, py + ch), radius=12, outline=scale_color(CYAN if i % 2 == 0 else PINK, 0.35), width=1)
        d.rounded_rectangle((px + 10, py + 8, px + 10 + 150, py + 32), radius=6, fill=(4, 8, 16))
        d.text((px + 18, py + 20), label, font=get_font("mono", 13), fill=scale_color(ICE, 0.8), anchor="lm")
    return img


# ---------------------------------------------------------------------------
# Scene 3 — feature montage
# ---------------------------------------------------------------------------
FEATURES = [
    {
        "title": "曲速星环",
        "en": "WARP RING",
        "tag": "让音乐拥有形状",
        "bullets": ["音频驱动 · 曲速隧道", "螺旋星云 · 声纹曼陀罗"],
        "colors": (CYAN, VIOLET, PINK),
        "vis": vis_warp,
    },
    {
        "title": "赛博之眼",
        "en": "CYBER EYE",
        "tag": "凝视终端里的赛博灵魂",
        "bullets": ["8 瓣点阵虹膜 · 机械瞳孔", "扫描线 · HUD 遥测"],
        "colors": (CYAN, TEAL, VIOLET),
        "vis": vis_eye,
    },
    {
        "title": "3D 线框展台",
        "en": "WIREFRAME STAGE",
        "tag": "在字符里旋转维度",
        "bullets": ["多面体 / 超立方体 / 龙形线框", "纯 3D 驱动 · 鼠标互动"],
        "colors": (VIOLET, CYAN, PINK),
        "vis": vis_wireframe,
    },
    {
        "title": "数字雨",
        "en": "DIGITAL RAIN",
        "tag": "黑客工作台的氛围引擎",
        "bullets": ["Matrix 多配色字符雨", "速度 · 密度实时可调"],
        "colors": (LIME, CYAN, VIOLET),
        "vis": vis_rain,
    },
    {
        "title": "系统监视器",
        "en": "SYSTEM MONITOR",
        "tag": "Braille 点阵实时波形",
        "bullets": ["CPU · 内存 · 磁盘 · 网络", "帅气，而且真的实用"],
        "colors": (CYAN, TEAL, LIME),
        "vis": vis_monitor,
    },
    {
        "title": "多模块分屏",
        "en": "SPLIT GALLERY",
        "tag": "2×2 赛博驾驶舱",
        "bullets": ["多模块同屏实时运行", "四套视觉，一屏掌控"],
        "colors": (PINK, VIOLET, CYAN),
        "vis": vis_split,
    },
]


def draw_feature_scene(t: float) -> Image.Image:
    local_all = t - FEATURE_T
    idx = int(clamp(local_all / FEATURE_LEN, 0, len(FEATURES) - 1))
    feat = FEATURES[idx]
    local = local_all - idx * FEATURE_LEN
    u = clamp(local / FEATURE_LEN)
    c0, c1, c2 = feat["colors"]
    frame = make_background(t, c2, horizon=880)

    # entrance / exit choreography
    enter = ease_out_cubic(clamp(local / 0.30))
    leave = clamp((local - (FEATURE_LEN - 0.22)) / 0.22)
    content_alpha = enter * (1 - leave)
    slide = (1 - enter) * 70 - leave * 50

    # big ghosted index in background
    d = ImageDraw.Draw(frame)
    num_txt = f"0{idx + 1}"
    ghost = get_font("display_bold", 520)
    d.text((W - 70, -40), num_txt, font=ghost, fill=mix_color((8, 12, 24), c1, 0.10), anchor="ra")

    # left visual panel
    px, py, pw, ph = 118, 156, 1058, 780
    px += int(slide)
    # panel shadow glow
    gl = Image.new("RGB", (W // 4, H // 4), (0, 0, 0))
    gd = ImageDraw.Draw(gl)
    gd.rounded_rectangle((px / 4, py / 4, (px + pw) / 4, (py + ph) / 4), radius=7, outline=scale_color(c1, 0.7), width=3)
    gl = gl.filter(ImageFilter.GaussianBlur(5)).resize((W, H), Image.BILINEAR)
    frame = ImageChops.screen(frame, gl)
    d = ImageDraw.Draw(frame)

    vis = feat["vis"](pw, ph, t, mini=False)
    # subtle inner border + scan line overlay
    vd = ImageDraw.Draw(vis)
    scan_y = int((t * 140) % ph)
    vd.line([(0, scan_y), (pw, scan_y)], fill=scale_color(c0, 0.18), width=1)
    vd.line([(0, scan_y + 1), (pw, scan_y + 1)], fill=scale_color(c2, 0.08), width=1)
    mask = _rounded_mask_cached(pw, ph, 24)
    if content_alpha < 0.999:
        vis = ImageEnhance.Brightness(vis).enhance(content_alpha)
    frame.paste(vis, (int(px), int(py)), mask)
    d = ImageDraw.Draw(frame)
    d.rounded_rectangle((px, py, px + pw, py + ph), radius=24, outline=mix_color(c0, c2, 0.4), width=2)
    d.rounded_rectangle((px + 12, py + 12, px + pw - 12, py + ph - 12), radius=16, outline=scale_color(c0, 0.16), width=1)

    # right column typography
    tx = 1238 + int(slide * 0.7)
    ty = 220
    if content_alpha > 0.01:
        small = f"{idx + 1:02d} / {len(FEATURES):02d}"
        draw_tracked(d, (tx, ty), small, get_font("mono", 22), scale_color(c0, content_alpha), tracking=4)
        d.line([(tx, ty + 40), (tx + 86, ty + 40)], fill=scale_color(c0, 0.65 * content_alpha), width=3)
        sp_title = make_sprite(feat["title"], "cn", 84, (ICE, c0, c1), tracking=2, glow_radius=16, glow_gain=0.65)
        paste_sprite(frame, sp_title, tx, ty + 72, alpha=content_alpha, glow_alpha=0.85)
        d = ImageDraw.Draw(frame)
        draw_tracked(d, (tx + 2, ty + 204), feat["en"], get_font("display_semi", 30), scale_color(c1, 0.96 * content_alpha), tracking=7)
        # tagline
        sp_tag = make_sprite(feat["tag"], "cn", 40, (ICE, (190, 226, 248)), tracking=1, glow_radius=10, glow_gain=0.45)
        paste_sprite(frame, sp_tag, tx, ty + 286, alpha=content_alpha)
        d = ImageDraw.Draw(frame)
        # bullets as glass rows
        for bi, bullet in enumerate(feat["bullets"]):
            by = ty + 400 + bi * 78
            row_a = clamp((local - 0.28 - bi * 0.1) / 0.25) * (1 - leave)
            if row_a <= 0:
                continue
            bw, bh = 500, 58
            bx = tx + (1 - ease_out_cubic(clamp((local - 0.28 - bi * 0.1) / 0.3))) * 24
            d.rounded_rectangle((bx, by, bx + bw, by + bh), radius=14, fill=(9, 14, 26), outline=scale_color(c1, 0.28 * row_a), width=1)
            d.rectangle((bx, by + 12, bx + 4, by + bh - 12), fill=scale_color(c2, 0.9 * row_a))
            # small diamond marker (avoids missing glyphs in CJK fonts)
            mx, my = bx + 28, by + bh / 2
            d.polygon([(mx, my - 7), (mx + 7, my), (mx, my + 7), (mx - 7, my)], fill=scale_color(c0, row_a), outline=scale_color(ICE, 0.7 * row_a))
            d.text((bx + 52, by + bh / 2), bullet, font=get_font("cn", 26), fill=scale_color(ICE, 0.88 * row_a), anchor="lm")
        # small interactive hint / scene indicator
        d.text((tx, 900), "PHOSPHOR  /  MODULE SHOWCASE", font=get_font("mono", 17), fill=scale_color(DIM, 0.7 * content_alpha))
        for k in range(len(FEATURES)):
            bx = tx + k * 38
            active = k == idx
            d.rounded_rectangle((bx, 938, bx + (32 if active else 18), 942), radius=2, fill=scale_color(c0 if active else (58, 74, 96), 0.95 * content_alpha))
    return frame


# ---------------------------------------------------------------------------
# Scene 4 — ecosystem cards
# ---------------------------------------------------------------------------
def _draw_plugin_icon(d: ImageDraw.ImageDraw, x: float, y: float, w: float, h: float, t: float, col: tuple[int, int, int]):
    cx, cy = x + w / 2, y + h / 2 - 8
    # central node
    r = 38
    label_font = get_font("cn", 17)
    nodes = [(-132, -46, "JSON"), (132, -46, "DLL"), (-122, 52, "模块"), (122, 52, "缺失!")]
    # connector lines first so chips sit on top
    for i, (dx, dy, label) in enumerate(nodes):
        edge_col = RED if "缺失" in label else (CYAN if i % 2 == 0 else VIOLET)
        nx, ny = cx + dx, cy + dy
        d.line([(cx, cy), (nx, ny)], fill=scale_color(edge_col, 0.42), width=2)
    # central box
    d.rounded_rectangle((cx - r, cy - r, cx + r, cy + r), radius=15, fill=(9, 18, 34), outline=col, width=2)
    d.text((cx, cy - 2), "P", font=get_font("display_bold", 40), fill=ICE, anchor="mm")
    for i, (dx, dy, label) in enumerate(nodes):
        nx, ny = cx + dx, cy + dy
        edge_col = RED if "缺失" in label else (CYAN if i % 2 == 0 else VIOLET)
        k = ((t * 0.7 + i * 0.27) % 1.0)
        px, py = lerp(cx, nx, k), lerp(cy, ny, k)
        d.ellipse((px - 4, py - 4, px + 4, py + 4), fill=ICE)
        tw = text_size(label, label_font)[0]
        rw = max(68, tw + 30)
        d.rounded_rectangle((nx - rw / 2, ny - 19, nx + rw / 2, ny + 19), radius=11, fill=(8, 14, 26), outline=scale_color(edge_col, 0.7), width=1)
        d.text((nx, ny - 1), label, font=label_font, fill=scale_color(ICE if "缺失" not in label else RED, 0.95), anchor="mm")
    # error caption inside the icon area
    err_a = 0.72 + 0.28 * math.sin(t * 3.2)
    d.text((cx, cy + 90), "requires 缺失依赖 · 跳过并报错", font=get_font("cn", 17), fill=scale_color(RED, err_a), anchor="mm")


def _draw_palette_icon(d: ImageDraw.ImageDraw, x: float, y: float, w: float, h: float, t: float, col: tuple[int, int, int]):
    cx = x + w / 2
    cy = y + h / 2
    palettes = [
        (CYAN, VIOLET, PINK),
        ((57, 255, 20), (0, 180, 140), (232, 255, 240)),
        ((255, 77, 0), (255, 176, 0), (255, 209, 102)),
        ((0, 212, 255), (122, 92, 255), (255, 255, 255)),
    ]
    row_x = x + 62
    row_w = 272
    seg_w = 86
    for i, p in enumerate(palettes):
        yy = cy - 72 + i * 32
        shift = math.sin(t * 1.6 + i) * 8
        xx = row_x + shift
        active = int(t * 1.2) % 4 == i
        if active:
            d.rounded_rectangle((xx - 7, yy - 5, xx + row_w + 5, yy + 27), radius=11, outline=scale_color(ICE, 0.35), width=1)
        for k, c in enumerate(p):
            d.rounded_rectangle((xx + k * (seg_w + 4), yy, xx + k * (seg_w + 4) + seg_w, yy + 20), radius=6, fill=scale_color(c, 0.94))
        # tiny RGB channel dots on the right edge
        for k in range(3):
            d.ellipse((x + w - 30 + k * 8, yy + 5, x + w - 24 + k * 8, yy + 11), fill=scale_color(p[k], 0.9))
    d.text((cx, cy + 72), "自定义三色渐变 · 专辑封面取色", font=get_font("cn", 17), fill=scale_color(ICE, 0.72), anchor="mm")


def _draw_achievement_icon(d: ImageDraw.ImageDraw, x: float, y: float, w: float, h: float, t: float, col: tuple[int, int, int]):
    cx, cy = x + w / 2, y + h / 2 - 12
    # eight badge silhouettes: locked ones stay hidden
    for i in range(8):
        ang = i / 8 * math.tau
        px = cx + math.cos(ang) * 126
        py = cy + math.sin(ang) * 56
        locked = i not in (1, 2, 5)
        r = 25
        if locked:
            d.ellipse((px - r, py - r, px + r, py + r), fill=(6, 10, 18), outline=scale_color(DIM, 0.32), width=2)
            d.text((px, py - 1), "?", font=get_font("display_bold", 25), fill=scale_color(DIM, 0.48), anchor="mm")
        else:
            glow = 0.65 + 0.35 * math.sin(t * 3 + i)
            c = col if i == 1 else PINK
            d.ellipse((px - r, py - r, px + r, py + r), fill=(10, 18, 32), outline=scale_color(c, glow), width=2)
            d.ellipse((px - r + 7, py - r + 7, px + r - 7, py + r - 7), outline=scale_color(c, 0.4), width=1)
            mx, my = px, py
            d.polygon([(mx, my - 10), (mx + 10, my), (mx, my + 10), (mx - 10, my)], fill=scale_color(c, 0.9), outline=ICE)
    d.text((cx, cy + 92), "隐藏成就 · 解锁后才会揭晓", font=get_font("cn", 17), fill=scale_color(ICE, 0.72), anchor="mm")


def _draw_cloud_icon(d: ImageDraw.ImageDraw, x: float, y: float, w: float, h: float, t: float, col: tuple[int, int, int]):
    cx, cy = x + w / 2, y + 58
    cloud = [
        (cx - 78, cy + 28), (cx - 88, cy + 8), (cx - 68, cy - 10), (cx - 46, cy - 8),
        (cx - 32, cy - 31), (cx - 3, cy - 38), (cx + 26, cy - 23), (cx + 42, cy - 8),
        (cx + 67, cy - 6), (cx + 83, cy + 11), (cx + 72, cy + 28),
    ]
    d.polygon(cloud, fill=(8, 15, 28))
    d.line(cloud + [cloud[0]], fill=scale_color(col, 0.85), width=3)
    labels = ["登录", "排行榜", "崩溃上报", "远程配置", "GitHub"]
    chip_font = get_font("cn", 15)
    # neat two-row chip layout (3 + 2)
    centers = [(x + 80, y + 132), (x + 215, y + 132), (x + 350, y + 132), (x + 150, y + 168), (x + 290, y + 168)]
    for i, label in enumerate(labels):
        nx, ny = centers[i]
        edge_col = col if i % 2 == 0 else VIOLET
        d.line([(cx, cy + 28), (nx, ny - 14)], fill=scale_color(edge_col, 0.28), width=1)
        k = (t * 0.55 + i * 0.2) % 1.0
        px, py = lerp(cx, nx, k), lerp(cy + 28, ny - 14, k)
        d.ellipse((px - 3, py - 3, px + 3, py + 3), fill=ICE)
        tw = text_size(label, chip_font)[0]
        cw = tw + 24
        d.rounded_rectangle((nx - cw / 2, ny - 13, nx + cw / 2, ny + 13), radius=9, fill=(8, 14, 26), outline=scale_color(edge_col, 0.55), width=1)
        d.text((nx, ny - 1), label, font=chip_font, fill=scale_color(ICE, 0.9), anchor="mm")


ECO_CARDS = [
    ("插件系统", "JSON / DLL PLUGINS", "模块依赖检测 · 自由扩展", _draw_plugin_icon, (CYAN, VIOLET)),
    ("配色工坊", "CUSTOM PALETTE STUDIO", "三色渐变色标 · 最多 24 套", _draw_palette_icon, (VIOLET, PINK)),
    ("成就与彩蛋", "ACHIEVEMENTS", "隐藏徽章 · 解锁后才揭晓", _draw_achievement_icon, (PINK, VIOLET)),
    ("在线服务", "ONLINE & GITHUB", "账号 · 排行榜 · 远程配置 · 更新", _draw_cloud_icon, (CYAN, TEAL)),
]


def draw_eco_scene(t: float) -> Image.Image:
    local = t - ECO_T
    accent = VIOLET
    frame = make_background(t, accent, horizon=930)
    d = ImageDraw.Draw(frame)
    enter = ease_out_cubic(clamp(local / 0.5))
    d.text((138, 78), "02 / ECOSYSTEM", font=get_font("mono", 20), fill=CYAN)
    sp_h = make_sprite("不止好看，还很强。", "cn", 68, (ICE, (190, 235, 255), CYAN), tracking=3, glow_radius=14, glow_gain=0.55)
    paste_sprite(frame, sp_h, 134, 108 + (1 - enter) * 20, alpha=enter)
    d = ImageDraw.Draw(frame)
    draw_tracked(d, (W - 140, 146), "PLUGINS  ·  PALETTES  ·  CLOUD  ·  OPEN SOURCE", get_font("mono", 18), scale_color(DIM, 0.85 * enter), tracking=2, anchor="ra")

    # 2x2 ecosystem cards
    gx, gy = 132, 242
    gap = 28
    cw = (W - gx * 2 - gap) // 2
    ch = 328
    for i, (title, en, desc, icon_fn, cols) in enumerate(ECO_CARDS):
        card_in = ease_out_cubic(clamp((local - 0.12 - i * 0.14) / 0.45))
        if card_in <= 0.01:
            continue
        col = (i % 2) * (cw + gap) + gx
        row = (i // 2) * (ch + gap) + gy
        row += (1 - card_in) * 34 + math.sin(t * 1.1 + i) * 3
        c0, c1 = cols
        # glow + body
        gl = Image.new("RGB", (W // 4, H // 4), (0, 0, 0))
        gd = ImageDraw.Draw(gl)
        gd.rounded_rectangle((col / 4, row / 4, (col + cw) / 4, (row + ch) / 4), radius=7, outline=scale_color(c0, 0.3 * card_in), width=2)
        gl = gl.filter(ImageFilter.GaussianBlur(4)).resize((W, H), Image.BILINEAR)
        frame = ImageChops.screen(frame, gl)
        d = ImageDraw.Draw(frame)
        d.rounded_rectangle((col, row, col + cw, row + ch), radius=24, fill=(7, 11, 21), outline=scale_color(c0, 0.45 * card_in), width=1)
        # top accent bar
        d.rounded_rectangle((col + 26, row + 24, col + 88, row + 28), radius=2, fill=scale_color(c1, 0.9 * card_in))
        draw_tracked(d, (col + 28, row + 42), en, get_font("mono", 18), scale_color(c0, 0.85 * card_in), tracking=2)
        sp_t = make_sprite(title, "cn", 42, (ICE, c0), tracking=2, glow_radius=8, glow_gain=0.4)
        paste_sprite(frame, sp_t, col + 26, row + 74, alpha=card_in)
        d = ImageDraw.Draw(frame)
        d.text((col + 28, row + 142), desc, font=get_font("cn_regular", 20), fill=scale_color((150, 170, 196), 0.9 * card_in))
        # icon on right half
        icon_x = col + cw - 466
        icon_y = row + 122
        if card_in > 0.4:
            icon_fn(d, icon_x, icon_y, 430, 190, t, c0)

    # bottom marquee ticker
    ty = 996
    d.line([(132, ty - 18), (W - 132, ty - 18)], fill=(20, 32, 52), width=1)
    ticker = "OPEN SOURCE  ·  MIT LICENSE  ·  RUST  ·  JSON / DLL PLUGINS  ·  BRAILLE ENGINE  ·  GITHUB RELEASES  ·  CUSTOM PALETTES  ·  HIDDEN ACHIEVEMENTS  ·  "
    tick_font = get_font("mono", 20)
    tw = text_size(ticker, tick_font, tracking=2)[0]
    off = (t * 90) % tw
    x = 132 - off
    while x < W - 132:
        draw_tracked(d, (x, ty), ticker, tick_font, scale_color(DIM, 0.68), tracking=2)
        x += tw
    # fade edges vignette-ish bars
    d.rectangle((0, ty - 4, 120, ty + 26), fill=(4, 7, 14))
    d.rectangle((W - 120, ty - 4, W, ty + 26), fill=(4, 7, 14))
    return frame


# ---------------------------------------------------------------------------
# Scene 5 — finale
# ---------------------------------------------------------------------------
def draw_finale_scene(t: float) -> Image.Image:
    local = t - FINALE_T
    dur = DURATION - FINALE_T
    accent = CYAN
    frame = make_background(t, accent, horizon=860)

    # radial beams from center
    cx, cy = W / 2, 360
    gl = Image.new("RGB", (W // 4, H // 4), (0, 0, 0))
    gd = ImageDraw.Draw(gl)
    for i in range(18):
        ang = i / 18 * math.tau + t * 0.05
        x1 = (cx + math.cos(ang) * 720) / 4
        y1 = (cy + math.sin(ang) * 520) / 4
        gd.line([(cx / 4, cy / 4), (x1, y1)], fill=mix_color((0, 40, 60), gradient_color([CYAN, VIOLET, PINK], i / 18), 0.35), width=2)
    gl = gl.filter(ImageFilter.GaussianBlur(8)).resize((W, H), Image.BILINEAR)
    frame = ImageChops.screen(frame, gl)
    d = ImageDraw.Draw(frame)

    # rotating rings behind title
    for k in range(3):
        rr = 330 + k * 54
        center = (cx, cy)
        a0 = t * (14 + k * 9) + k * 70
        d.arc((cx - rr * 1.4, cy - rr * 0.7, cx + rr * 1.4, cy + rr * 0.7), a0, a0 + 75, fill=mix_color((20, 44, 66), CYAN if k % 2 == 0 else VIOLET, 0.42), width=2)

    # main wordmark
    sp = make_sprite("PHOSPHOR", "display", 216, (CYAN, VIOLET, PINK), tracking=14, glow_radius=24, glow_gain=1.3)
    enter = ease_out_cubic(clamp(local / 0.7))
    paste_sprite(frame, sp, cx - sp["w"] / 2, cy - sp["h"] / 2 + (1 - enter) * 18, alpha=enter)

    d = ImageDraw.Draw(frame)
    # divider flare
    lp = ease_out_cubic(clamp((local - 0.35) / 0.8))
    d.line([(cx - 470 * lp, cy + 152), (cx + 470 * lp, cy + 152)], fill=CYAN, width=2)
    d.rectangle((cx - 40, cy + 150, cx + 40, cy + 154), fill=ICE)

    # tagline
    tag_a = ease_out_cubic(clamp((local - 0.65) / 0.55))
    sp_tag = make_sprite("让终端，成为你的赛博驾驶舱。", "cn", 54, (ICE, (200, 238, 255)), tracking=5, glow_radius=12, glow_gain=0.55)
    paste_sprite(frame, sp_tag, cx - sp_tag["w"] / 2, cy + 196 + (1 - tag_a) * 14, alpha=tag_a)

    # pills
    pill_y = cy + 300
    pill_a = clamp((local - 1.05) / 0.5)
    if pill_a > 0:
        labels = ["OPEN SOURCE", "MIT LICENSE", "RUST", "WINDOWS TERMINAL"]
        f = get_font("mono", 19)
        gaps = 16
        widths = [text_size(x, f, 1)[0] + 34 for x in labels]
        total = sum(widths) + gaps * (len(labels) - 1)
        x = cx - total / 2
        for i, (label, ww) in enumerate(zip(labels, widths)):
            y = pill_y + (i % 2) * 4
            c = [CYAN, VIOLET, PINK, CYAN][i]
            d.rounded_rectangle((x, y, x + ww, y + 36), radius=18, fill=(8, 13, 24), outline=scale_color(c, 0.55 * pill_a), width=1)
            d.text((x + ww / 2, y + 18), label, font=f, fill=scale_color(ICE, 0.85 * pill_a), anchor="mm")
            x += ww + gaps

    # URL terminal box
    box_y = cy + 392
    box_a = ease_out_cubic(clamp((local - 1.45) / 0.55))
    if box_a > 0:
        bw, bh = 760, 76
        bx, by = cx - bw / 2, box_y + (1 - box_a) * 16
        d.rounded_rectangle((bx, by, bx + bw, by + bh), radius=18, fill=(6, 11, 20), outline=scale_color(CYAN, 0.65 * box_a), width=2)
        d.text((bx + 26, by + bh / 2), ">", font=get_font("mono", 34), fill=scale_color(LIME, box_a), anchor="lm")
        url = "github.com/HGfds29/Phosphor"
        typed = url[: int(clamp((local - 1.55) / 1.15) * len(url)) + 1] if local < 2.8 else url
        d.text((bx + 62, by + bh / 2), typed, font=get_font("mono", 30), fill=scale_color(ICE, box_a), anchor="lm")
        if int(local * 4) % 2 == 0:
            tw = get_font("mono", 30).getlength(typed)
            d.rectangle((bx + 66 + tw, by + 20, bx + 80 + tw, by + 56), fill=scale_color(CYAN, box_a))

    # bottom fine print
    foot_a = clamp((local - 2.0) / 0.6)
    d.text((cx, 1018), "PHOSPHOR  ·  TERMINAL REIMAGINED  ·  v0.3.2.1.0014", font=get_font("mono", 17), fill=scale_color(DIM, 0.65 * foot_a), anchor="mm")
    # little floating sparks
    for i in range(36):
        ang = hash01(i, 1.1) * math.tau
        rad = 300 + hash01(i, 2.7) * 520
        spd = 0.4 + hash01(i, 4.2) * 0.9
        px = cx + math.cos(ang) * rad + math.sin(t * spd + i) * 30
        py = cy + math.sin(ang) * rad * 0.55 + math.cos(t * spd + i * 1.3) * 22
        rr = 1.5 + hash01(i, 5.5) * 2.5
        col = gradient_color([CYAN, VIOLET, PINK], hash01(i, 3.3))
        a = 0.35 + 0.35 * math.sin(t * 2 + i)
        d.ellipse((px - rr, py - rr, px + rr, py + rr), fill=scale_color(col, clamp(a)))
    return frame


# ---------------------------------------------------------------------------
# Frame router and cut flashes
# ---------------------------------------------------------------------------
CUTS = [MENU_T, FEATURE_T] + [FEATURE_T + i * FEATURE_LEN for i in range(1, len(FEATURES))] + [ECO_T, FINALE_T]


def render_frame(t: float) -> Image.Image:
    if t < MENU_T:
        frame = draw_intro(t)
    elif t < FEATURE_T:
        frame = draw_menu_scene(t)
    elif t < ECO_T:
        frame = draw_feature_scene(t)
    elif t < FINALE_T:
        frame = draw_eco_scene(t)
    else:
        frame = draw_finale_scene(t)

    # quick light-leak flash at cut points
    flash = 0.0
    for ct in CUTS:
        dlt = abs(t - ct)
        if dlt < 0.10:
            flash = max(flash, 1 - dlt / 0.10)
    if flash > 0.01:
        flash_layer = Image.new("RGB", (W, H), (170, 230, 255))
        frame = Image.blend(frame, flash_layer, 0.14 * flash)
    return finish_frame(frame, t)


def render_preview(times: list[float], out_dir: Path):
    out_dir.mkdir(parents=True, exist_ok=True)
    for t in times:
        img = render_frame(t)
        path = out_dir / f"preview_{t:05.2f}s.png"
        img.save(path)
        print("saved", path)


def render_poster():
    # hero frame from finale for poster, and product menu still
    still_dir = HERE / "stills"
    still_dir.mkdir(exist_ok=True)
    t = FINALE_T + 3.0
    img = render_frame(t)
    img.save(OUT_POSTER)
    img.save(still_dir / "Phosphor_Promo_Poster_Frame.png")
    # product shots (illustrative product UI stills)
    for name, tt in [
        ("product_menu.png", MENU_T + 0.88),
        ("product_warp_ring.png", FEATURE_T + 0.8),
        ("product_cyber_eye.png", FEATURE_T + FEATURE_LEN + 0.9),
        ("product_wireframe.png", FEATURE_T + 2 * FEATURE_LEN + 0.8),
        ("product_system_monitor.png", FEATURE_T + 4 * FEATURE_LEN + 0.8),
    ]:
        render_frame(tt).save(still_dir / name)
    print("saved poster and product stills ->", still_dir)


# ---------------------------------------------------------------------------
# Procedural soundtrack
# ---------------------------------------------------------------------------
def synthesize_audio(path: Path):
    sr = 44100
    n = int(DURATION * sr)
    t = np.arange(n, dtype=np.float64) / sr
    rng = np.random.default_rng(20261229)
    stereo = np.zeros((2, n), dtype=np.float64)

    def add(buf: np.ndarray, start: float, sig: np.ndarray, gain: float = 1.0, pan: float = 0.0):
        i0 = int(start * sr)
        if i0 >= n:
            return
        i1 = min(n, i0 + len(sig))
        if i1 <= i0:
            return
        seg = sig[: i1 - i0] * gain
        l = math.sqrt((1 - pan) / 2) * 1.414
        r = math.sqrt((1 + pan) / 2) * 1.414
        buf[0, i0:i1] += seg * l
        buf[1, i0:i1] += seg * r

    def env_exp(length: float, decay: float, attack: float = 0.004) -> np.ndarray:
        tt = np.arange(int(length * sr)) / sr
        a = np.clip(tt / max(attack, 1e-4), 0, 1)
        e = np.exp(-tt / decay)
        return a * e

    def note_hz(midi: float) -> float:
        return 440.0 * (2 ** ((midi - 69) / 12.0))

    def saw_note(freq: float, dur: float, detune: float = 0.0) -> np.ndarray:
        tt = np.arange(int(dur * sr)) / sr
        f = freq * (2 ** (detune / 1200.0))
        # band-limited-ish harmonic sum
        out = np.zeros_like(tt)
        for h in range(1, 9):
            if f * h > sr * 0.42:
                break
            out += np.sin(2 * np.pi * f * h * tt) / h
        return out

    def pluck(freq: float, dur: float = 0.55) -> np.ndarray:
        tt = np.arange(int(dur * sr)) / sr
        env = np.exp(-tt * 10.5) * np.clip(tt / 0.003, 0, 1)
        sig = np.sin(2 * np.pi * freq * tt) + 0.35 * np.sin(4 * np.pi * freq * tt) + 0.18 * np.sin(6 * np.pi * freq * tt)
        return sig * env

    def kick() -> np.ndarray:
        dur = 0.42
        tt = np.arange(int(dur * sr)) / sr
        f = 45 + 105 * np.exp(-tt * 28)
        phase = 2 * np.pi * np.cumsum(f) / sr
        body = np.sin(phase) * np.exp(-tt * 8.5)
        click = rng.standard_normal(len(tt)) * np.exp(-tt * 130) * 0.25
        return np.tanh((body * 1.25 + click) * 1.2)

    def snare() -> np.ndarray:
        dur = 0.28
        tt = np.arange(int(dur * sr)) / sr
        noise = rng.standard_normal(len(tt))
        # high-ish noise
        noise = np.diff(noise, prepend=0.0) * 0.7 + noise * 0.25
        env = np.exp(-tt * 18)
        tone = np.sin(2 * np.pi * 175 * tt) * np.exp(-tt * 26)
        return (noise * env * 0.5 + tone * 0.35)[: len(tt)]

    def hat(open_h: bool = False) -> np.ndarray:
        dur = 0.12 if open_h else 0.055
        tt = np.arange(int(dur * sr)) / sr
        noise = rng.standard_normal(len(tt))
        noise = np.diff(noise, n=2, prepend=[0.0, 0.0])
        return noise * np.exp(-tt * (32 if not open_h else 14)) * 0.25

    def riser(dur: float) -> np.ndarray:
        tt = np.arange(int(dur * sr)) / sr
        noise = rng.standard_normal(len(tt))
        # moving band
        win = max(1, int(sr * 0.015))
        smooth = np.convolve(noise, np.ones(win) / win, mode="same")
        env = (tt / dur) ** 2.2
        sweep = np.sin(2 * np.pi * (80 * tt + (dur * tt ** 2) * 170)) * 0.12
        return (smooth * 1.8 + sweep) * env

    def impact() -> np.ndarray:
        dur = 1.2
        tt = np.arange(int(dur * sr)) / sr
        boom_f = 34 + 42 * np.exp(-tt * 7)
        boom = np.sin(2 * np.pi * np.cumsum(boom_f) / sr) * np.exp(-tt * 3.2)
        crash = np.diff(rng.standard_normal(len(tt)), prepend=0.0) * np.exp(-tt * 2.8) * 0.18
        return np.tanh((boom * 1.1 + crash) * 1.1)

    # chord progression in A minor: Am - F - C - G (4 bars cycle), 2 beats per chord? 16 bars total
    chords = [
        (45, [57, 60, 64, 69]),   # A minor
        (41, [53, 57, 60, 65]),   # F
        (48, [60, 64, 67, 72]),   # C
        (43, [55, 59, 62, 67]),   # G
    ]

    # --- pad / atmosphere (whole track) ---
    bar_len = 4 * BEAT
    for bar in range(int(DURATION / bar_len) + 1):
        t0 = bar * bar_len
        root_midi, chord = chords[bar % len(chords)]
        dur = bar_len + 0.15
        sig_l = np.zeros(int(dur * sr))
        sig_r = np.zeros(int(dur * sr))
        for j, m in enumerate(chord):
            f = note_hz(m)
            n1 = saw_note(f, dur, -6.0)
            n2 = saw_note(f, dur, 7.0)
            sig_l += n1 * 0.035 + n2 * 0.018
            sig_r += n2 * 0.035 + n1 * 0.018
        tt = np.arange(len(sig_l)) / sr
        env = np.clip(tt / 0.6, 0, 1) * np.clip((dur - tt) / 0.5, 0, 1)
        # brighter in features/finale, darker in intro
        bright = 0.65
        if t0 < MENU_T - 0.1:
            bright = 0.35
        if FEATURE_T <= t0 < ECO_T:
            bright = 0.85
        if t0 >= FINALE_T:
            bright = 1.0
        add(stereo, t0, sig_l * env, 0.15 * bright, pan=-0.55)
        add(stereo, t0, sig_r * env, 0.15 * bright, pan=0.55)

    # sustained sub drone intro until beat 8
    tt = np.arange(int(MENU_T * sr)) / sr
    sub = np.sin(2 * np.pi * note_hz(33) * tt) * 0.11
    sub *= np.clip(tt / 1.5, 0, 1) * np.clip((MENU_T - tt) / 0.4, 0, 1)
    add(stereo, 0, sub, 1.0, pan=0.0)

    # --- drums & bass from beat 8 ---
    beat_times = [i * BEAT for i in range(int(DURATION / BEAT) + 1)]
    for bi, bt in enumerate(beat_times):
        if bt < MENU_T - 0.01 or bt >= FADE_T:
            continue
        in_features = FEATURE_T <= bt < ECO_T
        in_eco = ECO_T <= bt < FINALE_T
        in_finale = bt >= FINALE_T
        # four-on-floor, half-time feel in eco breakdown
        if not in_eco or bi % 2 == 0:
            add(stereo, bt, kick(), 0.85 if not in_finale else 0.95, pan=0.0)
        if bi % 2 == 1 and bt >= MENU_T + 4 * BEAT:
            add(stereo, bt, snare(), 0.55 if not in_eco else 0.4, pan=0.05)
        # hats on 8th/16th
        steps = 4 if in_features or in_finale else 2
        for s in range(steps):
            ht = bt + s * BEAT / steps
            if ht >= FADE_T:
                break
            if s % 2 == 1 or (in_features and s == 2):
                add(stereo, ht, hat(open_h=(s == 2 and bi % 4 == 3)), 0.55 if s % 2 == 0 else 0.32, pan=(-0.25 if s % 2 else 0.25))
        # bass pulse 8th notes
        root_midi, _ = chords[int((bt / BEAT) / 4) % len(chords)]
        bass_f = note_hz(root_midi - 12)
        for s in range(2):
            bstart = bt + s * BEAT / 2
            if bstart >= FADE_T:
                break
            bdur = BEAT / 2 * 0.92
            ttb = np.arange(int(bdur * sr)) / sr
            bass = (np.sin(2 * np.pi * bass_f * ttb) * 0.55 + np.sin(2 * np.pi * bass_f * 2 * ttb) * 0.22 + np.sin(2 * np.pi * bass_f * 3 * ttb) * 0.1)
            # sidechain envelope
            sc = 0.55 + 0.45 * np.clip(ttb / 0.04, 0, 1) * np.exp(-ttb * 3.0)
            bass *= sc * np.clip((bdur - ttb) / 0.02, 0, 1)
            add(stereo, bstart, np.tanh(bass * 1.2), 0.30 if not in_eco else 0.24, pan=0.0)
            # offbeat octave pluck
        if in_features or in_finale or in_eco:
            # arp 16th notes
            root, chord = chords[int((bt / BEAT) / 4) % len(chords)]
            arp_notes = [chord[0] + 12, chord[1] + 12, chord[2] + 12, chord[3] + 12, chord[2] + 24, chord[3] + 12, chord[1] + 24, chord[0] + 24]
            for s in range(4):
                at = bt + s * BEAT / 4
                if at >= FADE_T:
                    break
                note = arp_notes[(bi * 4 + s) % len(arp_notes)]
                f = note_hz(note)
                add(stereo, at, pluck(f, 0.42), 0.17 if not in_eco else 0.12, pan=(-0.45 if (bi * 4 + s) % 2 == 0 else 0.45))

    # --- melodic lead / emotional motif in features and finale ---
    motif = [76, 79, 81, 79, 76, 72, 74, 76, 72, 74, 76, 79, 81, 83, 81, 79]
    for bi, bt in enumerate(beat_times):
        if not ((FEATURE_T <= bt < ECO_T) or (bt >= FINALE_T and bt < FADE_T)):
            continue
        if bi % 2 == 0:
            idx0 = int((bt - FEATURE_T) / (BEAT * 2)) % len(motif)
            for k in range(4):
                nt = bt + k * BEAT / 2
                if nt >= FADE_T:
                    break
                note = motif[(idx0 + k) % len(motif)] - 12
                sig = pluck(note_hz(note), 0.7)
                add(stereo, nt, sig, 0.20 if bt < ECO_T else 0.26, pan=math.sin(bi + k) * 0.3)

    # --- transitions: risers into section changes and impacts on section starts ---
    for cut, strength in [(MENU_T, 0.7), (FEATURE_T, 1.0), (ECO_T, 0.95), (FINALE_T, 1.0)]:
        add(stereo, cut - 2.2, riser(2.2), 0.32 * strength, pan=0.0)
        add(stereo, cut, impact(), 0.75 * strength, pan=0.0)
    # mini whooshes every feature card cut
    for i in range(1, len(FEATURES)):
        ct = FEATURE_T + i * FEATURE_LEN
        add(stereo, ct - 0.5, riser(0.5), 0.20, pan=(-0.2 if i % 2 else 0.2))
    # end riser + final impact
    add(stereo, FADE_T - 1.7, riser(1.7), 0.25, pan=0.0)
    add(stereo, FADE_T, impact(), 0.55, pan=0.0)

    # simple stereo delay/echo for space
    delay = int(BEAT * 0.75 * sr)
    wet = np.zeros_like(stereo)
    for ch in range(2):
        sig = stereo[ch]
        d1 = np.zeros_like(sig)
        d2 = np.zeros_like(sig)
        d1[delay:] = sig[:-delay]
        d2[delay * 2:] = sig[:-delay * 2]
        wet[ch] = d1 * 0.13 + d2 * 0.06
    stereo = stereo + wet[:, ::-1] * 0.6
    # gentle lowpass smoothing via simple moving average mixed
    k = np.ones(5) / 5
    stereo[0] = np.convolve(stereo[0], k, mode="same")
    stereo[1] = np.convolve(stereo[1], k, mode="same")

    # master fade in/out and soft clip
    fade_in = np.clip(t / 0.8, 0, 1)
    fade_out = np.clip((DURATION - t) / 1.4, 0, 1) ** 1.3
    stereo *= fade_in * fade_out
    stereo = np.tanh(stereo * 1.15) * 0.92
    peak = np.max(np.abs(stereo))
    if peak > 0:
        stereo = stereo / peak * 0.92
    pcm = (stereo.T * 32767).astype(np.int16)
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(2)
        wf.setsampwidth(2)
        wf.setframerate(sr)
        wf.writeframes(pcm.tobytes())
    print("audio saved:", path)


# ---------------------------------------------------------------------------
# Full render pipeline
# ---------------------------------------------------------------------------
def render_full():
    import imageio_ffmpeg

    print("synthesizing soundtrack...")
    synthesize_audio(OUT_WAV)
    ffmpeg = imageio_ffmpeg.get_ffmpeg_exe()
    cmd = [
        ffmpeg, "-y",
        "-f", "rawvideo", "-vcodec", "rawvideo",
        "-pix_fmt", "rgb24", "-s", f"{W}x{H}", "-r", str(FPS),
        "-i", "-",
        "-i", str(OUT_WAV),
        "-c:v", "libx264", "-preset", "medium", "-crf", "18",
        "-pix_fmt", "yuv420p", "-profile:v", "high", "-level", "4.2",
        "-c:a", "aac", "-b:a", "192k",
        "-shortest", "-movflags", "+faststart",
        str(OUT_MP4),
    ]
    print("encoding ->", OUT_MP4)
    proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    t0 = time.time()
    try:
        for i in range(FRAME_COUNT):
            t = i / FPS
            frame = render_frame(t)
            proc.stdin.write(frame.tobytes())
            if i % 30 == 0:
                elapsed = time.time() - t0
                fps = (i + 1) / max(elapsed, 1e-6)
                print(f"frame {i + 1}/{FRAME_COUNT}  t={t:5.2f}s  {fps:.2f} fps", flush=True)
    finally:
        if proc.stdin:
            proc.stdin.close()
        stderr = proc.stderr.read().decode("utf-8", "ignore") if proc.stderr else ""
        code = proc.wait()
    if code != 0:
        print(stderr[-4000:])
        raise SystemExit(f"ffmpeg failed with code {code}")
    print(f"done in {time.time() - t0:.1f}s -> {OUT_MP4}")
    render_poster()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--preview", action="store_true")
    ap.add_argument("--full", action="store_true")
    ap.add_argument("--audio-only", action="store_true")
    args = ap.parse_args()
    if args.audio_only:
        synthesize_audio(OUT_WAV)
        return
    if args.preview:
        times = [
            1.2, 2.8, 4.2,
            MENU_T + 1.0, MENU_T + 3.2,
            FEATURE_T + 0.7, FEATURE_T + FEATURE_LEN + 0.7,
            FEATURE_T + 2 * FEATURE_LEN + 0.7, FEATURE_T + 3 * FEATURE_LEN + 0.7,
            FEATURE_T + 4 * FEATURE_LEN + 0.7, FEATURE_T + 5 * FEATURE_LEN + 0.7,
            ECO_T + 2.2, FINALE_T + 2.4, FINALE_T + 4.2,
        ]
        render_preview(times, HERE / "preview")
        return
    if args.full:
        render_full()
        return
    ap.print_help()


if __name__ == "__main__":
    main()