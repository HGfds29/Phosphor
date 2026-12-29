#!/usr/bin/env python3
"""校验 plugin-repo/ 官方 DLL 插件索引与插件文件是否符合 PUBLISHING.md 及客户端解析规则。

Phosphor 已停用 JSON 插件：索引只允许 .dll；若 plugin-src/<id>/manifest.json 存在，
也会校验其中声明的菜单、动作、热键、主题、依赖与 ID 冲突。

用法（在仓库根目录或任意目录执行）：
    python plugin-src/validate_plugins.py
"""

from __future__ import annotations

import hashlib
import json
import re
import struct
import sys
from pathlib import Path
from urllib.parse import urlparse

ROOT = Path(__file__).resolve().parent.parent
REPO_DIR = ROOT / "plugin-repo"
INDEX_FILE = REPO_DIR / "index.json"

ALLOWED_HOSTS = {
    "github.com",
    "raw.githubusercontent.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
}
SAFE_FILE_RE = re.compile(r"^[A-Za-z0-9_.-]+$")
HEX64_RE = re.compile(r"^[0-9a-f]{64}$")
HEX_COLOR_RE = re.compile(r"^#[0-9a-fA-F]{6}$")

BUILTIN_MODULES = {
    "music_spectrum", "spectrum", "music",
    "render3d", "3d", "render",
    "falling_sand", "sand",
    "hyperdrive", "warp", "star", "tunnel",
    "cyber_eye", "eye", "iris",
    "sysmon", "sys_monitor", "monitor",
    "matrix_rain", "matrix", "rain",
    "clock",
    "wireframe", "wire",
    "code_stream", "code", "binary",
    "neon_city", "city", "neon",
    "lenia", "nebula", "particles",
    "image_art", "image", "art", "picture",
    "split_view", "split", "multiview",
    "screensaver", "screensave",
}

BUILTIN_PROVIDERS = {
    "music_spectrum", "render3d", "falling_sand", "hyperdrive", "cyber_eye",
    "sysmon", "matrix_rain", "clock", "wireframe", "code_stream", "neon_city",
    "lenia", "image_art", "split_view", "screensaver", "achievements",
    "plugin_center", "server", "server_login", "server_logout", "leaderboard",
    "crash_report", "check_update", "palette_picker",
}

ONLINE_LOCKED_ACTIONS = {
    "plugin_center", "plugin_store", "leaderboard", "ranking", "crash_report",
    "crash", "server_login", "server_logout", "check_update",
}

PALETTES = {
    "neon-green", "green", "cyber", "cyberpunk", "lava", "aurora",
    "ice", "sunset", "violet", "gold",
    "荧光绿", "赛博青紫", "熔岩", "极光", "冰蓝", "日落", "紫罗兰", "黄金",
}

FALLBACK_BUILTIN_HOTKEYS = set("qwasdhjkl[]\\?cu")


def display_width(s: str) -> int:
    w = 0
    for ch in s:
        u = ord(ch)
        wide = (
            0x1100 <= u <= 0x115F
            or 0x2E80 <= u <= 0xA4CF
            or 0xAC00 <= u <= 0xD7A3
            or 0xF900 <= u <= 0xFAFF
            or 0xFE30 <= u <= 0xFE4F
            or 0xFF01 <= u <= 0xFF60
            or 0xFFE0 <= u <= 0xFFE6
            or 0x20000 <= u <= 0x3FFFD
        )
        w += 2 if wide else 1
    return w


def norm_deps(obj: dict, where: str, errors: list[str]) -> list[str]:
    out: list[str] = []
    for key in ("requires", "depends_on", "dependencies"):
        if key not in obj:
            continue
        v = obj[key]
        if isinstance(v, str):
            out.append(v)
        elif isinstance(v, list) and all(isinstance(x, str) for x in v):
            out.extend(v)
        else:
            errors.append(f"{where}: {key} 必须是字符串或字符串数组")
    return out


def validate_action(act, where: str, is_dll: bool, errors: list[str]) -> None:
    if not isinstance(act, dict):
        errors.append(f"{where}: action 必须是对象")
        return
    ty = str(act.get("type", "")).strip().lower()
    if ty in ONLINE_LOCKED_ACTIONS:
        errors.append(f"{where}: 使用了被锁定的在线动作 {ty}")
        return
    if ty == "builtin":
        mod = str(act.get("module", "")).strip().lower()
        if mod not in BUILTIN_MODULES:
            errors.append(f"{where}: 未知内置模块 module={mod!r}")
    elif ty == "text":
        if not isinstance(act.get("content"), str):
            errors.append(f"{where}: text 动作缺少字符串 content")
    elif ty == "command":
        if not str(act.get("command", "")).strip():
            errors.append(f"{where}: command 动作缺少非空 command")
    elif ty == "url":
        u = str(act.get("url", ""))
        if not (u.startswith("http://") or u.startswith("https://") or u.startswith("mailto:")):
            errors.append(f"{where}: url 必须以 http:// / https:// / mailto: 开头")
    elif ty in ("achievements", "badges"):
        pass
    elif ty in ("dll", "dll_module"):
        if not is_dll:
            errors.append(f"{where}: manifest 未绑定 DLL，不能使用 {ty} 动作")
        if not str(act.get("id", "")).strip():
            errors.append(f"{where}: {ty} 动作缺少 id")
    else:
        errors.append(f"{where}: 未知 action.type={ty!r}")


def validate_hotkey(hk: dict, where: str, is_dll: bool, errors: list[str]) -> None:
    raw = str(hk.get("key", "")).strip().lower()
    ok = raw in ("space", "enter", "tab", "backspace")
    if not ok and raw.startswith("f") and raw[1:].isdigit():
        n = int(raw[1:])
        ok = 1 <= n <= 12 and raw == f"f{n}"
    if not ok:
        ok = len(raw) == 1 and 33 <= ord(raw) <= 126
    if not ok:
        errors.append(f"{where}: 不支持的热键 {raw!r}")
    if raw in FALLBACK_BUILTIN_HOTKEYS:
        errors.append(f"{where}: 热键 {raw!r} 会抢占主菜单自带按键")
    validate_action(hk.get("action"), f"{where}.action", is_dll, errors)


def validate_manifest(m: dict, label: str, is_dll: bool, seen_item_ids: set[str], plugin_ids: set[str], errors: list[str]) -> None:
    if m.get("schema", 1) > 1:
        errors.append(f"{label}: schema 高于 1")
    if "theme" in m:
        theme = m["theme"]
        if not isinstance(theme, dict):
            errors.append(f"{label}: theme 必须是对象")
        else:
            colors = theme.get("colors")
            if isinstance(colors, list) and colors:
                if not (2 <= len(colors) <= 8 and all(isinstance(c, str) and HEX_COLOR_RE.match(c) for c in colors)):
                    errors.append(f"{label}: theme.colors 必须是 2~8 个 #RRGGBB")
            pal = theme.get("palette")
            if isinstance(pal, str) and pal.strip() and pal.strip() not in PALETTES:
                errors.append(f"{label}: 未知内置配色 theme.palette={pal!r}")
            banner = theme.get("banner")
            if isinstance(banner, str) and banner.strip():
                lines = banner.strip("\n").splitlines()
                max_w = max(display_width(l.rstrip()) for l in lines)
                if max_w > 54:
                    errors.append(f"{label}: banner 最大显示宽度 {max_w} 超过建议的 54 列")
    for i, item in enumerate(m.get("items", [])):
        where = f"{label}.items[{i}]"
        if not str(item.get("name", "")).strip():
            errors.append(f"{where}: 缺少 name")
        cat = str(item.get("category", "插件")).strip() or "插件"
        if cat == "在线服务":
            errors.append(f"{where}: 不能向「在线服务」添加条目")
        norm_deps(item, where, errors)
        validate_action(item.get("action"), where, is_dll, errors)
        iid = item.get("id")
        if isinstance(iid, str) and iid.strip():
            lid = iid.strip().lower()
            if lid in BUILTIN_PROVIDERS:
                errors.append(f"{where}: 条目 id「{lid}」与内置模块 id 冲突（客户端加载时会拒绝）")
            if lid in seen_item_ids:
                errors.append(f"{where}: 条目 id「{lid}」重复")
            if lid in plugin_ids and lid != str(m.get("id", "")).lower():
                errors.append(f"{where}: 条目 id「{lid}」与其他插件 id 冲突")
            seen_item_ids.add(lid)
    for i, hk in enumerate(m.get("hotkeys", [])):
        validate_hotkey(hk, f"{label}.hotkeys[{i}]", is_dll, errors)


def main() -> int:
    index = json.loads(INDEX_FILE.read_text(encoding="utf-8"))
    entries = index.get("plugins")
    if not isinstance(entries, list):
        print("index.json 缺少 plugins 数组")
        return 1

    errors: list[str] = []
    plugin_ids: set[str] = set()
    seen_item_ids: set[str] = set()
    manifests: list[tuple[str, dict, bool]] = []

    for i, e in enumerate(entries):
        label = f"index.plugins[{i}]({e.get('id', '?')})"
        for key in ("id", "name", "version", "file", "url"):
            if not str(e.get(key, "")).strip():
                errors.append(f"{label}: 缺少 {key}")
        pid = str(e.get("id", ""))
        if pid in plugin_ids:
            errors.append(f"{label}: 插件 id 重复")
        plugin_ids.add(pid)

        fname = str(e.get("file", ""))
        if len(fname) > 80 or ".." in fname or "/" in fname or "\\" in fname or fname.startswith(".") or not SAFE_FILE_RE.match(fname):
            errors.append(f"{label}: 文件名不安全 {fname!r}")
        if not fname.endswith(".dll"):
            errors.append(f"{label}: 文件扩展名只能是 .dll（JSON 插件已停用）")

        url = urlparse(str(e.get("url", "")))
        if url.scheme != "https" or (url.hostname or "") not in ALLOWED_HOSTS:
            errors.append(f"{label}: url 域名不在白名单 {e.get('url')}")
        if not (url.path.endswith(".dll") or "/releases/download/" in url.path):
            errors.append(f"{label}: url 路径需以 .dll 结尾或包含 /releases/download/")

        local = REPO_DIR / fname
        if not local.exists():
            errors.append(f"{label}: 本地文件不存在 {local}")
            continue
        data = local.read_bytes()
        if len(data) > 20 * 1024 * 1024:
            errors.append(f"{label}: 文件大小超过 20 MB（{len(data)} 字节）")
        sha = hashlib.sha256(data).hexdigest()
        idx_sha = str(e.get("sha256", ""))
        if not HEX64_RE.match(idx_sha):
            errors.append(f"{label}: index.sha256 不是 64 位小写十六进制")
        elif idx_sha != sha:
            errors.append(f"{label}: sha256 不一致（index={idx_sha} 实际={sha}）")

        if data[:2] != b"MZ":
            errors.append(f"{label}: DLL 缺少 MZ 头")
        elif len(data) >= 0x40:
            pe_off = struct.unpack_from("<I", data, 0x3C)[0]
            if data[pe_off:pe_off + 4] != b"PE\0\0":
                errors.append(f"{label}: PE 签名无效")
            else:
                machine = struct.unpack_from("<H", data, pe_off + 4)[0]
                if machine != 0x8664:
                    errors.append(f"{label}: DLL 不是 x64 架构（Machine=0x{machine:04x}）")

        source_manifest = ROOT / "plugin-src" / pid / "manifest.json"
        if source_manifest.exists():
            try:
                obj = json.loads(source_manifest.read_text(encoding="utf-8"))
            except Exception as exc:
                errors.append(f"{label}: 源码 manifest 解析失败：{exc}")
                continue
            if not isinstance(obj, dict):
                errors.append(f"{label}: 源码 manifest 顶层必须是对象")
                continue
            if obj.get("id") and obj["id"] != pid:
                errors.append(f"{label}: manifest id={obj['id']!r} 与索引 id={pid!r} 不一致")
            if obj.get("version") and obj["version"] != e.get("version"):
                errors.append(f"{label}: manifest version={obj.get('version')} 与索引 version={e.get('version')} 不一致")
            manifests.append((label, obj, True))

    for label, obj, is_dll in manifests:
        norm_deps(obj, label, errors)
        validate_manifest(obj, label, is_dll, seen_item_ids, plugin_ids, errors)

    if errors:
        print(f"校验失败，共 {len(errors)} 个问题：")
        for err in errors:
            print("  ✗", err)
        return 1
    print(f"校验通过：{len(entries)} 个官方 DLL 插件（{len(plugin_ids)} 个插件 ID，{len(seen_item_ids)} 个唯一模块 ID），SHA-256、PE 头、字段、依赖与动作全部合规。")
    return 0


if __name__ == "__main__":
    sys.exit(main())
