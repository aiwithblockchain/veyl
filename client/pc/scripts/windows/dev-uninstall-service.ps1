#Requires -RunAsAdministrator
<#
.SYNOPSIS
  开发用：卸载本机 TUN 特权服务，并清掉开发机上的用户级残留。

.DESCRIPTION
  特权部分交给产品自己的卸载路径：调用 %ProgramFiles%\veyl-cli\veyl-cli-service.exe
  --uninstall。它负责停服务、删服务注册、收掉遗留 sing-box、移除 Wintun 适配器、
  清理仍指向本机回环的系统代理与 DNS 缓存，并删掉 %ProgramFiles%\veyl-cli 与
  %ProgramData%\veyl-cli。

  **数据目录一律被删（含 logs\service.log）**，没有「保留日志」这个开关了。安装日志
  会在删之前被复制成 %ProgramData%\VeylCli-uninstall-<时间>.log，排障信息不至于全丢。

  剩下的是产品路径不管的用户级残留，本脚本自己清：代理看门狗进程、家目录
  ~\.veyl-cli、HKCU 的登录兜底 RunOnce 条目。注意 HKCU 是**执行本脚本的那个用户**
  的，提权到别的账户时清不到目标用户的键——包括 App 在非提权父进程里做的那次代理
  清理，本脚本已提权，走不到那一段。

  两处刻意的保守：
  1. 家目录还有 proxy-lease.json 就直接停：租约里存的是用户原始代理设置的备份，
     删掉之后系统代理指向本机端口就没人能还原了（下次启动的清理只清手动代理、
     不还原 PAC）。先在 App 里断开 Proxy 模式再跑本脚本。
  2. `--uninstall` 没有成功（退出码 1 / 3 / 5）时不动用户级残留，也不杀看门狗：
     那是唯一能自动还原系统代理的东西，特权清理没做完就先留着。
#>
param()

$ErrorActionPreference = "Stop"

$home = Join-Path $env:USERPROFILE ".veyl-cli"
$lease = Join-Path $home "proxy-lease.json"

if (Test-Path $lease) {
  throw "家目录还有代理租约：$lease`n说明系统代理可能仍指着本机端口。先在 App 里断开 Proxy 模式（或手工恢复系统代理），再跑本脚本。"
}

$installDir = Join-Path $env:ProgramFiles "veyl-cli"
$target = Join-Path $installDir "veyl-cli-service.exe"

$privilegedExit = 0
if (Test-Path $target) {
  Write-Host "调用 $target --uninstall"
  & $target --uninstall
  $privilegedExit = $LASTEXITCODE
  switch ($privilegedExit) {
    0 { Write-Host "      服务、安装目录与数据目录已清理" }
    1 { Write-Warning "没有拿到管理员权限（或已在 UAC 处取消），服务没有卸载" }
    4 { Write-Warning "服务已删掉，但数据目录或二进制清理失败；看上面的输出与安装日志" }
    5 { Write-Warning "另一个安装/卸载正在进行，本次卸载什么都没做" }
    default { Write-Warning "卸载没有成功（退出码 $privilegedExit）；看上面的输出与安装日志" }
  }
} else {
  Write-Host "没有找到 $target（服务可能没装过，或安装目录已不在）；继续清理用户级残留"
}

# 特权清理没做完时收手：用户级残留里包含还原系统代理所需的记录。
if ($privilegedExit -ne 0) {
  Write-Warning "特权清理没有完成（退出码 $privilegedExit），本次保留 $home 与代理看门狗。"
  Write-Warning "先把上面的问题解决，再重跑本脚本。"
  exit $privilegedExit
}

# 代理看门狗：产品卸载路径不管它。
$guard = Get-Process -Name "veyl-cli-proxy-guard" -ErrorAction SilentlyContinue
if ($guard) {
  Write-Host "结束代理看门狗（PID $($guard.Id -join ' ')）"
  $guard | Stop-Process -Force
}

if (Test-Path $home) {
  Write-Host "删除 $home"
  Remove-Item -LiteralPath $home -Recurse -Force -ErrorAction SilentlyContinue
}

# 登录兜底：崩溃留下的 RunOnce 条目每次登录都会报一次「找不到文件」。
$runOnce = "HKCU:\Software\Microsoft\Windows\CurrentVersion\RunOnce"
if (Get-ItemProperty -Path $runOnce -Name "veyl-cli-proxy-guard" -ErrorAction SilentlyContinue) {
  Write-Host "清掉登录兜底条目（RunOnce）"
  Remove-ItemProperty -Path $runOnce -Name "veyl-cli-proxy-guard" -ErrorAction SilentlyContinue
}

Write-Host "卸载完成"
