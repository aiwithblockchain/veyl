# 用法：
#   pwsh client\pc\scripts\release-publish.ps1
#       构建（release 未签名）→ 打包资产 → 创建**草稿** GitHub Release。
#       到 GitHub 点 Publish 后，再跑 -SiteOnly 生成更新清单并改写官网页面。
#   pwsh client\pc\scripts\release-publish.ps1 -Publish
#       同上，但 release 直接公开，并立即生成更新清单、改写官网页面（完整一键）。
#       同一个 tag 已被 macOS 侧先建过（release-dmg.sh 上传了 DMG 与两个
#       .app.tar.gz）时不用换命令：资产改为追加到已有 release（--clobber，
#       资产名各平台不重叠），Windows 说明接在已有说明后面。该 release 已公开
#       时不带 -Publish 会被拒绝——追加资产会让它立刻对外可见。
#       产物已经打好时用 -SkipBuild -Publish。
#   pwsh client\pc\scripts\release-publish.ps1 -SiteOnly
#       已发布后只生成更新清单并改写官网页面（会先确认 release 已不是草稿）。
#       历史版本（构建早于 updater 签名的 release，没有 .sig 资产）生成清单会失败、
#       页面也不会改写；只想给历史版本重写页面时直接跑：
#       node scripts\release\update-site-veyl-cli.mjs <version>
#   pwsh client\pc\scripts\release-publish.ps1 -ManifestOnly
#       已发布后只生成更新清单（需要 build\packages 现有产物与已公开的 release；
#       不构建、不上传、不改页面）。macOS 资产由 Mac 侧
#       client\pc\scripts\release-dmg.sh 构建并 gh release upload veyl-cli-v<v>
#       上传到同一 tag 后，在发布机重跑本命令把 darwin-aarch64 / darwin-x86_64
#       条目折入清单；清单只由本脚本 fail-closed 生成，mac 侧不写清单。
#   -SkipBuild   跳过构建，用现有产物打包上传。
#   -AllowDirty  跳过工作区检查。
#   -Help        打印本说明。
#
# 版本号不用传：从 client\pc\package.json 读取，并校验
# client\pc\src-tauri\tauri.conf.json 与 Cargo.toml 与之完全一致；不一致直接失败。
#
# 产物（仓库根 build\packages\）：
#   veyl-cli_<v>_x64-setup.exe            安装程序
#   veyl-cli_<v>_x64-setup.exe.sig        Tauri updater 签名（minisign，与 exe 同批上传）
#   veyl-cli-<v>-x64-setup.zip            官网主下载（内含 exe）
#   veyl-cli-<v>-SHA256SUMS.txt           zip 与 exe 的 SHA-256
#   release-notes-veyl-cli-v<v>.md        Release 说明（未签名提示 / 安装步骤）
#
# 更新清单：cloudflare\edge\public\updates\veyl-cli\latest.json（Cloudflare Pages 静态文件，
# 对外地址 https://veyl.dessage.org/updates/veyl-cli/latest.json）。只在 release 已公开后
# 生成——草稿资产匿名不可下载，清单指向草稿会让客户端拿到 404。signature 取自 release 上
# 真实上传的 .sig，并与 veyl-cli 自己的 src-tauri\tauri.conf.json 的 updater 公钥核对 key id。
# macOS 的 .app.tar.gz 存在时一并写入 darwin-aarch64 / darwin-x86_64（签名同样取自 release
# 上的 .sig）；存在但 .sig 缺失或 key id 不符直接失败，两个 tar.gz 都不存在时只写 windows 条目。
#
# 标签：veyl-cli-v<version>；资产名与官网直链一一对应，不要手工改。
# 安全默认：不带 -Publish 时发草稿，官网页面与更新清单都不会指向未公开的 release。

[CmdletBinding()]
param(
    [switch]$Publish,
    [switch]$SiteOnly,
    [switch]$ManifestOnly,
    [switch]$SkipBuild,
    [switch]$AllowDirty,
    [switch]$Help
)

$ErrorActionPreference = "Stop"

# 默认 4 个 cargo 并行任务（约等于性能核数），显式设置时保留。
if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = "4" }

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
if ($ManifestOnly -and ($Publish -or $SiteOnly -or $SkipBuild)) {
    Fail "-ManifestOnly 只能单独使用（它不构建、不上传、不改页面）"
}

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
# 更新包统一走控制面 API 主机的 /dl 下载端点（Worker 取回 GitHub 资产），客户端无需访问 github.com。
# 换域时同步改 tauri.conf.json 的 updater endpoint 与本行。
$downloadsBase = "https://veyl-api.dessage.org/dl/veyl"

$packages = Join-Path $repo "build\packages"
$exeName = "veyl-cli_${version}_x64-setup.exe"
$sigName = "veyl-cli_${version}_x64-setup.exe.sig"
$zipName = "veyl-cli-${version}-x64-setup.zip"
$sumsName = "veyl-cli-${version}-SHA256SUMS.txt"
$notesName = "release-notes-veyl-cli-v$version.md"
$manifestPath = Join-Path $repo "cloudflare\edge\public\updates\veyl-cli\latest.json"

function Update-Site {
    if (-not (Get-Command node -ErrorAction SilentlyContinue)) { Fail "缺少 node，无法改写官网页面" }
    & node (Join-Path $repo "scripts\release\update-site-veyl-cli.mjs") $version
    if ($LASTEXITCODE -ne 0) { Fail "页面改写失败（退出码 $LASTEXITCODE）" }
}

# minisign 的 key id 是数据块第 2..10 字节（前两字节是算法标识 Ed/ED）；blob 里是小端
# 字节序，注释/文档按大端展示。.sig 与公钥都是「base64 包一层文本、文本里再一行数据块」。
# 与 scripts\release\assemble-update-manifest.mjs 的 minisignKeyId 保持一致。
function Get-MinisignKeyIdHex([string]$encoded, [string]$label) {
    $text = $null
    try { $text = [System.Text.Encoding]::UTF8.GetString([System.Convert]::FromBase64String($encoded.Trim())) }
    catch { Fail "$label 不是合法的 base64" }
    foreach ($line in ($text -split "\r?\n")) {
        $line = $line.Trim()
        if ($line -eq "" -or $line -notmatch '^[A-Za-z0-9+/=]+$') { continue }  # 跳过注释行
        $blob = $null
        try { $blob = [System.Convert]::FromBase64String($line) } catch { continue }
        if ($blob.Length -lt 10) { continue }
        # 算法字节：'Ed'（legacy）或 'ED'（prehashed）
        if (-not ($blob[0] -eq 0x45 -and ($blob[1] -eq 0x64 -or $blob[1] -eq 0x44))) { continue }
        $id = [byte[]]($blob[2..9])
        [array]::Reverse($id)
        return ([System.BitConverter]::ToString($id) -replace "-", "")
    }
    Fail "$label 里找不到 minisign 数据块（算法字节既不是 Ed 也不是 ED）"
}

# PS 5.1 向原生命令传参时内嵌双引号会被吞，--jq 表达式因此不可靠；直接取 JSON 再过滤。
# 资产清单一次取回，Windows / macOS 各平台的签名与存在性检查共用。
function Get-ReleaseAssetList {
    $assetsJson = (& gh release view $tag --json assets 2>$null)
    if ($LASTEXITCODE -ne 0) { Fail "读取 release $tag 资产列表失败" }
    return @(($assetsJson | Out-String | ConvertFrom-Json).assets)
}

# 清单的签名必须取自 GitHub release 上真实上传的资产，并按 veyl-cli 自己的
# client\pc\src-tauri\tauri.conf.json 的 updater 公钥校验 minisign key id：
# 本地文件对 ≠ 上传的字节对。资产名参数化：Windows 是 exe 的 .sig，macOS 是
# 两个架构 tar.gz 的 .sig。
function Get-ReleaseSignature([string]$assetSigName, $assetList) {
    $asset = $assetList | Where-Object { $_.name -ceq $assetSigName } | Select-Object -First 1
    if (-not $asset) {
        Fail "release $tag 里没有资产：$assetSigName（.sig 必须随安装包一起上传；历史版本没有 .sig，只想重写页面请直接跑 node scripts\release\update-site-veyl-cli.mjs <version>）"
    }
    # gh 的 assets[].id 是 GraphQL node id（RA_...），REST 资产端点要数字 id；改用 apiUrl。
    if (-not $asset.apiUrl) { Fail "release $tag 的资产缺少 apiUrl：$assetSigName" }
    $raw = (& gh api $asset.apiUrl -H "Accept: application/octet-stream")
    if ($LASTEXITCODE -ne 0) { Fail "下载 release 资产失败：$assetSigName（$($asset.apiUrl)）" }
    $signature = ((($raw | Out-String).Replace([string][char]0xFEFF, "").Trim()) -replace "\s", "")
    if (-not $signature.StartsWith("dW50")) {
        Fail "release 上的 updater 签名格式异常（应为 minisign base64，dW50 开头）：$assetSigName；内容不打印"
    }

    $tauriConfPath = Join-Path $root "src-tauri\tauri.conf.json"
    $pubkey = (Get-Content $tauriConfPath -Raw -Encoding utf8 | ConvertFrom-Json).plugins.updater.pubkey
    if (-not $pubkey) { Fail "client\pc\src-tauri\tauri.conf.json 缺少 plugins.updater.pubkey" }
    $expectedId = Get-MinisignKeyIdHex $pubkey "client\pc\src-tauri\tauri.conf.json 的 updater 公钥（veyl-cli）"
    $actualId = Get-MinisignKeyIdHex $signature "release 资产 $assetSigName"
    if ($actualId -cne $expectedId) {
        Fail "updater 签名与 veyl-cli 配置的公钥不匹配：$assetSigName 的 key id 是 $actualId，client\pc\src-tauri\tauri.conf.json 里是 $expectedId（可能上传了别的私钥签的包）"
    }
    return $signature
}

# 清单只能在 release 已公开后生成：草稿资产匿名不可下载，清单指向草稿会让客户端 404。
function Assert-ReleasePublished {
    if (-not (Get-Command gh -ErrorAction SilentlyContinue)) { Fail "缺少 gh CLI：https://cli.github.com" }
    # gh 对不存在的 release 会往 stderr 写错误；PS 5.1 在 Stop 偏好下会把它变成终止
    # 错误，必须就地兜住（同根脚本 scripts\release\release-windows.ps1），否则走不到
    # $LASTEXITCODE 分支、丢失友好错误。
    $state = $null
    try { $state = (& gh release view $tag --json isDraft --jq ".isDraft" 2>$null) } catch { }
    if ($LASTEXITCODE -ne 0) { Fail "release $tag 不存在：先跑本脚本（不带 -SiteOnly）创建" }
    # 只认明确的 false；草稿、空输出、未知输出一律拒绝（fail-open 面收敛为零）。
    if ("$state".Trim() -cne "false") {
        Fail "release $tag 不是已公开状态（isDraft=$("$state".Trim())）：先到 GitHub 页面点 Publish，再生成更新清单"
    }
}

# 生成 Tauri updater 清单（cloudflare\edge\public\updates\veyl-cli\latest.json，部署后
# 对应 https://veyl.dessage.org/updates/veyl-cli/latest.json）。
# fail-closed：本地 zip / exe / sig / release notes 任一缺失、release 上取不到 .sig、
# 或 key id 与配置公钥不匹配，都直接失败且不写清单。macOS 的 tar.gz 存在但对应 .sig
# 缺失/格式坏/key id 不符同样失败。草稿资产匿名不可下载，所以只在已公开的流程里调用
# （调用前先 Assert-ReleasePublished）。
function Write-UpdateManifest {
    $exePath = Join-Path $packages $exeName
    $zipPath = Join-Path $packages $zipName
    $sigPath = Join-Path $packages $sigName
    $notesPath = Join-Path $packages $notesName
    foreach ($path in @($exePath, $zipPath, $sigPath, $notesPath)) {
        if (-not (Test-Path $path)) { Fail "缺少更新清单所需文件：$path" }
    }

    # 签名以 release 上真实上传的 .sig 为准（本地副本只用于上传前检查），并核对 key id。
    $assetList = Get-ReleaseAssetList
    $signature = Get-ReleaseSignature $sigName $assetList
    $notes = (Get-Content $notesPath -Raw -Encoding utf8).Replace([string][char]0xFEFF, "")
    $url = "$downloadsBase/$tag/$exeName"

    $platforms = [ordered]@{}
    $platforms."windows-x86_64" = [ordered]@{
        signature = $signature
        url       = $url
    }

    # macOS 自动更新包由 Mac 侧 release-dmg.sh 构建并 gh release upload 上传：
    # 两个 tar.gz 都不存在（mac 尚未发布）时合法地只写 windows 条目；存在即
    # fail-closed——对应 .sig 缺失、格式非 dW50、key id 不匹配都会让本脚本失败。
    $macTars = @(
        @{ Platform = "darwin-aarch64"; TarName = "veyl-cli_${version}_aarch64.app.tar.gz" },
        @{ Platform = "darwin-x86_64"; TarName = "veyl-cli_${version}_x64.app.tar.gz" }
    )
    foreach ($mac in $macTars) {
        $tarAsset = $assetList | Where-Object { $_.name -ceq $mac.TarName } | Select-Object -First 1
        if (-not $tarAsset) { continue }
        $macSignature = Get-ReleaseSignature "$($mac.TarName).sig" $assetList
        $platforms[$mac.Platform] = [ordered]@{
            signature = $macSignature
            url       = "$downloadsBase/$tag/$($mac.TarName)"
        }
    }

    $manifest = [ordered]@{
        version   = $version
        notes     = $notes
        pub_date  = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
        platforms = $platforms
    }

    # 幂等：同版本同内容（version/notes/各平台签名/URL）重复执行不重写文件，保留原
    # pub_date，避免重复发布在仓库里留下无意义的 git diff；平台集合也必须一致，
    # 旧清单里多出的平台视为变化（例如本次 mac 资产没发布）。
    if (Test-Path $manifestPath) {
        $existing = $null
        # 显式 UTF8：清单是无 BOM UTF-8，PS 5.1 的 Get-Content 默认按 ANSI 解码会成乱码。
        try { $existing = Get-Content $manifestPath -Raw -Encoding utf8 | ConvertFrom-Json } catch { }
        if ($existing -and $existing.version -ceq $version -and $existing.notes -ceq $notes) {
            $unchanged = $true
            foreach ($key in @($platforms.Keys)) {
                $newEntry = $platforms[$key]
                $oldEntry = $existing.platforms.$key
                if ($null -eq $oldEntry -or
                    $oldEntry.signature -cne $newEntry.signature -or
                    $oldEntry.url -cne $newEntry.url) {
                    $unchanged = $false
                    break
                }
            }
            if ($unchanged) {
                foreach ($oldKey in @($existing.platforms.PSObject.Properties.Name)) {
                    if (-not $platforms.Contains($oldKey)) { $unchanged = $false; break }
                }
            }
            if ($unchanged) {
                Write-Host "  更新清单无变化：$manifestPath"
                return
            }
        }
    }

    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $manifestPath) | Out-Null
    # 统一 LF（PS 5.1 的 ConvertTo-Json 输出 CRLF），与仓库现有 JSON 保持一致。
    $json = ($manifest | ConvertTo-Json -Depth 5) -replace "\r\n", "`n"
    # 无 BOM UTF-8：PS 5.1 的 Set-Content -Encoding utf8 会写 BOM，这里显式构造。
    [System.IO.File]::WriteAllText($manifestPath, $json + "`n", (New-Object System.Text.UTF8Encoding($false)))
    Write-Host "  更新清单：$manifestPath"
}

Write-Host "== veyl-cli $version 发布 =="
Write-Host "仓库：$repo"
Write-Host "标签：$tag"

# ── -ManifestOnly：不构建、不上传，只用现有产物生成更新清单 ─────────────────
if ($ManifestOnly) {
    Assert-ReleasePublished
    Write-UpdateManifest
    exit 0
}

# ── -SiteOnly：发布之后只补更新清单与页面改写 ───────────────────────────────
if ($SiteOnly) {
    Assert-ReleasePublished
    Write-Host "release 已公开，生成更新清单并改写官网页面"
    Write-UpdateManifest
    Update-Site
    Write-Host ""
    Write-Host "发布后要做："
    Write-Host "  git add cloudflare/edge/public/updates/veyl-cli/latest.json cloudflare/edge/public/index.html cloudflare/edge/public/en/index.html"
    Write-Host "  git commit -m `"feat(site): veyl-cli Windows $version 更新清单与下载入口`""
    Write-Host "  git push origin main"
    Write-Host "  cd cloudflare/edge && npm run deploy"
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
# fail-closed：没有 updater 签名、或签名格式不对，不上传任何资产（客户端会验签失败）。
$setupSig = "$setup.sig"
if (-not (Test-Path $setupSig)) {
    Fail "找不到 updater 签名：$setupSig（构建时需带 --config src-tauri/tauri.updater.conf.json）"
}
if ((Get-Item $setupSig).LastWriteTime -lt (Get-Item $setup).LastWriteTime) {
    Fail "updater 签名早于安装包，可能不是本次构建的产物：$setupSig（重跑 release-windows.ps1 构建）"
}
if (-not (Get-Content $setupSig -Raw).Replace([string][char]0xFEFF, "").Trim().StartsWith("dW50")) {
    Fail "updater 签名格式异常（应为 minisign base64，dW50 开头）：$setupSig；内容不打印"
}
New-Item -ItemType Directory -Force -Path $packages | Out-Null
Copy-Item -LiteralPath $setup -Destination (Join-Path $packages $exeName) -Force
Copy-Item -LiteralPath $setupSig -Destination (Join-Path $packages $sigName) -Force
Compress-Archive -Path (Join-Path $packages $exeName) -DestinationPath (Join-Path $packages $zipName) -Force
$shaExe = (Get-FileHash (Join-Path $packages $exeName) -Algorithm SHA256).Hash.ToLower()
$shaZip = (Get-FileHash (Join-Path $packages $zipName) -Algorithm SHA256).Hash.ToLower()
@("$shaExe *$exeName", "$shaZip *$zipName") |
    Set-Content -Path (Join-Path $packages $sumsName) -Encoding ascii
Write-Host "  $exeName"
Write-Host "  $sigName"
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
- 本版本起支持自动更新：应用内会检查、下载并安装新版本；也可以从官网或 GitHub Releases 手动下载覆盖安装。
- macOS 版通过应用内自动更新分发。
'@
$notes = $notesTemplate -f $version
Set-Content -Path (Join-Path $packages $notesName) -Value $notes -Encoding utf8

# ── 上传 GitHub Release ─────────────────────────────────────────────────────
# 同一个 tag 可能已经被另一个平台先建过（macOS 侧 release-dmg.sh 先上传 DMG 与
# 两个 .app.tar.gz，见文件头）：gh release create 此时必然失败，所以先查 tag
# 在不在，在就改成追加资产。资产名各平台不重叠，--clobber 只让重跑幂等。
if (-not (Get-Command gh -ErrorAction SilentlyContinue)) { Fail "缺少 gh CLI：https://cli.github.com" }
$releaseExists = $false
$releaseIsDraft = $false
$releaseBody = ""
try {
    # gh 对不存在的 tag 会往 stderr 写错误；PS 5.1 在 Stop 偏好下会把它变成
    # 终止错误，必须就地兜住，否则走不到 $LASTEXITCODE 分支。
    $viewJson = [string](& gh release view $tag --json isDraft,body 2>$null | Out-String)
    if ($LASTEXITCODE -eq 0 -and $viewJson.Trim()) {
        $viewInfo = $viewJson | ConvertFrom-Json
        $releaseExists = $true
        $releaseIsDraft = [bool]$viewInfo.isDraft
        $releaseBody = [string]$viewInfo.body
    }
} catch { }

if ($releaseExists) {
    # 往已公开的 release 追加资产等于立刻对外可见，不做「不声不响地发出去」：
    # 必须是 -Publish，它同时负责生成清单与页面。
    if (-not $releaseIsDraft -and -not $Publish) {
        Fail "release $tag 已公开：追加 Windows 资产会立即对外可见。确认发布请加 -Publish（会同时生成更新清单与页面）"
    }
    Write-Host "`n[3/4] 追加资产到已存在的 release（$(if ($releaseIsDraft) { '草稿' } else { '已公开' })）"
    & gh release upload $tag `
        (Join-Path $packages $zipName) `
        (Join-Path $packages $exeName) `
        (Join-Path $packages $sigName) `
        (Join-Path $packages $sumsName) `
        --clobber
    if ($LASTEXITCODE -ne 0) { Fail "gh release upload 失败（标签 $tag）" }

    # 说明按平台分段落：先建 release 的 macOS 侧只会写 DMG 段，这里把 Windows
    # 段追在后面。已有本次 exe 名就视为写过，重跑不重复追加。
    $mergedNotes = $null
    $editArgs = @()
    $exePattern = [regex]::Escape($exeName)
    if ($Publish -and $releaseBody -notmatch $exePattern) {
        $mergedNotes = Join-Path $packages "release-notes-veyl-cli-v$version-merged.md"
        $mergedText = if ($releaseBody.Trim()) {
            $releaseBody.TrimEnd() + "`r`n`r`n---`r`n`r`n" + $notes
        } else {
            $notes
        }
        [System.IO.File]::WriteAllText($mergedNotes, $mergedText, (New-Object System.Text.UTF8Encoding($false)))
        $editArgs += @("--notes-file", $mergedNotes)
    }
    # -Publish 必须真的把草稿公开：后面生成的清单与官网页面都指向这些资产，
    # 留在 draft 会让匿名下载 404、客户端更新检查失效。
    if ($Publish -and $releaseIsDraft) {
        $editArgs += "--draft=false"
    }
    if ($editArgs.Count -gt 0) {
        & gh release edit $tag @editArgs
        $editExit = $LASTEXITCODE
        if ($mergedNotes) { Remove-Item -LiteralPath $mergedNotes -Force }
        if ($editExit -ne 0) { Fail "gh release edit 失败（标签 $tag）" }
    }
} else {
    Write-Host "`n[3/4] 创建 GitHub Release（$(if ($Publish) { '直接公开' } else { '草稿' })）"
    $ghArgs = @(
        "release", "create", $tag,
        (Join-Path $packages $zipName),
        (Join-Path $packages $exeName),
        (Join-Path $packages $sigName),
        (Join-Path $packages $sumsName),
        "--title", "veyl-cli $version",
        "--notes-file", (Join-Path $packages $notesName)
    )
    if (-not $Publish) { $ghArgs += "--draft" }
    & gh @ghArgs
    if ($LASTEXITCODE -ne 0) {
        Fail "gh release create 失败（标签 $tag 可能已存在，或网络/权限问题）"
    }
}

# ── 官网页面 ────────────────────────────────────────────────────────────────
if ($Publish) {
    Write-Host "`n[4/4] 生成更新清单并改写官网页面"
    # 清单与页面只能指向已公开的 release：草稿资产匿名不可下载，会让客户端 404。
    # 追加分支里 -draft=false 万一没生效，这里兜住。
    Assert-ReleasePublished
    Write-UpdateManifest
    Update-Site
    Write-Host ""
    Write-Host "完成。发布后要做："
    Write-Host "  git add cloudflare/edge/public/updates/veyl-cli/latest.json cloudflare/edge/public/index.html cloudflare/edge/public/en/index.html"
    Write-Host "  git commit -m `"feat(site): veyl-cli Windows $version 更新清单与下载入口`""
    Write-Host "  git push origin main"
    Write-Host "  cd cloudflare/edge && npm run deploy"
} else {
    Write-Host "`n[4/4] 草稿已就绪：官网页面与更新清单暂不生成（链接与资产要等 release 公开后才可下载）"
    Write-Host ""
    Write-Host "下一步："
    Write-Host "  1) 打开上面的 Release 页面检查并点 Publish；"
    Write-Host "  2) 发布后跑：pwsh client\pc\scripts\release-publish.ps1 -SiteOnly（生成更新清单并改写官网页面）"
}
