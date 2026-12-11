# 平台与运行时 · 设计

> 依据：`src-tauri/src/runtime/{install,manager,updates,manifest,signature,process,health}.rs`、
> `src-tauri/src/update/{mod,store,commands}.rs`、`src-tauri/src/{logging,i18n,veyl_paths,tun_service}.rs`、
> `src-tauri/src/control_plane/env.rs`、`src-tauri/src/proxy/{guard,guard_launch}.rs`、
> `crates/veyl-tun/src/{backend,protocol,session,helper_update}.rs`、
> `crates/veyl-tun/src/helper/macos/*`、`crates/veyl-tun/src/windows/*`、
> `scripts/packaging/*`、`scripts/release/*`、`src-tauri/resources/launchd/*`、
> `src-tauri/windows/installer-hooks.nsh`；
> 契约：`runtime.md 2.8.0`、`tun-backend.md 1.13.0`、`commands.md 2.118.0`
> （§7.8.1、§7.10、§7.37）、`events.md 2.32.0`（§4.17–4.18、§4.29–4.31）。

## 1. 组件与信任边界

- **Host**：`runtime` 负责 sing-box 的选择、安装、启动与停止；`update` 负责 App 自动升级；
  `tun_service` 负责 Windows 服务的状态查询与提权安装；`proxy::guard` 负责代理看门狗。
- **共享 crate `veyl-tun`**：信封、配置 allowlist、`TunBackend`、macOS XPC、Windows 管道、
  helper 更新与 presence 租约。主客户端与 veyl-cli 共用，身份参数由各 APP 注入。
- **特权侧**：macOS `veyl-helper`（SMAppService daemon）、Windows `veyl-service.exe`（SCM 服务）。
  界面进程始终是普通用户权限，只有特权侧能创建 TUN、改系统 DNS、执行 sing-box。
- **信任根**：macOS 用代码签名（Team ID + bundle id + Mach 服务命名空间）；Windows 用
  「安装时钉住的客户端镜像哈希」+ SCM 服务 PID 双向核对。

## 2. 运行时管理

### 2.1 路径与状态

- 数据目录：debug / dev-channel 用 `~/.veyl-dev`，正式版用 `~/.veyl`；首次启动创建，目录 `0700`，
  `helper-logs` 为 `0755`。
- 运行时目录 `<data>/runtime/<version>/sing-box`；状态文件 `<data>/runtime-state.json`
  （`active_version` + `installs`，每条记 `source = bundled | installed`、sha256、安装时间）。
- `<data>/runtime.pid` 与 `<data>/probe.pid` 记录运行中进程，应用崩溃后下次启动回收。
- 运行时日志 `<data>/logs/runtime-<version>.log`；helper 日志 `<data>/helper-logs/`。
- Windows OS 级兜底：应用进程自持的常驻内核（系统代理模式的 `sing-box`，以及同样经由
  `runtime::process::spawn` 的测速临时内核）在 spawn 后挂进带
  `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 的 Job Object，句柄持有到应用进程退出——
  正常退出、崩溃、被任务管理器强杀，内核都由系统一并终止，不留孤儿窗口。
- TUN 的内核由服务（Session 0）持有，**不**挂应用 job：应用退出时误杀隧道，语义正好相反。

### 2.2 选择与安装

- `select_runtime`：已安装且校验通过 > 随包。
  - 已安装校验失败：记 WARN，改用随包；不回落到「无运行时」。
  - 随包也不可用：返回明确错误，**不执行未通过校验的二进制**。
- 随包路径按「可执行文件旁边」解析：macOS `.app/Contents/Resources/runtime/sing-box`；
  Windows 安装目录 `resources/runtime/sing-box.exe`（也认扁平 `runtime/`）；开发时 `src-tauri/resources/runtime/`。
- 安装随包（本地拷贝，不联网）：校验随包签名 → 从二进制读版本（不信文件名）→ 复制到
  `runtime/.bundled-<nonce>` → 计算实际字节 sha256 → 校验版本 → rename 为 `runtime/<version>` 并置为 active。
- macOS 随包校验：`codesign` 静态要求
  `anchor apple generic and identifier "sing-box" and certificate leaf[subject.OU] = "<TEAM_ID>"`；
  打包签名会改写 Mach-O，所以不能用编译期哈希。Windows 随包校验 `VEYL_RUNTIME_SHA256`；
  已安装版本与安装记录里的完整 sha256 比对。
- 启动与连接都不检查运行时更新、不拉清单、不下载。

### 2.3 日志轮转

- 运行时日志：每次 spawn 前检查，超过 5 MiB 只保留末尾 512 KiB；从中间切进来的半行丢弃。
- App 日志：单文件 2 MiB，每天最多 2 个轮转文件，保留 7 天（最坏约 42 MiB）；
  debug 构建另有 `debug` 文件，8 MiB ×（1+2）/天。
- 日志只写 INFO 及以上；敏感字段整值 `***`，自由文本只记长度。
- 轮转失败只记 WARN，不阻断启动或连接。

## 3. macOS TUN

### 3.1 注册与授权

- `veyl-helper` 放在 `Veyl.app/Contents/MacOS/`；plist 在 `Contents/Library/LaunchDaemons/com.veyl.helper.plist`，
  `BundleProgram` 用相对包内路径，`MachServices = com.veyl.helper`，`RunAtLoad = true`，
  `KeepAlive.SuccessfulExit = false`。
- 通过 `SMAppService.daemon` 注册；用户第一次在「系统设置 › 登录项与扩展」批准。
- 注册态五值：`not_registered` / `requires_approval` / `enabled` / `not_found` / `unsupported`。
  `not_found` 表示系统注册库没有该项或 App 不在可注册位置，不是「bundle 里没有 plist」。
- `ensure_available` 幂等：已 `enabled` 直接返回；用户拒绝 → `tun_denied`；注册失败 → `helper_missing`；
  `requires_approval` 也归 `tun_denied`，但文案必须与「用户拒绝」不同。
- **`register()` 抛错不等于没登记**（2026-12-08 真机）：系统在「待批准」时可能直接抛
  `Operation not permitted`，同一秒 backgroundtaskmanagementd 记录已登记、正要弹授权。
  抛错后必须先重读状态再下结论：`requires_approval` → `tun_denied`（授权引导），
  `enabled` → 照常进入 XPC 预检，只有状态仍是 `not_found` / `not_registered` 才算安装失败。
  `repair_registration_with` 的最终一次注册同样适用。
- `tun_helper_prepare` 只补注册，不打开系统设置；失败只记日志，不阻断切模式。

### 3.2 XPC 与超时

- 一次交互 = 一次连接 + 一条请求 + 一条回复 + 关闭；没有长连接、请求 ID 或服务端推送。
- 请求只有 `method`（`start` / `stop` / `status` / `restart` / `restore_dns`）与 `config`；
  多余键 → `bad_request`；配置 > 512 KiB → `config_too_large`。
- 服务端验客户端由 libxpc 在连接建立时完成（代码签名要求）；客户端信任 launchd 的 Mach 服务命名空间。
- 超时：连接 5 s、服务端等首帧 5 s、`status` / `stop` / `restart` 回复 10 s、`start` 回复 90 s。
- `start` 超时后先查 `status`（最多 10 s 宽限）：隧道已起就按成功接上，确认没起才报 `timeout`。
- `start` 是替换语义（先停旧再起），`stop` 幂等；`status` 只读内存，不做哈希、遍历或进程扫描。
- `restart`：回 `{ ok: true }` 后 helper 以退出码 75 退出，launchd 拉起新映像；旧 helper 回
  `bad_request`，调用方转「需要管理员重启」，不比较版本号。

### 3.3 presence 租约

- App 启动后台线程第一步登记租约；换租约先建新再放旧，避免 0 租约空窗。
- helper 在最后一条租约断开后进入 20 秒宽限期；宽限期内 `status` 返回
  `precondition_failed`，新 App 不得把即将被拆的隧道 adopt 成已连接。
- App 崩溃 / 强杀后内核关闭连接，helper 宽限期结束即停隧道并退出。

### 3.4 连接期系统 DNS

- 连接时把当前网络服务的 per-service DNS 写成公网 `223.5.5.5`，查询被 `auto_route` 收进 TUN、
  由 `dns_mode: "hijack"` 在 `JudgeFlow` 阶段回答。
- 用 `scutil show State:/Network/Service/<uuid>/DNS`，不用 `networksetup`（服务名随语言变）。
- 首次改写前记录原始值；旧对端 `172.19.0.2` 出现即摘掉；`223.5.5.5` 可能是用户自己设的，不算残留。
- 失败 **fail-open**：重试一次仍失败就照常连接，回 `dns_hijack.applied = false` + reason；
  界面用 `system_dns: "unchanged"` 常驻提示，不静默。
- `status` 路径每 5 秒最多复核一次：当前主服务 DNS 仍含 `223.5.5.5` → applied；否则
  `applied = false`，reason 固定「连接期间网络或 DNS 设置变了」；重新出现则恢复 applied。
- 还原只在当前值仍等于我们写入的地址时写回快照；网络换了就不写、只丢快照。
  空键必须救援（用现读全局 DNS 或兜底 DNS，不用旧快照）；部分命中只摘我们写入的地址。
- 没有快照的崩溃清扫只处理「整组恰好等于旧对端」的服务；不清 `223.5.5.5`。
- 还原后必须验证系统解析：先 flush，再 `dscacheutil -q host cp.cloudflare.com`；
  超时 / 无输出 / 命令失败一律算不可用。在线且不可用 → 写公网 `223.5.5.5` / `119.29.29.29` 兜底。
- 先判出口：`route -n get default` 非零且含 `not in table`，或默认路由在 `lo0` → 明确离线，
  不覆盖用户 DNS；其它失败按「判不出来」继续在线验证。
- 退出路径 `atexit` 总预算 2 秒；正常 `stop` 整条还原压在 9 秒内（App 等 10 秒）。

### 3.5 配置约束

- `inbounds` 只允许 `type: "tun"`；`stack: "gvisor"`、`mtu: 9000`、`dns_mode: "hijack"` 必须显式写。
- 配置里不得出现路径：`*_path` / `*_file` / 含 `certificate` 的键 → `config_forbidden`；
  `log.output` 删除，`route.rule_set[].path` 由 helper 按 tag 覆盖，取不到 → `rule_set_missing`。
- `clash_api` 由 helper 写死回环随机端口与随机 secret；配置里的值被覆盖。
- `route.auto_detect_interface = true` 不能删：sing-box 上游 DNS 也可能配 `223.5.5.5`，
  绑物理网卡才不会成环。
- 不使用 pf 做强制路由；不主动拒绝 QUIC。QUIC 只作为嗅探协议参与路由匹配。

## 4. Windows TUN

### 4.1 服务与安装

- 服务名 `VeylService`，显示名 `Veyl Privileged Service`，二进制 `veyl-service.exe`；
  安装目录 `%ProgramFiles%\Veyl`，状态目录 `%ProgramData%\Veyl`。
- NSIS 安装 App 时**不装服务**（currentUser 安装不弹 UAC）；第一次切到 Tun 时，
  App 用 `ShellExecuteEx runas` 拉起 `veyl-service --install`，用户取消 UAC 即视为未安装。
- 安装：复制服务二进制与 `resources/runtime/{sing-box.exe,wintun.dll}`、规则归档；收紧 ACL；
  注册自动启动；配置失败自动重启动作；安装日志落 `%ProgramData%\Veyl\logs\install.log`。
- 卸载由 NSIS 钩子在删文件前执行：服务不存在（`sc query` 1060）直接跳过；存在则复制到
  `%TEMP%\veyl-service-uninstall.exe` 再运行 `--uninstall`，避免锁住安装目录镜像。
  `--uninstall` 停服务、删服务、清运行时与数据目录、移除 Wintun 适配器、清代理与 DNS 缓存。
- 静默卸载先跳过服务清理，避免无界面时 UAC 卡死（已知限制）。
- 服务二进制与随包 sidecar 不同、或客户端哈希钉住过期 → `stale = true`。连接「全部流量」前按
  `readiness = "update"` 拦下（不发起连接），进入既有的后台组件引导：用户点一次 UAC 更新服务后
  自动继续连接。`state/client.sha256` 缺失 / 不可读 / 格式错同样按 stale 处理——「不确定」不能
  静默当成「一致」，否则服务端持续拒绝客户端时界面永远不提示更新。

### 4.2 命名管道与鉴权

- 管道 `\\.\pipe\veyl-helper`；`FILE_FLAG_FIRST_PIPE_INSTANCE`、严格 ACL、`PIPE_REJECT_REMOTE_CLIENTS`。
- 帧：u32 小端长度前缀（不含自身）+ JSON；一次连接一问一答。
- 服务端验客户端：`GetNamedPipeClientProcessId` → 打开并持有进程句柄 → 读镜像路径 →
  流式 sha256，与 `%ProgramData%\Veyl\state\client.sha256`（安装时写入，`v1 <hex>`）比对。
  路径只写日志，不参与准入；Authenticode 验签代码保留但不参与当前准入。
- 客户端验服务端：发送任何字节前，用 SCM 查服务 PID，与 `GetNamedPipeServerProcessId` 比对；
  不一致或服务未运行 → 关闭，不发送配置。
- 超时：连接 5 s、服务端等首帧 5 s、`status` / `stop` 10 s、`start` 90 s（含等跨进程 Wintun 适配器锁 ≤90 s 与内核就绪 ≤30 s，见 `docs/contracts/tun-backend.md` §1.3）。
- `restart` 在 Windows 返回 `unsupported`；helper 更新只能靠重新安装服务。

### 4.3 配置差异

- `strict_route: true`；`stack` / `mtu` 与 macOS 同值（`gvisor` / `9000`）；Wintun 由 sing-box 自带。
- 额外分配 IPv6 ULA `fdfe:7665:796c::1/64`，避免 sing-tun 因「TUN 无 IPv6」给整机加 IPv6 block；
  进入隧道的 IPv6 目的地用 `ip_version: 6` 规则一律拒绝，排除表内的 v6 段仍直连。
- Windows 当前**不做系统 DNS 改写**；`dns_hijack` 不是 Windows 连接判据。

## 5. 后台组件更新与看门狗

### 5.1 helper 更新（macOS）

- 判定依据是 cdhash，不是版本号：运行中 helper 的 cdhash 从 pid 向系统取，不信自报值；
  与包内 helper 文件比对。
- 状态：`running` / `not_running` / `stale` / `start_failed` / `file_invalid`；
  包内文件验签不过 → `file_invalid`，绝不执行、绝不重启。
- 启动时 `ensure_presence` → `check_and_upgrade`；之后每 6 小时检查一次。
- 隧道在跑时不换：等断开后再等 5 秒，期间每 5 秒查一次后端；隧道一直连着就一直等。
- 静默换新走 `restart`；旧 helper 回 `bad_request` → 记 `needs_admin_restart`，不弹窗。
  只有用户主动请求 Tun 或点「重启」时才请求一次管理员授权（AppleScript 管理员对话框）。
- 本次进程内失败过就不再自动重试；`start` 进行中 `restart` 被拒按 busy 处理，稍后重试即可。

### 5.2 代理看门狗（macOS）

- `com.veyl.proxyguard` 是用户级 LaunchAgent，plist 在 `Contents/Library/LaunchAgents/`，
  `BundleProgram` 相对包内路径，`RunAtLoad`，`KeepAlive.SuccessfulExit = false`。
- App 持有 `proxy-lease.lock` 的 `flock`；进程一死内核释放。看门狗每 1 秒检查一次，
  拿到锁后按租约快照还原系统代理，写恢复报告后退出。
- 每次 `enable()` 先迁移旧 `~/Library/LaunchAgents` 任务，再注册并确认 launchd 里有 job，
  最后 `kickstart -k`。失败只记日志，不阻断连接。
- 注册态（`enabled` / `requires_approval` / …）在设置页显示；它回答「崩溃后能不能自动还原代理」。

## 6. App 自动升级

- 端点编译期定死：`PROD_ENDPOINT = https://veyl-api.dessage.org/v1/update/latest`；
  `DEV_ENDPOINT = https://veyl-dev-api.dessage.org/v1/update/latest`。
  `debug_assertions || feature = "dev-channel"` → dev，否则 prod；不读任何运行时环境变量。
- 状态：`idle` / `checking` / `downloading` / `ready` / `installing` / `error`。
- 启动 10 秒后静默检查一次；`checking` / `downloading` / `ready` / `installing` 时不重复发起。
- 检查成功立刻后台下载；进度约 10 次/秒，无 `Content-Length` 时 `percent = null`。
- 下载完成 → 校验 minisign 签名（公钥来自 `tauri.conf.json` 的 updater 配置）→
  写 `<data>/updates/update-<version>-<target>.bin` 与 `pending.json`（版本、大小、attempts=0、签名）→
  才发 `app-update-ready`。
- 手动检查失败进 `error` 并把原因写进快照；静默检查失败只写日志并回 `idle`。
- 「稍后」是纯前端状态；下次启动读 `pending.json`：
  - 当前版本等于标记版本 → 已安装，清理标记与包；
  - `attempts >= 1` → 上次安装未生效，不再自动重试，清理并记失败版本；
  - 包丢失或大小不符 → 清理；
  - 其余 → 自动安装并重启。
- 安装前：校验大小与签名；记录失败版本；`attempts` 先加一并落盘，防无限重启。
  安装成功走 `lifecycle::restart_for_update`（撤系统代理、停运行时，主线程 restart）；
  重启被取消或调度失败 → 退回 `ready`，不停在 `installing`。
- 同一版本自动检查失败后不再重复下载；手动检查会清失败记录并重试。
- 失败码：`CHECK_FAILED` / `DOWNLOAD_FAILED` / `SIGNATURE_INVALID` / `INSTALL_FAILED` /
  `UPDATE_NOT_READY`；签名失败拒绝安装并删除包与标记。
- 不注册 AI 工具；AI 不承诺代劳。

## 7. 运行时升级

- 清单 `https://veyl-api.dessage.org/runtime/manifest-v1.json`；只允许 HTTPS、固定主机、最多 3 次跳转、
  禁止 userinfo；传输响应上限 64 KiB。存储走 Worker secret，单条上限 5 KB（变量与密钥同计），
  清单信封必须控制在 5 KB 以内；更长清单改用 KV/R2，不要放宽这个上限。
- 信封 `{ payload, sig, key_id }`；Ed25519 验 base64 解码后的原始字节；公钥编译进二进制。
  默认信任根是仓库内 `src-tauri/runtime-update-pubkeys.txt`（`key_id=hex`，只放公钥），
  本地开发可用同名环境变量 `VEYL_UPDATE_PUBKEYS` 覆盖。
- 发布信封由 `scripts/release/sign-runtime-manifest.mjs` 生成：从随包安装清单
  `src-tauri/assets/runtime-manifest.json` 转成升级清单形状再签名（两者字段不同，禁止手工拼
  payload）；签名公钥必须与仓库公钥文件一致，信封超过 5 KB 直接失败。
- 清单地址是编译期常量，固定指向生产 API 主机，dev 构建也读同一份清单；dev Worker 上的同名路由不参与客户端，只在未来做环境隔离时才会用到。
- 校验 schema、`generated_at`（30 天内）、`min_app_version`；下载后先比清单 sha256，
  再验平台签名（更新源产物必须由我们重签）。
- 检查结果可缓存到 `<data>/runtime/manifest-v1.json` + `.sig`（`0600`）；缓存只允许展示，
  `core_upgrade` 每次重新联网验证，缓存一律不放行升级。
- 检查 + 建任务同步阶段 ≤ 12 秒；清单请求 5 秒超时；仅 `NETWORK_UNREACHABLE` 重试一次。
- 同一时刻只允许一个升级任务；进度与结束走 `core-upgrade-progress` / `core-upgrade-finished`，
  `origin` 由 Host 按调用路径写 `ui` 或 `agent`。
- 目标版本必须严格高于当前 active；不满足 → `PRECONDITION_FAILED / not_newer`。
- 安装完成后不改正在运行的进程，`restart_required = true`；取消只清临时文件，不回滚；
  回滚把 active 指回随包，已安装版本保留在目录中但不再使用，同样重启后生效。
- `CoreInstall` 已删除；`core_info` / `core_check_updates` / `core_cancel_upgrade` / `core_rollback`
  仅 UI；AI 只能经 `CoreUpgrade` 且用户逐字确认。

## 8. 语言

- Rust 侧唯一解析：档位 `system` / `zh` / `en`，非法值按 `system`；
  系统标签 `zh*` → `zh`，其余（含空串、日文等）→ `en`；系统语言进程内只读一次。
- 前端 store：启动调 `app_language_get` 取 `resolved`；切换成功后再同步；
  epoch 防止晚到的启动读取覆盖用户刚做的切换；同时更新 `<html lang>`。
- 英文缺 key：回退中文原句并打 `i18n missing key=… lang=…`，不把 key 露给用户；
  中文缺 key 返回空串，由结构测试拦截。
- 提示词：`system.md` / `kickoff.md` 编译进二进制；`product.md` / `faq.md` 释放到
  `<data>/prompts/<lang>/`，只有这两份允许 `<data>/prompts/override/<lang>/` 覆盖。
- AI 会话创建时锁定语言；之后切设置只影响新会话，旧会话的系统提示词、回复与工具卡保持原语言。

## 9. 构建与发布

- 版本号 `package.json`、`tauri.conf.json`、`Cargo.toml` 必须一致；发布脚本先校验，不一致直接退出。
- macOS：
  - `build-dmg.sh` 构建 universal `.app`：先构建两个架构的辅助二进制（helper、proxy-guard），
    `lipo` 合并；组装 `Contents/MacOS/`、`Contents/Library/LaunchDaemons|LaunchAgents/`、
    `Contents/Resources/runtime/`；运行时先签名再构建，`build.rs` 把签名后哈希编进主程序。
  - 签 App → 公证 App + staple → 打 DMG → 签 DMG → 公证 DMG + staple。
  - `build-macos-updater.sh` 按架构产出 `.app.tar.gz` + `.sig`；必须显式带
    `tauri.updater.conf.json`，否则不产 `.sig`。
  - **构建时必须 `CARGO_PROFILE_RELEASE_STRIP=none`（2026-12-04 实践）**：cargo 1.77+ 的
    release profile 默认 `strip = "debuginfo"`，会让链接器在链接期做 strip；本机 CLT 27.2
    的 `ld-27106.1` 这样产出的 `.dylib`，LINKEDIT 字符串表不是 8 字节对齐，新版 dyld 直接
    拒载（`mis-aligned LINKEDIT string pool`），表现为构建期所有 proc-macro 报
    `can't find crate for tauri_macros / phf_macros`，与源码无关。关掉 strip 后构建、公证、
    Gatekeeper 均正常；代价是二进制 +7 MB，且调试信息里带构建机路径（实测 2941 处
    `/Users/<user>/...`）。这是链接器缺陷，**升级/修复 CLT 后应移除该变量并恢复默认 strip**；
    在那之前 macOS 的 DMG 与两个更新包都必须带它构建。
- Windows：
  - NSIS，`installMode = currentUser`，产物 `build/packages/<Product>-<version>-x64-setup.exe`。
  - `veyl-service.exe` 作为 sidecar 暂存；安装器里 `File /oname=veyl-service.exe` 必须恰好一条。
  - 签名顺序固定：签 exe → 打 NSIS → 签安装包；签名失败整体失败，不允许「忽略退出码继续出包」。
  - **不发布 MSI**；MSI 仅本机调试，且不含服务清理。
- 发布脚本：
  - prod：tag `v<version>`，草稿；资产 = universal DMG + 两个架构更新包 + 两个 `.sig`。
  - dev：tag `update-dev-<version>`，prerelease；资产 = 两个架构更新包 + 两个 `.sig`。
  - 脚本不执行 `git push`；上传前要求工作区干净、`--confirm` 与版本号手打一致、远端无同名 release。
  - 资产上传后由 `assemble-update-manifest.mjs` 生成控制面清单：prod 必须有
    `darwin-aarch64` / `darwin-x86_64` / `windows-x86_64` 三键；dev 可缺；`.sig` 的 key id
    必须与 Tauri 公钥一致。清单是仓库文件，写完要提交再部署。
- `dev-channel` 是编译期 feature：数据目录 `~/.veyl-dev`、默认 dev 控制面、更新包走 dev 清单。
  发布前必须跑 `veyl_paths` 的 feature 透传测试。

## 10. 环境判定

- `resolve(debug, dev_channel, env_override, url_override)` 优先级：
  编译期默认值 → `VEYL_CONTROL_PLANE_ENV` → `VEYL_CONTROL_PLANE_URL`。
- `debug || dev_channel` → dev，否则 prod。
- `env_override`：只有 debug 能把它改成 `dev`；`production` 在 release 也接受（与默认一致）。
- `url_override`：只在 debug 生效，必须是 `https://` 且非空。
- release 不能被 `VEYL_CONTROL_PLANE_ENV=dev` 或 URL 覆盖骗到测试端点。
- 环境是构建属性：界面不提供切换，AI 工具读不到。
- 数据目录同样由 `debug || dev_channel` 决定，防止测试登录态与节点带进正式包。

## 11. 失败路径

| 情况 | 行为 |
|---|---|
| 随包运行时验签失败 | 报错，不运行；不使用已安装版本冒充 |
| 已安装运行时校验失败 | 记 WARN，改用随包 |
| 运行时日志轮转失败 | 记 WARN，继续启动 |
| 内核挂 Job Object 失败 | fail-closed：进程还活着就杀掉内核并报启动失败（不留无 OS 兜底的内核）；spawn→assign 之间已自己退出则原样交回，走 `RUNTIME_EXITED` 既有诊断 |
| macOS helper 未批准 | 连接失败并引导批准；下次连接再次请求 |
| helper 注册损坏 | 先重新注册，失败再「注销 → 重新注册」，随后重试一次；仍失败报 `helper_missing` |
| `start` 超时 | 先查 `status`，已起就接上；确认未起才报失败 |
| 系统 DNS 接管失败 | 连接继续；`system_dns = unchanged` + 常驻提示 |
| DNS 还原后解析不可用 | 在线时退公网兜底；离线时不覆盖用户 DNS |
| Windows UAC 取消 | 服务未安装；下次连接再请求 |
| Windows 服务二进制过期 / 客户端哈希钉住失配 | 标记 `stale`，连接前拦下并进入「更新并连接」引导（一次 UAC，更新后自动重连） |
| App 更新签名失败 | 拒绝安装，删包与标记，记录失败版本 |
| App 更新下载失败 | 静默失败（下次启动再检查）；手动检查显示原因 |
| 运行时升级验签/哈希失败 | 不安装，保留当前运行时 |
| 运行时升级取消 | 清临时文件，不回滚已安装未生效版本 |
| 语言读取失败 | 保持中文默认，不打断首屏 |
| 环境变量非法 | 忽略，回落编译期默认值 |

## 12. 关键不变量

1. 界面进程永不持有特权；TUN 与系统 DNS 只由 helper / service 操作。
2. 任何运行时二进制执行前都必须通过平台签名（macOS）或哈希（Windows）校验。
3. 启动与连接不联网；运行时下载只由用户显式升级触发。
4. TUN 失败绝不降级成系统代理，也不把「即将被拆」的隧道显示成已连接。
5. DNS 接管是优化项：失败不阻断连接，但降级必须可见。
6. App 更新在下载、验签、落盘完成前不提示；安装前再次验签。
7. 语言切换不改连接、登录、服务器或正在进行的 AI 请求。
8. release 只认生产；环境与数据目录都是构建属性。
9. 三处版本号一致；Windows 只发 NSIS，macOS 只发 DMG 与按架构更新包。
