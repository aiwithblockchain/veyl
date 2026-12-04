# 随包运行时的准备（Windows）：sing-box.exe + wintun.dll。
#
# 两个 APP 共用同一份上游产物，抓取脚本在主客户端（scripts/runtime/fetch-runtime.mjs），
# 它把产物写到 <仓库根>\src-tauri\resources\runtime\。这里负责把它拷进 veyl-cli 自己的
# resources：build.rs 会重算这两个文件的哈希编进二进制，服务再按哈希核对后才执行，
# 对不上就失败关闭。
#
# 由 scripts\dev.ps1、scripts\windows\dev-install-service.ps1 与 scripts\release-windows.ps1
# 点源引入。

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

# 规则归档（<pc>\src-tauri\resources\rules\veyl-rules-*.tar.zst）。
#
# Windows 侧没有 helper 解包规则，但订阅里带 rule_set 的配置仍然要靠随包归档才能连上；
# resources\rules\*.tar.zst 被 gitignore，打包前缺了**不会报错**，只在运行时表现为
# rule_set_missing。所以发布脚本必须先调这里补齐。
#
# 与 Get-VeylCliRuntime 同一套顺序：仓库根已有就复用，否则调仓库脚本生成。
function Get-VeylCliRules {
    param(
        [Parameter(Mandatory = $true)][string]$PcRoot
    )

    $repoRoot = (Resolve-Path (Join-Path $PcRoot "..\..")).Path
    $target = Join-Path $PcRoot "src-tauri\resources\rules"
    $rootRules = Join-Path $repoRoot "src-tauri\resources\rules"

    if (@(Get-ChildItem $target -Filter "veyl-rules-*.tar.zst" -ErrorAction SilentlyContinue).Count -gt 0) {
        return $target
    }

    if (@(Get-ChildItem $rootRules -Filter "veyl-rules-*.tar.zst" -ErrorAction SilentlyContinue).Count -eq 0) {
        if (-not (Get-Command node -ErrorAction SilentlyContinue)) {
            throw "缺少 node，无法抓取规则归档（scripts\rules\fetch-rules.mjs）"
        }
        Write-Host "  抓取规则归档…"
        Push-Location $repoRoot
        try {
            & node "scripts\rules\fetch-rules.mjs"
            if ($LASTEXITCODE -ne 0) { throw "抓取规则归档失败（退出码 $LASTEXITCODE）" }
        } finally {
            Pop-Location
        }
    } else {
        Write-Host "  复用仓库根已下载的规则归档"
    }

    New-Item -ItemType Directory -Force -Path $target | Out-Null
    Copy-Item -Path (Join-Path $rootRules "veyl-rules-*.tar.zst") -Destination $target -Force
    # SOURCE.txt 与归档必须同源：SOURCE.txt 里的 archive_sha256 是
    # `veyl-cli-service --install` 的整包校验依据之一，落后于归档会让正式安装
    # 失败关闭（2026-12-03 就出现过：归档升到 11-20，pc 里跟踪的 SOURCE.txt
    # 还是 11-12）。这里总是覆盖；覆盖后工作区出现改动就提交它，别让两边再漂。
    foreach ($name in @("SOURCE.txt", "LICENSE-geosite.txt", "LICENSE-geoip.txt", "LICENSE-GPL-3.0.txt")) {
        $from = Join-Path $rootRules $name
        if (Test-Path $from) {
            Copy-Item -LiteralPath $from -Destination (Join-Path $target $name) -Force
        }
    }
    return $target
}

# 把 [[bin]] 产物暂存成 Tauri 的 externalBin 形态：<名字>-<目标三元组>.exe。
#
# tauri.release-windows.conf.json 的 bundle.externalBin 指的就是 <pc>\src-tauri\binaries\；
# Tauri 按这个带三元组后缀的名字找文件，装完再落成基名放到 App 同级（安装根）。
# 看门狗的 guard_binary() 取 current_exe() 的目录，必须与 App 同级——所以两条都用
# externalBin，不能只靠 resources 映射。
#
# 必须在打包（带 --config 的 tauri build）之前调用：tauri-build 会在 cargo 编译期
# 按目标三元组校验文件是否存在，找不到直接报 does not exist。
function Stage-VeylCliSidecars {
    param(
        [Parameter(Mandatory = $true)][string]$PcRoot,
        [Parameter(Mandatory = $true)][string]$TargetTriple,
        [Parameter(Mandatory = $true)][string]$SourceDir
    )

    $staging = Join-Path $PcRoot "src-tauri\binaries"
    New-Item -ItemType Directory -Force -Path $staging | Out-Null
    foreach ($name in @("veyl-cli-service", "veyl-cli-proxy-guard")) {
        $from = Join-Path $SourceDir "$name.exe"
        if (-not (Test-Path $from)) { throw "缺少构建产物：$from" }
        $to = Join-Path $staging "$name-$TargetTriple.exe"
        Copy-Item -LiteralPath $from -Destination $to -Force
        Write-Host "  $to"
    }
    return $staging
}
