# 用法（Windows 上，普通用户 PowerShell 即可）：
#   pwsh client\pc\scripts\release-windows.ps1 -Publisher "Veyl" -CertThumbprints <指纹>
#       正式构建：必须注入对端校验策略，见下。
#   pwsh client\pc\scripts\release-windows.ps1 -DryRun
#
#   pwsh client\pc\scripts\release-windows.ps1 -AllowUnsignedDev
#       本机没有签名环境时的**开发**构建：debug 版 + VEYL_WIN_ALLOW_UNSIGNED_DEV=1，
#       只能用来验证打包流程与真机清单，不可分发（release 版服务会拒绝未签名客户端）。
#
# 产物：client\pc\src-tauri\target\x86_64-pc-windows-msvc\<debug|release>\bundle\nsis\veyl-cli_<版本>_x64-setup.exe
#
# 顺序（照 scripts\release-dmg.sh）：准备运行时与规则 → 确定对端校验策略 → 构建
# veyl-cli-service / veyl-cli-proxy-guard → 暂存成 externalBin → tauri build --bundles nsis。
#
# externalBin 为什么放在**单独的** tauri.release-windows.conf.json 而不是 tauri.windows.conf.json：
# tauri-build 在每次 cargo 编译（含 cargo check / cargo test）时都会按当前目标三元组校验
# externalBin 是否存在，放进平台配置会让 Windows 上所有 cargo 命令都因缺文件而失败。
# 只在打包这一步用 --config 合进来，日常编译与类型检查不受影响。
#
# 对端校验策略（编译期，build.rs 转发成 rustc-env，服务按它核对客户端签名）：
#   VEYL_WIN_PUBLISHER         证书 CN（可省）
#   VEYL_WIN_CERT_THUMBPRINTS  允许的证书指纹，逗号分隔（可省，但两者至少给一个）
# 参数优先，其次读同名环境变量。两者都没有时 release 版服务**失败关闭**，连自己的
# 客户端都拒——所以正式构建这里会直接失败。
#
# 注意：本脚本只注入**策略**，不代签二进制。证书指纹固定之后，随包的
# veyl-cli.exe / veyl-cli-service.exe / veyl-cli-proxy-guard.exe 必须用同一张证书签，
# 否则服务仍会按策略拒连（签名工具见主客户端 scripts\packaging\lib\sign-windows.ps1）。
#
# 前置：Windows 10/11 x64、node/npm、cargo（MSVC）、Rust 目标 x86_64-pc-windows-msvc；
#       先在 client\pc 执行过 npm install。

[CmdletBinding()]
param(
    [switch]$DryRun,
    [string]$Publisher,
    [string]$CertThumbprints,
    [switch]$AllowUnsignedDev,
    [switch]$Help
)

$ErrorActionPreference = "Stop"

try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch { }

function Fail([string]$message) {
    throw $message
}

if ($Help) {
    Get-Content $PSCommandPath | Select-Object -First 31 | ForEach-Object {
        $_ -replace '^# ?', ''
    }
    exit 0
}

$root = Split-Path -Parent $PSScriptRoot

if ($env:OS -ne "Windows_NT") { Fail "release-windows.ps1 只能在 Windows 上运行" }

if (-not $Publisher) { $Publisher = $env:VEYL_WIN_PUBLISHER }
if (-not $CertThumbprints) { $CertThumbprints = $env:VEYL_WIN_CERT_THUMBPRINTS }

if ($AllowUnsignedDev -and ($Publisher -or $CertThumbprints)) {
    Fail "-AllowUnsignedDev 不能与签名策略同时使用：固定了指纹/发布者就不再放宽未签名客户端"
}
if (-not $AllowUnsignedDev -and -not $Publisher -and -not $CertThumbprints) {
    Fail @"
缺少对端校验策略：给 -Publisher 或 -CertThumbprints（或设同名环境变量）。
不注入的话 release 版服务会失败关闭，连自己的客户端都拒。
本机没有签名环境、只想验证打包流程时，显式加 -AllowUnsignedDev（debug 版，不可分发）。
"@
}

foreach ($tool in @("node", "npm", "cargo", "rustc")) {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { Fail "缺少命令：$tool" }
}
if (-not (Test-Path (Join-Path $root "node_modules"))) {
    Fail "缺少 node_modules。先执行：cd `"$root`"; npm install"
}

# ── 版本 ────────────────────────────────────────────────────────────────────
$pkg = Get-Content (Join-Path $root "package.json") -Raw | ConvertFrom-Json
$conf = Get-Content (Join-Path $root "src-tauri\tauri.conf.json") -Raw | ConvertFrom-Json

$cargoVersion = $null
$section = $null
foreach ($line in Get-Content (Join-Path $root "src-tauri\Cargo.toml")) {
    $trimmed = $line.Trim()
    if ($trimmed -match '^\[.+\]$') { $section = $trimmed; continue }
    if ($section -eq '[package]' -and $trimmed -match '^version\s*=\s*"([^"]+)"') {
        $cargoVersion = $Matches[1]
        break
    }
}

$version = $pkg.version
$productName = $conf.productName
if (-not $version) { Fail "读取版本号失败" }
if (-not $productName) { Fail "读取 productName 失败" }
if ($version -ne $conf.version) { Fail "版本号不一致：package.json $version，tauri.conf.json $($conf.version)" }
if ($version -ne $cargoVersion) { Fail "版本号不一致：package.json $version，Cargo.toml $cargoVersion" }

$target = "x86_64-pc-windows-msvc"
$profile = if ($AllowUnsignedDev) { "debug" } else { "release" }
$targetDir = Join-Path $root "src-tauri\target\$target\$profile"
$nsisDir = Join-Path $targetDir "bundle\nsis"

Write-Host "== veyl-cli Windows 打包 =="
Write-Host "目录：$root"
Write-Host "版本：$version"
Write-Host "产品名：$productName"
Write-Host "目标：$target（$profile）"
if ($AllowUnsignedDev) {
    Write-Host "策略：VEYL_WIN_ALLOW_UNSIGNED_DEV=1（debug，未签名放行；不可分发）"
} else {
    Write-Host ("策略：Publisher={0}，指纹{1}" -f `
        $(if ($Publisher) { $Publisher } else { "（未设）" }), `
        $(if ($CertThumbprints) { "已设置（不打印）" } else { "（未设）" }))
}
Write-Host ""

. (Join-Path $root "scripts\lib\runtime-windows.ps1")

if ($DryRun) {
    Write-Host "将要执行："
    Write-Host "  [1] 准备随包运行时（sing-box.exe + wintun.dll）与规则归档"
    Write-Host "  [2] 构建 veyl-cli-service / veyl-cli-proxy-guard（$target，$profile）"
    Write-Host "  [3] 暂存到 src-tauri\binaries\<名字>-$target.exe（externalBin）"
    Write-Host "  [4] npm run tauri -- build --target $target --bundles nsis --config src-tauri/tauri.release-windows.conf.json$(if ($AllowUnsignedDev) { ' --debug' })"
    Write-Host "  [5] 收集产物：$nsisDir\*-setup.exe"
    Write-Host ""
    Write-Host "-DryRun：未构建、未改动任何文件"
    exit 0
}

$envSetHere = @()
try {
    # ── 对端校验策略必须在**编译前**就位 ────────────────────────────────────
    # 服务把策略编进二进制（build.rs → rustc-env），构建之后设无效。
    if ($AllowUnsignedDev) {
        $env:VEYL_WIN_ALLOW_UNSIGNED_DEV = "1"
        $envSetHere += "VEYL_WIN_ALLOW_UNSIGNED_DEV"
        Remove-Item Env:VEYL_WIN_PUBLISHER -ErrorAction SilentlyContinue
        Remove-Item Env:VEYL_WIN_CERT_THUMBPRINTS -ErrorAction SilentlyContinue
    } else {
        if ($Publisher) { $env:VEYL_WIN_PUBLISHER = $Publisher }
        if ($CertThumbprints) { $env:VEYL_WIN_CERT_THUMBPRINTS = $CertThumbprints }
        if ($Publisher) { $envSetHere += "VEYL_WIN_PUBLISHER" }
        if ($CertThumbprints) { $envSetHere += "VEYL_WIN_CERT_THUMBPRINTS" }
    }

    Write-Host "[1/5] 准备随包运行时与规则"
    $runtimeSource = Get-VeylCliRuntime -PcRoot $root
    Write-Host "  运行时：$runtimeSource"
    $rulesDir = Get-VeylCliRules -PcRoot $root
    Write-Host "  规则：$rulesDir`n"

    Write-Host "[2/5] 构建特权服务与代理看门狗"
    $cargoArgs = @(
        "build", "--manifest-path", "src-tauri\Cargo.toml",
        "--target", $target,
        "--bin", "veyl-cli-service", "--bin", "veyl-cli-proxy-guard"
    )
    if (-not $AllowUnsignedDev) { $cargoArgs += "--release" }
    Push-Location $root
    try {
        & cargo @cargoArgs
        if ($LASTEXITCODE -ne 0) { Fail "构建服务/看门狗失败（退出码 $LASTEXITCODE）" }
    } finally {
        Pop-Location
    }

    Write-Host "`n[3/5] 暂存 externalBin"
    Stage-VeylCliSidecars -PcRoot $root -TargetTriple $target -SourceDir $targetDir | Out-Null
    Write-Host ""

    Write-Host "[4/5] 打包 NSIS"
    $tauriArgs = @(
        "run", "tauri", "--", "build",
        "--target", $target,
        "--bundles", "nsis",
        "--config", "src-tauri/tauri.release-windows.conf.json"
    )
    if ($AllowUnsignedDev) { $tauriArgs += "--debug" }
    Push-Location $root
    try {
        & npm @tauriArgs
        if ($LASTEXITCODE -ne 0) { Fail "tauri 打包失败（退出码 $LASTEXITCODE）" }
    } finally {
        Pop-Location
    }

    Write-Host "`n[5/5] 收集产物"
    if (-not (Test-Path $nsisDir)) { Fail "找不到 NSIS 目录：$nsisDir" }
    $setup = Get-ChildItem $nsisDir -Filter "*-setup.exe" -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime | Select-Object -Last 1
    if (-not $setup) { Fail "NSIS 目录里没有 *-setup.exe：$nsisDir" }

    Write-Host ""
    Write-Host "完成"
    Write-Host "  产物：$($setup.FullName)"
    Write-Host ("  大小：{0:N1} MB" -f ($setup.Length / 1MB))
    Write-Host "  摘要：$((Get-FileHash -Path $setup.FullName -Algorithm SHA256).Hash.ToLower())"
    if ($AllowUnsignedDev) {
        Write-Host "  提示：debug 未签名包，只能验证打包流程与真机清单，不可分发"
    } else {
        Write-Host "  提示：随包三个 exe 必须用与策略一致的证书签名，否则服务会拒连"
        Write-Host "        签名工具：scripts\packaging\lib\sign-windows.ps1（主客户端）"
    }
    Write-Host "  真机验收：client\pc\docs\windows-verification.md §3"
}
catch {
    Write-Host "错误：$_" -ForegroundColor Red
    exit 1
}
finally {
    foreach ($name in $envSetHere) { Remove-Item "Env:$name" -ErrorAction SilentlyContinue }
}
