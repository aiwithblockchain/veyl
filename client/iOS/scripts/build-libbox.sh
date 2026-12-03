#!/usr/bin/env bash
# 构建 iOS 用的 Libbox.xcframework（sing-box libbox）。
#
# 用法（在 client/iOS 下）：
#   bash scripts/build-libbox.sh
#
# 可选环境变量：
#   LIBBOX_VERSION   默认 v1.14.4
#   LIBBOX_PLATFORMS 默认 ios,iossimulator
#   VEYL_LIBBOX_CACHE 源码缓存目录，默认 ~/Library/Caches/veyl/sing-box
#
# 产物：src-tauri/ios/build/Libbox.xcframework（不入库）
#      同目录下 .sha256 与 .build-info 记录指纹与工具链版本。
# 网络受限时先导出 HTTPS_PROXY（Go modules 与 git clone 都会用到）。
set -euo pipefail

VERSION="${LIBBOX_VERSION:-v1.14.4}"
PLATFORMS="${LIBBOX_PLATFORMS:-ios,iossimulator}"
GOMODULE_VERSION="v0.1.13"

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CACHE_ROOT="${VEYL_LIBBOX_CACHE:-$HOME/Library/Caches/veyl/sing-box}"
SRC_DIR="$CACHE_ROOT/$VERSION"
OUT_DIR="$ROOT/src-tauri/ios/build"
FRAMEWORK="$OUT_DIR/Libbox.xcframework"
SHA_FILE="$FRAMEWORK.sha256"
INFO_FILE="$FRAMEWORK.build-info"

hash_framework() {
  local dir="$1"
  (
    cd "$dir"
    find . -type f ! -name '.DS_Store' -print0 \
      | LC_ALL=C sort -z \
      | xargs -0 shasum -a 256 \
      | shasum -a 256 \
      | awk '{print $1}'
  )
}

if [ ! -d "$SRC_DIR/.git" ]; then
  if [ -d "$SRC_DIR" ]; then
    echo "缓存目录存在但不是 git 仓库：$SRC_DIR" >&2
    echo "请删除后重跑。" >&2
    exit 1
  fi
  echo "==> 克隆 sing-box $VERSION 到 $SRC_DIR"
  mkdir -p "$CACHE_ROOT"
  git -c http.version=HTTP/1.1 clone --depth 1 --branch "$VERSION" \
    https://github.com/SagerNet/sing-box.git "$SRC_DIR"
fi

if [ -d "$FRAMEWORK" ] && [ -f "$SHA_FILE" ]; then
  recorded="$(awk '{print $1}' "$SHA_FILE")"
  current="$(hash_framework "$FRAMEWORK")"
  if [ "$recorded" = "$current" ]; then
    echo "==> 已是最新：$FRAMEWORK"
    echo "    sha256 $current"
    exit 0
  fi
fi

if ! command -v gomobile >/dev/null 2>&1; then
  echo "==> 安装 sagernet gomobile $GOMODULE_VERSION"
  go install "github.com/sagernet/gomobile/cmd/gomobile@$GOMODULE_VERSION"
  go install "github.com/sagernet/gomobile/cmd/gobind@$GOMODULE_VERSION"
fi

echo "==> 构建 libbox（$VERSION，$PLATFORMS，官方 tags 含 with_gvisor）"
cd "$SRC_DIR"
rm -rf Libbox.xcframework
go run ./cmd/internal/build_libbox -target apple -platform "$PLATFORMS"

echo "==> 安装到 $OUT_DIR"
rm -rf "$FRAMEWORK"
mkdir -p "$OUT_DIR"
mv "$SRC_DIR/Libbox.xcframework" "$FRAMEWORK"

SHA="$(hash_framework "$FRAMEWORK")"
printf '%s  %s\n' "$SHA" "Libbox.xcframework" > "$SHA_FILE"

GOMOBILE_INFO="$(go version -m "$(command -v gomobile)" 2>/dev/null | awk '$1=="mod"{print $2" "$3}' || true)"
cat > "$INFO_FILE" <<EOF
version=$VERSION
platforms=$PLATFORMS
tags=build_libbox 官方默认（含 with_gvisor、with_quic、with_wireguard、with_utls 等）
go=$(go version)
xcode=$(xcodebuild -version | head -1)
gomobile=${GOMOBILE_INFO:-unknown}
sha256=$SHA
built_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)
EOF

echo "==> 完成"
echo "    framework: $FRAMEWORK"
echo "    sha256:    $SHA"
echo "    metadata:  $INFO_FILE"
