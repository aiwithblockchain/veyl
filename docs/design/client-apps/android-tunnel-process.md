# Android 隧道独立进程（`:tunnel`）设计

> 日期：2026-12-23　状态：设计稿（评审通过后分批发实现）　范围：Android 客户端
>
> 本文不升跨端契约版本；`TunnelStatusUpdate` / `connection-changed` / `speeds-changed` 的 wire 形状保持不变。

## 1. 现状

当前 Android 的 Tauri UI、Rust 核心、Kotlin 插件、`VeylVpnService` 与 libbox 全在同一个应用进程：

- `Gen/android/.../MainActivity.kt` 的 `onDestroy()` 在划掉任务时同步调用 `TunnelRuntime.shutdown()`、删除明文配置快照、`applicationContext.stopService(VeylVpnService)`，必要时 `halt(0)`；Tauri 的 `run_return` 返回后 `_exit`。
- `VeylTunnelPlugin` 直接读写 `TunnelRuntime`、`CommandBridge`，并把 Tauri `Channel` 交给它们；`tunnelStart` 用 `startForegroundService(Intent EXTRA_CONFIG)` 把整份配置传给服务。
- `VeylVpnService` 与插件同进程；always-on 用 Keystore 密文 `always-on.config` / `always-on.profileId` 恢复。
- `client/docs/android-technical.md` §8.4 曾预留 `filesDir/veyl/running/config.json` / `status.json` 与进程内单例接缝，但代码里尚未实现这两份文件；当前真正跨进程可用的只有 `filesDir/veyl/tunnel-active` 活动标记和 always-on 密文。
- v0.1.5 划掉任务即停隧道并退进程，是为了避开旧退出路径里 `std::process::exit` 的 C/C++ 终止器与 WebView/HWUI、libbox（Go）线程竞争导致的 FORTIFY abort；同时清掉 AMS 的 start-requested 记录，避免按 crashed service 重启。

问题在于：UI 进程被杀（划掉任务、Home 后系统回收、低内存回收 UI 后台进程）时，隧道与前台服务一起消失，系统还会显示 VPN 已断开通知。产品要求是：**Android 上 UI 进程死亡不影响隧道与前台服务；只有应用内断开或系统撤销 VPN 才断开；系统设置里强行停止不在保证范围**。

## 2. 目标与非目标

**目标**

1. 将 `VeylVpnService`、`TunnelRuntime`、libbox、`CommandBridge`、`CommandServer/CommandClient`、`PlatformInterface` 全部放到独立进程 `:tunnel`；UI 进程只保留 Activity、Tauri/WebView、Rust 核心、插件代理和通知权限 UI。
2. 划掉任务、UI 进程死亡、重开 App 都不停止隧道；重开 App 能恢复 CONNECTED/FAILED 状态，能继续热切换、测速、断开。
3. 通知「断开」在 UI 进程不存在时仍能停止隧道。
4. always-on 恢复在无 Activity/无 UI 进程时仍由系统拉起 `:tunnel` 完成；恢复失败保留错误可见性。
5. 不把订阅令牌带进 `:tunnel`；配置与密钥跨进程传递保持最小权限、版本化、可失败。

**非目标**

- 不改 iOS；不改产品交互与文案；不改 `profiles.json` 与 Rust 业务存储格式。
- 不保证「系统设置里强行停止」后隧道存活（Android 不允许；强行停止也会禁用 always-on 直到用户重新打开 App）。
- 不做无 always-on 时的隧道进程自动重连：系统回收 `:tunnel` 进程即停止 VPN；有 always-on 时由系统按既有策略重新拉起。
- 不新增跨端契约版本；不新增 UI 功能。

## 3. 进程边界与所有权

### 3.1 进程分工

| 组件 | 进程 | 职责 |
|---|---|---|
| `MainActivity`、Tauri WebView、Rust `Store` / `Service` / `Tunnel` | 默认 UI 进程 | UI、订阅拉取、装配配置、`profiles.json` / `secrets/` 写入、VpnService 授权弹窗、通知权限弹窗 |
| `VeylTunnelPlugin`（改造为薄代理） | 默认 UI 进程 | Tauri 命令入口、参数解析、`VpnService.prepare` + Activity 授权、通知权限、密钥读写与 `tunnelStage`、调用 `TunnelClient` 做 IPC、把事件转交 Tauri `Channel` |
| `TunnelClient`（新增，UI 进程单例） | 默认 UI 进程 | `bindService` 到 `TunnelControlService`、AIDL 代理、回调注册/注销、binder death 处理、重连 |
| `TunnelControlService`（新增，AIDL 服务） | `:tunnel` | 暴露 `ITunnelControl`，校验状态/授权阶段命令与启动令牌，转交 `VeylVpnService` / `TunnelRuntime` / `CommandBridge`，维护回调列表；手动启动时不读取也不删除 `config.json` |
| `TunnelRuntime`、libbox `CommandServer` / `CommandClient`、`CommandBridge`、`PlatformInterface` | `:tunnel` | 五态状态机、授权/启动看门狗、libbox 生命周期、热切换、URLTest、TUN fd、`protect(fd)`、自身包排除 |
| `VeylVpnService`、`TunnelState.kt` 里的 `TunnelNotification` 构建器 | `:tunnel` | `VpnService.Builder`、前台通知、系统授权撤销、always-on 恢复、`restoreToken`、看门狗、手动启动交接文件的唯一消费者（`ACTION_START` worker 读取/校验/删除）、FAILED 保活服务收尾 |
| `TunnelConfigStore`（读写分离） | UI 写；`:tunnel` 只读 | always-on 加密配置；`:tunnel` 仅在无 UI 恢复时读取 |
| `KeystoreSecrets`（读写分离） | UI 独占写/轮换；`:tunnel` 只读 | UI 管理订阅令牌与 always-on 密文；`:tunnel` 只能用既有 alias 做只读解密 |
| `TunnelNotifications.kt`（实际类名 `StatusChannelSender`） | 默认 UI 进程 | 现有文件并未实现通知构建；它只把状态投递到 Tauri `Channel`，归 UI 代理使用，不进入 `:tunnel` 进程。通知构建在 `TunnelState.kt` 的 `TunnelNotification` |

### 3.2 硬边界

- UI 进程的代码不得引用 `TunnelRuntime`、`CommandBridge`、`PlatformInterface`、libbox 类；`MainActivity` 不得 import `VeylVpnService` / `TunnelRuntime`。
- 插件 `load()` 不得因为 UI 进程里“看到 IDLE”而取消通知：通知由 `:tunnel` 的 `VeylVpnService` 独占创建与取消。删除现有 `plugin.load` 里 cancel 通知的分支。
- `:tunnel` 不得读取 `filesDir/veyl/secrets/` 下订阅令牌对应的 account；它只读取 always-on 密文。服务层不接触订阅令牌。
- `:tunnel` 不得触碰 Tauri `Channel`、WebView、Rust `Store`；所有外部输入经 AIDL 或文件交接进入。
- 单一写者规则（见 §5）：同一份共享文件只允许一个进程写；避免两个进程各自持有“内存锁”却互相覆盖。

### 3.3 文件与目录所有权

| 路径（均在应用私有 `filesDir`） | 写者 | 读者 | 说明 |
|---|---|---|---|
| `veyl/running/config.json` | UI 进程（插件） | `:tunnel` 的 `VeylVpnService` 唯一消费 | 手动启动的配置交接，带版本、令牌、大小上限；`TunnelControlService` 只传 token/profileId，不读不删 |
| `veyl/secrets/always-on.v2` | UI 进程（Keystore，原子替换） | `:tunnel` 只读 | always-on 加密信封；旧的 `always-on.config` / `always-on.profileId` 只做迁移回退 |
| `veyl/secrets/<其它 account>` | UI 进程 | UI 进程 | 订阅链接令牌等；`:tunnel` 不可读、不得读 |
| `veyl/speeds.json` | `:tunnel`（`CommandBridge` 原子 rename） | UI 进程只读 | 原有测速缓存格式不变；UI 只读缓存，不写 |
| `veyl/tunnel-active` | `:tunnel` | `:tunnel` | 原有活动标记，用于 crashed-service / 无配置启动清理 |
| `configuration.json`（libbox 明文快照） | `:tunnel`（libbox） | `:tunnel` 清理 | 原有 best-effort 删除，规则保持 |
| `veyl/running/status.json` | 不采用 | 不采用 | 见 §5.3：状态不做磁盘持久化 |

Android Keystore 的 alias `veyl-tunnel-secrets` 属于同一 UID，同包的所有进程都能在既有 alias 上做加解密；但 alias 的创建、轮换和密文文件删除**只允许 UI 进程做**（§5.2）。

## 4. 进程与 IPC 契约

### 4.1 方案比较

| 方案 | 结论 | 理由 |
|---|---|---|
| AIDL + `bindService`（选型） | 采用 | 同步命令能直接带回结果与错误码；`oneway` 回调做状态/测速推送；binder death 可检测；同 UID、`exported=false` 权限面最小；Android 24+ 全支持 |
| Messenger | 不采用 | 所有结果都要手工做请求 id + reply 关联、超时与取消；阻塞式 `tunnelStart` / `speedTest` 语义绕远路；回调死亡清理不如 AIDL 直接 |
| 文件 + 广播/轮询 | 不采用 | 命令相关性、并发去重、超时与结果码都靠自造协议；广播在 Android 8+ 有后台与隐式限制；轮询耗电且延迟不可控。仅保留**配置交接文件**这一种单次输入 |
| 直接基于 `VpnService.onBind` 暴露自定义 Binder | 不采用 | `VpnService` 的 `onBind` 是系统 VPN 授权通道，混入自定义 Binder 风险高；拆出独立的 `TunnelControlService` 更干净 |

### 4.2 AIDL 接口

新增 `android/src/main/aidl/xyz/dessage/veyl/tunnel/`：

```aidl
// ITunnelCallback.aidl
oneway interface ITunnelCallback {
    void onStatus(String statusJson);
    void onSpeedSnapshot(String snapshotJson);
}
```

```aidl
// ITunnelControl.aidl
interface ITunnelControl {
    /** 注册回调并返回一份 fresh 当前状态 JSON（同一时刻只保留 UI 进程的最新回调）。 */
    String subscribe(ITunnelCallback callback);
    void unsubscribe(ITunnelCallback callback);

    /** fresh 当前状态 JSON，不注册回调。 */
    String tunnelStatus();

    /** 进入 CONNECTING/requesting_permission（准备弹系统授权）；55 s 授权超时归 :tunnel。 */
    String beginPermission(String attemptToken, String profileId);

    /** 授权通过：requesting_permission -> starting_service 并放行一次 tunnelStart，启动 55 s 看门狗。 */
    String permissionGranted(String attemptToken);

    /** 取消/拒绝/弹窗拉起失败：仅作废匹配 attemptToken 的等待态，回到 IDLE。 */
    String permissionAborted(String attemptToken, String reason);

    /** 接受启动请求（立即返回 accepted/错误），真正 CONNECTED/FAILED 通过状态回调到达；不读交接文件。 */
    String tunnelStart(String token, String profileId);

    /** 请求停止（立即返回 accepted/错误），IDLE 通过状态回调到达；FAILED 但服务存活时也停服务。 */
    String tunnelStop();

    String selectOutbound(String group, String outbound);
    String speedTest(String tagsJson);
}
```

所有返回 `String` 的命令统一返回紧凑 JSON 信封（不把错误码塞进异常）：

- 成功：`{"ok":true}`，或 `selectOutbound` 沿用 `{"ok":true}`。
- 失败：`{"ok":false,"code":"<错误码>","message":"<可读原因>"}`。`speedTest` 成功为 `{"ok":true,"results":[...]}`；`tunnelStatus` / `subscribe` 直接返回状态 JSON（非信封）。
- 现有错误码：`invalid_argument`、`invalid_state`、`not_ready`、`not_found`、`select_failed`、`urltest_failed`、`TUNNEL_START_FAILED`、`TUNNEL_STOP_FAILED`、`TUNNEL_STOP_TIMEOUT`、`TUNNEL_START_TIMEOUT`、`VPN_PERMISSION_DENIED`。
- 新增的内部拒绝码：`start_in_progress`、`config_invalid`、`permission_expired`、`TUNNEL_CONFIG_CORRUPT`（内部状态/错误标识，插件映射回现有 Tauri reject 语义：`start_in_progress` / `invalid_state` 保持原码，`config_invalid` → `TUNNEL_START_FAILED`，`permission_expired` → `TUNNEL_START_TIMEOUT`，`TUNNEL_CONFIG_CORRUPT` 作为 always-on FAILED 状态的 `error.code` 原样透传；Rust `TunnelError` 不新增 wire 码）。

**授权阶段契约（P1-3）**

- 插件在本地的唯一授权动作是 `VpnService.prepare(activity)` 与 `startActivityForResult`；不再在 UI 进程维护 `requesting_permission` / `starting_service` 状态，也不合成带假 `updatedAt` 的状态。所有授权/启动状态迁移只由 `:tunnel` 的 `TunnelRuntime` 产生并推给 Rust。
- `prepare` 返回 null（已授权）时不调用 `beginPermission`，直接走 `tunnelStart`；返回 Intent 时先 `beginPermission(attemptToken, profileId)`，被拒（已有连接/启动在飞）则不弹授权；授权弹窗期间每 55 s 由 `:tunnel` 的 `consentTimeout` 收敛到 FAILED `TUNNEL_START_TIMEOUT`，并把 FAILED 状态经回调送出。
- `permissionGranted(attemptToken)` 只接受当前匹配的 attempt 且状态仍为 `requesting_permission`；成功后推进到 `starting_service`、置 `startApproved=true`、启动 55 s 启动看门狗。已超时（FAILED）或不匹配的迟到结果返回 `permission_expired` / `invalid_state`，插件不得再写交接文件或调用 `tunnelStart`。
- `permissionAborted(attemptToken, reason)` 只作废匹配 attempt 的 `requesting_permission` 或已放行但尚未被服务接手的 `starting_service`，取消看门狗并回 IDLE；未知/过期 attempt 忽略，不覆盖新连接或已 FAILED 的原因。插件在用户拒绝、授权弹窗拉起失败、结果参数丢失、Activity 取消、授权通过后本地文件写入失败时调用；UI 进程直接死亡时由 `:tunnel` 的 55 s 超时收尾。
- 插件对挂起的 `tunnelStart` Invoke 做**单次结算**（按 `attemptToken` 记录 settled）：订阅回调收到该 attempt 的 FAILED（尤其 55 s `TUNNEL_START_TIMEOUT`）时立即 reject 该 Invoke 并标记结束；随后晚到的 Activity 回调只做尝试清理（调用 `permissionAborted`，无匹配状态时忽略），不再二次 resolve/reject，不调用 `tunnelStart`。
- 与 Rust `Tunnel::connect` 的 60 s `start_timeout` 协调：`:tunnel` 的授权超时 55 s 先触发，把 FAILED（`TUNNEL_START_TIMEOUT`，含授权超时文案）推给 Rust/插件；插件观察 `tunnelStart` 对应的订阅状态立即 reject，Rust 在 60 s 到达前收到结果并退出 connect。Rust 的 60 s 只作为 `:tunnel` 回调链路失效/进程死亡时的外层兜底；UI 进程死亡或 binder death 时插件无法 resolve 也无所谓，重开 App 以 `subscribe` 对账为准。用户超过 60 s 才点「允许」的迟到 Activity 结果因 attempt 已过期被拒绝，不会在 Rust 失败后又启动隧道。

**线程与大小**

- `TunnelControlService` 的 AIDL 方法在 binder 线程池执行；`selectOutbound` / `speedTest` 允许阻塞（内部仍是 libbox 同步调用），但不得在 binder 线程里阻塞 60 s 等启动完成：`tunnelStart` / `tunnelStop` 只接受命令并立即返回，等待结果由 UI 插件监听状态完成。
- Kotlin 插件不得在 Android 主线程做同步 AIDL 调用或 `bindService` 等待：`@Command` 收到后切到单线程 executor；结果与 reject 回主线程投递（`speedTest` 现有 worker 线程模式推广到所有隧道命令）。
- 配置正文不走 Binder（Binder 事务有约 1 MB 上限，配置含节点凭据且可能随规则集增长）；`tunnelStart` 只传 `token` + `profileId`，正文由 `:tunnel` 从交接文件读取。
- 状态/测速回调都是 `oneway`，UI 进程死亡或回调抛异常不会阻塞 `:tunnel`；回调列表在隧道进程主线程或专用锁内维护，发送前移除 dead binder。UI 侧对 `TunnelControlService` 的 binder 设 `linkToDeath`，死亡时清理本地代理状态。
- **Android 12+ 前台服务启动限制前提**：手动连接只能由前台用户动作触发。`VpnService.prepare`、系统授权弹窗与 Activity 必须在 UI 前台完成；授权后由 `TunnelControlService` 在 `:tunnel` 内调用 `startForegroundService` 也必须仍处于这次前台用户交互的窗口内。若用户点连接后立刻按 Home/锁屏，系统可能抛 `ForegroundServiceStartNotAllowedException`：`VeylVpnService` 尚未启动时也要把 runtime 收敛回 FAILED/IDLE、返回 `TUNNEL_START_FAILED` 并清理交接文件，不得崩溃或留下 CONNECTING；真机验收加「点连接后立刻 Home/锁屏」项（授权前与授权后两种）。always-on 的拉起由系统发起，不受该限制。

### 4.3 状态 wire 与 Rust 桥的改动

状态 JSON 保持现有 `TunnelStatusUpdate` 形状：`state` / `substate` / `profileId` / `node`（已打码）/ `error` / `updatedAt`（ISO-8601 UTC，严格单调递增）。本轮不新增字段，不传配置、节点地址、令牌。

现有 `MobileTunnelHost` 只在 `host.start()` 时创建 Tauri `Channel` 并把它们放进 `tunnelStart` payload。Android UI 进程重启而隧道仍在运行时，Rust 不会再调 `host.start()`，只靠 `reconcile_connection()` 调一次 `status()`——这样后续通知「断开」、系统撤销、失败等推送没有通道可送达 Rust。但 `MobileTunnelHost` 是 Android 与 iOS 共用的，`bridge.rs` 改动必须按平台隔离，**不能改变 iOS 的 payload 或要求 iOS 实现 `tunnelListen`**：

- `MobileBridge` trait 增加能力查询 `fn supports_persistent_listen(&self) -> bool { false }`（默认 false）。Android 的 `client/Android/src-tauri/src/host.rs` 的 `TauriBridge` 覆写为 `true`；iOS 的 `client/iOS/src-tauri/src/mobile.rs` 不改，保持默认 false，因此 iOS payload 与现有行为逐字节不变。
- **Android 路径**（`supports_persistent_listen() == true`）：`MobileTunnelHost` 增加 `ensure_subscribed()`，首次 `status()` / `reconcile()` / `start()` 创建并缓存 `Channel<TunnelStatusUpdate>`、`Channel<SpeedSnapshot>`，调用 Kotlin 新命令 `tunnelListen { statusChannel, speedChannel }` 一次；`tunnelStart` payload 只含 `{config, profileId}`，不再携带 Channel；之后 `status()` 先确保已订阅再查询。
- **iOS 路径**（`supports_persistent_listen() == false`）：完全保持现有行为——不调用 `tunnelListen`；`status()` 只调 `tunnelStatus`；`start()` 创建并缓存两个 Channel，payload 仍为 `{config, profileId, statusChannel, speedChannel}`，由 iOS 插件的 `tunnelStart` 接收；状态/测速仍由这两个 Channel 回传。
- Kotlin `VeylTunnelPlugin` 新 `@Command tunnelListen`：保存 Channel，经 `TunnelClient.subscribe` 绑定并注册 AIDL 回调；收到 `subscribe()` 返回的当前状态立即投递一次到 `statusChannel`，之后 `onStatus` / `onSpeedSnapshot` 转到对应 Channel。
- 这样 Android 重开 App 时 `reconcile_connection()` 先触发订阅并拿到当前 CONNECTED 快照，后续状态与测速推送仍然联通；iOS 不受影响。Rust 的业务 `Service` / `Tunnel` 状态机与 wire 模型不变；只改移动桥的订阅时机、Android `host.rs` 能力声明与 Kotlin 插件命令面。
- 测试设计必须覆盖两条路径：Android 路径断言 `status()` 只发一次 `tunnelListen`、`tunnelStart` payload 无 Channel；iOS 路径断言从不发 `tunnelListen`、`tunnelStart` 仍带 `statusChannel`/`speedChannel` 且状态/测速经 Channel 生效。

> 计时 `since`：本轮保持现有 wire 不加字段；「UI 重开计时从重开时刻起算」先列待产品/验收确认，若确认不能接受，后续小批在 `TunnelStatus` / `TunnelStatusUpdate` 增加可选 `since`（向后兼容，旧端忽略）再实现（见 §12.8）。

## 5. 跨进程交接契约

### 5.1 手动启动配置：`veyl/running/config.json`（版本 1）

UI 进程在授权通过后、调用 `TunnelControlService.tunnelStart` 前，把本次启动配置原子写入该文件：

```json
{
  "version": 1,
  "token": "<每次启动生成的唯一令牌，如 UUID>",
  "profileId": "<当前配置 id>",
  "writtenAt": "2026-12-23T00:00:00.000Z",
  "config": "<装配好的 sing-box JSON 字符串>"
}
```

规则（**单一消费者 = `VeylVpnService` 的 `ACTION_START` worker**）：

- `TunnelControlService.tunnelStart(token, profileId)` 只做状态守卫（`invalid_state` / `start_in_progress` 等）并向同进程 `VeylVpnService` 发 `ACTION_START`（Intent 只带 `token`、`profileId`）；**不读也不删 `config.json`**。避免 broker 删除后 service 拿不到配置，也避免两处各自维护消费逻辑。
- **原子写**：UI 写 `config.json.tmp` 再 rename 为 `config.json`；同 UID 私有目录，沿用 `allowBackup=false`。写前先删除同目录残留 `.tmp`。
- **大小上限**：解码后上限 2 MiB（超过按 `config_invalid` 拒绝），防止异常配置拖垮 Binder 之外的磁盘交接与 libbox 启动；正常订阅（512 KiB 响应上限 + 本地装配壳）远低于此值。
- **`VeylVpnService` 消费规则**（`ACTION_START` 先 `startForeground`，worker 调 `TunnelConfigHandoff.consume(token, profileId)`）：
  1. 文件不存在 → 失败 `TUNNEL_START_FAILED`（缺启动配置），**不删除**（无文件可删）。
  2. 文件损坏/无法解析/信封版本不认识/缺字段/超过大小上限 → **删除文件**，失败 `config_invalid`（插件映射 `TUNNEL_START_FAILED`）；先解析到内存再删，避免启动失败留下明文凭据。
  3. 信封可解析但 `token` 与入参不一致 → 视为被更新的一次启动覆盖，**不删除文件**，本次启动失败 `invalid_state`，不得用旧/新令牌的配置启动；文件留给对应 token 的那次启动。
  4. `token` 匹配 → 校验信封内 `profileId` 必须与入参完全一致；不一致则**删除文件**（该 token 已被本次消费）并失败 `config_invalid`；一致则读出配置到内存后立即删除文件，再把内存配置交给 `TunnelRuntime.start`。
- **UI 侧清理边界**（不抢服务消费者的文件）：`TunnelControlService.tunnelStart` 返回任何拒绝（如 `invalid_state` / `start_in_progress` / `permission_expired`）、`startForegroundService` 抛异常（含 FGS 后台限制）或授权前本地失败时，服务没有消费文件，插件按**自身 token 匹配才删除** `config.json`（不匹配说明已被更新的启动覆盖，不能删）；启动失败由 service 在 token 匹配路径删除；`tunnelStop`、`VeylVpnService.onDestroy` 清理残留；UI 下次启动覆盖写并清 `.tmp`。
- **残留下清**：UI 每次新 `tunnelStart` 覆盖写；`tunnelStop`、隧道失败收尾、`VeylVpnService.onDestroy` 都尝试删除；系统无配置启动（null Intent）不读此文件（always-on 只读加密存储）。
- **系统重投递**：`START_NOT_STICKY` 下系统重启不会带上次 `ACTION_START`；即使出现带旧 token 的重投递，文件已消费/删除，按缺配置失败，不会误连旧配置；若此时文件已是新 token，命中规则 3 不删新文件。
- 手动启动不把配置塞进 Intent；Intent 只带 `ACTION_START`、`token`、`profileId`。

### 5.2 always-on 配置：`always-on.v2`（版本 1）与 Keystore 只读边界

现有 `always-on.config` + `always-on.profileId` 两个 account 的写入不是原子的（先 config 后 profileId），且密文读取失败时 `KeystoreSecrets.get()` 会删除文件并可能轮换 alias。拆进程后 `:tunnel` 恢复时必须避免互相破坏：

- 新格式使用单个 Keystore account `always-on.v2`，明文信封为：

```json
{
  "version": 1,
  "profileId": "<配置 id>",
  "config": "<sing-box JSON 字符串>",
  "savedAt": "2026-12-23T00:00:00.000Z"
}
```

先写一个 account 的密文（`KeystoreSecrets.set` 内部仍是 tmp + rename），把「配置 + profileId」做成一个原子可读单元，消除跨进程半写窗口。

- UI `TunnelConfigStore.save(context, config, profileId)`：写 `always-on.v2`；成功后 best-effort 删除旧 `always-on.config` / `always-on.profileId`。写入失败只记日志，不阻断本次连接（与现状一致）。
- `TunnelConfigStore.loadForRestore(context)`（`:tunnel`）：优先读 `always-on.v2`；不存在时回退读旧两个 account（升级兼容）；返回明确结果：
  - `Ok(config, profileId)`（v2 的 `profileId` 必须非空；旧格式只有 `always-on.config`、没有/空 `always-on.profileId` 时按旧行为返回 `Restored(config, profileId = null)`，仍允许恢复启动，状态里 `profileId` 缺省；旧格式只有 `always-on.profileId` 没有 config 才是 `Missing`）；
  - `Missing`（从未写过 / 只有旧 profileId 无 config）→ 无配置收尾 `stopSelf`，保持现状；
  - `Corrupt` / `Unsupported`（密文存在但解密失败、信封 JSON 损坏/缺字段、版本不认识）→ 不删除、不轮换 alias；always-on 恢复按失败保留服务与错误通知（lockdown 可见），失败状态使用 `TunnelErrorInfo(code = "TUNNEL_CONFIG_CORRUPT", message = "恢复配置损坏或版本不兼容", hint = "打开 App 重新连接以更新恢复配置。")`，不静默当没配置。
- `KeystoreSecrets` 读写分离：新增只读模式（`readOnlyGet(account)` 或带 `allowMutate=false` 的 `get`）。只读路径只加载既有 alias 并在既有密文上解密；alias 不存在/解密失败返回 `Missing`/`Corrupt`，**不生成 alias、不删除 alias、不删密文文件**。只有 UI 进程的写路径（`set` / `delete` / 迁移清理 / 损坏修复）允许轮换 alias 与删文件。这样可以避免 `:tunnel` 在恢复失败时重建 alias，把 UI 侧所有订阅令牌密文变成不可解。
- **JVM 单测 seam**：`TunnelConfigStore` 不直接 new Android `KeystoreSecrets`，而是依赖 `SecretVault` 接口（`get(account): SecretRead` / `set` / `delete`，生产实现为 `KeystoreSecrets`，JVM 单测注入内存 fake）。`KeystoreSecrets` 自身（Android Keystore、`android.util.Base64` 文件名、密文损坏清理）不跑 JVM 单测，走真机/仪器验证；不引入 Robolectric。`TunnelConfigHandoff` / 信封编解码用纯 Kotlin + Jackson + `java.io.File` 临时目录测试，不依赖 Android 类。
- `secretsDelete(account)` 的 `clearIfProfile`（UI 进程）：读 `always-on.v2` 的 profileId（或旧 profileId account），命中才删对应密文；旧格式也一并清理。删除正在使用的 profile 前 Rust 核心会先断开隧道，不新增跨进程命令。
- 并发：`always-on.v2` 只有 UI 写、`:tunnel` 只在系统无 UI 恢复时读一次；原子 rename 保证读到完整旧版或完整新版。残留窄窗口：系统恢复正在读旧密文、用户同时删除配置，恢复可能用旧快照启动一次；随下一次断开/删除收敛，本轮不引入额外跨进程锁。

### 5.3 状态交接：不落盘，AIDL 为唯一真源

`client/docs/android-technical.md` §8.4 预留的 `running/status.json` 不作为状态通道：

- 隧道进程存活时，`TunnelControlService` 与 `VeylVpnService` 同进程，`TunnelRuntime` 内存状态就是真源；`subscribe()` 原子注册回调并返回一份 fresh 状态，之后的迁移都用递增 `updatedAt` 的单向回调推送，Rust 侧继续按 `updatedAt` 严格比较丢弃迟到事件。
- 隧道进程死亡时，TunnelControlService 同死；UI 的 binder death / `onServiceDisconnected` 直接把 Rust 状态收敛为 IDLE（带一个新的 `updatedAt`），不能读一份过期的 `status.json` 把旧 CONNECTED 当真。若系统马上按 always-on 重建 `:tunnel`，UI 重连后 `subscribe()` 会拿到新进程的真实状态。
- 没有磁盘持久化就没有状态文件损坏面；回调 JSON 在插件侧解析校验，畸形/未知形状直接丢弃并记 warn，不覆盖已有状态；下一次 `tunnelStatus()`/`subscribe()` 拉 fresh 快照校正。
- 状态 wire 版本按现有 `TunnelStatusUpdate` 契约演进（只加可选字段，不删不改名）；不引入第二套状态 schema。

### 5.4 测速快照 `veyl/speeds.json`

保持现有 `{profile_id, updated_at, results}` 磁盘格式。`:tunnel` 的 `CommandBridge` 是唯一写者（写 tmp + rename）；UI 进程的 `speedSnapshot` 命令只读该文件，解析失败返回“无缓存”（与现状一致），不因跨进程读而加锁。`speedTest` 的结果推送走 AIDL `onSpeedSnapshot`，通过 UI 的 Tauri `speedChannel` 转发；UI 进程重启后由 §4.3 的 `tunnelListen` 重建通道。

### 5.5 并发启动与 `restoreToken` / `start-in-progress`

所有启动/停止判定在 `:tunnel` 内串行化（`TunnelControlService` 与 `VeylVpnService` 的 command 处理统一到进程主线程/锁），UI 不再用本地 `TunnelRuntime` 状态预判：

| 场景 | 语义 |
|---|---|
| 普通重复 `tunnelStart`（CONNECTING 但非本次已放行 / CONNECTED / DISCONNECTING） | 第二次返回 `start_in_progress` 或 `invalid_state`，不产生第二个 worker；已 `permissionGranted` 放行的 `CONNECTING/starting_service` 只接受对应一次 `tunnelStart`（消费 `startApproved`） |
| always-on 恢复读盘尚未进入 `launchWorker` | 恢复令牌 `restoreToken` 被手动 `tunnelStart` / `tunnelStop` 递增；恢复回到主线程发现 token 不符即放弃；手动启动接手 |
| always-on 恢复已进入 `launchWorker`（`startInFlight` 或 CONNECTING） | 手动 `tunnelStart` 返回 `start_in_progress`，不抢占、不假装成功；插件随后按真实状态返回，UI 对账看到实际连接结果。若恢复最终 CONNECTED，配置来自密文恢复，不把这次手动命令标记成成功 |
| `tunnelStart` 被 `invalid_state` / `start_in_progress` 拒绝 | 服务没有拉起也没有消费文件；插件按自身 token 匹配删除 `config.json`，不匹配则不动（已被更新启动覆盖）；插件 reject，不产生假状态 |
| `tunnelStop` 在启动线程未完成时到达 | 请求停止优先：`beginStop` 置 `stopRequested`、作废 `startApproved` 与 `restoreToken`；启动线程收尾并回 IDLE；8 s 停止超时看门狗保留 |
| `tunnelStop` 面对 FAILED 且服务仍存活（always-on 恢复失败 `keepServiceOnFailure` 保活） | 同样向 `VeylVpnService` 发 `ACTION_STOP`：清 `keepServiceOnFailure`、结束看门狗、清通知与活动标记、删交接残留并 `stopSelf`；`TunnelRuntime.beginStop/stop` 收敛 IDLE。若 FAILED 但没有任何存活服务实例，broker 直接把 runtime 归一到 IDLE 并返回 accepted，不为了停止去拉起新服务 |
| 通知「断开」与 UI `tunnelStop` 并发 | 都发到同进程 `VeylVpnService` / broker，`stopInProgress` CAS 保证只执行一次；重复调用幂等 |
| 授权等待期间用户超过 55 s / Activity 迟到返回 | `:tunnel` 55 s `consentTimeout` 先把状态置 FAILED `TUNNEL_START_TIMEOUT` 并经回调推给 Rust；插件据此 reject。之后到达的 Activity 结果显示 attempt 已过期（`permission_expired`），不写交接文件、不调用 `tunnelStart`，不会在 Rust 60 s 失败后启动隧道 |
| 授权前 UI 进程死亡 | `:tunnel` 的 55 s 授权超时自行收敛 FAILED；UI 无进程可启动服务，重开时以实际状态为准 |
| 授权结果返回前 UI 进程死亡 | 不写交接文件/不调 `tunnelStart`（或已写未调则残留文件由下次启动清理）；不会无声启动隧道 |
| UI 写交接文件后、调 broker 前或 broker 拒绝后死亡 | 残留 `config.json` 含明文配置；服务未启动则不消费，下次新启动覆盖写；`tunnelStop`/`VeylVpnService.onDestroy` 清残留；若文件 token 已更新，旧流程不删新文件 |
| 旧版本升级后残留旧 always-on 两个 account | `loadForRestore` 回退读取；新一次 `save` 写 v2 后清旧 |

`start-in-progress` 守卫在 `:tunnel` 内检查 `worker?.isAlive == true || startInFlight || state in {CONNECTING, CONNECTED, DISCONNECTING}`；`TunnelRuntime.prepareStart` 重置 `startApproved`，`TunnelControlService` 不再维护第二份状态。

## 6. 生命周期时序

### 6.1 手动连接（前台）

1. UI：Rust 装配配置 → Tauri `tunnelStart {config, profileId}` → Kotlin 插件切 worker 线程（Rust 的 60 s `start_timeout` 从调用 `host.start()` 起计时，属外层兜底）。
2. UI：worker 调 `VpnService.prepare(activity)`；异常 → reject `VPN_PERMISSION_DENIED`，不写交接文件。需要授权时生成 `attemptToken`：
   - 先调 `TunnelControlService.beginPermission(attemptToken, profileId)`；被拒（已有连接/启动）→ reject 对应错误，不弹授权。
   - 主线程 `startActivityForResult` 拉起系统授权弹窗；用户拒绝、启动弹窗失败、参数丢失、Activity 取消 → 调 `permissionAborted(attemptToken, reason)` 并 reject `VPN_PERMISSION_DENIED` / `TUNNEL_START_FAILED`。
   - `:tunnel` 的 55 s `consentTimeout` 超时会把状态置 FAILED `TUNNEL_START_TIMEOUT` 并推给插件；插件收到后立即 reject（早于 Rust 60 s 超时）。之后才到达的授权结果因 attempt 过期被 `permissionGranted` 拒绝，不再启动。
3. UI：授权通过（或 `prepare` 返回 null，已授权）：
   - 有授权弹窗时先调 `permissionGranted(attemptToken)`，成功则 `:tunnel` 进入 `CONNECTING/starting_service` 并置 `startApproved=true`、启动 55 s 启动看门狗；若返回 `permission_expired` / `invalid_state`，reject `TUNNEL_START_TIMEOUT`/`invalid_state`，不写文件。
   - `prepare` 返回 null 时跳过 permission 方法，直接进入下一步（service 在 IDLE/FAILED 接受 `tunnelStart`）。
4. UI：写 `running/config.json`（token + profileId + config，原子）→ `TunnelConfigStore.save` 写 `always-on.v2`（失败只记日志）→ `TunnelClient.tunnelStart(token, profileId)`。写文件失败时若已 `permissionGranted`，先调 `permissionAborted(attemptToken, ...)` 复位再 reject `TUNNEL_START_FAILED`；已写未启动的残留按 §5.1 的 token 匹配规则清理。
5. `:tunnel`：`TunnelControlService.tunnelStart` 只做状态守卫（不读 `config.json`），拒绝时返回错误；接受后发 `ACTION_START`（Intent 只带 token/profileId）给同进程 `VeylVpnService`（`startForegroundService`，若被 Android 12+ 限制拒绝则收敛 runtime 并返回错误，插件 token 匹配清理文件）。
6. `:tunnel`：`VeylVpnService.onStartCommand` 立即 `startForeground`（满足 5 s 限制）→ `ACTION_START` worker 作为唯一消费者调用 `TunnelConfigHandoff.consume(token, profileId)` 读/校验/按规则删文件 → `TunnelRuntime.start` → libbox `CommandServer.start()` → `startOrReloadService`。状态迁移经 `ITunnelCallback.onStatus` 回 UI；插件等待 CONNECTED/FAILED/超时后 resolve/reject 给 Rust。
7. UI：插件把状态快照投递到 `statusChannel`，Rust `apply_tunnel_status` 更新并 emit `connection-changed`。

### 6.2 断开

- 应用内断开：Rust → 插件 `tunnelStop` → `TunnelControlService.tunnelStop`：
  - IDLE 且无存活服务：直接 accepted，不为了停止拉起服务；
  - CONNECTING/CONNECTED/DISCONNECTING：发 `ACTION_STOP` 给同进程 `VeylVpnService`；
  - **FAILED 且服务仍存活**（典型是 always-on 恢复失败 `keepServiceOnFailure=true` 保活的服务）：同样发 `ACTION_STOP`，`requestStop` 清 `keepServiceOnFailure`、取消恢复/超时、`TunnelRuntime` 收敛 IDLE、`finishService` 清通知/活动标记/交接残留并 `stopSelf`；FAILED 但无存活服务实例时 broker 直接归一 runtime 到 IDLE，不启动服务。
  - 服务侧关闭 libbox/TUN、删 libbox 快照、清通知与活动标记、状态 IDLE 经回调回 UI → 插件 resolve。
- 通知「断开」：`TunnelState.kt` 的 `TunnelNotification` 的 `PendingIntent.getService(VeylVpnService.stopIntent)` 由系统直接投递给 `:tunnel` 的 `VeylVpnService`，不经过 UI；UI 存活时收 `onStatus(idle)`，UI 死亡时无影响。重新打开 App 时 `tunnelStatus`/`subscribe` 得到 IDLE。

### 6.3 划掉任务、UI 进程死亡与重开

1. 用户划掉最近任务：系统销毁 `MainActivity`，Tauri `run_return` 返回，UI 进程走 `_exit`（跳过 UI 进程的 C/C++ 终止器）。
2. `MainActivity.onDestroy()` 不再调用任何隧道方法、不 `stopService`、不删配置快照、不 `halt`。默认进程死亡只带走 WebView/Rust；`:tunnel` 的 `VeylVpnService` 仍是前台服务，libbox/TUN/通知/节点连接全部继续。
3. UI 的 binder 死亡/解绑只触发 `:tunnel` 移除旧回调，不影响隧道；`TunnelControlService` 若仅被绑定而无前台服务，可随解绑销毁，进程内 `TunnelRuntime` 状态保留。
4. 用户从桌面或通知重新打开 App：新 UI 进程启动 Rust → `setup` 里 `reconcile_connection()` → `MobileTunnelHost.status()` → `ensure_subscribed()` 调 `tunnelListen` → 插件 `TunnelClient` 重新 `bindService` → `subscribe(callback)` 返回当前 CONNECTED 状态（含 profileId、打码 node）→ Rust 校准并 emit `connection-changed`，之后状态/测速回调继续送达。
5. 重开后测速：`tunnelListen` 已重建 `speedChannel`，`speedTest` 经 AIDL 到 `:tunnel` 的 `CommandBridge`，结果同时走直接返回与 `onSpeedSnapshot`；`speedSnapshot` 从共享 `speeds.json` 读到旧缓存。

### 6.4 always-on 恢复

1. 系统因开机、VPN 设置或进程重建，以 null Intent / `android.net.VpnService` action 拉起 `:tunnel` 的 `VeylVpnService`（无 UI 进程也可）；`onStartCommand` 不要求 Activity。
2. `restoreTunnel` 递增 `restoreToken`，置 `keepServiceOnFailure=true`；工作线程 `TunnelConfigStore.loadForRestore`（`:tunnel` 只读 Keystore，经 `SecretVault` 只读路径）→ 主线程校验 token/state → `startForegroundCompat` → `launchWorker` 启动 libbox。旧格式只有 config 无 profileId 时按 `Restored(config, profileId=null)` 继续恢复。
3. 成功：状态 CONNECTED；UI 之后打开时订阅拿到 CONNECTED。
4. 失败（读盘异常、libbox 失败、超时）：保留服务与错误通知（不 `stopSelf`），状态 FAILED；等待系统下次拉起或用户打开 App 重试。`Corrupt` / `Unsupported` 用 `TUNNEL_CONFIG_CORRUPT` + 文案「恢复配置损坏或版本不兼容」+ hint「打开 App 重新连接以更新恢复配置。」；此时服务被保活，用户打开 App 后 `tunnelStop` 会走 §6.2 的 FAILED 保活分支清服务/通知。
5. 无配置（`Missing`）：清理前台态与活动标记，`stopSelf`，不伪造连接。

### 6.5 隧道进程死亡、系统撤销、强行停止

- 系统回收 `:tunnel` 或服务崩溃：TUN 与前台通知随进程消失；UI 存活则 binder death → 发 IDLE 给 Rust；无 always-on 不自动重连；有 always-on 由系统按 §6.4 拉起新进程。crashed-service 的 `onCreate` 1.8 s 孤儿前台清理与 `tunnel-active` 标记保留为防御。
- `onRevoke()`：系统/用户撤销 VPN → 停止 libbox、置 FAILED `VPN_REVOKED`、清通知；UI 存活收到 FAILED，重启 App 后订阅仍能从存活服务拿到 FAILED（服务被销毁后则回到 IDLE）。不自动重连。
- 强行停止：Android 杀整个包所有进程并移除通知，禁止 always-on 重启直到用户再次打开 App；不在本设计保证范围。

### 6.6 热切换与测速

- `selectOutbound(group, outbound)`：UI 插件 → AIDL → `TunnelControlService` → `:tunnel` 内 `CommandBridge.selectOutbound` → libbox `CommandClient`；返回 JSON `{ok,error}`；UI 死亡后 `CommandBridge` 的 client 仍在 `:tunnel`，新 UI 可继续切换。
- `speedTest(tags)`：UI 插件 worker 线程 → AIDL → `CommandBridge.speedTest`（`:tunnel`）→ 结果返回调用方，同时合并写 `speeds.json` 并 `onSpeedSnapshot` 推送 UI 的 `speedChannel`。未连接返回 `not_ready`。
- `tunnelStage`：UI 插件直接写 `always-on.v2`，不启动/影响正在运行的隧道；不经过 `:tunnel`。

## 7. UI 退出路径改造

`MainActivity.kt`：

- 删除 `TunnelRuntime` / `VeylVpnService` import 与 `onDestroy()` 内全部停隧道、等待线程、删快照、`stopService`、`halt` 逻辑；`onDestroy()` 只调用 `super.onDestroy()`。
- 不新增任何 `stopWithTask` 行为；`VeylVpnService` 的 manifest 不加 `android:stopWithTask="true"`（默认 false，保持）。
- `isChangingConfigurations` 相关旧逻辑随停隧道块一起删除；旋转/深浅色已由 `configChanges` 处理，不因配置变更误停任何东西。

`client/Android/src-tauri/src/lib.rs`：

- 保留 `run_return` 后的 `_exit`：UI 进程仍承载 WebView/HWUI（Chromium）线程，跳过 C/C++ 终止器仍是必要的退出保护；但不再与 libbox（已在 `:tunnel`）共享进程。不要改回 `std::process::exit`。
- 不再需要旧的 `halt` 兜底：退出与否只影响 UI 进程，不再决定隧道生命周期；`super.onDestroy()` 内的 Tauri 退出路径若未在调用内结束进程，由 UI 进程自然被系统回收或下次启动替换，无副作用。

`VeylTunnelPlugin`：

- 删除 `load()` 中以 UI 进程 `TunnelRuntime.status` 判断并 cancel 通知的代码；通知只归 `:tunnel`。
- 所有隧道业务调用改为 `TunnelClient`；`VpnService.prepare` / `startActivityForResult`、通知权限、通知设置、`secretsSet/Get/Delete`、`tunnelStage` 仍留在 UI 进程。授权阶段经 `beginPermission` / `permissionGranted` / `permissionAborted` 与 `:tunnel` 对齐，不在 UI 进程合成权限状态或状态时间戳。

旧 v0.1.5 的 FORTIFY abort 根因（native 终止器与同进程 libbox/HWUI 线程竞争）在新结构下：UI 进程不再载入/启动 libbox，退出 `_exit` 只面对 WebView/HWUI，保持安全退出；隧道进程由系统管理，不随 UI 退出执行终止器。

## 8. 安全、隐私与自身流量

- **令牌隔离**：订阅链接令牌只存 UI 进程管理的 `filesDir/veyl/secrets/`，`:tunnel` 不读取、不接触；传给 `:tunnel` 的只有装配后的节点配置，且提示词/日志不得打印配置正文。
- **Binder 边界**：`TunnelControlService` `android:exported="false"`、无 intent-filter、无 `BIND_VPN_SERVICE` 系统权限要求；仅同应用 UID 能绑定。`ITunnelCallback` 同样只在本应用内传递。命令参数只含 token/profileId/group/outbound/tags，配置正文走私有文件交接。
- **交接文件生命周期**：`running/config.json` 含节点凭据，唯一消费者是 `:tunnel` 的 `VeylVpnService` `ACTION_START` worker；仅 token 匹配或文件损坏时删除，token 不匹配视为更新的启动覆盖而不删；启动失败/停止/`onDestroy`/新启动覆盖前清残留；插件仅在自身 token 匹配时清理 broker 未消费的拒绝残留。文件位于私有 `filesDir`，`allowBackup=false`。libbox 明文 `configuration.json` 的既有 best-effort 删除继续由 `:tunnel` 执行。
- **Keystore 边界**：`:tunnel` 只读既有 alias；不创建/不轮换/不删除，避免破坏 UI 的密钥材料。只读失败不覆盖原密文，保留人工可见错误。
- **日志脱敏**：状态/回调只带打码节点名；日志不输出配置、token、profile 内容或节点地址/密码；`TunnelControlService` 只记录命令名、状态枚举与错误码。
- **自身流量**：`openTunFromLibbox` 仍在 `:tunnel` 执行 `builder.addDisallowedApplication(packageName)`（A0 真机已验）让 UI 进程 Rust 订阅请求与 WebView 直连控制面；`PlatformInterface.autoDetectInterfaceControl` 仍在 `:tunnel` 调 `VpnService.protect(fd)` 保护 libbox 出站。两者都依赖同包 UID，不因拆进程改变。
- **通知权限**：仍由 UI Activity 在授权后请求 `POST_NOTIFICATIONS`；Android 13+ 未授权时 `:tunnel` 前台服务照跑，仅通知不可见，设置页提示状态不变。通知内容与「断开」动作归 `:tunnel` 所有。

## 9. 文件改动清单

### 9.1 实现文件

| 路径 | 改动 |
|---|---|
| `client/Android/src-tauri/plugins/veyl-tunnel/build.rs` | 批 3 先注入 `TunnelControlService`（同进程、`exported=false`，暂无 process 属性）；批 6 再给 `VeylVpnService` 与 `TunnelControlService` 加 `android:process=":tunnel"` 激活隔离 |
| `client/Android/src-tauri/plugins/veyl-tunnel/android/build.gradle.kts` | 开启 `buildFeatures { aidl = true }`，补 JVM 单测依赖（JUnit，不引 Robolectric） |
| `.../android/src/main/aidl/xyz/dessage/veyl/tunnel/ITunnelControl.aidl` | 新增命令/授权阶段接口（subscribe、beginPermission、permissionGranted、permissionAborted、tunnelStart/Stop 等） |
| `.../android/src/main/aidl/xyz/dessage/veyl/tunnel/ITunnelCallback.aidl` | 新增 oneway 状态/测速回调接口 |
| `.../android/src/main/kotlin/xyz/dessage/veyl/tunnel/TunnelConfigHandoff.kt` | 新增版本 1 启动交接信封读写、token/profileId 校验、大小上限、消费删除（单消费者 `VeylVpnService`） |
| `.../android/src/main/kotlin/xyz/dessage/veyl/tunnel/TunnelConfigStore.kt` | `SecretVault` 注入 seam；`always-on.v2` 单信封读写、旧两 account 回退、`Missing/Corrupt/Unsupported` 结果、旧格式单 config 返回 `Restored(config, null)`；旧 `load()` 包装保留到旧调用方切换完成 |
| `.../android/src/main/kotlin/xyz/dessage/veyl/tunnel/KeystoreSecrets.kt` | 增加只读解密路径（不创建/不轮换 alias、不删密文）；UI 写路径保持独占；实现 `SecretVault` |
| `.../android/src/main/kotlin/xyz/dessage/veyl/tunnel/TunnelRuntime.kt` | 保留进程级状态机与 libbox；授权阶段 55 s `consentTimeout`/`startApproved`/`permissionAborted` 在 `:tunnel` 内；`start-in-progress`、FAILED 保活停服务收敛；移除 UI 进程用 Channel 依赖 |
| `.../android/src/main/kotlin/xyz/dessage/veyl/tunnel/CommandBridge.kt` | 运行在 `:tunnel`；测速快照改进程内 listener + 共享 `speeds.json` 写入，去掉 Tauri Channel 字段 |
| `.../android/src/main/kotlin/xyz/dessage/veyl/tunnel/VeylVpnService.kt` | `ACTION_START` worker 是 `config.json` 唯一消费者（token/profileId 规则）；批 3/4 暂时保留旧 `EXTRA_CONFIG` 路径兼容，批 6 移除；保留 always-on、通知、watchdog、`restoreToken`；FAILED 保活服务可被停止；Corrupt 用 `TUNNEL_CONFIG_CORRUPT` |
| `.../android/src/main/kotlin/xyz/dessage/veyl/tunnel/TunnelControlService.kt` | 新增 AIDL Stub 服务：状态守卫与授权阶段转发、启动只发 token/profileId 不读交接文件、转发 `VeylVpnService`/`TunnelRuntime`/`CommandBridge`、FAILED 服务停止、回调管理 |
| `.../android/src/main/kotlin/xyz/dessage/veyl/tunnel/TunnelClient.kt` | 新增 UI 进程单例 binder 客户端：绑定/重绑、binder death、subscribe、命令封装、token 匹配清理 |
| `.../android/src/main/kotlin/xyz/dessage/veyl/tunnel/VeylTunnelPlugin.kt` | 改为 UI 代理；新增 `tunnelListen`（Android 持久订阅，兼容旧 start payload Channel 到批 6）；授权阶段调用 AIDL beginPermission/permissionGranted/permissionAborted；删除直接 `TunnelRuntime`/`CommandBridge`/通知 cancel；所有隧道命令走 worker + `TunnelClient` |
| `client/Android/src-tauri/gen/android/app/src/main/java/xyz/dessage/veyl/android/MainActivity.kt` | 删除停隧道/`stopService`/`halt`/TunnelRuntime import；`onDestroy()` 仅 `super.onDestroy()` |
| `client/Android/src-tauri/src/host.rs` | Android `TauriBridge` 覆写 `MobileBridge::supports_persistent_listen() -> true`，使 Android 走 `tunnelListen`；iOS 不实现保持默认 false |
| `crates/veyl-client-core/src/bridge.rs` | `MobileBridge` 能力查询与 `MobileTunnelHost` 平台隔离：Android 持久订阅通道 + `tunnelListen`，iOS 保持原 payload 不调用 `tunnelListen`；更新两条路径的 Rust 单测（不改业务状态机） |
| `client/Android/src-tauri/plugins/veyl-tunnel/android/src/test/kotlin/xyz/dessage/veyl/tunnel/TunnelConfigStoreTest.kt` | 新增 JVM 单测（fake `SecretVault` + 临时目录）：交接信封、版本/损坏/超限/token/profileId 匹配、token 不匹配不删、token 匹配删除、always-on v2/旧回退/单 config 无 id/原子读写 |

> 说明：通知构建在 `TunnelState.kt` 的 `TunnelNotification`，本轮不修改；`TunnelNotifications.kt` 当前实际是 `StatusChannelSender`（Tauri Channel 转发，留在 UI 进程使用），不要误把它移进 `:tunnel`。`TunnelState.kt` / `PlatformInterface.kt` 仅在实现确实需要时做最小改动并另行报告。

### 9.2 后续文档批次（本轮不改）

- `docs/design/client-apps/requirements.md` §6/§9：Android 显式退出与进程被杀口径改为「UI 进程死亡隧道继续；隧道进程被系统回收才断开；有 always-on 由系统恢复」。
- `docs/design/client-apps/flows.md` §10/§11/§12/§13：补 UI 划掉、重开恢复、通知断开、always-on、强行停止边界。
- `client/docs/android-technical.md` §6/§8.4/§8.5：以本文替换第一版同进程模型、预留 `running/status.json` 与进程内单例的描述。

## 10. 实施批次拆分（每批 2–4 个文件，按文件边界）

每批交付后由 PM/评审检查，再进下一批；实现会话不 commit、不跑构建/测试/真机（命令给用户执行）。批间兼容约束：批 2 给 `TunnelConfigStore` 加新 API 时保留旧 `load()` 包装，直到批 4 `VeylVpnService` 切换完成后才在批 6 移除；批 3 `VeylVpnService` 仍保留 `ACTION_START EXTRA_CONFIG` 旧路径；批 3 就注入 `TunnelControlService` manifest 声明（同默认进程、无 `android:process`），批 4 插件可先用 AIDL（同进程 binder）跑通完整链路；批 5 改平台隔离的 Rust 桥；批 6 才加 `android:process=":tunnel"` 激活真实隔离并清理旧兼容面。

| 批次 | 文件 | 内容与验收 |
|---|---|---|
| 批 1：IPC 契约与启动交接原语（4 文件） | `android/build.gradle.kts`、`ITunnelControl.aidl`、`ITunnelCallback.aidl`、`TunnelConfigHandoff.kt` | 开启 AIDL 构建；定义接口/授权方法与返回信封；实现版本 1 config 交接读写校验（单消费者规则、token/profileId、大小上限、按规则删除）。验收：AIDL 事件生成、静态检查、不接线 |
| 批 2：always-on 版本化与 Keystore 只读边界（3 文件） | `TunnelConfigStore.kt`、`KeystoreSecrets.kt`、`TunnelConfigStoreTest.kt` | `SecretVault` 注入 seam；`always-on.v2` 单信封 + 旧回退；只读解密不轮换/不删除；**保留 `TunnelConfigStore.load()` 旧包装**给现有调用方到批 4；补 JVM 单测（fake vault + 临时目录，无 Robolectric）。验收：单测通过、`git diff --check` |
| 批 3：`:tunnel` 运行时、控制服务与 manifest 声明（4 文件） | `build.rs`、`TunnelRuntime.kt`、`CommandBridge.kt`、`TunnelControlService.kt` | `build.rs` 注入 `TunnelControlService`（无 process 属性）；runtime 把 55 s 授权/启动看门狗与 `startApproved`/`permissionAborted` 放进 `:tunnel`；CommandBridge 测速 listener；ControlService 转发命令/授权阶段、FAILED 停服务；`VeylVpnService` 暂不改（仍走旧 `EXTRA_CONFIG` 路径与旧 `load()`），旧插件仍可编译运行。验收：静态核对状态/锁/清理路径 |
| 批 4：UI 代理、授权阶段与退出路径（4 文件） | `VeylVpnService.kt`、`TunnelClient.kt`、`VeylTunnelPlugin.kt`、`MainActivity.kt` | VeylVpnService 增加 `ACTION_START` token/profileId 单消费者（**同时保留旧 `EXTRA_CONFIG` 路径**到批 6）、token 匹配/profileId 校验删除规则、FAILED 保活停止、`TUNNEL_CONFIG_CORRUPT`；插件改 `TunnelClient` + AIDL 授权三方法 + `tunnelListen`（兼容旧 start payload Channel 到批 6）+ worker 线程 + 去通知取消；MainActivity 去停隧道。验收：同进程 Android 构建（用户执行）、静态确认 UI 不引用 TunnelRuntime/CommandBridge |
| 批 5：Rust 桥平台隔离（2 文件） | `crates/veyl-client-core/src/bridge.rs`、`client/Android/src-tauri/src/host.rs` | `MobileBridge` 能力查询；Android host 声明 persistent listen；Android 走 `tunnelListen` 且 `tunnelStart` 不带 Channel；iOS 保持 default false/原 payload/不调 `tunnelListen`；两条路径测试。验收：Rust `bridge` 单测（Android+iOS 两路径）、Android host 编译检查 |
| 批 6：激活进程隔离与清理兼容面（4 文件） | `build.rs`、`TunnelConfigStore.kt`、`VeylVpnService.kt`、`VeylTunnelPlugin.kt` | `build.rs` 给 `VeylVpnService` 与 `TunnelControlService` 加 `android:process=":tunnel"`；删除 `TunnelConfigStore.load()` 旧包装、`ACTION_START EXTRA_CONFIG` 旧路径、插件旧 start payload Channel 兼容分支；完成后进入真机验收。验收：manifest/APK 检查 + 真机矩阵 |

后续文档批次（requirements / flows / android-technical）在实现验收后单独提交评审。

## 11. 验收方式

### 11.1 自动检查（实现后由用户按限制执行）

- `git diff --check`。
- JVM 单测（Android 插件，限定 4 核，fake `SecretVault` + 临时目录，不依赖 Robolectric；`KeystoreSecrets` 走真机）：`TunnelConfigStoreTest` 覆盖：
  - 手动交接：合法读写、原子 rename 后读取、token 匹配读取后删除、token 不匹配拒绝且**不删除文件**、信封 profileId 与入参不一致拒绝且按规则删除、缺文件/坏 JSON/未知版本/超大拒绝并删除（缺文件无删除）、残留 `.tmp` 清理、插件 rejected 后仅 token 匹配清理；
  - always-on：v2 往返、缺字段/空 profileId 视为 Corrupt、未知版本、损坏返回不删文件且不轮换 vault、旧 `always-on.config`+`always-on.profileId` 回退、只有旧 config 无 profileId → `Restored(config, profileId=null)`、只有旧 profileId 无 config → `Missing`。
- Rust 单测（`cargo test -p veyl-client-core bridge`，限定 `--test-threads=4`）：
  - Android 路径（FakeBridge `supports_persistent_listen=true`）：`status()` 时只发一次 `tunnelListen`，重连/重启 UI 后通道复用，`tunnelStart` payload 只有 `config`/`profileId`，状态/测速回调仍走 `apply_external_status` / `apply_speed_snapshot`；
  - iOS 路径（FakeBridge 默认 false）：从不调用 `tunnelListen`，`status()` 只调 `tunnelStatus`，`tunnelStart` payload 仍包含 `statusChannel`/`speedChannel`，回调行为与改动前一致。
- 静态检查：`rg -n 'TunnelRuntime|CommandBridge|VeylVpnService' client/Android/src-tauri/plugins/veyl-tunnel/android/src/main/kotlin/xyz/dessage/veyl/tunnel/VeylTunnelPlugin.kt client/Android/src-tauri/gen/android/app/src/main/java/xyz/dessage/veyl/android/MainActivity.kt` 应无业务引用（只允许包/说明或注释）；批 3/4 `build.rs` 先核对 `TunnelControlService` 声明（无 process），批 6 核对 `android:process=":tunnel"`、`android:exported="false"`；构建后用 `aapt2 dump xmltree` 核对合并 manifest 的进程与 service 属性。

### 11.2 真机验收点

| 场景 | 操作与判定 |
|---|---|
| 进程确实分离 | `adb shell ps -A | grep xyz.dessage.veyl.android` 看到默认进程与 `:tunnel` 两个 PID；`dumpsys activity services xyz.dessage.veyl.android` 中 VpnService 在 `:tunnel` |
| 划掉最近任务 | 连接后划掉任务：无系统 VPN 断开通知、无隧道关闭系统提示；`ss`/外网 IP 探针仍显示节点出口、持续访问网络；`:tunnel` PID 与 VpnService 仍在；UI PID 消失 |
| Home / 锁屏 / 后台 | 按 Home、锁屏数分钟后回来：隧道仍在，通知仍在，重新打开 App 显示已连接与节点，计时/状态一致（计时重置问题记为残余待验） |
| 重开恢复 | 划掉 UI 后重新打开 App：不重连、不弹授权，直接显示 CONNECTED；节点热切换、测速、通知「断开」均可用；断开后状态回到未连接 |
| 通知断开（UI 已死） | 划掉 UI 后点通知「断开」：VPN 停止、通知/系统 VPN 图标消失、无残留后台服务；再打开 App 为未连接 |
| 系统撤销 VPN | UI 存活时在系统设置关闭 VPN：UI 收到 `VPN_REVOKED` 失败态；UI 已死时撤销后重开，服务若仍存活显示失败，进程已死则显示未连接；不自动重连 |
| 重启与状态 | 连接状态下系统重启（无 always-on）：重开 App 不应显示假 CONNECTED；有 always-on：由系统无 Activity 拉起 `:tunnel`，通知出现并恢复上次配置；检查 `always-on.v2` 可解密 |
| always-on 失败可见 | 破坏/删除加密配置后触发系统拉起（或注入恢复失败）：`Corrupt`/`Unsupported` 保留服务与错误通知，error.code=`TUNNEL_CONFIG_CORRUPT`、message「恢复配置损坏或版本不兼容」、hint 指向重新连接；无配置（首次未连接）时清理收尾、不伪造连接。打开 App 执行断开（`tunnelStop`）后保活的 FAILED 服务、通知与 VPN 消失，`dumpsys activity services` 不再有 VeylVpnService |
| 旧版本升级 | 旧包连接并写入旧 `always-on.config`/`always-on.profileId`，升级新包后系统拉起能恢复；仅有旧 config 无 profileId 按 `Restored(config, null)` 恢复；新连接保存后旧文件被清、v2 生效 |
| 并发与竞态 | 连点连接只起一个 worker；启动中再次连接返回明确错误不崩溃且不误删 config；启动中停止能收敛 IDLE；always-on 恢复读盘期间手动连接抢占/已进入启动时收到 `start_in_progress`；授权弹窗等待 55 s 后 `:tunnel` 先置 FAILED 并推回调、插件在 Rust 60 s 前 reject；超过 55 s（含超过 60 s）才点允许的迟到结果不启动隧道；划掉 UI 发生在启动授权/启动过程中不泄漏 TUN/fd，下次打开状态来自实际服务 |
| Android 12+ 前台限制 | 点连接后立刻按 Home/锁屏（授权前、授权后各测）：系统允许时正常连接；系统拒绝 `startForegroundService` 时插件收到明确 `TUNNEL_START_FAILED`、无崩溃、无残留 CONNECTING/交接文件/通知，重新回前台再点可连接 |
| UI 进程被杀（`adb shell am kill` / `kill -9 UI PID`） | 隧道与通知继续；重开 App 恢复 CONNECTED；后续测速/状态回调仍到达 |
| 隧道进程被回收 / 崩溃 | `adb shell am kill` 或强杀 `:tunnel`：VPN 停止、通知消失；无 always-on 不自动重连，重开 App 无假状态；有 always-on 系统可能重新拉起，检查不出现双 worker |
| 强行停止（边界） | 系统设置强行停止：所有进程与 TUN 停止、通知移除；重新打开 App 后需手动连接，不在存活保证范围 |
| 通知权限 | Android 13+ 拒绝 `POST_NOTIFICATIONS`：隧道照常连接/工作，仅通知不可见；设置页状态正确，授权后通知出现；通知断开仍可用（有通知时） |
| 低内存 / OEM | 系统内存压力回收 UI 后台进程不影响 `:tunnel`；记录目标机型（含 SM-F711U1 / Android 14 与常用国产 ROM）任务划掉行为，若 OEM 连带杀子进程作为平台残余记录，不用 hack 规避 |
| 安全与清洁 | `run-as <pkg> ls files/veyl/running` 启动/停止后无残留 `config.json`；logcat 无配置/令牌正文；`configuration.json` 终止后删除；UI 进程不加载 libbox（日志/内存/symbol 检查） |
| 自身流量 | 隧道连接时 Rust 订阅刷新/控制面请求不绕进 TUN（沿用 A0 `addDisallowedApplication` 验证），libbox `protect(fd)` 日志仍 ok |

## 12. 风险、取舍与未决

1. **接口取舍**：选 AIDL 而不是文件/广播，代价是增两个 `.aidl`、`TunnelControlService` 与 binder 生命周期代码；换来同步错误码、可靠死亡检测和与 Tauri Channel 解耦。手动启动配置交接仍用文件解决 Binder 1 MB 上限与大数据正文，唯一消费者定为 `VeylVpnService`，broker 不碰文件。
2. **Rust 桥平台隔离**：`bridge.rs` 仅对 Android（`supports_persistent_listen=true`）增加持久订阅/`tunnelListen`，否则 Android UI 重启后无通道接收通知断开等推送；iOS `MobileTunnelHost` 保持现有 payload 与 Channel 行为，不调用 `tunnelListen`。业务 `Service`/`Tunnel` 状态机不改，但仍与旧技术文档“Rust 核心不变”有桥层差异，需评审确认。
3. **授权阶段归 :tunnel**：插件不再本地维护 permission 状态；55 s 授权/启动看门狗与 `attemptToken` 在 `:tunnel`，Rust 60 s 超时为外层兜底。风险是 55 s 到 60 s 之间回调链路若失效，Rust 与 `:tunnel` 可能短暂不一致；以 `tunnelStatus`/`subscribe` 对账和真机超时测试覆盖。
4. **状态不落盘**：不采用技术文档预留的 `status.json`，避免 UI 读到过期 CONNECTED；`tunnelStatus` 只在 binder 可达时返回内存真值，死亡即收敛 IDLE。若系统进程重建很快，重连订阅会拿到新状态。
5. **Keystore 只读边界是新约束**：`:tunnel` 绝不能走现有会轮换 alias/删文件的 `get()`；实现若遗漏只读路径，恢复失败会破坏 UI 订阅令牌密文，列为批 2 评审重点。JVM 单测依赖 `SecretVault` seam（不引 Robolectric），`KeystoreSecrets` 的 Android 行为靠真机验收。
6. **always-on 并发窄窗口与失败收尾**：恢复已进入 `launchWorker` 后的手动连接会被 `start_in_progress` 拒绝，而不是抢占；产品上可接受（UI 对账显示实际状态），需要在真机/单测固定文案与错误映射。FAILED 保活服务必须被 `tunnelStop` 与通知/清理路径统一收尾，否则会残留前台通知与 VPN；文档已定 error code `TUNNEL_CONFIG_CORRUPT`。
7. **配置交接明文窗口**：`running/config.json` 在写盘到消费之间是私有目录明文（含节点凭据），窗口只覆盖手动启动一次命令；token 不匹配不删（避免误删更新启动），损坏/token 匹配/失败/停止/下次启动清理，无法完全消除，沿用 libbox 明文快照的残余风险口径。
8. **计时与状态**：Rust 连接计时在 `CONNECTED` 转换时取本机时钟；UI 进程死亡后重开对账得到 CONNECTED 时计时可能从重开时刻重新起算（不影响隧道与流量）。本轮不改 wire；**待产品/验收确认**是否可接受，若不能接受，后续小批在 Android 状态与 Rust `TunnelStatusUpdate` 增加可选 `since`（向后兼容）并由 `:tunnel` 填写。
9. **Android 12+ FGS 与 OEM 行为**：手动启动受前台后台启动限制，点连接后立刻 Home/锁屏可能被系统拒绝，必须优雅失败并清理（已列真机项）；部分国产 ROM 可能按包清理子进程或在划掉任务时强行停服务。验收按目标机型记录，不做不可靠 hack。
10. **未验证项**：本轮只出设计稿修订，未改实现、未跑构建/单测/真机；所有真机项与 `aapt2`/Gradle 结果待实现批次后验证。
