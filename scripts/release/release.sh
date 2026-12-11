#!/usr/bin/env bash
#
# 用法：
#   bash scripts/release/release.sh --dry-run                 只打印命令，不执行任何操作
#   bash scripts/release/release.sh                           本地构建，然后打印后续命令
#   bash scripts/release/release.sh --upload --confirm 1.2.0  构建 → 建草稿 release → 上传
#   bash scripts/release/release.sh --env dev --upload --confirm 1.2.0-dev.1
#
# 产物（macOS）：
#   prod  build/packages/Veyl-<version>.dmg                    官网手动下载，universal
#         build/updater/Veyl_<version>_{aarch64,x64}.app.tar.gz  自动更新包 + .sig
#   dev   build/updater/Veyl_<version>_{aarch64,x64}.app.tar.gz  仅更新包（dev-channel 构建）
#
# release 约定（Worker 的 302 按此拼地址，不要改）：
#   prod  tag v<version>，草稿，由 PM 手动发布
#   dev   tag update-dev-<version>，已发布的 pre-release（草稿资产匿名不可下载）
#
# 前置：
#   build-dmg.sh 能跑通；签名私钥在钥匙串里（scripts/release/updater-key.sh --check）
#   --upload 还需要 gh 已登录且有 contents: write
#
# 发布顺序：**先 macOS（本脚本建 release），再 Windows（追加资产）**。
#
# 硬规则：
#   - 脚本绝不执行 git push（不推分支、不推 tag）。远程写入只发生在 --upload 分支，且由 gh 完成。
#   - 私钥、密码只经环境变量传给 tauri，脚本不打印、不落盘。
#   - 先传资产、再发清单：本脚本只传资产；清单由 assemble-update-manifest.mjs 生成。
#   - 不修改 docs/、不改版本号、不提交。

set -euo pipefail

# 限制并行 rustc：默认 4（约本机性能核数），可用同名环境变量显式覆盖。
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
# 默认工具链 1.97.1 编坏 proc-macro，正式包固定 1.100.1；显式设置时保留。
export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-1.100.1}"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

DRY_RUN=0
UPLOAD=0
CONFIRM=""
ALLOW_DIRTY=0
CHANNEL="prod"

usage() {
  cat <<'EOF'
用法：
  release.sh [--env prod|dev] [--dry-run] [--allow-dirty]
  release.sh [--env prod|dev] --upload --confirm <x.y.z> [--allow-dirty]

  --env prod|dev   发布到哪个通道（默认 prod）
  --dry-run        只打印将要执行的命令，构建与上传都不执行
  --allow-dirty    允许工作区有未提交改动
  --upload         本地构建后创建 release 并上传产物（需要 gh 登录）
  --confirm <ver>  与当前版本号手打一致才允许上传

无 --upload 时不会对远端做任何操作。
EOF
}

die() {
  printf '错误：%s\n' "$*" >&2
  exit 1
}

while [ $# -gt 0 ]; do
  case "$1" in
    --dry-run) DRY_RUN=1; shift ;;
    --upload) UPLOAD=1; shift ;;
    --allow-dirty) ALLOW_DIRTY=1; shift ;;
    --env)
      [ $# -ge 2 ] || die "--env 需要 prod 或 dev"
      CHANNEL="$2"
      shift 2
      ;;
    --confirm)
      [ $# -ge 2 ] || die "--confirm 需要版本号"
      CONFIRM="$2"
      shift 2
      ;;
    -h|--help) usage; exit 0 ;;
    *) die "未知参数：$1（见 --help）" ;;
  esac
done

case "$CHANNEL" in
  prod|dev) ;;
  *) die "--env 只接受 prod 或 dev，收到 $CHANNEL" ;;
esac

command -v python3 >/dev/null 2>&1 || die "缺少 python3"
command -v git >/dev/null 2>&1 || die "缺少 git"

if [ "$UPLOAD" -eq 1 ]; then
  [ -n "$CONFIRM" ] || die "--upload 必须同时给 --confirm <版本号>"
fi
if [ -n "$CONFIRM" ] && [ "$UPLOAD" -eq 0 ]; then
  die "--confirm 只能和 --upload 一起使用"
fi

read_versions() {
  python3 - "$ROOT" <<'PY'
import json, re, sys
from pathlib import Path

root = Path(sys.argv[1])
pkg = json.loads((root / "package.json").read_text(encoding="utf-8"))
tauri = json.loads((root / "src-tauri/tauri.conf.json").read_text(encoding="utf-8"))

cargo_version = None
section = None
for line in (root / "src-tauri/Cargo.toml").read_text(encoding="utf-8").splitlines():
    stripped = line.strip()
    if stripped.startswith("[") and stripped.endswith("]"):
        section = stripped
        continue
    if section == "[package]":
        match = re.match(r'\s*version\s*=\s*"([^"]+)"', line)
        if match:
            cargo_version = match.group(1)
            break

print(pkg["version"], tauri["version"], cargo_version or "", tauri["productName"])
PY
}

read -r PKG_VERSION CARGO_VERSION TAURI_VERSION PRODUCT <<< "$(read_versions)"

[ -n "$PKG_VERSION" ] || die "读取 package.json 版本失败"
[ "$PKG_VERSION" = "$CARGO_VERSION" ] || die "版本号不一致：package.json ${PKG_VERSION}，Cargo.toml $CARGO_VERSION"
[ "$PKG_VERSION" = "$TAURI_VERSION" ] || die "版本号不一致：package.json ${PKG_VERSION}，tauri.conf.json $TAURI_VERSION"

VERSION="$PKG_VERSION"
if [ "$CHANNEL" = "dev" ]; then
  TAG="update-dev-$VERSION"
else
  TAG="v$VERSION"
fi

DMG="$ROOT/build/packages/$PRODUCT-$VERSION.dmg"
UPDATER_DIR="$ROOT/build/updater"
ARM_TAR="$UPDATER_DIR/Veyl_${VERSION}_aarch64.app.tar.gz"
X64_TAR="$UPDATER_DIR/Veyl_${VERSION}_x64.app.tar.gz"

printf '== %s 发布（macOS，%s）==\n' "$PRODUCT" "$CHANNEL"
printf '版本：%s\n标签：%s\n\n' "$VERSION" "$TAG"

if [ "$CHANNEL" = "dev" ]; then
  printf '注意：dev 包版本必须高于用户已安装的版本（如 1.1.1-dev.1），否则客户端看不到更新。\n\n'
fi

if [ "$ALLOW_DIRTY" -eq 0 ]; then
  if [ -n "$(git -C "$ROOT" status --porcelain)" ]; then
    git -C "$ROOT" status --short >&2
    die "工作区不干净；提交后再发布，或用 --allow-dirty 显式跳过"
  fi
else
  printf '注意：--allow-dirty，跳过工作区检查\n'
fi

if git -C "$ROOT" rev-parse -q --verify "refs/tags/$TAG" >/dev/null; then
  die "本地已有 tag ${TAG}，版本号已用过"
fi

print_cmd() {
  local out=""
  for part in "$@"; do
    out="$out $(printf '%q' "$part")"
  done
  printf '  %s\n' "${out# }"
}

print_artifact_hashes() {
  printf '\n产物 SHA256：\n'
  for asset in "${ASSETS[@]}"; do
    printf '  %s  %s\n' "$(shasum -a 256 "$asset" | cut -d' ' -f1)" "$(basename "$asset")"
  done
}

build_updater() {
  local arch="$1"
  local args=(--arch "$arch")
  if [ "$CHANNEL" = "dev" ]; then
    args+=(--dev-channel)
  fi
  bash "$ROOT/scripts/release/build-macos-updater.sh" "${args[@]}"
}

print_build_plan() {
  if [ "$CHANNEL" = "prod" ]; then
    printf '  [universal] '
    print_cmd bash "$ROOT/scripts/packaging/build-dmg.sh"
  fi
  # macOS 自带 bash 3.2：`set -u` 下展开空数组会报错，所以分支写全，不用条件拼参数。
  if [ "$CHANNEL" = "dev" ]; then
    printf '  [aarch64]   '
    print_cmd bash "$ROOT/scripts/release/build-macos-updater.sh" --arch aarch64 --dev-channel
    printf '  [x86_64]    '
    print_cmd bash "$ROOT/scripts/release/build-macos-updater.sh" --arch x86_64 --dev-channel
  else
    printf '  [aarch64]   '
    print_cmd bash "$ROOT/scripts/release/build-macos-updater.sh" --arch aarch64
    printf '  [x86_64]    '
    print_cmd bash "$ROOT/scripts/release/build-macos-updater.sh" --arch x86_64
  fi
}

if [ "$CHANNEL" = "prod" ]; then
  ASSETS=("$DMG" "$ARM_TAR" "$ARM_TAR.sig" "$X64_TAR" "$X64_TAR.sig")
else
  ASSETS=("$ARM_TAR" "$ARM_TAR.sig" "$X64_TAR" "$X64_TAR.sig")
fi

if [ "$CHANNEL" = "dev" ]; then
  RELEASE_CMD=(gh release create "$TAG" "${ASSETS[@]}" --prerelease --latest=false \
    --title "$PRODUCT $VERSION (dev)" --generate-notes)
else
  RELEASE_CMD=(gh release create "$TAG" "${ASSETS[@]}" --draft \
    --title "$PRODUCT $VERSION" --generate-notes)
fi

ASSEMBLE_CMD=(node "$ROOT/scripts/release/assemble-update-manifest.mjs" --env "$CHANNEL")

if [ "$DRY_RUN" -eq 1 ]; then
  printf '将要执行：\n'
  printf '  加载签名私钥（钥匙串 %s，只进环境变量）\n' "veyl-tauri-updater"
  print_build_plan
  [ "$UPLOAD" -eq 1 ] && print_cmd "${RELEASE_CMD[@]}"
  printf '  组装清单（资产发布之后）：'
  print_cmd "${ASSEMBLE_CMD[@]}"
  printf '\n--dry-run：未构建、未上传、未改动任何文件\n'
  exit 0
fi

# 上传前的校验放在构建之前：跑完两轮公证再发现确认号打错就太晚了。
if [ "$UPLOAD" -eq 1 ]; then
  [ "$CONFIRM" = "$VERSION" ] || die "确认版本号不匹配（输入 ${CONFIRM}，当前 ${VERSION}），已取消"
  command -v gh >/dev/null 2>&1 || die "缺少 gh CLI：https://cli.github.com"
  if gh release view "$TAG" >/dev/null 2>&1; then
    die "远端已存在 release ${TAG}，版本号已用过"
  fi
fi

# shellcheck source=updater-key.sh
source "$ROOT/scripts/release/updater-key.sh"
veyl_updater_key_load || die "签名私钥不可用；更新包无法签名，整轮停止"
trap 'veyl_updater_key_clear' EXIT

printf '\n[1/2] 本地构建\n'
if [ "$CHANNEL" = "prod" ]; then
  printf '\n[macOS] universal DMG\n'
  bash "$ROOT/scripts/packaging/build-dmg.sh"
fi
printf '\n[macOS] aarch64 更新包\n'
build_updater aarch64
printf '\n[macOS] x86_64 更新包\n'
build_updater x86_64

for asset in "${ASSETS[@]}"; do
  [ -f "$asset" ] || die "缺少产物：$asset"
done
for sig in "$ARM_TAR.sig" "$X64_TAR.sig"; do
  [ "$(head -c 4 "$sig")" = "dW50" ] || die "签名格式异常：$sig（内容不打印）"
done

if [ "$UPLOAD" -eq 0 ]; then
  print_artifact_hashes
  printf '\n产物已就绪。要上传 release，手动执行：\n'
  print_cmd "${RELEASE_CMD[@]}"
  printf '\n上传后组装清单（%s）：\n' "$CHANNEL"
  print_cmd "${ASSEMBLE_CMD[@]}"
  printf '\n（脚本不会执行 git push；tag 由 gh 在远端创建）\n'
  exit 0
fi

printf '\n[2/2] 创建 release 并上传\n'
print_cmd "${RELEASE_CMD[@]}"
"${RELEASE_CMD[@]}"

printf '\nrelease 已就绪：%s\n' "$TAG"
print_artifact_hashes
if [ "$CHANNEL" = "prod" ]; then
  printf '下一步：\n'
  printf '  1) 到 GitHub Releases 页面检查附件并 Publish（草稿资产匿名不可下载，\n'
  printf '     清单必须等发布之后再组装，否则客户端会拿到 404）\n'
  printf '  2) '
  print_cmd "${ASSEMBLE_CMD[@]}"
else
  printf 'dev 包已作为 pre-release 发布。下一步组装 dev 清单：\n'
  print_cmd "${ASSEMBLE_CMD[@]}"
fi
