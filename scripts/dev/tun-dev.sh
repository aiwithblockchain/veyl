#!/usr/bin/env bash
#
# 用法：
#   bash scripts/dev/tun-dev.sh                 构建 → 签名 → 装 /Applications → 前台启动
#   bash scripts/dev/tun-dev.sh --release       同上，但构建 release（连 Prod、数据目录 ~/.veyl）
#   bash scripts/dev/tun-dev.sh --detach        装完即返回（App 在后台跑）
#   bash scripts/dev/tun-dev.sh --no-open       只构建与安装，不启动
#   bash scripts/dev/tun-dev.sh --kill-existing 安装前先结束正在运行的实例
#   bash scripts/dev/tun-dev.sh --help
#
# --release 用来在打 DMG 之前先跑一遍「和正式包同形态」的本地安装：
# 不启用 dev-channel，因此控制面固定 Prod、数据目录 ~/.veyl、日志走 info。
# 不公证、不做 universal，构建时间比 build-dmg.sh 短；TUN 仍可测。
#
# 为什么需要它：TUN 在开发态用 `tauri dev` **测不了**。
# SMAppService 只认已签名 .app 里 `Contents/Library/LaunchDaemons/` 下的 plist，
# 裸二进制（`src-tauri/target/debug/veyl`）上永远 `not_found`。
# 所以这里走和发布包同一条「签名 + 装进 /Applications + 由 App 注册 daemon」的路径，
# 只是构建配置换成 debug、不公证。
#
# 默认在前台运行 App：Ctrl-C 或脚本退出时先 TERM、最多等 5 秒、再 KILL，
# 重复执行不会和上一个实例打架。日志落在 build/logs/tun-dev-<时间戳>.log。
#
# **不改变架构，也不开调试特权通道**：没有管理员弹窗直拉进程，没有跳过验签的开关。
# App 退出不会停 TUN（产品设计）：**若 TUN 仍在运行，请在 App 内断开**，
# 本脚本不会去 kill helper 或 bootout daemon。
#
# 环境变量：
#   VEYL_RUST_LOG     应用日志级别，默认 debug（--release 时为 info）
#   RUSTUP_TOOLCHAIN  --release 时未设置则用 1.100.1（默认工具链编 release 会坏 proc-macro）
#   VEYL_DEV_ID_APP   指定签名身份（留空则自动挑：先 Developer ID，再 Apple Development，
#                     都要求 Team 与 VEYL_TEAM_ID 一致）
#   VEYL_TEAM_ID      期望的 Team ID，默认 2XYK8RBB6M（与 build.rs 的默认值一致）
#   VEYL_BINS_TARGET  特权助手与看门狗的 target 目录；默认 debug 用 src-tauri/target/devbins，
#                     --release 用 src-tauri/target/relbins。旧名 VEYL_DEV_BINS_TARGET 仍兼容。
#
# 日志位置：
#   logs/app-<日期>.log          应用结构化日志（debug 构建写仓库根的 logs/）
#   build/logs/tun-dev-*.log     本次前台/后台运行的标准输出
#
# 前置：macOS、node/npm、cargo、Xcode Command Line Tools、
#       src-tauri/resources/runtime/sing-box、src-tauri/resources/rules/veyl-rules-*.tar.zst

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
INSTALL_DIR="${VEYL_INSTALL_DIR:-/Applications}"
TEAM="${VEYL_TEAM_ID:-2XYK8RBB6M}"
NO_OPEN=0
DETACH=0
KILL_EXISTING=0
BUILD_MODE="debug"

die() {
  printf '错误：%s\n' "$*" >&2
  exit 1
}

usage() {
  awk 'NR == 1 { next }
       /^#/ { sub(/^# ?/, ""); if ($0 == "" && !seen) next; seen = 1; print; next }
       { exit }' "${BASH_SOURCE[0]}"
}

for arg in "$@"; do
  case "$arg" in
    --no-open) NO_OPEN=1 ;;
    --detach) DETACH=1 ;;
    --kill-existing) KILL_EXISTING=1 ;;
    --release) BUILD_MODE="release" ;;
    -h|--help) usage; exit 0 ;;
    *) printf '错误：未知参数 %s\n' "$arg" >&2; exit 2 ;;
  esac
done

if [ "$BUILD_MODE" = "release" ]; then
  TARGET_PROFILE="release"
  CARGO_PROFILE_ARG="--profile release"
  BIN_PROFILE_DIR="release"
  DEFAULT_BINS_TARGET="$ROOT/src-tauri/target/relbins"
  DEFAULT_RUST_LOG="info"
  DATA_DIR_NAME=".veyl"
  # 系统默认工具链 1.97.1 编 release 会坏 proc-macro（2026-12 实测），
  # 调用方已显式指定时尊重调用方。
  export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-1.100.1}"
else
  TARGET_PROFILE="debug"
  CARGO_PROFILE_ARG=""
  BIN_PROFILE_DIR="debug"
  DEFAULT_BINS_TARGET="$ROOT/src-tauri/target/devbins"
  DEFAULT_RUST_LOG="debug"
  DATA_DIR_NAME=".veyl-dev"
fi
if [ "$BUILD_MODE" = "release" ]; then
  APP_LOG_DIR="$HOME/$DATA_DIR_NAME/logs"
else
  APP_LOG_DIR="$ROOT/logs"
fi
# 调试版默认开 debug 日志（应用日志写 $ROOT/logs/app-<日期>.log，标准输出另存 build/logs）。
export RUST_LOG="${VEYL_RUST_LOG:-$DEFAULT_RUST_LOG}"

if [ "$NO_OPEN" -eq 1 ] && [ "$DETACH" -eq 1 ]; then
  die "--no-open 与 --detach 不能同时使用"
fi
if [ "$NO_OPEN" -eq 1 ]; then
  LAUNCH_MODE="none"
elif [ "$DETACH" -eq 1 ]; then
  LAUNCH_MODE="detach"
else
  LAUNCH_MODE="foreground"
fi

[ "$(uname -s)" = "Darwin" ] || die "tun-dev.sh 只能在 macOS 上运行"

for tool in node npm cargo codesign ditto python3 security; do
  command -v "$tool" >/dev/null 2>&1 || die "缺少命令：$tool"
done

PRODUCT="$(python3 - "$ROOT/src-tauri/tauri.conf.json" <<'PY'
import json, sys
print(json.load(open(sys.argv[1], encoding="utf-8"))["productName"])
PY
)"
[ -n "$PRODUCT" ] || die "读取 productName 失败"

APP_SRC="$ROOT/src-tauri/target/$TARGET_PROFILE/bundle/macos/$PRODUCT.app"
APP_DEST="$INSTALL_DIR/$PRODUCT.app"

# 可执行文件名必须来自 Info.plist：productName 是 `Veyl`，实际二进制是 `veyl`。
# 拿 productName 去 pgrep 永远匹配不到，`--kill-existing` 会当成「没有实例」。
resolve_executable() {
  local plist name
  for plist in "$APP_DEST/Contents/Info.plist" "$APP_SRC/Contents/Info.plist"; do
    [ -f "$plist" ] || continue
    name="$(plutil -extract CFBundleExecutable raw "$plist" 2>/dev/null || true)"
    if [ -n "$name" ]; then
      printf '%s\n' "$name"
      return 0
    fi
  done
  return 1
}

# 在第一次匹配进程前赋值；取不到就 die，绝不退化成 productName。
EXECUTABLE=""

# 只匹配装进 /Applications 的这一份，不碰别的构建产物。
app_pids() {
  pgrep -f "$APP_DEST/Contents/MacOS/$EXECUTABLE" 2>/dev/null || true
}

# 结束该路径下所有实例：先 TERM，最多等 5 秒，再 KILL。
terminate_app() {
  local pids i
  pids="$(app_pids)"
  [ -n "$pids" ] || return 0
  kill -TERM $pids 2>/dev/null || true
  i=0
  while [ "$i" -lt 10 ]; do
    pids="$(app_pids)"
    [ -n "$pids" ] || return 0
    sleep 0.5
    i=$((i + 1))
  done
  pids="$(app_pids)"
  if [ -n "$pids" ]; then
    kill -KILL $pids 2>/dev/null || true
    # KILL 之后进程还要一点时间从进程表消失，别让调用方读到残留。
    i=0
    while [ "$i" -lt 20 ]; do
      if [ -z "$(app_pids)" ]; then
        return 0
      fi
      sleep 0.05
      i=$((i + 1))
    done
  fi
  return 0
}

printf '== Veyl TUN 开发包 ==\n'
printf '仓库：%s\n' "$ROOT"
printf '安装：%s\n' "$APP_DEST"
printf 'Team：%s\n' "$TEAM"
if [ "$BUILD_MODE" = "release" ]; then
  printf '工具链：%s\n' "$RUSTUP_TOOLCHAIN"
fi
printf '\n'

# ---- 0. 资源前置检查：缺了就在构建前失败，别让用户装上才发现 TUN 起不来 ----
RUNTIME_SRC="$ROOT/src-tauri/resources/runtime/sing-box"
[ -f "$RUNTIME_SRC" ] || die "缺少运行时：$RUNTIME_SRC
  先执行：node scripts/runtime/fetch-runtime.mjs"
RULES_ARCHIVE="$(ls "$ROOT"/src-tauri/resources/rules/veyl-rules-*.tar.zst 2>/dev/null | head -1)"
[ -n "$RULES_ARCHIVE" ] || die "缺少规则归档：src-tauri/resources/rules/veyl-rules-*.tar.zst
  先执行：npm run rules:fetch"

# ---- 1. 挑签名身份 ----
# 对端验签要求里写死了 Team ID（build.rs 编进 helper），所以证书的 Team 必须一致，
# 否则 App 装得上、连不上，而且编译期完全无感。
#
# Team 只能从证书的 OU 读：Apple Development 的 CN 括号里是证书 ID（例如
# 7983JC3HCR），不是 Team；只有 Developer ID 的 CN 括号才是 Team。按 CN 解析会把
# 本地开发证书误判成另一个 Team，构建时编进错误的常量，运行时与 helper 全部
# 验签失败（-67050）。
team_of() {
  security find-certificate -c "$1" -p 2>/dev/null \
    | openssl x509 -noout -subject -nameopt RFC2253 2>/dev/null \
    | sed -n 's/.*OU=\([A-Z0-9]\{10\}\).*/\1/p' \
    | head -1
}

identities() {
  security find-identity -v -p codesigning 2>/dev/null | sed -n 's/.*"\(.*\)".*/\1/p'
}

pick_identity() {
  if [ -n "${VEYL_DEV_ID_APP:-}" ]; then
    printf '%s\n' "$VEYL_DEV_ID_APP"
    return 0
  fi
  local name
  # Developer ID 优先：Apple Development 不一定被 SMAppService 接受（daemon 要求
  # 正式签名身份）。两个都只认 Team 对得上的。
  for prefix in "Developer ID Application:" "Apple Development:"; do
    while IFS= read -r name; do
      case "$name" in
        "$prefix"*)
          if [ "$(team_of "$name")" = "$TEAM" ]; then
            printf '%s\n' "$name"
            return 0
          fi
          ;;
      esac
    done <<EOF
$(identities)
EOF
  done
  return 1
}

IDENTITY="$(pick_identity || true)"
if [ -z "$IDENTITY" ]; then
  printf '可用的签名身份：\n' >&2
  identities | sed 's/^/  - /' >&2
  die "没有 Team 为 $TEAM 的可用签名证书。
  · 想用别的证书：设 VEYL_DEV_ID_APP=<完整证书名>，并同时把 VEYL_TEAM_ID 设成该证书的 Team
  · 例：VEYL_DEV_ID_APP=\"Developer ID Application: Yushian (Beijing) Technology Co., Ltd. (2XYK8RBB6M)\""
fi

IDENTITY_TEAM="$(team_of "$IDENTITY")"
[ "$IDENTITY_TEAM" = "$TEAM" ] || die "签名身份的 Team（${IDENTITY_TEAM:-未知}）与 VEYL_TEAM_ID（$TEAM）不一致。
  helper 的对端验签会拒绝这个 App，连不上。把 VEYL_TEAM_ID 改成 $IDENTITY_TEAM 后重试。"

case "$IDENTITY" in
  "Apple Development:"*) IDENTITY_KIND="development" ;;
  "Developer ID Application:"*) IDENTITY_KIND="developer-id" ;;
  *) IDENTITY_KIND="unknown" ;;
esac
printf '签名身份：%s（%s）\n\n' "$IDENTITY" "$IDENTITY_KIND"
if [ "$IDENTITY_KIND" != "developer-id" ]; then
  printf '若注册失败，用 VEYL_DEV_ID_APP 指定 Developer ID Application 证书重试\n\n'
fi

# ---- 2. 构建 ----
printf '[1/5] 构建 %s .app\n' "$TARGET_PROFILE"
export VEYL_TEAM_ID="$TEAM"
export VEYL_DEV_ID_APP="$IDENTITY"
# 开发证书不保证被 timestamp 服务接受；Developer ID 必须带时间戳。
# 调用方显式设置 VEYL_SIGN_TIMESTAMP 时尊重它（例如 Apple 时间戳服务不可达时
# 用 0 只做本机调试）；未设置时才按身份推导。
# 必须在签名运行时之前定下来——它决定运行时的签名内容。
if [ -z "${VEYL_SIGN_TIMESTAMP+x}" ]; then
  if [ "$IDENTITY_KIND" = "development" ]; then
    VEYL_SIGN_TIMESTAMP=0
  else
    VEYL_SIGN_TIMESTAMP=1
  fi
  export VEYL_SIGN_TIMESTAMP
fi
if [ "$IDENTITY_KIND" = "developer-id" ] && [ "${VEYL_SIGN_TIMESTAMP:-1}" = "0" ]; then
  printf '本地开发签名：不含安全时间戳（仅限本机调试，发布包不可用这种方式）\n\n'
fi
# shellcheck source=../packaging/lib/sign-macos.sh
source "$ROOT/scripts/packaging/lib/sign-macos.sh"

# 签名必须先于构建：build.rs 把运行时**签名后**的 sha256 编进主程序与 helper，
# 安装时按它校验随包副本。组装后再签会改字节，哈希必然对不上。
prepare_bundled_runtime "$RUNTIME_SRC" || die "签名随包运行时失败：$RUNTIME_SRC"

if [ "$BUILD_MODE" = "release" ]; then
  (cd "$ROOT" && npm run tauri -- build --bundles app)
else
  (cd "$ROOT" && npm run tauri -- build --debug --bundles app)
fi

[ -d "$APP_SRC" ] || die "找不到构建产物：$APP_SRC"

printf '\n[2/5] 构建特权助手与看门狗（%s）\n' "$TARGET_PROFILE"
# 这两个 bin 用**独立 target 目录**：`tauri build` 与 `cargo build --bin ...` 选中的
# 目标集合不同，cargo 对共享依赖（tauri / wry / objc2 …）的特性合并结果就不同，
# 共用 target/debug 时每运行一次脚本，主目录与助手目录会各自把对方的依赖重编一遍。
# 实测同一份 objc2 在两处编出两种特性组合（12:02 alloc,std / 12:03 +exception）。
# 分离后主目录只服务 tauri build，这里只服务助手，两边缓存都不会被对方作废。
# 代价：这套依赖多编一份（一次性），之后只有改动到的 crate 重编。
#
# 两个 bin 必须在**同一次** cargo 调用里构建：分开调用会各自重编一遍 `veyl` 包
# （实测 10.8s + 0.8s），合起来只编一次。
BINS_TARGET="${VEYL_BINS_TARGET:-${VEYL_DEV_BINS_TARGET:-$DEFAULT_BINS_TARGET}}"
(cd "$ROOT/src-tauri" && CARGO_TARGET_DIR="$BINS_TARGET" \
  cargo build $CARGO_PROFILE_ARG --bin veyl-helper --bin veyl-proxy-guard --features tauri/custom-protocol)
HELPER_SRC="$BINS_TARGET/$BIN_PROFILE_DIR/veyl-helper"
GUARD_SRC="$BINS_TARGET/$BIN_PROFILE_DIR/veyl-proxy-guard"
[ -f "$HELPER_SRC" ] || die "找不到 helper：$HELPER_SRC"
[ -f "$GUARD_SRC" ] || die "找不到代理看门狗：$GUARD_SRC"

# ---- 3. 组装包：helper / LaunchDaemon plist / 运行时 ----
# Tauri 不会把 [[bin]] 放进包，也不会带 resources/runtime（它只声明了 rules）。
printf '\n[3/5] 安装包内组件\n'
mkdir -p "$APP_SRC/Contents/MacOS"
cp "$HELPER_SRC" "$APP_SRC/Contents/MacOS/veyl-helper"
chmod 755 "$APP_SRC/Contents/MacOS/veyl-helper"

# 代理看门狗：App 异常退出后还原系统代理。与 helper 一样必须进 Contents/MacOS/
# 并签名（sign_app 会签名 Contents 下所有 Mach-O），否则 LaunchAgent 起不来。
cp "$GUARD_SRC" "$APP_SRC/Contents/MacOS/veyl-proxy-guard"
chmod 755 "$APP_SRC/Contents/MacOS/veyl-proxy-guard"

# 看门狗用用户级 LaunchAgent（SMAppService.agent）：plist 必须在包内。
LAUNCH_AGENTS_SRC="$ROOT/src-tauri/resources/launchd/com.veyl.proxyguard.plist"
[ -f "$LAUNCH_AGENTS_SRC" ] || die "缺少 $LAUNCH_AGENTS_SRC"
mkdir -p "$APP_SRC/Contents/Library/LaunchAgents"
cp "$LAUNCH_AGENTS_SRC" "$APP_SRC/Contents/Library/LaunchAgents/com.veyl.proxyguard.plist"

LAUNCHD_SRC="$ROOT/src-tauri/resources/launchd/com.veyl.helper.plist"
[ -f "$LAUNCHD_SRC" ] || die "缺少 $LAUNCHD_SRC"
mkdir -p "$APP_SRC/Contents/Library/LaunchDaemons"
cp "$LAUNCHD_SRC" "$APP_SRC/Contents/Library/LaunchDaemons/com.veyl.helper.plist"

mkdir -p "$APP_SRC/Contents/Resources/runtime"
cp "$RUNTIME_SRC" "$APP_SRC/Contents/Resources/runtime/sing-box"
chmod 755 "$APP_SRC/Contents/Resources/runtime/sing-box"
# 包里那份必须与构建时被哈希的源文件逐字节相同，否则哈希断言一定失败。
cmp -s "$RUNTIME_SRC" "$APP_SRC/Contents/Resources/runtime/sing-box" \
  || die "包内运行时与签名后的源文件不一致：$RUNTIME_SRC"

RULES_IN_APP="$(ls "$APP_SRC"/Contents/Resources/resources/rules/veyl-rules-*.tar.zst 2>/dev/null | head -1)"
[ -n "$RULES_IN_APP" ] || die "包内没有规则归档：$APP_SRC/Contents/Resources/resources/rules/
  Tauri 的 resources 映射与预期不符，TUN 的分流会起不来。检查 tauri.conf.json 的 bundle.resources。"

printf '  helper / LaunchDaemon / LaunchAgent / 运行时 / 规则归档 就位\n'

# ---- 4. 签名：与发布包同一套嵌套签名逻辑，只是不公证 ----
printf '\n[4/5] 签名\n'
# `sign_app` 内部已断言包内运行时的签名有效、identifier 是 `sing-box`、
# 签名身份与当前证书一致。macOS 的运行时判定用验签，不用编译期哈希。
sign_app "$APP_SRC"
codesign --verify --deep --strict --verbose=2 "$APP_SRC" >/dev/null
printf '  签名校验通过\n'

# ---- 5. 安装 ----
printf '\n[5/5] 安装到 %s\n' "$INSTALL_DIR"

# 替换正在运行的包会得到半新半旧的应用。默认拒绝，--kill-existing 时先结束。
EXECUTABLE="$(resolve_executable)" || die "读不到 CFBundleExecutable：$APP_DEST 与 $APP_SRC 都没有可解析的 Info.plist，无法识别 Veyl 进程"
[ -n "$EXECUTABLE" ] || die "Info.plist 里的 CFBundleExecutable 为空，无法识别 Veyl 进程"

RUNNING_PIDS="$(app_pids)"
if [ -n "$RUNNING_PIDS" ]; then
  if [ "$KILL_EXISTING" -eq 1 ]; then
    printf '发现正在运行的 %s（PID：%s），先结束它\n' \
      "$PRODUCT" "$(printf '%s' "$RUNNING_PIDS" | tr '\n' ' ')"
    terminate_app
    REMAINING="$(app_pids)"
    if [ -n "$REMAINING" ]; then
      die "结束旧实例失败（PID：$(printf '%s' "$REMAINING" | tr '\n' ' ')）。先手动退出再重试。"
    fi
    # ---- 租约/隧道时序（2026-11-25 定，改这里之前先看完） ----
    # TERM 旧 App 的那一刻内核就关掉它的 presence 租约，helper 随即开始
    # LEASE_LOSS_GRACE（20 秒）倒计时；倒计时里没有新租约就停隧道并退出。
    # 所以「装包 → 拉起新 App」必须在这 20 秒内完成，新 App 启动最早的后台
    # 动作就是登记 presence 租约，helper 一看到租约就撤销拆隧判定。
    #
    # 这里**不 bootout / 不 kill helper**：那会立刻拆掉用户正在用的隧道，
    # 也正是本脚本开头承诺不做的事（App 退出不等于隧道结束）。安装只替换磁盘
    # 文件，运行中的 helper 仍持有旧映像继续服务；新 App 的静默升级会等隧道
    # 断开后再换 helper（helper_update.rs 的 pending-until-disconnect）。
    # 如果哪天这条链路变慢（构建/签名挪到这里之后），20 秒会被顶穿，
    # 隧道会被当成「App 真没了」回收。
  else
    die "$PRODUCT 正在运行（PID：$(printf '%s' "$RUNNING_PIDS" | tr '\n' ' ')）。
  先退出 App（菜单里「退出 Veyl」），或加 --kill-existing 让脚本结束它。"
  fi
fi

# 只允许删这一个路径，避免 productName 读错时误删别处。
case "$APP_DEST" in
  "$INSTALL_DIR/$PRODUCT.app") ;;
  *) die "拒绝删除意外的路径：$APP_DEST" ;;
esac

if [ -e "$APP_DEST" ] && [ ! -w "$(dirname "$APP_DEST")" ]; then
  die "没有权限替换 $APP_DEST。用管理员账号运行。"
fi

# 先装到同目录的临时路径并验签，成功后再换上去：
# 直接 `rm -rf` 旧包再 ditto，一旦 ditto 失败，daemon 的 BundleProgram
# 就指着一个不存在的路径了。
STAGING="$INSTALL_DIR/.$PRODUCT.app.staging.$$"
BACKUP="$INSTALL_DIR/.$PRODUCT.app.previous.$$"
cleanup_staging() {
  rm -rf "$STAGING" 2>/dev/null || true
  # 信号可能正好打断在「旧包已挪走、新包还没就位」之间：把旧包移回来，
  # 否则 daemon 的 BundleProgram 会指向一个不存在的路径。
  if [ -e "$BACKUP" ] && [ ! -e "$APP_DEST" ]; then
    mv "$BACKUP" "$APP_DEST" 2>/dev/null || true
  fi
}
trap cleanup_staging EXIT

rm -rf "$STAGING" 2>/dev/null || true
ditto "$APP_SRC" "$STAGING" 2>/dev/null || die "没有权限写入 $INSTALL_DIR。用管理员账号运行。"
codesign --verify --deep --strict "$STAGING" >/dev/null 2>&1 \
  || die "临时副本验签失败，旧包保持原样：$APP_DEST"

if [ -e "$APP_DEST" ]; then
  mv "$APP_DEST" "$BACKUP" 2>/dev/null || die "没有权限替换 $APP_DEST。用管理员账号运行。"
fi
if ! mv "$STAGING" "$APP_DEST" 2>/dev/null; then
  if [ -e "$BACKUP" ]; then
    mv "$BACKUP" "$APP_DEST" 2>/dev/null || true
  fi
  die "替换 $APP_DEST 失败，已尝试恢复旧包"
fi
rm -rf "$BACKUP" 2>/dev/null || true
trap - EXIT
touch "$APP_DEST"
printf '  已安装：%s\n' "$APP_DEST"

# 构建产物被 LaunchServices 注册后，启动台会出现第二个 Veyl；从产物启动时
# 运行时不在 /Applications 下，连接必然报 runtime_missing。只注销这一个路径，
# 不碰 /Applications 那份，也不整库重建（-kill -r 会清掉用户的启动台布局）。
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -u "$APP_SRC" 2>/dev/null || true

print_next_steps() {
  cat <<EOF

完成。下一步：
  1. 新建或选择一套 TUN 配置，点「连接」。
  2. 首次会**失败一次**并打开「系统设置 › 登录项与扩展」——这是预期行为。
  3. 打开 Veyl 的后台助手开关，回到 App 再点一次「连接」。
  4. 失败时看这两处：
       $APP_DEST/Contents/MacOS/veyl-helper 的 stderr（统一日志：log show --predicate 'process == "veyl-helper"' --last 5m）
       ~/$DATA_DIR_NAME/helper-logs/sing-box.log

注意：换过签名证书后，旧的 daemon 注册可能还在，导致注册失败。那时先卸载助手（M4 的入口），
或手工：sudo launchctl bootout system/com.veyl.helper

TUN 是独立进程：关闭 App 不会断开连接。若 TUN 仍在运行，请在 App 内断开——
本脚本不会去 kill helper 或 bootout daemon。
EOF
}

# 前台运行期间的生命周期：脚本退出（含 Ctrl-C）时收掉自己起的这个实例。
APP_PID=""
LOG_FILE=""

cleanup_app() {
  [ -n "${APP_PID:-}" ] || return 0
  kill -0 "$APP_PID" 2>/dev/null || return 0
  kill -TERM "$APP_PID" 2>/dev/null || true
  local i=0
  while [ "$i" -lt 10 ]; do
    kill -0 "$APP_PID" 2>/dev/null || return 0
    sleep 0.5
    i=$((i + 1))
  done
  kill -KILL "$APP_PID" 2>/dev/null || true
  return 0
}

on_exit() {
  cleanup_app
  if [ -n "${LOG_FILE:-}" ]; then
    printf '\n日志：%s\n' "$LOG_FILE"
  fi
}

run_foreground() {
  local bin="$APP_DEST/Contents/MacOS/$EXECUTABLE"
  [ -x "$bin" ] || die "找不到可执行文件：$bin"

  local log_dir="$ROOT/build/logs"
  mkdir -p "$log_dir" || die "无法创建日志目录：$log_dir"
  LOG_FILE="$log_dir/tun-dev-$(date +%Y%m%d-%H%M%S).log"

  printf '\n前台启动：%s\n日志：%s\n应用日志：%s\n按 Ctrl-C 结束。\n\n' "$bin" "$LOG_FILE" "$APP_LOG_DIR"

  local started
  started="$(date +%s)"

  # 直接执行包内二进制：Bundle.main 仍解析到 .app，SMAppService 的行为与 open 一致。
  # 万一实测不一致，退回 `open -W` 并按进程组结束。
  "$bin" > >(tee -a "$LOG_FILE") 2>&1 &
  APP_PID=$!

  # wait 被信号打断时返回非零，交给 trap 收尾。
  local status=0
  wait "$APP_PID" || status=$?
  APP_PID=""
  # 给 tee 一点时间把最后几行刷进文件。
  sleep 0.2

  # 2 秒内退出却还有同名进程：单实例插件挡住了新实例，旧进程没死。
  # 这不能静默——用户会以为已经换上新构建。
  if [ $(( $(date +%s) - started )) -le 2 ]; then
    local others
    others="$(app_pids)"
    if [ -n "$others" ]; then
      printf '\n错误：旧实例仍在运行（PID：%s），新实例已退出（单实例保护）。\n' \
        "$(printf '%s' "$others" | tr '\n' ' ')" >&2
      printf '先退出旧实例，或用 --kill-existing 重跑本脚本。\n' >&2
      return 1
    fi
  fi

  if [ "$status" -ne 0 ]; then
    printf '\nApp 退出码：%s\n' "$status"
  fi
  return "$status"
}

print_next_steps

case "$LAUNCH_MODE" in
  none)
    ;;
  detach)
    bin="$APP_DEST/Contents/MacOS/$EXECUTABLE"
    [ -x "$bin" ] || die "找不到可执行文件：$bin"
    log_dir="$ROOT/build/logs"
    mkdir -p "$log_dir" || die "无法创建日志目录：$log_dir"
    LOG_FILE="$log_dir/tun-dev-$(date +%Y%m%d-%H%M%S).log"
    # 直接执行包内二进制而不是 `open`：`open` 不继承 RUST_LOG，日志会掉到 info。
    nohup "$bin" >> "$LOG_FILE" 2>&1 &
    APP_PID=$!
    printf '\n已在后台启动：%s（PID %s）\n日志：%s\n应用日志：%s\n' \
      "$APP_DEST" "$APP_PID" "$LOG_FILE" "$APP_LOG_DIR"
    ;;
  foreground)
    trap on_exit EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    run_foreground
    ;;
esac
