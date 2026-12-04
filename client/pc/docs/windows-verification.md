# veyl-cli · Windows 真机验证清单

> 状态：**已实现，未验证**。Windows 侧的全部代码至今只在 macOS 上做过类型检查
> （`scripts/check-windows.sh` + `pwsh` 解析检查），一次都没在 Windows 上运行过。
> 这份清单是拿到真机后要逐条过的账，不要把它读成「已完成」。

## 当前实现状态（2026-12-03）

Windows TUN 的**安装侧**刚刚补到位，一条真机证据都没有。这一段是给拿到机器的人用的：先验这些，再往下走。

| 已实现 | 位置 | 拿到机器先验什么 |
|---|---|---|
| `veyl-cli-service --install` / `--uninstall` | `src-tauri\src\bin\veyl-cli-service\{main,install}.rs` | 退出码与 UAC 两种形态（同意式 / 凭据式）；服务是否按 LocalSystem + 自动启动注册并起来；`%ProgramData%\veyl-cli` 的 ACL 是否真的只剩 SYSTEM/Administrators 可写 |
| 客户端哈希钉住值 | 同上，写 `%ProgramData%\veyl-cli\state\client.sha256` | 装完文件内容是不是 `v1 <veyl-cli.exe 的 sha256>`；换一个构建产物来连是否被拒；重新构建 App 后不重装服务是否如预期被拒 |
| dev 装/卸脚本改为薄封装 | `scripts\windows\dev-install-service.ps1`、`dev-uninstall-service.ps1` | 装完能否连 TUN（含运行时是否就位）；卸载后服务、安装目录、数据目录是否都没了；带代理租约时卸载脚本是否拒绝继续 |
| 规则投放 | `veyl-cli-service --install` 从 sidecar 旁的 `resources\rules` 校验并解包投放；开发安装（`target\debug` 旁没有 resources）仍由 `dev-install-service.ps1` 投放 | 带 `rule_set` 的 TUN 配置在 dev 与正式安装下都能连；`%ProgramData%\veyl-cli\rules\` 下能看到平铺的 `<id>.srs` |

**上面这些结论目前只到「编译期 + 语法解析」**：`scripts/check-windows.sh` 做的是交叉编译与 PowerShell 语法解析，而语法解析查不出参数名写错、未定义变量、类型不匹配（见 S5）。拿到机器之前，任何「已修好」的说法都只是代码层推理。

建议顺序：§0 前提（含确认下面那几个日志路径真的落在表里写的地址）→ §1 构建与安装 → 上表前两行（`--install` 与钉住值）→ 再往后走 Proxy 与 TUN。

日志位置（排障先看这几份）：

**应用自 2026-12-03 起没有查看日志的界面**——设置页的日志区与连接失败处的「查看日志」入口都已去掉（`client/pc/src` 里已无日志视图，命令层也没有读日志的入口），只剩下面这些路径。排障时按这里去找文件，不要在界面里找入口。

| 来源 | 路径 |
|---|---|
| 应用日志 | `%APPDATA%\io.github.aiwithblockchain.veyl.cli\logs\app-YYYY-MM-DD.log` |
| 特权服务 | `%ProgramData%\veyl-cli\logs\service.log` |
| 随包内核（TUN） | `%ProgramData%\veyl-cli\logs\sing-box.log`（含节点地址与连接目标，勿外发） |
| 代理看门狗 | `%USERPROFILE%\.veyl-cli\logs\proxy-guard.log` |
| 随包内核（Proxy 模式） | `%APPDATA%\io.github.aiwithblockchain.veyl.cli\logs\sing-box-proxy.log` |

> 上表由源码与 Tauri 文档推得，**未在真机上核对过**：应用日志与 Proxy 模式内核挂在
> `app_data_dir()` 下（Windows 上 = `%APPDATA%\<bundle id>`，见 `tauri-2.12.7/src/path/desktop.rs:251`；
> 本项目 `identifier` 是 `io.github.aiwithblockchain.veyl.cli`，`logging.rs` 与
> `proxy_runtime.rs:86` 都取它）；服务与 TUN 内核取自 `%ProgramData%\<install_dir_name>`；
> 看门狗取自 `%USERPROFILE%\.veyl-cli`（看门狗不链 Tauri，只认这个路径）。拿到机器第一件事
> 就是确认这几个文件确实落在这些位置。

## 0. 前提

- Windows 10/11 x64，node/npm、cargo（MSVC）。
- 第一次在新机器上跑：`cd client\pc; npm install`。
- 服务与看门狗都要随包，且**看门狗必须和 App 同级**——detached 起来的路径取自
  `current_exe()` 的目录，找不到就只在日志里留一行。

## 1. 构建与安装（开发路径）

普通用户 PowerShell，一键 TUN 开发（构建 → 同步服务，需要时一次 UAC → 前台启动）：

```powershell
powershell -ExecutionPolicy Bypass -File client\pc\scripts\dev-tun.ps1
```

可选 `-Detach` / `-NoOpen` / `-KillExisting` / `-SkipService` / `-ReinstallService`。
脚本会先跑 `dev.ps1 -NoOpen` 构建，再比较服务二进制、随包运行时与客户端哈希 pin；
都最新时跳过 UAC，否则提权调用 `dev-install-service.ps1` 重装并重新钉住。

只跑代理模式或手动分步：

```powershell
powershell -ExecutionPolicy Bypass -File client\pc\scripts\dev.ps1
```

它会：抓取 `sing-box.exe` + `wintun.dll`（缺什么补什么，产物进
`client\pc\src-tauri\resources\runtime\`）→ 构建 App、`veyl-cli-service`、`veyl-cli-proxy-guard`
→ 把运行时放到 App 可执行文件同级的 `runtime\` → 启动。

TUN 还要装服务（一次即可；`--install` / `--uninstall` 在非提权调用下会自己弹
UAC 重新拉起，普通窗口直接跑也行）：

```powershell
powershell -ExecutionPolicy Bypass -File client\pc\scripts\windows\dev-install-service.ps1
```

卸载：`...\scripts\windows\dev-uninstall-service.ps1`（调 `--uninstall` 清服务、安装目录与数据目录，再清代理看门狗、家目录残留与登录兜底）。

装服务这一步走的就是产品路径：`--install` 把同目录 `veyl-cli.exe` 的 SHA-256 钉进
`%ProgramData%\veyl-cli\state\client.sha256`，服务端只放行哈希一致的客户端。

### 重新构建过 App 就要重装服务

通道鉴权不验签名，只比哈希：`--install` 钉住的是那一刻 `veyl-cli.exe` 的字节。服务端
对每个连接流式计算客户端镜像的 SHA-256 并比对，不一致就断开。

所以**重新构建过 `veyl-cli.exe` 之后必须重跑一次 `--install`**，否则 App 报哈希不符、
所有 TUN 连接被拒（Proxy 模式不受影响）。`VEYL_WIN_PUBLISHER` /
`VEYL_WIN_CERT_THUMBPRINTS` / `VEYL_WIN_ALLOW_UNSIGNED_DEV` 已不参与通道鉴权。

## 2. Proxy 模式（不需要服务，先验这条）

| # | 操作 | 判定 |
|---|---|---|
| P1 | 导入一份配置，设成 `Proxy 模式`，连接 | 注册表 `HKCU\...\Internet Settings` 的 `ProxyEnable=1`、`ProxyServer=127.0.0.1:1789x`；浏览器能上网 |
| P2 | 断开 | 两个值恢复成连接前的样子；用户自己配过的代理原样回来 |
| P3 | 连接前手工设一个 PAC（`AutoConfigURL`） | 连接后该值被清掉（否则 PAC 压过手动代理，表现为「显示已连接、流量不走我们」）；断开后原样还回 |
| P4 | 连接后 `taskkill /F /PID <veyl-cli pid>` | **1–3 秒内**注册表被还原；`%USERPROFILE%\.veyl-cli\logs\proxy-guard.log` 里有「处理完成：Restored」 |
| P5 | 上一步之后重启机器 | 下次登录后 `HKCU\...\RunOnce\veyl-cli-proxy-guard` 应当被消费掉（跑完即消失） |
| P6 | 正常断开后再看 `RunOnce` | 条目已删除（不能留着每次登录白跑） |
| P7 | 连接状态下直接重启（不先断开） | 登录后代理被还原，不会一直指着死端口 |

> P4–P7 是整套崩溃兜底的核心承诺。**P4 不过，就等于「崩溃后没网」还留在产品里**，
> 这一条不通过就不要对外说 Windows 的 Proxy 模式可用。

## 3. TUN 模式

| # | 操作 | 判定 |
|---|---|---|
| T0 | 装完服务后直接看布局 | 应用（currentUser 安装）在 `%LOCALAPPDATA%\veyl-cli\`：`veyl-cli.exe`、`veyl-cli-service.exe`、`veyl-cli-proxy-guard.exe`、`runtime\sing-box.exe`、`runtime\wintun.dll`、`resources\rules\veyl-rules-*.tar.zst`；特权服务与运行时副本在 `C:\Program Files\veyl-cli\`（`veyl-cli-service.exe` + `runtime\`）。缺运行时会以 `runtime_missing` 失败，先在这里断掉 |
| T1 | 管理员装完服务后，普通用户 `& "C:\Program Files\veyl-cli\veyl-cli-service.exe" --client status` | 返回 `ok=true`，五个字段齐全 |
| T2 | 连接（TUN 模式） | 网卡出现 Wintun 适配器，带 `198.20.0.1/16` 与 IPv6 ULA `fdfe:7663:6c69::1/64` 两个地址；`Get-NetRoute -InterfaceAlias "<Wintun 适配器>"` 里能看到经 TUN 网关的 v4/v6 默认段（sing-tun 按排除表拆成多段写入，**没有单条 `0.0.0.0/0` 或 `::/0`**）；流量计数非 0 |
| T2b | 连接后访问本地回环（例如本地工具回调 `http://[::1]:<port>`） | 不报 WSAEACCES，请求到达本地监听。纯 IPv4 TUN 时 sing-tun 会给整机 WFP 加 IPv6 block，连 `::1` 一起封——IPv6 ULA 就是为避开这个分支（主客户端 2026-12-03 真机结论） |
| T2c | 连接后访问境外 IPv6 目的地（本机有原生 IPv6 时，`curl -6` 一个公网 v6 站点） | 公网 v6 快速失败（配置里的 `ip_version: 6` → `reject`），既不经节点也不走物理网卡直连；固定排除表内的 v6（内网 ULA、链路本地、回环、组播、NAT64/6to4）直连物理网卡，属预期。断开后 IPv6 恢复 |
| T3 | 访问国内站点 / 境外站点 | 国内直连、境外走节点（与 macOS 同一套探针） |
| T4 | 连接中杀 App | 隧道关闭、无残留 `sing-box.exe`；DNS 与路由还原后网络可用 |
| T5 | 与主客户端同时开 | 服务名、管道名、安装目录、TUN 网段都不冲突（`VeylCliService` vs `VeylService`） |
| T6 | 崩溃后重启机器 | 下次连接能自愈（服务会重建 Wintun 适配器）；没有孤儿 `sing-box.exe` 占着适配器 |

## 4. 已知阻塞（现在就可以预期会失败）

1. **TUN 的规则集：已补齐（正式路径由 `--install` 投放）**。服务从
   `%ProgramData%\veyl-cli\rules\<tag>.srs` 取规则。
   - `veyl-cli-service --install`（NSIS 安装钩子与 dev 脚本都走它）解包 sidecar
     旁的 `resources\rules\veyl-rules-*.tar.zst`：整包 sha256（SOURCE.txt +
     编译期锚点）→ 解压到数据目录内 staging → 逐项核对 manifest 的
     id/路径/字节数/sha256 → 平铺 `<id>.srs` 后原子替换 `rules\`。
   - release 包缺归档或校验失败会**失败关闭**（安装失败并回滚）；dev 安装
     （`target\debug` 旁没有 resources）跳过，由 `dev-install-service.ps1`
     从 `src-tauri\resources\rules` 投放。
   - `SOURCE.txt` 必须与归档同源（`archive_sha256` 对得上）；打包脚本每次都会
     用仓库根的副本覆盖 `client\pc\src-tauri\resources\rules\SOURCE.txt`，覆盖后
     工作区出现改动就提交它。

> 之前列在这里的「release 对端校验变量没注入」与「正式安装包（NSIS）没做」两条，
> 已由 `scripts\release-windows.ps1` 与 `src-tauri\tauri.release-windows.conf.json` 的
> `externalBin` 补齐——见 §5。它们**依然没有在 Windows 上跑过**，真机验收后若通过，
> 才能从这份清单里划掉。

## 5. 打包与发布（NSIS）

正式安装包由 `client\pc\scripts\release-windows.ps1` 产出（在 Windows 上跑）；
对外发布用一键脚本 `client\pc\scripts\release-publish.ps1`（构建 → 打包资产 →
GitHub Release → 官网页面改写，见 README「发布（Windows）」）：

```powershell
# 正式构建：必须注入对端校验策略，且必须能签名（VEYL_WIN_SIGN_CMD 或 VEYL_WIN_CERT_THUMBPRINT）
pwsh client\pc\scripts\release-windows.ps1 -Publisher "Veyl" -CertThumbprints <证书指纹>

# 未签名发布构建：release 版 + 不签名（未签名发布版：安装时提示未知发布者，属预期）
pwsh client\pc\scripts\release-windows.ps1 -AllowUnsigned

# 只验证打包流程、要快：debug 版（带控制台窗口），不可分发
pwsh client\pc\scripts\release-windows.ps1 -AllowUnsignedDev

# 只看会做什么，不校验策略/凭据、不构建
pwsh client\pc\scripts\release-windows.ps1 -DryRun
```

产物：`src-tauri\target\x86_64-pc-windows-msvc\<debug|release>\bundle\nsis\veyl-cli_<版本>_x64-setup.exe`。

脚本按顺序做六件事（与脚本里的 `[1/6]`…`[6/6]` 一一对应），每一步都是坑，别绕过：

1. **先准备随包运行时与规则归档**（`resources\runtime\`、`resources\rules\*.tar.zst`
   都被 gitignore）。规则归档缺了**不报错**，只在运行时表现为 `rule_set_missing`。
2. **先构建 `veyl-cli-service` 与 `veyl-cli-proxy-guard`**（照 `release-dmg.sh` 的顺序）。
3. **暂存成 `src-tauri\binaries\<名字>-x86_64-pc-windows-msvc.exe`，并签两个 sidecar**。
   服务与看门狗走 `bundle.externalBin`（不是 resources 映射）：装完它们落在 **App 同级的
   安装根**，而看门狗的 `guard_binary()` 取的正是 `current_exe()` 的目录，必须同级。
   打包阶段找不到会直接报 `... does not exist`。
   `externalBin` 写在**单独的** `src-tauri\tauri.release-windows.conf.json`，由脚本用
   `--config` 合进来，**不放进** `tauri.windows.conf.json`：tauri-build 在每次 cargo
   编译（包括 `cargo check` / `cargo test`）时都会按当前目标三元组校验 externalBin
   是否存在，放进平台配置会让 Windows 上所有 cargo 命令都因缺那两个文件而失败。
   **sidecar 的签名就在这一步、早于 [4]**：sidecar 有两个可能的来源——`binaries\` 的
   暂存副本，与 tauri-build 在 [4] 里 `copy_binaries` 拷出的「去三元组后缀」副本；
   先签暂存副本，拷出来的那份就必然也已签名，于是这个不变式不再依赖「bundler 读哪份」
   这个读不到证据的行为。
   （签名会改 `binaries\` 里 sidecar 的 mtime，tauri-build 对它 `rerun-if-changed`，
   所以接下来那次 cargo build 会多跑一次 build.rs——一次重编译，无害。）
4. **构建未打包的 App**：`tauri build --no-bundle`（策略已在编译前注入，见下）。
5. **签 App**：`veyl-cli.exe`（`target\<三元组>\<profile>\`）。**必须在 [6] 之前**——
   安装器里的 exe 是打包那一刻的字节，事后签安装器不会改变里面已嵌入的 exe，
   顺序反了只会得到「脚本成功、装上连不上」的包。
6. **打包与签安装器**：`npm run tauri -- bundle --bundles nsis --target <三元组>
   --config src-tauri/tauri.release-windows.conf.json`，再签 `*-setup.exe`；签失败会
   把未签名的安装器删掉，避免被误当正式产物取走。`tauri bundle` 只跑
   `beforeBundleCommand`（help 原文「already built by `tauri build`」），**不重编译**，
   所以 [3]/[5] 的签名不会被冲掉。

- **注入对端校验策略**（编译期，贯穿 [2]–[4]）：`VEYL_WIN_PUBLISHER` /
  `VEYL_WIN_CERT_THUMBPRINTS`。服务把策略编进二进制，构建之后再设无效。
- 签名凭据：`VEYL_WIN_SIGN_CMD`（云 HSM）或 `VEYL_WIN_CERT_THUMBPRINT`（本地证书），
  工具是主客户端 `scripts\packaging\lib\sign-windows.ps1`。正式构建缺凭据在构建前就
  失败；`-AllowUnsignedDev` 走 debug 放行、全程不签名。服务实际核验的是连上管道的
  客户端（`veyl-cli.exe`）；sidecar 一起签是为整包一致、分发信誉 / SmartScreen，
  以及将来若加核验不用回头补。

安装后布局（对应 §3 的 T0）：

```
%LOCALAPPDATA%\veyl-cli\                ← App（installMode=currentUser，装文件不弹 UAC）
  veyl-cli.exe
  veyl-cli-service.exe                  ← externalBin
  veyl-cli-proxy-guard.exe              ← externalBin，必须与 App 同级
  runtime\sing-box.exe
  runtime\wintun.dll
  resources\rules\veyl-rules-*.tar.zst
C:\Program Files\veyl-cli\              ← `--install` 特权服务自己铺的目录
  veyl-cli-service.exe
  runtime\sing-box.exe
  runtime\wintun.dll
```

> 服务注册走 `veyl-cli-service.exe --install`，由 NSIS 安装钩子
> （`src-tauri\windows\installer-hooks.nsh`）在文件就位后调用；`--install`
> 在非提权调用下自己弹一次 UAC 提权（`--elevated` 防递归）：钉住
> `<安装根>\veyl-cli.exe` 的 SHA-256、投放运行时与规则、注册 LocalSystem
> 服务并启动。钩子先给一句「马上会弹 UAC」的预告，用户点取消就不装；授权
> 取消或安装失败时用「重试/取消」循环，用户回来后可原地重试。取消授权时
> 安装本身完成，但 TUN 不可用。卸载钩子在删文件前调用 `--uninstall`
> （服务自提权）清理服务、Wintun 适配器、系统代理与 `%ProgramFiles%\veyl-cli`、
> `%ProgramData%\veyl-cli`；已知限制见钩子文件头（静默卸载跳过服务清理；
> 代理租约不还原）。

真机验收打包时的建议顺序（成本从低到高，前一步过了再走下一步）：

1. `-AllowUnsignedDev` 先跑一遍完整脚本：不签名，但走同一套 `[1]`–`[6]`，能一次验掉
   externalBin 落点、`tauri bundle` 是否真的不重编译、NSIS 产物路径与安装后布局。
   验「不重编译」的办法：`[5]` 后记下 App exe 的 SHA256（或 `Get-AuthenticodeSignature`），
   `[6]` 后再比一次——没变就说明 `tauri bundle` 确实没重链、签名不会被冲掉。
2. 再跑带策略与凭据的正式构建。
3. 对 `<安装根>\veyl-cli.exe`、`veyl-cli-service.exe`、`veyl-cli-proxy-guard.exe` 与
   安装器 `*-setup.exe` 各跑一次 `Get-AuthenticodeSignature`，应当都是 `Valid`——
   这也顺带回答「bundler 读的是不是你签的那份 sidecar」。
4. `& "<安装根>\veyl-cli-service.exe" --client status` 返回 `ok=true`：这一步同时验
   管道名、服务名与签名策略。

## 6. 记录

每条结果写清：命令、期望、实际、日志位置。失败先看
`%ProgramData%\veyl-cli\logs\service.log`、`%USERPROFILE%\.veyl-cli\logs\proxy-guard.log`
与 `sing-box-proxy.log`；服务层面的问题看 `sc.exe query VeylCliService` 与事件查看器。
