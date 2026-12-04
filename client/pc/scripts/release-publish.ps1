# 用法：
#   pwsh client\pc\scripts\release-publish.ps1
#       构建（release 未签名）→ 打包资产 → 创建**草稿** GitHub Release。
#       到 GitHub 点 Publish 后，再跑 -SiteOnly 改写官网页面。
#   pwsh client\pc\scripts\release-publish.ps1 -Publish
#       同上，但 release 直接公开，并立即改写官网页面（完整一键）。
#   pwsh client\pc\scripts\release-publish.ps1 -SiteOnly
#       已发布后只改写官网页面（会先确认 release 已不是草稿）。
#   -SkipBuild   跳过构建，用现有产物打包上传。
#   -AllowDirty  跳过工作区检查。
#   -Help        打印本说明。
#
# 版本号不用传：从 client\pc\package.json 读取，并校验
# client\pc\src-tauri\tauri.conf.json 与 Cargo.toml 与之完全一致；不一致直接失败。
#
# 产物（仓库根 build\packages\）：
#   veyl-cli_<v>_x64-setup.exe            安装程序
#   veyl-cli-<v>-x64-setup.zip            官网主下载（内含 exe）
#   veyl-cli-<v>-SHA256SUMS.txt           zip 与 exe 的 SHA-256
#   release-notes-veyl-cli-v<v>.md        Release 说明（未签名提示 / 安装步骤）
#
# 标签：veyl-cli-v<version>；资产名与官网直链一一对应，不要手工改。
# 安全默认：不带 -Publish 时发草稿，官网页面不会指向未公开的 release。

[CmdletBinding()]
param(
    [switch]$Publish,
    [switch]$SiteOnly,
    [switch]$SkipBuild,
    [switch]$AllowDirty,
    [switch]$Help
)

$ErrorActionPreference = "Stop"

try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch { }

function Fail([string]$message) {
    throw $message
}

if ($Help) {
    foreach ($line in Get-Content $PSCommandPath) {
        if ($line -notmatch '^#') { break }
        $line -replace '^# ?', ''
    }
    exit 0
}

if ($SiteOnly -and $Publish) { Fail "-SiteOnly 与 -Publish 不能同时使用" }

$root = Split-Path -Parent $PSScriptRoot
$repo = Split-Path -Parent (Split-Path -Parent $root)

# ── 版本号：三处一致，缺一不可 ──────────────────────────────────────────────
$pkg = Get-Content (Join-Path $root "package.json") -Raw | ConvertFrom-Json
$conf = Get-Content (Join-Path $root "src-tauri\tauri.conf.json") -Raw | ConvertFrom-Json
$cargoVersion = $null
$section = $null
foreach ($line in Get-Content (Join-Path $root "src-tauri\Cargo.toml")) {
    $trimmed = $line.Trim()
    if ($trimmed -match '^\[.+\]$') { $section = $trimmed; continue }
    if ($section -eq '[package]' -and $trimmed -match '^version\s*=\s*"([^"]+)"') {
        $cargoVersion = $Matches[1]
        break
    }
}
$version = $pkg.version
if (-not $version) { Fail "读取 package.json 版本失败" }
if ($version -ne $conf.version) { Fail "版本号不一致：package.json $version，tauri.conf.json $($conf.version)" }
if ($version -ne $cargoVersion) { Fail "版本号不一致：package.json $version，Cargo.toml $cargoVersion" }
$tag = "veyl-cli-v$version"

$packages = Join-Path $repo "build\packages"
$exeName = "veyl-cli_${version}_x64-setup.exe"
$zipName = "veyl-cli-${version}-x64-setup.zip"
$sumsName = "veyl-cli-${version}-SHA256SUMS.txt"
$notesName = "release-notes-veyl-cli-v$version.md"

function Update-Site {
    if (-not (Get-Command node -ErrorAction SilentlyContinue)) { Fail "缺少 node，无法改写官网页面" }
    & node (Join-Path $repo "scripts\release\update-site-veyl-cli.mjs") $version
    if ($LASTEXITCODE -ne 0) { Fail "页面改写失败（退出码 $LASTEXITCODE）" }
}

Write-Host "== veyl-cli $version 发布 =="
Write-Host "仓库：$repo"
Write-Host "标签：$tag"

# ── -SiteOnly：发布之后只补页面改写 ─────────────────────────────────────────
if ($SiteOnly) {
    if (-not (Get-Command gh -ErrorAction SilentlyContinue)) { Fail "缺少 gh CLI：https://cli.github.com" }
    $draft = (& gh release view $tag --json isDraft --jq ".isDraft" 2>$null)
    if ($LASTEXITCODE -ne 0) { Fail "release $tag 不存在：先跑本脚本（不带 -SiteOnly）创建" }
    if ("$draft".Trim() -eq "true") {
        Fail "release $tag 还是草稿：先到 GitHub 页面点 Publish，再跑 -SiteOnly"
    }
    Write-Host "release 已公开，改写官网页面"
    Update-Site
    exit 0
}

# ── 工作区检查：构建前必须干净（产物与页面改动会再弄脏，属预期）─────────────
if (-not $AllowDirty) {
    if (-not (Get-Command git -ErrorAction SilentlyContinue)) { Fail "缺少 git" }
    $status = & git -C $repo status --porcelain
    if ($status) {
        $status | ForEach-Object { Write-Host $_ }
        Fail "工作区不干净；提交后再发布，或用 -AllowDirty 显式跳过"
    }
}

# ── 构建（release 未签名；签名策略见 release-windows.ps1 头部说明）──────────
if ($SkipBuild) {
    Write-Host "`n[1/4] -SkipBuild：跳过构建"
} else {
    Write-Host "`n[1/4] 构建 release 未签名安装包"
    $psExe = (Get-Process -Id $PID).Path
    & $psExe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "scripts\release-windows.ps1") -AllowUnsigned
    if ($LASTEXITCODE -ne 0) { Fail "构建失败（退出码 $LASTEXITCODE）" }
}

# ── 打包资产 ────────────────────────────────────────────────────────────────
Write-Host "`n[2/4] 打包资产到 build\packages"
$releaseDir = Join-Path $root "src-tauri\target\x86_64-pc-windows-msvc\release\bundle\nsis"
$setup = Join-Path $releaseDir "veyl-cli_${version}_x64-setup.exe"
if (-not (Test-Path $setup)) {
    Fail "找不到安装包：$setup（版本号与构建产物不一致时会出现；先构建或检查版本号）"
}
New-Item -ItemType Directory -Force -Path $packages | Out-Null
Copy-Item -LiteralPath $setup -Destination (Join-Path $packages $exeName) -Force
Compress-Archive -Path (Join-Path $packages $exeName) -DestinationPath (Join-Path $packages $zipName) -Force
$shaExe = (Get-FileHash (Join-Path $packages $exeName) -Algorithm SHA256).Hash.ToLower()
$shaZip = (Get-FileHash (Join-Path $packages $zipName) -Algorithm SHA256).Hash.ToLower()
@("$shaExe *$exeName", "$shaZip *$zipName") |
    Set-Content -Path (Join-Path $packages $sumsName) -Encoding ascii
Write-Host "  $exeName"
Write-Host "  $zipName"
Write-Host "  $sumsName"

# ── Release 说明（未签名提示 / 安装步骤；版本与校验和按实际写入）────────────
$notesTemplate = @'
veyl-cli {0}（Windows 轻量客户端，未签名构建）。

## 下载

- 推荐：`veyl-cli-{0}-x64-setup.zip`（内含 `veyl-cli_{0}_x64-setup.exe`）
- 直接下载：`veyl-cli_{0}_x64-setup.exe`
- 校验：`veyl-cli-{0}-SHA256SUMS.txt`（zip 与 exe 的 SHA-256）

## 安装

1. 解压 zip（或直接运行 exe）。
2. 运行安装程序；按当前用户安装，装文件不弹 UAC。
3. 安装结束时会请求一次管理员权限，用于安装「接管全部流量（Tun）」所需的后台服务；选择「是」即可。取消授权不影响安装本身，只是 Tun 暂不可用，重跑安装器可补装。

## 功能

- 导入订阅链接或配置文件；Tun / Proxy 两种接管方式，智能 / 全局流量范围。
- 与主客户端共存：独立的服务名、管道与数据目录，互不影响。
- 崩溃兜底：Proxy 模式下进程异常退出会自动还原系统代理；Tun 模式下服务端检测到客户端退出会自动拆除隧道、还原路由。
- 连接中重启机器：服务随系统启动，下次连接自动重建虚拟网卡。

## 注意

- 本版本未做代码签名，Windows SmartScreen 可能提示「未知发布者」；请先核对 SHA-256，再选择「仍要运行」。
- 卸载通过 Windows「应用」进行，会请求一次管理员权限，并同时清理后台服务与 `%ProgramData%\veyl-cli` 数据目录。
- 无自动更新：新版本下载后覆盖安装即可。
- macOS 版本暂未发布。
'@
$notes = $notesTemplate -f $version
Set-Content -Path (Join-Path $packages $notesName) -Value $notes -Encoding utf8

# ── 上传 GitHub Release ─────────────────────────────────────────────────────
Write-Host "`n[3/4] 创建 GitHub Release（$(if ($Publish) { '直接公开' } else { '草稿' })）"
if (-not (Get-Command gh -ErrorAction SilentlyContinue)) { Fail "缺少 gh CLI：https://cli.github.com" }
$ghArgs = @(
    "release", "create", $tag,
    (Join-Path $packages $zipName),
    (Join-Path $packages $exeName),
    (Join-Path $packages $sumsName),
    "--title", "veyl-cli $version",
    "--notes-file", (Join-Path $packages $notesName)
)
if (-not $Publish) { $ghArgs += "--draft" }
& gh @ghArgs
if ($LASTEXITCODE -ne 0) {
    Fail "gh release create 失败（标签 $tag 可能已存在，或网络/权限问题）"
}

# ── 官网页面 ────────────────────────────────────────────────────────────────
if ($Publish) {
    Write-Host "`n[4/4] 改写官网页面"
    Update-Site
    Write-Host ""
    Write-Host "完成。发布后要做："
    Write-Host "  git add cloudflare/edge/public/index.html cloudflare/edge/public/en/index.html"
    Write-Host "  git commit -m `"feat(site): veyl-cli Windows $version 下载入口`""
    Write-Host "  git push origin main"
    Write-Host "  cd cloudflare/edge && npm run deploy"
} else {
    Write-Host "`n[4/4] 草稿已创建：官网页面暂不改写（链接要等 release 公开后才可下载）"
    Write-Host ""
    Write-Host "下一步："
    Write-Host "  1) 打开上面的 Release 页面检查并点 Publish；"
    Write-Host "  2) 发布后跑：pwsh client\pc\scripts\release-publish.ps1 -SiteOnly"
}
