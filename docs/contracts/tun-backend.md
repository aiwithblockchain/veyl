# 契约：TUN 特权后端

> 契约版本：`1.14.0`
> 状态：**已定稿，实现已落地**（2026-11-05 定稿；macOS 已上线，Windows 后端已接入，真机待验收）
> 定位：`TunBackend` 抽象、请求/回复信封、错误码、快照形状、四条不变式。**只定契约，不含实现。**
> 上游：[`../tun-privilege-implementation-plan.md`](../tun-privilege-implementation-plan.md)（双平台计划）、[`../tun-privilege.md`](../tun-privilege.md)（macOS 信任模型）、[`../windows-tun.md`](../windows-tun.md)（Windows 设计）、[`../tun-mode.md`](../tun-mode.md)（连接语义与失败处理）
> 实现方：共享 crate `crates/veyl-tun/`（主客户端与 veyl-cli 共用）+ `MacXpcBackend`（macOS）+ `WinPipeBackend`（Windows）
> 变更记录：见 §10

---

## 0. 适用范围与约束

本文定义的**只有**界面进程与特权进程之间的那一层。以下内容不在本文范围：

- 特权进程怎么安装、怎么注册、怎么被系统拉起（见 `tun-privilege.md` / `windows-tun.md`）；
- sing-box 配置怎么生成（见 `config-execution.md` §7、`tun-mode.md` §2/§3）；
- 界面上怎么展示（见 `tun-mode.md` §8、`center-panel.md` §2.4）。

**一句话**：界面进程永远是普通用户权限；只有独立的后台助手/服务持有特权；两者之间的每一次交互都受本文约束。

---

## 1. 传输层与信封

### 1.1 语义信封（两端一致）

一次交互 = **一次连接 + 一条请求 + 一条回复 + 关闭**。没有长连接、没有请求 ID、没有服务端推送。

请求（逻辑形状，与承载无关）：

```ts
type TunRequest = {
  method: "start" | "stop" | "status" | "restart" | "restore_dns" | "proxy_exec";
  config: string | null;     // UTF-8 的 sing-box 配置文本；仅 method = "start" 时非 null
  commands: string | null;   // UTF-8 JSON `{"commands": [[verb, service, ...], ...]}`；仅 method = "proxy_exec" 时非 null
};
```

回复（逻辑形状，与承载无关）：

```ts
type TunReply =
  | { ok: true;  result: StartReply }        // start 成功
  | { ok: true;  result: null }              // stop / restart 成功
  | { ok: true;  result: TunSnapshot }       // status 成功
  | { ok: true;  result: ProxyExecReply }    // proxy_exec 成功（含空命令批）
  | { ok: false; code: TunErrorCode; message: string; detail?: unknown };

type ProxyExecReply = { written: number };   // 实际执行成功的条数；中途失败时是失败前已成功的条数
```

约束：

- **信封里除了 `method` 与「当前方法对应的那一个键」不允许有任何键**：`start` 用 `config`，`proxy_exec` 用 `commands`；出现其它键即 `bad_request`。多余键就是拒绝，不是忽略。**这条拒绝只在 Windows 实现**：Windows 助手对未知键回 `bad_request`；macOS helper 不校验未知键，按实际用到的键读取。
- `proxy_exec` 的 `commands` 是 `{"commands": [...]}` 的 UTF-8 JSON，原始字节上限 512 KiB（`MAX_PROXY_EXEC_BYTES`），条数上限 256；超限整批拒绝、零执行。
- `proxy_exec` **整批先校验、再逐条执行**：任何一条不在白名单（只放行六个 `-set*proxy` / `-set*proxystate`）就整批 `bad_request`、零执行；通过后**第一条失败即停**，`written` 是失败前已成功的条数。
- **PAC（自动代理）两个动词不在白名单**：`-setautoproxyurl` / `-setautoproxystate` 不属于上面六个手动代理动词，不能进 `proxy_exec`（整批会被拒）。veyl-cli 连接时关闭、断开时还原 PAC 仍走调用方本机 `networksetup`（`run_write` 先按普通用户执行，系统明确要求管理员才 `osascript` 提权）——这是 **handler/helper 路径下正常连接、断开流程中唯一**仍走直连提权的代理写入；进程外启动恢复与看门狗仍走直连（veyl-cli 崩溃后下次启动的还原也可能弹 `osascript`）。触发条件：连接时某个网络服务的自动代理正开着，或断开时备份里 PAC 开着而当前需要还回；PAC 本来关着则不写、不回读、不弹框。主客户端不处理 PAC；要彻底免提权需扩展 `proxy_exec` 白名单，本版不做。
- **空命令批是合法请求**（能力探测）：新 helper 回 `ok` + `written = 0`；旧 helper 对未知 `method` 回 `bad_request`，调用方据此判定新旧，与 §1.1.1 同一套协商方式。
- `config` 超过 512 KiB → `config_too_large`。上限是契约值（`MAX_CONFIG_BYTES`），两端同一个数。
- `config` 里**不得出现路径**。字段名以 `_path` / `_file` 结尾、或包含 `certificate` 的，一律 `config_forbidden`（§5.1 不变式 1）。
- `message` 是**给用户看的中文**，不含路径、不含凭据、不含内部错误栈。

#### 1.1.1 版本协商：`restart` 就是探针

`restart` 无参数（`config` 必须为 `null`）。helper 先回 `{ ok: true, result: null }`，再以退出码 **75**（`EX_TEMPFAIL`）退出；launchd 按 `KeepAlive` 拉起磁盘上的新映像。用 75 而不是 0：0 是正常退出，launchd 不会重启。

**判断 helper 新旧只看它认不认识 `restart`，不比较版本号：**

| helper 行为 | 含义 |
|---|---|
| `restart` 返回 `{ ok: true }` | 新版，且已触发换映像 |
| `restart` 返回 `bad_request`（未知方法） | **旧 helper**。调用方不重试、不崩溃，转入 `needs_admin_restart` 路径 |
| `restart` 超时（10 s） | 视同旧 helper / 卡死，走同一路径并记日志 |

`helper_build` / `helper_version` 只用于诊断展示，**不得**拿来做版本判断——否则就有了两套协商依据，旧 helper 恰恰不会返回这两个字段。

### 1.2 承载绑定

| | macOS | Windows |
|---|---|---|
| 承载 | XPC Mach service `com.veyl.helper` | 命名管道 `\\.\pipe\veyl-helper` |
| 请求编码 | XPC dictionary：`method`（string）、`config`（data，UTF-8 字节）、`commands`（data，UTF-8 字节；仅 `proxy_exec`） | 长度前缀帧（u32 小端，不含自身 4 字节）+ 与 §1.1 同构的 JSON 对象 |
| 回复编码 | XPC dictionary：`ok`（bool）、`code` / `message`（string）、`result` 展开为 `pid` / `clash_addr` / `clash_secret` / `since` / `running` / `last_error` / `helper_build` / `helper_version` / `written`（`proxy_exec`） | 长度前缀帧 + 与 macOS **同名同值**的 JSON 对象 |
| 服务端验客户端 | 连接建立时由 libxpc 完成：`xpc_connection_set_peer_code_signing_requirement`（anchor + bundle id + Team ID） | 连接后、首次 `ReadFile` 之前：`GetNamedPipeClientProcessId` → 持有进程句柄 → 与服务端记录的钉住 SHA-256 比对（`%ProgramData%\Veyl\state\client.sha256`，安装时由 `--install` 写入） |
| 客户端验服务端 | 由 launchd 的 Mach 服务命名空间保证：未注册进程无法在系统命名空间占用该名字，连上的必是已注册 helper（可选 `SecCodeCheckValidity` 作纵深防御） | **连接后、发送任何字节之前**：`OpenSCManager` / `OpenService` → `QueryServiceStatusEx` 取 `dwProcessId` → 与 `GetNamedPipeServerProcessId` 比对；服务未运行或 PID 不一致 → 关闭，**不发送配置** |
| 管道/连接属性 | `MACH_SERVICE` 名字由 App 与 helper 各自常量引用 | `FILE_FLAG_FIRST_PIPE_INSTANCE` + 严格 ACL + `PIPE_REJECT_REMOTE_CLIENTS` |

**注（2026-12-02）**：Windows 的 Authenticode 验签代码保留给 W6，当前不参与准入。

**两端可以做到内容同形**：同一组 `method`、同一段配置文本、同一组回复键、同一套错误码。差异只在承载与对端校验方式，见 §6。

**`proxy_exec` 只有 macOS 实现**（XPC 上的 `commands` 数据）；Windows 后端不提供该方法，调用方按 `Unsupported` 处理，不新增管道 handler。

### 1.3 超时（两端都有，不可省；**最终值，2026-11-05 定稿；Windows start 预算 2026-12-05 调整为 90 s**）

两侧都**不得**无限阻塞在 `read` 上。macOS 的 libxpc 调用没有内置超时，Windows 的 `ReadFile` 默认也没有——必须在两端自己实现。

| 常量 | 值 | 谁等谁 | 超时后 |
|---|---|---|---|
| `TUN_CONNECT_TIMEOUT` | 5 s | 客户端等连接建立 | 关闭，报本地错误 `timeout` |
| `TUN_FIRST_FRAME_TIMEOUT` | 5 s | **服务端**等首帧 | `DisconnectNamedPipe`，不读后续字节，不产生任何进程或写盘 |
| `TUN_REPLY_DEADLINE_CONTROL` | 10 s | **客户端**等 `status` / `stop` / `restart` 的完整回复 | 关闭，报本地错误 `timeout` |
| `TUN_REPLY_DEADLINE_START` | macOS `90 s`；Windows `90 s`（2026-12-05 起） | **客户端**等 `start` 的完整回复 | 关闭，报本地错误 `timeout`；**但必须先核对 `status`**（见下；Windows 例外：服务端 late 必回滚，无 reconcile） |
| `HELPER_PROBE_DEADLINE` | 3 s（仅 macOS） | macOS 连接前预检：客户端等助手对存活探测 `status` 的回复 | 视为通道不可达；launchd job state 仍为 `running` 时按「助手在忙」处理，不修复注册 |
| `TUN_REPLY_DEADLINE_PROXY_EXEC` | 60 s（仅 macOS） | **客户端**等 `proxy_exec` 的完整回复 | 关闭，报本地错误 `timeout`；**命令可能仍在执行**，不得改用直连路径重写 |

`proxy_exec` 的 helper 侧预算是**单批执行内**的：**单条命令 12 s**（`COMMAND_TIMEOUT`）、**整批 45 s**（`BATCH_BUDGET`），低于客户端 60 s，单批一般由 helper 先失败并回包。但整批要在 helper 的全局锁上排队——客户端超时后可能重发一批，新批次必须等上一批真正结束，否则两批 `networksetup` 会写同一组服务、顺序不再可靠；最坏排到约 90 s（两批各 45 s），客户端仍可能先超时。超时一律按「可能仍在执行」处理，不得换路重写（§1.3）。

`start` 单独给足时间，不是保守：Windows 首次 `start` 要把 `sing-box.exe`（约 78 MB）与 `wintun.dll` 复制到服务目录，在慢盘、Defender 实时扫描、企业终端的加密盘上都会显著变慢；macOS 首次 `start` 要验整个 `.app` 的签名、读取并哈希随包 `sing-box`（约 173 MB）、必要时写盘再过一次签名校验。2026-11-11 真机实测 macOS 冷启动 `runtime=33018ms`（验签 + 读取 + 哈希 + 写盘）+ `check=3626ms`，30 秒期限必然误报失败。

macOS 的 90 s 是算出来的，不是拍的：33 s（实测最慢 runtime）+ 15 s（`RULES_WAIT_DEADLINE`）+ 25 s（`START_PREPARE_DEADLINE`，含 check）+ IPC 与慢盘余量 ≈ 90 s。改这个值要重新核算这三段。

Windows 的 90 s（2026-12-05 起）对齐 macOS，不再按旧的「纯 spawn」语义给 30 s：`start` 现在包含「等跨进程 Wintun 适配器生命周期锁（最多 90 s；同一产品换实例或另一个产品同时启动时排队，通常秒级）+ 内核就绪（Clash 控制口可应答，≤30 s）」才回包。锁内各段本身有界：冲突接管 ≤7 s（停对方内核 ≤5 s + 等适配器释放 ≤2 s）、check ≤30 s、清理旧设备 ≤10 s、内核就绪 ≤30 s、就绪失败后清适配器 ≤10 s，合计 ≤87 s，90 s 只在对方卡死或崩溃时才用得到。改这个值要和锁预算一起核算。等锁与锁内工作不叠加：waiter 的超时只发生在取得锁之前；整次 `start` 超过 `TUN_REPLY_DEADLINE_START` 时按既有 late 回滚路径处理（停掉已 spawn 的内核、清本产品适配器），是洁净失败，不留孤儿。

配套规则：

- **超时后必须核对**：客户端等 `start` 超时后，**不得直接判失败**——先查 `status`（最多 10 秒宽限，每秒一次）：隧道已经在跑就按成功接上（用 status 里的 pid / Clash API / since / DNS 状态），只有确认没起来才报 `timeout`。2026-11-11 真机就是「界面报失败、隧道其实已经起来」：用户看到的结论与事实相反。**Windows 例外**：服务端对 `start` 有 `late` 判定，超过 `TUN_REPLY_DEADLINE_START` 才回完的回复**必定回滚**（见下一条），客户端没有可核对的在跑隧道；`WinPipeBackend` 超时即报 `timeout`，不做 `status` reconcile。
- **超时必须可区分**：调用方拿到的是一条明确的 `timeout`，不是「回复解析失败」这种含混结果（§4.4）。
- **`status` 超时 = 不知道，不是断开**：`status` 没拿到回复时，调用方不得把它当成 `running: false`。保留上次已知的连接状态（TUN 会话在复核窗口内继续报已连接），下一轮再确认；只有后端明确返回 `running: false`（或 `precondition_failed`）才是断开。反向同理：后端确认在跑时，本地缓存说「未连接」必须被纠正（启动接手撞上 IPC 抖动的场景）。
- **服务端超时要回滚**：`start` 若在 `TUN_REPLY_DEADLINE_START` 内没能把回复写完（客户端此时已断开），必须停掉已经 spawn 的进程并记 `last_error`。**不得**留下一个客户端不知道存在的 TUN。Windows 还要求：回滚时按有界等待收尸（≤5 s），并再清一次本产品的 Wintun 适配器（≤10 s），避免「适配器已建、控制口没起来」的内核被强杀后留下带路由的存活孤儿网卡。
- **超时不重试**：超时后不自动重发。重试由用户点「重试」触发，避免在服务卡死时反复 spawn。**唯一豁免**：§4.4 的注册自愈——当 `start` 没拿到回复、紧随的 `status` 探测也确认通道不可达，且完成**一次**注册修复后，允许重发一次原请求（最多一次、不循环）。这不是业务重试，而是修复基础设施后的首次请求，与 §4.4 的 `helper_unavailable` 判定一致。
- **`proxy_exec` 超时不换路重写**：超时只说明没拿到回复，helper 可能仍在执行；这时改走本机直连 `networksetup` 会让两批写交错、系统代理停在混合状态。按「可能已写入一部分」处理，等前一批结束后再决定是否重试。
- 这些值都是契约常量，**除仅 macOS 的 `HELPER_PROBE_DEADLINE`、`TUN_REPLY_DEADLINE_PROXY_EXEC`（客户端 60 s）、`COMMAND_TIMEOUT`（12 s）、`BATCH_BUDGET`（45 s）外两端同一个数**。改值只改常量，不改变上面几条规则。

---

## 2. `TunBackend` trait

```rust
// src-tauri/src/tun/backend.rs —— 平台无关，不含任何平台 API
pub trait TunBackend: Send + Sync {
    /// 查特权组件的注册状态。纯查询，不触发任何系统弹窗。
    fn availability(&self) -> Result<HelperStatus, TunError>;

    /// 确保可用：必要时触发一次系统授权流程。**幂等**。
    fn ensure_available(&self) -> Result<HelperStatus, TunError>;

    /// 起 TUN。**替换语义**：已有实例先停再起，不返回「已在运行」。
    fn start(&self, config: &str) -> Result<StartReply, TunError>;

    /// 停 TUN。**幂等**：没在运行也返回成功。
    fn stop(&self) -> Result<(), TunError>;

    /// 读快照。随时可调，不改变状态。
    fn status(&self) -> Result<TunSnapshot, TunError>;

    /// 让特权组件换新映像：helper 回 ok 后以 exit(75) 退出，由 launchd 拉起。
    /// 旧 helper 不认识这个方法，返回 `bad_request` —— 这就是版本协商（§1.1.1）。
    fn restart(&self) -> Result<(), TunError>;
}
```

语义细节，逐条可测：

| 方法 | 规则 |
|---|---|
| `availability` | 不弹窗、不写盘、不启动进程。macOS 对应 `SMAppService.status()`；Windows 对应 `QueryServiceStatusEx` + `OpenSCManager`。 |
| `ensure_available` | 已 `Enabled` 时直接返回，不重复触发。用户拒绝 → `tun_denied`；注册/安装失败 → `helper_missing`。**允许反复调用**：`tun-mode.md` §8 要求「下次连接再次请求授权」。 |
| `start` | 先校验对端与配置（§5），再停旧实例、起新实例。macOS：**spawn 成功即返回**——不代表隧道已就绪（就绪由调用方探测出口 IP / 默认路由判定）。**Windows 例外**：回包前先等 Clash 控制口可应答（跨进程 Wintun 适配器锁 + 内核就绪，见 §1.3），回复形状不变、调用方仍可自探，属更强保证。绝不因「已在运行」失败。 |
| `stop` | 现有实例存在则终止并等其退出；不存在也返回 `Ok`。不返回 `not_running`。 |
| `status` | 不依赖调用方缓存。App 崩溃重启后第一次 `status` 必须能拿回 `pid` 与 `clash_api`（§3.2）。**`status` 返回的快照是连接状态的唯一事实源**：调用方对「UI 认为的状态」与「后端实际状态」的分歧，一律以最近一次成功的 `status` 为准；IPC 失败或没有拿到答复**不是** `running: false`，不得据此判成断开，保留上次已知状态并在下一轮复核。并发首次探测（App 启动接手、托盘与界面同时查）必须串行化：后到的调用方**必须等先行探测给出结论**，只有先行探测失败 / 未决时才自行探测，不得抢在它前面报「未运行」 |
| `restart` | 无参。回 `{ ok: true }` 后 helper 自行 `exit(75)`，launchd 拉起新映像。**旧 helper 返回 `bad_request`**，调用方据此判定版本并转 `needs_admin_restart`，不重试、不比较版本号。重启会中断当前 TUN——调用前必须先 `stop`。 |
| `restore_dns` | 无参。还原连接期被改写的系统 DNS（§5.2.2）。幂等；没有原始快照时只清理**整组恰好等于旧隧道对端**（`172.19.0.2`）的残留；**不碰 `223.5.5.5`**，也不动用户自己的 DNS。**旧 helper 返回 `bad_request`**，调用方只记日志、不因此让重置失败。 |
| `proxy_exec` | **可选能力，不是跨平台必需**（trait 默认实现返回 wire 码 `unsupported_platform`，即 `TunErrorCode::UnsupportedPlatform`；只有 macOS 覆盖）：以 root 执行一批 `networksetup` 代理命令，免去逐条 `osascript` 授权。校验失败零执行；执行中途失败返回已成功条数（`written`）。Windows 不提供。

### 2.1 给将来接入留的口子（I2）

本轮 TUN **不并入** `RuntimeManager`：生命周期仍由 `TunSession` 管，不设看门狗，采样只复用 `runtime::health::ClashApi`（实施计划 §1.2、`tun-privilege.md` §8）。实施计划里的 I2（TUN 接入 `RuntimeManager` 统一健康检查与热切）**保留**，所以 trait 的形状不能把那条路堵死：

- `trait` 是 **object-safe** 的（全部方法 `&self`、无泛型、无关联类型），将来可以 `Arc<dyn TunBackend>` 交给 `RuntimeManager`。
- `start` / `stop` 是**唯一的状态改变入口**；看门狗将来只需要 `status` + `start`，不需要新方法。
- `status` 必须**便宜且可高频调用**（一次 IPC，不读大文件、不 spawn 进程），将来放进 2s 健康循环时不用改契约。

不满足这三条就意味着将来接入要改 trait，等于让两个工作流返工。

**「便宜」怎么算达标**（可审查，不是形容词）：`status` 的实现里**不得**出现文件哈希校验、目录遍历、`tasklist` / `pgrep` 一类的进程扫描，也**不得** spawn 任何进程；只读特权侧自己内存里的子进程状态。这是 §8 第 9 条的验收项。

**`HelperStatus` 复用现有 5 态枚举**（`src-tauri/src/tun/privilege.rs`），不新造：

| 值 | macOS | Windows |
|---|---|---|
| `not_registered` | plist 未注册 | 服务不存在，或存在但被禁用 |
| `requires_approval` | 已注册、用户在「登录项与扩展」里还没批 | **不会出现**（UAC 拒绝 = 服务没装上 = `not_registered`） |
| `enabled` | 已批准并运行 | 服务存在且正在运行 |
| `not_found` | bundle 里没有 plist，或 App 不在 `/Applications` | 注册项在但 `binPath` 不可执行 |
| `unsupported` | 非 macOS | 非 Windows |

### 2.2 Windows：同机两个产品的 TUN 裁决（1.11.0，后连者生效）

同一台机器上同一时刻只允许一条 TUN 承载默认路由。两个产品（veyl 与 veyl-cli）共用 `crates/veyl-tun` 的 Windows 服务端实现；`start` 在自检（`sing-box check`）与端口确认之后、spawn 内核之前、跨进程适配器生命周期锁内，检测另一个产品的固定适配器名（`veyl-tun` / `veyl-cli-tun`）。锁只覆盖启动窗口：取得锁时（`owns()`）对方的启动窗口不可能与本次接管并发；等锁超时 / 建锁失败按既有降级路径继续，此时串行化不保证。

- **对方隧道不在**：照旧启动。
- **对方隧道在跑**：**后连者生效**。服务端先按 Toolhelp 枚举 `sing-box.exe`，只停父子关系对上的内核（父进程镜像是对方服务名 `veyl-service.exe` / `veyl-cli-service.exe`；终止前在同一个进程句柄上再核对镜像名，防 pid 复用），等其退出 ≤5 s（超时后复核存活，仍活着按接管失败处理）；再按「对方适配器名 → GUID」定向删除对方的**存活**适配器（`ERROR_NO_SUCH_DEV_NODE`(1168) / `ERROR_INVALID_PARAMETER`(87) 视为已消失），等网卡列表刷新 ≤2 s。成功后记日志「检测到另一个应用的隧道，已自动断开并接管」，继续启动自己的内核。

接管放在自检之后：本方配置无效（check 不过）或端口不可用时，不会先把对方的隧道杀掉。

先启动者的内核被外部终止，它的服务在下一次 `status`（或随后的 `stop`）中通过既有的子进程退出检查感知并清理状态，客户端可能收到一次「隧道被外部终止」的断开状态。接管任一步失败（内核停不掉 / 适配器删不掉）都按启动失败返回（`tun_start_failed`，`message` 以「清理失败：」开头），**宁可起不来也绝不双隧道共存**。

已知行为（不是缺陷）：

- veyl-cli 的「启动自动连接」（默认关闭）如果被开启，自动连接同样走本裁决，会在需要时接管对方隧道。
- 睡眠唤醒后的重连路径可能在极端时序把隧道接管回来（后连者生效的预期结果）。

**互检前提**：两端都必须是 ≥1.11.0 的实现才互相检测；旧版本产品最后启动时仍可能与新版并存双隧道，因此发版需要两端同升。macOS 见 §2.3（两端需 ≥1.13.0）。

两个产品的适配器名与服务镜像名在共享 crate 里跨产品硬编码（`windows/conflict.rs` 有单测钉住，两个 APP 的 identity 测试各自校验本产品名字与自身 Identity / 服务二进制一致）：Identity 只描述自己，拿不到对方的名字；任一产品改名必须同时改这里，否则冲突检测失效。

---

### 2.3 macOS：同机两个产品的 TUN 裁决（1.13.0，后连者生效）

同一产品决议在 macOS 上同样成立，但检测手段不同：macOS 没有可枚举的 Wintun 适配器，识别的对象是**对方 product 的 sing-box 内核进程**。

**位置**：`start` 在 `sing-box check` 通过、启动预算检查通过之后，spawn 自己的内核之前。放在自检之后是硬要求——本方配置无效时不能先把对方的隧道杀掉；放在预算检查之后：接管不会让预算检查失败；最坏 25+5 秒才 spawn，仍远低于 90 秒回复上限。

**识别对方**（实现：`crates/veyl-tun/src/helper/macos/conflict.rs`）：

- 枚举进程（`ps -axo pid=,ppid=`），用 `proc_pidpath` 取可执行文件；
- 内核必须是**对方信任根**下 staged 出来的运行时：`/Library/Application Support/Veyl/runtime/<64 位十六进制>/sing-box` 或 `/Library/Application Support/veyl-cli/runtime/<64 位十六进制>/sing-box`，目录结构逐级核对，名字像不算；
- 父进程可执行文件必须是对方 helper 镜像（`veyl-helper` / `veyl-cli-helper`）。只凭路径会误杀对方 helper 崩溃后留下的孤儿，只凭父进程会误杀同进程组里的其它子进程，两个条件都必须满足。

**接管**：对命中的内核发 `SIGTERM`，共用一个 ≤5 秒的退出等待预算；发信号前与等待期间都复核可执行文件未变（防 pid 复用），僵尸进程按已退出处理（父 helper 还没来得及收尸，它已不持有任何网络状态）。超时仍有存活内核 → 按 `tun_start_failed` 拒绝本次启动，`message` 以「清理失败：」开头，**宁可起不来也不双隧道共存**。成功后记日志「检测到另一个应用的隧道，已停止 … 的内核并接管」。

两个产品的信任根与 helper 镜像名在共享 crate 里跨产品硬编码（`conflict.rs` 有单测钉住）：Identity 只描述自己，拿不到对方的身份；任一产品改名必须同时改这里，否则冲突检测失效。

**被接管方为什么不会把内核拉回来**（2026-12-08 核实）：

- helper 没有「内核退出后自动重启」的监督线程：`status` / `stop` 走既有的子进程退出检查，只会清状态并还原系统 DNS，不会重新 spawn；
- 崩溃循环保护（`helper-starts`，10 分钟内第 3 次）统计的是 **helper 自己的启动**，不是内核；外部 `SIGTERM` 只终止内核，helper 进程不受影响，计数不变；
- 客户端的「启动时自动连接」只在该客户端**启动时**判断一次，不会在检测到断开后自动重连。

所以对方 helper 在下一次 `status` 时发现子进程已退出，清理状态、还原系统 DNS；对方客户端凭既有的 5 秒状态对账回到「未连接」、显示「连接」按钮。

**已知行为与局限**（登记，不假装已解决）：

- **没有跨进程启动锁**：Windows 用 Wintun 适配器生命周期锁串行化两个产品的启动窗口；macOS 没有等价物。两个产品在同一瞬间启动时，双方可能都先通过检测再各自 spawn，仍可能双隧道。窗口在亚秒级，与 Windows 在「等锁超时 / 建锁失败」时的降级路径同类。
- **被接管方的 DNS 还原可能晚于接管方**：对方 helper 在下一次 `status` 里还原系统 DNS 时，若读到的是接管方已写入的地址，按既有的「摘掉自己写入的地址」分支处理——接管方的首个回环地址保留，双方共有的公网次选 `223.5.5.5` 会被摘掉。解析仍由接管方的转发器承担，但「转发器失效时退公网」的次选在下次重连前不可用。
- **互检前提**：两端都必须是 ≥1.13.0 的实现；旧版本最后启动时仍可能与新版并存双隧道，发版需要两端同升。
- veyl-cli「启动自动连接」（默认关闭）开启时同样走本裁决；睡眠唤醒后的重连路径可能在极端时序把隧道接管回来（后连者生效的预期结果）。

---

## 3. 数据结构

### 3.1 `StartReply`

```ts
type StartReply = {
  pid: number;                     // sing-box 子进程 pid
  clash_api: { addr: string; secret: string };  // addr = "127.0.0.1:<port>"
  since: string;                   // ISO 8601 UTC，进程启动时刻
};
```

- `clash_api.addr` **必须**是回环地址，端口范围 49152–65535（`runtime.md` §5.1 同一条规则）。
- `secret` 是本次进程生命周期内有效的随机串；**不得**写进日志、不得出现在错误 `message` 里。
- `since` 由特权侧生成，不是调用方时间。
- `dns_hijack`（1.3.0）：连接期系统 DNS 是否已指向隧道。**失败不影响 start 成功**——DNS 是优化项，隧道才是产品；失败时 `applied = false`，`reason` 说明原因，连接照常可用。

### 3.2 `TunSnapshot`

```ts
type TunSnapshot = {
  running: boolean;
  pid: number | null;              // running = false 时为 null
  clash_api: { addr: string; secret: string } | null;  // running = false 时为 null
  since: string | null;            // running = false 时为 null
  dns_hijack: { applied: boolean; reason: string | null };  // 未连接时 applied=false、reason=null
  last_error: { code: TunErrorCode; message: string; at: string } | null;
  helper_build: string | null;     // 特权组件构建标识，诊断用
  helper_version: string | null;   // 特权组件版本，诊断用
};
```

- **字段恒存在**，无值写 `null`，**不得省略键**——省略键会让 TS 消费方拿到 `undefined`，绕过类型检查静默失败（与 `runtime.md` §2.5 同一条规则）。
- `helper_build` / `helper_version` 由特权侧从自身编译期常量写入。**旧 helper 不会返回这两个键**，客户端按 `null` 解析，不得因此报错。
- 两者**只用于诊断展示**：版本协商以 `restart` 是否返回 `bad_request` 为准（§1.1.1），不要用这两个字段做新旧判断。
- `last_error` 只在「最近一次 start 失败且此后没有成功 start」时非 null；成功 start 后清空。
- `status` 在未运行时**不是错误**：返回 `running: false` 与 `pid: null`。
- **例外：隧道即将被拆**。App 的 presence 租约已断开、helper 正在走宽限期（20 秒）时，
  `status` 返回 `{ ok: false, code: "precondition_failed" }`，而不是 `running: true`。
  这是明确的「即将停止」：客户端**不得**据此接手隧道，也不得继续显示已连接；新租约一登记
  （或进行中的 `start` 收尾）就恢复正常快照。`precondition_failed` 是 wire 码，客户端按
  `details.wire_code` 识别（§4.2）。
- App 崩溃重启后，`status` 必须仍能返回 `pid` 与 `clash_api`——这是 TUN 的流量/延迟采样与「删配置守卫」的前提（`review-checklist` GAP-03 的根因之一）。**前提是 App 先登记了 presence 租约**；租约断开进入宽限期的那一条例外见上一项。
- `dns_hijack` 随 `status` 一起返回：helper 重启后界面仍要能说清这次连接有没有接管 DNS。未运行时为 `{ applied: false, reason: null }`，不要拿它推断别的。

### 3.3 `TunError`

```ts
type TunError = {
  code: TunErrorCode;
  message: string;      // 给用户看的中文
  detail?: unknown;     // 结构化诊断，不含路径与凭据
};
```

---

## 4. 错误码

### 4.1 两层，别混用

错误码分**两层**，这是本文与实施计划 `§1.1` 最不一样的地方：

- **wire 码**：特权侧 → 界面进程。精细，用于诊断与日志。
- **UI 理由**：界面进程 → 前端（`AivpnError.details.reason`）。只有四种，与 `tun-mode.md` §8 的「起不来的原因只有一类（权限）」对齐。

前端**目前没有任何按码分支的逻辑**（全仓只有四处读 `details.reason`，分布在 `App.tsx`、`useVpnSession.ts`、`Settings.tsx`，都与 TUN 无关）。用户看到的是 `AivpnError.message`。因此：

> **界面进程必须负责翻译**：把 wire 码翻成用户能读的中文 `message`，并写 `details.reason`。不能把 `config_invalid` 直接甩给 UI。

### 4.2 wire 码（特权侧返回）

| 码 | 何时 | 现有实现 |
|---|---|---|
| `bad_request` | 缺 `method` / 未知 `method` / 信封有多余键（macOS 不校验，见 §1.1） / `config` 不是 UTF-8 / `proxy_exec` 命令校验失败（整批零执行） | ✅ 已有 |
| `config_too_large` | 配置 > 512 KiB | ✅ 已有 |
| `config_invalid` | 不是合法 JSON、顶层不是对象、某段结构类型不对 | ✅ 已有 |
| `config_forbidden` | allowlist 外的键、不支持的 outbound/dns 类型、非 `tun` 入站、远程 rule_set | ✅ 已有 |
| `rule_set_missing` | 配置引用了本地没有的 rule_set tag | ✅ 已有 |
| `runtime_missing` | App 不在 /Applications、bundle 验签失败、包内运行时缺失 / 读取 / 校验 / 执行失败（含本构建没有随包运行时、哈希为空） | ✅ 已有 |
| `tun_start_failed` | 进程起不来、立即退出、端口不可用、写盘失败 | ✅ 已有 |
| `precondition_failed` | `status`：presence 租约已断开、宽限期计时中，隧道即将被拆；`restart`：正在进行的 `start` 拒绝重启（按 busy 处理，不是故障） | ✅ 已有 |
| `internal` | 其余未分类错误。**不得**用来掩盖上面任何一类 | ⬜ 新增 |

**明确不存在 `already_running` 与 `not_running`**（实施计划里列了这两个，与实现不符）：

- `start` 是**替换语义**：helper 在 spawn 前会先停旧实例（`veyl-helper/macos.rs:364`）。返回 `already_running` 会让「换配置/换节点后重连」变成一次失败。
- `stop` 是**幂等**的（`veyl-helper/macos.rs:455-473`：取不到 child 就什么都不做）。返回 `not_running` 只会让调用方多写一个无意义的分支。

> **`restart` 在旧 helper 上返回 `bad_request` 不是故障。** 那是版本协商的正常结果（§1.1.1）：调用方把它翻译成「需要管理员重启」，而不是 `INTERNAL`。新增 `restart` 不新增 wire 错误码。

> **`proxy_exec` 的错误语义**：校验拒绝 → `bad_request`，整批零执行、回复不带 `written`；执行中途失败 → `internal`，**wire 回复仍带 `written`**（失败前已成功条数），但 `ok = false` 时调用方只拿到 `code` / `message`，不把 `written` 当失败返回值透出——失败一律按「可能已写入一部分」处理。客户端超时（60 s）不产生错误码，按「可能仍在执行」处理，不得换路重写（§1.3）。

### 4.3 UI 理由（界面进程翻译后）

| `details.reason` | 由哪些 wire 码 / 情况映射 | 界面行为（`tun-mode.md` §8） |
|---|---|---|
| `tun_denied` | `ensure_available` 时用户拒绝（不在 wire 层产生）；或 `HelperStatus::requires_approval`——已注册、用户还没在「登录项与扩展」里批准（macOS 的中间态）。两者同一理由，**文案必须不同**：前者是「你拒绝了」，后者是「需要你允许后台助手」 | 说清原因，下次连接再次请求；卡片只有「重试」 |
| `helper_missing` | `ensure_available` 注册/安装失败（不在 wire 层产生）；本地码 `peer_unverified`、本地码 `helper_missing`（服务在两查之间消失，§4.4）与本地码 `helper_unavailable`（注册还在但 launchd 起不来助手，§4.4）也归到这里 | 文案说清是安装问题、不是网络问题 |
| `tun_start_failed` | `bad_request` / `config_*` / `rule_set_missing` / `runtime_missing` / `tun_start_failed` / `internal` | 显示具体原因 + 重试 |
| `unsupported_platform` | `availability` = `unsupported` | 明确说这个平台还不行，不说网络故障 |

**`details.wire_code` 必须原样带上 wire 码**，用于日志与问题上报；UI 不直接展示原码，可按码选文案。

### 4.4 本地错误（不跨线）

还有五类错误是**界面进程自己产生的**，不从特权侧返回，因此不是 wire 码。它们放在 `details.local_code`，**不得**混进 `details.wire_code`：

| `local_code` | 何时 | 映射到 UI 理由 |
|---|---|---|
| `timeout` | §1.3 的任一超时到点 | `tun_start_failed` |
| `peer_unverified` | 连上之后发现对端不是我们的服务：Windows 的 PID 与 SCM 不一致，或服务根本没在运行 | `helper_missing` |
| `helper_missing` | **竞态**：`availability` 判定就绪之后、真正 `call` 之前，服务被卸载或停止。Windows 的 `IpcError::HelperMissing` 正是这个场景。**不是** `transport_error`——连接从未建立，谈不上中断 | `helper_missing` |
| `transport_error` | 管道断开、帧长度非法、XPC 中断、回复解析失败 | `tun_start_failed` |
| `helper_unavailable` | **注册损坏**：`SMAppService.status()` 仍是 `enabled`，但 launchd 的 job 不存在或起不来（典型是 bundle 被覆盖安装后旧注册指向失效路径 `state = spawn failed`，或手动 `launchctl bootout` 后 BTM 记录残留、XPC 回 `Connection invalid`）。`start` 没拿到回复、紧随的 `status` 探测也拿不到时，调用方先尝试重新 `register`，失败再「注销 → 重新注册」，随后重试一次；仍失败才报这个码，文案要求重启系统或重装 | `helper_missing` |

`peer_unverified` 的 `message` 只说「服务没有正常启动」，**不说**发现了一个可疑进程——详细原因进日志，避免把探测结果回显给可能已经占了管道的进程。

`local_code` 与 UI 理由**同名不算冲突**：`helper_missing` 在两层都出现，但落在不同键上（`details.local_code` vs `details.reason`）。读的人只需记住：`local_code` 说的是「哪一步失败的」，`reason` 说的是「界面该显示哪一类」。

**macOS 的连接前预检探针**（`ensure_available`，契约常量 `HELPER_PROBE_DEADLINE = 3 s`）：注册状态为 `enabled` 时，客户端先发一次 `status` 探测；只有确认通道不可达才修复注册，避免等到 `start` 超时才暴露 `enabled` 注册与 launchd job 不一致。它与 `TUN_REPLY_DEADLINE_CONTROL`（10 s）不冲突：探针只回答「助手是否活着」，不等任何业务回复，所以用更短的期限；正常 `status` / `stop` / `restart` 请求仍按 10 s 契约期限。探针超时但 `launchctl print` 的 job state 仍为 `running` 时按「助手在忙」处理，不修复注册；`launchctl` 自身读不到（超时/不可用）时保守处理，也不据此判损坏。同一连接内的重复 `ensure_available` 在 1 s 窗口内复用上一次结论，不重复 probe/repair。修复后系统要求重新授权时按 `tun_denied` 处理——真机验收两条都算通过：修复后直接成功，或修复后进入授权引导。

**绝不降级成系统代理**：以上任何一条都不允许调用 `proxy.enable()`（`tun-mode.md` §8）。这条是 B5-04 的验收点。

---

## 5. 四条不变式

前三条由**特权侧**强制执行，调用方违约不能让特权侧降级或猜测；第四条**两侧各自执行**——客户端不验服务端，前面三条再严，配置也可能被冒充的服务整段收走。

### 5.1 不变式 1：请求里没有路径

配置文本里不允许出现任何文件路径。按键名判定：以 `_path` / `_file` 结尾、或包含 `certificate` 的键直接拒绝（`config_forbidden`）。

被**覆盖**而不是采信的两处：

| 键 | 处理 |
|---|---|
| `log.output` | 删除。日志路径由特权侧决定 |
| `route.rule_set[].path` | 覆盖。按 `tag` 从特权侧自己的目录取，取不到 → `rule_set_missing` |

### 5.2 不变式 2：配置走 allowlist

只放行生成器真的会产出的字段；**多余键拒绝，不是忽略**——忽略等于让它静静地影响特权进程的行为。

allowlist 以 `src-tauri/src/tun/protocol.rs` 的常量为唯一来源，两端共用同一份实现（`protocol::prepare_config` 平台无关）。`INBOUND_KEYS` 已包含 `stack` / `mtu` / `strict_route` / `interface_name`；将来若新增键，**必须同时加到 allowlist 并在本文登记**，不允许某个平台另抄一份。

#### 5.2.1 `stack` / `mtu` / `dns_mode` 必须显式写（1.1.0 / 1.2.0）

| 字段 | 值 | 不写会怎样 |
|---|---|---|
| `stack` | `gvisor`（两个平台相同） | sing-box 1.14 在 Darwin 上（`WithGVisor && !GSO`）默认落到 `mixed`：UDP 走 gvisor、TCP 走**系统栈的内核 NAT**。2026-11-09 实测：mixed 的 TCP 握手永远不完成——SYN 进了 utun4 没有 SYN-ACK，sing-box 侧零 `inbound connection`，用户侧就是「已连接但网页打不开」 |
| `mtu` | `9000` | Darwin 在非 Network Extension 模式下默认 65535（`protocol/tun/inbound.go`），MSS 变成 65495；64KB 段在真实 1500 路径上只能靠分片兜底，UDP 大包容易被中间设备丢掉 |
| `dns_mode` | `hijack` | 没有它，进入 TUN 的 DNS 要在嗅探之后才可能命中 `hijack-dns`；显式 hijack 让判定发生在连接建立之前（`JudgeFlow`），不依赖嗅探能不能识别出 DNS |

两个字段都必须出现在生成的配置里，不能依赖 sing-box 的平台默认值——默认值是随版本和运行形态变的，不是契约。

#### 5.2.2 连接期系统 DNS（1.2.0）

**连接期间，helper 必须把当前网络服务的系统解析器指向公网 DNS `223.5.5.5`**，断开时原样还原。

为什么必须做：

- `hijack-dns` 只能截住**进入 TUN** 的查询。macOS 默认用当前服务的 DNS（家庭网络就是路由器），查询从 en0 直接出去，永远不经过 TUN——`routing.md` 里「境外域名走 DoH over proxy」那套规则在运行时是死代码。
- 后果不是「解析失败」而是「解析到污染 IP」：境外域名被运营商 DNS 返回劣质/污染地址，代理再逐字拿这些 IP 去连。1.14 的 `sniff` action **没有** `override_destination`（`sing-box check` 会报 unknown field），嗅到的域名只参与路由匹配，不改变拨号目标。实测 Facebook / TikTok 慢即由此而来。

为什么是「排除表之外、且本身可用」的公网地址，而不是 TUN 对端（1.5.0）：

- 2026-11-11 真机：`172.16.0.0/12` 在 `FIXED_EXCLUDES` 里（`tun/mod.rs`），TUN 对端 `172.19.0.2` 正在其中。发往对端的查询命中排除路由、从物理网卡出去后黑洞：`scutil --dns` 显示 `nameserver[0] = 172.19.0.2`、helper 日志 `dns=165ms` 无 warn，但 sing-box 侧 `inbound DNS packet` **0 条**，用户侧国内外全部 `Resolving timed out`，停掉 VPN 立刻恢复。
- 公网地址不在排除表里，`auto_route` 会把它收进隧道，`dns_mode: "hijack"` 在 `JudgeFlow` 阶段直接回答，不依赖嗅探。
- 附带两个好处：国内用户路由器 DNS 是私网地址、本来就被排除表放过的情形一并解决；隧道失效时查询直接走物理网卡到 `223.5.5.5`，机器仍有解析，不会因 VPN 故障断网。
- 选 `223.5.5.5`（阿里）而不是 `1.1.1.1` / `8.8.8.8`：用户主体在中国大陆，后两者常被阻断或污染；这个地址同时承担兜底 DNS 的角色。**标准是「目标用户所在网络能解析」，不是「国际公认」。**

为什么不能用 `172.19.0.1`：它是 utun 自己的地址，内核当成本机地址走 lo0，包根本不会进 TUN。

**不成环依赖（1.5.1）**：sing-box 自己的上游 DNS 也可能配的是 `223.5.5.5`。它不会成环的前提是 `route.auto_detect_interface = true`——出站被绑在物理网卡上，发往 `223.5.5.5` 的上游查询不会再回到 utun。**不要删这个字段**；删了之后上游查询命中 TUN 的 `hijack-dns`，解析会自己咬自己。

实现约束：

- 用 per-service 的 `State:/Network/Service/<uuid>/DNS`（scutil），**不要**用 `networksetup`：服务名随系统语言变，UUID 不会。
- **`scutil` 用 `show`，不能用 `get`。** `get` 只把值读进会话里的 `d` 字典、不打印任何输出；用它解析永远是空，表现为「读不到当前网络服务」。2026-11-09 就是这么把连接整个弄挂的——别改回去。
- **失败不阻断连接（fail-open）**：DNS 是优化项，隧道才是产品。设置失败时先重试一次（服务刚起来时可能读不到），仍失败就照常返回成功，回 `dns_hijack.applied = false` + `reason`，日志打 WARN。
- **降级必须可见**：App 的状态快照带 `system_dns: "tunnel" | "unchanged"`，界面常驻一行说明「DNS 未接管：国外网站可能较慢」。**不允许**静默降级——那正是「连上了但国外网站慢」的原始症状。
- **幂等**：原始值只在**第一次**改写前记录；重复 `start` 不能把「我们设的值」记成原始值，否则再也恢复不回去。上一次连接崩溃遗留的**旧对端 `172.19.0.2`** 同样不算原始值——**只要它出现在当前列表里就摘掉**（激活时我们还没接管，此刻出现的它一定是旧版本残留），摘完为空则按「本来没有自定义 DNS」处理；但 `223.5.5.5` 是用户可能自己设的可用 DNS，**不**按残留处理，照常记为原始值，断开时写回。
- **收养残留（2026-12-10）**：**转发器模式（本次目标含回环）**下，当前服务里已经有**本 APP 的回环地址**、而本次还没有它的快照（上一代进程或上一次连接留下的）时，不能把它当原始值——先把该服务写成公网目标 `223.5.5.5`，再把 `223.5.5.5` 记为原始值，然后正常写入完整目标。这样即使后续写入失败或用户断开，也只会还原到可用 DNS，不会留下指向已停转发器的死回环。**system 模式不做**：不写回环时服务里的 `127.0.0.1` 只能是用户自己的本地解析器（往往正是转发器绑不上的原因），不能动。
- **恢复原样**：用户本来有自定义 DNS 就写回他的值。**原本没有服务级 DNS 时绝不能删键**——2026-11-11 真机验证：`remove State:/Network/Service/<uuid>/DNS` **不会**回落到 DHCP，`scutil --dns` 会变成「没有 nameserver、Not Reachable」，只能关开 Wi-Fi 才恢复。此时要写回一组可用地址：优先激活时记下的全局 DNS（`State:/Network/Global/DNS`），没有则写兜底 DNS `223.5.5.5` / `119.29.29.29`（阿里 / 腾讯）并在日志 WARN。写回的前提见 §5.2.3。
- 覆盖四条路径：正常 `stop`、子进程退出、helper 重启（进程 `atexit`）、强制重置网络（`restore_dns` 兜底）。
- 设置后**回读服务级 DNS 键**校验：键里含我们写入的 `223.5.5.5` 即算成功；`scutil --dns` 的 `resolver #1` 会被系统重排，只作诊断日志。不生效就恢复原状并报 `applied = false`（连接继续）。
- 恢复后 flush 系统 DNS 缓存。
- **反方向的 fail-safe 不放松**：恢复失败绝不能让 DNS 留在死地址上——回滚 + 强制重置兜底，这条不随 fail-open 改变。

#### 5.2.3 连接期复核与还原判定（1.3.1）

**复核（可观察行为，界面依赖）：**

- helper 由 `status` 路径与后台 watchdog（200 ms 周期）驱动复核，实际复核**至少间隔 5 秒**——两者都是高频路径，`scutil` 每次都要起进程。界面不可见时没有人轮询 `status`，复核不能只挂在 `status` 上。
- 只在连接运行中复核：停止（含子进程退出）后连接状态已清空，后台 tick 直接跳过，不会在还原之后再写系统 DNS。
- 判定依据：记录本次接管写入的**服务 id**，回读主服务的 id 与 `ServerAddresses`。主服务 id 与记录不同 → **一律迁移**（即使新服务里已经含全部目标，那也可能是上一次连接留下的残留，不能当成仍接管）；id 相同才按整组地址是否齐全判定。只查 `223.5.5.5` 不够：2026-12-10 真机里网络事件把键冲成 `[211.179.155.161, 223.5.5.5]`，次选还在但回环丢了，查询不再经转发器，被投毒域名整机不可用。
- 失效 → **按首次的完整目标列表自动重新接管**（`activate_with_targets`，幂等；快照属于旧服务时丢弃重采，重采时按 §5.2.2 收养残留回环），成功后 `applied` 恢复 `true`、清空 `reason` 并 flush 系统 DNS。重复接管失败会每 5 秒重试，但同一连接内同一失败原因只记一次日志，恢复成功后重置。
- 复核发现主服务已经换成另一个服务（换网络）：丢弃旧快照重采之前，先按旧快照还原**旧服务**的 DNS，再按新服务接管——即使新服务里已经含全部目标也要走这条路径（转发器模式下同时按 §5.2.2 收养残留回环；system 模式不动其中的 `127.0.0.1`）。停止时只还原 `saved.service`（新服务），不在这里清旧服务，那个接口的解析会永远指着已经停掉的转发器。这一步不跑还原后的解析验证，避免拖慢连接期复核；读不到主服务时不当作换网。
- 重接管期间不持有连接状态锁，`stop` 必须能立即拿到；写完发现连接已停止（代次未变）时，必须把刚写入的 DNS 还原掉，不残留我们的地址。
- 重新接管失败 → 保持 `dns_hijack.applied = false`，`reason` 写明这次写入失败的原因。前端可能直接展示这句话，改文案必须同步通知前端。
- **连接期间以接管优先**：用户手动改 DNS 会被下一次复核改回我们写入的地址组。这是有意的取舍——隧道期内系统解析必须经过转发器/公网目标，否则被投毒域名会让整机不可用。
- **双向**：复核发现键里重新出现我们写入的地址（用户把 DNS 改回来、网络恢复）→ `dns_hijack.applied` 回到 `true` 且 `reason = null`，不触发重新接管。降级不是单向闩锁，不能要求用户重连才消失。
- 读不到系统 DNS **不**判定失效：保留上一次结论，下个周期再查。
- 用轮询而不是 SCDynamicStore 通知是**有意的取舍**：当前 helper 没有可挂的事件循环，5 秒滞后够用。
- **复核结果必须写用户日志**：复核、迁移、重接管（含激活链路里旧服务还原 / 残留收养 / 重试失败）的诊断一律走 `note` / `note_for`，写进 `~/.veyl/helper-logs/helper.log`（同时保留 stderr 一份），禁止只 `eprintln!`。launchd 的 plist 没有 `StandardErrorPath`，真机上 stderr 无人接收——2026-12-10 排查「复核到底有没有跑」时 helper.log 里一条复核记录都没有，无法区分「没跑」和「跑了但失败」。

**还原判定（防串网、防断网）：**

- 写回原始值之前必须先回读该服务当前 DNS：**只有它仍等于我们写入的 `223.5.5.5`**，才写回快照里的原始值。
- 不相等（网络换了、服务键被 DHCP 重建、用户手动改过 DNS）→ **什么都不写**，只丢弃快照。**空键例外**，见下条。
- **空键（`ServerAddresses` 为空）→ 必须救援**：机器此刻没有任何解析。救援候选只能用「现读的全局 DNS」与兜底 DNS，**不得用快照**——快照属于旧网络，用了就是串网。
- **部分命中**：当前值含 `223.5.5.5` 但还有其他条目（用户在连接期间手动加过 DNS）→ 摘掉 `223.5.5.5` **与旧对端 `172.19.0.2`**、保留其余条目写回，搜索域沿用快照；只剩这些地址时改走救援。
- **有快照**且原本没有服务级 DNS（`had_state = false`）→ **不删键**，写一组可用地址：全局 DNS 快照优先，其次现读的全局 DNS，最后兜底 DNS `223.5.5.5` / `119.29.29.29`。
- **救援候选里排除我们自己**：快照与现读的全局 DNS 都要滤掉我们写入的 `223.5.5.5` 和旧对端。全局 DNS 键此刻就是从我们的键派生的——读回来只有我们自己的地址时若照抄，等于「还原」成自己，用户的 DHCP / 自定义 DNS 永远回不来。滤空后继续往下一级候选走，最后才落到兜底 DNS。
- **没有快照**（崩溃后重启）的清扫：只处理**整组恰好等于旧对端**（配置推得的对端或常量 `172.19.0.2`）的服务。`172.19.0.2` 也是常用私有网段地址，用户真把内网 DNS 设成它也合法，不能因为「包含」就在每次启动时整组换掉。
- **没有快照时不清 `223.5.5.5`**：它是真实可用的公网 DNS，用户也可能自己就设它；我们没有可靠标记能证明这个值是我们写的。没有标记就不自动清，宁可留一组能用的 DNS——机器仍能正常解析。这是「不误伤用户配置」优先于「收回残留」的取舍。
- **已知边界**：没有快照时，**清空的服务键不会被救援**——我们无法证明那个空键和自己有关，贸然写入公共 DNS 会覆盖用户的配置。这类机器需要重连一次（有快照路径）或关开网络自愈。
- **已知边界**：helper 崩溃后系统 DNS 可能停在 `223.5.5.5`，用户原始的自定义 DNS 丢失；机器仍能正常解析，用户可在系统设置里改回。这是上一条取舍的代价，接受。
- **已知边界**：用户把 `223.5.5.0/24` 加进自己的排除段时，发往 `223.5.5.5` 的查询会出隧道直连（不经过 `hijack-dns`），但 `system_dns` 仍报 `"tunnel"`——我们只核对键里有没有写入的地址，不核对路由表。 <!-- secret-scan:allow 文档示例 -->
- **已知边界**：用户如果原本就用 `172.19.0.2` 当内网 DNS，激活时会被当旧残留摘掉、无快照清扫时整组相等也会被替换。这是「旧版本的死地址必须清掉」与「不误伤」之间的取舍，取前者。
- **写后必须回读**：写回原值要求实际值等于期望值；救援要求实际值**命中候选之一**（只判「非空」会把旧对端当成功）。不一致就保留快照并报错，不得清空后放任。
- **还原后必须验证可用性**（1.7.0）：write / remove_peer / rescue 三条路径写完后，用**系统解析**（先 `dscacheutil -flushcache`，再 `dscacheutil -q host -a name cp.cloudflare.com`）确认解析真的可用；单次探测上限 1.5 秒、最多 2 次，验证合计不超过 3 秒；兜底写入 + flush + 二次验证另留 1.5 秒；整条停止路径压在 9 秒内（App 等 `stop` 回复的上限是 10 秒）。判据必须是 mDNSResponder 这条路径，**不是**直连 DNS 查询——2026-11-12 真机事故里，还原出来的原始 DNS 在隧道关闭后连续 63 秒解析不了，而路由与 mDNSResponder 都正常。探测前先清缓存：缓存里的旧答案会让已经不可用的 DNS 看起来正常。
- **验证结论只有三态**：`可用` / `不可用` / `本机离线`。**超时、无输出、命令失败一律算「不可用」**，不是「跳过」——真机上坏 DNS 的表现就是 `dscacheutil` 挂到超时，把它当放弃等于把用户留在不答的 DNS 上（2026-11-12 线上复现）。
- **先判有没有出口，再判解析**：`route -n get default` 非零退出且输出含 `not in table`（macOS 无默认路由时的真实输出），或默认路由在 `lo0` → **明确离线**：不覆盖用户 DNS、也不写公网地址。其它失败（命令不存在、权限、超时）算「判不出来」，**不能**当作离线，按在线继续验证——宁可多写一次公网，也不能把用户留在坏 DNS 上。
- **在线且还原值不可用 → 必须退公网兜底**：把服务级 DNS 写成 `PUBLIC_DNS`（`223.5.5.5` / `119.29.29.29`），搜索域沿用快照，flush 一次，再验证一次；二次仍失败只记 WARN，不再反复折腾。日志分支名 `fallback_public`，带上还原值、本机是否离线与写入的公网地址；验证行写成 `不可用（超时|无输出|命令失败）→ 已退公网`，不得出现「跳过兜底」这种既像成功又像放弃的措辞。兜底后下一次连接捕获到的「原始值」就是公网地址，这是可接受的——它至少可用。
- **已知边界**：探测域名 `cp.cloudflare.com` 在用户网络里被屏蔽时，会被判成「还原值不可用」而退公网；公网兜底本身是可用解析器，不会让机器失去解析，只是用户的自定义 DNS 被覆盖。
- **崩溃兜底扫描所有服务**：用 `list State:/Network/Service/.*/DNS` 枚举全部服务，命中上述「整组恰好等于旧对端」条件的改写——残留可能留在连接中换下来的旧服务上。
- **退出路径有总时限**：`atexit` 的还原整体 2 秒；**这个预算真的覆盖整条路径**——每次 `scutil` 与 `dscacheutil` / `killall -HUP mDNSResponder` 的实际超时都被钳到「剩余预算」与各自上限（1.5 秒）中的较小值，预算耗尽后跳过该步并打 WARN。launchd 等着旧进程退出，宁可少还原一步也不能卡死。
- 兜底 DNS 选阿里 / 腾讯而不用 `1.1.1.1` / `8.8.8.8`：理由见 §5.2.2。
- 反例一：把 Wi-Fi A 的 DNS（如 `192.168.1.1`）写进 Wi-Fi B（`192.168.43.x`），断连后完全解析不了。
- 反例二：删键期望回到 DHCP——实测机器直接失去解析，用户必须关开 Wi-Fi。
- 反例三：把系统 DNS 指向 TUN 对端 `172.19.0.2`——它落在排除段 `172.16.0.0/12` 里，查询出物理网卡后黑洞，整台机器解析超时（2026-11-11 真机）。

### 5.3 不变式 3：只收 tun 入站

- `inbounds` 里**只允许 `type: "tun"`**；出现 `mixed` / `socks` / `http` 等 → `config_forbidden`。
- `route.rule_set` 里**只允许本地 `type`**，不许远程引用。
- `experimental.clash_api` 的监听地址与 secret **由特权侧写死并覆盖**：只听 `127.0.0.1:49152–65535`，不许 `0.0.0.0` / `::`，secret 每次进程重新生成。

### 5.4 不变式 4：两端都先验对端，再读写消息

顺序**不可交换**，且**双向**：

1. 建立连接；
2. **服务端**校验客户端身份——在首次 `ReadFile` 之前；
3. **客户端**校验服务端身份——在首次 `WriteFile` 之前；
4. 两侧都通过**才**传输配置与回复；
5. 任一侧失败 → 关闭。服务端**一个字节都不读**，客户端**一个字节都不写**；两侧都不回错误明细（避免变成探测信道）。

**为什么客户端也要验**：Windows 的命名管道名字空间是全局的。服务没在运行时，同一用户的任意进程都可以先创建 `\\.\pipe\veyl-helper` 并冒充服务端——它收到的将是**带节点凭据的完整配置**，还能伪造「已连接」的回复。只靠服务端 ACL 挡不住这种情况，因为那时服务端根本不存在。

| | macOS | Windows |
|---|---|---|
| 服务端验客户端 | 连接建立时由 libxpc 完成（代码签名要求：`anchor apple generic` + bundle id + Team ID） | 连接后、首次 `ReadFile` 之前：客户端 PID → 持有进程句柄 → 镜像 SHA-256 与安装时钉住值比对（**不看路径**；Authenticode 代码保留给 W6，不参与准入） |
| 客户端验服务端 | 由 launchd 的 Mach 服务命名空间保证：未注册进程无法占用系统命名空间里的该名字 | **发送前**：`QueryServiceStatusEx` 的服务 PID 与 `GetNamedPipeServerProcessId` 比对；不一致或服务未运行 → `peer_unverified`，不发送配置 |
| 失败表现 | 连接被拒 | 服务端 `DisconnectNamedPipe`；客户端直接关闭 `peer_unverified` |

机制细节见 §1.2。

**信任根是「谁被安装时钉住谁可信」（原为「谁签名谁可信」），不是「谁在哪个目录」。** 客户端路径**不参与**身份判定：Windows 应用按 per-user 安装在 `%LOCALAPPDATA%\Programs\Veyl`，若要求客户端位于 `Program Files\Veyl`，我们自己的 App 会被自己的服务拒绝。客户端镜像路径只用于日志与诊断（`windows-tun.md` §3.2，2026-11-05 更正；哈希钉住 2026-12-02）。

**路径白名单只约束特权侧自己执行或加载的文件**：服务二进制、`sing-box.exe`、`wintun.dll`、规则归档、staging 与状态目录。一端是「进来的请求」（只看钉住哈希），另一端是「自己要读的文件」（必须锁路径），两者不是同一条规则，不要混用。

---

## 6. 平台差异集（最小）

回答「Windows 命名管道请求与 macOS XPC 请求能否完全同形」：**内容可以完全同形，承载不能**。下面六项是全部差异，多一项都算设计跑偏。

| # | 维度 | macOS | Windows | 能不能同形 |
|---|---|---|---|---|
| 1 | 帧 | XPC 自带消息边界 | 字节流，需要长度前缀（u32 小端） | 否（仅此一项涉及编码） |
| 2 | 连接生命周期 | create → call → release | connect → write → read → disconnect | **是**：都定成「一次连接一问一答」 |
| 3 | 对端校验（**双向**） | 两侧都由系统兜住：服务端由 libxpc 验签，客户端由 launchd 的服务命名空间保证 | 两侧都要自己写：服务端验客户端镜像哈希（安装时钉住），客户端把 SCM 的服务 PID 与 `GetNamedPipeServerProcessId` 比对 | 否（机制不同，顺序不变量相同） |
| 4 | 请求内容 | `method` + `config` 文本 | 同左 | **是** |
| 5 | 回复内容 | 同一组键 | 同左 | **是** |
| 6 | 配置值 | `interface_name` 留空；`stack: "gvisor"` / `mtu: 9000` | `strict_route` 额外为 `true`，Wintun 由 sing-box 自带；`stack` / `mtu` 同值；TUN 额外分配 IPv6 ULA（仅 Windows，避免 sing-tun 全机封禁 IPv6 回环）；**进入隧道的** IPv6 目的地由路由规则一律拒绝（排除表内的 v6 段直连物理网卡，属预期直连） | **是**（信封同形，值不同；都过同一份 allowlist） |

结论：**共享层只处理 `(method, config_text) → (ok, code, message, payload)`**，平台后端只负责把这三个值搬过承载并做对端校验。任何平台专属字段都不许进信封——需要平台差异时，写进配置文本，让 allowlist 管。

---

## 7. 实现边界

| 文件 | 职责 | 是否含平台 API |
|---|---|---|
| `crates/veyl-tun/src/protocol.rs` | 信封解析、allowlist、四条不变式 | 否 |
| `crates/veyl-tun/src/backend.rs` | `TunBackend` trait、`TunError`、`StartReply`、`TunSnapshot` | 否 |
| `crates/veyl-tun/src/xpc.rs` | macOS 承载 + 对端验签 | 是 |
| `crates/veyl-tun/src/privilege/smappservice.rs` | macOS 注册与状态 | 是 |
| `crates/veyl-tun/src/windows/pipe.rs` | Windows 承载 + 对端校验 | 是 |
| `crates/veyl-tun/src/windows/scm.rs` | Windows 服务安装/查询/启动 | 是 |
| `crates/veyl-tun/src/session.rs` | 会话状态、`TunLaunchMeta`、App 侧缓存 | 否（只依赖 trait） |

`tun/session.rs` **不得**再直接 `use super::xpc`（现状是直接依赖）。这是实施计划 `§1.1` 要求的「避免两套会话逻辑分叉」。

管道名、服务名、安装目录、launchd 标签与信任根是 **APP 身份**，不是隧道能力：它们由各 APP 在启动时注入 `veyl_tun::identity::Identity`（§2.3 参数化）。

---

## 8. 验收要点

| # | 可测断言 |
|---|---|
| 1 | 两端对同一份配置文本给出**相同**的 `config_*` 判定（同一组测试向量跑两遍） |
| 2 | 配置里塞 `log.output` / `rule_set[].path` / `mixed` 入站 / `0.0.0.0` 的 clash_api，四种都被 `config_forbidden` |
| 3 | 未连任何对端时向管道/服务发送配置，**不产生任何副作用**（无进程、无写盘） |
| 4 | `start` 连调两次：第二次成功，pid 变化，第一次的子进程已退出 |
| 5 | `stop` 连调两次：两次都 `Ok` |
| 6 | App 崩溃后重启，先登记 presence 租约，第一次 `status` 返回 `running: true` 且 `clash_api` 非 null；租约未登记（宽限期计时中）时按 §3.2 例外返回 `precondition_failed` |
| 7 | 用户拒绝授权后再次连接，`ensure_available` 会**再次**触发系统弹窗（`tun-mode.md` §8） |
| 8 | 任何 TUN 失败路径都不调用 `proxy.enable()`（B5-04） |
| 9 | `status` 不做磁盘校验、不遍历目录、不扫进程、不 spawn 进程；以 2s 间隔连续调用 5 分钟，进程数与文件 I/O 无增长（§2.1） |
| 10 | 服务未运行时，同用户进程先占住 `\\.\pipe\veyl-helper`：App 连接后必须判 `peer_unverified` 并关闭，**该进程收不到任何配置字节**，也拿不到连接成功的回复 |
| 11 | 客户端等回复超时 → 断开并报 `timeout`：`status` / `stop` 按 10 s、`start` 按 90 s（Windows 2026-12-05 起；macOS 一直 90 s）各测一次；服务端等首帧超时 → 断开，不产生进程、不写盘（§1.3） |
| 12 | 服务端 `start` 在 `TUN_REPLY_DEADLINE_START`（90 s）内写不完回复时，已 spawn 的 sing-box 被停掉、本产品 Wintun 适配器被清除，无孤儿进程/孤儿网卡（§1.3） |
| 13 | `restart`：收到 `{ ok: true }` 后 helper 进程以**退出码 75** 退出，launchd 拉起新映像；再次 `status` 的 `helper_build` 与重启前不同 |
| 14 | 旧 helper 收到 `restart` 返回 `bad_request`；调用方不重试、不崩溃，UI 显示「需要管理员重启」；`status` 的 `helper_build` / `helper_version` 缺失时按 `null` 解析，不报错（§1.1.1、§3.2） |

第 10–12 条与 §1.3 的四个超时常量是**最终值（2026-11-05 定稿；2026-12-05 调整 Windows `TUN_REPLY_DEADLINE_START` 为 90 s）**，实现按此验收；核对时以这两处为准，不要按其他文档里的旧数值。

---

## 9. 残余风险与已知局限

**登记，不假装已解决。** 三条里两条是 Windows 特有的，一条是威胁模型边界。

| # | 风险 | 影响 | 为什么不修 | 可能的收口 |
|---|---|---|---|---|
| R1 | **验签与运行镜像之间的 TOCTOU**：`WinVerifyTrust` 验的是路径**当下**的磁盘文件。同用户在进程启动后删掉/改名自己的镜像，换上与我们同一签名者的副本，验签就会对上一份并不在运行的文件通过（2026-12-02 起准入改为哈希钉住，面对同一 TOCTOU：比对的仍是镜像路径当下的磁盘字节，见 `windows-channel-auth-hash.md` §4） | 影响限于「其它代码借用已钉住客户端的字节身份连上服务」。服务不向客户端回传任何凭据，配置仍受 allowlist 与固定路径约束，所以拿不到凭据、也读不到别的配置 | 这类攻击的前提是攻击者已能在该用户会话里执行代码，那时它能做的比这更多。根治要读进程内映射的镜像并自行算哈希，还要跨 x64/arm64 各写一遍，成本高于收益 | 从进程句柄读已映射的镜像区段再验；或用受保护进程（`PROTECTED_PROCESS_LIGHT`，需 EV 证书与微软流程）。M5 / W2 真机验证时一并评估 |
| R2 | **`WTD_REVOKE_NONE` 的吊销语义**：验签不查 CRL/OCSP，已吊销的证书在本地仍会通过（2026-12-02 起仅适用于保留给 W6 的验签代码，不参与当前准入） | 证书吊销后，用旧签名签出的副本仍能连上服务，直到我们换证书 | 有意为之：吊销检查要联网，离线时会让 TUN 直接不可用——而 TUN 恰恰常在网络异常时最需要 | 改 `WTD_REVOKE_WHOLECHAIN` 并配缓存式检查；或在服务里内置「接受的最早签名时间」下限 |
| R3 | **客户端验服务端只到进程粒度**：PID 比对挡得住「冒充服务」，挡不住服务进程本身被管理员侧替换 | 无额外暴露：能替换 LocalSystem 服务的本来就是管理员 | 接受。威胁模型里管理员不是防御对象 | — |

macOS 侧没有 R1 / R2：XPC 的对端校验由 libxpc 基于连接上的审计令牌完成，不读路径、不依赖磁盘状态；签名有效性由系统在加载时判定。这也是 §6 第 3 项「机制不同」的实际含义——Windows 自己实现的那一侧，把 macOS 由系统兜住的保证接管过来，也就接管了它的边界。

## 10. 变更记录

### 1.14.0（2026-12-11，`proxy_exec`：helper 代跑系统代理批量写）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | §1.1 方法联合加 `proxy_exec`，信封键加 `commands`（`{"commands": [...]}`，UTF-8 JSON，上限 512 KiB / 256 条）；只有 macOS 实现，Windows 按 `Unsupported` 处理 | 新增方法 | 批次 2c `52a236a2`：常驻 helper 代跑 `networksetup`，安装 / 升级时授权一次，之后连接与断开不再逐条弹授权框 |
| 2 | 整批先白名单校验（只放行六个 `-set*proxy` / `-set*proxystate`）、再逐条执行，任何一条不合规整批零执行；执行第一条失败即停，回复 `written` 为失败前已成功条数；空批合法，用于能力探测（旧 helper 回 `bad_request`） | 语义补充 | 同上 |
| 3 | §1.3 补 `TUN_REPLY_DEADLINE_PROXY_EXEC = 60 s`；helper 侧单条 12 s、整批 45 s；整批在 helper 内全局锁串行，客户端超时后不得换路重写（两批 `networksetup` 会交错） | 超时与串行化 | 同上 |
| 4 | §4.2 错误语义：校验拒绝 `bad_request`（零执行）、执行中途失败 `internal`（带 `written`）；本文件版本升到 `1.14.0` | 元数据 | — |
| 5 | PAC 两个动词（`-setautoproxyurl` / `-setautoproxystate`）不在 `proxy_exec` 白名单：veyl-cli 关闭/还原 PAC 仍走本机 `networksetup`（必要时 `osascript`），是 handler/helper 路径正常连接、断开流程中唯一仍走直连提权的代理写入；进程外启动恢复与看门狗仍走直连；主客户端不处理 PAC | 语义补充 | 评审后决定：本版按例外处理；扩展白名单需改共享 crate，本版不做 |

### 1.13.0（2026-12-08，macOS 同机两产品 TUN 裁决：后连者生效）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | 新增 §2.3：macOS `start` 在自检与启动预算检查之后、spawn 之前，按「对方信任根下 `runtime/<64 位哈希>/sing-box` + 父进程为对方 helper 镜像」识别对方内核（`ps -axo pid=,ppid=` + `proc_pidpath`），`SIGTERM` 后等待退出 ≤5 秒，超时按 `tun_start_failed`（「清理失败：」开头）拒绝启动；接管失败绝不 spawn，不双隧道共存 | 行为新增（仅 macOS） | 2026-12-08 真机：主 App TUN 连接中再由 veyl-cli 连 TUN，两条 utun 瓜分路由表（utun4 172.19.0.1 / utun5 172.20.0.1），主 App 无任何感知 |
| 2 | §2.3 登记被接管方不会自动拉回内核的三条核实结论：helper 无内核监督重启；崩溃循环保护统计 helper 启动而非内核；客户端「启动时自动连接」只在启动时判断一次。对方助手在下一次 `status` 清状态并还原 DNS，客户端凭 5 秒对账回到未连接 | 行为说明 | 同上 |
| 3 | §2.3 登记已知局限：macOS 没有跨进程启动锁（同瞬间启动仍可能双隧道）；被接管方的 DNS 还原可能晚于接管方并摘掉双方共有的公网次选 `223.5.5.5`；两端需 ≥1.13.0 才互检，发版需两端同升 | 已知边界 | 评审 |
| 4 | §2.2 的「macOS 不受影响」改为指向 §2.3 | 元数据（同步） | — |
| 5 | 本文件版本升到 `1.13.0` | 元数据 | — |

### 1.12.0（2026-12-05，`status` 快照是连接状态的唯一事实源）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | §2 `status`：`status` 返回的快照是连接状态的唯一事实源；IPC 失败 / 无答复不是 `running: false`，不得据此判成断开；并发首次探测必须串行化：后到的调用方等先行探测给出结论，先行探测失败 / 未决时才自行探测，不得抢报「未运行」 | 语义补充 | 2026-12-05 真机：veyl-cli 的隧道被另一产品接管停掉后界面仍显示「已连接」；veyl 主应用在服务 IPC 扰动后一度显示「已断开」而内核仍在跑 |
| 2 | §1.3 新增「`status` 超时 = 不知道，不是断开」：保留上次已知状态、下一轮复核；后端确认在跑时本地「未连接」必须被纠正 | 行为补充 | 同上 |
| 3 | 本文件版本升到 `1.12.0` | 元数据 | — |

### 1.11.0（2026-12-05，Windows 同机两产品 TUN 裁决：后连者生效）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | 新增 §2.2：同一台机器上两个产品同时请求 TUN 时，后启动者的服务在自检与端口确认之后、spawn 之前停止先启动者的 sing-box 内核（Toolhelp 枚举、父进程为对方服务镜像、终止前在同一句柄核对镜像名、退出等待超时后复核存活）并定向移除其 Wintun 适配器（名字 → GUID；1168 / 87 视为已消失），然后再启动自己的内核；先启动者的客户端可能收到隧道被外部终止的断开状态。接管失败按 `tun_start_failed` 拒绝启动，不双隧道共存 | 行为新增（仅 Windows） | 2026-12 真机：veyl 与 veyl-cli 的 TUN 同时承载默认路由时，两个内核都健康、系统整体断网 |
| 2 | §2.2 登记已知行为：veyl-cli「启动自动连接」（默认关）开启时同样接管；睡眠唤醒重连可能在极端时序把隧道接管回来。并注明两端都 ≥1.11.0 才互检，旧版最后启动仍可能双隧道，发版需两端同升 | 已知边界 | 评审 |
| 3 | §1.3 Windows 锁预算补上冲突接管段（≤7 s：停对方内核 ≤5 s + 等适配器释放 ≤2 s），持锁合计 ≤87 s，仍低于 90 s 等锁上限；补充「等锁与锁内工作不叠加，waiter 超过回复预算按既有 late 回滚路径洁净失败、无孤儿」；§2.2 注明串行化只在真的持有锁时成立（等锁超时 / 建锁失败按降级路径继续） | 元数据（预算与边界澄清） | 评审 |
| 4 | 本文件版本升到 `1.11.0` | 元数据 | — |

### 1.10.0（2026-12-05，Windows start 串行化 Wintun 适配器创建，回复预算对齐 90 s）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | §1.3：Windows `TUN_REPLY_DEADLINE_START` 由 `30 s` 改为 `90 s`，与 macOS 对齐。Windows 的 start 不再是「纯 spawn」：回包前要先等跨进程 Wintun 适配器生命周期锁（最多 90 s，通常秒级）+ 内核就绪（Clash 控制口可应答，≤30 s）；锁内各段有界（check ≤30 s、清理设备 ≤10 s、就绪 ≤30 s、失败清理 ≤10 s，合计 ≤80 s） | 语义变更（破坏性） | 2026-12-05 14:10 真机：veyl 与 veyl-cli 两个内核几乎同时启动，Wintun 设备并发创建在驱动 / PnP 安装里卡死 90 秒，期间整机网络不可用；单独创建正常（同日 12:43 验证） |
| 2 | §2 `start`：Windows 例外——回包前等 Clash 控制口可应答；回复形状不变、调用方仍可自探，属更强保证 | 行为补充 | 同上 |
| 3 | §1.3「超时后必须核对」：Windows 例外——服务端 late 必回滚，`WinPipeBackend` 不做 `status` reconcile；回滚要求有界收尸（≤5 s）并再清一次本产品 Wintun 适配器（≤10 s），不留带路由的存活孤儿网卡 | 澄清 | 同上 |
| 4 | §8 第 11 / 12 条的超时数值随 §1.3 改为 90 s；第 12 条补「本产品 Wintun 适配器被清除」 | 验收同步 | 同上 |
| 5 | 本文件版本升到 `1.10.0` | 元数据 | — |

### 1.9.1（2026-12-03，本地码补 `helper_unavailable`；Windows TUN 补 IPv6 ULA）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | §4.4 新增本地码 `helper_unavailable`：注册仍在（`status` = enabled）但 launchd 的 job 不存在或起不来（覆盖安装后旧注册指向失效路径，`state = spawn failed`；或手动 `launchctl bootout` 后 BTM 记录残留、XPC 回 `Connection invalid`）。`start` 没回复且 `status` 探测也没回复时，调用方先尝试重新 `register`，失败再「注销 → 重新注册」，随后重试一次，仍失败才返回该码 | 补充 | 2026-12-03 真机：veyl-cli TUN 连接超时 / 0.5s `helper_missing`（`Connection invalid`），`SMAppService.status()` 仍为 enabled |
| 2 | §4.3 注明该本地码映射 UI 理由 `helper_missing`，文案要求「重启系统或重装」，不提示换节点 | 澄清 | 同上 |
| 3 | §1.3「超时不重试」增加唯一豁免：注册自愈完成一次修复后允许重发一次原请求（不循环，不是业务重试） | 澄清 | 同上 |
| 4 | §4.4 补充 macOS 连接前 3 s 预检探针（`HELPER_PROBE_DEADLINE`）：与 `TUN_REPLY_DEADLINE_CONTROL`（10 s）互不冲突；job state=running 时按「助手在忙」处理 | 补充 | 同上 |
| 5 | §1.3 表加入 `HELPER_PROBE_DEADLINE`（3 s，仅 macOS）；§4.4 补充 1 s 复用窗口、launchctl 读不到时保守处理、修复后进授权引导也算通过 | 补充 | 同上 |
| 6 | §6 第 6 行：Windows TUN 入站额外分配 IPv6 ULA `fdfe:7665:796c::1/64`——sing-tun 在「TUN 没有 IPv6 地址」时会给整机 WFP 加 IPv6 block（`ALE_AUTH_CONNECT_V6`），连 `::1` 回环一起封禁（WSAEACCES）；路由规则新增 `ip_version: 6` → `reject`，**进入隧道的** IPv6 目的地一律拒绝、不走节点（排除表内的 v6 段直连物理网卡，属预期直连）。macOS 配置逐字不变 | 行为变更（仅 Windows 配置值） | 真机复现：`strict_route: true` + 纯 IPv4 TUN 下，绑定 localhost→`::1` 的本地工具（wrangler 等）不可用 |
| 7 | §5.2 allowlist：`RULE_KEYS` 新增 `ip_version`（新的 IPv6 拒绝规则必须过 `prepare_config`；不同步会让 Windows helper 以 `config_forbidden` 拒绝整份配置） | 元数据（allowlist 同步） | 契约 §5.2：新增键必须同时进 allowlist 并在本文登记 |
| 8 | 本文件版本升到 `1.9.1` | 元数据 | — |

### 1.9.0（2026-12-02，Windows 通道鉴权改为安装时钉住客户端哈希）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | §1.2 / §5.4 / §6 第 3 项：Windows 服务端对客户端由 Authenticode 验签改为安装时钉住的 SHA-256 比对（`%ProgramData%\Veyl\state\client.sha256`）；Authenticode 代码保留给 W6，不参与准入；macOS 不变 | 行为变更（仅 Windows 准入机制） | `windows-channel-auth-hash.md`（2026-12-02 已机器验证） |
| 2 | 本文件版本升到 `1.9.0` | 元数据 | — |

### 1.8.1（2026-11-27，实现迁移到共享 crate）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | 实现从 `src-tauri/src/tun/` 迁到 `crates/veyl-tun/`，由主客户端与 veyl-cli 共用；§7 的路径随之更新 | 实现位置变更（契约语义不变） | `client/docs/client-apps-technical.md` §2.2 / §12 M0 |
| 2 | 管道名、服务名、安装目录、launchd 标签/plist、信任根、TUN 网段改为 APP 注入的身份参数（§2.3） | 参数化（主客户端取值不变） | 同上：两个 APP 并存时标识符冲突是安全边界问题 |
| 3 | 本文件版本升到 `1.8.1` | 元数据 | — |

### 1.8.0（2026-11-25，presence 租约时序与「即将被拆」信号）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | §3.2：租约断开、宽限期计时中时 `status` 回 `precondition_failed`，不再报 `running: true`；客户端不得接手、不得继续显示已连接 | 行为修正（破坏性） | 真机：新 App 在旧 helper 拆卸前 4 秒把隧道 adopt 成「已连接」，随后又跳回未连接（16:32 重启 --kill-existing） |
| 2 | helper 的 presence 宽限期由 `5 s` 改为 `20 s`；宽限期内开始新一轮 `start` 不拆隧道 | 语义变更 | 新 App 冷启动约 3.2 s，旧宽限只差 0.69 s 就拆掉了用户正在用的隧道 |
| 3 | App 侧 presence 登记提前到启动后台线程第一步（去掉 3 s 延迟），并发登记串行化；所有换租约先建新再放旧（连接路径要求新建成功），不制造 0 租约空窗 | 行为新增 | 同上：租约先于宽限到达，helper 撤销拆隧判定 |
| 4 | §4.2 补 `precondition_failed` 行（`status` 即将停止；`restart` 忙） | 文档补齐 | 该码早已在 `restart` 使用，表里一直缺 |
| 5 | 本文件版本升到 `1.8.0` | 元数据 | — |

### 1.7.0（2026-11-12，还原后验证与公网兜底）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | §5.2.3：write / remove_peer / rescue 还原后必须用系统解析（先清缓存，再 `dscacheutil -q host`）验证；单次 1.5 s、最多 2 次、验证 ≤3 s；兜底另留 1.5 s，整条停止 ≤9 s | 行为新增 | 2026-11-12 真机：还原出的原始 DNS 在隧道关闭后 63 秒不可解析，随后一次解析耗时 7.2 s；换回公网 DNS 后 0.014 s |
| 2 | §5.2.3：在线且还原值不可用 → 写公网兜底 `223.5.5.5` / `119.29.29.29`、flush、再验证一次；日志分支 `fallback_public`，带还原值与本机是否离线 | 行为新增 | 同上 |
| 3 | §5.2.3：验证超时、无输出、命令失败**一律算不可用**并执行兜底；原实现把超时当作「跳过兜底」，真机上把用户留在不答的 DNS 上 | 行为修正 | 2026-11-12 线上日志出现 `验证超时，跳过兜底` |
| 4 | §5.2.3：离线判定细分——`route` 非零退出且输出 `not in table`（或默认路由在 `lo0`）才算离线，不验证、不覆盖用户 DNS、不写公网；其它命令失败算「判不出来」，按在线继续 | 行为修正 | Wi-Fi 关闭时 `route` 正是非零退出 `not in table`，原实现按在线处理会覆盖用户 DNS |
| 5 | 本文件版本升到 `1.7.0` | 元数据 | — |

### 1.6.0（2026-11-11，start 超时覆盖冷启动）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | §1.3：macOS 的 `TUN_REPLY_DEADLINE_START` 由 `30 s` 改为 `90 s`（33 s 实测 runtime + 15 s 规则等待 + 25 s 准备/check + 余量）；Windows 仍 30 s，注明另行评估 | 语义变更（破坏性） | 真机冷启动：helper 用 38 s 完成，客户端 30 s 先超时，界面报失败但隧道已起来 |
| 2 | §1.3：新增「超时后必须核对」——`start` 超时不得直接判失败，先查 `status`（最多 10 s 宽限），已在跑就按成功接上，确认没起来才报 `timeout` | 行为修正 | 同上 |
| 3 | §1.3 的「四个值两端同一个数」改为「除 start 外两端同一个数」 | 契约澄清 | 平台冷启动成本不同 |

### 1.5.1（2026-11-11，复查收口）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | §5.2.3：救援候选（快照与现读全局 DNS）都排除我们写入的 `223.5.5.5` 与旧对端；滤空后继续往下一级走，不把自己当救援结果 | 行为修正 | 全局 DNS 读超时会让「还原」再写一遍 `223.5.5.5`，用户 DHCP 永远回不来 |
| 2 | §5.2.3：连接期复核改为**双向**——地址重新出现时 `applied` 回到 `true` 且清空 `reason` | 行为修正 | 降级是单向闩锁，用户改回来也要重连才消失 |
| 3 | §5.2.3：退出总预算真正覆盖整条路径（每次外部命令的超时钳到剩余预算，耗尽即跳过并 WARN） | 行为修正 | 契约写 2 秒，实际最坏约 7.5 秒 |
| 4 | §5.2.2：写明「上游也是 `223.5.5.5`，靠 `route.auto_detect_interface` 绑物理网卡才不成环」的依赖 | 约束澄清 | 复查指出缺了这条前提 |
| 5 | §5.2.3：新增两条已知边界（用户把 `223.5.5.0/24` 加进排除段时查询出隧道但界面仍报 `tunnel`；用户自己用 `172.19.0.2` 当内网 DNS 会被当残留替换） | 已知边界 | 复查要求写清 | <!-- secret-scan:allow 文档示例 -->
| 6 | §5.2.2：捕获原始值时**只要旧对端出现在列表里就摘掉**（不再要求整组相等），它排在 `nameserver[0]` 会让查询先等超时 | 行为修正 | 复查指出 `[172.19.0.2, x]` 永远清不掉 |
| 7 | 本文件版本升到 `1.5.1` | 元数据 | — |

### 1.5.0（2026-11-11，系统 DNS 改指公网地址）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | §5.2.2：连接期系统解析器由 **TUN 对端 `172.19.0.2`** 改为 **公网 DNS `223.5.5.5`**。对端落在 `FIXED_EXCLUDES` 的 `172.16.0.0/12` 里，查询被排除路由送出 TUN 后黑洞 | 语义变更（破坏性） | 真机：`scutil --dns` 已指向对端，sing-box 侧 `inbound DNS packet` 0 条，国内外全部 `Resolving timed out` |
| 2 | §5.2.3：复核与还原判定改为核对 `223.5.5.5`；`RemovePeer` 同时摘掉旧对端；**无快照清扫只清旧对端，不清 `223.5.5.5`**（它是可用公网 DNS，也可能是用户自己设的，没有可靠标记就不动）；新增「崩溃后 DNS 停在 `223.5.5.5`」的已知边界 | 行为澄清 | 同一次真机；不误伤用户配置优先于收回残留 |
| 3 | §5.2.2：原始值捕获不再把 `223.5.5.5` 当残留（用户可能自己就设它），只把旧对端当残留 | 行为澄清 | 同上 |
| 4 | 本文件版本升到 `1.5.0` | 元数据 | — |

### 1.4.2（2026-11-11，清扫收窄与命令时限）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | 本文件版本升到 `1.4.2`；§5.2.3 明确：`RemovePeer` 同时摘掉旧兜底常量、搜索域沿用快照；**无快照清扫只认整组恰好等于**（避免误伤把 `172.19.0.2` 当内网 DNS 的用户）；无快照时清空的服务键不救援，列为**已知边界**；`dscacheutil` / `killall` 也套 1.5 秒时限 | 行为澄清 | 复查指出会误伤用户 DNS、且 flush 无超时 |

### 1.4.1（2026-11-11，堵住剩余的空 DNS 路径）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | 本文件版本升到 `1.4.1`；§5.2.3 增补：**空键也走救援**（且不得用快照）、**部分命中**只摘对端地址保留其余、**写后回读**（救援要求命中候选而非「非空」）、崩溃兜底**扫描所有服务**、退出还原**总时限 2 秒**（单次 scutil 1.5 秒） | 行为澄清 | 复查发现仍有路径能把机器留在「没有 nameserver」 |

### 1.4.0（2026-11-11，还原不再删键）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | 本文件版本升到 `1.4.0`；§5.2.2/§5.2.3 的还原语义由「原本没有 DNS 就删键」改为**必须写回可用地址**（全局 DNS 快照优先，最后兜底 `223.5.5.5` / `119.29.29.29`） | 语义变更（破坏性） | 真机验证：删键不会回落 DHCP，机器直接失去解析，只能关开 Wi-Fi |
| 2 | 写入校验由「`scutil --dns` 的 resolver #1 是我们」改为「服务级 DNS 键含对端地址」；resolver #1 降级为诊断日志 | 行为澄清 | 解析器编号与顺序会被系统重排，旧判定会把成功当失败 |
| 3 | 激活时额外记录 `State:/Network/Global/DNS` 作为兜底快照 | 实现约束 | 断连时服务级没有原始值也要有东西可写 |

### 1.3.1（2026-11-09，连接期复核与还原判定）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | 本文件版本升到 `1.3.1`；§5.2.3 新增连接期复核：`status` 路径节流 5 秒、以「当前主服务 DNS 是否仍等于对端地址」判定、不一致时 `applied=false` + 固定原因「连接期间网络或 DNS 设置变了」 | 行为澄清 | 换 Wi-Fi 后界面还显示已接管，前端需要一个可依赖的约定 |
| 2 | §5.2.3 写明还原判定：仅当前值仍等于对端地址才写回原始值，否则删键交给 DHCP | 行为澄清 | 防止把 A 网络的 DNS 写进 B 网络 |

### 1.3.0（2026-11-09，DNS 接管改为 fail-open）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | 本文件版本升到 `1.3.0` | 元数据 | DNS 设置失败把整个 TUN 连接弄挂了 |
| 2 | `StartReply` / `TunSnapshot` 新增 `dns_hijack: { applied, reason }`；`status` 也回报，helper 重启后界面仍能说清有没有接管 | 字段新增 | 降级必须可见 |
| 3 | §5.2.2 改为 **fail-open**：激活失败先重试一次，仍失败就照常返回成功并回 `applied = false` + 原因；日志 WARN | 语义变更 | DNS 是优化项，隧道才是产品；一次 helper bug 不该让整个功能不可用 |
| 4 | 记录 `scutil` 必须用 `show` 不能用 `get`（`get` 不打印，解析恒为空） | 补充 | 2026-11-09 的实际故障根因 |
| 5 | App 侧状态新增 `system_dns: "tunnel" \| "unchanged"`，供界面常驻提示 | 字段新增 | 不允许静默降级 |

### 1.2.0（2026-11-09，连接期系统 DNS）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | 本文件版本升到 `1.2.0` | 元数据 | Facebook / TikTok 经代理仍很慢 |
| 2 | 新增 §5.2.2：连接期系统解析器指向 TUN 对端 `172.19.0.2`，断开原样还原；写明为什么不能用 `.1`、为什么用 per-service scutil、幂等与四条恢复路径、回读校验 | 约束新增 | 实测 DNS 全程不进 TUN，系统解析器一直是路由器 |
| 3 | §5.2.1 新增 `dns_mode: "hijack"`：让 DNS 劫持发生在 `JudgeFlow`，不依赖嗅探 | 约束新增 | 同上 |
| 4 | 新增方法 `restore_dns`（无参，幂等）：强制重置的兜底，旧 helper 返回 `bad_request` 时只记日志 | 新增方法 | helper 崩溃重启后原始快照会丢 |
| 5 | `INBOUND_KEYS` 新增 `dns_mode` | 元数据 | 与 §5.2 的 allowlist 同步 |

### 1.1.0（2026-11-09，TUN 显式 gvisor 与 MTU）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | 本文件版本升到 `1.1.0` | 元数据 | TUN 能连上但不通 |
| 2 | 新增 §5.2.1：`stack` 固定 `gvisor`、`mtu` 固定 `9000`，两个平台都显式写；写明不写时的默认值（Darwin 落 `mixed`、MTU 65535）与 2026-11-09 实测的 TCP 握手不完成 | 约束新增 | mixed 的 TCP 走内核 NAT，SYN 进 utun4 后没有 SYN-ACK，sing-box 零 `inbound connection` |
| 3 | §6 平台矩阵第 6 行改为「`stack` / `mtu` 两平台同值，Windows 另有 `strict_route`」 | 澄清 | 契约原来只把 `stack` 写成 Windows 专属 |
| 4 | `INBOUND_KEYS` 已含 `mtu` / `stack`，本次没有新增键 | 元数据 | — |

### 1.0.7（2026-11-05，helper 自更新与版本探针）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | 本文件版本升到 `1.0.7` | 元数据 | 后台组件需要可自助换新映像 |
| 2 | `TunSnapshot` 新增 `helper_build` / `helper_version`（`string \| null`），仅供诊断；旧 helper 不返回时按 `null` 解析 | 字段扩展 | 排障时需要知道线上跑的是哪个构建 |
| 3 | 新增方法 `restart`（无参）：回 `{ ok: true }` 后 helper `exit(75)`，由 launchd 拉起新映像 | 新增方法 | 产品负责人 2026-11-05 |
| 4 | 版本协商定为「认不认识 `restart`」：旧 helper 返回 `bad_request` 即旧版，**不增加版本号比较** | 语义 | 避免两套协商依据 |
| 5 | `TUN_REPLY_DEADLINE_CONTROL` 覆盖 `restart`（10 s）；错误码表注明旧 helper 的 `bad_request` 不是故障 | 补充 | 同上 |
| 6 | §8 新增验收 13 / 14（退出码 75、旧 helper 路径） | 验收 | 同上 |

### 1.0.6（2026-11-05，本地码补第四项）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | §4.4 新增本地码 `helper_missing`：`availability` 与 `call` 之间的竞态（服务被卸载/停止），Windows 的 `IpcError::HelperMissing` 即此场景；明确它**不是** `transport_error` | 补充 | 产品负责人 2026-11-05 |
| 2 | §4.3 注明该本地码仍映射 UI 理由 `helper_missing`，并说明 `local_code` 与 `reason` 同名不冲突（分属两个键） | 澄清 | 同上 |

### 1.0.5（2026-11-05，补一条映射）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | §4.3 的 `tun_denied` 增补来源：`HelperStatus::requires_approval`（macOS 已注册未批准）也归到这里，文案区别于「用户拒绝」，不新造第五种理由 | 补充 | 产品负责人 2026-11-05 |

### 1.0.4（2026-11-05，超时按方法拆分）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | `TUN_REPLY_DEADLINE` 拆为 `TUN_REPLY_DEADLINE_CONTROL`（`status` / `stop`，10 s）与 `TUN_REPLY_DEADLINE_START`（`start`，30 s）；连接 5 s、服务端等首帧 5 s 不变 | 修正 | 产品负责人 2026-11-05：Windows 首次 start 要复制约 78 MB 的 `sing-box.exe` 与 `wintun.dll`，10 s 会在慢盘、Defender 扫描、企业加密盘上误判超时 |
| 2 | §1.3 与 §8 第 10–12 条标注**最终值（2026-11-05 定稿）**，核对以此为准 | 标注 | 同上 |
| 3 | §8 第 11 条拆成 `status`/`stop`（10 s）与 `start`（30 s）两次超时测试 | 验收细化 | 同上 |

### 1.0.3（2026-11-05，W0–W2 评审补三处）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | **客户端必须验服务端**：连接后、发送任何字节前，把 SCM 的服务 PID 与 `GetNamedPipeServerProcessId` 比对；不一致或服务未运行 → 关闭，不发送配置（§1.2、§5.4、§6 第 3 项、§8 第 10 条） | 新增不变式 | W0–W2 评审：服务未运行时同用户进程可抢占同名管道，收走含凭据的配置或伪造回复 |
| 2 | **两端读取都要超时**：新增 §1.3 三个契约常量与「超时即回滚」规则，落成 §8 第 11、12 条 | 新增约束 | 同上：无限阻塞会让界面卡死在一个不存在的回复上 |
| 3 | 新增 §4.4 本地错误 `timeout` / `peer_unverified` / `transport_error`，与 wire 码严格分开 | 新增 | 同上：超时与验端失败必须可区分 |
| 4 | 新增 §9「残余风险与已知局限」：验签 TOCTOU（R1）、`WTD_REVOKE_NONE` 吊销语义（R2）、验端粒度（R3） | 登记 | 同上，明确「不假装已解决」 |
| 5 | 变更记录从前一节顺延为 §10（新增 §9 不打断已有 §8 引用） | 结构调整 | — |

### 1.0.2（2026-11-05，验收项落地）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | §2.1 把「`status` 便宜」落成可审查的判据（不哈希、不遍历、不扫进程、不 spawn），并新增 §8 第 9 条验收断言 | 约束 | 产品负责人 2026-11-05 |
| 2 | `windows-tun.md` §3.2 服务二进制名定稿为 `veyl-service.exe`，去掉 `veyl-helper.exe` 二选一 | 更正 | 同上（避免与 macOS helper 重名） |

### 1.0.1（2026-11-05，定向更正）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | Windows 对端校验改为**只看签名、不看客户端路径**（§1.2、§5.4、§6 第 3 项）：路径只写日志；路径白名单只约束特权侧自己执行/加载的文件 | 修正 | 产品负责人 2026-11-05；原规则会拒掉 per-user 安装的自家 App |
| 2 | 新增 §2.1「给将来接入留的口子（I2）」：trait 必须 object-safe、`start`/`stop` 是唯一状态入口、`status` 便宜可高频调用 | 约束 | 产品负责人 2026-11-05（I2 保留） |
| 3 | `windows-tun.md` §2.1 / §3.2 同步更正，并标注「2026-11-05 更正」 | 同步 | 同上 |
| 4 | 三文交叉核对的冲突清单一并落到 `docs/notes/tun-backend-contract-conflicts.md` | 记录 | 产品负责人 2026-11-05 |

### 1.0.0（2026-11-05，首版）

| # | 变更 | 类型 | 决议来源 |
|---|---|---|---|
| 1 | 定义 `TunBackend` trait 与语义（含 `start` 替换、`stop` 幂等、`status` 无副作用） | 新增 | 双平台计划 §1.1 |
| 2 | 错误码拆成 wire 码与 UI 理由两层；`already_running` / `not_running` 不予采用 | 修正 | 与现有实现和 `tun-mode.md` §8 对齐 |
| 3 | `TunSnapshot` 增加 `since` / `last_error`，并要求 `status` 返回 `clash_api` | 字段扩展 | 支持 App 崩溃接手与流量/延迟采样 |
| 4 | 明确 Windows 与 macOS 的承载差异只有 §6 的六项 | 澄清 | 回答「两端能否同形」 |
| 5 | 四条不变式落成可测断言（§8） | 约束 | `tun-privilege.md` / `windows-tun.md` §2.2 |
