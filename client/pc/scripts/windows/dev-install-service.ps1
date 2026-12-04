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

  规则投放：产品路径（`--install`）只从 sidecar 旁的 `resources\rules` 投放，
  而开发安装（`target\debug` 旁没有 resources）靠本脚本下面的 Publish-VeylCliRules
  从 `src-tauri\resources\rules` 解包平铺到 `%ProgramData%\veyl-cli\rules\`；
  不投放的话带 rule_set 的 TUN 配置会以 rule_set_missing 失败（Proxy 不受影响）。
#>
param(
  [string]$Binary = (Join-Path $PSScriptRoot "..\..\src-tauri\target\debug\veyl-cli-service.exe"),
  [switch]$NoStart
)

$ErrorActionPreference = "Stop"

$pcRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
. (Join-Path $pcRoot "scripts\lib\runtime-windows.ps1")

# 规则集只认 tag：服务从 %ProgramData%\veyl-cli\rules\<tag>.srs 取文件。
# 归档里的布局是 geosite/<name>.srs，按 manifest 的 id 平铺成 <id>.srs。
# 产品路径由 veyl-cli-service --install 从 sidecar 旁的 resources\rules 投放；
# 开发安装（target\debug 旁没有 resources）在这里补齐，否则带 rule_set 的
# TUN 配置会返回 rule_set_missing。
function Publish-VeylCliRules {
    param([Parameter(Mandatory = $true)][string]$PcRoot)

    $sourceDir = Join-Path $PcRoot "src-tauri\resources\rules"
    $archive = Get-ChildItem -LiteralPath $sourceDir -Filter "veyl-rules-*.tar.zst" -ErrorAction SilentlyContinue |
        Sort-Object Name | Select-Object -Last 1
    if (-not $archive) {
        Write-Host "  没有规则归档：跳过投放（带 rule_set 的 TUN 配置会返回 rule_set_missing）"
        return
    }

    $tar = Join-Path $env:SystemRoot "System32\tar.exe"
    if (-not (Test-Path -LiteralPath $tar)) {
        throw "没有 $tar，无法解压规则归档；带 rule_set 的 TUN 配置会失败"
    }

    $target = Join-Path $env:ProgramData "veyl-cli\rules"
    $staging = Join-Path $env:TEMP ("veyl-cli-rules-" + [Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $staging | Out-Null
    try {
        & $tar -xf $archive.FullName -C $staging
        if ($LASTEXITCODE -ne 0) { throw "解压规则归档失败：$($archive.FullName)" }
        $manifestPath = Join-Path $staging "manifest.json"
        if (-not (Test-Path -LiteralPath $manifestPath)) {
            throw "规则归档里没有 manifest.json：$($archive.FullName)"
        }
        $manifest = Get-Content -LiteralPath $manifestPath -Raw -Encoding UTF8 | ConvertFrom-Json
        New-Item -ItemType Directory -Force -Path $target | Out-Null
        Get-ChildItem -LiteralPath $target -Filter "*.srs" -ErrorAction SilentlyContinue |
            Remove-Item -Force -ErrorAction SilentlyContinue
        $count = 0
        foreach ($item in $manifest.items) {
            $from = Join-Path $staging ($item.file -replace '/', '\')
            if (-not (Test-Path -LiteralPath $from)) { throw "规则归档缺少 $($item.file)" }
            Copy-Item -LiteralPath $from -Destination (Join-Path $target ($item.id + ".srs")) -Force
            $count += 1
        }
        Write-Host "  规则已投放：$count 个 .srs 到 $target"
    }
    finally {
        Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue
    }
}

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

# 服务已注册、数据目录已建：把规则集投放进去。失败即报——留下「能连但分流
# 全失败」比安装失败更难查。
Publish-VeylCliRules -PcRoot $pcRoot

Write-Host ""
Write-Host "通道鉴权用安装时钉住的 veyl-cli.exe 哈希：$env:ProgramData\veyl-cli\state\client.sha256"
Write-Host "本次钉住的是 $Client；请用该目录的开发版 App 验证 TUN，其它副本哈希不同会被拒绝。"
Write-Host ""
Write-Host "服务日志：$env:ProgramData\veyl-cli\logs\service.log"
Write-Host "安装日志：$env:ProgramData\veyl-cli\logs\install.log"
Write-Host "失败时先看：sc.exe query VeylCliService / 事件查看器 → Windows 日志 → 系统"
Write-Host "卸载：scripts\windows\dev-uninstall-service.ps1"
