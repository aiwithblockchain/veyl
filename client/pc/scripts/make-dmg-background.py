#!/usr/bin/env python3
"""生成 DMG 窗口背景图（1x 与 Retina @2x 两份同构图 PNG）。

只在改设计时手动运行一次；release-dmg.sh 直接使用提交进仓库的 PNG，不依赖 PIL。
设计画布 660×420 pt（Finder 窗口内容区），1x 直接 1 pt = 1 px 输出 660×420；
Retina 版按 2x 输出 1320×840。
与主客户端 `scripts/packaging/make-dmg-background.py`（fa32bdec）同一套画布、
配色、箭头与字号，只把产品名换成 veyl-cli。

Finder 不按 @2x 缩放：只放 1320×840 会被按 1320×840 pt 画，图标与文案错位，
所以两份必须同时产出、同时拷进 .background/。

用法：python3 client/pc/scripts/make-dmg-background.py
"""
from __future__ import annotations

import glob
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

# 设计坐标（pt）。图标中心 (170,178) / (490,178) 见 release-dmg.sh。
DESIGN_W, DESIGN_H = 660, 420

BG_TOP = (252, 251, 248)      # #FCFBF8
BG_BOTTOM = (245, 243, 238)   # #F5F3EE
INK = (20, 22, 28)            # #14161C
INK_3 = (110, 106, 98)        # #6E6A62
ACCENT = (246, 83, 123)       # #F6537B

OUT_DIR = Path(__file__).resolve().parent / "assets"
OUTPUTS = [
    (1, OUT_DIR / "dmg-background.png"),
    (2, OUT_DIR / "dmg-background@2x.png"),
]


def find_font(candidates: list[str]) -> str:
    for pattern in candidates:
        matches = sorted(glob.glob(pattern, recursive=True))
        if matches:
            return matches[0]
    raise SystemExit(f"找不到字体：{candidates}")


PINGFANG = find_font(
    [
        "/System/Library/AssetsV2/com_apple_MobileAsset_Font*/**/PingFang.ttc",
        "/System/Library/Fonts/PingFang.ttc",
    ]
)
SFNS = find_font(["/System/Library/Fonts/SFNS.ttf"])

# PingFang.ttc face 顺序：HK/MO/TC/SC × Regular/Medium/Semibold。
PINGFANG_SC_SEMIBOLD = 11
PINGFANG_SC_REGULAR = 3


def pingfang(size_px: int, semibold: bool = False) -> ImageFont.FreeTypeFont:
    return ImageFont.truetype(
        PINGFANG,
        size_px,
        index=PINGFANG_SC_SEMIBOLD if semibold else PINGFANG_SC_REGULAR,
    )


def sf(size_px: int, weight: bytes = b"Regular") -> ImageFont.FreeTypeFont:
    font = ImageFont.truetype(SFNS, size_px)
    try:
        font.set_variation_by_name(weight)
    except OSError:
        pass
    return font


def draw_centered(
    draw: ImageDraw.ImageDraw,
    width: int,
    y_center: int,
    text: str,
    font: ImageFont.FreeTypeFont,
    fill,
) -> None:
    box = draw.textbbox((0, 0), text, font=font)
    w = box[2] - box[0]
    h = box[3] - box[1]
    x = (width - w) / 2 - box[0]
    y = y_center - h / 2 - box[1]
    draw.text((x, y), text, font=font, fill=fill)


def draw_arrow(img: Image.Image, scale: int) -> None:
    """veyl-cli 图标中心 (170,178) → Applications 中心 (490,178)，箭头落在两者之间。"""
    width, height = DESIGN_W * scale, DESIGN_H * scale
    ss = 4
    layer = Image.new("RGBA", (width * ss, height * ss), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)

    # 起止与图标留白：图标半宽 64pt，veyl-cli 右缘 234pt、Applications 左缘 426pt。
    x0, x1 = 258 * scale, 398 * scale
    y = 178 * scale
    ctrl_x, ctrl_y = (x0 + x1) // 2, y - 22 * scale

    # 二次贝塞尔弧线，向上轻拱，避免死板直线。
    pts: list[tuple[float, float]] = []
    steps = 80
    for i in range(steps + 1):
        t = i / steps
        px = (1 - t) ** 2 * x0 + 2 * (1 - t) * t * ctrl_x + t**2 * (x1 - 12 * scale)
        py = (1 - t) ** 2 * y + 2 * (1 - t) * t * ctrl_y + t**2 * y
        pts.append((px * ss, py * ss))
    stroke = int(2.6 * scale) * ss
    d.line(pts, fill=INK_3 + (255,), width=stroke, joint="curve")
    r = stroke / 2
    d.ellipse((pts[0][0] - r, pts[0][1] - r, pts[0][0] + r, pts[0][1] + r), fill=INK_3 + (255,))

    # 箭头头部：粉点缀，指向 Applications。
    tip = (x1 * ss, y * ss)
    head = 11 * scale * ss
    wing = 7.5 * scale * ss
    d.polygon(
        [
            tip,
            (tip[0] - head, tip[1] - wing),
            (tip[0] - head * 0.78, tip[1]),
            (tip[0] - head, tip[1] + wing),
        ],
        fill=ACCENT + (255,),
    )

    layer = layer.resize((width, height), Image.LANCZOS)
    img.alpha_composite(layer)


def render(scale: int) -> Image.Image:
    width, height = DESIGN_W * scale, DESIGN_H * scale
    img = Image.new("RGBA", (width, height), (0, 0, 0, 0))
    # 极淡竖向暖色渐变，避免大面积纯白显得空。
    grad = ImageDraw.Draw(img)
    for row in range(height):
        t = row / (height - 1)
        color = tuple(round(BG_TOP[i] + (BG_BOTTOM[i] - BG_TOP[i]) * t) for i in range(3))
        grad.line([(0, row), (width, row)], fill=color + (255,))

    draw_arrow(img, scale)

    draw = ImageDraw.Draw(img)
    # 文字区 y≈300–392pt（与图标 178pt 中心留足间距）；中英各两行。
    draw_centered(
        draw,
        width,
        312 * scale,
        "将 veyl-cli 拖进「应用程序」文件夹",
        pingfang(24 * scale, semibold=True),
        INK,
    )
    draw_centered(
        draw,
        width,
        338 * scale,
        "Drag veyl-cli into the Applications folder",
        sf(14 * scale),
        INK_3,
    )
    draw_centered(
        draw,
        width,
        369 * scale,
        "安装后请从「应用程序」打开 veyl-cli",
        pingfang(round(11.5 * scale)),
        INK_3,
    )
    draw_centered(
        draw,
        width,
        385 * scale,
        "Then open veyl-cli from Applications",
        sf(round(11.5 * scale)),
        INK_3,
    )
    return img


def main() -> None:
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    for scale, out in OUTPUTS:
        img = render(scale)
        img.convert("RGB").save(out, "PNG", optimize=True)
        print(
            f"{out} ({DESIGN_W * scale}x{DESIGN_H * scale}, {out.stat().st_size // 1024} KiB)"
        )


if __name__ == "__main__":
    main()
