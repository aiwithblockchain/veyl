# 用法：
#   powershell -ExecutionPolicy Bypass -File client\pc\scripts\dev.ps1
#       构建 debug 版 → 前台启动
#   powershell -ExecutionPolicy Bypass -File client\pc\scripts\dev.ps1 -Detach
#       构建后后台启动
#   powershell -ExecutionPolicy Bypass -File client\pc\scripts\dev.ps1 -NoOpen
#       只构建，不启动
#   powershell -ExecutionPolicy Bypass -File client\pc\scripts\dev.ps1 -KillExisting
#       构建前结束正在运行的 veyl-cli 实例
#   powershell -ExecutionPolicy Bypass -File client\pc\scripts\dev.ps1 -Help
#
# 会顺手做好随包运行时（sing-box.exe + wintun.dll）：必须在构建前就位，
# build.rs 要算它们的哈希编进二进制。
#
# TUN 还需要特权服务，那一步要管理员权限，单独跑：
#   scripts\windows\dev-install-service.ps1
# Proxy 模式不需要服务，构建完就能用。
#
# 前置：Windows 10/11 x64、node/npm、cargo（MSVC）；
#       先在本目录执行过 npm install。

[CmdletBinding()]
param(
    [switch]$Detach,
    [switch]$NoOpen,
    [switch]$KillExisting,
    [switch]$Help
)

$ErrorActionPreference = "Stop"

# 默认 4 个 cargo 并行任务（约等于性能核数），显式设置时保留。
if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = "4" }

try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch { }

function Fail([string]$message) {
    throw $message
}

if ($Help) {
    Get-Content $PSCommandPath | Select-Object -First 16 | ForEach-Object {
        $_ -replace '^# ?', ''
    }
    exit 0
}

if ($NoOpen -and $Detach) {
    Fail "-NoOpen 与 -Detach 不能同时使用"
}

$root = Split-Path -Parent $PSScriptRoot
$configPath = Join-Path $root "src-tauri\tauri.conf.json"
$cargoPath = Join-Path $root "src-tauri\Cargo.toml"

if (-not (Test-Path $configPath)) { Fail "找不到 $configPath" }
if (-not (Test-Path $cargoPath)) { Fail "找不到 $cargoPath" }
if (-not (Test-Path (Join-Path $root "node_modules"))) {
    Fail "缺少 node_modules。先执行：cd `"$root`"; npm install"
}

$config = Get-Content $configPath -Raw | ConvertFrom-Json
$product = $config.productName
if ([string]::IsNullOrWhiteSpace($product)) { Fail "读取 productName 失败" }

$cargoText = Get-Content $cargoPath -Raw
if ($cargoText -notmatch '(?m)^name\s*=\s*"([^"]+)"') {
    Fail "读取 Cargo 包名失败"
}
$cargoName = $Matches[1]

$exe = Join-Path $root "src-tauri\target\debug\$cargoName.exe"
$logsDir = Join-Path $root "build\logs"
$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
$log = Join-Path $logsDir "dev-$stamp.log"

foreach ($tool in @("node", "npm", "cargo")) {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
        Fail "缺少命令：$tool"
    }
}

. (Join-Path $root "scripts\lib\runtime-windows.ps1")

Write-Host "== veyl-cli 开发包（Windows）=="
Write-Host "目录：$root"
Write-Host "产物：$exe`n"

# 运行时必须在构建**之前**就位：build.rs 会把 sing-box.exe 与 wintun.dll 的哈希
# 编进二进制，服务按哈希核对后才执行——构建完再换文件就对不上了。
Write-Host "[1/3] 准备运行时与规则（sing-box.exe + wintun.dll + veyl-rules）"
$runtimeSource = Get-VeylCliRuntime -PcRoot $root
$rulesSource = Get-VeylCliRules -PcRoot $root
Write-Host "  运行时：$runtimeSource"
Write-Host "  规则：$rulesSource`n"

Write-Host "[2/3] 构建 debug 版"
# 旧实例会锁住 target\debug\veyl-cli.exe：必须在构建**之前**结束它，
# 否则链接阶段会以「拒绝访问」失败。没加 -KillExisting 时也在这里拦。
$running = Get-Process -Name $cargoName -ErrorAction SilentlyContinue
if ($running) {
    if (-not $KillExisting) {
        Fail "veyl-cli 正在运行（PID：$($running.Id -join ' ')）。先退出，或加 -KillExisting"
    }
    Write-Host "  结束旧实例：$($running.Id -join ' ')"
    $running | Stop-Process -Force
    Start-Sleep -Milliseconds 300
}
Push-Location $root
try {
    & npm run tauri -- build --debug --no-bundle
    if ($LASTEXITCODE -ne 0) { Fail "构建失败（退出码 $LASTEXITCODE）" }
} finally {
    Pop-Location
}

if (-not (Test-Path $exe)) { Fail "找不到构建产物：$exe" }

# 服务与看门狗是独立的 [[bin]]，`tauri build` 只构建应用本体。
# 正式包的 externalBin 暂存只在 release-windows.ps1 里做；开发构建用不到。
Write-Host "  构建特权服务与代理看门狗"
Push-Location $root
try {
    & cargo build --manifest-path "src-tauri\Cargo.toml" --bin veyl-cli-service --bin veyl-cli-proxy-guard
    if ($LASTEXITCODE -ne 0) { Fail "构建服务/看门狗失败（退出码 $LASTEXITCODE）" }
} finally {
    Pop-Location
}

# Proxy 模式从应用可执行文件同级的 runtime\ 读内核；TUN 还要装服务才有。
$staged = Copy-VeylCliRuntime -Source $runtimeSource -DestinationRoot (Split-Path -Parent $exe)
Write-Host "  运行时已就位：$staged"
Write-Host "  TUN 需要先装服务（管理员）：scripts\windows\dev-install-service.ps1"

Write-Host "`n[3/3] 启动"
New-Item -ItemType Directory -Force -Path $logsDir | Out-Null

if ($NoOpen) {
    Write-Host "  已跳过启动（-NoOpen）"
} elseif ($Detach) {
    $process = Start-Process -FilePath $exe -WorkingDirectory $root `
        -RedirectStandardOutput $log -RedirectStandardError "$log.err" -PassThru
    Write-Host "  已在后台启动（PID $($process.Id)）"
    Write-Host "  日志：$log"
} else {
    Write-Host "  前台运行，Ctrl-C 结束"
    Write-Host "  日志：$log`n"
    # PowerShell 5.1 会把原生程序写到 stderr 的每一行转成 NativeCommandError；
    # 本脚本开头是 Stop，App 的第一行日志就会把启动脚本打断（App 随之退出）。
    # 用 cmd 合并两个流：PowerShell 只看到 cmd 的 stdout，日志照样实时输出并写进
    # dev 日志；退出码仍由 cmd 透传。
    & cmd /c "`"$exe`" 2>&1" | Tee-Object -FilePath $log
    exit $LASTEXITCODE
}
