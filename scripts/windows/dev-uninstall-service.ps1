#Requires -RunAsAdministrator
<#
.SYNOPSIS
  开发用：调用 veyl-service --uninstall 卸载服务与数据目录。

.DESCRIPTION
  与产品卸载路径一致：停服务 → 删服务 → 尽力删 Wintun 适配器 →
  删服务二进制与空安装目录 → 删 %ProgramData%\Veyl（含日志）。
  卸载程序若正从安装目录运行，二进制会被登记到下次重启时删除。
#>
param(
  [string]$Binary = (Join-Path $env:ProgramFiles "Veyl\veyl-service.exe")
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path $Binary)) {
  $Binary = Join-Path $PSScriptRoot "..\..\src-tauri\target\debug\veyl-service.exe"
}
if (-not (Test-Path $Binary)) {
  throw "找不到已安装的 veyl-service.exe（$env:ProgramFiles\Veyl），也没有 debug 构建"
}

& $Binary --uninstall
exit $LASTEXITCODE
