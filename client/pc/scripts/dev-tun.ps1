# 用法：
#   powershell -ExecutionPolicy Bypass -File client\pc\scripts\dev-tun.ps1
#       构建 → 同步 TUN 服务（需要时弹一次 UAC）→ 前台启动
#   powershell -ExecutionPolicy Bypass -File client\pc\scripts\dev-tun.ps1 -Detach
#       服务就绪后后台启动 App，脚本立即返回
#   powershell -ExecutionPolicy Bypass -File client\pc\scripts\dev-tun.ps1 -NoOpen
#       只构建并同步服务，不启动 App
#   powershell -ExecutionPolicy Bypass -File client\pc\scripts\dev-tun.ps1 -KillExisting
#       构建前结束正在运行的 veyl-cli 实例
#   powershell -ExecutionPolicy Bypass -File client\pc\scripts\dev-tun.ps1 -SkipService
#       只做代理模式：不装服务、不弹 UAC
#   powershell -ExecutionPolicy Bypass -File client\pc\scripts\dev-tun.ps1 -ReinstallService
#       强制重装服务并重新钉住客户端哈希
#
# 为什么需要它：client/pc 的 TUN 走「LocalSystem 服务 + 命名管道」，服务端按
# 安装时钉住的客户端 SHA-256 放行（docs/design/platform-runtime/design.md「Windows TUN」）。每次
# 重建 veyl-cli.exe 后都要重新 --install 钉一次；本脚本把构建、装服务与启动
# 串起来，服务与 pin 都已是最新时不弹 UAC。
#
# 前置：同 dev.ps1（Windows 10/11 x64、node/npm/cargo、已 npm install）。
# 日志：build\logs\dev-tun-<时间戳>.log（前台标准输出）；
#       服务日志 %ProgramData%\veyl-cli\logs\service.log；
#       安装日志 %ProgramData%\veyl-cli\logs\install.log。

[CmdletBinding()]
param(
    [switch]$Detach,
    [switch]$NoOpen,
    [switch]$KillExisting,
    [switch]$SkipService,
    [switch]$ReinstallService,
    [switch]$Help
)

$ErrorActionPreference = "Stop"

# 与 dev.ps1 一致：App 日志是 UTF-8，设置控制台编码避免中文变乱码。
try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch { }

$root = Split-Path -Parent $PSScriptRoot
$srcTauri = Join-Path $root "src-tauri"
$appExe = Join-Path $srcTauri "target\debug\veyl-cli.exe"
$serviceExe = Join-Path $srcTauri "target\debug\veyl-cli-service.exe"
$stagedRuntime = Join-Path $srcTauri "target\debug\runtime"
$installDir = Join-Path $env:ProgramFiles "veyl-cli"
$dataDir = Join-Path $env:ProgramData "veyl-cli"
$serviceName = "VeylCliService"
$pinPath = Join-Path $dataDir "state\client.sha256"
$logsDir = Join-Path $root "build\logs"

function Fail([string]$message) {
    throw $message
}

function Test-Admin {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Get-Sha256([string]$path) {
    return (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLower()
}

# 服务二进制、随包运行时与客户端 pin 全都和本次构建一致才算就绪。
# pin 必须重新比较：重建 veyl-cli.exe 后旧 pin 会让服务拒绝每一次连接。
function Test-TunReady {
    if ($ReinstallService.IsPresent) { return $false }

    $service = Get-Service -Name $serviceName -ErrorAction SilentlyContinue
    if (-not $service -or $service.Status -ne "Running") { return $false }

    $installed = Join-Path $installDir "veyl-cli-service.exe"
    if (-not (Test-Path -LiteralPath $installed)) { return $false }
    if ((Get-Sha256 $installed) -ne (Get-Sha256 $serviceExe)) { return $false }

    foreach ($name in @("sing-box.exe", "wintun.dll")) {
        $source = Join-Path $stagedRuntime $name
        $target = Join-Path $installDir ("runtime\" + $name)
        if (-not (Test-Path -LiteralPath $source)) { return $false }
        if (-not (Test-Path -LiteralPath $target)) { return $false }
        if ((Get-Sha256 $source) -ne (Get-Sha256 $target)) { return $false }
    }

    # 归档存在时，服务数据目录里必须已有投放好的 .srs；否则带 rule_set 的
    # 配置会在服务端 rule_set_missing（dev-install-service.ps1 负责投放）。
    $archive = Get-ChildItem -LiteralPath (Join-Path $srcTauri "resources\rules") -Filter "veyl-rules-*.tar.zst" -ErrorAction SilentlyContinue |
        Sort-Object Name | Select-Object -Last 1
    if ($archive) {
        $rulesDir = Join-Path $dataDir "rules"
        if (-not (Test-Path -LiteralPath $rulesDir)) { return $false }
        if (@(Get-ChildItem -LiteralPath $rulesDir -Filter "*.srs" -ErrorAction SilentlyContinue).Count -eq 0) {
            return $false
        }
    }

    if (-not (Test-Path -LiteralPath $pinPath)) { return $false }
    $pinned = (Get-Content -LiteralPath $pinPath -Raw).Trim().ToLower()
    return $pinned -eq ("v1 " + (Get-Sha256 $appExe))
}

function Invoke-InstallService {
    $script = Join-Path $PSScriptRoot "windows\dev-install-service.ps1"
    $argumentLine = '-NoProfile -ExecutionPolicy Bypass -File "{0}" -Binary "{1}"' -f $script, $serviceExe
    $shell = (Get-Process -Id $PID).Path
    Write-Host "  服务或客户端哈希不是最新：弹一次 UAC 安装"
    $child = Start-Process -FilePath $shell -Verb RunAs -Wait -PassThru -ArgumentList $argumentLine
    if ($child.ExitCode -ne 0) {
        Fail "服务安装失败（退出码 $($child.ExitCode)）。TUN 不可用，代理模式不受影响；安装日志见 $dataDir\logs\install.log"
    }
}

function Show-Help {
    Write-Host @'
用法：powershell -ExecutionPolicy Bypass -File client\pc\scripts\dev-tun.ps1 [选项]

  （无参数）        构建 → 同步 TUN 服务（需要时 UAC）→ 前台启动
  -Detach           服务就绪后后台启动 App
  -NoOpen           只构建并同步服务，不启动 App
  -KillExisting     构建前结束正在运行的 veyl-cli 实例
  -SkipService      只做代理模式：不装服务、不弹 UAC
  -ReinstallService 强制重装服务并重新钉住客户端哈希
  -Help             打印本说明

普通窗口运行；App 始终以当前用户身份启动，不要用管理员窗口跑本脚本。
'@
}

if ($Help) {
    Show-Help
    exit 0
}

try {
    if ($Detach -and $NoOpen) { Fail "-Detach 与 -NoOpen 不能同时使用" }
    if ($env:OS -ne "Windows_NT") { Fail "dev-tun.ps1 只能在 Windows 上运行" }

    Write-Host "== veyl-cli Windows TUN 开发启动 =="
    Write-Host "目录：$root"
    if (Test-Admin) {
        Write-Warning "当前窗口是管理员权限：App 也会以管理员身份运行。建议用普通 PowerShell 重跑"
    }

    # 构建交给 dev.ps1（运行时、App、服务与看门狗，并在构建前结束旧实例）。
    $devScript = Join-Path $PSScriptRoot "dev.ps1"
    $buildArgs = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", $devScript, "-NoOpen")
    if ($KillExisting.IsPresent) { $buildArgs += "-KillExisting" }
    $shell = (Get-Process -Id $PID).Path
    & $shell @buildArgs
    if ($LASTEXITCODE -ne 0) { Fail "构建失败（退出码 $LASTEXITCODE）" }

    foreach ($path in @($appExe, $serviceExe)) {
        if (-not (Test-Path -LiteralPath $path)) { Fail "找不到构建产物：$path" }
    }

    # 服务与哈希钉住
    if ($SkipService) {
        Write-Host "`n[TUN 服务] -SkipService：跳过服务与哈希钉住（只有代理模式）"
    }
    elseif (Test-TunReady) {
        Write-Host "`n[TUN 服务] 服务与客户端哈希都已是最新，跳过 UAC"
    }
    else {
        Write-Host "`n[TUN 服务] 同步服务"
        Invoke-InstallService
    }

    if ($SkipService) {
        Write-Host "TUN 服务：已按 -SkipService 跳过（只有代理模式）"
    }
    else {
        $service = Get-Service -Name $serviceName -ErrorAction SilentlyContinue
        if ($service -and $service.Status -eq "Running") {
            Write-Host "TUN 服务：$serviceName 已安装并在运行"
        }
        else {
            Write-Warning "TUN 服务未安装或未运行：TUN 会返回 helper_missing。重跑并在 UAC 弹窗里选「是」"
        }
    }

    if ($NoOpen) {
        Write-Host "`n[启动] -NoOpen：不启动 App"
        exit 0
    }

    # 启动
    Write-Host "`n[启动]"
    New-Item -ItemType Directory -Force -Path $logsDir | Out-Null
    $stamp = Get-Date -Format "yyyyMMdd-HHmmss"

    if ($Detach) {
        $outLog = Join-Path $logsDir ("dev-tun-{0}.log" -f $stamp)
        $errLog = Join-Path $logsDir ("dev-tun-{0}.err.log" -f $stamp)
        $process = Start-Process -FilePath $appExe -WorkingDirectory $root `
            -RedirectStandardOutput $outLog -RedirectStandardError $errLog -PassThru
        Start-Sleep -Seconds 2
        if ($process.HasExited) {
            Write-Warning "App 已退出（退出码 $($process.ExitCode)）。日志：$errLog"
            exit 1
        }
        Write-Host "  已在后台启动（PID $($process.Id)）"
        Write-Host "  标准输出：$outLog"
        Write-Host "  标准错误：$errLog"
    }
    else {
        $log = Join-Path $logsDir ("dev-tun-{0}.log" -f $stamp)
        Write-Host "  前台运行，Ctrl-C 结束"
        Write-Host "  日志：$log`n"
        # 与 dev.ps1 同理：PS 5.1 会把 App 的 stderr 日志当成 NativeCommandError，
        # 脚本又是 Stop；用 cmd 合并两个流，PowerShell 只看到 stdout。
        & cmd /c "`"$appExe`" 2>&1" | Tee-Object -FilePath $log
        exit $LASTEXITCODE
    }
}
catch {
    Write-Host "错误：$($_.Exception.Message)" -ForegroundColor Red
    exit 1
}
