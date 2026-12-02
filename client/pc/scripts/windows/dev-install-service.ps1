#Requires -RunAsAdministrator
<#
.SYNOPSIS
  开发用：把一个本地构建的 veyl-cli-service.exe 装成 LocalSystem 服务。

.DESCRIPTION
  这不是正式安装器。它只做验证服务骨架与管道所需的最小动作：
  复制到 C:\Program Files\veyl-cli\、投放 sing-box.exe 与 wintun.dll、
  建立 C:\ProgramData\veyl-cli\ 并收紧 ACL、用 New-Service 注册 VeylCliService。

  与主客户端的 dev-install-service.ps1 是同一套流程，只是身份不同（服务名、
  安装目录、管道名都取自 veyl-cli 自己的 identity，两者可以并存）。

  对端认证默认要求客户端有可验证的 Authenticode 签名。本机没有签名环境时，
  可以用 -AllowUnsigned 传一条编译期开关的说明——注意那个开关必须在**构建时**
  设成 VEYL_WIN_ALLOW_UNSIGNED_DEV=1，两个二进制都要，装完再设无效。

  服务只从安装目录读运行时，再按哈希复制到 %ProgramData% 后执行；
  用户可写的位置（per-user 应用目录、%TEMP%）永远不参与。
#>
param(
  [string]$Binary = (Join-Path $PSScriptRoot "..\..\src-tauri\target\debug\veyl-cli-service.exe"),
  [string]$ServiceName = "VeylCliService",
  [switch]$NoStart
)

$ErrorActionPreference = "Stop"

$pcRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
. (Join-Path $pcRoot "scripts\lib\runtime-windows.ps1")

if (-not (Test-Path $Binary)) {
  throw "找不到 $Binary。先在 src-tauri 下执行: cargo build --bin veyl-cli-service"
}

$installDir = Join-Path $env:ProgramFiles "veyl-cli"
$dataDir = Join-Path $env:ProgramData "veyl-cli"
$logsDir = Join-Path $dataDir "logs"

Write-Host "[1/5] 创建 $installDir"
New-Item -ItemType Directory -Force -Path $installDir | Out-Null

function Set-DataAcl {
  param(
    [string]$Path,
    [bool]$UsersRead
  )
  $acl = New-Object System.Security.AccessControl.DirectorySecurity
  # 切断继承，只留显式规则；父目录的 Users ACE 不会漏进来。
  $acl.SetAccessRuleProtection($true, $false)
  $entries = @(
    @{ Sid = "S-1-5-18"; Rights = "FullControl" },      # SYSTEM
    @{ Sid = "S-1-5-32-544"; Rights = "FullControl" }   # Administrators
  )
  if ($UsersRead) {
    $entries += @{ Sid = "S-1-5-32-545"; Rights = "ReadAndExecute" }  # Users
  }
  # 用 SID 而不是本地化组名：中文 Windows 的显示名不一样。
  foreach ($entry in $entries) {
    $identity = New-Object System.Security.Principal.SecurityIdentifier($entry.Sid)
    $rule = New-Object System.Security.AccessControl.FileSystemAccessRule(
      $identity,
      $entry.Rights,
      [System.Security.AccessControl.InheritanceFlags]"ContainerInherit, ObjectInherit",
      [System.Security.AccessControl.PropagationFlags]"None",
      [System.Security.AccessControl.AccessControlType]"Allow")
    $acl.AddAccessRule($rule)
  }
  # 所有者必须是管理员或 SYSTEM：所有者隐含 WRITE_DAC，普通用户一旦成为所有者
  # 就能给自己加写权限。服务启动时会校验这一点并拒绝启动。
  $adminSid = New-Object System.Security.Principal.SecurityIdentifier("S-1-5-32-544")
  $acl.SetOwner($adminSid)
  Set-Acl -Path $Path -AclObject $acl
}

Write-Host "[2/5] 收紧 $dataDir（只允许 SYSTEM/Administrators）；$logsDir 额外给 Users 只读"
New-Item -ItemType Directory -Force -Path $dataDir | Out-Null
Set-DataAcl -Path $dataDir -UsersRead $false
New-Item -ItemType Directory -Force -Path $logsDir | Out-Null
Set-DataAcl -Path $logsDir -UsersRead $true

$target = Join-Path $installDir "veyl-cli-service.exe"
Write-Host "[3/5] 复制服务二进制与运行时到 $installDir"
if (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue) {
  Write-Host "      已有同名服务，先停止并删除"
  Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
  $deadline = (Get-Date).AddSeconds(10)
  while ((Get-Service -Name $ServiceName -ErrorAction SilentlyContinue).Status -ne "Stopped" -and (Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 200
  }
  & sc.exe delete $ServiceName | Out-Null
  Start-Sleep -Seconds 1
}
Copy-Item -LiteralPath $Binary -Destination $target -Force

# 运行时与 App 用的是同一份（App 的 Proxy 模式从 exe 同级的 runtime\ 读）。
$runtimeSource = Get-VeylCliRuntime -PcRoot $pcRoot
$runtimeTarget = Copy-VeylCliRuntime -Source $runtimeSource -DestinationRoot $installDir
Write-Host "      运行时：$runtimeTarget"

Write-Host "[4/5] 注册服务 $ServiceName（LocalSystem / Automatic）"
# New-Service 会正确引用带空格的路径；sc.exe create 在 PowerShell 里容易被引号坑到。
$quoted = '"{0}"' -f $target
New-Service -Name $ServiceName -BinaryPathName $quoted `
  -DisplayName "veyl-cli Privileged Service" -StartupType Automatic | Out-Null
& sc.exe description $ServiceName "veyl-cli 的 TUN 特权服务（开发安装脚本）" | Out-Null
& sc.exe failure $ServiceName reset= 86400 actions= restart/60000/restart/60000 | Out-Null

if ($NoStart) {
  Write-Host "[5/5] 已注册但未启动（-NoStart）"
  exit 0
}

Write-Host "[5/5] 启动服务"
Start-Service -Name $ServiceName
Start-Sleep -Seconds 1
Get-Service -Name $ServiceName | Format-List Name, Status, StartType

Write-Host ""
Write-Host "下一步（普通用户 PowerShell，不要用管理员）："
Write-Host "  & '$target' --client status"
Write-Host "预期：status 五个字段齐全；debug 构建的 --client ping 返回 ok=true"
Write-Host ""
Write-Host "服务日志：$logsDir\service.log"
Write-Host "失败时先看：sc.exe query $ServiceName / 事件查看器 → Windows 日志 → 系统"
Write-Host "卸载：scripts\windows\dev-uninstall-service.ps1"
