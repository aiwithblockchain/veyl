# Windows 交接：现状、缺口与验证路径

> 日期：2026-11-19
> 面向：接手 Windows 实现的工程师
> 先读：`docs/windows-tun.md`（为什么这么设计）、`docs/windows-tun-w0-w2-handover.md`（服务/管道/认证的验证清单）、`docs/windows-tun-w3-handover.md`（TUN 竖切的验证清单）、`docs/tun-privilege-implementation-plan.md` §阶段 W
> 本文只讲**现在处于什么状态、还缺什么、怎么验证**，不重复那几份文档的步骤。

---

## 0. 一句话

**Windows 的代码写到 W3（服务 + 命名管道 + 对端认证 + TUN 竖切 + 平台配置差异），全部已进 `main`；但这套代码从未在 Windows 上运行过一条命令。** 当前最大的风险不是「还缺多少功能」，而是「第一次真机跑起来会怎样，我们不知道」。

---

## 1. 代码现状（都已提交，可查）

| 模块 | 位置 | 状态 |
|---|---|---|
| 平台门控 | `src-tauri/Cargo.toml` 的 `[[bin]]` 门控、`tun/session.rs`、`tun/backend.rs` | 完成 |
| 常驻服务 | `src-tauri/src/bin/veyl-service/` | 代码完成，未运行 |
| 命名管道 / 帧 / ACL | `tun/windows/pipe.rs`、`ipc.rs`、`acl.rs` | 代码完成，未运行 |
| 对端认证 | `tun/windows/peer.rs`（PID → 句柄 → 镜像 SHA-256 与安装时钉住值比对；2026-12-02 起取代 `WinVerifyTrust`，见 §9.1） | 代码完成，只用自签证书试过静态逻辑，未真机 |
| TUN 竖切 | `tun/windows/backend.rs`、`runtime.rs`、`process.rs`、`scm.rs` | 代码完成，未运行 |
| 平台配置差异 | `config/builder.rs`（`198.18.0.1/15`、排除段校验、`strict_route`、`gvisor`、`ipv4_only`） | 完成 |
| 代理模式 | `src-tauri/src/proxy/windows.rs`、`backup.rs`、`netcfg.rs` | 已存在，CI 有类型检查 |
| 开发脚本 | `scripts/windows/dev-install-service.ps1`、`dev-uninstall-service.ps1`、`dev-sign.ps1`、`dev-squat-pipe.ps1` | 开发用，不是安装器 |
| 运行时抓取 | `scripts/runtime/fetch-runtime.mjs` | 支持 windows x64（sing-box.exe + wintun.dll），无 arm64 |

**注意：`main` 目前领先 `origin/main` 8 个提交，CI 没跑过这批。** 下一个人接手前先推一次，让 `windows-latest` 至少把 `cargo check --all-targets` 跑一遍——那是当前唯一能廉价发现「Windows 目标编不过」的手段。

本地交叉编译**不要试**：`cargo check --target x86_64-pc-windows-msvc` 在 macOS 上会卡在 `aws-lc-sys` 的 C 依赖（缺 `windows.h`），这不是代码问题，是工具链没有 Windows SDK。要验只能靠 CI 或真机。

---

## 2. 从未验证的部分（优先级最高）

`docs/windows-tun-w3-handover.md` §6 已经列出这些，这里只强调顺序：

1. **服务安装与启动**（`dev-install-service.ps1` → `sc query`）。这是所有后续步骤的前提。
2. **管道与对端认证**：非管理员客户端能连上；镜像哈希与钉住值不一致的客户端被拒（2026-12-02 起判据为哈希，见 §9.1）；抢占管道快速失败。
3. **TUN 竖切**：服务 staging `sing-box.exe` + `wintun.dll` → 拉起 → 界面（普通用户）连上 → 出口 IP 改变 → 断开无残留。
4. **`strict_route` 与其它 VPN / 安全软件共存**：这是最容易在真机上翻车的一条，翻车了先记录现象，不要当场改设计。

---

## 3. 还没做的功能（按影响排序）

### P0 · 不做就用不起来

1. **规则集没有 staging 到 `%ProgramData%\Veyl\rules\*.srs`。**
   服务只从那里读；当前开发安装下，任何引用 `rule_set` 的配置都会返回 `rule_set_missing`。W5 安装器负责投放，但可以先用手工拷贝验证链路。

2. **`tun::collect()` 在 Windows 上返回空**（`tun/mod.rs:574`）。
   后果：界面和 AI 判不出 TUN 是否真的接管（`tun_device_up` / `tun_default_route` 恒为 `null`），分流切换回复里带 `runtime_state=tun_unknown`。要做适配器枚举（`GetAdaptersAddresses`）+ 默认路由判定。这不是体验问题，是「我们不知道连接成没成」。

3. **没有安装器（W5）。**
   现有 `scripts/windows/*.ps1` 是开发脚本，不是产品安装流程。目标是：per-user 应用安装器（NSIS `currentUser`，不弹 UAC）+ **首次需要 TUN 时才提权**安装服务；卸载要停服务、删适配器、清代理/DNS、删目录。

4. **没有签名（W6）。**
   Authenticode + 时间戳，服务、提权安装器、主程序、安装包都要签。**Windows 代码签名证书仍未确认**，这是外部依赖，只阻塞分发，不阻塞实现。

### P1 · 会让用户困惑或偶发失败

5. **首次授权体验仍是 macOS 的说法。**
   `src/components/HelperPermissionDialog.tsx`、`TunHelper.tsx`、`agent/bridge.ts` 里的文案是「系统设置 › 通用 › 登录项与扩展」。Windows 上这套流程不存在，需要换成 UAC / 服务安装的说法与动作。这是**界面必须分平台**的地方，不是纯文案。

6. **`ipv4_only` 同时作用于节点域名解析。**
   IPv6-only 节点在 TUN 模式下解析不到。遇到时记录现象，不要自行改回 `prefer_ipv4`——那会让 AAAA 绕开隧道。

7. **Wintun 适配器清理**：`stop` 走 `TerminateProcess`，不保证删除虚拟网卡；卸载器要兜底。

8. **临时端口竞态**：pick → check → spawn 之间仍有窗口（已加 spawn 前再确认，不是原子）。

9. **运行时哈希每次 `start` 重算**（约 78 MiB 读盘），慢盘上会计入 30 秒回复预算。

---

## 4. 会咬人的设计取舍（改之前先读）

- **TUN 地址必须与排除段不重叠**：Windows 用 `198.18.0.1/15`，而 macOS 用 `172.19.0.1/30` 且排除段里含 `172.16.0.0/12`。两套地址不能互换。生成阶段与服务端各有一道校验，谁改排除表都要过这两道。
- **`strict_route = true`** 是防泄漏的，代价是与其它 VPN / 安全软件冲突。降级前先有真机证据。
- **`stack = gvisor`**：纯用户态，和系统网络栈共存问题最少，但性能不如 system 栈。别为了性能随手换。
- **对端认证只看钉住哈希、不看客户端路径**（Windows，2026-12-02 起；macOS 仍由 XPC 验签）；两侧读写都有超时。这条不要为了「方便调试」放宽。
- **服务不读任何用户可写路径**（staging 目录固定、文件名按 sha256 命名）。

---

## 5. 怎么验证

1. **CI（廉价、每次推送都跑）**：`.github/workflows/ci.yml` 的 `windows-latest` 会跑 `npm run typecheck`、`npm test`、`cargo test --lib`、`cargo check --all-targets`。它**不能**验证 TUN（Wintun、路由、服务装卸都要真机），但能挡住编译级回归。
2. **真机（唯一能验 TUN 的地方）**：按 W0–W2 / W3 两份 handover 的清单逐条执行，结果写回文档。
3. **日志位置**：服务日志 `%ProgramData%\Veyl\logs\service.log`；应用日志同 macOS（debug 构建在仓库 `logs/`，release 在数据目录）。
4. **常见失败**：服务未注册 → `sc query Veyl`；管道连不上 → 看 ACL 与是否单实例；`runtime_missing` → staging 目录；`rule_set_missing` → P0 第 1 条。

---

## 6. 建议顺序

1. 推 `main`，让 CI 在 `windows-latest` 跑一次，先确认「能编译」。
2. 真机走 W0–W2 清单（服务、管道、认证），把结果写回 `windows-tun-w0-w2-handover.md`。
3. 真机走 W3 清单（TUN 竖切），重点看 `strict_route` 共存与适配器残留。
4. 补 P0-2（`tun::collect()`），让界面和 AI 能判断接管真的成立。
5. 做 W5 安装器 + 规则集投放，再做 W6 签名（等证书）。
6. P1-5（分平台授权文案）可以和 W5 一起做——它们讲的是同一件事。

---

## 7. 交接时请一并转达的三件事

1. **代码作者从未在 Windows 上运行过**，所有「通过标准」都还没有实际结果；不要在报告里写「已验证」。
2. **真机验证由产品负责人执行**，开发侧只提供可复制的命令与判定标准，不远程操作。
3. **签名证书未确认**，它只阻塞分发（W6），不阻塞实现与真机验证。

---

## 8. W5 第一批：服务自装卸（2026-12-02）

`veyl-service.exe` 自己负责安装与卸载服务，安装器与脚本只是调用方。
代码在 `src-tauri/src/bin/veyl-service/install.rs`（Windows 调用）与 `plan.rs`
（参数、路径、幂等与回滚的纯逻辑，macOS 可测）。

### 用法

```
veyl-service --install              # 需要管理员；装好并启动
veyl-service --install --no-start   # 需要管理员；只注册，不启动（开发用）
veyl-service --uninstall            # 需要管理员；停/删服务并清理
```

- `--install`：复制自身到 `%ProgramFiles%\Veyl\veyl-service.exe`（同目录临时文件 +
  `MoveFileEx` 原子替换）；创建并收紧 `%ProgramData%\Veyl`（SDDL 写明所有者为
  Administrators，SYSTEM/Administrators 全控，`logs` 额外给 Users 只读；用 SID，
  不依赖本地化组名）；注册 `VeylService`（LocalSystem、自动启动，恢复策略同旧脚本）。
  已存在则先停、换二进制、再启动；不带 `--no-start` 时无论原本是否在运行，
  装完都必须让服务处于运行状态（界面按退出码判成功，装完仍停着会被反复重试）；
  `--no-start` 才保持停止。失败回滚仍只恢复原本在运行的服务。
- `--uninstall`：停服务 → 删服务 → 清理遗留 sing-box（pid + 镜像核对）→
  等待并尽力删 Wintun 适配器（失败写日志并打印警告，不静默）→
  删服务二进制与空安装目录 → 删 `%ProgramData%\Veyl`（含日志；reparse point 拒绝删除）。
  正常卸载时，卸载钩子先把 `veyl-service.exe` 复制到 `%TEMP%\veyl-service-uninstall.exe`
  再从副本执行 `--uninstall`，`%ProgramFiles%\Veyl` 与二进制通常当次即删；若镜像仍被占用
  （如杀软扫描、服务映像未完全释放），`--uninstall` 仍可能登记重启删除
  （PendingFileRenameOperations）；复制/改名失败退回直接从安装目录运行时同理。

安装/卸载使用 KnownFolder（`FOLDERID_ProgramFiles` / `FOLDERID_ProgramData`），
不读可被提权发起方指定的环境变量。注意：本批 `--install` **不投放** `runtime\`
（sing-box / wintun.dll）与规则集；单独安装后连 TUN 会报 `runtime_missing`，
运行时投放与规则集属于 W5 第二批。

开发脚本 `dev-install-service.ps1`（保留 `-Binary`、`-NoStart`）与
`dev-uninstall-service.ps1` 已改成薄封装，实际动作与产品路径一致。

### 退出码

| 码 | 含义 |
|---|---|
| 0 | 成功（含「本来就没装」的卸载） |
| 1 | 未提权 / 用户取消 UAC |
| 2 | 参数错误 |
| 3 | 安装失败，或卸载时停止/删除服务失败（已按范围回滚/中止） |
| 4 | 卸载时服务已删除，但数据目录或二进制清理失败 |
| 5 | 另一个安装/卸载正在进行（跨进程命名互斥未取到） |

### 真机验证清单（管理员 PowerShell）

1. `veyl-service.exe --install` → 退出码 0；`sc query VeylService` 为 `RUNNING`；
   `(Get-Acl "$env:ProgramData\Veyl").Owner` 是 `BUILTIN\Administrators` 或 `NT AUTHORITY\SYSTEM`。
2. 再跑一次 `--install` → 幂等，仍为 `RUNNING`，二进制时间戳更新；
   先 `Stop-Service VeylService` 再 `--install` → 重新变为 `RUNNING`；
   加 `--no-start` 时保持 `Stopped`。
3. `--uninstall` → 退出码 0；`sc query VeylService` 报服务不存在；
   `%ProgramFiles%\Veyl` 无 `veyl-service.exe`；`%ProgramData%\Veyl` 已删除。
   正常情况下 `%ProgramFiles%\Veyl` 在卸载结束时即消失、无需重启（卸载钩子先从
   `%TEMP%` 副本执行 `--uninstall`）；若镜像仍被占用仍可能登记重启删除
   （PendingFileRenameOperations），复制/改名失败退回直接从安装目录运行时同理。
4. 普通用户运行 `--install` → 退出码 1，提示需要管理员。
5. 连过 TUN 后卸载：任务管理器/设备管理器无残留 Wintun 适配器（`tun0`）。

### 不在本批

应用安装器、首次 TUN 的提权触发与分平台文案（第二批）；NSIS 卸载钩子、
规则集投放与完整残留校验（第三批）。

---

## 9. W5 第三批：安装器与卸载钩子（2026-12-02）

### 产物与路径

- 服务二进制通过 Tauri `externalBin` 分发（配置在 `src-tauri/tauri.windows.conf.json`，
  避免影响 macOS 打包）：
  - 打包前必须暂存：`pwsh scripts\windows\stage-service-sidecar.ps1`
    → 产出 `src-tauri\binaries\veyl-service-x86_64-pc-windows-msvc.exe`；
  - Tauri 打包时去掉三元组，安装到主程序同目录 `veyl-service.exe`
    （`tun_service.rs` 的 release 定位路径；同时保留带三元组后缀的候选，
    以防打包工具改名行为变化）；
  - `scripts/packaging/build-msi.ps1` 已自动调用暂存脚本；直接跑
    `npm run tauri -- build` 前也要先跑一次。
- **发布物统一为 NSIS**：`tauri.windows.conf.json` 显式 `bundle.targets: ["nsis"]`，
  `build-msi.ps1`（文件名保留）与 `release-windows.ps1` 都只产
  `Veyl_<version>_x64-setup.exe` + `.sig`；MSI 不再发布，仅本机调试时手工
  `tauri build --bundles msi`，且明确**不含服务清理**（清理钩子只在 NSIS 生效）。
- NSIS：`src-tauri/tauri.conf.json` 的 `bundle.windows.nsis` 显式
  `installMode: "currentUser"`，`installerHooks: windows/installer-hooks.nsh`。
  产物在 `src-tauri\target\release\bundle\nsis\Veyl_<version>_x64-setup.exe`。
- 安装阶段不装服务、不弹 UAC；首次切到「全部流量」时由应用提权安装
  （`tun_service::install_tun_service`）。

### 卸载行为

顺序由 NSIS 卸载钩子（`src-tauri/windows/installer-hooks.nsh`）与
`veyl-service --uninstall` 共同完成：

1. 钩子先用绝对路径 `$SYSDIR\sc.exe query VeylService`：
   返回 **1060**（服务不存在）直接跳过，**不弹 UAC**；其它非 0 退出码弹提示，
   不静默当作「没装」。
2. 服务存在则先把 `veyl-service.exe` 复制到 `%TEMP%\veyl-service-uninstall.exe`
   （源优先 `%ProgramFiles%\Veyl\veyl-service.exe`，缺失才回退 `$INSTDIR`），
   再从副本 `ExecWait` 运行 `--uninstall`；复制/改名失败退回直接运行原路径。
   `--uninstall` 检测到自己不是管理员时，先用当前（普通用户）的 HKCU 清一次
   仍在指向本机回环的系统代理，再用 `ShellExecuteEx(runas)` 重新拉起自身
   （带隐藏参数 `--elevated` 防止递归）并透传退出码；提权子进程里还会再清一次
   作为兜底。NSIS 只等 `ExecWait`，不依赖任何自定义 NSIS 命令；
   成功后每秒轮询 `sc query` 直到服务消失（最多 30 秒）。
   退出码 1/3/4/5 分别提示「取消授权」「停止或删除服务失败」
   「服务已删但数据清理失败」「另一个安装/卸载正在进行」。
3. `--uninstall` 内部：停/删服务 → 清理遗留 sing-box → 等待并删 Wintun 适配器
   → 关闭仍指向本机回环、且端口已无人监听（500ms 后复查）的系统代理
   （复用 `veyl_tun::windows::proxy`，主程序同一份实现；`ProxyEnable=0` 但
   `ProxyServer` 仍是回环残值也清掉；端口仍被监听时不改动并告警）
   → 用 `%SystemRoot%\System32\ipconfig.exe` 的绝对路径刷新 DNS 缓存
   → 删 `%ProgramFiles%\Veyl`（含 `runtime\` 里的 `sing-box.exe` / `wintun.dll`）
   与 `%ProgramData%\Veyl`。
4. **用户取消 UAC**：弹窗说明服务未卸载，把 `veyl-service.exe` 先
   `CopyFiles` 到 `%TEMP%`、再 `Rename` 成 `veyl-service-uninstall.exe`，
   并检查两步结果；复制失败时优先提示以管理员身份运行
   `%ProgramFiles%\Veyl\veyl-service.exe --uninstall`；若只有安装目录里的副本，
   提示卸载完成后目录会被删除、要先复制出来。`%ProgramData%\Veyl` 保留。
   超时（30 秒）或其它失败走同一提示。
5. 服务在但两个候选都缺 `veyl-service.exe`：提示 `sc delete VeylService`
   并手工删 `%ProgramData%\Veyl`。
6. **静默卸载**（自动更新复用旧卸载器）先跳过服务清理，避免无界面时弹 UAC
   卡死；这是已知限制。后果是升级后服务仍运行 `%ProgramFiles%` 里的旧二进制：
   `tun_service_status` 会比较已安装 exe 与随包 sidecar 的大小/SHA-256 并返回
   `stale`，界面据此重新走一次 `--install` 替换。`%ProgramFiles%` 里的旧副本
   由覆盖安装替换；若确实无法替换，按已知限制记录。

### 真机验证清单

1. 打包：`pwsh scripts\packaging\build-msi.ps1`（内部先跑 stage 脚本）成功，
   产出 `build\packages\Veyl-<version>-x64-setup.exe`；安装包内能看到
   `veyl-service.exe` 与主程序同目录。
2. 安装：双击 setup，**不弹 UAC**；安装目录里 `Veyl.exe` 与 `veyl-service.exe` 同在；
   `sc query VeylService` 为「服务不存在」。
3. 首次切「全部流量」：弹一次 UAC；同意后 `sc query VeylService` 为 `RUNNING`；
   取消后应用提示未安装，仍可用代理模式，可重试。
4. 卸载（设置 › 应用）：弹一次 UAC（服务在时）；完成后：
   `sc query VeylService` 不存在、`%ProgramFiles%\Veyl`（含 `runtime\` 里的
   `sing-box.exe` / `wintun.dll`）与 `%ProgramData%\Veyl` 均删除、
   系统代理不再指向 `127.0.0.1`、`ipconfig /displaydns` 无已删适配器残留、
   设备管理器无 `tun0`。
5. 卸载时取消 UAC：弹窗说明 + `%TEMP%\veyl-service-uninstall.exe` 存在；
   应用被卸载，但服务与 `%ProgramData%\Veyl` 保留（按提示手工补完）。
6. 静默升级：服务处于 `RUNNING` 时执行新版本 setup `/S`，确认不卡 UAC；
   升级后首次连接应因 `stale=true` 弹一次安装、替换 `%ProgramFiles%` 旧二进制，
   再查 `tun_service_status` 应为 `stale=false`。记录服务与 `%ProgramData%\Veyl`
   的实际状态（当前设计是跳过清理，见上）。

更全的失败矩阵（标准用户、组策略、杀软、多用户、重启残留）见
`test-cases/07-distribution.md` TC-DIST-020 ~ 026。

### 已知取舍与 W6 前置（2026-12-02 评审）

- **多用户共享服务**：应用是 per-user 安装（`%LOCALAPPDATA%`），但 `VeylService`
  与 `%ProgramData%\Veyl` 是全机共享的。任一用户卸载应用都会停掉所有人的服务、
  删除共享数据（运行时、日志、遗留配置），其他用户要到下次连接时才会被要求重装。
  这是当前设计取舍，不做按用户的服务隔离。管理员或多用户机器上建议：指定一人负责
  安装/卸载，卸载前确认没有其他用户在用；共享数据需要保留就先复制出去。
- **W6 开工前必须补：验签**。提权安装器当前会执行用户可写目录里的
  `veyl-service.exe`（currentUser 安装的 `$INSTDIR`），同账户的其它进程可以先替换它，
  再借用户的 UAC 批准以管理员身份执行。卸载钩子同理：它先把服务 exe 复制到用户可写的
  `%TEMP%\veyl-service-uninstall.exe`，再经 UAC 提权执行，同账户进程可在复制与用户
  批准之间替换该副本。W6 必须做到：在把该文件复制到
  `%ProgramFiles%\Veyl` 之前先校验 Authenticode 签名与哈希，校验不过即中止、不执行；
  通过后优先运行 ProgramFiles 里已校验的副本；签名/哈希校验同样要覆盖卸载路径。
  **未签名版本只能停留在开发渠道。没补这一步之前，W6 不算开工。**
- **安装日志**：提权安装/卸载会把步骤写到
  `%ProgramData%\Veyl\logs\install.log`；数据目录不可写时退到
  `%ProgramData%\Veyl-install.log`（管理员可写、用户可读），再不行才 `%TEMP%\veyl-install.log`。
  每行带时间、步骤、路径与结果码。卸载删数据目录**之前**会把日志复制到
  `%ProgramData%\Veyl-uninstall-<yyyyMMdd-HHmmss>.log`，后续终态写进副本；
  原日志随目录删除。NSIS 的失败提示里同时列出这三个位置，排障先看这里。
  取消 UAC 时提权 `--uninstall` 从未执行，**不会**生成
  `%ProgramData%\Veyl-uninstall-*.log`；此时排障看 `%TEMP%\veyl-install.log`：
  取消分支在 `elevate_self` 里写 `elevate uac_cancelled` 行。
- **跨进程互斥**：`--install` / `--uninstall` 在提权进程里取
  `Local\VeylServiceInstall` 命名互斥；同一会话内的两个实例、或安装器与卸载器
  同时改服务时，后到者立即以退出码 5 失败。非提权的卸载父进程**不持有**该互斥
  （它要等待提权子进程，持有会自锁）；真正做事的提权子进程才取锁。

### 9.1 通道鉴权改为哈希钉住（2026-12-02）

因暂不采购代码签名证书，Windows TUN 通道的对端认证由 Authenticode 验签改为**安装时哈希钉住**：
`veyl-service --install` 把 sidecar 同目录 `veyl.exe` 的 SHA-256 写入
`%ProgramData%\Veyl\state\client.sha256`（单行 `v1 <64 位小写 hex>`）；服务端在首次读取请求前，
对管道客户端进程的镜像算 SHA-256 并与该值比对，不一致即断开；`--client` 调试工具因哈希不符会被
拒绝，验证请用 App 的 Tun 流程。macOS 不变（XPC `set_peer_code_signing_requirement`）。
设计与边界见 `docs/windows-channel-auth-hash.md`。

### 9.2 收尾批次真机复验（2026-12-03）

覆盖提交：`ae93efa5`（合并后 server 模块引用修复）、`51466a3b`（stale 按钮文案）、
`73a0ddfb`（卸载即时清理）、`c9c87aad`（客户端控制台隐藏）、`699d9659`（替换重试预算
对齐 + 取消 UAC 文档）、`012730f8`（stale 哈希缓存）。

构建与安装：

- 安装包 `Veyl_1.1.1_x64-setup.exe` SHA-256 `e1aa2438…`；服务 sidecar `87a98a5f…`；
  App 构建产物 `9ad4e794…`，安装后 `veyl.exe` 为 `cfcf785b…`（与构建产物仅差
  Tauri 的 3 字节 NSIS bundle 标记）。
- 服务 RUNNING 状态下覆盖 `--install`：`install-stop stopped` →
  `install-copy（target_existed=true）` → `install-copy ok`（约 0.21s），无 Win32 5；
  `[5/8]` 钉住 `cfcf785b…`；`install-done exit=0`。
- 连接：sing-box 启动（pid 22700），`service.log` 持续 `接受客户端 pid=572 …
  签名=<hash-pin>`；`tun0` Up；出口 IP `64.177.43.69`。

W5-08（卸载当次清理；2026-12-03 09:57 在上一构建 `2e119b38…` 上验证，钩子逻辑此后未变）：

- 批准一次 UAC 卸载后**不重启**：`%ProgramFiles%\Veyl` 与 `%ProgramData%\Veyl` 均已消失；
  `sc query VeylService` 报 1060；适配器列表无 `tun0`；`PendingFileRenameOperations`
  中无 Veyl 条目。
- 卸载日志 `Veyl-uninstall-20261203-095720.log` 记录 `uninstall-image deleted …`、
  `pending_reboot=false`、`exit=0`。

控制台窗口（`c9c87aad`，最终构建沿用）：

- 真机确认：连接与测速过程中不再出现 `sing-box.exe` 控制台窗口。

测试与已知验证缺口：

- `TunHelper.test.tsx` 29/29；`cargo test --bin veyl-service` 29/29（含
  `replace_retry_budget_matches_stop_timeout`）。
- W5-06 文案仅由组件测试覆盖，未在真机上人工制造 stale 状态观察按钮。
- W5-07 的 20s 重试预算由单测钉住；真机走的是快速成功路径（0.21s），未注入
  Win32 5 验证退避本身。
- `012730f8` 的缓存为行为等价优化；Windows 上 `cargo test --lib` 受既有 Unix-only
  测试阻塞，未加单测，评审以时间戳语义实证（CopyFileEx / MoveFileEx 保留源 mtime）
  替代。
