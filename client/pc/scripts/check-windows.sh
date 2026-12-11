#!/usr/bin/env bash
# 在 macOS 上做 Windows 侧的编译校验：ctype 由 zig 提供的 mingw 头文件承担。
#
# 用法（在 client/pc 下）：
#   bash scripts/check-windows.sh
#
# 前置：brew install zig mingw-w64 && rustup target add x86_64-pc-windows-gnu
#
# 为什么不是 msvc：zig 不带 Windows SDK 头文件，`-target x86_64-windows-msvc`
# 连 `assert.h` 都找不到。gnu 目标自带 mingw，`cfg(windows)` 与业务代码完全相同，
# 足够当「能不能编过」的探针。真正的 msvc 构建与签名在 Windows 机器上做。
#
# mingw-w64 只为 `x86_64-w64-mingw32-windres`：Tauri 用它把图标与 manifest
# 编进 exe，缺了会在 `tauri_build::build()` 阶段失败。
set -euo pipefail

# 默认 4 个 cargo 并行任务（约等于性能核数），可用同名环境变量覆盖。
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"

TARGET="${TARGET:-x86_64-pc-windows-gnu}"

if ! command -v zig >/dev/null 2>&1; then
  echo "缺少 zig：brew install zig" >&2
  exit 1
fi
if ! command -v x86_64-w64-mingw32-windres >/dev/null 2>&1; then
  echo "缺少 windres：brew install mingw-w64" >&2
  exit 1
fi

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
wrapper_dir="$(mktemp -d)"
trap 'rm -rf "$wrapper_dir"' EXIT

# cc-rs 传给编译器的 Rust triple（--target=x86_64-pc-windows-gnu）zig 不认，
# 换成 zig 自己的拼法；其余参数原样透传。
for tool in cc cxx; do
  cat > "$wrapper_dir/zig$tool" <<EOF
#!/usr/bin/env bash
args=()
for a in "\$@"; do
  case "\$a" in
    --target=*|-target|*-pc-windows-gnu|*-pc-windows-msvc) ;;
    *) args+=("\$a") ;;
  esac
done
exec zig $tool -target x86_64-windows-gnu "\${args[@]}"
EOF
  chmod +x "$wrapper_dir/zig$tool"
done

# 变量名带 target，只能用 env 传（`CC_$name=...` 里的展开 bash 不当赋值）。
env_key="$(echo "$TARGET" | tr '-' '_')"
env \
  "CC_$env_key=$wrapper_dir/zigcc" \
  "CXX_$env_key=$wrapper_dir/zigcxx" \
  "AR_$env_key=zig ar" \
  cargo check --manifest-path "$root/src-tauri/Cargo.toml" --target "$TARGET" "$@"

# Windows 侧的脚本也校验一下：它们在这台机器上跑不了，至少保证解析得过。
# 没有 pwsh 就跳过（装它只为这个检查：brew install powershell）。
if command -v pwsh >/dev/null 2>&1; then
  echo
  echo "== PowerShell 解析检查 =="
  cat > "$wrapper_dir/parse.ps1" <<'PS1'
param([string]$Path)
$errors = $null
[System.Management.Automation.Language.Parser]::ParseFile($Path, [ref]$null, [ref]$errors) | Out-Null
if ($errors.Count -gt 0) {
  Write-Host "FAIL $Path"
  foreach ($e in $errors) {
    Write-Host ("   第 " + $e.Extent.StartLineNumber + " 行：" + $e.Message)
  }
  exit 1
}
Write-Host "OK   $Path"
PS1
  while IFS= read -r script; do
    [ -f "$script" ] || continue
    pwsh -NoProfile -File "$wrapper_dir/parse.ps1" -Path "$script" || exit 1
  done <<EOF
$root/scripts/dev.ps1
$root/scripts/release-windows.ps1
$root/scripts/lib/runtime-windows.ps1
$root/scripts/windows/dev-install-service.ps1
$root/scripts/windows/dev-uninstall-service.ps1
EOF
else
  echo
  echo "（没有 pwsh，跳过 .ps1 解析检查：brew install powershell）"
fi
