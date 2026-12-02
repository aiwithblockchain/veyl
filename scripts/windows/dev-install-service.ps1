#Requires -RunAsAdministrator
<#
.SYNOPSIS
  开发用：调用 veyl-service --install 安装服务。

.DESCRIPTION
  正式安装器在 W5 第二批；本脚本只是薄封装，实际动作与产品路径完全一致：
  复制到 C:\Program Files\Veyl\、收紧 %ProgramData%\Veyl 的 ACL、
  注册 LocalSystem 自动启动服务并启动。已安装时先停、换二进制、再启动。

  对端认证默认要求客户端有可验证的 Authenticode 签名，**与客户端路径无关**。
  本机没有签名环境时，可以用编译期开关 VEYL_WIN_ALLOW_UNSIGNED_DEV=1 构建
  debug 版（默认关闭、仅 debug、每次放行写 warn）；该构建不能用于 W2 验收。
#>
param(
  [string]$Binary = (Join-Path $PSScriptRoot "..\..\src-tauri\target\debug\veyl-service.exe"),
  [switch]$NoStart
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path $Binary)) {
  throw "找不到 $Binary。先在 src-tauri 下执行: cargo build --bin veyl-service"
}

$cliArgs = @("--install")
if ($NoStart) { $cliArgs += "--no-start" }

& $Binary @cliArgs
if ($LASTEXITCODE -ne 0) {
  throw "$Binary --install 失败（退出码 $LASTEXITCODE）"
}

Write-Host ""
Write-Host "下一步（普通用户 PowerShell，不要用管理员）："
Write-Host "  & '$env:ProgramFiles\Veyl\veyl-service.exe' --client status"
Write-Host "  & '$env:ProgramFiles\Veyl\veyl-service.exe' --client ping   # 仅 debug 构建"
Write-Host "对端认证要求签名：先跑 dev-sign.ps1，或用 VEYL_WIN_ALLOW_UNSIGNED_DEV=1 的 debug 构建"
Write-Host ""
Write-Host "服务日志：$env:ProgramData\Veyl\logs\service.log"
Write-Host "失败时先看：sc.exe query VeylService / 事件查看器 → Windows 日志 → 系统"
Write-Host "卸载：scripts\windows\dev-uninstall-service.ps1"
