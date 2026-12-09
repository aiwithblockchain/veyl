#!/usr/bin/env bash
# veyl Android release 打包：R8（AGP optimization）+ ABI split + 签名 + sha256。
#
# 凭据来源（按顺序）：
#   1. 环境变量 VEYL_ANDROID_KEYSTORE / VEYL_ANDROID_KEYSTORE_PASSWORD /
#      VEYL_ANDROID_KEY_ALIAS / VEYL_ANDROID_KEY_PASSWORD；
#   2. macOS keychain 通用密码项 veyl-android-keystore，密码字段是一段 JSON：
#      {"keystore":"/abs/path.jks","storePassword":"…","keyAlias":"veyl","keyPassword":"…"}
#
# 缺凭据直接失败并打印生成 keystore 的命令；不会产出 unsigned 包。
# 密码只经环境变量传给 Gradle，不写文件、不回显。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

fail() {
    printf 'release-android: %s\n' "$*" >&2
    exit 1
}

command -v npx >/dev/null 2>&1 || fail "缺少命令：npx"
command -v python3 >/dev/null 2>&1 || fail "缺少命令：python3"

load_keychain() {
    [ "$(uname -s)" = "Darwin" ] || return 0
    command -v security >/dev/null 2>&1 || return 0
    local blob
    blob="$(security find-generic-password -s veyl-android-keystore -w 2>/dev/null || true)"
    [ -n "$blob" ] || return 0
    eval "$(printf '%s' "$blob" | python3 -c '
import json, shlex, sys

try:
    data = json.load(sys.stdin)
except ValueError:
    sys.exit(0)
for env, key in (
    ("VEYL_ANDROID_KEYSTORE", "keystore"),
    ("VEYL_ANDROID_KEYSTORE_PASSWORD", "storePassword"),
    ("VEYL_ANDROID_KEY_ALIAS", "keyAlias"),
    ("VEYL_ANDROID_KEY_PASSWORD", "keyPassword"),
):
    value = data.get(key, "")
    if value:
        print("export %s=%s" % (env, shlex.quote(value)))
')"
    unset blob
}

if [ -z "${VEYL_ANDROID_KEYSTORE:-}" ] ||
    [ -z "${VEYL_ANDROID_KEYSTORE_PASSWORD:-}" ] ||
    [ -z "${VEYL_ANDROID_KEY_ALIAS:-}" ] ||
    [ -z "${VEYL_ANDROID_KEY_PASSWORD:-}" ]; then
    load_keychain
fi

missing=""
for name in \
    VEYL_ANDROID_KEYSTORE \
    VEYL_ANDROID_KEYSTORE_PASSWORD \
    VEYL_ANDROID_KEY_ALIAS \
    VEYL_ANDROID_KEY_PASSWORD; do
    if [ -z "${!name:-}" ]; then
        missing="$missing $name"
    fi
done

if [ -n "$missing" ]; then
    cat >&2 <<'HELP'
release-android: 缺少签名凭据。
生成 keystore（只做一次，务必离线备份；丢了就无法给已安装的包升级）：
  keytool -genkeypair -v \
    -keystore ~/veyl-release.jks -alias veyl \
    -keyalg RSA -keysize 4096 -validity 10000

然后二选一：
  A. 环境变量（只对当前终端生效）：
     export VEYL_ANDROID_KEYSTORE=~/veyl-release.jks
     export VEYL_ANDROID_KEYSTORE_PASSWORD=...
     export VEYL_ANDROID_KEY_ALIAS=veyl
     export VEYL_ANDROID_KEY_PASSWORD=...
  B. macOS keychain（推荐；密码字段是 JSON）：
     security add-generic-password -s veyl-android-keystore -a "$USER" -w \
       '{"keystore":"/Users/you/veyl-release.jks","storePassword":"...","keyAlias":"veyl","keyPassword":"..."}'
     （该命令会进 shell 历史；介意的话用 -w 后交互输入的方式，或在安全终端里执行。）
HELP
    printf 'release-android: 缺少：%s\n' "$missing" >&2
    exit 1
fi

[ -f "$VEYL_ANDROID_KEYSTORE" ] || fail "keystore 不存在：$VEYL_ANDROID_KEYSTORE"

export VEYL_ANDROID_KEYSTORE
export VEYL_ANDROID_KEYSTORE_PASSWORD
export VEYL_ANDROID_KEY_ALIAS
export VEYL_ANDROID_KEY_PASSWORD

# ---------- 签名校验 ----------
# 优先 build-tools 里的 apksigner；没有它在便携环境里退化到本地检查。
APKSIGNER=""
for candidate in \
    "${ANDROID_HOME:-}" \
    "${ANDROID_SDK_ROOT:-}" \
    "$HOME/Android/Sdk" \
    "$HOME/.local/lib/android/sdk" \
    "$HOME/Library/Android/sdk"; do
    [ -n "$candidate" ] || continue
    newest="$(ls -1d "$candidate"/build-tools/*/ 2>/dev/null | sort -V | tail -n 1 || true)"
    if [ -n "$newest" ] && [ -x "$newest/apksigner" ]; then
        APKSIGNER="$newest/apksigner"
        break
    fi
done
[ -n "$APKSIGNER" ] || printf 'release-android: 未找到 apksigner，退化为检查 APK 内签名材料\n' >&2

verify_signed() {
    local apk="$1" name out dn
    name="$(basename "$apk")"
    if [ -n "$APKSIGNER" ]; then
        if ! out="$("$APKSIGNER" verify --print-certs "$apk" 2>&1)"; then
            printf 'release-android: 签名校验失败：%s\n%s\n' "$name" "$out" >&2
            return 1
        fi
        dn="$(printf '%s\n' "$out" | sed -n 's/^.*certificate DN: //p' | head -n 1)"
        # 不能写成 ${dn:+（$dn）}：bash 3.2 在 UTF-8 locale 下会把全角括号并进变量名。
        if [ -n "$dn" ]; then
            printf '  签名通过：%s（%s）\n' "$name" "$dn"
        else
            printf '  签名通过：%s\n' "$name"
        fi
        return 0
    fi
    # v1：META-INF 下的签名文件；v2/v3：APK Signing Block 魔数。
    if python3 -I - "$apk" <<'PY'
import mmap
import sys, zipfile

path = sys.argv[1]
try:
    with zipfile.ZipFile(path) as zf:
        names = zf.namelist()
except Exception:
    sys.exit(1)
if any(
    n.startswith("META-INF/") and n.upper().endswith((".RSA", ".EC", ".DSA"))
    for n in names
):
    sys.exit(0)
with open(path, "rb") as fh:
    with mmap.mmap(fh.fileno(), 0, access=mmap.ACCESS_READ) as mm:
        sys.exit(0 if mm.find(b"APK Sig Block 42") != -1 else 1)
PY
    then
        printf '  签名通过（未用 apksigner）：%s\n' "$name"
        return 0
    fi
    printf 'release-android: 未在 APK 内找到签名：%s\n' "$name" >&2
    return 1
}

OUT="$ROOT/dist/android-release"
APK_DIR="$ROOT/src-tauri/gen/android/app/build/outputs/apk"
# 清掉历次 release 产物，避免残留 APK 混进 dist。
# split 产物在 apk/<flavor>/release/（flavor 为 arm64/arm/x86/x86_64/universal）。
rm -rf "$APK_DIR"/*/release

printf 'release-android: release 构建（arm64-v8a + armeabi-v7a，ABI split）\n'
# 不带 --debug 即 release；-t 只构建 libbox 覆盖的两个 ABI。
npx tauri android build --apk --split-per-abi -t aarch64 armv7

# 前端构建（vite）会清空 dist/，输出目录必须等构建结束后再建，否则会被一并删掉。
rm -rf "$OUT"
mkdir -p "$OUT"

found=0
while IFS= read -r apk; do
    case "$(basename "$apk")" in
        *unsigned*) fail "发现 unsigned 包：$apk" ;;
    esac
    found=1
    cp "$apk" "$OUT/"
done < <(find "$APK_DIR" -type f -path '*/release/*.apk' | sort)

[ "$found" -eq 1 ] || fail "没有找到 release APK（$APK_DIR/*/release/*.apk）"

for apk in "$OUT"/*.apk; do
    verify_signed "$apk" || fail "dist 中不允许出现未签名或签名损坏的包：$(basename "$apk")"
done


if command -v shasum >/dev/null 2>&1; then
    (cd "$OUT" && shasum -a 256 ./*.apk >SHA256SUMS)
else
    (cd "$OUT" && sha256sum ./*.apk >SHA256SUMS)
fi

printf '\nrelease-android: 产物已输出到 %s\n' "$OUT"
ls -lh "$OUT"
printf '\n记得把 keystore 与密码离线备份；内测安装说明见 client/Android/README.md。\n'
