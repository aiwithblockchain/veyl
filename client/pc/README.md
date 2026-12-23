# veyl-cli（`client/pc`）

Veyl 的轻量级 PC 客户端：只做「导入配置 → 连节点 → 建隧道」。无登录、无支付、无创建节点、无 AI。

需求与技术设计见 [`../../docs/design/client-apps/requirements.md`](../../docs/design/client-apps/requirements.md) 与 [`../../docs/design/client-apps/design.md`](../../docs/design/client-apps/design.md)。

## 当前状态

macOS 的功能已全部就位（逐条验收见 [`docs/macos-verification.md`](docs/macos-verification.md)）。Windows 侧的代码同样就位（系统代理、特权服务、崩溃看门狗、开发与发布脚本），但**还没有在 Windows 机器上跑过**——真机验收项见 [`docs/windows-verification.md`](docs/windows-verification.md)，在跑通之前不要把它当成「已验证」。

这是一个**可独立构建、可独立启动**的 Tauri 2 应用。已实现：

- 独立工程：自己的 `package.json`、`src-tauri`、bundle id（`org.dessage.veyl-cli`；macOS / Windows 分别为 `org.dessage.veyl-cli.macos` / `org.dessage.veyl-cli.windows`）、数据目录；
- 独立的应用图标：母版为 `src-tauri/icons/source/app-icon.png`，各平台尺寸由 `npm run tauri icon` 生成；
- **订阅导入**：粘贴 `https://veyl:<令牌>@主机/v1/mobile/profile` 或选本地 sing-box JSON；拉取按 §6.2（Basic 认证、10s/20s 超时、512 KiB 上限、不跟随重定向），401/403/429/5xx 映射成同步状态；启动时与运行期每 60 分钟自动刷新（FR-5），失败保留旧配置并标记，令牌失效后停止自动刷新。选中的文件与已经导入过的那份**逐字节相同**、或粘贴的链接与已导入的那条**是同一个订阅**时，先问一句再导（文件按内容比，改动过就不算重复；订阅按「主机 + 令牌」比，结尾多一个斜杠之类的写法差别不算另一条。反过来说，导入时逐条读钥匙串去比对太慢、还可能弹系统授权框，所以走的是指纹文件）；
- **配置装配**：按技术设计 §3.2 只改 `inbounds` / `experimental` / `log`，其余字段原样保留；结构校验 + 有内核时跑 `sing-box check`；
- **持久化**：`profiles.json` 存元数据（不含链接），原始配置与装配预览存 `profiles/<id>/`，均 0600 原子写；令牌进系统钥匙串（debug 默认本地加密文件，可用 `VEYL_CLI_SECRET_BACKEND` 切换）；
- **界面**：配置列表（同名配置会多带一个创建时间来区分）+ 导入弹层 + 配置详情（节点列表、同步状态、重命名 / 编辑信息 / 删除 / 刷新）+ 连接台（主按钮、状态 / 节点 / 计时器、实时上/下行速率、流量范围与接管方式、节点卡与测速）+ 设置页；沿用主客户端的 token 与字号。

- **连接**：随包 sing-box 与规则归档、特权组件（macOS 是 helper + LaunchDaemon，Windows 是 LocalSystem 服务 + 命名管道）、连接 / 断开 / 就绪判定 / 状态与计时器、节点热切；连 TUN 时若系统没放行后台助手（「登录项与扩展」里的开关没打开），弹一个引导框直接把人送到系统设置——**启动时、切到 Tun 模式时、连接失败时**三个入口都对齐主客户端，且**不给重试按钮**（开关没打开之前重试还是同一个结果）；只有「压根没装」才照旧报错，免得指错路；
- **接管方式**：`Tun 模式`（macOS 由 helper 建 utun；Windows 由随包内核用服务投放的 `wintun.dll` 建 Wintun 适配器，服务在启动前负责清掉残留与幽灵设备，让那次创建能成功）与 `Proxy 模式`（以当前用户跑随包内核，设置系统代理）；Proxy 模式带备份、退出还原与崩溃看门狗（`veyl-cli-proxy-guard`；macOS 由用户级 LaunchAgent `com.veyl.cli.proxyguard` 拉起，Windows 是 App 起的 detached 进程加一条登录 RunOnce 兜底），与主客户端互不抢系统代理；
- **流量范围**：`智能`（服务端分流）与 `全局`（所有流量走当前节点），已连接时用 Clash API 热切、不断流；
- **节点测速**：随时可测——连接中用现有内核，未连接时临时起一个只带控制口的随包内核（mixed 回环 + Clash API，测完即停）；一次测完所有节点，显示毫秒数或失败（`GET /proxies/{tag}/delay`，4 路并发）；
- **实时速率**：连接中 hero 显示 ↑/↓（轮询 Clash `/connections`，2 秒采样、差值算速率）；
- **菜单栏常驻与后台运行**：关窗只隐藏、托盘菜单（显示 / 连接 / 断开 / 退出）、托盘图标跟随连接状态、再次启动会唤回已有窗口（隐藏后从菜单栏「显示主界面」唤回）；显式退出前先拆隧道；
- **设置页**：开机自启（macOS 用包内 agent `com.veyl.cli.autostart`，经 SMAppService 注册；登录拉起时注入 `VEYL_CLI_AUTOSTART=1` 保持窗口隐藏，迁移期兼容旧 `--autostart`；Windows 写 `HKCU\...\Run`；默认关）、启动时自动连接（FR-9，默认关）、连接（Proxy 模式连上后给出本机代理地址，可就地复制；没拿到地址时整段不出现）、关于（版本、标识）；
- macOS 的 `dev.sh` / `release-dmg.sh` 会把 helper 与代理看门狗（都进 `Contents/MacOS/`）、`Contents/Library/LaunchDaemons/com.veyl.cli.helper.plist`、`Contents/Library/LaunchAgents/com.veyl.cli.proxyguard.plist` 与 `com.veyl.cli.autostart.plist`、`Contents/Resources/runtime/sing-box` 与规则装进包，并按「嵌套 Mach-O → .app」签名。

**TUN 需要真实签名证书**：SMAppService 只认签名 `.app`；helper 验对端签名，随包 runtime 也必须由同一 Team 签过。脚本先按证书主体的 OU 找同 Team（默认 Team `2XYK8RBB6M`）的 `Developer ID Application`，没有才退到同 Team 的其它证书（如 Apple Development）；一个都没有才退回 ad-hoc——那种构建能看界面，但连不上。

**Proxy 模式与主客户端共存**：系统代理同一时刻只能有一个主人。启用前的判定有三种：指向 **7890–7899**（主客户端或本机另一个代理）→ 拒绝并提示；指向 **17890–17899 的残留、且没有租约**（本客户端上次没清干净）→ **先清掉再继续**，不会卡在一个永久连不上的状态里；租约正被**另一个存活的 veyl-cli** 持有 → 拒绝。普通公司代理会被捕获并在断开时原样还原；自动代理配置（PAC）也会在连接期间临时关掉、断开照备份还回（PAC 压过手动代理，留着它写进去的端点等于没写）。混合端口固定段 17890–17899，与主客户端错开。

**范围说明**：`client/docs/client-apps.md` §4.4 原本把「测速、流量统计」列为不做；按产品要求现已补上节点延迟测试与连接中的实时速率显示。

**尚待完成**：

- **Windows 真机验收**：代码就位，但一次都没在 Windows 上跑过，逐条验收项见 [`docs/windows-verification.md`](docs/windows-verification.md)；
- **Windows 安装包**：`veyl-cli-service --install` 已会投放随包运行时与规则归档，NSIS 安装钩子会注册服务并在卸载时清理；打包脚本与真机安装流程仍待验收（清单 §5）；
- **可分发的 macOS 安装包**：`release-dmg.sh` 的流程已真机跑通（2026-12-04，1.0.5：DMG 与两个分架构更新包全部公证 Accepted）；签名要 Developer ID Application，公证要 `VEYL_CLI_NOTARY_PROFILE`。本机两样都有（Team `2XYK8RBB6M`），`dev.sh` 默认就会挑 Developer ID；没有证书的机器只能 ad-hoc，产物不可分发。

日志只写盘，应用里没有查看入口——设置页的日志区与连接失败处的「查看日志」都已去掉（2026-12-03），要看就直接开文件。应用日志在数据目录的 `logs/app-YYYY-MM-DD.log`（按天、2 MiB 轮转、保留 7 天），只记事件与状态，不写订阅链接、令牌或节点地址。
助手与内核日志另存于 `~/.veyl-cli/helper-logs/`（`sing-box.log` 按 5 MiB 轮转、保留 1 份）：**内核日志会包含节点服务器地址与连接目标**，仅用于本机排障，外发前请自行确认。

## 前置

- Node.js（`^22.22.2 || ^24.15.0 || >=26.0.0`）
- Rust 1.77+
- macOS 13+（SMAppService）、Xcode Command Line Tools；Windows：MSVC 工具链
- 首次使用先安装依赖：

```bash
cd client/pc && npm install
```

## 脚本

### 开发（macOS）

```bash
bash client/pc/scripts/dev.sh
```

构建 debug `.app` → 安装到 `/Applications` → 前台启动。可选 `--detach` / `--no-open` / `--kill-existing`。

- 签名身份先按证书主体的 OU 找同 Team（默认 Team `2XYK8RBB6M`）的 `Developer ID Application`，没有才退到同 Team 的其它证书（如 Apple Development）；都没有才退回 ad-hoc——那种构建 TUN 连不上。可用 `VEYL_CLI_SIGN_IDENTITY` 指定。
- 日志：`client/pc/build/logs/dev-<时间戳>.log`（里面是 **App 自己的输出**，不是构建日志）。
- 安装目录可用 `VEYL_CLI_INSTALL_DIR` 覆盖。
- **一次只能跑一个构建**：`dev.sh` 与 `release-dmg.sh` 共用一把锁（`build/build.lock`，目录 + PID，见 `scripts/lib/build-lock.sh`）。两者共用 `target/` 又各自往 bundle 目录里组装 `.app`，同时跑时后一个会失败，而且失败得很没道理（`install` 报 `rename: … No such file or directory`，因为目标目录正被另一个进程整个换掉）。持有者进程不在了就自动接管，所以 `kill -9` 不会留下死锁；`release-dmg.sh` 在签名完 DMG 后就放开——之后只剩公证，它不碰这些目录。
- **改了 helper 代码不会立刻生效**：构建只替换包内二进制，launchd 里已加载的 helper 仍跑旧映像。App 启动后由与主 App 相同的 `HelperUpdater` 检查：包内 helper 的 cdhash 与运行中的不一致时，若 TUN 正在跑就等断开 5 秒后静默换新，**不打断连接**。连接前也会再检查一次：旧 helper 不支持静默换新时会请求一次管理员授权把它换新，换不了则本次连接失败，不会用旧 helper 接管流量。要立刻生效可手工 `sudo launchctl kickstart -k system/com.veyl.cli.helper`（会断开当前隧道）。

### 开发（Windows）

一键 TUN 开发：构建 → 同步特权服务（需要时弹一次 UAC）→ 前台启动：

```powershell
powershell -ExecutionPolicy Bypass -File client\pc\scripts\dev-tun.ps1
```

可选 `-Detach` / `-NoOpen` / `-KillExisting` / `-SkipService` / `-ReinstallService`。
服务与客户端哈希都已最新时跳过 UAC；只测 Proxy 模式加 `-SkipService`。

只跑代理模式、不需要服务：

```powershell
powershell -ExecutionPolicy Bypass -File client\pc\scripts\dev.ps1
```

构建 debug 版 → 前台启动。可选 `-Detach` / `-NoOpen` / `-KillExisting`。

会顺手备好随包运行时与规则归档（`sing-box.exe` + `wintun.dll` + `veyl-rules-*.tar.zst`；运行时必须在构建**之前**就位——`build.rs` 要算它们的哈希编进二进制），并把运行时放到 App 可执行文件同级。

TUN 服务也可以手动装（管理员 PowerShell）：

```powershell
powershell -ExecutionPolicy Bypass -File client\pc\scripts\windows\dev-install-service.ps1
```

它调 `veyl-cli-service.exe --install`，会把同目录开发版 `veyl-cli.exe` 的 SHA-256 钉进
`%ProgramData%\veyl-cli\state\client.sha256`——服务端只放行哈希一致的客户端，所以
**重新构建过 App 之后要再装一次**（`dev-tun.ps1` 会自动判断并重装）。

### 发布 DMG（macOS）

```bash
bash client/pc/scripts/release-dmg.sh
```

默认 universal（arm64 + x86_64）；本机没装 x86_64 target 时加 `--current-arch`。

- 自动挑 `Developer ID Application` 证书；本机没有就报错并提示加 `--skip-notarize`——那条路走 ad-hoc 签名、跳过公证，产物只能本机运行、不可分发。
- 公证需要 `VEYL_CLI_NOTARY_PROFILE`。
- 产物：`client/pc/build/packages/veyl-cli-<version>.dmg`。

### 发布（Windows）

一键发布（推荐；版本号自动从 `package.json` 读取并校验三处一致）：

```powershell
# 构建 → 打包资产 → 创建草稿 GitHub Release（标签 veyl-cli-v<版本>）
pwsh client\pc\scripts\release-publish.ps1

# 到 GitHub 点 Publish 之后，改写官网中英两页的 veyl-cli 下载卡片（macOS + Windows）
pwsh client\pc\scripts\release-publish.ps1 -SiteOnly

# 或者直接公开 release 并立即改写页面（完整一键）
pwsh client\pc\scripts\release-publish.ps1 -Publish
```

资产落在 `build\packages\`（exe / zip / SHA256SUMS / release notes），页面改写由
`scripts\release\update-site-veyl-cli.mjs` 完成（同时维护标记块
`<!-- veyl-cli-release:start --> … end` 内的 macOS 与 Windows 两张下载卡片，幂等、
版本号与产物不符时失败关闭）。脚本写盘前会通过 `gh release view` 校验 GitHub Release
已公开且资产里已有 `veyl-cli-<version>.dmg`（本机只需有 Windows zip，macOS DMG 直链
按版本号生成，不要求本机存在 DMG）；Windows 先发时等 macOS 侧上传 DMG 并公开 release
后，再跑 `-SiteOnly` 或重跑脚本，否则 fail-closed 不写页面。
两页 veyl-cli 的 DMG / ZIP SHA-256 fineprint 在标记块外，脚本不会更新，发版时仍需人工同步。
页面改完后按脚本打印的命令提交推送，再 `cd cloudflare/edge && npm run deploy`。

只打安装包、不发布：

```powershell
pwsh client\pc\scripts\release-windows.ps1 -AllowUnsigned
```

未签名发布是当前对外发布的形态（产品决定不发售代码签名证书）：安装时
SmartScreen/UAC 会提示「未知发布者」，属预期；功能与签名版一致——通道鉴权是
安装时哈希钉住，与 Authenticode 无关。普通用户 PowerShell 即可；`-DryRun`
只打印计划、不构建。

有签名环境时用 `-Publisher "Veyl" -CertThumbprints <指纹>`（签名凭据另设
`VEYL_WIN_SIGN_CMD` 或 `VEYL_WIN_CERT_THUMBPRINT`）。`VEYL_WIN_PUBLISHER` /
`VEYL_WIN_CERT_THUMBPRINTS` 只保留给 W6 的 Authenticode 备用实现，不参与放行。
`-AllowUnsignedDev` 是 debug 版，只验证打包流程（带控制台窗口），不可分发。

- 顺序是两段式（照主客户端 `build-msi.ps1`）：准备运行时与规则 → 构建服务与看门狗 → 暂存并签 sidecar → 构建未打包的 App → 签 App → 打 NSIS → 签安装器。**签名必须在打包之前**：安装器里的 exe 是打包那一刻的字节，事后签安装器改不了它们。
- 打包后断言 `installer.nsi` 里每个 sidecar 恰好一条 `File` 且来自 `binaries\` 暂存（防止 tauri 把 cargo 产物重复打进包）。
- 产物：`client\pc\src-tauri\target\x86_64-pc-windows-msvc\release\bundle\nsis\veyl-cli_<版本>_x64-setup.exe`。

## 目录

```
client/pc/
  src/                      React 界面（配置列表、连接台、设置）
  src-tauri/                Tauri 工程
    capabilities/           窗口权限（core:default + dialog:default，文件选择器用后者；clipboard-manager 只开 allow-write-text，写文本不给读）
    icons/                  应用图标（source/ 为母版）
    src/bin/                特权 helper、代理看门狗、Windows 服务（实现都在 crates/veyl-tun，这里只是注入身份的壳）
    tauri.windows.conf.json Windows 专属打包（把随包运行时落到 App 同级）
    tauri.release-windows.conf.json  只在发布时合进来（externalBin）
  docs/macos-verification.md        macOS 真机验收清单
  docs/windows-verification.md      Windows 真机验收清单
  scripts/dev.sh            macOS 开发包
  scripts/dev.ps1           Windows 开发包
  scripts/lib/tun-macos.sh  macOS 打包共用步骤（helper / 看门狗 / runtime / 规则 / 签名）
  scripts/release-dmg.sh    macOS DMG
  scripts/release-windows.ps1  Windows NSIS
  scripts/windows/          Windows 装 / 卸特权服务（管理员）
  scripts/check-windows.sh  在 macOS 上做 Windows 侧的类型检查与 .ps1 解析检查
  build/                    脚本产物（日志、DMG；已被 .gitignore 忽略）
```

开发端口是 **1440**（主客户端是 1430），两个 dev server 可以同时开。

## 交接边界

1. **M0（先做，动主客户端）**：按技术设计 §2.2 抽取 `crates/veyl-tun`，参数化 §2.3 的标识符；主客户端行为不变。
2. **M1（本目录）**：
   - 订阅拉取与存储（技术设计 §6.2 / §6.3）；
   - 装配规则（§3.2）：保留 `outbounds` / `dns` / `route` / `http_clients`，重写 `inbounds`，注入自己的 `clash_api`；
   - 连接流程（§3.3）与失败处理（§8）；
   - 菜单栏常驻、关窗后台运行与显式退出（§3.4）；
   - 开机自启（§3.4）。
3. M0 与 M1 都已完成：`crates/veyl-tun` 已抽出并由两个 APP（以及 Windows 的特权服务）共用，脚本里原先标注的 `TODO(TUN)` 都已补完。

## 注意

- 本目录是独立应用：不要从仓库根目录的 `src/`、`src-tauri/` 直接 import；共享只通过仓库内 crate 与复制静态资源。
- **Windows 发布脚本已提供但未验证**：`release-windows.ps1` 与 `tauri.release-windows.conf.json` 都只在本机做过脚本解析与交叉编译检查，NSIS 打包、Authenticode 校验、安装后布局一次都没在 Windows 上跑过。
- `node_modules/`、`dist/`、`src-tauri/target/`、`build/` 都不入库。
- 验证到哪一步：macOS 上 `dev.sh` 的「构建 / 签名 / 安装 / 启动」冒烟在本机复跑通过（装入了 helper / 代理看门狗 / LaunchDaemon / 随包运行时，签名校验通过）；单元测试 `cargo test --lib` 213 条全绿、`cargo check --all-targets` 零告警。`release-dmg.sh` 的**两条路**都在 2026-12-02 重新跑通（`--current-arch` 出 76 MB、universal 出 84 MB，挂载逐项核对过包内布局）。**Windows 侧只有脚本解析与交叉编译检查，没有任何真机证据**——那笔账在 [`docs/windows-verification.md`](docs/windows-verification.md)。首次构建如遇依赖版本问题，只改本目录的 `Cargo.toml` / `package.json`，不要改动主客户端。
