#!/usr/bin/env bash
#
# 用法：
#   bash scripts/release/build-macos-updater.sh --arch aarch64
#   bash scripts/release/build-macos-updater.sh --arch x86_64 --dev-channel
#   bash scripts/release/build-macos-updater.sh --arch aarch64 --dry-run
#
# 产物：build/updater/Veyl_<version>_<aarch64|x64>.app.tar.gz + .sig
#
# 口径：
#   - 自动更新包**分架构**出；官网手动下载的 universal DMG 仍由
#     scripts/packaging/build-dmg.sh 产出，本脚本不碰它。
#   - `createUpdaterArtifacts` 只在 src-tauri/tauri.updater.conf.json 里，
#     构建必须显式 `--config`，否则不会产出 .sig。
#   - 组装 helper / proxy-guard / launchd plist / 运行时、签名与公证的顺序
#     必须与 scripts/packaging/build-dmg.sh 保持一致（运行时先签后构建，
#     build.rs 把签名后的哈希编进主程序）；改一处要两处一起看。
#   - 私钥只经环境变量传给 tauri：未设置时由 scripts/release/updater-key.sh
#     从钥匙串加载，退出即清，永不打印。

set -euo pipefail

# 限制并行 rustc：默认 4（约本机性能核数），可用同名环境变量显式覆盖。
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
# 默认工具链 1.97.1 编坏 proc-macro，正式包固定 1.100.1；显式设置时保留。
export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-1.100.1}"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
LIB_DIR="$ROOT/scripts/packaging/lib"

ARCH=""
DEV_CHANNEL=0
SKIP_NOTARIZE=0
DRY_RUN=0
while [ $# -gt 0 ]; do
  case "$1" in
    --arch)
      [ $# -ge 2 ] || { printf '错误：--arch 需要 aarch64 或 x86_64\n' >&2; exit 2; }
      ARCH="$2"; shift 2 ;;
    --dev-channel) DEV_CHANNEL=1; shift ;;
    --skip-notarize) SKIP_NOTARIZE=1; shift ;;
    --dry-run) DRY_RUN=1; shift ;;
    -h|--help)
      sed -n '2,19p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *) printf '错误：未知参数 %s\n' "$1" >&2; exit 2 ;;
  esac
done

case "$ARCH" in
  aarch64) TARGET_TRIPLE="aarch64-apple-darwin"; ARCH_TAG="aarch64" ;;
  x86_64) TARGET_TRIPLE="x86_64-apple-darwin"; ARCH_TAG="x64" ;;
  *)
    printf '错误：--arch 只接受 aarch64 或 x86_64（官网 DMG 保持 universal，由 build-dmg.sh 产出）\n' >&2
    exit 2
    ;;
esac

die() {
  printf '错误：%s\n' "$*" >&2
  exit 1
}

[ "$(uname -s)" = "Darwin" ] || die "build-macos-updater.sh 只能在 macOS 上运行"

BUILD_DIR="$ROOT/build"
UPDATER_OUT_DIR="$BUILD_DIR/updater"
LOGS_DIR="$BUILD_DIR/logs"

printf '== Veyl macOS 自动更新包（%s）==\n' "$ARCH"
printf '仓库：%s\n' "$ROOT"

for tool in node npm cargo lipo codesign ditto xcrun python3 shasum tar; do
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
printf '版本：%s\n产品名：%s\n架构：%s%s\n' "$VERSION" "$PRODUCT" "$ARCH" \
  "$([ "$DEV_CHANNEL" -eq 1 ] && printf '，dev-channel')"

OUT="$UPDATER_OUT_DIR/Veyl_${VERSION}_${ARCH_TAG}.app.tar.gz"

if [ "$DRY_RUN" -eq 1 ]; then
  printf '\n将要执行（--dry-run，未改动任何文件）：\n'
  printf '  加载签名私钥（TAURI_SIGNING_PRIVATE_KEY，或钥匙串 veyl-tauri-updater）\n'
  printf '  node scripts/rules/verify-rules.mjs --required   # 有归档则校验，否则 fetch-rules.mjs\n'
  printf '  npm run build\n'
  printf '  cargo build --release --bin <辅助二进制> --target %s\n' "$TARGET_TRIPLE"
  printf '  npm run tauri -- build --target %s --bundles app --config src-tauri/tauri.updater.conf.json' "$TARGET_TRIPLE"
  if [ "$DEV_CHANNEL" -eq 1 ]; then
    printf ' --features dev-channel'
  fi
  printf '\n'
  printf '  组装 helper / proxy-guard / launchd plist / 运行时，sign_app %s.app\n' "$PRODUCT"
  if [ "$SKIP_NOTARIZE" -eq 0 ]; then
    printf '  notarize_app + stapler staple\n'
  else
    printf '  （--skip-notarize：跳过公证）\n'
  fi
  printf '  tar -czf + npm run tauri -- signer sign\n'
  printf '  产出：%s + .sig\n' "$OUT"
  exit 0
fi

# 私钥：release.sh 已经导出时直接沿用；单独执行时从钥匙串取。
# shellcheck source=updater-key.sh
source "$ROOT/scripts/release/updater-key.sh"
veyl_updater_key_load || die "签名私钥不可用；没有 .sig 的更新包不能发"
trap 'veyl_updater_key_clear' EXIT

if ! rustup target list --installed 2>/dev/null | grep -qx "$TARGET_TRIPLE"; then
  die "缺少 $TARGET_TRIPLE 目标，请先执行：rustup target add $TARGET_TRIPLE"
fi

# shellcheck source=../packaging/lib/sign-macos.sh
source "$LIB_DIR/sign-macos.sh"

mkdir -p "$UPDATER_OUT_DIR" "$LOGS_DIR"
LOG="$LOGS_DIR/build-macos-updater-${ARCH_TAG}-$(date +%Y%m%d-%H%M%S).log"
exec > >(tee -a "$LOG") 2>&1
printf '日志：%s\n' "$LOG"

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

printf '\n[0/8] 规则数据与图标\n'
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

printf '\n[1/8] 构建前端\n'
(cd "$ROOT" && npm run build)

printf '\n[2/8] 签运行时并构建 %s .app\n' "$ARCH"

# 正式包必须带安全时间戳；开发脚本留下的 VEYL_SIGN_TIMESTAMP=0 会让正式包
# 静默失去时间戳，这里强制改回来——必须在签名运行时之前生效。
if [ -n "${VEYL_DEV_ID_APP:-}" ]; then
  if [ "${VEYL_SIGN_TIMESTAMP:-1}" = "0" ]; then
    printf '警告：忽略残留的 VEYL_SIGN_TIMESTAMP=0，正式包强制带安全时间戳\n' >&2
  fi
  export VEYL_SIGN_TIMESTAMP=1
fi

RUNTIME_SRC="$ROOT/src-tauri/resources/runtime/sing-box"
[ -f "$RUNTIME_SRC" ] || die "缺少运行时：$RUNTIME_SRC
  先执行：node scripts/runtime/fetch-runtime.mjs
  TUN 的特权 helper 只执行随包那一份（用户目录里的二进制以 root 执行是提权漏洞）。"

# **签名必须先于构建**：build.rs 把运行时**签名后**的 sha256 编进主程序和 helper，
# 安装时按这个值校验随包副本。组装完再签会改字节，哈希必然对不上。
prepare_bundled_runtime "$RUNTIME_SRC" || die "签名随包运行时失败：$RUNTIME_SRC"

RULES_ARCHIVE="$(ls "$ROOT"/src-tauri/resources/rules/veyl-rules-*.tar.zst 2>/dev/null | head -1)"
[ -n "$RULES_ARCHIVE" ] || die "缺少规则归档：src-tauri/resources/rules/veyl-rules-*.tar.zst
  先执行：npm run rules:fetch"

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

if [ "$DEV_CHANNEL" -eq 1 ]; then
  # 数据目录守卫：dev-channel 必须透传到 veyl-tun，否则 app 用 .veyl-dev、
  # helper/看门狗用 .veyl。只有 release 构建能暴露（debug 的 debug_assertions
  # 会把问题掩盖掉），所以放在发布脚本里当门禁；排在辅助二进制编译之前，
  # 漏传时不用先白跑几轮 cargo build。
  printf '\n[guard] dev-channel 数据目录 feature 透传检查\n'
  (cd "$ROOT/src-tauri" && cargo test --release --features dev-channel --lib \
    veyl_paths::tests::the_helper_crate_sees_the_same_channel -- --exact) \
    || die "dev-channel 数据目录守卫失败：veyl-tun 没有收到 dev-channel feature"
fi

if [ -n "$EXTRA_BINS" ]; then
  printf '  辅助二进制：%s\n' "$EXTRA_BINS"
  # dev-channel 必须同时传给辅助二进制：它们各算各的数据目录，漏传会让
  # app 用 .veyl-dev、helper/看门狗用 .veyl，日志与代理恢复状态被拆到两处。
  FEATURE_ARGS=()
  if [ "$DEV_CHANNEL" -eq 1 ]; then
    FEATURE_ARGS+=(--features dev-channel)
  fi
  for extra_bin in $EXTRA_BINS; do
    # 自测二进制需要可选 feature（`runtime-selftest`），发布包不构建、不携带。
    if [ "$extra_bin" = "veyl-runtime-selftest" ]; then
      continue
    fi
    (cd "$ROOT/src-tauri" && cargo build --release --bin "$extra_bin" --target "$TARGET_TRIPLE" ${FEATURE_ARGS[@]+"${FEATURE_ARGS[@]}"})
  done
fi

# `createUpdaterArtifacts` 只存在于 overlay 配置里：不传 --config 就不会产出 .sig。
TAURI_ARGS=(build --target "$TARGET_TRIPLE" --bundles app --config src-tauri/tauri.updater.conf.json)
if [ "$DEV_CHANNEL" -eq 1 ]; then
  TAURI_ARGS+=(--features dev-channel)
fi
(cd "$ROOT" && npm run tauri -- "${TAURI_ARGS[@]}")

APP_PATH="$ROOT/src-tauri/target/$TARGET_TRIPLE/release/bundle/macos/$PRODUCT.app"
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
HELPER_SRC="$ROOT/src-tauri/target/$TARGET_TRIPLE/release/veyl-helper"
if [ -f "$HELPER_SRC" ]; then
  mkdir -p "$APP_PATH/Contents/MacOS"
  cp "$HELPER_SRC" "$APP_PATH/Contents/MacOS/veyl-helper"
  chmod 755 "$APP_PATH/Contents/MacOS/veyl-helper"
  printf '  已安装特权助手：Contents/MacOS/veyl-helper\n'
else
  die "缺少 $ARCH 的 veyl-helper，无法打包 TUN 特权助手"
fi

# 代理看门狗：崩溃后的自动还原靠它，漏了真机上不可用。
GUARD_SRC="$ROOT/src-tauri/target/$TARGET_TRIPLE/release/veyl-proxy-guard"
if [ -f "$GUARD_SRC" ]; then
  mkdir -p "$APP_PATH/Contents/MacOS"
  cp "$GUARD_SRC" "$APP_PATH/Contents/MacOS/veyl-proxy-guard"
  chmod 755 "$APP_PATH/Contents/MacOS/veyl-proxy-guard"
  printf '  已安装代理看门狗：Contents/MacOS/veyl-proxy-guard\n'
else
  die "缺少 $ARCH 的 veyl-proxy-guard，无法打包代理看门狗"
fi

# SMAppService 只认 Contents/Library/LaunchDaemons/ 下的 plist。
LAUNCHD_SRC="$ROOT/src-tauri/resources/launchd/com.veyl.helper.plist"
[ -f "$LAUNCHD_SRC" ] || die "缺少 $LAUNCHD_SRC"
mkdir -p "$APP_PATH/Contents/Library/LaunchDaemons"
cp "$LAUNCHD_SRC" "$APP_PATH/Contents/Library/LaunchDaemons/com.veyl.helper.plist"
printf '  已安装 LaunchDaemon plist：com.veyl.helper.plist\n'

# 运行时必须随包：helper 只从自己签名过的 bundle 里取 sing-box 再以 root 执行。
if [ -f "$RUNTIME_SRC" ]; then
  mkdir -p "$APP_PATH/Contents/Resources/runtime"
  cp "$RUNTIME_SRC" "$APP_PATH/Contents/Resources/runtime/sing-box"
  chmod 755 "$APP_PATH/Contents/Resources/runtime/sing-box"
  cmp -s "$RUNTIME_SRC" "$APP_PATH/Contents/Resources/runtime/sing-box" \
    || die "包内运行时与签名后的源文件不一致：$RUNTIME_SRC"
  printf '  已安装运行时：Contents/Resources/runtime/sing-box\n'
else
  die "缺少运行时：$RUNTIME_SRC"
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

printf '\n[3/8] 校验二进制架构\n'
BINARY="$APP_PATH/Contents/MacOS/$PRODUCT"
[ -f "$BINARY" ] || die "找不到可执行文件：$BINARY"
ARCHS="$(lipo -archs "$BINARY")"
printf '  lipo -archs: %s\n' "$ARCHS"
case "$ARCH" in
  aarch64) [ "$ARCHS" = "arm64" ] || die "不是 arm64 二进制：$ARCHS" ;;
  x86_64) [ "$ARCHS" = "x86_64" ] || die "不是 x86_64 二进制：$ARCHS" ;;
esac

printf '\n[3.5/8] 校验包内资源落点\n'
# helper 运行时只从这两个路径取资源；猜错的话带分流的 TUN 会全部 rule_set_missing。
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

printf '\n[4/8] 签名嵌套 Mach-O 与 App\n'
# `sign_app` 内部已断言：包内运行时签名有效、identifier 是 `sing-box`、
# 签名身份与当前证书一致。
sign_app "$APP_PATH"

printf '\n[5/8] 校验签名\n'
codesign --verify --deep --strict --verbose=2 "$APP_PATH"

if [ "$SKIP_NOTARIZE" -eq 0 ]; then
  printf '\n[6/8] 公证 App 并 staple\n'
  notarize_app "$APP_PATH"
else
  printf '\n[6/8] 跳过公证（--skip-notarize）\n'
fi

printf '\n[7/8] 打包并签名更新包\n'
# Tauri 在 bundle 阶段已经产出一份 .app.tar.gz，但那是组装 helper / plist /
# 运行时并签名**之前**的 app，不能用于更新；删掉，按签名后的 .app 重新打包。
BUNDLE_DIR="$(dirname "$APP_PATH")"
rm -f "$BUNDLE_DIR/$PRODUCT.app.tar.gz" "$BUNDLE_DIR/$PRODUCT.app.tar.gz.sig"

rm -f "$OUT" "$OUT.sig"
# 必须 --no-mac-metadata：本机 bsdtar 默认把扩展属性写成 AppleDouble（._Veyl.app 等），
# 而 tauri-plugin-updater 用 tar-rs 逐条 unpack，第一条 ._Veyl.app 就会失败
# （INSTALL_FAILED: failed to unpack `._Veyl.app`）。bsdtar 自己的 -t 又会隐藏这些条目，
# 所以下面的校验用 python 读原始条目名。
COPYFILE_DISABLE=1 tar --no-mac-metadata -czf "$OUT" -C "$BUNDLE_DIR" "$PRODUCT.app"

# 更新器解包时丢掉第一层路径（tauri-plugin-updater：entry.path().iter().skip(1)），
# 所以 tar 的顶层必须恰好是 $PRODUCT.app。
python3 - "$OUT" "$PRODUCT.app" <<'PY'
import sys, tarfile
out, product = sys.argv[1], sys.argv[2]
names = tarfile.open(out).getnames()
if not names:
    sys.exit(f"更新包是空的：{out}")
apples = [n for n in names if n.startswith("._") or "/._" in n]
if apples:
    sys.exit(f"更新包含 AppleDouble 条目（{len(apples)} 个，首个 {apples[0]}）；"
             "tauri-plugin-updater 解包会失败，需用 --no-mac-metadata 重新打包")
first = names[0].rstrip("/")
if first != product:
    sys.exit(f"更新包顶层不是 {product}，而是 {first or '<空>'}")
PY

(cd "$ROOT" && npm run tauri -- signer sign "$OUT")
[ -s "$OUT.sig" ] || die "没有产出签名：$OUT.sig"
[ "$(head -c 4 "$OUT.sig")" = "dW50" ] || die "签名格式异常（应为 minisign base64）；内容不打印"

printf '\n[8/8] 校验 App\n'
if [ "$SKIP_NOTARIZE" -eq 0 ]; then
  verify_app "$APP_PATH"
else
  printf '警告：--skip-notarize，更新包未公证，装到本机之外会被 Gatekeeper 拦截\n' >&2
fi

printf '\n完成\n'
printf '  更新包：%s\n' "$OUT"
printf '  签名：%s\n' "$OUT.sig"
printf '  大小：%s\n' "$(du -h "$OUT" | cut -f1)"
printf '  摘要：%s\n' "$(shasum -a 256 "$OUT" | cut -d' ' -f1)"
