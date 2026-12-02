# 随包运行时的准备（Windows）：sing-box.exe + wintun.dll。
#
# 两个 APP 共用同一份上游产物，抓取脚本在主客户端（scripts/runtime/fetch-runtime.mjs），
# 它把产物写到 <仓库根>\src-tauri\resources\runtime\。这里负责把它拷进 veyl-cli 自己的
# resources：build.rs 会重算这两个文件的哈希编进二进制，服务再按哈希核对后才执行，
# 对不上就失败关闭。
#
# 由 scripts\dev.ps1 与 scripts\windows\dev-install-service.ps1 点源引入。

# 返回 veyl-cli 的运行时目录（<pc>\src-tauri\resources\runtime），缺什么补什么。
function Get-VeylCliRuntime {
    param(
        [Parameter(Mandatory = $true)][string]$PcRoot
    )

    $repoRoot = (Resolve-Path (Join-Path $PcRoot "..\..")).Path
    $target = Join-Path $PcRoot "src-tauri\resources\runtime"
    $names = @("sing-box.exe", "wintun.dll", "wintun-LICENSE.txt")

    $missing = @($names | Where-Object { -not (Test-Path (Join-Path $target $_)) })
    if ($missing.Count -eq 0) {
        return $target
    }

    if (-not (Get-Command node -ErrorAction SilentlyContinue)) {
        throw "缺少 node，无法抓取运行时（scripts\runtime\fetch-runtime.mjs）"
    }

    Write-Host "  抓取 Windows 运行时，缺：$($missing -join ', ')"
    Push-Location $repoRoot
    try {
        & node "scripts\runtime\fetch-runtime.mjs" --platform=windows --arch=x86_64
        if ($LASTEXITCODE -ne 0) { throw "抓取运行时失败（退出码 $LASTEXITCODE）" }
    } finally {
        Pop-Location
    }

    $source = Join-Path $repoRoot "src-tauri\resources\runtime"
    New-Item -ItemType Directory -Force -Path $target | Out-Null
    foreach ($name in $names) {
        $from = Join-Path $source $name
        if (-not (Test-Path $from)) { throw "抓取完成但找不到 $from" }
        Copy-Item -LiteralPath $from -Destination (Join-Path $target $name) -Force
    }
    return $target
}

# 把运行时放到某个目录的 runtime\ 下（App 与服务的查找位置都是「同级 runtime 目录」）。
function Copy-VeylCliRuntime {
    param(
        [Parameter(Mandatory = $true)][string]$Source,
        [Parameter(Mandatory = $true)][string]$DestinationRoot
    )

    $destination = Join-Path $DestinationRoot "runtime"
    New-Item -ItemType Directory -Force -Path $destination | Out-Null
    foreach ($name in @("sing-box.exe", "wintun.dll", "wintun-LICENSE.txt")) {
        $from = Join-Path $Source $name
        if (-not (Test-Path $from)) { throw "缺少 $from" }
        Copy-Item -LiteralPath $from -Destination (Join-Path $destination $name) -Force
    }
    return $destination
}
