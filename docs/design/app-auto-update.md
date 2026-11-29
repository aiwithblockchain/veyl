# App 自动升级任务书（静默下载 + 提示重启）

> 日期：2026-11-28
> 状态：**待实现**
> 决策：产品负责人 2026-11-28 拍板——启动后静默检查、后台静默下载，下载完成后提示用户重启；不自动重启。
> 参考实现：TweetPilot（已真机证明可用），见 §3。

---

## 0. 结论先行

要做四块：**Tauri updater 插件与签名**、**更新清单服务**、**Rust 端的检查 / 静默下载 / 安装**、**前端提示与手动检查**。

TweetPilot 的管线可以直接复用：更新包签名 → 上传到 GitHub Release → 由 Cloudflare Worker 返回 `latest.json` 清单 → 客户端按清单校验并安装。**但交互不要照搬**：它是在用户点「更新」之后调用 `download_and_install` 并立即重启；Veyl 要的是「后台先下完，再问用户要不要重启」。

提示位置已定（2026-11-28）：**左下角设置按钮的圆点 + 连接界面顶部的提示条**；下载完成前完全静默；不提供「跳过这个版本」；发布先在 dev 环境验证，成功后再发 prod。

**前置阻塞已解除**（2026-11-28 实测）：macOS 签名与公证链路走通，`Veyl-1.1.0.dmg` 构建、App 与 DMG 两次公证均 Accepted，票据已 staple，`spctl` 判定 `Notarized Developer ID`。此前的「1.1.0 公证失败」在 `notarytool history` 里查不到任何 Veyl 提交记录，判断是提交前就失败，或那一轮没跑到公证步骤。官网下载 404 是网站侧的独立问题，与公证无关。

**新增问题**：包体远超预期，见 §9「整包下载」。

---

## 1. 现状

- `src-tauri/Cargo.toml` 无 `tauri-plugin-updater`；`tauri.conf.json` 无 `plugins.updater`、无端点与公钥；前端无检查更新逻辑。
- `scripts/release/release.sh` 与 `scripts/release/release-windows.ps1` 只做 DMG / MSI 构建与 GitHub 草稿 release 上传，不产出也不签 updater 资产。
- 运行时（sing-box）升级与服务器 agent 升级是另外两条链路，**不在本任务内**。

---

## 2. 目标与验收

| # | 目标 |
|---|---|
| 1 | 应用启动约 10 秒后自动检查更新，不阻塞界面；无更新、无网络都不打扰用户 |
| 2 | 有新版本时后台静默下载（有新版本才下），下载过程不抢占焦点 |
| 3 | 下载完成后给出一次**非模态**提示：新版本已就绪，可重启更新；明确说明「重启会断开当前连接」 |
| 4 | 用户点「重启并更新」才立即安装重启；点「稍后」则推迟——**下次启动直接安装并重启，不再询问** |
| 5 | 设置 › 高级 的版本行可手动「检查更新」 |
| 6 | dev 构建只连 dev 清单，生产构建只连生产清单 |
| 7 | 签名校验失败必须拒绝安装并记录；私钥不进仓库、不进日志 |
| 8 | 下载地址只用自有域名，不出现 `workers.dev` |
| 9 | 提示只出现在两处：设置按钮的圆点 + 连接界面顶部的提示条；**下载完成前完全静默** |
| 10 | 不提供「跳过这个版本」；「稍后」只收起提示，圆点保留，**下次启动直接安装并重启** |
| 11 | 发布顺序固定：先在 dev 环境完成升级验证，成功后再发 prod |

---

## 3. 参考实现（TweetPilot）

| 文件 | 复用什么 | 注意 |
|---|---|---|
| `~/ai/TweetPilot/scripts/release.sh` | 版本号读取、`TAURI_SIGNING_PRIVATE_KEY(_PASSWORD)` 读取、`tauri build --bundles app,updater`、上传 GitHub Release、staging/prod 分流 | 它只上传资产；清单由另一个脚本组装 |
| `~/ai/TweetPilot/scripts/release-windows.ps1` | Windows 侧同样的签名与上传；NSIS 产物优先 | 私钥密码只在内存，退出时清理 |
| `~/ai/TweetPilot/scripts/assemble-update-manifest.py` | **双平台资产齐全才允许发 prod**；从 GitHub Release 读真实签名组装清单；部署 Worker | 这是防「占位签名上线」的关键规则 |
| `~/ai/TweetPilot/src-tauri/src/commands/updater.rs` | 启动 10 秒后检查、`app-update-available` / 进度事件、按 feature/环境切换端点 | **交互不同**：它 `download_and_install` 后立刻 `app.restart()`；我们要拆成「先下载、后安装」 |
| `~/ai/TweetPilot/src-tauri/tauri.conf.json` | `plugins.updater`：`endpoints`、`dialog: false`、`pubkey` | 公钥入库，私钥只在本机 keychain / CI secret |
| TweetPilot 的 license-worker updater 路由 | `/v1/update/latest` 返回清单、下载走 Worker 代理 | Veyl 用控制面 Worker，域名用自己的 |

**参考文件与看哪里**（实现时逐个打开对照）：

| 绝对路径 | 看什么 |
|---|---|
| `~/ai/TweetPilot/scripts/release.sh` | `[1/3]` 构建签名包（`--bundles app,updater`）、`[3/3]` 上传 `.tar.gz` + `.sig` |
| `~/ai/TweetPilot/scripts/release-windows.ps1` | 同样的签名环境变量处理；NSIS 产物优先 |
| `~/ai/TweetPilot/scripts/assemble-update-manifest.py` | `--env prod` 时双平台资产缺一即中止；从 Release 读 `.sig` 组装清单 |
| `~/ai/TweetPilot/src-tauri/src/commands/updater.rs` | `start_update_check`（10 秒后检查）、`check_for_update`（事件）、`install_update`（下载+安装+重启，**我们要拆开**）、`update_endpoint()`（staging/prod 切换） |
| `~/ai/TweetPilot/src-tauri/tauri.conf.json` | `plugins.updater`：`endpoints` / `dialog: false` / `pubkey` |
| `~/ai/TweetPilot/cloudflare/license-worker/src/routes/updater.ts` | `latest.json` 的字段形状与下载路由；Veyl 照此在控制面 Worker 实现 |

**不复用**：TweetPilot 的 license / 会话类型 / 定时器体系；Veyl 只需要「启动检查 + 手动检查」两个触发点，不要引入整套 license 轮询。

---

## 4. 技术方案

### 4.1 插件与打包

- `src-tauri/Cargo.toml`：`tauri-plugin-updater = "2"`；`main.rs` 注册 `tauri_plugin_updater::Builder::new().build()`。
- `src-tauri/tauri.conf.json`：
  - `bundle.createUpdaterArtifacts: true`；
  - `plugins.updater = { endpoints: ["https://veyl.dessage.xyz/v1/update/latest"], dialog: false, pubkey: "<公钥>" }`。
- macOS：更新包**分架构各出一份**——`--target aarch64-apple-darwin` 与 `--target x86_64-apple-darwin`，各得 `.app.tar.gz` + `.sig`；官网用的 universal DMG 仍由 `build-dmg.sh` 照常产出（该文件不改）。全部**必须**先 `codesign` + `notarytool` 通过。签名与公证链路 2026-11-28 已验证可用（见 §9）。
  - **`--bundles updater` 在 Tauri 2.12 是空操作**（2026-11-29 实现时确认）。真实机制是 `bundle.createUpdaterArtifacts: true`，写在 `tauri.updater.conf.json` 里用 `--config` 叠加，所以是 `--bundles app --config src-tauri/tauri.updater.conf.json`。
  - **bundle 阶段产出的 `.app.tar.gz` 不能用**：它是组装 `veyl-helper`、LaunchDaemon plist、随包运行时并签名**之前**的 app，装上去 TUN 起不来。必须删掉，按最终 `.app` 用 `tar -czf` 重打，再用 `tauri signer sign` 签名；并断言 tar 顶层恰好是 `Veyl.app/`（更新器解包时 `entry.path().iter().skip(1)`）。
  - 分架构构建落在独立的 `scripts/release/build-macos-updater.sh`，**不改 `build-dmg.sh`**，保证在用的官网 DMG 路径零风险。
  - **必须 `tar --no-mac-metadata`（2026-11-29 真机踩到）**：本机 bsdtar（libarchive 3.7）默认把扩展属性写成 AppleDouble 条目（`._Veyl.app`、`Veyl.app/Contents/._MacOS` …）。`tauri-plugin-updater` 用 `tar-rs` 逐条 `unpack`，第一条 `._Veyl.app` 就 `INSTALL_FAILED: failed to unpack`。更坑的是 bsdtar 自己的 `-t` **会隐藏**这些条目，所以「顶层必须是 `Veyl.app/`」的旧检查看不出来。校验改用 `python3 -c 'tarfile.getnames()'` 读原始条目名：断言无 `._` 条目且首条是 `Veyl.app`。
- Windows：**新增 NSIS 目标**（updater 官方形态，产物 `Veyl_<ver>_x64-setup.exe` 与 `.sig`）；现有 MSI 保留给手动安装，不参与自动更新。
- 签名密钥：`npm run tauri signer generate` 生成，私钥放本机 keychain 或 CI secret；公钥写进 `tauri.conf.json` 并入库。

### 4.2 更新清单服务

在控制面 Worker 增加两条**无鉴权**路由（与现有 `/v1/*` 同域）：

| 路由 | 作用 |
|---|---|
| `GET /v1/update/latest` | 返回 `latest.json`；按**部署环境的 `ENVIRONMENT`** 返回对应清单，客户端不传任何频道参数（prod 客户端拿不到 dev 清单） |
| `GET /v1/update/download/<asset>` | **302** 跳到 GitHub Release 资产（2026-11-28 定案）。只放行当前清单里出现过的资产名，不是开放跳转 |

- 域名：生产 `veyl.dessage.xyz`，dev `dev.veyl.dessage.xyz`（只有这两套环境，没有 staging）；**不使用** `workers.dev`。域名经 edge 的 `_routes.json`（`include: ["/*"]`）与 `CONTROL_PLANE` service binding 到控制面，无需额外网络配置。
- 缓存：`Cache-Control: max-age=300` + ETag；发版后 5 分钟内全量可见。
  - ETag 只对中间缓存与浏览器有意义：Tauri updater 不发 `If-None-Match`，所以 304 **不会**出现在客户端路径上，**不作为验收项**。
  - 302 的前提是客户端会跟随重定向：已核对 `tauri-plugin-updater 2.10.1` 的 `updater.rs` 用 `ClientBuilder::new()` 且未设置 redirect 策略，走 reqwest 默认（跟随最多 10 跳），并在**最终响应**上判 `is_success()`。
- 302 不校验 GitHub 资产是否存在，所以**必须先传资产、再发清单**；顺序颠倒会让客户端拿到 302 → 404。
- `latest.json` 形状（Tauri v2）：

```json
{
  "version": "1.2.0",
  "notes": "本次更新…",
  "pub_date": "2026-11-28T10:00:00Z",
  "platforms": {
    "darwin-aarch64": { "signature": "…", "url": "https://veyl.dessage.xyz/v1/update/download/Veyl_1.2.0_aarch64.app.tar.gz" },
    "darwin-x86_64":  { "signature": "…", "url": "https://veyl.dessage.xyz/v1/update/download/Veyl_1.2.0_x64.app.tar.gz" },
    "windows-x86_64": { "signature": "…", "url": "https://veyl.dessage.xyz/v1/update/download/Veyl_1.2.0_x64-setup.exe" }
  }
}
```

- **prod 清单必须三个平台键齐全**，缺一个就中止发版（照 TweetPilot 的 assemble 脚本规则）；dev 允许缺平台，缺失项写占位并在日志里标注。

### 4.3 Rust 端流程（关键差异）

状态机：`idle → checking → downloading → ready → installing`。启动时若存在待安装标记，从 `idle` 直接进入 `installing`（见 4.3.1），不走检查与下载。

1. 启动后 **10 秒**触发一次检查（`std::thread`/async spawn，不阻塞 UI；失败只记日志，不弹窗）。
2. 检查到新版本 → 立刻后台 `update.download(...)` 下载，发 `app-update-progress` 事件（约每 100ms 一次或按百分比节流）。**下载完成之前，界面上不出现任何更新提示，设置按钮也不加圆点**——静默下载就是彻底静默。
3. 下载完成 → 字节**持久化到磁盘**（`app_data/updates/`），同时写待安装标记 `{ version, path, attempts }` → 发 `app-update-ready { version, notes, size }`，此时才出现提示。
4. 用户在 UI 点「重启并更新」→ 调用 `app_update_install` 命令：`update.install(bytes)` → `app.restart()`。
5. 用户点「稍后」→ 提示收起，状态保持 `ready`，本次进程内不再重复下载；**待安装标记保留**。

### 4.3.1 稍后推迟到下次启动（2026-11-28 定）

启动时先读待安装标记，命中就直接安装并重启，不再询问。此时还没建立连接，「重启会断开当前连接」的代价不存在，所以自动安装与「不自动重启」不冲突。

**实现限制（2026-11-28 查插件源码确认）**：`tauri-plugin-updater 2.10.1` 的 `Update` 没有公开构造函数，`install()` 必须拿到 `check()` 返回的 `Update` 句柄（私有字段含提取路径与安装器参数）。所以「下次启动直接安装」实际是「下次启动先取一次清单，版本与标记一致才安装」。

| 启动时的情况 | 行为 |
|---|---|
| 有网、清单版本 == 标记版本 | 立刻安装并重启 |
| 断网 / 取清单失败 | **保留标记与已下载的包**，本次正常启动，下次启动再试 |
| 清单版本已变化（更新版本发布） | 放弃旧包，走正常检查流程下载新版本 |
| 清单里已没有该版本 | 删标记，回到正常检查 |

这一点意味着启动安装依赖网络。文案上不需要对用户解释，但验收时不能测「断网启动也会安装」。包留在磁盘上仍然必要——否则每次启动都要重下 65–80 MB。

**重启必须走主线程**（2026-11-28 由评审发现，已从 `tauri 2.12.7/src/app.rs` 确认）：`AppHandle::restart()` 在**非主线程**会先置 Tauri 内部的 `restart_on_exit`，再触发一次 `ExitRequested`；而本应用会拦下所有 `ExitRequested`（`lifecycle::should_intercept_exit` 只放行自己的 `QUITTING`），于是重启永远不会发生、调用线程永久挂起，且 `restart_on_exit` 是私有字段，置位后**之后每次退出都会变成重启**。

所以安装完成后必须先走正常退出流程（撤代理 → 停运行时），成功后**在主线程**执行 `restart()`——主线程路径是 `cleanup_before_exit` + `process::restart`，不经过 `ExitRequested`。实现见 `lifecycle::restart_for_update`，不要把 `restart()` 直接写在后台线程里。

必须实现的三条防呆：

| 情况 | 处理 |
|---|---|
| 安装成功、版本号变化 | 删除待安装标记与安装包，正常启动 |
| 安装成功但版本号没变 | `attempts + 1`；再启动时若 `attempts ≥ 1` 则**不再自动安装**，删标记回到正常流程。防止无限重启 |
| 签名校验失败 / 安装报错 | **直接删标记与安装包**，不重试，写 `ui_log`；回到正常检查流程 |
| 标记存在但安装包丢失或哈希不符 | 删标记，回到正常检查流程（下次检查会重新下载） |

安装发生在启动早期，用户可能看到窗口闪一下就重启。界面要给一行「正在完成更新…」，避免被当成崩溃——具体形态由设计确定。

补充规则：

- 端点选择：**release 构建只连 prod**，沿用现有 `control_plane/env.rs` 的硬约束（release 里环境变量骗不动端点）。连 dev 需要**编译期** feature `dev-channel`，构建时同时把 **updater 端点**与**控制面默认环境**都定为 dev——只切更新端点会让测试包连生产后端，用 dev 账号登不进去，也就看不到连接页上的更新横幅（2026-11-29 真机验收发现）。dev-channel 构建只允许由发布脚本产出，不允许出现在正式发行物里。**dev 构建默认不连生产。**
- 失败：检查失败静默；下载失败静默（下次启动重试）；**签名校验失败**记录错误码并拒绝安装，UI 只在手动检查时显示失败原因。
- 不引入周期轮询：一次启动一次检查即可；手动检查复用同一函数。
- 命令名建议：`app_update_check`、`app_update_install`、`app_update_status`；事件：`app-update-progress`、`app-update-ready`、`app-update-failed`。

### 4.4 前端

- 全局状态：`{ status: idle|checking|downloading|ready|installing, version?, notes?, percent?, error? }`。
- **提示位置（2026-11-28 已定）**，只放两处：
  1. **左下角 activity bar 的设置按钮**（`aria-label = activity.settings`，齿轮）：下载就绪后在这里加一个圆点，复用现有 `activity__dot` 样式；点进设置后，设置 › 高级 › 版本行显示「新版本已就绪 · 重启并更新」。
  2. **连接界面的顶部**：在顶部状态区（主按钮那一行）下方给一条非模态提示条，文案说明新版本已下载完成，两个动作——`重启并更新`（主）与 `稍后`（次）；写明「重启会断开当前连接」。
- **不能跳过版本**：不提供「跳过这个版本」。「稍后」只收起提示条与连接页横幅，设置按钮的圆点保留；**下次启动直接安装并重启**，不再问第二次（见 §4.3.1）。
- 下载完成前，这两处都不出现任何提示。
- 提示出现后即使用户关掉，状态在本次进程内保留；下次启动若仍有待安装标记，直接安装，不走检查与下载。
- 设置 › 高级 › 版本行：显示当前版本；「检查更新」按钮；已就绪时显示「重启并更新」。
- AI **没有**升级入口：不在工具集里加任何「升级应用」工具，也不要在对话里承诺替用户升级。
- 日志：检查结果、下载开始/完成、安装失败写 `ui_log`；不写下载 URL 以外的东西，不写签名内容。

---

## 5. 发布流程

扩展现有脚本，不新建平行脚本：

1. `scripts/release/release.sh`
   - 增加 updater 构建：macOS 按架构各出一次（`--target aarch64-apple-darwin`、`--target x86_64-apple-darwin`，均 `--bundles app --config src-tauri/tauri.updater.conf.json` 并重打 `tar.gz`），得到两份 `.app.tar.gz` + `.sig`；官网用的 universal DMG 仍由 `build-dmg.sh` 产出；
   - 读取 `TAURI_SIGNING_PRIVATE_KEY` / `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`（本机 keychain 或 CI secret，不进仓库）；
   - 把两份 `.app.tar.gz`、`.sig` 与 universal DMG 一并传到同一草稿 release。
2. `scripts/release/release-windows.ps1`
   - 增加 NSIS 构建与签名产物 `.exe` + `.sig`；
   - 现有 MSI 照旧上传，供手动安装。
3. 新增 `scripts/release/assemble-update-manifest.mjs`（仓库偏 Node，不必照搬 Python）
   - 读 GitHub Release 资产里的 `.sig`；
   - 生产要求三平台齐全，dev 允许缺；
   - 生成 `latest.json`、部署 Worker（或写入 Pages）。
4. `scripts/release/update-site.mjs` 继续维护官网下载区，不动。
5. 版本号三处必须一致：`package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`（现有 release.sh 已检查，沿用）。
6. 发布顺序（2026-11-28 已定）：**先在 dev 环境做完整升级测试，成功后再发 prod**。具体为：产出 `dev-channel` 构建的更新包（端点编译期定为 dev）→ 上传并组装 dev 清单 → 真机升级验证（下载、提示、稍后、下次启动自动安装、重启、版本变化）→ 通过后才组装 prod 清单并发布。prod 每次保留上一版安装包，便于回滚。
7. 两条硬约束：
   - **dev 包必须发成已发布的 pre-release，不能是草稿**——GitHub 草稿 release 的资产匿名不可下载，客户端会拿到 401。正式 release 仍按现有规则留草稿由 PM 手动点发布。
   - **先传资产、再发清单**。302 路由不校验 GitHub 侧资产是否存在，顺序颠倒会让客户端跳到一个 404。
   - Windows：自动更新只认 NSIS 包。历史上用 MSI 安装的用户会被下发 NSIS 安装器，是否停止发布 MSI 待定（见 §8）。
   - **清单是仓库文件，写完必须提交**：`--deploy` 部署的是工作区里那份，忘了 commit，下次从干净树部署就会把它回退成 `0.0.0`，客户端静默收不到更新。assemble 应拒绝部署一个相对 HEAD 未改动的清单。
   - **必须校验私钥与公钥配对**：从 `.sig` 取出 key id，与 `tauri.conf.json` 里公钥解出的 key id 比对，不一致就非零退出。否则钥匙串放错私钥时会构建全绿、上传全绿，而所有已发客户端静默验签失败。

---

## 6. 验收清单

- macOS arm64：旧版本启动 → 约 10 秒后出现「已下载」提示 → 点重启 → 版本号更新；重启后连接需重连（提示里已说明）。
- macOS x64：同上。
- Windows x64：同上（NSIS 安装路径）。
- 分架构下载：arm64 机器只下 aarch64 更新包，Intel 机器只下 x86_64，各自约 65–80 MB；官网 DMG 仍为 universal，单文件可装两种机器。
- 无更新：启动安静，无提示、无网络请求堆积。
- 断网启动：不阻塞、不报错；恢复网络后手动检查可正常工作。
- 篡改签名：拒绝安装，日志有记录，UI 不显示「已就绪」。
- 点「稍后」后重启应用：**下次启动直接安装并重启**，版本号更新，不再弹提示；不会重复下载第二个副本。
- 点「稍后」后把安装包删掉再启动：不崩溃，删标记后回到正常检查流程，重新下载。
- 安装后版本号没变（模拟失败）：只自动尝试一次，之后不再自动安装，不出现重启循环。
- dev 构建：只连 dev 清单；生产构建：只连生产清单。
- 私钥：`git grep` 不到；日志里没有；CI 里只以 secret 形式存在。
- 提示位置：只在设置按钮（圆点）与连接界面顶部（提示条）出现；下载过程中两处都没有提示。
- 点「稍后」：提示条收起、圆点保留；界面里没有「跳过这个版本」。
- 发布流程：dev 清单升级验证通过后才允许发 prod（清单脚本对 prod 校验**三个平台键**齐全）。

**验收记录（2026-11-29 · macOS arm64 真机 · dev 清单）**

已通过：启动后 +10 秒自动检查 → 发现 `1.1.1-dev.1` → 静默下载 84,403,862 字节 → 提示条出现 → 「重启并更新」→ 自动重启 → `/Applications/Veyl.app` 版本变为 `1.1.1-dev.1`、启动时清理待安装标记、TUN 自动重连。首次尝试因 AppleDouble 解包失败（见 §4.1），修好后同一版本重新下载重装成功。

dev.2 复验：提示条位于连接卡片**上方**（界面修复生效）；点「稍后」后提示条收起；退出重开后**未再询问，启动即安装** `1.1.1-dev.2` 并重启，装完清理标记。x86_64 包同批重打，两架构 tar 均为 25 条目、0 AppleDouble。

未测：x64 真机、Windows NSIS、篡改签名拒绝、断网启动。

---

## 7. 分阶段实施（建议按序，每段独立验收）

| 阶段 | 内容 | 验收 |
|---|---|---|
| A | 插件 + 签名 + 本地清单（伪造指向本机文件的 `latest.json`） | 开发机能完成一次「下载→重启→版本变化」 |
| B | Rust 检查 / 静默下载 / 安装命令 + 事件 | 单测 + 手动命令触发；失败路径（断网、错签名）正确 |
| C | 前端提示、设置行手动检查 | 真实界面走一遍：无更新 / 有更新 / 下载中 / 已就绪 / 稍后 |
| D | Worker `/v1/update/*` + manifest 组装脚本 | dev 清单可被客户端读取；prod 缺平台时脚本拒绝发版 |
| E | 发布脚本扩展 + 双平台真机验收 + 文档 | §6 全部通过 |

每阶段一个小 diff、一次评审、一次提交；不要合并成一个大批次。

---

## 8. 已定的产品口径（2026-11-28）

1. 提示只放两处：设置按钮圆点 + 连接界面的顶部提示条；下载完成前完全静默。
2. 不能跳过版本；只有「稍后」——圆点保留，**下次启动直接安装并重启，不再询问**（2026-11-28 定，见 §4.3.1）。
3. 先 dev 测试，成功后再 prod。
4. 更新期间正在连接：只提示「会断开」，不阻止更新。
5. **自动更新的包分架构出**（arm64 / x86_64 各一份）；**官网手动下载的 DMG 保持 universal**（2026-11-28 定）。理由是静默下载用户不知情、可能按流量计费，最值得省；手动下载的人清楚自己要什么，一份能装的包更省事。

仍待定（非产品口径，实现时处理）：Windows 代码签名是否购买、是否做差分更新（tauri 默认整包，建议先不做）、**MSI 安装的老用户怎么办**——自动更新只认 NSIS，MSI 用户会被下发 NSIS 安装器（2026-11-28 评审提出，未定）。

---

## 9. 风险与前置

- ~~**macOS 公证**：当前 1.1.0 公证失败；这是自动升级的硬前置，必须先解决。~~ **已解除**（2026-11-28）：1.1.0 完成完整公证，App 与 DMG 均 Accepted（`64e8a87a` / `31ed5cd4`），`stapler validate` 与 `spctl` 均通过。证据见 §0。
- **包体远超预期**（2026-11-28 实测）：DMG **118 MB**，`.app` 解包 **281 MB**，其中随包 `sing-box` 单文件 **166 MB**（universal，arm64 + x86_64）。原文假设的「10–20 MB」偏差 6–10 倍。
  - 影响：每次版本更新都要静默下 ~110 MB，流量与等待时间都不轻；低速线路上下载窗口会明显拉长，用户可能整场都在等这 110 MB。
  - 对策（**已定**，见 §8.5）：自动更新的包分架构出，各自约 65–80 MB；官网手动下载的 DMG 保持 universal。不做差分更新（见下条）。
- **Windows 未签名**：SmartScreen 会拦；是否购买代码签名另行决定。
- **更新会断开连接**：点「重启并更新」时若正在连接，VPN 会断，提示条必须写明。启动时自动安装那一刻还没有连接，不涉及此代价——这也是允许启动自动安装的前提。
- **整包下载**：Tauri 默认整包更新，不做差分；体积见上条实测，需在清单与日志里控制频率。
- **旧版本兼容**：清单里的 URL 必须长期可用；不要覆盖旧版本资产。
  - 例外只在 dev 验收：2026-11-29 用 `gh release upload --clobber` 覆盖过同一个 dev 版本（该版本只装在验收机上，坏包从未被他人下载）。**prod 不得这么做**——覆盖后签名与清单会和用户已下载的包不一致。
