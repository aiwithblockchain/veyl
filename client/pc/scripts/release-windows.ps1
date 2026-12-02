# 用法（Windows 上，普通用户 PowerShell 即可）：
#   pwsh client\pc\scripts\release-windows.ps1 -Publisher "Veyl" -CertThumbprints <指纹>
#       正式构建：必须注入对端校验策略，且必须能签名（见下）。
#   pwsh client\pc\scripts\release-windows.ps1 -DryRun
#       只打印会做什么，不校验策略/凭据、不构建。
#   pwsh client\pc\scripts\release-windows.ps1 -AllowUnsignedDev
#       本机没有签名环境时的**开发**构建：debug 版 + VEYL_WIN_ALLOW_UNSIGNED_DEV=1，
#       只能用来验证打包流程与真机清单，不可分发（release 版服务会拒绝未签名客户端）。
#
# 产物：client\pc\src-tauri\target\x86_64-pc-windows-msvc\<debug|release>\bundle\nsis\veyl-cli_<版本>_x64-setup.exe
#
# 顺序（照主客户端 scripts\packaging\build-msi.ps1 的两段式）：准备运行时与规则 →
# 构建 veyl-cli-service / veyl-cli-proxy-guard → 暂存 externalBin 并签两个 sidecar →
# 构建未打包的 App → 签 App → 打 NSIS 包 → 签安装器。
#
# 为什么必须两段式、为什么签在打包之前：策略固定（见下）后，服务会对客户端做
# Authenticode 校验；而安装器里的 exe 是打包那一刻的字节——**事后签安装器不会改变
# 里面已嵌入的 exe**。所以顺序不能反，也不存在「先出包再补签」。
#
# 签名凭据（第二段用，缺了就失败；校验工具是主客户端 scripts\packaging\lib\sign-windows.ps1）：
#   VEYL_WIN_SIGN_CMD         云 HSM 签名 CLI，脚本把文件路径作为最后一个参数追加
#   VEYL_WIN_CERT_THUMBPRINT  本地证书指纹，走 signtool /sha1
# 服务实际核验的是连上管道的客户端，也就是 veyl-cli.exe；sidecar 一起签是为了整包一致，
# 也为了分发信誉 / SmartScreen，以及将来若加核验不用回头补。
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
    Get-Content $PSCommandPath | Select-Object -First 38 | ForEach-Object {
        $_ -replace '^# ?', ''
    }
    exit 0
}

$root = Split-Path -Parent $PSScriptRoot

if (-not $Publisher) { $Publisher = $env:VEYL_WIN_PUBLISHER }
if (-not $CertThumbprints) { $CertThumbprints = $env:VEYL_WIN_CERT_THUMBPRINTS }

$target = "x86_64-pc-windows-msvc"
$profile = if ($AllowUnsignedDev) { "debug" } else { "release" }
$targetDir = Join-Path $root "src-tauri\target\$target\$profile"
$nsisDir = Join-Path $targetDir "bundle\nsis"

# -DryRun 先于策略与工具校验：它只打印计划，不该因为缺策略/缺凭据而失败。
if ($DryRun) {
    Write-Host "== veyl-cli Windows 打包（DryRun）=="
    Write-Host "目录：$root"
    Write-Host "目标：$target（$profile）"
    if ($AllowUnsignedDev) {
        Write-Host "策略：VEYL_WIN_ALLOW_UNSIGNED_DEV=1（debug，未签名放行；不签名）"
    } else {
        Write-Host ("策略：Publisher={0}，指纹{1}，签名凭据{2}" -f `
            $(if ($Publisher) { $Publisher } else { "（未设）" }), `
            $(if ($CertThumbprints) { "已设置（不打印）" } else { "（未设）" }), `
            $(if ($env:VEYL_WIN_SIGN_CMD -or $env:VEYL_WIN_CERT_THUMBPRINT) { "已设置" } else { "（未设）" }))
    }
    Write-Host ""
    Write-Host "将要执行："
    Write-Host "  [1] 准备随包运行时（sing-box.exe + wintun.dll）与规则归档"
    Write-Host "  [2] 构建 veyl-cli-service / veyl-cli-proxy-guard（$target，$profile）"
    Write-Host "  [3] 暂存到 src-tauri\binaries\<名字>-$target.exe（externalBin）$(if (-not $AllowUnsignedDev) { '并签两个 sidecar' })"
    Write-Host "  [4] npm run tauri -- build --target $target --no-bundle --config src-tauri/tauri.release-windows.conf.json$(if ($AllowUnsignedDev) { ' --debug' })"
    if (-not $AllowUnsignedDev) {
        Write-Host "  [5] 签 App：veyl-cli.exe"
    } else {
        Write-Host "  [5] 跳过签名（-AllowUnsignedDev）"
    }
    Write-Host "  [6] npm run tauri -- bundle --bundles nsis --target $target --config src-tauri/tauri.release-windows.conf.json$(if ($AllowUnsignedDev) { ' --debug' })$(if (-not $AllowUnsignedDev) { ' → 签安装器' })"
    Write-Host "     产物：$nsisDir\*-setup.exe"
    Write-Host ""
    Write-Host "-DryRun：未构建、未改动任何文件"
    exit 0
}

# -DryRun 之后才是真构建，从这一步起必须在 Windows 上。
if ($env:OS -ne "Windows_NT") { Fail "release-windows.ps1 只能在 Windows 上运行" }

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

# 签名凭据也要在构建之前就查：不允许「先构建、最后发现签不了」。
$signTool = Join-Path (Split-Path -Parent (Split-Path -Parent $root)) "scripts\packaging\lib\sign-windows.ps1"
if (-not $AllowUnsignedDev) {
    $hasCloud = [bool]$env:VEYL_WIN_SIGN_CMD
    $hasThumbprint = [bool]$env:VEYL_WIN_CERT_THUMBPRINT
    if (-not $hasCloud -and -not $hasThumbprint) {
        Fail @"
缺少签名凭据：设 VEYL_WIN_SIGN_CMD（云 HSM）或 VEYL_WIN_CERT_THUMBPRINT（本地证书）。
策略固定后服务会校验客户端签名；不签名出来的包装上连不上。
本机没有签名环境时改用 -AllowUnsignedDev（debug 版，不可分发）。
"@
    }
    if (-not (Test-Path $signTool)) { Fail "找不到签名工具：$signTool" }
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
$cargoName = $null
$section = $null
foreach ($line in Get-Content (Join-Path $root "src-tauri\Cargo.toml")) {
    $trimmed = $line.Trim()
    if ($trimmed -match '^\[.+\]$') { $section = $trimmed; continue }
    if ($section -ne '[package]') { continue }
    if (-not $cargoName -and $trimmed -match '^name\s*=\s*"([^"]+)"') { $cargoName = $Matches[1] }
    if ($trimmed -match '^version\s*=\s*"([^"]+)"') { $cargoVersion = $Matches[1]; break }
}

$version = $pkg.version
$productName = $conf.productName
if (-not $version) { Fail "读取版本号失败" }
if (-not $productName) { Fail "读取 productName 失败" }
if (-not $cargoName) { Fail "读取 Cargo 包名失败" }
if ($version -ne $conf.version) { Fail "版本号不一致：package.json $version，tauri.conf.json $($conf.version)" }
if ($version -ne $cargoVersion) { Fail "版本号不一致：package.json $version，Cargo.toml $cargoVersion" }

Write-Host "== veyl-cli Windows 打包 =="
Write-Host "目录：$root"
Write-Host "版本：$version"
Write-Host "产品名：$productName"
Write-Host "目标：$target（$profile）"
if ($AllowUnsignedDev) {
    Write-Host "策略：VEYL_WIN_ALLOW_UNSIGNED_DEV=1（debug，未签名放行；不签名）"
} else {
    Write-Host ("策略：Publisher={0}，指纹{1}" -f `
        $(if ($Publisher) { $Publisher } else { "（未设）" }), `
        $(if ($CertThumbprints) { "已设置（不打印）" } else { "（未设）" }))
}
Write-Host ""

. (Join-Path $root "scripts\lib\runtime-windows.ps1")
$pwshExe = if (Get-Command pwsh -ErrorAction SilentlyContinue) { "pwsh" } else { "powershell" }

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

    Write-Host "[1/6] 准备随包运行时与规则"
    $runtimeSource = Get-VeylCliRuntime -PcRoot $root
    Write-Host "  运行时：$runtimeSource"
    $rulesDir = Get-VeylCliRules -PcRoot $root
    Write-Host "  规则：$rulesDir`n"

    Write-Host "[2/6] 构建特权服务与代理看门狗"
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

    Write-Host "`n[3/6] 暂存 externalBin$(if (-not $AllowUnsignedDev) { ' 并签两个 sidecar' })"
    $binariesDir = Stage-VeylCliSidecars -PcRoot $root -TargetTriple $target -SourceDir $targetDir
    if (-not $AllowUnsignedDev) {
        # 签在 [4] 之前：sidecar 有两个可能的来源——src-tauri\binaries\ 的暂存副本，
        # 与 tauri-build 的 copy_binaries 在 [4] 里拷出的「去三元组后缀」副本。先签暂存
        # 副本，copy_binaries 拷出来的那份就必然也已签名，两种假设都覆盖——这个不变式
        # 就不再依赖「bundler 到底读哪份」这个读不到证据的行为。
        foreach ($name in @("veyl-cli-service", "veyl-cli-proxy-guard")) {
            $file = Join-Path $binariesDir "$name-$target.exe"
            & $pwshExe -NoProfile -ExecutionPolicy Bypass -File $signTool -Path $file
            if ($LASTEXITCODE -ne 0) { Fail "签名失败：$file" }
        }
    }
    Write-Host ""

    Write-Host "[4/6] 构建未打包的 App"
    $buildArgs = @(
        "run", "tauri", "--", "build",
        "--target", $target,
        "--no-bundle",
        "--config", "src-tauri/tauri.release-windows.conf.json"
    )
    if ($AllowUnsignedDev) { $buildArgs += "--debug" }
    Push-Location $root
    try {
        & npm @buildArgs
        if ($LASTEXITCODE -ne 0) { Fail "tauri build 失败（退出码 $LASTEXITCODE）" }
    } finally {
        Pop-Location
    }

    if ($AllowUnsignedDev) {
        Write-Host "`n[5/6] 跳过签名（-AllowUnsignedDev）"
    } else {
        Write-Host "`n[5/6] 签 App（必须在打包之前）"
        $appExe = Join-Path $targetDir "$cargoName.exe"
        if (-not (Test-Path $appExe)) { Fail "找不到待签文件：$appExe" }
        & $pwshExe -NoProfile -ExecutionPolicy Bypass -File $signTool -Path $appExe
        if ($LASTEXITCODE -ne 0) { Fail "签名失败：$appExe" }
    }

    Write-Host "`n[6/6] 打包 NSIS"
    $bundleArgs = @(
        "run", "tauri", "--", "bundle",
        "--target", $target,
        "--bundles", "nsis",
        "--config", "src-tauri/tauri.release-windows.conf.json"
    )
    if ($AllowUnsignedDev) { $bundleArgs += "--debug" }
    Push-Location $root
    try {
        & npm @bundleArgs
        if ($LASTEXITCODE -ne 0) { Fail "tauri bundle 失败（退出码 $LASTEXITCODE）" }
    } finally {
        Pop-Location
    }

    if (-not (Test-Path $nsisDir)) { Fail "找不到 NSIS 目录：$nsisDir" }
    $setup = Get-ChildItem $nsisDir -Filter "*-setup.exe" -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime | Select-Object -Last 1
    if (-not $setup) { Fail "NSIS 目录里没有 *-setup.exe：$nsisDir" }

    if (-not $AllowUnsignedDev) {
        Write-Host "`n签安装器"
        & $pwshExe -NoProfile -ExecutionPolicy Bypass -File $signTool -Path $setup.FullName
        if ($LASTEXITCODE -ne 0) {
            # 不能留下未签名的安装器：它可能被当成正式产物取走。
            Remove-Item -LiteralPath $setup.FullName -Force -ErrorAction SilentlyContinue
            Fail "签名安装器失败，已删除未签名产物：$($setup.FullName)"
        }
    }

    Write-Host ""
    Write-Host "完成"
    Write-Host "  产物：$($setup.FullName)"
    Write-Host ("  大小：{0:N1} MB" -f ($setup.Length / 1MB))
    Write-Host "  摘要：$((Get-FileHash -Path $setup.FullName -Algorithm SHA256).Hash.ToLower())"
    if ($AllowUnsignedDev) {
        Write-Host "  提示：debug 未签名包，只能验证打包流程与真机清单，不可分发"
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
