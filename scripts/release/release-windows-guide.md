# Windows 发布操作说明（v1.1.2 起）

适用范围：Windows x64、NSIS 安装包、GitHub Release `v<version>`、官网下载区与自动更新清单。
macOS 由另一条发布流程负责（`scripts/release/release.sh`），本文只写 Windows 与两边的衔接。

## 0. 前置

- 版本号三处一致：`package.json`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml`
  （用 `scripts/version/bump-version.ps1 <x.y.z>` 修改）。
- 工作区干净；`gh auth status` 已登录，且对仓库有 contents: write。
- **自动更新签名私钥**：`%USERPROFILE%\.tauri\veyl-updater.key`（或 `TAURI_SIGNING_PRIVATE_KEY`），
  密码在交互提示输入（或 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`）。构建前脚本会先试签一次验证密码。
- 官网部署需要 wrangler 已登录 Cloudflare（`cd cloudflare/edge && npx wrangler login`）。

## 1. 构建（含自动更新签名）

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\release\release-windows.ps1
```

脚本依次做：版本三处校验 → 工作区检查 → 签名密码试签 → 规则/运行时准备 → sidecar 暂存 →
`tauri build --target x86_64-pc-windows-msvc --bundles nsis --config src-tauri/tauri.updater.conf.json`
→ installer.nsi 的 sidecar 断言 → 打印产物与 gh 命令后停止（**不会上传**）。

产物：`src-tauri\target\x86_64-pc-windows-msvc\release\bundle\nsis\Veyl_<version>_x64-setup.exe` + `.sig`。

- 不带 updater 配置的 `npm run tauri -- build --bundles nsis` 只出安装包、**不出 `.sig`**；
  自动更新清单需要 `.sig`，正常发布不要用它。
- PS 5.1 陷阱：`$ErrorActionPreference = "Stop"` 下，原生命令（`gh`/`git`）写到 stderr 的输出
  会在重定向时变成终止错误——`gh release view` 对不存在的 release 正是如此（脚本已就地兜住，
  见 `acdf07f2`）。写新脚本时同样要防。

## 2. 打包与校验和

```powershell
$v = "1.1.2"
$nsis = "src-tauri\target\x86_64-pc-windows-msvc\release\bundle\nsis"
Copy-Item "$nsis\Veyl_${v}_x64-setup.exe" "build\packages\Veyl_${v}_x64-setup.exe" -Force
Copy-Item "$nsis\Veyl_${v}_x64-setup.exe.sig" "build\packages\Veyl_${v}_x64-setup.exe.sig" -Force
Compress-Archive -Path "build\packages\Veyl_${v}_x64-setup.exe" -DestinationPath "build\packages\Veyl-$v-x64-setup.zip" -Force
Set-Location build\packages
Get-FileHash "Veyl_${v}_x64-setup.exe","Veyl-$v-x64-setup.zip" -Algorithm SHA256 |
  ForEach-Object { "$($_.Hash.ToLower()) *$((Split-Path $_.Path -Leaf))" } |
  Set-Content SHA256SUMS.txt -Encoding ascii
```

顺序固定：最终构建 → 复制规范名 exe → 压缩 zip → 算校验和 → 同一批上传。
官网页展示的是 **zip 的 SHA-256**，必须与实际上传的 zip 字节一致；不要用旧 zip。
exe 刚构建完可能被 Defender 短暂占用导致 Compress-Archive 失败，等几秒重试即可。

## 3. GitHub Release

先写发布说明 `build/packages/release-notes-v<version>.md`（含未签名提示、安装步骤），然后
**直接发布**（不要草稿——自动更新的下载路由指向 release 资产，草稿资产匿名不可下载）：

```powershell
gh release create "v$v" "build\packages\Veyl-$v-x64-setup.zip" "build\packages\Veyl_${v}_x64-setup.exe" "build\packages\Veyl_${v}_x64-setup.exe.sig" "build\packages\SHA256SUMS.txt" --title "Veyl $v" --notes-file "build\packages\release-notes-v$v.md" --target main
```

- 版本号一经发布不要复用（同名资产 = 版本已用过）。
- 验证 4 个资产都能匿名下载（`curl -L` 全部 200）。

## 4. 官网下载区

```powershell
node scripts/release/update-site.mjs $v
```

- 一次改写中英两页的 **macOS 行与 Windows 行**（版本号、zip SHA-256、下载直链）。
- 补发完成后回写（mac 资产后到、仓库版本号可能已前进到下一个开发版本）时用：
  `node scripts/release/update-site.mjs $v --released`
  跳过仓库版本比对，改为校验 GitHub release 已发布且 DMG 资产存在（fail-closed）。
- 确认 `git diff` 只含下载行变化后提交推送；部署：

```powershell
Set-Location cloudflare/edge\prod
npx wrangler pages deploy
```

（`npm run deploy` 依赖 PATH 里有 wrangler；用 `npx` 更稳。）

## 5. 自动更新清单（stable）

`cloudflare/control-plane/src/update/latest.prod.json` 由脚本生成。**prod 要求三平台齐全**：
windows 的 setup exe + darwin 两个 `.app.tar.gz`，各自 `.sig` 都必须是 release 里真实存在的资产
（mac 侧由 `release.sh` 产出上传）。

```powershell
node scripts/release/assemble-update-manifest.mjs --env prod
git add cloudflare/control-plane/src/update/latest.prod.json
git commit -m "chore(发布): 更新清单 $v"
node scripts/release/assemble-update-manifest.mjs --env prod --deploy
```

- 顺序固定：release 发布（非草稿、资产齐全）→ 生成清单 → 提交 → 部署（`--deploy` 只部署已提交的清单）。
- 清单未就绪前保持 0.0.0 占位（客户端不会收到更新）。
- **Windows 先发、mac 后补**时：`release.sh` 会对已存在的 release 拒绝上传（它按「mac 先建 release」
  设计），mac 侧构建完用 `gh release upload v<version> <产物>...` 手动追加：DMG + 两个更新包 + 两个 `.sig`，共 5 个。
- 升级测试可用临时清单（windows 真签名 + darwin 占位作者串）验证，测完恢复 0.0.0；
  注意端点有边缘缓存（`max-age=300`），部署后 5 分钟内可能拿到旧响应。

## 6. 发布后检查

- Release 全部资产 `curl -L` 200；
- 官网中英两页：Windows / macOS 行版本、哈希、链接正确；页面 SHA-256 与 `SHA256SUMS.txt` 中 zip 的值一致；
- 更新清单端点 `https://veyl-api.dessage.org/v1/update/latest` 返回新版本（用带随机参数的 URL 绕过缓存）；
- 安装 / 卸载 / 自动升级验证按 docs 下对应的 Windows 验证手册执行（文档已按模块重组）。

## 注意

- 未签名：Windows SmartScreen 会提示「未知发布者」，release 说明与官网文案中保持提示。
- 远端有他人提交时先 `git fetch` + merge，不要 `push --force`。
- 官网与控制面部署都会带上当前 main 的全部改动，部署前确认工作区干净、推送完成。
