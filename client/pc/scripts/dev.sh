#!/usr/bin/env bash
#
# 用法：
#   bash client/pc/scripts/dev.sh                 构建 debug .app → 签名 → 安装 → 前台启动
#   bash client/pc/scripts/dev.sh --detach        装完即返回（App 在后台跑）
#   bash client/pc/scripts/dev.sh --no-open       只构建与安装，不启动
#   bash client/pc/scripts/dev.sh --kill-existing 安装前先结束正在运行的实例
#                           （先走正常退出，会断开隧道；超时才强制结束）
#   bash client/pc/scripts/dev.sh --help
#
# 形态与主客户端的 scripts/dev/tun-dev.sh 一致：TUN 在开发态用 `tauri dev` **测不了**
# （SMAppService 只认已签名 .app 里 `Contents/Library/LaunchDaemons/` 下的 plist），
# 所以这里走和发布包同一条「构建 → 签名 → 装进 /Applications → 由 App 注册 daemon」
# 的路径，只是构建配置换成 debug、不公证。
# 特权 helper、代理看门狗、随包 runtime 与规则都由 scripts/lib/tun-macos.sh 装进 .app。
#
# 改了 helper 代码：构建只替换包内二进制，launchd 里已加载的 helper 仍跑旧映像。
# App 启动后检测到不一致，会在隧道断开 5 秒后自动换新，不打断连接；连接前也会
# 再检查一次，旧 helper 不支持静默换新时会请求一次管理员授权。要立刻生效：
#   sudo launchctl kickstart -k system/com.veyl.cli.helper
#
# 环境变量：
#   VEYL_CLI_INSTALL_DIR    安装目录，默认 /Applications
#   VEYL_CLI_SIGN_IDENTITY  签名证书名；不设则自动选 Developer ID Application
#                           （同 Team）；找不到才 ad-hoc（仅本机可运行，TUN 连不上）
#   RUST_LOG                终端日志级别，debug 构建才生效（`debug` / `veyl=debug`）
#
# 前置：macOS、node/npm、cargo、Xcode Command Line Tools；
#       先在本目录执行过 `npm install`。
#
# 日志：client/pc/build/logs/dev-<时间戳>.log

set -euo pipefail

# 默认 4 个 cargo 并行任务（约等于性能核数），可用同名环境变量覆盖。
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL_DIR="${VEYL_CLI_INSTALL_DIR:-/Applications}"
BUILD_DIR="$ROOT/build"
NO_OPEN=0
DETACH=0
KILL_EXISTING=0

# 建锁要早于任何 die()：die 里会还锁，函数得先在。
# shellcheck source=lib/build-lock.sh
source "$ROOT/scripts/lib/build-lock.sh"

die() {
  release_build_lock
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
    -h|--help) usage; exit 0 ;;
    *) printf '错误：未知参数 %s\n' "$arg" >&2; exit 2 ;;
  esac
done

if [ "$NO_OPEN" -eq 1 ] && [ "$DETACH" -eq 1 ]; then
  die "--no-open 与 --detach 不能同时使用"
fi

[ "$(uname -s)" = "Darwin" ] || die "dev.sh 只能在 macOS 上运行；Windows 用 scripts/dev.ps1"

for tool in node npm cargo python3 codesign ditto plutil pgrep; do
  command -v "$tool" >/dev/null 2>&1 || die "缺少命令：$tool"
done

[ -d "$ROOT/node_modules" ] || die "缺少 node_modules。先执行：cd \"$ROOT\" && npm install"

PRODUCT="$(python3 - "$ROOT/src-tauri/tauri.conf.json" <<'PY'
import json, sys
print(json.load(open(sys.argv[1], encoding="utf-8"))["productName"])
PY
)"
[ -n "$PRODUCT" ] || die "读取 productName 失败"

APP_SRC="$ROOT/src-tauri/target/debug/bundle/macos/$PRODUCT.app"
APP_DEST="$INSTALL_DIR/$PRODUCT.app"

# shellcheck source=lib/tun-macos.sh
source "$ROOT/scripts/lib/tun-macos.sh"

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

app_pids() {
  [ -n "${EXECUTABLE:-}" ] || return 0
  {
    pgrep -f "$APP_DEST/Contents/MacOS/$EXECUTABLE" 2>/dev/null || true
    pgrep -f "$APP_SRC/Contents/MacOS/$EXECUTABLE" 2>/dev/null || true
  } | sort -u
}

terminate_app() {
  local pids i bundle_id
  pids="$(app_pids)"
  [ -n "$pids" ] || return 0

  # 先走正常退出：App 的退出路径（RunEvent::Exit → disconnect_blocking）会停隧道、
  # 还原 DNS/代理。只发 TERM 不会经过 Tauri 的退出回调，helper 会按 presence 租约
  # 保留隧道 20 秒；新实例在这个窗口内启动就会接管，表现为「启动即已连接」。
  # 退出清理预算 15 秒，这里等 20 秒；Apple Event 发不出去或超时才退回 TERM。
  if command -v osascript >/dev/null 2>&1; then
    bundle_id="$(plutil -extract CFBundleIdentifier raw "$APP_DEST/Contents/Info.plist" 2>/dev/null || true)"
    [ -n "$bundle_id" ] || bundle_id="io.github.aiwithblockchain.veyl.cli"
    printf '  先让 App 正常退出（会断开隧道）…\n'
    if osascript -e "tell application id \"$bundle_id\" to quit" >/dev/null 2>&1; then
      i=0
      while [ "$i" -lt 40 ]; do
        pids="$(app_pids)"
        [ -n "$pids" ] || return 0
        sleep 0.5
        i=$((i + 1))
      done
      printf '  正常退出超时，改为发送 TERM\n'
    else
      # 多半是没给自动化权限：不空等 20 秒，直接退回 TERM。
      printf '  Apple Event 退出不可用，改为发送 TERM\n'
    fi
  fi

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
  [ -n "$pids" ] && kill -KILL $pids 2>/dev/null || true
  i=0
  while [ "$i" -lt 20 ]; do
    [ -z "$(app_pids)" ] && return 0
    sleep 0.05
    i=$((i + 1))
  done
  return 0
}

printf '== veyl-cli 开发包 ==\n'
printf '目录：%s\n' "$ROOT"
printf '安装：%s\n\n' "$APP_DEST"

acquire_build_lock "$BUILD_DIR/build.lock"
printf '[准备] 随包运行时与规则\n'
prepare_tun_artifacts || die "准备随包运行时/规则失败"
CLI_SIGN_ID="${CLI_SIGN_ID:-}"

printf '\n[构建] 特权 helper 与代理看门狗\n'
# 必须先于 .app：Tauri 的打包阶段要求 crate 里每个 [[bin]] 已经在目标目录里，
# 否则会报 `... does not exist`。
(cd "$ROOT/src-tauri" && cargo build --bin veyl-cli-helper --bin veyl-cli-proxy-guard) \
  || die "构建 helper / 看门狗失败"

printf '\n[1/4] 构建 debug .app\n'
(cd "$ROOT" && npm run tauri -- build --debug --bundles app)
[ -d "$APP_SRC" ] || die "找不到构建产物：$APP_SRC"

assemble_tun_bundle "$APP_SRC" "$ROOT/src-tauri/target/debug/veyl-cli-helper" \
  "$ROOT/src-tauri/target/debug/veyl-cli-proxy-guard" || die "组装 .app 失败"

printf '\n[2/4] 签名\n'
if [ -n "${CLI_SIGN_ID:-}" ]; then
  printf '  签名身份：%s（Team %s）\n' "$CLI_SIGN_ID" "$CLI_TEAM_ID"
fi
sign_cli_app "$APP_SRC" || die "签名失败"
codesign --verify --deep --strict "$APP_SRC" >/dev/null || die "签名校验失败"
printf '  签名校验通过\n'

printf '\n[3/4] 安装到 %s\n' "$INSTALL_DIR"
EXECUTABLE="$(resolve_executable)" || die "读不到 CFBundleExecutable，无法识别 veyl-cli 进程"

RUNNING_PIDS="$(app_pids)"
if [ -n "$RUNNING_PIDS" ]; then
  if [ "$KILL_EXISTING" -eq 1 ]; then
    printf '  结束正在运行的实例：%s\n' "$(printf '%s' "$RUNNING_PIDS" | tr '\n' ' ')"
    terminate_app
    [ -z "$(app_pids)" ] || die "结束旧实例失败，先手动退出再重试"
  else
    die "$PRODUCT 正在运行（PID：$(printf '%s' "$RUNNING_PIDS" | tr '\n' ' ')）。
  先退出 App，或加 --kill-existing。"
  fi
fi

case "$APP_DEST" in
  "$INSTALL_DIR/$PRODUCT.app") ;;
  *) die "拒绝删除意外的路径：$APP_DEST" ;;
esac

[ -w "$INSTALL_DIR" ] || die "没有权限写入 $INSTALL_DIR。用有权限的账号运行，或设置 VEYL_CLI_INSTALL_DIR"

STAGING="$INSTALL_DIR/.$PRODUCT.app.staging.$$"
BACKUP="$INSTALL_DIR/.$PRODUCT.app.previous.$$"
cleanup_staging() {
  rm -rf "$STAGING" 2>/dev/null || true
  if [ -e "$BACKUP" ] && [ ! -e "$APP_DEST" ]; then
    mv "$BACKUP" "$APP_DEST" 2>/dev/null || true
  fi
}
# 这里会顶掉 build-lock.sh 挂的 EXIT 清理，所以要把还锁也接上。
trap 'cleanup_staging; release_build_lock' EXIT

rm -rf "$STAGING" 2>/dev/null || true
ditto "$APP_SRC" "$STAGING"
codesign --verify --deep --strict "$STAGING" >/dev/null 2>&1 \
  || die "临时副本验签失败，旧包保持原样"

if [ -e "$APP_DEST" ]; then
  mv "$APP_DEST" "$BACKUP"
fi
if ! mv "$STAGING" "$APP_DEST"; then
  [ -e "$BACKUP" ] && mv "$BACKUP" "$APP_DEST" 2>/dev/null || true
  die "替换 $APP_DEST 失败"
fi
rm -rf "$BACKUP" 2>/dev/null || true
trap - EXIT
release_build_lock
printf '  已安装：%s\n' "$APP_DEST"

# 构建产物被 LaunchServices 注册后，启动台会出现第二个 veyl-cli。
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -u "$APP_SRC" 2>/dev/null || true

printf '\n[4/4] 启动\n'
BIN="$APP_DEST/Contents/MacOS/$EXECUTABLE"
[ -x "$BIN" ] || die "找不到可执行文件：$BIN"

LOG_DIR="$BUILD_DIR/logs"
mkdir -p "$LOG_DIR"
LOG_FILE="$LOG_DIR/dev-$(date +%Y%m%d-%H%M%S).log"

APP_PID=""
cleanup_app() {
  [ -n "${APP_PID:-}" ] || return 0
  kill -0 "$APP_PID" 2>/dev/null || return 0
  kill -TERM "$APP_PID" 2>/dev/null || true
  sleep 0.5
  kill -KILL "$APP_PID" 2>/dev/null || true
}

if [ "$NO_OPEN" -eq 1 ]; then
  printf '  已跳过启动（--no-open）\n'
elif [ "$DETACH" -eq 1 ]; then
  nohup "$BIN" >> "$LOG_FILE" 2>&1 &
  printf '  已在后台启动（PID %s）\n日志：%s\n' "$!" "$LOG_FILE"
else
  printf '  前台启动，Ctrl-C 结束\n日志：%s\n\n' "$LOG_FILE"
  trap cleanup_app EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  "$BIN" > >(tee -a "$LOG_FILE") 2>&1 &
  APP_PID=$!
  status=0
  wait "$APP_PID" || status=$?
  APP_PID=""
  printf '\nApp 退出码：%s\n' "$status"
  exit "$status"
fi
