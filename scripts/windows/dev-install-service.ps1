#Requires -RunAsAdministrator
<#
.SYNOPSIS
  开发用：调用 veyl-service --install 安装服务。

.DESCRIPTION
  正式安装器在 W5 第二批；本脚本只是薄封装，实际动作与产品路径完全一致：
  复制到 C:\Program Files\Veyl\、收紧 %ProgramData%\Veyl 的 ACL、
  注册 LocalSystem 自动启动服务并启动。已安装时先停、换二进制、再启动。

  对端认证为安装时哈希钉住：--install 把客户端 veyl.exe 的 SHA-256 写入
  %ProgramData%\Veyl\state\client.sha256，服务端只放行哈希一致的客户端。
  验证请用 App 的 Tun 流程；--client 调试工具会被哈希鉴权拒绝。
#>
param(
  [string]$Binary = (Join-Path $PSScriptRoot "..\..\src-tauri\target\debug\veyl-service.exe"),
  [switch]$NoStart
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path $Binary)) {
  throw "找不到 $Binary。先在 src-tauri 下执行: cargo build --bin veyl-service"
}

$Client = Join-Path (Split-Path $Binary) "veyl.exe"
if (-not (Test-Path $Client)) {
  throw "找不到 $Client。--install 需要与 veyl-service.exe 同目录的 veyl.exe 来钉住客户端哈希；先在 src-tauri 下执行: cargo build --bin veyl --bin veyl-service"
}

$cliArgs = @("--install")
if ($NoStart) { $cliArgs += "--no-start" }

& $Binary @cliArgs
if ($LASTEXITCODE -ne 0) {
  throw "$Binary --install 失败（退出码 $LASTEXITCODE）"
}

Write-Host ""
Write-Host "Windows TUN 通道鉴权使用安装时钉住的 veyl.exe 哈希（--install 已写入"
Write-Host "$env:ProgramData\Veyl\state\client.sha256）。"
Write-Host "本次钉住的是 $Client；请用该目录的开发版 App 验证 Tun，其它副本哈希不同会被拒绝。"
Write-Host "--client 调试工具会被哈希鉴权拒绝。"
Write-Host ""
Write-Host "服务日志：$env:ProgramData\Veyl\logs\service.log"
Write-Host "失败时先看：sc.exe query VeylService / 事件查看器 → Windows 日志 → 系统"
Write-Host "卸载：scripts\windows\dev-uninstall-service.ps1"
