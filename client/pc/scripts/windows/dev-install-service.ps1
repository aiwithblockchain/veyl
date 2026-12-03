#Requires -RunAsAdministrator
<#
.SYNOPSIS
  开发用：调用 veyl-cli-service.exe --install 装本机 TUN 特权服务。

.DESCRIPTION
  这不是正式安装器，只是薄封装——实际动作与产品路径完全一致：
  复制服务二进制到 C:\Program Files\veyl-cli\、收紧 %ProgramData%\veyl-cli 的 ACL、
  投放随包运行时、注册 LocalSystem 自动启动服务并启动。已安装时先停、换二进制、再启动。

  通道鉴权是**安装时哈希钉住**：--install 把与 veyl-cli-service.exe 同目录的
  veyl-cli.exe 的 SHA-256 写进 %ProgramData%\veyl-cli\state\client.sha256，
  服务端只放行字节与钉住值一致的客户端。所以本脚本要求那个 veyl-cli.exe 存在，
  钉住的也是它——换另一个构建产物来连会被拒。debug 构建的 --client 调试工具
  调用方不是被钉住的客户端，同样会被拒，验证请走 App 的 TUN 流程。

  规则投放这里没有：服务端从 %ProgramData%\veyl-cli\rules\*.srs 取规则集，而往
  那里写的那段还没做（见 docs\windows-verification.md §4）。带 rule_set 的配置在
  TUN 下会以 rule_set_missing 失败，Proxy 模式不受影响。
#>
param(
  [string]$Binary = (Join-Path $PSScriptRoot "..\..\src-tauri\target\debug\veyl-cli-service.exe"),
  [switch]$NoStart
)

$ErrorActionPreference = "Stop"

$pcRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
. (Join-Path $pcRoot "scripts\lib\runtime-windows.ps1")

if (-not (Test-Path $Binary)) {
  throw "找不到 $Binary。先在 src-tauri 下执行: cargo build --bin veyl-cli-service"
}

$Client = Join-Path (Split-Path $Binary) "veyl-cli.exe"
if (-not (Test-Path $Client)) {
  throw "找不到 $Client。--install 需要与 veyl-cli-service.exe 同目录的 veyl-cli.exe 来钉住客户端哈希；先在 src-tauri 下执行: cargo build --bin veyl-cli --bin veyl-cli-service"
}

# --install 从「服务二进制同级的 runtime\」取随包运行时；debug 构建下缺了就跳过
# 投放，装完连 TUN 会报 runtime_missing。dev.ps1 会先把运行时放到那里，单独跑
# 本脚本时这里补一次同样的动作。
#
# 判据与 install.rs 的 copy_runtime 对齐：两个文件缺任何一个都算没备齐——只看
# sing-box.exe 会漏掉「有 sing-box 但缺 wintun.dll」，那时 --install 会在投放
# 阶段回滚并报「随包运行时缺少 …wintun.dll」。
$runtimeDir = Join-Path (Split-Path $Binary) "runtime"
$runtimeNames = @("sing-box.exe", "wintun.dll")
if (@($runtimeNames | Where-Object { -not (Test-Path (Join-Path $runtimeDir $_)) }).Count -gt 0) {
  $runtimeSource = Get-VeylCliRuntime -PcRoot $pcRoot
  Copy-VeylCliRuntime -Source $runtimeSource -DestinationRoot (Split-Path $Binary) | Out-Null
  Write-Host "已备好随包运行时：$runtimeDir"
}

$cliArgs = @("--install")
if ($NoStart) { $cliArgs += "--no-start" }

& $Binary @cliArgs
if ($LASTEXITCODE -ne 0) {
  throw "$Binary --install 失败（退出码 $LASTEXITCODE）"
}

Write-Host ""
Write-Host "通道鉴权用安装时钉住的 veyl-cli.exe 哈希：$env:ProgramData\veyl-cli\state\client.sha256"
Write-Host "本次钉住的是 $Client；请用该目录的开发版 App 验证 TUN，其它副本哈希不同会被拒绝。"
Write-Host ""
Write-Host "服务日志：$env:ProgramData\veyl-cli\logs\service.log"
Write-Host "安装日志：$env:ProgramData\veyl-cli\logs\install.log"
Write-Host "失败时先看：sc.exe query VeylCliService / 事件查看器 → Windows 日志 → 系统"
Write-Host "卸载：scripts\windows\dev-uninstall-service.ps1"
