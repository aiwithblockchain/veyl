#!/usr/bin/env bash
#
# 用法：
#   bash scripts/packaging/build-dmg.sh                 完整流程（签名 + 公证）
#   bash scripts/packaging/build-dmg.sh --skip-notarize 本地快速出包（ad-hoc 或自签，不公证）
#
# 前置：
#   macOS、node/npm、cargo、Xcode Command Line Tools
#   rustup target add x86_64-apple-darwin（universal 构建需要）
#   签名证书与公证 profile 已内置默认值（见 lib/sign-macos.sh），开箱即用；
#   需要换证书/换 profile 时用同名环境变量覆盖。本机没有证书时只能 --skip-notarize。
#
# 产物：build/packages/Veyl-<version>.dmg
# 日志：build/logs/build-dmg-<timestamp>.log

set -euo pipefail

# 限制并行 rustc：默认 4（约本机性能核数），可用同名环境变量显式覆盖。
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
# 默认工具链 1.97.1 编坏 proc-macro，正式包固定 1.100.1；显式设置时保留。
export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-1.100.1}"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lib"

SKIP_NOTARIZE=0
for arg in "$@"; do
  case "$arg" in
    --skip-notarize) SKIP_NOTARIZE=1 ;;
    -h|--help)
      sed -n '2,14p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *) printf '错误：未知参数 %s\n' "$arg" >&2; exit 2 ;;
  esac
done

die() {
  printf '错误：%s\n' "$*" >&2
  exit 1
}

[ "$(uname -s)" = "Darwin" ] || die "build-dmg.sh 只能在 macOS 上运行"

BUILD_DIR="$ROOT/build"
PACKAGES_DIR="$BUILD_DIR/packages"
LOGS_DIR="$BUILD_DIR/logs"
mkdir -p "$PACKAGES_DIR" "$LOGS_DIR"
LOG="$LOGS_DIR/build-dmg-$(date +%Y%m%d-%H%M%S).log"
exec > >(tee -a "$LOG") 2>&1

printf '== Veyl macOS 打包 ==\n'
printf '仓库：%s\n' "$ROOT"
printf '日志：%s\n' "$LOG"

for tool in node npm cargo lipo codesign hdiutil ditto xcrun python3 shasum; do
  command -v "$tool" >/dev/null 2>&1 || die "缺少命令：$tool"
done

VERSION="$(python3 - "$ROOT/package.json" <<'PY'
import json, sys
print(json.load(open(sys.argv[1], encoding="utf-8"))["version"])
PY
)"
PRODUCT="$(python3 - "$ROOT/src-tauri/tauri.conf.json" <<'PY'
import json, sys
print(json.load(open(sys.argv[1], encoding="utf-8"))["productName"])
PY
)"
[ -n "$VERSION" ] || die "读取版本号失败"
[ -n "$PRODUCT" ] || die "读取 productName 失败"
printf '版本：%s\n产品名：%s\n' "$VERSION" "$PRODUCT"

if ! rustup target list --installed 2>/dev/null | grep -qx 'x86_64-apple-darwin'; then
  die "缺少 x86_64-apple-darwin 目标，请先执行：rustup target add x86_64-apple-darwin"
fi

# shellcheck source=lib/sign-macos.sh
source "$LIB_DIR/sign-macos.sh"

printf '\n签名环境：\n'
describe_signing_env

if [ "$SKIP_NOTARIZE" -eq 0 ]; then
  if [ "$(signing_identity)" = "-" ]; then
    printf '\n' >&2
    die "本机钥匙串里没有 Developer ID 证书，无法公证。本地验证可以加 --skip-notarize"
  fi
  if ! has_notary_credentials; then
    printf '\n' >&2
    die "缺少 VEYL_NOTARY_PROFILE（xcrun notarytool store-credentials 保存的 profile 名）"
  fi
else
  printf '\n--skip-notarize：只签名，不公证\n'
fi

printf '\n[0/9] 规则数据与图标\n'
# 规则数据不入库：有归档就校验，没有就现场拉取并打包。
if compgen -G "$ROOT/src-tauri/resources/rules/veyl-rules-*.tar.zst" >/dev/null; then
  (cd "$ROOT" && node scripts/rules/verify-rules.mjs --required)
else
  (cd "$ROOT" && node scripts/rules/fetch-rules.mjs)
fi

ICON_SOURCE="$ROOT/veyl.png"
ICON_ICNS="$ROOT/src-tauri/icons/icon.icns"
if [ ! -f "$ICON_ICNS" ]; then
  printf '警告：找不到 src-tauri/icons/icon.icns，先跑 npm run icons\n' >&2
elif [ -f "$ICON_SOURCE" ] && [ "$ICON_SOURCE" -nt "$ICON_ICNS" ]; then
  printf '警告：icon.icns 比 veyl.png 旧，建议先跑 npm run icons（本次仍用现有图标打包）\n' >&2
else
  printf '  图标不早于源图\n'
fi

printf '\n[1/9] 构建前端\n'
(cd "$ROOT" && npm run build)

printf '\n[2/9] 构建 universal .app\n'

# 正式包必须带安全时间戳（嵌套的运行时也一起算）。开发脚本会设
# VEYL_SIGN_TIMESTAMP=0，那是给开发证书用的；这个变量留在环境里会让正式包
# 静默失去时间戳，所以这里强制改回来——必须在签名运行时之前生效。
if [ -n "${VEYL_DEV_ID_APP:-}" ]; then
  if [ "${VEYL_SIGN_TIMESTAMP:-1}" = "0" ]; then
    printf '警告：忽略残留的 VEYL_SIGN_TIMESTAMP=0，正式包强制带安全时间戳\n' >&2
  fi
  export VEYL_SIGN_TIMESTAMP=1
fi

# 两样东西必须已经在仓库里，否则打出来的包 TUN 用不了。在这里失败，
# 而不是让用户装完才发现——也省得白等一轮构建。
RUNTIME_SRC="$ROOT/src-tauri/resources/runtime/sing-box"
[ -f "$RUNTIME_SRC" ] || die "缺少运行时：$RUNTIME_SRC
  先执行：node scripts/runtime/fetch-runtime.mjs
  TUN 的特权 helper 只执行随包那一份（用户目录里的二进制以 root 执行是提权漏洞）。"

# **签名必须先于构建**：build.rs 把运行时**签名后**的 sha256 编进主程序和 helper，
# 安装时按这个值校验随包副本。组装完再签会改字节，哈希必然对不上，
# 全新安装就会一直回退到 GitHub 下载。
prepare_bundled_runtime "$RUNTIME_SRC" || die "签名随包运行时失败：$RUNTIME_SRC"

# fetch-rules.mjs 的产物是归档，manifest.json 在归档**里面**——不要在这里找它。
RULES_ARCHIVE="$(ls "$ROOT"/src-tauri/resources/rules/veyl-rules-*.tar.zst 2>/dev/null | head -1)"
[ -n "$RULES_ARCHIVE" ] || die "缺少规则归档：src-tauri/resources/rules/veyl-rules-*.tar.zst
  先执行：npm run rules:fetch
  特权 helper 会自己解开这个归档、校验后放到自己拥有的目录；
  缺了它，带分流的 TUN 起不来。"

# Tauri 的 universal 打包只对主二进制做 lipo，crate 里其它 [[bin]] 不会被构建，
# 但打包阶段仍要求它们在 universal 目录里存在。这里提前补齐，打包后再删掉，
# 保证发布包里不带开发用工具。
EXTRA_BINS="$(python3 - "$ROOT/src-tauri/Cargo.toml" <<'PY'
import re, sys

names = []
in_bin = False
with open(sys.argv[1], encoding="utf-8") as fh:
    for line in fh:
        stripped = line.strip()
        if stripped.startswith("["):
            in_bin = stripped == "[[bin]]"
            continue
        if in_bin:
            match = re.match(r'name\s*=\s*"([^"]+)"', stripped)
            if match:
                names.append(match.group(1))
print(" ".join(names))
PY
)"

if [ -n "$EXTRA_BINS" ]; then
  printf '  辅助二进制：%s\n' "$EXTRA_BINS"
  for extra_bin in $EXTRA_BINS; do
    # 自测二进制需要可选 feature（`runtime-selftest`），发布包不构建、不携带。
    if [ "$extra_bin" = "veyl-runtime-selftest" ]; then
      continue
    fi
    for arch in aarch64-apple-darwin x86_64-apple-darwin; do
      (cd "$ROOT/src-tauri" && cargo build --release --bin "$extra_bin" --target "$arch")
    done
    mkdir -p "$ROOT/src-tauri/target/universal-apple-darwin/release"
    lipo -create \
      "$ROOT/src-tauri/target/aarch64-apple-darwin/release/$extra_bin" \
      "$ROOT/src-tauri/target/x86_64-apple-darwin/release/$extra_bin" \
      -output "$ROOT/src-tauri/target/universal-apple-darwin/release/$extra_bin"
  done
fi

(cd "$ROOT" && npm run tauri -- build --target universal-apple-darwin --bundles app)

APP_PATH="$ROOT/src-tauri/target/universal-apple-darwin/release/bundle/macos/$PRODUCT.app"
[ -d "$APP_PATH" ] || die "找不到构建产物：$APP_PATH"

for extra_bin in $EXTRA_BINS; do
  # veyl-helper 是 TUN 的特权助手，必须留在包里；其余 [[bin]] 是本机开发工具。
  if [ "$extra_bin" = "veyl-helper" ]; then
    continue
  fi
  rm -f "$APP_PATH/Contents/MacOS/$extra_bin"
done

# Tauri 不会把 [[bin]] 放进包（没有 externalBin 配置），这里显式安装 helper。
# 它要和主程序同一个签名身份，否则 SMAppService 注册会失败。
HELPER_SRC="$ROOT/src-tauri/target/universal-apple-darwin/release/veyl-helper"
if [ -f "$HELPER_SRC" ]; then
  mkdir -p "$APP_PATH/Contents/MacOS"
  cp "$HELPER_SRC" "$APP_PATH/Contents/MacOS/veyl-helper"
  chmod 755 "$APP_PATH/Contents/MacOS/veyl-helper"
  printf '  已安装特权助手：Contents/MacOS/veyl-helper\n'
else
  die "缺少 universal 的 veyl-helper，无法打包 TUN 特权助手"
fi

# 代理看门狗：和 helper 一样由脚本装进 Contents/MacOS/，随后由 sign_app 的
# 嵌套文件签名统一签名。漏了它，崩溃后的自动还原在真机上不可用。
GUARD_SRC="$ROOT/src-tauri/target/universal-apple-darwin/release/veyl-proxy-guard"
if [ -f "$GUARD_SRC" ]; then
  mkdir -p "$APP_PATH/Contents/MacOS"
  cp "$GUARD_SRC" "$APP_PATH/Contents/MacOS/veyl-proxy-guard"
  chmod 755 "$APP_PATH/Contents/MacOS/veyl-proxy-guard"
  printf '  已安装代理看门狗：Contents/MacOS/veyl-proxy-guard\n'
else
  die "缺少 universal 的 veyl-proxy-guard，无法打包代理看门狗"
fi

# 看门狗用用户级 LaunchAgent（SMAppService.agent）：plist 必须在包内，
# 不能在运行时写进 ~/Library/LaunchAgents，否则系统会按开发者证书名归因。
LAUNCH_AGENTS_SRC="$ROOT/src-tauri/resources/launchd/com.veyl.proxyguard.plist"
[ -f "$LAUNCH_AGENTS_SRC" ] || die "缺少 $LAUNCH_AGENTS_SRC"
mkdir -p "$APP_PATH/Contents/Library/LaunchAgents"
cp "$LAUNCH_AGENTS_SRC" "$APP_PATH/Contents/Library/LaunchAgents/com.veyl.proxyguard.plist"
printf '  已安装 LaunchAgent plist：com.veyl.proxyguard.plist\n'

# SMAppService 只认 Contents/Library/LaunchDaemons/ 下的 plist。
LAUNCHD_SRC="$ROOT/src-tauri/resources/launchd/com.veyl.helper.plist"
[ -f "$LAUNCHD_SRC" ] || die "缺少 $LAUNCHD_SRC"
mkdir -p "$APP_PATH/Contents/Library/LaunchDaemons"
cp "$LAUNCHD_SRC" "$APP_PATH/Contents/Library/LaunchDaemons/com.veyl.helper.plist"
printf '  已安装 LaunchDaemon plist：com.veyl.helper.plist\n'

# 运行时必须随包：helper 只从自己签名过的 bundle 里取 sing-box 再以 root 执行。
# 放用户目录、从网上下载的二进制以 root 执行，是提权漏洞。
RUNTIME_SRC="$ROOT/src-tauri/resources/runtime/sing-box"
if [ -f "$RUNTIME_SRC" ]; then
  mkdir -p "$APP_PATH/Contents/Resources/runtime"
  cp "$RUNTIME_SRC" "$APP_PATH/Contents/Resources/runtime/sing-box"
  chmod 755 "$APP_PATH/Contents/Resources/runtime/sing-box"
  # 包里那份必须与构建时被哈希的源文件逐字节相同，否则哈希断言一定失败。
  cmp -s "$RUNTIME_SRC" "$APP_PATH/Contents/Resources/runtime/sing-box" \
    || die "包内运行时与签名后的源文件不一致：$RUNTIME_SRC"
  printf '  已安装运行时：Contents/Resources/runtime/sing-box\n'
else
  die "缺少运行时：$RUNTIME_SRC
  TUN 的特权 helper 只执行随包那一份（用户目录里的二进制以 root 执行是提权漏洞），
  所以没有它就打不出可用的包。把对应版本的 sing-box 放到这个位置再重试。
  哈希由 src-tauri/build.rs 编译进 helper，换了二进制必须重新构建。"
fi

BUNDLED_ICON="$APP_PATH/Contents/Resources/icon.icns"
if [ -f "$BUNDLED_ICON" ]; then
  if [ -f "$ICON_ICNS" ] && ! cmp -s "$BUNDLED_ICON" "$ICON_ICNS"; then
    printf '警告：产物里的 icon.icns 与 src-tauri/icons/icon.icns 不一致\n' >&2
  else
    printf '  产物图标与仓库图标一致\n'
  fi
else
  printf '警告：产物里没有 Contents/Resources/icon.icns\n' >&2
fi

printf '\n[3/9] 校验 universal 二进制\n'
BINARY="$APP_PATH/Contents/MacOS/$PRODUCT"
[ -f "$BINARY" ] || die "找不到可执行文件：$BINARY"
ARCHS="$(lipo -archs "$BINARY")"
printf '  lipo -archs: %s\n' "$ARCHS"
case "$ARCHS" in
  *arm64*x86_64*|*x86_64*arm64*) ;;
  *) die "不是 universal 二进制（需要 arm64 与 x86_64）：$ARCHS" ;;
esac

printf '\n[3.5/9] 校验包内资源落点\n'
# helper 运行时只从这两个路径取资源。它们是 Tauri 对 resources 映射的**推断结果**，
# 猜错的话带分流的 TUN 会全部 rule_set_missing。所以在签名之前就断言，
# 让路径猜测失败暴露在构建阶段，而不是等用户装上、连不上。
RUNTIME_IN_APP="$APP_PATH/Contents/Resources/runtime/sing-box"
[ -f "$RUNTIME_IN_APP" ] || die "包内缺少运行时：$RUNTIME_IN_APP"

RULES_IN_APP_DIR="$APP_PATH/Contents/Resources/resources/rules"
[ -d "$RULES_IN_APP_DIR" ] || die "包内缺少规则目录：$RULES_IN_APP_DIR"

RULES_IN_APP_COUNT="$(find "$RULES_IN_APP_DIR" -maxdepth 1 -name 'veyl-rules-*.tar.zst' | wc -l | tr -d ' ')"
[ "$RULES_IN_APP_COUNT" = "1" ] || die "包内规则归档应当恰好一个，实际 $RULES_IN_APP_COUNT 个：$RULES_IN_APP_DIR"

RULES_IN_APP="$(find "$RULES_IN_APP_DIR" -maxdepth 1 -name 'veyl-rules-*.tar.zst' -print -quit)"
SRC_SHA="$(shasum -a 256 "$RULES_ARCHIVE" | awk '{print $1}')"
APP_SHA="$(shasum -a 256 "$RULES_IN_APP" | awk '{print $1}')"
[ "$SRC_SHA" = "$APP_SHA" ] || die "包内规则归档与源归档哈希不一致
  源   $SRC_SHA
  包内 $APP_SHA"
printf '  运行时与规则归档落点正确\n'

printf '\n[4/9] 签名嵌套 Mach-O 与 App\n'
# `sign_app` 内部已断言：包内运行时签名有效、identifier 是 `sing-box`、
# 签名身份与当前证书一致。macOS 的运行时判定用的是验签，不是编译期哈希。
sign_app "$APP_PATH"

printf '\n[5/9] 校验签名\n'
codesign --verify --deep --strict --verbose=2 "$APP_PATH"

if [ "$SKIP_NOTARIZE" -eq 0 ]; then
  printf '\n[6/9] 公证 App 并 staple\n'
  notarize_app "$APP_PATH"
else
  printf '\n[6/9] 跳过公证（--skip-notarize）\n'
fi

printf '\n[7/9] 制作 DMG\n'
STAGE="$BUILD_DIR/dmg-stage"
DMG="$PACKAGES_DIR/$PRODUCT-$VERSION.dmg"
RW_DMG="$BUILD_DIR/veyl-rw.dmg"
VOL_NAME="$PRODUCT $VERSION"
BG_SRC="$ROOT/scripts/packaging/assets/dmg-background.png"
BG_SRC_2X="$ROOT/scripts/packaging/assets/dmg-background@2x.png"
FINDER_SCRIPT="$BUILD_DIR/dmg-finder.applescript"
MOUNT_POINT=""
ATTACHED=0

cleanup_dmg_build() {
  local status=$?
  if [ "$ATTACHED" -eq 1 ] && [ -n "$MOUNT_POINT" ]; then
    sync || true
    local i
    for i in 1 2 3 4 5; do
      hdiutil detach "$MOUNT_POINT" >/dev/null 2>&1 && break
      sleep 1
    done
    if mount | grep -qF "on $MOUNT_POINT "; then
      printf '警告：临时 DMG 仍挂载在 %s，请手动执行 hdiutil detach\n' "$MOUNT_POINT" >&2
    fi
    ATTACHED=0
  fi
  rm -f "$RW_DMG" "$FINDER_SCRIPT"
  rm -rf "$STAGE"
  return "$status"
}
trap cleanup_dmg_build EXIT
trap 'exit 130' INT TERM

rm -rf "$STAGE"
mkdir -p "$STAGE"
ditto "$APP_PATH" "$STAGE/$PRODUCT.app"
ln -s /Applications "$STAGE/Applications"
HAS_BG=0
if [ -f "$BG_SRC" ]; then
  mkdir -p "$STAGE/.background"
  cp "$BG_SRC" "$STAGE/.background/background.png"
  if [ -f "$BG_SRC_2X" ]; then
    cp "$BG_SRC_2X" "$STAGE/.background/background@2x.png"
  fi
  HAS_BG=1
else
  printf '警告：找不到 DMG 背景图 %s，将产出无背景引导的 DMG\n' "$BG_SRC" >&2
fi

rm -f "$DMG" "$RW_DMG"
hdiutil create -volname "$VOL_NAME" -srcfolder "$STAGE" -ov -format UDRW "$RW_DMG" >/dev/null
rm -rf "$STAGE"

ATTACH_OUT="$(hdiutil attach -readwrite -noverify -noautoopen "$RW_DMG")"
MOUNT_POINT="$(printf '%s\n' "$ATTACH_OUT" | awk -F'\t' '$NF ~ /^\/Volumes\// {print $NF}' | tail -n 1)"
if [ -z "$MOUNT_POINT" ] || [ ! -d "$MOUNT_POINT" ]; then
  die "无法挂载临时 DMG：$RW_DMG"
fi
ATTACHED=1
VOL_MOUNTED="$(basename "$MOUNT_POINT")"

# Finder 窗口：bounds 含约 28pt 标题栏，660×448 → 内容区 660×420；背景图 1x 就是 660×420
# （@2x 只给 Retina 清晰度），Finder 不缩放、按 1px=1pt 渲染。
# 图标坐标是内容区坐标（实测 position 即图标中心）：Veyl (170,178) → Applications (490,178)，
# 与背景图箭头（x 258–398pt，y 178pt）配合；图标上移给标签与主标题留约 24pt 呼吸。背景图在隐藏目录 .background 下。
if [ "$HAS_BG" -eq 1 ]; then
  BG_MOUNT_PATH="$MOUNT_POINT/.background/background.png"
else
  BG_MOUNT_PATH="-"
fi
# 首次控制 Finder 会弹 TCC 授权框并卡住；macOS 没有 timeout 命令，后台跑 + 轮询 + kill。
FINDER_TIMEOUT=18
cat > "$FINDER_SCRIPT" <<'APPLESCRIPT'
on run argv
  set volName to item 1 of argv
  set appName to item 2 of argv
  set bgPath to item 3 of argv
  tell application "Finder"
    tell disk volName
      open
      tell container window
        set current view to icon view
        set toolbar visible to false
        set statusbar visible to false
        set bounds to {200, 120, 860, 568}
      end tell
      set vo to icon view options of container window
      set arrangement of vo to not arranged
      set icon size of vo to 128
      if bgPath is not "-" then
        set background picture of vo to (POSIX file bgPath as alias)
      end if
      set position of item appName of container window to {170, 178}
      set position of item "Applications" of container window to {490, 178}
      update without registering applications
      delay 1
      close
    end tell
  end tell
end run
APPLESCRIPT
osascript "$FINDER_SCRIPT" "$VOL_MOUNTED" "$PRODUCT.app" "$BG_MOUNT_PATH" &
FINDER_PID=$!
FINDER_WAITED=0
FINDER_RC=0
while kill -0 "$FINDER_PID" 2>/dev/null; do
  if [ "$FINDER_WAITED" -ge "$FINDER_TIMEOUT" ]; then
    kill "$FINDER_PID" 2>/dev/null || true
    sleep 1
    kill -9 "$FINDER_PID" 2>/dev/null || true
    wait "$FINDER_PID" 2>/dev/null || true
    FINDER_RC=124
    printf '警告：Finder 布局脚本超时（%ss，可能卡在「控制 Finder」授权框），DMG 将不带窗口布局与背景图\n' "$FINDER_TIMEOUT" >&2
    break
  fi
  sleep 1
  FINDER_WAITED=$((FINDER_WAITED + 1))
done
if [ "$FINDER_RC" -eq 0 ] && ! wait "$FINDER_PID" 2>/dev/null; then
  FINDER_RC=1
  printf '警告：Finder 布局脚本失败（可能没有自动化权限），DMG 将不带窗口布局与背景图\n' >&2
fi
rm -f "$FINDER_SCRIPT"

sync
for i in 1 2 3 4 5; do
  hdiutil detach "$MOUNT_POINT" >/dev/null 2>&1 && { ATTACHED=0; break; }
  sleep 1
done
[ "$ATTACHED" -eq 0 ] || die "无法卸载临时 DMG：$MOUNT_POINT"

hdiutil convert "$RW_DMG" -format UDZO -imagekey zlib-level=9 -o "$DMG" >/dev/null
rm -f "$RW_DMG"
printf '  %s\n' "$DMG"

printf '\n[8/9] 签名并公证 DMG\n'
sign_dmg "$DMG"
if [ "$SKIP_NOTARIZE" -eq 0 ]; then
  notarize_dmg "$DMG"
else
  printf '  跳过 DMG 公证（--skip-notarize）\n'
fi

printf '\n[9/9] Gatekeeper 校验\n'
if [ "$SKIP_NOTARIZE" -eq 0 ]; then
  verify_app "$APP_PATH"
  verify_dmg "$DMG"
else
  codesign --verify --strict --verbose=2 "$DMG" || printf '警告：DMG 签名未通过校验（ad-hoc 模式）\n' >&2
  if ! verify_dmg "$DMG"; then
    printf '警告：Gatekeeper 校验未通过——未公证的包在本机之外会被拦截，属预期\n' >&2
  fi
fi

printf '\n完成\n'
printf '  产物：%s\n' "$DMG"
printf '  大小：%s\n' "$(du -h "$DMG" | cut -f1)"
printf '  摘要：%s\n' "$(shasum -a 256 "$DMG" | cut -d' ' -f1)"
