#!/usr/bin/env bash
# 构建 libbox.aar（sing-box v1.14.4）并放入 veyl-tunnel 插件的 android/libs/。
#
# 用法：
#   bash client/Android/scripts/build-libbox-android.sh
#
# 环境变量（可选）：
#   VEYL_LIBBOX_BUILD_DIR  源码与产物的构建目录，默认 ~/.cache/veyl-android/libbox/<tag>
#   VEYL_LIBBOX_PLATFORMS  gomobile 目标，默认 android/arm64,android/arm（只出 arm64-v8a + armeabi-v7a）；
#                          需要全 ABI 时设为 android
#   JAVA_HOME              JDK 17；未设置时在 macOS 上用 /usr/libexec/java_home -v 17 探测
#   ANDROID_HOME           Android SDK；未设置时探测常见路径
#   ANDROID_NDK_HOME       NDK；优先级：本变量 > <sdk>/ndk/28.0.13004108 > <sdk>/ndk 下最高版本
#
# 工具链要求（缺一即报错，脚本不会自动安装）：
#   - go >= 1.25.5（sing-box go.mod）
#   - OpenJDK 17（build_libbox 强校验 `java --version` 含 "openjdk 17"）
#   - Android SDK：licenses/android-sdk-license、build-tools、platforms/android-24+（含 android.jar）
#   - Android NDK 28.0.13004108（脚本可用其它版本，但会警告不可复现）
#   - $(go env GOPATH)/bin 下同时有 gomobile 与 gobind（github.com/sagernet/gomobile v0.1.12）
#
# 首次运行需要网络（go module 下载 + git clone）。

set -euo pipefail

SING_BOX_REPO="https://github.com/SagerNet/sing-box.git"
SING_BOX_TAG="v1.14.4"
GOMOBILE_MODULE="github.com/sagernet/gomobile"
GOMOBILE_VERSION="v0.1.12"
NDK_FIXED_VERSION="28.0.13004108"
LIBBOX_PLATFORMS="${VEYL_LIBBOX_PLATFORMS:-android/arm64,android/arm}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
PLUGIN_ANDROID_DIR="$(cd "$SCRIPT_DIR/../src-tauri/plugins/veyl-tunnel/android" && pwd -P)"
LIBBOX_AAR="$PLUGIN_ANDROID_DIR/libs/libbox.aar"
BUILD_ROOT="${VEYL_LIBBOX_BUILD_DIR:-$HOME/.cache/veyl-android/libbox/$SING_BOX_TAG}"
SRC_DIR="$BUILD_ROOT/src"

log() { printf '==> %s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

require_file() {
  [ -f "$1" ] || die "$2"
}

# ---------- go / git ----------
command -v go >/dev/null 2>&1 || die "未找到 go。安装 Go >= 1.25.5 后重试（macOS: brew install go）。"
command -v git >/dev/null 2>&1 || die "未找到 git。安装 git 后重试。"
GO_VERSION="$(go version | awk '{print $3}')"
log "go: $GO_VERSION"

# ---------- JDK 17 ----------
JAVA_BIN=""
if [ -n "${JAVA_HOME:-}" ] && [ -x "${JAVA_HOME}/bin/java" ]; then
  JAVA_BIN="$JAVA_HOME/bin/java"
elif [ "$(uname -s)" = "Darwin" ] && /usr/libexec/java_home -v 17 >/dev/null 2>&1; then
  JAVA_HOME="$(/usr/libexec/java_home -v 17)"
  JAVA_BIN="$JAVA_HOME/bin/java"
else
  JAVA_BIN="$(command -v java || true)"
fi
[ -n "$JAVA_BIN" ] && [ -x "$JAVA_BIN" ] || die "未找到 java。安装 OpenJDK 17（macOS: brew install --cask temurin@17）后重试。"
JAVA_VERSION="$("$JAVA_BIN" --version 2>&1 | sed -n '1p' || true)"
[ -n "${JAVA_VERSION:-}" ] || die "无法执行 $JAVA_BIN --version"
case "$JAVA_VERSION" in
  *"openjdk 17"*) ;;
  *) die "需要 OpenJDK 17（build_libbox 强校验），当前 java: $JAVA_VERSION" ;;
esac
# PATH 上的 java 可能是 Homebrew 符号链接；用 java.home 反推真实 JAVA_HOME。
if [ -z "${JAVA_HOME:-}" ] || [ ! -x "$JAVA_HOME/bin/java" ]; then
  JAVA_HOME="$("$JAVA_BIN" -XshowSettings:properties -version 2>&1 | awk -F'= ' '/java.home =/ { print $2; exit }' || true)"
fi
[ -n "${JAVA_HOME:-}" ] && [ -x "$JAVA_HOME/bin/java" ] || die "无法确定 JAVA_HOME（java.home 解析失败），请显式设置 JAVA_HOME 指向 JDK 17。"
export JAVA_HOME
log "java: ${JAVA_VERSION}（JAVA_HOME=${JAVA_HOME}）"

# ---------- Android SDK ----------
SDK_CANDIDATES=(
  "${ANDROID_HOME:-}"
  "${ANDROID_SDK_ROOT:-}"
  "$HOME/Android/Sdk"
  "$HOME/.local/lib/android/sdk"
  "$HOME/Library/Android/sdk"
)
ANDROID_HOME=""
for candidate in "${SDK_CANDIDATES[@]}"; do
  [ -n "$candidate" ] || continue
  if [ -f "$candidate/licenses/android-sdk-license" ]; then
    ANDROID_HOME="$candidate"
    break
  fi
done
[ -n "$ANDROID_HOME" ] || die "未找到 Android SDK（需要 <sdk>/licenses/android-sdk-license）。设置 ANDROID_HOME 并用 sdkmanager --licenses 接受许可后重试。"
export ANDROID_HOME
log "android sdk: $ANDROID_HOME"

BUILD_TOOLS_DIR="$ANDROID_HOME/build-tools"
if [ ! -d "$BUILD_TOOLS_DIR" ] || [ -z "$(ls -A "$BUILD_TOOLS_DIR" 2>/dev/null || true)" ]; then
  die "缺少 Android build-tools（${BUILD_TOOLS_DIR}）。安装：sdkmanager \"build-tools;37.0.0\"。"
fi

# gomobile 的 bootClasspath 取 platforms/android-<api> 里 >= api 的最新一个 android.jar；
# build_libbox 会构建 API 24 与 21 两个变体，所以至少要有一个 >= 24 的 platform。
API_LEVEL=""
API_JAR=""
for dir in "$ANDROID_HOME"/platforms/android-*; do
  [ -d "$dir" ] || continue
  level="${dir##*/android-}"
  case "$level" in *[!0-9]*) continue ;; esac
  [ -f "$dir/android.jar" ] || continue
  [ "$level" -ge 24 ] || continue
  if [ -z "$API_LEVEL" ] || [ "$level" -gt "$API_LEVEL" ]; then
    API_LEVEL="$level"
    API_JAR="$dir/android.jar"
  fi
done
[ -n "$API_JAR" ] || die "缺少 Android platform（需要 platforms/android-24 及以上且含 android.jar）。安装：sdkmanager \"platforms;android-24\"。"
log "android platform: android-$API_LEVEL"

# ---------- Android NDK ----------
ENV_NDK_HOME="${ANDROID_NDK_HOME:-}"
ANDROID_NDK_HOME=""
if [ -n "$ENV_NDK_HOME" ] && [ -f "$ENV_NDK_HOME/source.properties" ]; then
  ANDROID_NDK_HOME="$ENV_NDK_HOME"
elif [ -f "$ANDROID_HOME/ndk/$NDK_FIXED_VERSION/source.properties" ]; then
  ANDROID_NDK_HOME="$ANDROID_HOME/ndk/$NDK_FIXED_VERSION"
else
  HIGHEST_NDK="$(find "$ANDROID_HOME/ndk" -mindepth 1 -maxdepth 1 -type d 2>/dev/null | sed 's#.*/##' | sort -V | tail -n 1 || true)"
  if [ -n "$HIGHEST_NDK" ] && [ -f "$ANDROID_HOME/ndk/$HIGHEST_NDK/source.properties" ]; then
    ANDROID_NDK_HOME="$ANDROID_HOME/ndk/$HIGHEST_NDK"
  fi
fi
[ -n "$ANDROID_NDK_HOME" ] || die "未找到 Android NDK。安装 NDK $NDK_FIXED_VERSION 后重试（sdkmanager \"ndk;$NDK_FIXED_VERSION\"）。"
export ANDROID_NDK_HOME
if [ "$(basename "$ANDROID_NDK_HOME")" != "$NDK_FIXED_VERSION" ]; then
  warn "NDK 版本是 $(basename "$ANDROID_NDK_HOME")，sing-box 锁定的可复现版本是 ${NDK_FIXED_VERSION}；产物可能与其官方构建不完全一致。"
fi
log "android ndk: $ANDROID_NDK_HOME"

# ---------- gomobile / gobind ----------
GOPATH_BIN="$(go env GOPATH)/bin"
if [ ! -x "$GOPATH_BIN/gomobile" ] || [ ! -x "$GOPATH_BIN/gobind" ]; then
  die "缺少 gomobile/gobind（${GOPATH_BIN}）。安装：
  go install $GOMOBILE_MODULE/cmd/gomobile@$GOMOBILE_VERSION
  go install $GOMOBILE_MODULE/cmd/gobind@$GOMOBILE_VERSION"
fi
# gomobile 用 exec.LookPath 找 gobind，必须保证它所在目录在 PATH 里。
case ":$PATH:" in
  *":$GOPATH_BIN:"*) ;;
  *) export PATH="$GOPATH_BIN:$PATH" ;;
esac
GOMOBILE_INSTALLED="$(go version -m "$GOPATH_BIN/gomobile" 2>/dev/null | awk '$1 == "mod" { print $3; exit }' || true)"
if [ "$GOMOBILE_INSTALLED" != "$GOMOBILE_VERSION" ]; then
  warn "已安装 gomobile ${GOMOBILE_INSTALLED:-unknown}，sing-box v1.14.4 对应 ${GOMOBILE_VERSION}；如需可复现构建：
  go install $GOMOBILE_MODULE/cmd/gomobile@$GOMOBILE_VERSION
  go install $GOMOBILE_MODULE/cmd/gobind@$GOMOBILE_VERSION"
fi
log "gomobile: ${GOMOBILE_INSTALLED:-unknown}（${GOPATH_BIN}）"

# ---------- 源码 ----------
mkdir -p "$BUILD_ROOT"
if [ -d "$SRC_DIR/.git" ]; then
  REMOTE_URL="$(git -C "$SRC_DIR" remote get-url origin 2>/dev/null || true)"
  case "$REMOTE_URL" in
    "$SING_BOX_REPO" | "${SING_BOX_REPO%.git}") ;;
    *) die "构建目录 $SRC_DIR 的 origin 是 ${REMOTE_URL:-<空>}，不是 sing-box。请用 VEYL_LIBBOX_BUILD_DIR 指定其它目录，或删除该目录后重试。" ;;
  esac
  CURRENT_TAG="$(git -C "$SRC_DIR" describe --tags --exact-match 2>/dev/null || true)"
  if [ "$CURRENT_TAG" != "$SING_BOX_TAG" ]; then
    log "切换 sing-box 到 $SING_BOX_TAG"
    git -C "$SRC_DIR" fetch --depth 1 origin "refs/tags/$SING_BOX_TAG:refs/tags/$SING_BOX_TAG"
    git -C "$SRC_DIR" checkout -f "$SING_BOX_TAG"
  fi
elif [ -e "$SRC_DIR" ]; then
  die "$SRC_DIR 已存在但不是 git 仓库。删除该目录后重试。"
else
  log "clone sing-box $SING_BOX_TAG 到 $SRC_DIR"
  git clone --depth 1 --branch "$SING_BOX_TAG" "$SING_BOX_REPO" "$SRC_DIR"
fi
SRC_REV="$(git -C "$SRC_DIR" rev-parse HEAD)"
[ "$(git -C "$SRC_DIR" describe --tags --exact-match 2>/dev/null || true)" = "$SING_BOX_TAG" ] \
  || die "sing-box 源码不在 $SING_BOX_TAG 上：$SRC_DIR"

# ---------- 构建 ----------
log "构建 libbox（target: ${LIBBOX_PLATFORMS}；首次需下载 Go 模块，耗时较长）"
(
  cd "$SRC_DIR"
  go run ./cmd/internal/build_libbox -target android -platform "$LIBBOX_PLATFORMS"
)
require_file "$SRC_DIR/libbox.aar" "libbox 构建失败：未产出 $SRC_DIR/libbox.aar"

# ---------- 安装 ----------
mkdir -p "$(dirname "$LIBBOX_AAR")"
cp -f "$SRC_DIR/libbox.aar" "$LIBBOX_AAR"

if command -v shasum >/dev/null 2>&1; then
  SHA256="$(shasum -a 256 "$LIBBOX_AAR" | awk '{print $1}')"
else
  SHA256="$(sha256sum "$LIBBOX_AAR" | awk '{print $1}')"
fi
printf '%s  %s\n' "$SHA256" "libbox.aar" > "$LIBBOX_AAR.sha256"

log "已写入 $LIBBOX_AAR"
printf 'sha256: %s\n' "$SHA256"
printf 'sing-box: %s (%s)\n' "$SING_BOX_TAG" "$SRC_REV"
printf 'platforms: %s\n' "$LIBBOX_PLATFORMS"
printf 'go: %s\n' "$GO_VERSION"
printf 'java: %s\n' "$JAVA_VERSION"
printf 'android sdk: %s\n' "$ANDROID_HOME"
printf 'android ndk: %s\n' "$ANDROID_NDK_HOME"
printf 'gomobile: %s\n' "${GOMOBILE_INSTALLED:-unknown}"
