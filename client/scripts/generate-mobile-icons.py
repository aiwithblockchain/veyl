#!/usr/bin/env python3
"""从轻量客户端的图标母版重建 iOS / Android 图标集。

母版：client/pc/src-tauri/icons/source/app-icon.png
白色圆角方 + 球形标志占画布 64%，与轻量版 Mac 的桌面图标同源。

在此之前 iOS / Android 的图标是从 `veyl.png` 抠白底得到的（标志只占画布
50%，且抠底没抠干净，标志外沿留了一圈深灰残边）——桌面图标上看到的就是
那圈「黑圈」。这里一律回到上述母版重出。

iOS 用母版原样：tauri icon 按 --ios-color 把透明处补白，标志占 64%，
与轻量版 Mac 的图标一致。

Android 自适应图标的前景层有安全区限制：108dp 画布上内容不应超出中心
66dp 圆（半径 33dp），母版标志的最大半径是 35.3dp，直接当前景会被启动器
裁掉。所以前景层缩到标志占画布 50%（最大半径 27.6dp），并把母版里的白色
圆角方一并压到白底上。

`tauri icon` 只认输出目录，且直接指到项目的 icons/ 时会把整套图标写进
ios/ 子目录，所以这里一律先出到临时目录，再按 ios/、android/、顶层文件
三部分搬回，并同步到构建实际读取的 gen/ 下。

Usage: python3 client/scripts/generate-mobile-icons.py
"""

from pathlib import Path
import json
import math
import shutil
import subprocess
import tempfile

from PIL import Image, ImageChops

CLIENT = Path(__file__).resolve().parents[1]
ROOT = CLIENT.parent
MASTER = CLIENT / "pc" / "src-tauri" / "icons" / "source" / "app-icon.png"
WHITE = (255, 255, 255)

# 前景层里标志占 108dp 画布的比例，见模块说明里的安全区算法。
ANDROID_FG_BLOB = 0.50

# 品牌栏 / 关于页共用的应用内图标，尺寸与改动前一致。
IN_APP = CLIENT / "iOS" / "src" / "assets" / "app-icon.png"
IN_APP_SIZE = 192

GENERIC_SUFFIXES = (".png", ".icns", ".ico")

# 外沿一圈最暗亮度的合格线。标定：母版压到任意尺寸都量到 172~186，而抠底
# 留环的旧图在 1024/432/192 上都是 87~92，取 150 两边都有余量。
HALO_MIN = 150

# 生成结果落到各项目的 src-tauri/icons/，再按其中哪个子目录同步到构建读取的 gen/。
PROJECTS = [
    (
        CLIENT / "iOS",
        "ios",
        CLIENT / "iOS" / "src-tauri" / "gen" / "apple" / "Assets.xcassets" / "AppIcon.appiconset",
    ),
    (
        CLIENT / "Android",
        "android",
        CLIENT / "Android" / "src-tauri" / "gen" / "android" / "app" / "src" / "main" / "res",
    ),
]


def flattened(image: Image.Image) -> Image.Image:
    """把透明处压到白底，得到不透明图。"""
    base = Image.new("RGBA", image.size, WHITE + (255,))
    return Image.alpha_composite(base, image.convert("RGBA")).convert("RGB")


def sample(path_or_image, size: int = 256) -> Image.Image:
    image = Image.open(path_or_image) if not isinstance(path_or_image, Image.Image) else path_or_image
    return image.convert("RGB").resize((size, size), Image.LANCZOS)


def blob_ratio(image: Image.Image) -> float:
    """标志（饱和色区域）的包围盒占画布宽度的比例。"""
    image = sample(image)
    width, height = image.size
    pixels = image.load()
    left, right = width, -1
    for y in range(height):
        for x in range(width):
            r, g, b = pixels[x, y]
            if max(r, g, b) - min(r, g, b) > 100:
                left, right = min(left, x), max(right, x)
    if right < 0:
        raise SystemExit("error: 图里找不到标志（没有饱和色像素）")
    return (right - left + 1) / width


def halo_darkness(image: Image.Image) -> float:
    """标志外沿一圈（半径 1.0~1.25 倍）最暗像素的亮度。

    背景干净时接近白（>170）；抠底留下的深色残边会掉到 100 以下。
    """
    image = sample(image)
    width, height = image.size
    pixels = image.load()
    cx, cy = width / 2, height / 2
    radius = max(
        math.hypot(x - cx, y - cy)
        for y in range(height)
        for x in range(width)
        if max(pixels[x, y]) - min(pixels[x, y]) > 100
    )
    darkest = 255.0
    for y in range(height):
        for x in range(width):
            d = math.hypot(x - cx, y - cy)
            if radius < d <= radius * 1.25:
                r, g, b = pixels[x, y]
                darkest = min(darkest, 0.2126 * r + 0.7152 * g + 0.0722 * b)
    return darkest


def tauri_cli() -> str:
    local = ROOT / "node_modules" / ".bin" / "tauri"
    if local.exists():
        return str(local)
    found = shutil.which("tauri")
    if not found:
        raise SystemExit("error: 找不到 tauri CLI，先 npm install")
    return found


def sync_tree(source: Path, destination: Path) -> int:
    count = 0
    for path in sorted(source.rglob("*")):
        if path.is_file():
            target = destination / path.relative_to(source)
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path, target)
            count += 1
    return count


def main() -> int:
    if not MASTER.exists():
        raise SystemExit(f"error: 缺少图标母版 {MASTER}")

    master = Image.open(MASTER).convert("RGBA")
    flat = flattened(master)
    ratio = blob_ratio(flat)

    side = flat.size[0]
    fg_side = round(side * ANDROID_FG_BLOB / ratio)
    foreground = Image.new("RGB", (side, side), WHITE)
    foreground.paste(flat.resize((fg_side, fg_side), Image.LANCZOS), ((side - fg_side) // 2,) * 2)

    print(f"母版 {MASTER.relative_to(ROOT)}")
    print(f"  标志占画布 {ratio * 100:.1f}%")
    print(f"  Android 前景层缩到 {fg_side / side * 100:.1f}%（标志 {ANDROID_FG_BLOB * 100:.0f}%）")

    staging = Path(tempfile.mkdtemp(prefix="veyl-mobile-icons-"))
    try:
        flat.save(staging / "default.png", "PNG")
        foreground.save(staging / "android_fg.png", "PNG")
        manifest = staging / "manifest.json"
        manifest.write_text(
            json.dumps(
                {"default": "default.png", "bg_color": "#fff", "android_fg": "android_fg.png"},
                indent=2,
            )
            + "\n"
        )

        generated = staging / "out"
        subprocess.run(
            [tauri_cli(), "icon", str(manifest), "-o", str(generated)],
            cwd=CLIENT / "iOS",
            check=True,
            stdout=subprocess.DEVNULL,
        )

        for project, subdir, generated_dir in PROJECTS:
            icons = project / "src-tauri" / "icons"
            for name in ("ios", "android"):
                replace = icons / name
                if replace.exists():
                    shutil.rmtree(replace)
                shutil.copytree(generated / name, replace)
            for path in sorted(generated.iterdir()):
                if path.is_file() and path.suffix in GENERIC_SUFFIXES:
                    shutil.copyfile(path, icons / path.name)

            copied = sync_tree(icons / subdir, generated_dir)
            print(f"  {project.name}: {icons.relative_to(ROOT)} → {generated_dir.relative_to(ROOT)}（{copied} 个文件）")
    finally:
        shutil.rmtree(staging, ignore_errors=True)

    flat.resize((IN_APP_SIZE, IN_APP_SIZE), Image.LANCZOS).save(IN_APP, "PNG")
    print(f"  应用内图标 {IN_APP.relative_to(ROOT)} {IN_APP_SIZE}x{IN_APP_SIZE}")

    print("\n核对：")
    ios_icon = CLIENT / "iOS" / "src-tauri" / "icons" / "ios" / "AppIcon-512@2x.png"
    checks = [
        (ios_icon, ratio),
        (CLIENT / "iOS" / "src-tauri" / "gen" / "apple" / "Assets.xcassets" / "AppIcon.appiconset" / "AppIcon-512@2x.png", ratio),
        (CLIENT / "Android" / "src-tauri" / "icons" / "android" / "mipmap-xxxhdpi" / "ic_launcher_foreground.png", ANDROID_FG_BLOB),
        (CLIENT / "Android" / "src-tauri" / "gen" / "android" / "app" / "src" / "main" / "res" / "mipmap-xxxhdpi" / "ic_launcher_foreground.png", ANDROID_FG_BLOB),
        (IN_APP, ratio),
    ]
    ok = True
    for path, expected in checks:
        ratio_got = blob_ratio(path)
        dark = halo_darkness(path)
        image = Image.open(path)
        opaque = image.mode != "RGBA" or image.getchannel("A").getextrema() == (255, 255)
        good = abs(ratio_got - expected) < 0.02 and dark > HALO_MIN and opaque
        ok = ok and good
        print(
            f"  {'ok ' if good else 'BAD'} {path.relative_to(ROOT)}"
            f"  标志 {ratio_got * 100:.1f}%（期望 {expected * 100:.0f}%）"
            f"  外沿最暗 L={dark:.0f}  不透明={opaque}"
        )

    # iOS 图标就该和母版逐像素一样，这才叫「跟 Mac 是同一个」。
    same = ImageChops.difference(Image.open(ios_icon).convert("RGB"), flat).getbbox() is None
    ok = ok and same
    print(f"  {'ok ' if same else 'BAD'} iOS AppIcon-512@2x 与母版压白底逐像素一致：{same}")
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
