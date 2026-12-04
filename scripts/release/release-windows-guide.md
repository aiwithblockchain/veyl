# Windows 发布操作说明（v1.1.1 起）

适用范围：Windows x64、NSIS 安装包、GitHub Release `v<version>` 与官网下载区。
macOS 由另一条发布流程负责，本文不涉及。

## 0. 前置

- 版本号三处一致：`package.json`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml`。
- 工作区干净（`git status`）；`gh auth status` 已登录，且对仓库有 contents: write。
- 官网部署需要 `wrangler` 已登录 Cloudflare（`cd cloudflare/edge && npx wrangler login`）。

## 1. 构建

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\windows\stage-service-sidecar.ps1
npm run tauri -- build --bundles nsis
```

产物：`src-tauri\target\release\bundle\nsis\Veyl_<version>_x64-setup.exe`。

需要自动更新的 `.sig` 时改用 `scripts/release/release-windows.ps1`（要求
`TAURI_SIGNING_PRIVATE_KEY` 或 `~/.tauri/veyl-updater.key`）；普通手动下载发布不需要。

## 2. 打包与校验和

```powershell
$v = "1.1.1"
Copy-Item "src-tauri\target\release\bundle\nsis\Veyl_${v}_x64-setup.exe" "build\packages\Veyl_${v}_x64-setup.exe"
Compress-Archive -Path "build\packages\Veyl_${v}_x64-setup.exe" -DestinationPath "build\packages\Veyl-$v-x64-setup.zip" -Force
Set-Location build\packages
Get-FileHash "Veyl_${v}_x64-setup.exe","Veyl-$v-x64-setup.zip" -Algorithm SHA256 |
  ForEach-Object { "$($_.Hash.ToLower()) *$((Split-Path $_.Path -Leaf))" } |
  Set-Content SHA256SUMS.txt -Encoding ascii
```

顺序固定：**最终构建 → 复制规范名 exe → 压缩 zip → 算校验和 → 同一批上传**。
官网页面上展示的是 **zip 的 SHA-256**，必须与实际上传的 zip 字节一致；不要用旧 zip。

## 3. GitHub Release

先写发布说明 `build/packages/release-notes-v<version>.md`（含未签名提示、安装步骤、
macOS 另行发布），然后：

```powershell
gh release create "v$v" "build\packages\Veyl-$v-x64-setup.zip" "build\packages\Veyl_${v}_x64-setup.exe" "build\packages\SHA256SUMS.txt" --title "Veyl $v" --notes-file "build\packages\release-notes-v$v.md" --target main
```

- `--target main` 让 tag 指向当前 main；版本号一经发布不要复用。
- 验证资产可匿名下载（必须 200）：

```powershell
curl.exe -s -o NUL -w "%{http_code}`n" -L "https://github.com/aiwithblockchain/veyl/releases/download/v$v/Veyl-$v-x64-setup.zip"
```

## 4. 官网下载区

```powershell
node scripts/release/update-site.mjs $v
```

- 只改中英两页（`cloudflare/edge/public/index.html`、`en/index.html`）的 **Windows 行**：
  zip 主链接、exe 直链、zip 的 SHA-256；macOS 行保持原样。
- 确认 `git diff` 只含 Windows 行与预期的版本/哈希变化后，提交并推送。
- 部署（wrangler 已登录）：

```powershell
Set-Location cloudflare/edge
npm run deploy
```

## 5. 发布后检查

- Release 三个资产 `curl -L` 均返回 200。
- 官网 `https://veyl.dessage.xyz/` 与 `/en/`：Windows 项显示 `v<version>`、zip 可下载、
  页面 SHA-256 与 `SHA256SUMS.txt` 中 zip 的值一致。
- 安装与卸载验证按 `docs/design/platform-runtime/design.md`「Windows TUN」执行。

## 注意

- 未签名：Windows SmartScreen 会提示「未知发布者」，release 说明与官网文案中保持提示。
- 远端有他人提交时先 `git fetch` + merge，不要 `push --force`。
- 官网部署会带上当前 main 的全部前台改动，部署前确认工作区干净、推送完成。
