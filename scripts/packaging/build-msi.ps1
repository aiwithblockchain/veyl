# 用法：
#   pwsh scripts/packaging/build-msi.ps1           只构建未签名 NSIS 安装包
#   pwsh scripts/packaging/build-msi.ps1 -Sign     构建并签名（没有凭据直接失败）
#
# 文件名保留 build-msi.ps1 兼容旧命令，产物已改为 NSIS：
# Windows 发布物统一为 NSIS（卸载钩子只在 NSIS 生效）；MSI 不再发布，
# 仅本机调试时可以手工打，且明确不含服务清理。
#
# 前置：Windows、node/npm、cargo、Rust MSVC toolchain、NSIS（Tauri 会自动下载）
# 产物：build\packages\<Product>-<version>-x64-setup.exe
# 日志：build\logs\build-nsis-<timestamp>.log
#
# 签名顺序固定：签 exe → 打包 NSIS → 签安装包。
# 签名失败必须让整个脚本失败——不存在「忽略退出码继续出包」的分支。

[CmdletBinding()]
param(
    [switch]$Sign,
    [switch]$Help
)

$ErrorActionPreference = "Stop"

if ($Help) {
    Get-Content $PSCommandPath | Select-Object -First 14 | ForEach-Object { $_ -replace '^#\s?', '' }
    exit 0
}

$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$buildDir = Join-Path $root "build"
$packagesDir = Join-Path $buildDir "packages"
$logsDir = Join-Path $buildDir "logs"

New-Item -ItemType Directory -Force -Path $packagesDir | Out-Null
New-Item -ItemType Directory -Force -Path $logsDir | Out-Null

$logPath = Join-Path $logsDir ("build-nsis-{0}.log" -f (Get-Date -Format "yyyyMMdd-HHmmss"))
Start-Transcript -Path $logPath -Force | Out-Null

function Fail([string]$message) {
    throw $message
}

# W5-05 回归断言：安装器里 File /oname=veyl-service.exe 必须恰好 1 条，且来自
# externalBin 暂存的 binaries\ sidecar。Tauri 会按 [[bin]] 再打一份 cargo 产物；
# 若 required-features 语义变化，这里会重新出现第二条并覆盖暂存产物，构建必须失败。
function Assert-ServiceSidecarOnly([string]$NsiPath) {
    if (-not (Test-Path $NsiPath)) {
        Fail "找不到 installer.nsi：$NsiPath"
    }
    $lines = @(Select-String -Path $NsiPath -Pattern '^\s*File\b.*?/oname=veyl-service\.exe')
    if ($lines.Count -ne 1) {
        Fail "installer.nsi 里 File /oname=veyl-service.exe 有 $($lines.Count) 条（应为 1 条）：$NsiPath。Tauri 可能又自动打包了 veyl-service，检查 required-features 语义"
    }
    if (-not $lines[0].Line.Contains('binaries\')) {
        Fail "veyl-service.exe 不是来自 binaries\ 暂存的 sidecar：$($lines[0].Line.Trim())。Tauri 可能又自动打包了 veyl-service，检查 required-features 语义"
    }
}

try {
    if ($env:OS -ne "Windows_NT") {
        Fail "build-msi.ps1 只能在 Windows 上运行"
    }

    Write-Host "== Veyl Windows 打包（NSIS）=="
    Write-Host "仓库：$root"
    Write-Host "日志：$logPath"

    foreach ($tool in @("node", "npm", "cargo")) {
        if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
            Fail "缺少命令：$tool"
        }
    }

    $version = (Get-Content (Join-Path $root "package.json") -Raw | ConvertFrom-Json).version
    $config = Get-Content (Join-Path $root "src-tauri/tauri.conf.json") -Raw | ConvertFrom-Json
    $productName = $config.productName
    if (-not $version) { Fail "读取版本号失败" }
    if (-not $productName) { Fail "读取 productName 失败" }

    $packageName = $null
    $section = $null
    foreach ($line in Get-Content (Join-Path $root "src-tauri/Cargo.toml")) {
        $trimmed = $line.Trim()
        if ($trimmed -match '^\[.+\]$') { $section = $trimmed; continue }
        if ($section -eq '[package]' -and $trimmed -match '^name\s*=\s*"([^"]+)"') {
            $packageName = $Matches[1]
            break
        }
    }
    if (-not $packageName) { Fail "读取 Cargo 包名失败" }

    Write-Host "版本：$version"
    Write-Host "产品名：$productName"

    Write-Host "`n[0/5] 规则数据、运行时与图标"
    $rulesArchive = Get-ChildItem (Join-Path $root "src-tauri/resources/rules") -Filter "veyl-rules-*.tar.zst" -ErrorAction SilentlyContinue
    if ($rulesArchive) {
        & node (Join-Path $root "scripts/rules/verify-rules.mjs") --required
    }
    else {
        & node (Join-Path $root "scripts/rules/fetch-rules.mjs")
    }
    if ($LASTEXITCODE -ne 0) { throw "规则数据准备失败" }

    # 运行时（sing-box.exe + wintun.dll）随安装包分发，服务 --install 会把它
    # 投放到 %ProgramFiles%\Veyl\runtime；干净环境先抓取，抓不到必须失败，
    # 不允许只靠 .gitkeep 出残缺包。
    $runtimeFiles = @("sing-box.exe", "wintun.dll") | ForEach-Object {
        Join-Path $root "src-tauri/resources/runtime/$_"
    }
    $missingRuntime = @($runtimeFiles | Where-Object { -not (Test-Path $_) })
    if ($missingRuntime.Count -gt 0) {
        Write-Host "  运行时缺失，执行 scripts/runtime/fetch-runtime.mjs --platform=windows"
        & node (Join-Path $root "scripts/runtime/fetch-runtime.mjs") --platform=windows
        if ($LASTEXITCODE -ne 0) { Fail "运行时准备失败（fetch-runtime.mjs --platform=windows）" }
    }
    foreach ($file in $runtimeFiles) {
        if (-not (Test-Path $file)) {
            Fail "运行时文件缺失：$file；发布包必须带 sing-box.exe 与 wintun.dll"
        }
    }

    $iconSource = Join-Path $root "veyl.png"
    $iconIco = Join-Path $root "src-tauri/icons/icon.ico"
    if (-not (Test-Path $iconIco)) {
        Write-Warning "找不到 src-tauri/icons/icon.ico，先跑 npm run icons"
    }
    elseif ((Test-Path $iconSource) -and ((Get-Item $iconSource).LastWriteTime -gt (Get-Item $iconIco).LastWriteTime)) {
        Write-Warning "icon.ico 比 veyl.png 旧，建议先跑 npm run icons（本次仍用现有图标打包）"
    }
    else {
        Write-Host "  图标不早于源图"
    }

    # 凭据检查必须在构建之前：不允许「先构建，最后发现签不了」。
    if ($Sign) {
        $hasCloud = [bool]$env:VEYL_WIN_SIGN_CMD
        $hasThumbprint = [bool]$env:VEYL_WIN_CERT_THUMBPRINT
        Write-Host ("  VEYL_WIN_SIGN_CMD        {0}" -f $(if ($hasCloud) { "已设置" } else { "未设置" }))
        Write-Host ("  VEYL_WIN_CERT_THUMBPRINT {0}" -f $(if ($hasThumbprint) { "已设置" } else { "未设置" }))
        if (-not $hasCloud -and -not $hasThumbprint) {
            Fail "指定了 -Sign 但未配置签名凭据；请设置 VEYL_WIN_SIGN_CMD 或 VEYL_WIN_CERT_THUMBPRINT，或去掉 -Sign 只出一份未签名安装包"
        }
        Write-Host "-Sign：先签 exe，再打 NSIS，最后签安装包"
    }
    else {
        Write-Host "未指定 -Sign：产出未签名安装包（仅限内测）"
    }

    $signTool = Join-Path $PSScriptRoot "lib/sign-windows.ps1"
    $pwshExe = if (Get-Command pwsh -ErrorAction SilentlyContinue) { "pwsh" } else { "powershell" }

    Push-Location $root
    try {
        Write-Host "`n[1/5] 构建前端"
        & npm run build
        if ($LASTEXITCODE -ne 0) { throw "npm run build 失败" }

        # 安装包必须带特权服务；没暂存 sidecar 时 tauri build 会直接失败，
        # 这里提前构建，并把失败原因说清楚。
        Write-Host "`n[1.5/5] 构建并暂存 veyl-service sidecar"
        & $pwshExe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "..\windows\stage-service-sidecar.ps1")
        if ($LASTEXITCODE -ne 0) { throw "veyl-service sidecar 暂存失败" }

        if ($Sign) {
            Write-Host "`n[2/5] 构建可执行文件（不打包）"
            & npm run tauri -- build --no-bundle
            if ($LASTEXITCODE -ne 0) { throw "tauri build --no-bundle 失败" }

            $exePath = Join-Path $root "src-tauri/target/release/$packageName.exe"
            if (-not (Test-Path $exePath)) { throw "找不到可执行文件：$exePath" }

            Write-Host "`n[3/5] 签名可执行文件"
            & $pwshExe -NoProfile -ExecutionPolicy Bypass -File $signTool -Path $exePath
            if ($LASTEXITCODE -ne 0) { throw "签名 exe 失败，终止构建" }

            Write-Host "`n[4/5] 打包 NSIS 安装包"
            & npm run tauri -- bundle --bundles nsis
            if ($LASTEXITCODE -ne 0) { throw "tauri bundle 失败" }
        }
        else {
            Write-Host "`n[2/5] 构建并打包 NSIS 安装包"
            & npm run tauri -- build --bundles nsis
            if ($LASTEXITCODE -ne 0) { throw "tauri build 失败" }
            Write-Host "`n[3/5] 跳过签名"
            Write-Host "`n[4/5] 已完成打包"
        }
    }
    finally {
        Pop-Location
    }

    Write-Host "`n[5/5] 收集产物"
    # W5-05：先确认安装器没有把 cargo 产物当成第二份 veyl-service.exe。
    Assert-ServiceSidecarOnly (Join-Path $root "src-tauri/target/release/nsis/x64/installer.nsi")
    $nsisDir = Join-Path $root "src-tauri/target/release/bundle/nsis"
    if (-not (Test-Path $nsisDir)) { Fail "找不到 NSIS 目录：$nsisDir" }

    $setup = Get-ChildItem -Path $nsisDir -Filter "*-setup.exe" |
        Sort-Object LastWriteTime |
        Select-Object -Last 1
    if (-not $setup) { Fail "NSIS 目录里没有 *-setup.exe：$nsisDir" }

    $target = Join-Path $packagesDir ("{0}-{1}-x64-setup.exe" -f $productName, $version)
    Copy-Item -Path $setup.FullName -Destination $target -Force
    Write-Host "  $target"

    if ($Sign) {
        Write-Host "`n签名安装包"
        & $pwshExe -NoProfile -ExecutionPolicy Bypass -File $signTool -Path $target
        if ($LASTEXITCODE -ne 0) {
            Remove-Item -Path $target -Force -ErrorAction SilentlyContinue
            throw "签名安装包失败，已删除未签名产物"
        }
    }

    $hash = Get-FileHash -Path $target -Algorithm SHA256
    $size = (Get-Item $target).Length
    Write-Host "`n完成"
    Write-Host "  产物：$target"
    Write-Host ("  大小：{0:N1} MB" -f ($size / 1MB))
    Write-Host "  摘要：$($hash.Hash.ToLower())"
    if (-not $Sign) {
        Write-Host "  提示：这是未签名包，对外分发前请用 -Sign 重新构建"
    }
    Write-Host "  提示：装到干净机器上确认快捷方式与开始菜单用的是新图标"

    Start-Sleep -Milliseconds 100
    Stop-Transcript | Out-Null
    exit 0
}
catch {
    Write-Host "错误：$_" -ForegroundColor Red
    try { Stop-Transcript | Out-Null } catch { }
    exit 1
}
