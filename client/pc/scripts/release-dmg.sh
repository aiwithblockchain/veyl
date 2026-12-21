#!/usr/bin/env bash
#
# 用法：
#   bash client/pc/scripts/release-dmg.sh                  完整流程（DMG + 两个架构的自动更新包，签名 + 公证 + Gatekeeper 校验）
#   bash client/pc/scripts/release-dmg.sh --skip-notarize  只签名，不公证（DMG 与更新包都不公证）
#   bash client/pc/scripts/release-dmg.sh --skip-updater   只出 DMG（本地快速验证，不读更新包私钥）
#   bash client/pc/scripts/release-dmg.sh --current-arch   只出本机架构（DMG 与更新包都只出本机架构）
#   bash client/pc/scripts/release-dmg.sh --help
#
# 只有不带任何跳过参数的默认完整流程，在公证且 Gatekeeper 校验全部通过后，
# 才会在末尾打印「上传到 GitHub release」命令（供人工执行）。
# 传了 --skip-notarize / --skip-updater / --current-arch 任意一个即为本地验证模式：
# 不打印任何上传命令，产物禁止上传或分发。
#
# 产物：
#   client/pc/build/packages/veyl-cli-<version>.dmg
#       官网手动下载用；默认 universal，--current-arch 时只出本机架构
#   client/pc/build/updater/veyl-cli_<version>_aarch64.app.tar.gz(.sig)
#   client/pc/build/updater/veyl-cli_<version>_x64.app.tar.gz(.sig)
#       自动更新包；与更新清单的 darwin-aarch64 / darwin-x86_64 条目一一对应
# 日志：client/pc/build/logs/release-dmg-<时间戳>.log
#
# 签名与公证（环境变量）：
#   VEYL_CLI_SIGN_IDENTITY   证书名；不设则自动挑 Team 匹配的 Developer ID Application
#   VEYL_CLI_NOTARY_PROFILE  notarytool 保存的 profile 名；公证时必填
#   VEYL_CLI_INSTALL_DIR     仅 dev.sh 使用，本脚本不读
#
# 更新包私钥：已设置 TAURI_SIGNING_PRIVATE_KEY 时直接沿用（CI）；否则从仓库根
# scripts/release/updater-key.sh 的钥匙串条目读取（veyl-tauri-updater 与
# veyl-tauri-updater-password），只进环境变量，退出即清，永不打印。
# 更新包签名顺序是硬规则：.app 签名 + 公证 + staple 之后才 tar -czf，再对最终
# tar.gz 跑 signer sign——.sig 必须对应发布的字节。
#
# 本机没有 Developer ID 证书时必须显式传 --skip-notarize，不会静默降级：
# 这类产物未公证，只能本机验证，禁止上传或分发。
#
# 前置：macOS、node/npm、cargo、Xcode Command Line Tools；
#       universal 需要 `rustup target add x86_64-apple-darwin`；
#       先在 client/pc 执行过 `npm install`。

set -euo pipefail

# 默认 4 个 cargo 并行任务（约等于性能核数），可用同名环境变量覆盖。
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
# 默认工具链 1.97.1 编坏 proc-macro，正式包固定 1.100.1；显式设置时保留。
export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-1.100.1}"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPO_ROOT="$(cd "$ROOT/../.." && pwd)"
BUILD_DIR="$ROOT/build"
PACKAGES_DIR="$BUILD_DIR/packages"
UPDATER_DIR="$BUILD_DIR/updater"
LOGS_DIR="$BUILD_DIR/logs"

SKIP_NOTARIZE=0
CURRENT_ARCH=0
SKIP_UPDATER=0
for arg in "$@"; do
  case "$arg" in
    --skip-notarize) SKIP_NOTARIZE=1 ;;
    --current-arch) CURRENT_ARCH=1 ;;
    --skip-updater) SKIP_UPDATER=1 ;;
    -h|--help)
      awk 'NR == 1 { next }
           /^#/ { sub(/^# ?/, ""); if ($0 == "" && !seen) next; seen = 1; print; next }
           { exit }' "${BASH_SOURCE[0]}"
      exit 0
      ;;
    *) printf '错误：未知参数 %s\n' "$arg" >&2; exit 2 ;;
  esac
done

# 建锁要早于任何 die()：die 里会还锁，函数得先在。与 dev.sh 共用同一把锁。
# shellcheck source=lib/build-lock.sh
source "$ROOT/scripts/lib/build-lock.sh"

die() {
  release_build_lock
  printf '错误：%s\n' "$*" >&2
  exit 1
}

[ "$(uname -s)" = "Darwin" ] || die "release-dmg.sh 只能在 macOS 上运行"

mkdir -p "$PACKAGES_DIR" "$LOGS_DIR"
LOG="$LOGS_DIR/release-dmg-$(date +%Y%m%d-%H%M%S).log"
exec > >(tee -a "$LOG") 2>&1

printf '== veyl-cli macOS 打包 ==\n'
printf '目录：%s\n' "$ROOT"
printf '日志：%s\n\n' "$LOG"

for tool in node npm cargo rustup security codesign hdiutil ditto xcrun python3 shasum lipo tar; do
  command -v "$tool" >/dev/null 2>&1 || die "缺少命令：$tool"
done
[ -d "$ROOT/node_modules" ] || die "缺少 node_modules。先执行：cd \"$ROOT\" && npm install"

# 更新包私钥：SKIP_UPDATER=0 时先做可用性预检，缺私钥立刻失败，不白跑一轮
# universal 构建；--skip-updater 完全不碰钥匙串，也不要求根脚本存在。
# 私钥与密码只进环境变量，退出即清，永不打印。
if [ "$SKIP_UPDATER" -eq 0 ]; then
  [ -f "$REPO_ROOT/scripts/release/updater-key.sh" ] \
    || die "缺少仓库根脚本：$REPO_ROOT/scripts/release/updater-key.sh"
  # shellcheck source=../../../scripts/release/updater-key.sh
  source "$REPO_ROOT/scripts/release/updater-key.sh"
  veyl_updater_key_present \
    || die "更新包签名私钥不可用（TAURI_SIGNING_PRIVATE_KEY 未设置，钥匙串里也没有 veyl-tauri-updater）。
  先执行 bash scripts/release/updater-key.sh --check 排查；只出 DMG 可加 --skip-updater。"
fi

# build-lock.sh 会挂 EXIT 清理；这里顶掉它，退出时还锁之外还要清掉私钥环境变量
# （--skip-updater 时私钥库没有加载，跳过）。
cleanup_all() {
  release_build_lock
  if declare -F veyl_updater_key_clear >/dev/null 2>&1; then
    veyl_updater_key_clear
  fi
}

acquire_build_lock "$BUILD_DIR/build.lock"
trap cleanup_all EXIT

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
CONF_VERSION="$(python3 - "$ROOT/src-tauri/tauri.conf.json" <<'PY'
import json, sys
print(json.load(open(sys.argv[1], encoding="utf-8"))["version"])
PY
)"
[ -n "$VERSION" ] || die "读取版本号失败"
[ -n "$PRODUCT" ] || die "读取 productName 失败"
[ "$VERSION" = "$CONF_VERSION" ] || die "package.json 版本（${VERSION}）与 tauri.conf.json（${CONF_VERSION}）不一致"
printf '版本：%s\n产品名：%s\n' "$VERSION" "$PRODUCT"

# shellcheck source=lib/tun-macos.sh
source "$ROOT/scripts/lib/tun-macos.sh"

# 更新包资产名里的架构标签，与更新清单平台键的映射必须逐字保持一致：
#   darwin-aarch64 ↔ veyl-cli_<v>_aarch64.app.tar.gz
#   darwin-x86_64  ↔ veyl-cli_<v>_x64.app.tar.gz
arch_tag() {
  case "$1" in
    aarch64-apple-darwin) printf 'aarch64' ;;
    x86_64-apple-darwin) printf 'x64' ;;
    *) die "未知架构：$1" ;;
  esac
}

if [ "$CURRENT_ARCH" -eq 1 ]; then
  TARGET="$(rustc -vV | sed -n 's/^host: //p')"
  UPDATER_TARGETS=("$TARGET")
  printf '架构：%s（--current-arch；DMG 与更新包都只出本机架构）\n' "$TARGET"
else
  for t in aarch64-apple-darwin x86_64-apple-darwin; do
    rustup target list --installed 2>/dev/null | grep -qx "$t" \
      || die "缺少 ${t}。先执行：rustup target add ${t}；或加 --current-arch 只出本机架构"
  done
  TARGET="universal-apple-darwin"
  UPDATER_TARGETS=(aarch64-apple-darwin x86_64-apple-darwin)
  printf '架构：universal（arm64 + x86_64）；更新包分架构构建\n'
fi

# 本机可能同时装着别的公司的 Developer ID，不能只看第一张：必须按 OU 找到
# Team 对得上的那一张，否则下面的 Team 校验会直接失败（dev.sh 的选证同样按 Team）。
find_identity() {
  local name names
  names="$(security find-identity -v -p codesigning 2>/dev/null \
    | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p')"
  while IFS= read -r name; do
    [ -n "$name" ] || continue
    if [ "$(cli_cert_team "$name")" = "$CLI_TEAM_ID" ]; then
      printf '%s' "$name"
      return 0
    fi
  done <<<"$names"
  printf ''
}

SIGN_ID="${VEYL_CLI_SIGN_IDENTITY:-$(find_identity || true)}"
if [ "$SIGN_ID" = "-" ]; then
  SIGN_ID=""
fi
if [ -z "$SIGN_ID" ]; then
  if [ "$SKIP_NOTARIZE" -eq 0 ]; then
    die "本机没有 Developer ID Application 证书，无法签名与公证。
  本地验证请显式加 --skip-notarize（产物只能本机运行，不可分发）。"
  fi
  SIGN_ID="-"
  printf '\n没有 Developer ID Application 证书：按 --skip-notarize 使用 ad-hoc 签名。\n'
  printf '产物只能本机运行；要分发请安装证书后重跑。\n'
else
  printf '签名身份：%s\n' "$SIGN_ID"
  if [ "$SKIP_NOTARIZE" -eq 0 ] && [ -z "${VEYL_CLI_NOTARY_PROFILE:-}" ]; then
    die "缺少 VEYL_CLI_NOTARY_PROFILE（xcrun notarytool store-credentials 保存的 profile 名）。
  本地验证可以加 --skip-notarize。"
  fi
fi
# helper 的验签根是 Team ID：证书 Team 与 build.rs 编进去的不一致，会「装得上、连不上」。
if [ -n "$SIGN_ID" ] && [ "$SIGN_ID" != "-" ]; then
  CERT_TEAM="$(cli_cert_team "$SIGN_ID")"
  [ "$CERT_TEAM" = "$CLI_TEAM_ID" ] \
    || die "证书 Team（${CERT_TEAM}）与 build.rs 的 $CLI_TEAM_ID 不一致，helper 会拒绝连接。"
  case "$SIGN_ID" in
    "Developer ID Application: "*) ;;
    *)
      [ "$SKIP_NOTARIZE" -eq 1 ] \
        || die "公证只接受 Developer ID Application 证书；本地验证请加 --skip-notarize。"
      ;;
  esac
fi

printf '\n[准备] 随包运行时与规则\n'
prepare_tun_artifacts || die "准备随包运行时/规则失败"
if [ -n "${SIGN_ID:-}" ] && [ "$SIGN_ID" != "-" ]; then
  CLI_SIGN_ID="$SIGN_ID"
else
  CLI_SIGN_ID=""
fi

printf '\n[构建] 特权 helper 与代理看门狗\n'
# 必须先于 .app：Tauri 的打包阶段要求 crate 里**每个** [[bin]] 已经在目标目录里，
# 缺一个就整个打包失败。veyl-cli-service 是 Windows 专用的空壳，最终会被
# assemble_tun_bundle 从 .app 里删掉（见 lib/tun-macos.sh），但这里仍要备好它，
# 否则打包阶段找不到文件。universal 时只需 lipo 出 universal 目录里那份；
# 更新包按架构构建，单架构目录里的那份也在本轮备好。
if [ "$TARGET" = "universal-apple-darwin" ]; then
  for arch in aarch64-apple-darwin x86_64-apple-darwin; do
    (cd "$ROOT/src-tauri" && cargo build --release --target "$arch" \
      --bin veyl-cli-helper --bin veyl-cli-proxy-guard --bin veyl-cli-service) \
      || die "构建 $arch 辅助二进制失败"
  done
  mkdir -p "$ROOT/src-tauri/target/universal-apple-darwin/release"
  for bin in veyl-cli-helper veyl-cli-proxy-guard veyl-cli-service; do
    lipo -create -output "$ROOT/src-tauri/target/universal-apple-darwin/release/$bin" \
      "$ROOT/src-tauri/target/aarch64-apple-darwin/release/$bin" \
      "$ROOT/src-tauri/target/x86_64-apple-darwin/release/$bin" \
      || die "lipo $bin 失败"
  done
  HELPER_BIN="$ROOT/src-tauri/target/universal-apple-darwin/release/veyl-cli-helper"
  GUARD_BIN="$ROOT/src-tauri/target/universal-apple-darwin/release/veyl-cli-proxy-guard"
else
  (cd "$ROOT/src-tauri" && cargo build --release --target "$TARGET" \
    --bin veyl-cli-helper --bin veyl-cli-proxy-guard --bin veyl-cli-service) \
    || die "构建辅助二进制失败"
  HELPER_BIN="$ROOT/src-tauri/target/$TARGET/release/veyl-cli-helper"
  GUARD_BIN="$ROOT/src-tauri/target/$TARGET/release/veyl-cli-proxy-guard"
fi

# ── 共用函数：universal DMG 与分架构更新包走同一套构建/组装/签名/公证 ──────

# 构建指定 target 的 .app（tauri build），路径写进全局 APP_PATH。
# 额外参数用于更新包传入 --config src-tauri/tauri.updater.conf.json。
build_app_bundle() {
  local target="$1"
  shift
  (cd "$ROOT" && npm run tauri -- build --target "$target" --bundles app "$@") \
    || die "tauri build 失败（${target}）"
  APP_PATH="$ROOT/src-tauri/target/$target/release/bundle/macos/$PRODUCT.app"
  [ -d "$APP_PATH" ] || die "找不到构建产物：$APP_PATH"
}

# 校验可执行文件架构与 target 一致（universal 要同时含 arm64 与 x86_64）。
assert_binary_arch() {
  local app="$1" target="$2"
  local binary="$app/Contents/MacOS/$PRODUCT"
  [ -f "$binary" ] || die "找不到可执行文件：$binary"
  local archs
  archs="$(lipo -archs "$binary")"
  printf '  lipo -archs: %s\n' "$archs"
  case "$target" in
    universal-apple-darwin)
      case "$archs" in
        *arm64*x86_64*|*x86_64*arm64*) ;;
        *) die "不是 universal 二进制：$archs" ;;
      esac
      ;;
    aarch64-apple-darwin) [ "$archs" = "arm64" ] || die "不是 arm64 二进制：$archs" ;;
    x86_64-apple-darwin) [ "$archs" = "x86_64" ] || die "不是 x86_64 二进制：$archs" ;;
    *) die "未知架构：$target" ;;
  esac
}

# 组装 helper/看门狗/plist/运行时，再按当前签名身份签名并校验。
assemble_and_sign_app() {
  local app="$1" helper="$2" guard="$3"
  assemble_tun_bundle "$app" "$helper" "$guard" || die "组装 .app 失败"
  case "${SIGN_ID:-}" in
    "Developer ID Application: "*) VEYL_SIGN_TIMESTAMP=1 ;;
    *) VEYL_SIGN_TIMESTAMP=0 ;;
  esac
  sign_cli_app "$app" || die "签名失败"
  codesign --verify --deep --strict --verbose=2 "$app"
}

# 公证 Accepted 之后，CloudKit 上的票不是立刻可查：刚接受就 staple 常报 -1005
# 或「response is inconsistent with expections」（其实是记录还没出现）。实测
# 接受后几分钟才取得到。所以每 15 秒轮询一次，默认最多等 10 分钟；只有真正
# 超时才失败。可通过 VEYL_CLI_STAPLE_TIMEOUT 调整（秒）。
staple_with_retry() {
  local target="$1"
  local timeout="${VEYL_CLI_STAPLE_TIMEOUT:-600}"
  case "$timeout" in
    ''|*[!0-9]*)
      printf '  警告：VEYL_CLI_STAPLE_TIMEOUT=%s 不是正整数，改用 600 秒\n' "$timeout" >&2
      timeout=600
      ;;
  esac
  local deadline=$((SECONDS + timeout))
  local attempt=1
  local log="$BUILD_DIR/stapler.log"
  while :; do
    if xcrun stapler staple "$target" >"$log" 2>&1; then
      return 0
    fi
    if [ "$SECONDS" -ge "$deadline" ]; then
      printf '  staple 超时（%s 秒），最后一次输出：\n' "$timeout" >&2
      tail -20 "$log" >&2
      return 1
    fi
    printf '  staple 未就绪（票可能还没分发），15 秒后重试（第 %s 次重试）…\n' "$attempt" >&2
    sleep 15
    attempt=$((attempt + 1))
  done
}

# 公证 + staple 之后的 Gatekeeper 校验：任何一项失败都立刻 die，不输出上传提示。
verify_app_gatekeeper() {
  local app="$1"
  xcrun stapler validate "$app" || die "App staple 校验失败：$app"
  spctl -a -vv --type exec "$app" || die "Gatekeeper 校验未通过（App）：$app"
}

verify_dmg_gatekeeper() {
  local dmg="$1"
  xcrun stapler validate "$dmg" || die "DMG staple 校验失败：$dmg"
  spctl -a -t open --context context:primary-signature -v "$dmg" \
    || die "Gatekeeper 校验未通过（DMG）：$dmg"
}

# 公证 .app 并 staple。notarytool 只接受 zip / dmg / pkg，不接受 .app 目录；
# 只在未被 --skip-notarize 跳过时调用。
notarize_app_bundle() {
  local app="$1" label="$2"
  local app_zip="$BUILD_DIR/$PRODUCT-$VERSION-$label.zip"
  rm -f "$app_zip"
  ditto -c -k --keepParent "$app" "$app_zip"
  xcrun notarytool submit "$app_zip" --keychain-profile "$VEYL_CLI_NOTARY_PROFILE" --wait
  rm -f "$app_zip"
  staple_with_retry "$app"
  verify_app_gatekeeper "$app"
}

printf '\n[1/6] 构建前端与 .app\n'
build_app_bundle "$TARGET"
assert_binary_arch "$APP_PATH" "$TARGET"

printf '\n[2/6] 组装并签名 App\n'
assemble_and_sign_app "$APP_PATH" "$HELPER_BIN" "$GUARD_BIN"

if [ "$SKIP_NOTARIZE" -eq 0 ]; then
  printf '\n[3/6] 公证 App 并 staple\n'
  notarize_app_bundle "$APP_PATH" "$TARGET"
else
  printf '\n[3/6] 跳过公证\n'
  printf '  警告：--skip-notarize 下 App、更新包与 DMG 都不会公证，只能本机验证，不能分发。\n' >&2
fi

printf '\n[4/6] 制作 DMG\n'
STAGE="$BUILD_DIR/dmg-stage"
DMG="$PACKAGES_DIR/$PRODUCT-$VERSION.dmg"
RW_DMG="$BUILD_DIR/veyl-cli-rw.dmg"
VOL_NAME="$PRODUCT $VERSION"
BG_SRC="$ROOT/scripts/assets/dmg-background.png"
BG_SRC_2X="$ROOT/scripts/assets/dmg-background@2x.png"
FINDER_SCRIPT="$BUILD_DIR/dmg-finder.applescript"
MOUNT_POINT=""
ATTACHED=0
# 流程与主客户端 scripts/packaging/build-dmg.sh 的 [7/9] 对齐：staging 带 .background/
# → UDRW 临时镜像 → 挂载后用 Finder 设布局/背景 → 卸载 → 转 UDZO。
# 清理会顶掉 build-lock.sh 挂的 EXIT 清理，所以要把还锁与清私钥（cleanup_all）接上。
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
  # 失败/中断时别把 convert 写到一半的半成品留在 packages。
  rm -f "$DMG"
  cleanup_all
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
# 图标坐标是内容区坐标（实测 position 即图标中心）：veyl-cli (170,178) → Applications (490,178)，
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
# 后面还要签 DMG（会写文件），锁留到收尾再放；这里只把 DMG 临时件的清理摘掉。
trap cleanup_all EXIT
trap - INT TERM
printf '  %s\n' "$DMG"

printf '\n[5/6] 签名 DMG\n'
if [ "$SIGN_ID" = "-" ]; then
  codesign --force --sign - "$DMG"
else
  codesign --force --sign "$SIGN_ID" "$DMG"
fi

# ── 自动更新包（分架构）────────────────────────────────────────────────────
# 与 scripts/release/build-macos-updater.sh 的口径一致：自动更新包必须分架构出
# （对 aarch64/x86_64 各跑一次 tauri build --target <triple> --config
# src-tauri/tauri.updater.conf.json），universal DMG 只留给官网手动下载。
if [ "$SKIP_UPDATER" -eq 0 ]; then
  printf '\n== 自动更新包（分架构）==\n'
  # 私钥只经环境变量传给 tauri；未设置时从钥匙串加载，退出即清，永不打印。
  # createUpdaterArtifacts 只在 tauri.updater.conf.json 里，构建必须显式 --config。
  veyl_updater_key_load || die "签名私钥不可用；没有 .sig 的更新包不能发"
  mkdir -p "$UPDATER_DIR"
  if [ "$SIGN_ID" = "-" ]; then
    printf '警告：ad-hoc 签名下生成的更新包不可分发（其他机器上会被 Gatekeeper 拦截），\n' >&2
    printf '      tar.gz 与 .sig 仅用于本机验证。\n' >&2
  fi

  for triple in "${UPDATER_TARGETS[@]}"; do
    tag="$(arch_tag "$triple")"
    out="$UPDATER_DIR/${PRODUCT}_${VERSION}_${tag}.app.tar.gz"
    printf '\n[更新包] %s\n' "$triple"

    build_app_bundle "$triple" --config src-tauri/tauri.updater.conf.json
    assert_binary_arch "$APP_PATH" "$triple"
    helper="$ROOT/src-tauri/target/$triple/release/veyl-cli-helper"
    guard="$ROOT/src-tauri/target/$triple/release/veyl-cli-proxy-guard"
    assemble_and_sign_app "$APP_PATH" "$helper" "$guard"

    if [ "$SKIP_NOTARIZE" -eq 0 ]; then
      printf '  公证 App 并 staple\n'
      notarize_app_bundle "$APP_PATH" "$tag"
    else
      printf '  --skip-notarize：更新包未公证，装到本机之外会被 Gatekeeper 拦截\n' >&2
    fi

    # Tauri 在 bundle 阶段已产出一份 .app.tar.gz(.sig)：那是组装 helper / plist /
    # 运行时并签名**之前**的 app，不能用于更新；删掉，按签名后的 .app 重新打包。
    bundle_dir="$(dirname "$APP_PATH")"
    rm -f "$bundle_dir/$PRODUCT.app.tar.gz" "$bundle_dir/$PRODUCT.app.tar.gz.sig"
    rm -f "$out" "$out.sig"
    # 必须 --no-mac-metadata：扩展属性会变成 AppleDouble（._veyl-cli.app）条目，
    # tauri-plugin-updater 用 tar-rs 逐条解包，遇到就会失败。
    COPYFILE_DISABLE=1 tar --no-mac-metadata -czf "$out" -C "$bundle_dir" "$PRODUCT.app"

    # 更新器解包时丢掉第一层路径（tauri-plugin-updater：entry.path().iter().skip(1)），
    # 所以 tar 的顶层必须恰好是 $PRODUCT.app；bsdtar 的 -t 会隐藏 AppleDouble 条目，
    # 这里用 python 读原始条目名。
    python3 - "$out" "$PRODUCT.app" <<'PY'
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

    # .sig 必须对应最终 tar.gz 的字节：对打包出来的文件签，不对 app 签。
    (cd "$ROOT" && npm run tauri -- signer sign "$out") || die "更新包签名失败：$out"
    [ -s "$out.sig" ] || die "没有产出签名：$out.sig"
    [ "$(head -c 4 "$out.sig")" = "dW50" ] \
      || die "更新包签名格式异常（应为 minisign base64，dW50 开头）：$out.sig；内容不打印"

    printf '  已产出：%s（%s）\n' "$out" "$(du -h "$out" | cut -f1)"
  done
fi

# 到这里 target/ 与 .app 都不再被写了：公证只动那个 DMG，可能等好几分钟，不占着锁。
release_build_lock

# 没有证书时只能显式 --skip-notarize；这里不再静默降级，避免把 ad-hoc 包当可分发包。
if [ "$SKIP_NOTARIZE" -eq 0 ]; then
  printf '\n[6/6] 公证 DMG 并 staple\n'
  xcrun notarytool submit "$DMG" --keychain-profile "$VEYL_CLI_NOTARY_PROFILE" --wait
  staple_with_retry "$DMG"
  verify_dmg_gatekeeper "$DMG"
else
  printf '\n[6/6] 跳过 DMG 公证\n'
fi

ASSETS=("$DMG")
if [ "$SKIP_UPDATER" -eq 0 ]; then
  for triple in "${UPDATER_TARGETS[@]}"; do
    out="$UPDATER_DIR/${PRODUCT}_${VERSION}_$(arch_tag "$triple").app.tar.gz"
    ASSETS+=("$out" "$out.sig")
  done
fi

printf '\n完成\n'
printf '  DMG：%s\n' "$DMG"
printf '  大小：%s\n' "$(du -h "$DMG" | cut -f1)"
printf '  摘要：%s\n' "$(shasum -a 256 "$DMG" | cut -d' ' -f1)"
if [ "$SKIP_UPDATER" -eq 0 ]; then
  for triple in "${UPDATER_TARGETS[@]}"; do
    out="$UPDATER_DIR/${PRODUCT}_${VERSION}_$(arch_tag "$triple").app.tar.gz"
    printf '  更新包（%s）：%s\n' "$triple" "$out"
    printf '    大小：%s  摘要：%s\n' "$(du -h "$out" | cut -f1)" "$(shasum -a 256 "$out" | cut -d' ' -f1)"
  done
else
  printf '  --skip-updater：未生成自动更新包\n'
fi

# 只有默认完整流程（未传任何跳过参数）且公证 + Gatekeeper 校验全部通过才给上传指令。
FORMAL_RELEASE=0
if [ "$SKIP_NOTARIZE" -eq 0 ] && [ "$SKIP_UPDATER" -eq 0 ] && [ "$CURRENT_ARCH" -eq 0 ]; then
  FORMAL_RELEASE=1
fi

if [ "$FORMAL_RELEASE" -eq 1 ]; then
  printf '\n发布资产（%d 个）：\n' "${#ASSETS[@]}"
  for asset in "${ASSETS[@]}"; do
    printf '  %s\n' "$asset"
  done
  printf '\n上传到 GitHub release（tag veyl-cli-v%s）：\n' "$VERSION"
  printf '  gh release upload veyl-cli-v%s' "$VERSION"
  for asset in "${ASSETS[@]}"; do
    printf ' "%s"' "$asset"
  done
  printf '\n'
  printf '\n上传后在发布机重跑 release-publish.ps1 -ManifestOnly，把 darwin 条目折入更新清单。\n'
else
  printf '\n本地验证产物（未公证 / 非完整架构），禁止上传或分发。\n'
fi
