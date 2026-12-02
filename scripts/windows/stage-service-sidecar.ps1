# 构建 veyl-service.exe 并按 Tauri externalBin 的命名暂存到 src-tauri/binaries/。
#
# 必须在 `tauri build` 之前运行（scripts/packaging/build-msi.ps1 已自动调用）。
# Tauri 的 sidecar 约定：binaries/veyl-service-<target-triple>.exe；打包时会
# 去掉三元组，落到主程序同目录，正好是 tun_service.rs 的 release 定位路径。
#
# 用法（Windows）：
#   pwsh scripts/windows/stage-service-sidecar.ps1
#   npm run tauri -- build --bundles nsis

[CmdletBinding()]
param(
  [string]$Profile = "release"
)

$ErrorActionPreference = "Stop"

if ($env:OS -ne "Windows_NT") {
  throw "stage-service-sidecar.ps1 只能在 Windows 上运行"
}

$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$manifest = Join-Path $root "src-tauri/Cargo.toml"
$targetDir = Join-Path $root "src-tauri/target/$Profile"

# veyl-service 带 required-features = service-bin（见 src-tauri/Cargo.toml）：这里显式传入，
# 脚本不依赖 default 特性列表。排除安装包里重复打包起作用的是 Cargo.toml 的
# required-features（tauri build 不会显式传这个特性），不是这里的 --features。
$cargoArgs = @("build", "--manifest-path", $manifest, "--bin", "veyl-service", "--features", "service-bin")
if ($Profile -eq "release") {
  $cargoArgs += "--release"
}

Write-Host "构建 veyl-service（$Profile）"
& cargo @cargoArgs
if ($LASTEXITCODE -ne 0) {
  throw "cargo build --bin veyl-service 失败。安装包必须包含特权服务，构建已中止。"
}

$hostLine = (& rustc -vV | Select-String -Pattern '^host:').ToString()
$triple = ($hostLine -split ':', 2)[1].Trim()
if ($triple -notmatch '^x86_64-pc-windows-msvc$') {
  throw "Tauri sidecar 需要 x86_64-pc-windows-msvc 目标，当前 rustc host=$triple"
}

$source = Join-Path $targetDir "veyl-service.exe"
if (-not (Test-Path $source)) {
  throw "找不到 $source。确认 cargo build --bin veyl-service 成功。"
}

$binaries = Join-Path $root "src-tauri/binaries"
New-Item -ItemType Directory -Force -Path $binaries | Out-Null
$target = Join-Path $binaries "veyl-service-$triple.exe"
Copy-Item -LiteralPath $source -Destination $target -Force
Write-Host "已暂存 sidecar：$target"
