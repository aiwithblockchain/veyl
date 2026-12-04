# 用法：
#   pwsh scripts/release/release-windows.ps1 -DryRun
#   pwsh scripts/release/release-windows.ps1 -Channel dev
#   pwsh scripts/release/release-windows.ps1 -Upload -Confirm 0.1.0
#
# 产物：
#   prod  bundle\nsis\Veyl_<version>_x64-setup.exe + .sig         发布与自动更新（NSIS）
#   dev   仅 NSIS 更新包（dev-channel 构建）
#
# Windows 发布物统一为 NSIS：卸载钩子只在 NSIS 生效，MSI 不再发布。
# 需要本机调试 MSI 时手工跑 `tauri build --bundles msi`，那份包不含服务清理。
#
# release 约定（与控制面 Worker 的 302 一致）：
#   prod  tag v<version>，草稿，由 PM 手动发布
#   dev   tag update-dev-<version>，已发布的 pre-release
#
# 前置：
#   build-msi.ps1（NSIS）能跑通；签名私钥在 TAURI_SIGNING_PRIVATE_KEY
#   （未设置时读 %USERPROFILE%\.tauri\veyl-updater.key，密码交互输入）
#   -Upload 还需要 gh 已登录且有 contents: write
#
# 发布顺序：先跑 macOS 的 release.sh 建 release，再用本脚本追加 Windows 资产。
#
# 硬规则：
#   - 脚本绝不执行 git push（不推分支、不推 tag）。远程写入只发生在 -Upload 分支，且由 gh 完成。
#   - 走 updater overlay 配置：--config src-tauri/tauri.updater.conf.json 才产出 .sig。
#   - 私钥与密码只在进程环境变量里，退出时清掉，不打印。
#   - 先传资产、再发清单：本脚本只传资产；清单由 assemble-update-manifest.mjs 生成。

[CmdletBinding()]
param(
    [switch]$DryRun,
    [switch]$Upload,
    [string]$Confirm,
    [switch]$AllowDirty,
    [ValidateSet("prod", "dev")]
    [string]$Channel = "prod"
)

$ErrorActionPreference = "Stop"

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

$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)

if ($Upload -and -not $Confirm) {
    Fail "-Upload 必须同时给 -Confirm <版本号>"
}
if ($Confirm -and -not $Upload) {
    Fail "-Confirm 只能和 -Upload 一起使用"
}

$pkg = Get-Content (Join-Path $root "package.json") -Raw | ConvertFrom-Json
$conf = Get-Content (Join-Path $root "src-tauri/tauri.conf.json") -Raw | ConvertFrom-Json

$cargoVersion = $null
$section = $null
foreach ($line in Get-Content (Join-Path $root "src-tauri/Cargo.toml")) {
    $trimmed = $line.Trim()
    if ($trimmed -match '^\[.+\]$') { $section = $trimmed; continue }
    if ($section -eq '[package]' -and $trimmed -match '^version\s*=\s*"([^"]+)"') {
        $cargoVersion = $Matches[1]
        break
    }
}

if ($pkg.version -ne $cargoVersion) { Fail "版本号不一致：package.json $($pkg.version)，Cargo.toml $cargoVersion" }
if ($pkg.version -ne $conf.version) { Fail "版本号不一致：package.json $($pkg.version)，tauri.conf.json $($conf.version)" }

$version = $pkg.version
$productName = $conf.productName
$tag = if ($Channel -eq "dev") { "update-dev-$version" } else { "v$version" }
$nsisDir = Join-Path $root "src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis"
$setupName = "Veyl_${version}_x64-setup.exe"

Write-Host "== $productName 发布（Windows，$Channel）=="
Write-Host "版本：$version"
Write-Host "标签：$tag"
Write-Host "安装包：$(Join-Path $nsisDir $setupName) + .sig"
Write-Host ""

if (-not $AllowDirty) {
    $status = & git -C $root status --porcelain
    if ($status) {
        $status | ForEach-Object { Write-Host $_ }
        Fail "工作区不干净；提交后再发布，或用 -AllowDirty 显式跳过"
    }
}
else {
    Write-Host "注意：-AllowDirty，跳过工作区检查"
}

& git -C $root rev-parse -q --verify "refs/tags/$tag" 2>$null | Out-Null
$localTagExists = ($LASTEXITCODE -eq 0)

$nsisBuildArgs = @(
    "run", "tauri", "--", "build",
    "--target", "x86_64-pc-windows-msvc",
    "--bundles", "nsis",
    "--config", "src-tauri/tauri.updater.conf.json"
)
if ($Channel -eq "dev") { $nsisBuildArgs += @("--features", "dev-channel") }

# NSIS 带 --target，输出在 src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis。
$nsisBuildCmd = "npm $($nsisBuildArgs -join ' ')"

$releaseExists = $false
if (Get-Command gh -ErrorAction SilentlyContinue) {
    # gh 对「release 不存在」会往 stderr 写 release not found；PS 5.1 在
    # Stop 偏好下把重定向过的原生命令 stderr 转成终止错误，必须就地兜住。
    try { & gh release view $tag 2>$null | Out-Null } catch {}
    $releaseExists = ($LASTEXITCODE -eq 0)
}

$setupPath = Join-Path $nsisDir $setupName
$nsisSigPath = "$setupPath.sig"
$uploadAssets = @($setupPath, $nsisSigPath)

$ghArgs = @("release", "create", $tag) + $uploadAssets
if ($Channel -eq "prod") {
    $ghArgs += @("--draft", "--title", "$productName $version", "--generate-notes")
}
else {
    $ghArgs += @("--prerelease", "--latest=false", "--title", "$productName $version (dev)", "--generate-notes")
}
$ghCmd = "gh $($ghArgs -join ' ')"

if ($DryRun) {
    Write-Host "将要执行："
    Write-Host "  从 TAURI_SIGNING_PRIVATE_KEY（或 %USERPROFILE%\.tauri\veyl-updater.key）加载签名私钥"
    Write-Host "  准备规则数据（verify-rules.mjs --required 或 fetch-rules.mjs）"
    Write-Host "  准备运行时（fetch-runtime.mjs --platform=windows，缺失时）"
    Write-Host "  pwsh scripts/windows/stage-service-sidecar.ps1"
    Write-Host "  $nsisBuildCmd"
    if ($Upload) { Write-Host "  $ghCmd" }
    Write-Host ""
    Write-Host "-DryRun：未构建、未上传、未改动任何文件"
    exit 0
}

$keySetHere = $false
$passwordSetHere = $false
try {
    # ── 签名环境 ────────────────────────────────────────────────────────────
    # 私钥文件可能由编辑器保存成带 BOM 的 UTF-8；BOM 会让 minisign 解析失败，
    # 而且报错只指向签名工具。读入时统一去掉 U+FEFF 与首尾空白。
    if (-not $env:TAURI_SIGNING_PRIVATE_KEY) {
        $keyPath = Join-Path $env:USERPROFILE ".tauri/veyl-updater.key"
        if (-not (Test-Path $keyPath)) {
            Fail "缺少签名私钥：设置 TAURI_SIGNING_PRIVATE_KEY，或把私钥放到 $keyPath"
        }
        $rawKey = Get-Content $keyPath -Raw
        $env:TAURI_SIGNING_PRIVATE_KEY = $rawKey.Replace([string][char]0xFEFF, "").Trim()
        $keySetHere = $true
    }
    else {
        $env:TAURI_SIGNING_PRIVATE_KEY = $env:TAURI_SIGNING_PRIVATE_KEY.Replace([string][char]0xFEFF, "").Trim()
    }
    if (-not $env:TAURI_SIGNING_PRIVATE_KEY) { Fail "签名私钥为空" }

    if (-not $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD) {
        # 非交互环境（CI / 自动化）里 Read-Host 会挂起：不提示，直接按无密码私钥试签，
        # 需要密码时由下面的签名测试报错并提示设置环境变量。
        if ([Console]::IsInputRedirected -or -not [Environment]::UserInteractive) {
            Write-Host "非交互环境且未提供密码：先按无密码私钥尝试签名"
        }
        else {
            $secure = Read-Host "请输入签名私钥密码" -AsSecureString
            $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = [System.Runtime.InteropServices.Marshal]::PtrToStringAuto(
                [System.Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure))
            $passwordSetHere = $true
        }
    }
    $passwordState = if ($env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD) { "密码已读取" } else { "无密码" }
    Write-Host "签名私钥：已就位（$($env:TAURI_SIGNING_PRIVATE_KEY.Length) 字节，$passwordState）"

    # 用签名一个临时文件验证密码，避免构建到最后才发现签不了。
    Write-Host "[0/3] 验证签名密码"
    Push-Location $root
    try {
        $testFile = Join-Path $env:TEMP "veyl-sign-test.txt"
        "verify" | Out-File -FilePath $testFile -Encoding utf8
        & npm run tauri -- signer sign $testFile | Out-Null
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path "$testFile.sig")) {
            Fail "签名测试失败：私钥密码不正确或签名工具不可用。需要密码时请设置 TAURI_SIGNING_PRIVATE_KEY_PASSWORD"
        }
        Remove-Item $testFile, "$testFile.sig" -ErrorAction SilentlyContinue
    }
    finally {
        Pop-Location
    }
    Write-Host "  签名密码验证通过"

    # ── 规则数据 ────────────────────────────────────────────────────────────
    Write-Host "[1/3] 准备规则数据与运行时"
    $rulesArchive = Get-ChildItem (Join-Path $root "src-tauri/resources/rules") -Filter "veyl-rules-*.tar.zst" -ErrorAction SilentlyContinue
    Push-Location $root
    try {
        if ($rulesArchive) {
            & node scripts/rules/verify-rules.mjs --required
        }
        else {
            & node scripts/rules/fetch-rules.mjs
        }
        if ($LASTEXITCODE -ne 0) { Fail "规则数据准备失败" }
    }
    finally {
        Pop-Location
    }

    # ── 运行时（sing-box.exe + wintun.dll）──────────────────────────────────
    # resources/runtime/* 已 gitignore：干净机器/CI 上必须现场抓取；发布必须
    # fail-closed，不能只靠 .gitkeep 出一份没有运行时的安装包。
    $runtimeFiles = @("sing-box.exe", "wintun.dll") | ForEach-Object {
        Join-Path $root "src-tauri/resources/runtime/$_"
    }
    $missingRuntime = @($runtimeFiles | Where-Object { -not (Test-Path $_) })
    if ($missingRuntime.Count -gt 0) {
        Write-Host "  运行时缺失，执行 scripts/runtime/fetch-runtime.mjs --platform=windows"
        Push-Location $root
        try {
            & node scripts/runtime/fetch-runtime.mjs --platform=windows
            if ($LASTEXITCODE -ne 0) { Fail "运行时准备失败（fetch-runtime.mjs --platform=windows）" }
        }
        finally {
            Pop-Location
        }
    }
    foreach ($file in $runtimeFiles) {
        if (-not (Test-Path $file)) {
            Fail "运行时文件缺失：$file；发布包必须带 sing-box.exe 与 wintun.dll"
        }
    }

    # ── NSIS 安装包 ─────────────────────────────────────────────────────────
    Write-Host "[2/3] 暂存 sidecar 并构建 NSIS 安装包（发布与自动更新统一用它）"
    # binaries/ 已 gitignore：干净机器/CI 上必须先暂存，否则 externalBin 缺失直接构建失败。
    $pwshExe = if (Get-Command pwsh -ErrorAction SilentlyContinue) { "pwsh" } else { "powershell" }
    & $pwshExe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "scripts/windows/stage-service-sidecar.ps1")
    if ($LASTEXITCODE -ne 0) {
        Fail "veyl-service sidecar 暂存失败；安装包必须带 veyl-service.exe。检查 Rust MSVC 工具链后重跑 scripts/windows/stage-service-sidecar.ps1"
    }
    Push-Location $root
    try {
        & npm @nsisBuildArgs
        if ($LASTEXITCODE -ne 0) { Fail "NSIS 构建失败" }
    }
    finally {
        Pop-Location
    }

    # W5-05 回归断言：带 --target 时 nsi 在 target/<triple>/release/nsis/x64/。
    Assert-ServiceSidecarOnly (Join-Path $root "src-tauri/target/x86_64-pc-windows-msvc/release/nsis/x64/installer.nsi")

    $setup = Get-ChildItem $nsisDir -Filter "*-setup.exe" -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime | Select-Object -Last 1
    if (-not $setup) { Fail "NSIS 目录里没有 *-setup.exe：$nsisDir" }
    if ($setup.Name -ne $setupName) {
        Fail "NSIS 产物名与约定不一致：$($setup.Name)，应为 $setupName（清单按这个名字拼下载地址）"
    }
    $nsisSig = "$($setup.FullName).sig"
    if (-not (Test-Path $nsisSig)) { Fail "缺少 NSIS 签名：$nsisSig（检查 --config 是否传给了 tauri build）" }
    $sigHead = (Get-Content $nsisSig -Raw).Trim().Substring(0, 4)
    if ($sigHead -ne "dW50") { Fail "NSIS 签名格式异常（应为 minisign base64）；内容不打印" }
    Write-Host "  $($setup.FullName)"
    Write-Host "  $nsisSig"

    if (-not $Upload) {
        Write-Host ""
        Write-Host "产物已就绪。要上传 release，手动执行："
        Write-Host "  $ghCmd"
        Write-Host ""
        Write-Host "（脚本不会执行 git push；tag 由 gh 在远端创建）"
        exit 0
    }

    if ($Confirm -ne $version) { Fail "确认版本号不匹配（输入 $Confirm，当前 $version），已取消" }

    if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
        Fail "缺少 gh CLI：https://cli.github.com"
    }

    if ($localTagExists) {
        Write-Warning "本地已存在 tag $tag；gh 会按远端状态处理"
    }

    Write-Host ""
    Write-Host "[3/3] 上传 release"
    Write-Host "  $ghCmd"

    Push-Location $root
    try {
        if ($releaseExists) {
            # 另一个平台通常已经建好了 release（prod 是草稿，dev 是已发布的 pre-release），
            # 这里只把本平台的资产追加上去；同名资产视为版本已用过。
            $existing = & gh release view $tag --json assets --jq '.assets[].name'
            foreach ($file in $uploadAssets) {
                $name = Split-Path -Leaf $file
                if ($existing -contains $name) { Fail "release $tag 里已经有同名产物：$name，版本号已用过" }
            }
            & gh release upload $tag @uploadAssets --clobber
        }
        else {
            & gh @ghArgs
        }
        if ($LASTEXITCODE -ne 0) { Fail "上传失败" }
    }
    finally {
        Pop-Location
    }

    Write-Host ""
    Write-Host "release 已就绪：$tag"
    if ($Channel -eq "prod") {
        Write-Host "下一步："
        Write-Host "  1) 到 GitHub Releases 页面检查附件并 Publish（草稿资产匿名不可下载，"
        Write-Host "     清单必须等发布之后再组装，否则客户端会拿到 404）"
        Write-Host "  2) node scripts/release/assemble-update-manifest.mjs --env prod"
    }
    else {
        Write-Host "dev 包已作为 pre-release 发布。下一步组装 dev 清单："
        Write-Host "  node scripts/release/assemble-update-manifest.mjs --env dev"
    }
}
catch {
    Write-Host "错误：$_" -ForegroundColor Red
    exit 1
}
finally {
    if ($keySetHere) { Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY -ErrorAction SilentlyContinue }
    if ($passwordSetHere) { Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD -ErrorAction SilentlyContinue }
}
