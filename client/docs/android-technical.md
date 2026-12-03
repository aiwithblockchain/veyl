# Android 客户端技术设计（veyl-android）

- 日期：2026-12-02，2026-12-03 按 iOS 已落地能力修订
- 状态：设计稿，待评审
- 依赖：
  - 需求：[`client-apps.md`](client-apps.md)（FR-1…FR-16、CA-1…CA-13）
  - 三端总体设计：[`client-apps-technical.md`](client-apps-technical.md)（§4、§6.0、§6.2、§6.3）
  - iOS 现状：[`ios-technical.md`](ios-technical.md)、[`../iOS/docs/tunnel-contract.md`](../iOS/docs/tunnel-contract.md)
  - UI 设计：[`android-ui.md`](android-ui.md)
  - 开发计划：[`android-plan.md`](android-plan.md)
- 范围：Android 第一版。**只做 TUN**，不提供系统代理模式（2026-12-02 拍板）。

---

## 0. 结论摘要

- **工程形态**：Tauri 2 Android（React UI）+ 共享 Rust 核心 `crates/veyl-client-core` + 仓库内 Kotlin 插件 `veyl-tunnel`；隧道由 `VpnService` + 自建 `libbox.aar` 承担。
- **与 iOS 功能对齐（2026-12-03）**：第一版包含**节点热切换**（libbox command server `selectOutbound`）、**测速**（command client `urlTest`，含冷启动缓存）、Smart/Global 切换。原设计把热切换排到 A2、测速列为不做，本次修正。
- **共享核心**：新建 `crates/veyl-client-core`，把 iOS 已验证的 Rust 模块搬进去，iOS 与 Android 共用；不再复制第三份。Android 侧只剩 Tauri 壳、命令层与 Kotlin 插件。
- **进程模型**：第一版**同进程前台服务**（`VpnService` 与 Tauri App 同一进程），配置与状态落应用私有文件，为将来拆 `:tunnel` 进程留好接缝（§8.4）。
- **自身流量**：libbox 自己的出站连接**必须**走 `PlatformInterface.autoDetectInterfaceControl(fd)` → `VpnService.protect(fd)`；应用自身整包是否经 TUN，优先尝试 `addDisallowedApplication(自己的包名)`，A0 真机确认，失败则接受控制面走隧道（与 iOS 一致）。
- **UI**：按 Android / Material 3 重新设计，不复用 iOS 的布局与组件；只复用 `api/` 钩子、`types.ts`、`i18n/zh.ts` 与 Rust 契约（[`android-ui.md`](android-ui.md)）。
- **配置策略**：原样使用服务端 profile 的 TUN/DNS/分流，只做内存内改写：Smart/Global 注入本地选择器，节点切换改选择器默认值。
- **令牌**：Android Keystore AES-GCM 加密后落盘；配置只进应用私有目录；日志不出现令牌、URL、节点地址。

---

## 1. 第一版范围

### 1.1 必做

| # | 能力 | 说明 |
|---|---|---|
| A-1 | 导入订阅链接 | 粘贴 `https://veyl:<token>@主机/v1/mobile/profile` → 拉取校验 → 保存 |
| A-2 | 配置列表 | 多条并存、选中、删除、重命名；同名用创建时间区分 |
| A-3 | 连接 / 断开 | VpnService 授权、前台服务、通知、五态可见 |
| A-4 | 节点列表与切换 | **优先热切换**（`selectOutbound`，不重启隧道）；失败回退 stop → start，不重新导入 |
| A-5 | 智能 / 全局 | 复用共享核心的分流改写算法；切换后重启隧道生效 |
| A-6 | 测速 | 连接中按节点 `urlTest`；结果 `ok / unreachable / untested` 三态；冷启动读上次快照 |
| A-7 | 手动刷新 | 按需重新拉取；失败保留旧配置并标记 |
| A-8 | 前台过期刷新 | 进入前台且 `last_synced_at` 超过 60 分钟时刷新一次；后台不承诺 |
| A-9 | 错误与日志 | reason / hint 可见；日志写盘，界面不提供查看入口；敏感信息打码 |

### 1.2 明确不做（第一版）

系统代理模式、本地文件导入（FR-2/CA-2 延后到第二版，第一版只做链接）、启动自动连接（FR-9，默认关且第一版不提供）、开机自启（FR-13，移动端不适用）、扫码、账号/支付、节点组、流量统计、多语言、常驻 VPN（always-on）开关、按需连接（on-demand）、桌面专属的菜单栏 / 关窗后台 / 无主界面形态（FR-14/15/16）。

> 测速与热切换**不再**属于「不做」；这是 2026-12-03 与 iOS 对齐后的修订。流量统计仍不做。

---

## 2. 总体架构

```
┌────────────────────────────────────────────────────┐
│ React UI（client/Android/src，Material 3 重做）      │
│  主页 / 配置选择 / 导入 / 节点与测速 / 设置           │
└───────────────┬────────────────────────────────────┘
                │ invoke / event（Tauri IPC）
┌───────────────▼────────────────────────────────────┐
│ Android Tauri 壳（src-tauri，薄）                    │
│  lib.rs / commands.rs / host.rs                     │
└───────────────┬────────────────────────────────────┘
                │ 依赖 path
┌───────────────▼────────────────────────────────────┐
│ crates/veyl-client-core（iOS 与 Android 共用）        │
│  subscription_url / fetch / store / models          │
│  assemble（runtime_config、Smart/Global、节点）       │
│  tunnel（TunnelHost、状态机、reconcile）              │
│  service（导入/刷新/连接/切换/测速编排）              │
│  secrets（SecretStore trait）                        │
└───────────────┬────────────────────────────────────┘
                │ run_mobile_plugin（内存传配置）
┌───────────────▼────────────────────────────────────┐
│ Kotlin 插件 veyl-tunnel（仓库内，android_path）       │
│  VpnService 生命周期 / 前台服务 / 通知                │
│  libbox Setup / CommandServer / CommandClient        │
│  PlatformInterface（openTun、protect、接口监测）      │
│  Android Keystore 加解密                             │
└───────────────┬────────────────────────────────────┘
                │ libbox.aar（Go）
┌───────────────▼────────────────────────────────────┐
│ sing-box 内核（libbox）                              │
│  TUN / DNS / 分流 / outbounds / URLTest              │
└────────────────────────────────────────────────────┘
```

设计原则：

1. **配置不经过 JS**：Rust 组装好后直接交给 Kotlin 插件；JS 只拿状态与错误。
2. **隧道只有一层**：Android 用 VpnService + libbox，不复用桌面 `crates/veyl-tun`（那是特权 helper 模型）。
3. **配置只读不改 TUN**：移动端沿用服务端 profile 的 TUN 入站、DNS 与路由；客户端只改选择器默认值与分流目标。
4. **单一活动连接**：同一时刻只允许一个配置处于连接态；切换配置需先断开。
5. **平台差异只在插件层**：iOS 的 Swift 插件与 Android 的 Kotlin 插件实现同一组命令与事件；Rust 核心不出现 `cfg(target_os)` 分支。

---

## 3. 工程与模块

### 3.1 目录

```
client/Android/
  package.json
  src/                      React UI（Material 3；见 android-ui.md）
  src-tauri/
    Cargo.toml              依赖 crates/veyl-client-core、插件 crate
    src/
      lib.rs                入口、data_dir、状态通道 worker
      commands.rs           Tauri command 薄层 + 事件
      host.rs               AndroidTunnelHost / AndroidSecretStore（走插件）
    plugins/veyl-tunnel/
      Cargo.toml            links = "tauri-plugin-veyl-tunnel"
      build.rs              android_path("android")
      src/lib.rs            run_mobile_plugin 包装
      android/              Kotlin 插件与 VpnService（android_path 指向这里）
        build.gradle.kts
        src/main/kotlin/...
        libs/libbox.aar     gitignore，脚本构建/下载
    gen/android/            Tauri 生成的 Android 工程（提交；A0 确认恢复策略）
crates/veyl-client-core/
  src/                      从 client/iOS/src-tauri/src 抽出的平台无关业务模块 + Tauri 移动桥
```

> `client/iOS/src-tauri/src` 抽出后保留同名模块作为 `pub use veyl_client_core::…` 的转发层，保证 iOS 现有 `crate::tunnel::…` 引用不变；抽取批次**唯一的临时差异是 UA 版本号**（`veyl-ios/1.0.2` → `0.1.0`），P0-4b 已改为由 App 注入 UA（iOS 仍传 `veyl-ios/1.0.2`），核心只保证原样透传并由 verbatim 测试覆盖；P0-5 起选择器 tag 也由各端传入（iOS 仍是 `veyl-ios-local`）；其余行为不变（[`android-plan.md`](android-plan.md) P0）。

### 3.2 标识与平台参数

| 项 | 值（A0 最终确认） |
|---|---|
| applicationId | `xyz.dessage.veyl.android`（与 iOS 的 `xyz.dessage.veyl` 同域；不再用 `io.github…`） |
| 应用名 | `veyl` |
| compileSdk / targetSdk | **app：compileSdk 37 / targetSdk 37**（`tauri android init` 实际生成值）；Tauri 2.13 的 Android 库自身为 compileSdk 36 |
| minSdk | **24**（init 生成的 app 配置；libbox 主 variant 也是 `-androidapi 24`） |
| ABI | `arm64-v8a`、`armeabi-v7a`；模拟器另出 `x86_64` debug |
| 数据目录 | `context.filesDir/veyl/` |
| libbox 工作目录 | `context.filesDir/veyl/libbox/` |
| 允许备份 | `android:allowBackup="false"` |
| Java / Kotlin | JDK 17（`build_libbox` 强制检查）；Kotlin 1.9+ |

### 3.3 Rust 侧模块

| 模块 | 来源 | 说明 |
|---|---|---|
| `subscription_url` | `crates/veyl-client-core` | 解析、打码、固定路径与令牌形态 |
| `fetch` | 同上 | Basic 认证、10s/20s、512 KiB、不跟随重定向 |
| `store` | 同上 | `profiles.json` + `profiles/<id>/profile.json` 原子写、B1/B2/B4 |
| `models` | 同上 | Profile / SyncState / 节点摘要 / 测速 DTO |
| `assemble` | 同上 | `runtime_config`、`scope_support` / `inject_scope`、`select_node`、`main_selector_tag`；**选择器 tag 由调用方传入**（iOS `veyl-ios-local`，Android `veyl-android-local`），不写死在共享 crate |
| `tunnel` | 同上 | `TunnelHost` trait、五态状态机、超时、reconcile、迟到事件丢弃 |
| `service` | 同上 | 导入 / 刷新单飞 / 连接 / 切换 / 测速编排、运行配置冻结 |
| `secrets` | 同上 | `SecretStore` trait；Android 实现走 Keystore 插件 |
| `mobile` | 同上 | `MobileBridge` + `MobileTunnelHost` + `MobileSecretStore`；iOS/Android 共用，命令名一致 |

Android 壳只保留：

- `lib.rs`：`data_dir`、插件注册、`AppState`、状态 / 测速 channel 的串行 worker、启动 reconcile。
- `commands.rs`：与 iOS 同名同形的 Tauri command。
- `host.rs`：构造 `MobileTunnelHost` / `MobileSecretStore`，底层 `TauriBridge` 调 Kotlin 插件。

> **不复制**：不把 iOS 的 `src-tauri/src` 再复制一份到 Android。共享核心是本次设计的硬约束。

### 3.4 Kotlin 插件 `veyl-tunnel`

对 Rust 暴露的移动端命令（与 iOS 同名）：

```
tunnelStart(config: String, profileId: String, statusChannel: Channel, speedChannel: Channel) -> Unit
tunnelStop() -> Unit
tunnelStatus() -> TunnelStatus
secretsSet(account: String, value: String) -> Unit
secretsGet(account: String) -> String?
secretsDelete(account: String) -> Unit
selectOutbound(group: String, outbound: String) -> { ok: Boolean, error?: String }
speedTest(tags: [String]) -> { results: [SpeedTestResult] }
speedSnapshot(profileId: String) -> SpeedSnapshot?
```

对 Rust 推送的事件（走 `statusChannel` / `speedChannel`，不走 Tauri 事件）：

```
TunnelStatus { state, substate?, profileId?, node?, error?, updatedAt }
SpeedSnapshot { profileId?, updatedAt?, results: [...], fromCache? }
```

> `tunnelStart` 的字段名以共享核心 `MobileTunnelHost` 的 payload 为准：`config` / `profileId` / `statusChannel` / `speedChannel`（不是 `configJson`）。`updatedAt` 必须是**带毫秒**的 ISO-8601 UTC（例如 `2026-12-03T00:00:00.123Z`）；Rust 用它丢弃迟到事件，秒级精度会在同一秒内误丢。

- `tunnelStart` **必须在 libbox 真正 ready 之后才返回 Ok**；Rust 以返回值判定 connected。
- `state` 五态：`idle / connecting / connected / disconnecting / failed`。
- `substate` 仅 `connecting` 时出现：`requesting_permission`、`starting_service`。共享核心的 `TunnelSubstate` 需新增 `StartingService`（对 iOS 是加法，不影响现有序列化）。
- 传输层错误码用小写 wire 码：`start_failed / stop_failed / unsupported / invalid_state / switch_failed / secret_failed`。**状态里的 `error.code` 有两个来源**：Rust 状态机产生的是小写 wire 码；Kotlin 宿主上报的授权 / 撤销 / 超时等是 UPPER_SNAKE（`VPN_PERMISSION_DENIED`、`VPN_REVOKED`、`TUNNEL_START_TIMEOUT`…）。UI 依据 `state` 与 `message/hint` 展示，**不得按 code 字符串硬编码匹配**（同 `client/iOS/docs/tunnel-contract.md`）。

**注册方式（Tauri 2.13 已确认）**：

- 插件 crate `build.rs`：`tauri_plugin::Builder::new(COMMANDS).android_path("android").build()`。
- Kotlin 包名 / 类名：`xyz.dessage.veyl.tunnel` / `VeylTunnelPlugin`。
- `src/lib.rs`：`api.register_android_plugin("xyz.dessage.veyl.tunnel", "VeylTunnelPlugin")`。
- Kotlin 侧 `Plugin` 的 `@Command` 方法接收 `Invoke`；`Channel` 用 `app.tauri.plugin.Channel`（A0 用 AAR 核对签名）。

**libbox Kotlin API（v1.14.4，已从本地源码核对）**：

```kotlin
// 初始化（进程内；字段来自 v1.14.4 的 SetupOptions）
val setup = libbox.SetupOptions()
setup.basePath = filesDir.path
setup.workingPath = File(filesDir, "veyl/libbox").path
setup.tempPath = cacheDir.path
setup.fixAndroidStack = true
setup.debug = false
setup.crashReportSource = "veyl"
setup.oomKillerEnabled = true
setup.oomMemoryLimit = 256L * 1024 * 1024
libbox.Libbox.setup(setup)

// 服务
val server = libbox.Libbox.newCommandServer(handler, vpnService as libbox.PlatformInterface)
server.startOrReloadService(configJson, libbox.OverrideOptions())
server.closeService(); server.close()

// 热切换与测速（与 iOS 同一套 command client）
val options = libbox.CommandClientOptions()
options.addCommand(libbox.Libbox.CommandOutbounds)
val client = libbox.Libbox.newCommandClient(handler, options)
client.connect()
client.urlTest(tag)                          // 单节点测速，结果经 writeOutbounds 回流
client.selectOutbound(groupTag, outboundTag) // 热切换，不重启隧道
client.disconnect()
```

> v1.14.4 **没有** 导出的 `setMemoryLimit` / `redirectStderr`；内存限制用 `SetupOptions.oomKillerEnabled` + `oomMemoryLimit`，崩溃日志由 `crashReportSource` 指定（写到 `workingPath/CrashReport-<source>.log`）。`Libbox.setup` 是 Go 侧导出，Kotlin 侧名称以 AAR 为准。

`PlatformInterface` 的方法以 AAR 生成的 Java 接口为准；第一版至少实现：

| 方法 | Android 实现 |
|---|---|
| `openTun(options): Int` | `VpnService.Builder` 填 address / route / dns / mtu → `establish().detachFd()` |
| `autoDetectInterfaceControl(fd)` | `protect(fd)`（**必须**；否则 libbox 出站回环） |
| `findConnectionOwner(...)` | API 29+ 用 `ConnectivityManager.getConnectionOwnerUid`；API 24–28 若需要 owner，Kotlin 调 libbox 导出的 `FindConnectionOwner`（A0 核对绑定名），否则返回空 `ConnectionOwner`，接受该版本上进程规则不可用。v1.14.4 **没有 `useProcFS` 方法** |
| `startDefaultInterfaceMonitor` / `close…` | `ConnectivityManager.NetworkCallback` |
| `getInterfaces` | `NetworkInterface.getNetworkInterfaces()` + `ConnectivityManager` |
| `localDNSTransport` / `readWIFIState` / `clearDNSCache` | 最小实现或空实现；A0 按 AAR 签名补齐 |
| 其余（shell / bridge / tailscale） | 空实现；A0 确认不会在启动路径被调用 |

> 参考实现：本地 `openmesh-cli` 的 `OpenMeshVpnService.kt` 与 `OpenMeshBoxService.kt` 可作为**接口形状**对照；它用的是 sing-box **v1.12.17**（`go-cli-lib/go.mod`），不是 v1.14.4，具体方法名与字段必须以 v1.14.4 的 AAR 为准。仓库不引入其代码。

---

## 4. 关键流程

### 4.1 导入订阅

```
React 粘贴链接 → Rust subscription_url::parse
  → fetch（Basic、无重定向、512 KiB）
  → 结构校验（outbounds/route/dns）
  → 保存 profile.json + profiles.json
  → secretSet(profile.id, 完整链接)
  → 命令返回 ProfileView
```

- 失败不落库；密钥写失败回滚配置目录。
- **零节点是合法响应**：导入阶段不按节点数拒绝；连接时报 `NO_NODES`（CA-8）。
- 导入成功后由前端重新 `profiles_list`（与 iOS 一致）；**没有 `profiles-changed` 事件**。重复导入按 iOS 行为直接新建配置，不去重（是否去重是后续产品决策）。

### 4.2 连接

```
React connect(profileId)
  → Rust 读取 profile + token，按当前 scope 组装配置
  → Kotlin plugin tunnelStart(config, profileId)
      → VpnService.prepare：未授权则拉起系统 consent
      → startForeground（5 秒内）+ 常驻通知
      → Libbox.setup → newCommandServer → startOrReloadService
      → PlatformInterface.openTun 建 TUN
      → ready 后返回 Ok；状态经 statusChannel 推送
  → Rust 更新状态 → 事件 connection-changed → React
```

- 零节点不发起连接。
- `connect(profile_id)` 显式传 id；若它不是 active，先切 active 再连，失败回滚原来的 active（与 iOS `Service::connect` 一致）。
- 授权被拒 → `VPN_PERMISSION_DENIED`，提示是权限问题，不是网络故障。
- libbox 启动失败 → `TUNNEL_START_FAILED`，附内核首条错误（截断、打码）。
- **启动超时以先到者为准**：Rust 侧 60 s、Kotlin 内部 55 s。Kotlin 先触发时上报 `TUNNEL_START_TIMEOUT` 并主动 `close` + `stopForeground` + `stopSelf`；Rust 先触发时统一映射为小写 `start_failed`。

### 4.3 断开

```
React disconnect → Rust → Kotlin tunnel_stop
  → server.closeService → server.close → VpnService 停止
  → stopForeground → 通知移除 → idle
```

- `VpnService.onRevoke`（用户在系统里撤销 VPN）同样走停止流程并上报 `VPN_REVOKED`。
- 用户从通知点「断开」走同一条路径。
- **断开超时以先到者为准**：Rust 侧 10 s、Kotlin 内部 8 s。Kotlin 先触发时强制 `stopForeground` / `stopSelf` 并上报 `TUNNEL_STOP_TIMEOUT`；Rust 先触发时映射为小写 `stop_failed`。下次启动按 `tunnelStatus` 收尾。

### 4.4 节点切换（热切优先）

1. Rust 校验 tag 属于当前配置的节点集合；
2. 若未连接，或连接的是另一套配置：只更新该 profile 的 `selected_node`，**不碰隧道**；下次连接生效；
3. 若已连接且就是这套配置：取 **store 里最新 raw** 的主选择器（`route.final` 指向的 selector，否则第一个 selector）作为 group，调 `selectOutbound(group, tag)`（与 iOS `Service::switch_node` 一致；**热切用最新 raw，UI / 测速用连接时冻结的节点集合**）：
   - **成功**：只写 `selected_node`，隧道不重启、已有连接不断；快照保持 `connected`，`node` 更新；发 `connection-changed`。
   - **失败**（`not_ready / not_found / invalid_argument` 等）：回退 stop → 等 idle → start(新节点)；失败再用切换前配置重试一次；仍失败才保持断开并报 `SWITCH_FAILED`。
4. UI 显示「切换中…」；回退成功时命令仍返回成功，UI 看到 `connected + error=switch_failed` 视为「已回退、连接仍在」，**不得断开界面**。

> Android 与 iOS 的差异只剩「command client 在哪个进程里」。因为第一版同进程，Kotlin 插件可直接持有 command client；将来拆 `:tunnel` 时把 client 移进服务进程即可。

### 4.5 智能 / 全局切换

**以共享核心的 `assemble::scope_support` / `inject_scope` 为唯一实现**，三端同一份：

- 支持判定：`route.final` 是 `direct` 或缺失也算支持；已存在可复用的 `route-local` / 同名选择器也算支持。
- 注入时优先复用主客户端导出的 `route-local`（成员是 direct + proxy），否则新建 `veyl-android-local`；已有同名 tag 时加后缀。
- 只改写「带 `rule_set` 或 domain 条件、`outbound=direct`、`action=route`」的规则；私网、DNS 控制面（`ip_cidr 223.5.5.5/32`）、进程规则保持直连。
- `route.final` 是 `direct` 或缺失时，在规则末尾追加 `{ "outbound": selector }` 兜底；否则保持 `final` 不变。
- 配置不支持时隐藏控件；已连接时「改配置 + 重启隧道」，未连接时只记偏好。

### 4.6 测速

```
React/UI 打开节点面板 → Rust speed_test(profile_id, tags)
  → 校验已连接且 profileId 匹配，否则 NOT_READY
  → Kotlin plugin speedTest(tags)
      → command client（CommandOutbounds）对每个 tag 调 urlTest
      → 结果经 writeOutbounds 回流（urlTestTime / urlTestDelay）
      → 16 s 超时 → unreachable / TIMEOUT
      → 返回 results，并写 veyl/speeds.json 快照
  → Rust 更新内存缓存 → 事件 speeds-changed → React
```

- 一次建议 ≤4 个 tag，由 UI 分批。
- 不调 `selectOutbound`、不切 selector、不改连接状态。
- **节点集合冻结**：已连接且就是这套配置时，`profile_nodes` 返回连接时冻结的节点集合；刷新拿到的新节点在重连前不用于 UI / 测速，避免拿新 tag 打旧隧道（与 iOS `Service::profile_nodes` 一致）。断开后回到 store 里的最新集合。
- `state`：`ok | unreachable | untested`；`ok` 不带 error；`unreachable` 必带 error；`untested` 可带 `URLTEST_FAILED` / `NOT_READY`。
- 冷启动：`connection_speeds(profile_id)` 先读 Rust 内存；没有则插件 `speedSnapshot` 读应用私有 `veyl/speeds.json`，返回 `fromCache: true`（字段与 iOS `SpeedSnapshot` 同形）。
- 刷新成功、重新导入、删除配置清空对应缓存。

### 4.7 手动刷新与前台过期刷新

- 拉取成功 → 保存 → 更新 `node_count` / `last_synced_at`；
- 已连接时不热替换整份配置；界面提示「配置已更新，重连后生效」；
- 401 → 标记 `unauthorized`，保留节点与当前隧道，停止后续自动刷新；
- 403/429/网络失败 → 保留旧配置并标记；
- 进入前台时若 `last_synced_at` 超过 60 分钟，尝试刷新一次；后台不承诺定时。

---

## 5. 配置装配

### 5.1 移动端规则

| 字段 | 处理 |
|---|---|
| `inbounds` | **原样使用**服务端 TUN 入站；接入文件导入时，缺 TUN 则补一个最小 TUN（第一版仅链接，不触发） |
| `dns` / `route` / `rule_set` / `outbounds` / `http_clients` | 原样保留；`http_clients`、`route.default_http_client`、`route.default_domain_resolver` 不可丢 |
| `experimental` | 丢弃（第一版不需要 Clash API；热切走 libbox command server，不依赖它） |
| `log` | 设为 `warn`，不写外部路径；libbox 日志走平台接口 |
| Smart/Global | 注入 `veyl-android-local` 选择器并改写分流规则（§4.5）；tag 由 Android 壳传入共享核心 |
| 节点切换 | 改写主选择器（`route.final` 指向的 selector；否则第一个 selector）的 `default` |

### 5.2 结构校验

与共享核心 `assemble::validate_structure` 同一口径：

- `outbounds` 必须是数组；
- `route.final` 若存在必须指向已有出站；
- `route.rules[].outbound`、`dns.servers[].detour` 必须指向已有出站；
- **导入阶段不判断节点数**：零节点是服务端合法响应，必须通过结构校验并保存；连接时返回 `NO_NODES`，不建立假 VPN（CA-8）；
- 不合法时拒绝导入并显示第一条可读错误。

> 移动端只有结构校验一道门，没有 PC 的 `sing-box check` 第二道门；结构合法但内核不认的配置在连接时以 `TUNNEL_START_FAILED` 暴露（与 iOS 同一已知差异）。

### 5.3 与 PC / iOS 的差异

| 项 | PC | iOS | Android |
|---|---|---|---|
| TUN 网段 | 重写为 veyl-cli 专属网段 | 原样使用服务端 profile | 原样使用服务端 profile |
| `experimental.clash_api` | 注入（热切/状态） | 丢弃 | 丢弃 |
| 节点/分流切换 | Clash API 热切 | `selectOutbound` 热切，失败回退重启 | `selectOutbound` 热切，失败回退重启 |
| 测速 | 独立内核 / Clash delay | command client `urlTest` | command client `urlTest` |
| 配置来源 | 链接 + 文件 | 链接（第一版） | 链接（第一版） |

---

## 6. 状态机与事件

```
IDLE
  ├─ connect → CONNECTING(requesting_permission)
  │                ├─ 拒绝 → FAILED(VPN_PERMISSION_DENIED)
  │                └─ 允许 → CONNECTING(starting_service)
  ├─ CONNECTING → CONNECTED
  │                └─ 失败/超时 → FAILED
  ├─ CONNECTED → DISCONNECTING → IDLE
  ├─ CONNECTED → onRevoke → FAILED(VPN_REVOKED)
  └─ FAILED → connect（重试）/ disconnect（回 idle）
```

事件载荷（与 iOS `tunnel-contract.md` 同形）：

```json
{
  "state": "idle|connecting|connected|disconnecting|failed",
  "substate": "requesting_permission|starting_service",
  "profileId": "…",
  "node": "节点名或 null",
  "since": "2026-12-03T12:00:00Z",
  "error": { "code": "start_failed", "message": "…", "reason": "…", "hint": "…" }
}
```

- **状态以 Kotlin 服务为生命周期真源**：`tunnelStatus` 报告服务是否在跑；共享核心的 `Tunnel` 保留状态缓存并在启动、每次 connect/disconnect 前对账，UI 以 Rust 合成后的 `connection-changed` 为准（与 iOS 的「生命周期真源 + 对账」同义，不是 Rust 不维护状态）。
- 事件不包含配置内容、令牌、节点地址；`node` 只放展示名，含 `.` / `:` 的 tag 统一下发打码后的文案。
- 迟到事件按 `updatedAt` 丢弃（共享核心已实现；Kotlin 必须带毫秒）。
- 存活语义：
  - 从最近任务划掉 App：前台服务通常继续；App 每次启动/回前台先调 `tunnelStatus()`，服务在跑且带配置 → 恢复为 `CONNECTED`；服务不在 → IDLE。
  - `onStartCommand` 返回 `START_NOT_STICKY`；空 Intent 且无活动配置时立即 `stopSelf`，不自行拉起隧道。
  - 服务进程被系统杀死 → 隧道停止；下次启动仍以 `tunnelStatus()` 为准。
  - always-on VPN 第一版不支持：检测到空 Intent 且无活动配置时 `stopSelf`，在设置页说明。

---

## 7. 存储与密钥

| 数据 | 位置 | 保护 |
|---|---|---|
| 配置元数据 | `filesDir/veyl/profiles.json` | 私有目录，原子写 |
| 原始配置 | `filesDir/veyl/profiles/<id>/profile.json` | 私有目录，含节点凭据 |
| 订阅链接 | `filesDir/veyl/secrets/<account>.enc` + Android Keystore | AES-GCM；密钥在 Keystore；密文格式 `iv ‖ ciphertext` |
| 测速快照 | `filesDir/veyl/speeds.json` | 私有目录；只放 tag / 状态 / 延迟 / 时间 |
| 日志 | `filesDir/veyl/logs/` | 2 MiB 轮转、保留 7 天、敏感信息打码 |
| 偏好（选中节点/分流） | `profiles.json` 内 | 私有目录 |

- `android:allowBackup="false"`：避免配置与令牌进入系统备份。
- 不写外部存储；不导出配置（第一版不做）。
- Keystore 密钥别名 `veyl.subscription.v1`；解密失败 / 条目损坏时**删除并按缺失处理**，允许重新导入覆盖（PC 评审 B5）。
- 卸载 App 会带走私有目录与 Keystore 条目；首次启动按 `profiles.json` 回收孤儿目录与临时文件（共享核心 `Store::recover`）。

---

## 8. VpnService 与 libbox

### 8.1 VpnService 生命周期

- `VpnService.prepare(context)` 返回非 null 时拉起系统授权；结果经 Activity 回调交给插件（A0 确认 Tauri 插件 Activity 的 `startActivityForResult` 入口）。
- 授权成功后 `startForeground`，再启动 libbox；失败/断开时必须 `stopForeground` + `stopSelf`。
- **前台服务类型**：`android:foregroundServiceType="specialUse"`，并声明
  `<property android:name="android.app.PROPERTY_SPECIAL_USE_FGS_SUBTYPE" android:value="vpn"/>`；
  权限 `FOREGROUND_SERVICE`、`FOREGROUND_SERVICE_SPECIAL_USE`。A0 按目标 SDK / Play 政策再核实一次。
- 通知：低重要性常驻通知，内容「已连接 · 展示名」，动作「断开」，点击打开 App；展示名对含 `.` / `:` 的 tag 打码，避免锁屏暴露节点地址。
- Android 13+ 首次连接请求 `POST_NOTIFICATIONS`；被拒不影响隧道，但通知不可见，需在设置页提示。

Manifest 需要（**由插件 build.rs 用 `tauri_plugin::mobile::update_android_manifest` 注入**；`gen/android` 只当生成物，不手改）：

```xml
<uses-permission android:name="android.permission.FOREGROUND_SERVICE"/>
<uses-permission android:name="android.permission.FOREGROUND_SERVICE_SPECIAL_USE"/>
<uses-permission android:name="android.permission.POST_NOTIFICATIONS"/>
<uses-permission android:name="android.permission.ACCESS_NETWORK_STATE"/>

<service
    android:name="xyz.dessage.veyl.tunnel.VeylVpnService"
    android:exported="false"
    android:foregroundServiceType="specialUse"
    android:permission="android.permission.BIND_VPN_SERVICE">
  <intent-filter>
    <action android:name="android.net.VpnService"/>
  </intent-filter>
  <property android:name="android.app.PROPERTY_SPECIAL_USE_FGS_SUBTYPE" android:value="vpn"/>
</service>
```

### 8.2 libbox 集成

- AAR 从锁定 tag（与桌面 / iOS 一致，当前 `v1.14.4`）用官方 `build_libbox` 构建；仓库只记录版本、命令与 sha256，不提交 AAR。
- 构建命令（本地已核对 `cmd/internal/build_libbox`）：
  ```
  go run ./cmd/internal/build_libbox -target android -platform android/arm64
  # 或 -target android 构建全部 ABI；主 variant -androidapi 24，legacy -androidapi 21
  ```
  - 需要 JDK 17、Android SDK、NDK；`-javapkg=io.nekohasekai`、`-libname=box` 由官方脚本设置。
  - 第一版只用 `libbox.aar`（API 24），不需要 legacy variant。
- 启动：`Libbox.setup(SetupOptions)` → `Libbox.newCommandServer(handler, vpnService)` → `startOrReloadService(config, OverrideOptions())`；停止：`closeService()` + `close()`。
- `PlatformInterface.openTun(options)` 用 `VpnService.Builder` 建 TUN，填 address / route / DNS / MTU，`establish().detachFd()` 交回。
- 工作目录 `filesDir/veyl/libbox/`；日志转发到 Android log 与私有日志文件，节点地址打码。
- 内核首条错误截断、打码后回传；不把完整配置写日志。

### 8.3 自身流量与回环

两件事分开处理：

1. **libbox 的出站连接**（连节点、下载规则集）：必须 `protect(fd)`。实现 `PlatformInterface.autoDetectInterfaceControl(fd)` → `VpnService.protect(fd)`，并让 `usePlatformAutoDetectInterfaceControl()` 返回 `true`。这是 libbox 的既定契约，openmesh 与 SFA 都这样做；不实现会出现出站回环。
2. **App 自身整包是否经 TUN**（Rust 订阅拉取、WebView）：
   - 首选 `VpnService.Builder.addDisallowedApplication(context.packageName)`，让自身流量绕过 VPN；这样订阅刷新不依赖隧道是否健康。
   - **A0 必须真机验证**该调用对自己包名是否生效；若不生效或抛异常，退回「控制面走隧道」——与 iOS 当前口径一致，不阻塞连接；此时只保证 libbox 出站被 `protect`。
   - 不使用 `addAllowedApplication`（需要枚举其它应用，不可维护）。

### 8.4 进程模型

**第一版：同进程前台服务**（Tauri App、Rust 核心、Kotlin 插件、VpnService、libbox 同一进程）。

理由：

- 插件命令、状态 Channel、command client 都在同一进程，链路最短；iOS 已验证的状态机与 reconcile 逻辑可以直接复用。
- 拆 `:tunnel` 进程会引入配置交接（Binder / Intent）、状态回传（AIDL / Messenger / 文件）、命令转发三套接口，每个都要单独定契约与测试，A0/A1 成本翻倍。
- 文档原有验收已接受「从最近任务划掉不保证停止前台服务」；同进程下前台服务在原生 Android 上通常存活，OEM 激进清理属于已知平台行为。

**为将来拆分留接缝**（第一版就做，成本很低）：

- 配置在启动 libbox 前先原子写入 `filesDir/veyl/running/config.json`（含 profileId、writtenAt 信封），服务从文件读，不依赖主进程内存。
- 服务状态同时写 `filesDir/veyl/running/status.json`（starting / ready / failed + 节点 + 时间），插件 `tunnelStatus` 优先读内存，读不到读文件。
- 命令全部走「插件 → 服务单例」的进程内调用；将来把单例换成 Binder 代理即可，Rust 侧不变。

**升级条件**：真机验收中若「划掉任务 / 主进程被回收」导致隧道频繁意外断开，再把 VpnService 声明为 `android:process=":tunnel"`，把 `config.json` / `status.json` 升级为正式交接契约。该改动只动 manifest 与 Kotlin 插件，Rust 核心不变。

### 8.5 系统约束

- VpnService 只能由用户前台动作启动（Android 12+ 后台启动限制）；不做开机自启与自动重连。
- 从最近任务划掉 App 不保证停止前台服务：服务可能继续持有隧道。App 启动/回前台必须先 `tunnelStatus()`，以服务状态为准（§6）。
- `onStartCommand` 返回 `START_NOT_STICKY`；空 Intent 且无活动配置时 `stopSelf`，不自动重连。
- 系统回收服务后隧道停止；`onRevoke`、`onDestroy` 必须清理 libbox 与通知。
- Always-on VPN / Lockdown 第一版不支持：系统绕过用户动作启动服务时，若没有活动配置则 `stopSelf` 并在设置页提示「暂不支持常驻 VPN」。

---

## 9. 订阅拉取

直接复用共享核心（总体设计 §6.2）：

- `GET /v1/mobile/profile`，`Authorization: Basic base64("veyl:<token>")`；
- 连接 10s / 总 20s；512 KiB 上限；不跟随重定向；
- 401 → `unauthorized`（停止自动刷新，保持当前隧道）；403 → 账户停用；429 → 按 `Retry-After` 退避；5xx/网络 → `failed`，保留旧配置；
- 同一配置同时只允许一个拉取，后到请求复用进行中的结果；
- 隧道运行时拉取默认也走 VPN（除非 §8.3 的自身包名排除生效）；失败按普通 `NETWORK` 处理，不影响既有隧道。

---

## 10. 错误与日志

| code | 触发 | 界面提示方向 |
|---|---|---|
| `VPN_PERMISSION_DENIED` | 用户拒绝 VPN 授权 | 权限问题，去系统设置 |
| `VPN_REVOKED` | 系统/用户撤销 VPN | 已断开，重新连接 |
| `TUNNEL_START_FAILED` | libbox/VpnService 启动失败 | 附内核首条错误，重试 |
| `TUNNEL_START_TIMEOUT` | Kotlin 侧 55 s 内未就绪 | 重试；弱网下稍后 |
| `TUNNEL_STOP_TIMEOUT` | Kotlin 侧断开 8 s 未完成，已强制收尾 | 重新检查连接状态 |
| `VPN_ALWAYS_ON_UNSUPPORTED` | 系统以 always-on 启动但没有活动配置 | 设置页提示暂不支持常驻 VPN |
| `CONFIG_INVALID` | 结构校验失败 | 重新导入 |
| `NO_NODES` | 零节点 | 刷新/回桌面检查 |
| `TOKEN_INVALID` | 401 | 重新粘贴链接 |
| `ACCOUNT_DISABLED` | 403 | 联系支持确认账户状态 |
| `RATE_LIMITED` | 429 | 稍后重试 |
| `NETWORK` | 拉取失败 | 保留旧配置，重试 |
| `INVALID_ARGUMENT` | 链接格式 / 输入非法 | 检查后重试 |
| `SWITCH_FAILED` | 节点/分流切换后启动失败 | 恢复原选择或提示重试 |
| `NOT_READY` | 未连接或配置不匹配时测速 | 先连接再测 |

> 完整错误码以共享核心 `ServiceError` 为准（另有 `NOT_FOUND` / `CONFIG_MISSING` / `SECRET_MISSING` / `SECRET_FAILED` / `STORE_CORRUPT` / `INTERNAL` 等）。Rust 侧超时统一映射为小写 `start_failed` / `stop_failed`；只有 Kotlin 先于 Rust 超时触发时才上报 `TUNNEL_*_TIMEOUT`。

日志：

- 只记事件、状态、耗时、错误码；
- 不写完整 URL、令牌、节点地址与密码；
- 内核日志可能含节点地址，仅用于本机排障；界面不展示日志（2026-12-03 产品决定）。

---

## 11. 构建与依赖

- 环境：JDK 17、Android SDK（`platforms;android-37.0` + `build-tools;37.0.0`；app 的 compileSdk / targetSdk 为 37）、NDK、`adb`；Rust targets `aarch64-linux-android`、`armv7-linux-androideabi`、`x86_64-linux-android`。
- Tauri 2 Android：`npx tauri android init` 生成 `gen/android`；提交策略 A0 决定（推荐提交生成物、手改只走 build.rs 注入）；`npm run tauri android build`（debug/dev）与 CI release。
- 插件：Kotlin 源放在 `src-tauri/plugins/veyl-tunnel/android/`，由 `android_path` 接入；`gen/android` 重新生成不会丢插件源码。A0 验证 `tauri android init` 重复执行是否覆盖 `gen/android` 的手工改动，并确定「提交生成物 + 脚本恢复」策略。
- libbox：`scripts/build-libbox-android.sh` 从锁定 tag 构建、校验 sha256 后放到插件 `android/libs/libbox.aar`（gitignore）；本地开发首次构建由脚本完成，CI 复用缓存。
- 签名：keystore 从环境 / 密钥管理读取，不入库；AAB / APK 按渠道出。
- 体积：APK/AAB 构建后实测；超阈值时按 ABI split。
- GPL：随包附 sing-box LICENSE 与源码获取说明，关于页标注「与上游无关联」；合规结论仍按总体设计 §9/§13 待法务确认。
- 商店分发（按需）：Google Play 的 VPN 政策与国内商店资质按需求 R2 先核实，再决定是否提交 AAB；第一版以内测 APK 为主。

---

## 12. 测试与验收

### 12.1 单元

- Rust：共享核心的全部单测（URL、拉取状态映射、存储原子写、scope 注入、状态机、超时、reconcile）；iOS 与 Android 共用。
- Kotlin：状态机映射、通知构建、Keystore 加解密、command client 结果解析（Robolectric 或 instrumented）。

### 12.2 真机（验收只认真机）

- **设备**：目标覆盖 Android 13/14/15，按可用真机尽力执行；minSdk 24 的最低版本机器尽量补一台。模拟器只用于开发，不作为验收。
- 授权：允许/拒绝/撤销三条路径；拒绝后重试仍能弹。
- 连接：导入链接 → 连接 → 浏览器能上网，通知常驻。
- 生命周期：最近任务划掉后隧道是否仍在（以服务为准）、重启 App 的状态恢复、空 Intent 重建服务、always-on 启动。
- 节点切换：热切换不断流、出口 IP 变化；热切失败回退重启；切换失败回退原配置。
- 测速：连接中测单节点 / 全部；结果三态；冷启动读上次快照；未连接时测速被拒。
- 分流：Smart/Global 生效且能恢复；切换后重启隧道。
- 刷新：手动刷新后节点数更新；401 保留旧配置与隧道；规则源不可达时可见失败（CA-12）。
- 异常：飞行模式、系统杀进程、配置零节点、启动/断开超时。
- 兼容：Private DNS 开启与关闭各一次；IPv6 可用 / 不可用各一次；Android 13+ 通知权限拒绝。

### 12.3 验收映射与平台适用性

| 需求/验收 | Android 第一版 |
|---|---|
| FR-2 / CA-2 本地文件导入 | 延后到第二版；第一版仅链接 |
| FR-6 配置重名 | 适用：同名用创建时间区分 |
| FR-9 启动自动连接 | 第一版不做（默认关） |
| FR-13 开机自启 | 移动端不适用 |
| FR-14 / FR-15 / FR-16 菜单栏、关窗后台、无主界面形态 | 桌面专属，N/A |
| CA-1 导入 | 适用 |
| CA-3 连接 | 适用，仅验 TUN |
| CA-4 分流 | 适用 |
| CA-5 节点切换 | 适用（热切换优先，失败回退重启） |
| CA-6 自动更新 | 受限：每次进入前台刷新一次，后台不承诺 |
| CA-7 令牌轮换 | 适用 |
| CA-8 零节点 | 适用 |
| CA-9 退出 | **平台改写**：App 内断开或系统撤销后隧道关闭；从最近任务划掉不保证关闭（前台服务可能继续），以 `tunnelStatus()` 为准 |
| CA-10 断网恢复 | 第一版不承诺自动恢复；真机验证「断网后可一键重连」 |
| CA-11 日志 | 适用 |
| CA-12 冷启动规则集 | 适用：首次连接拉取成功；规则源不可达时可见失败 |
| CA-13 关窗与唤回 | 桌面专属，N/A |

---

## 13. 里程碑

| 阶段 | 内容 | 出口条件 |
|---|---|---|
| **P0 共享核心** | 新建 `crates/veyl-client-core`，把 iOS 已验证的 Rust 模块搬入，iOS 留转发层 | core 与 iOS 两条 `cargo test` 全绿、真机连接回归通过；交叉 review |
| **A0 spike（约 5–6 天，含结论回写）** | 空 Tauri Android 工程 + Kotlin 插件 + libbox + VpnService；硬编码一份 dev profile | 真机连上并上网；确认 libbox Kotlin API、前台服务类型、minSdk/ABI、`protect` 与自身包名排除 |
| **A1 产品闭环（3–4 周）** | 导入链接、配置列表、连接/断开、节点热切换与回退、Smart/Global、测速与冷缓存、手动刷新、错误与日志、Material 3 界面 | A-1…A-9 在真机通过 |
| **A2 加固（1–2 周）** | 进程死亡/撤销/飞行模式、401、Private DNS、IPv6、通知权限、打包与 GPL 材料、真机矩阵 | 真机清单全绿；APK 可分发给内测 |
| **A3 商店（按需）** | Google Play VPN 政策、国内商店资质、商店材料 | 政策核实通过；AAB 可提交 |

> P0 是唯一会动 iOS 的阶段，必须单独一批、单独 review、单独提交；Android 的 A0 可以在 P0 之前并行开始（A0 用硬编码配置，不依赖共享核心）。

---

## 14. 待核实

| # | 事项 | 何时 |
|---|---|---|
| 1 | libbox 1.14.4 的 Kotlin AAR 签名：`SetupOptions` / `CommandServer` / `CommandClient` / `PlatformInterface` 全量方法 | A0 |
| 2 | Android 14+ 前台服务类型、`specialUse` 子类型与 Play 声明要求 | A0 |
| 3 | minSdk 24、ABI 覆盖、NDK / Go / gomobile 版本固定 | A0 |
| 4 | Tauri 2.13 Android 插件注册、`Channel` 在 Kotlin 侧的签名与线程模型 | A0 |
| 5 | `addDisallowedApplication(context.packageName)` 对自身包名是否生效 / 是否抛异常 | A0 |
| 6 | `protect(fd)` 在 libbox 出站路径上的实际调用时机与失败日志 | A0 |
| 7 | `VpnService.prepare` 从 Tauri 插件 Activity 拉起授权与回调 | A0 |
| 8 | `gen/android` 重复 `tauri android init` 的覆盖行为与提交策略 | A0 |
| 9 | IPv6 / Private DNS 对 TUN 的影响（profile 带 `::/0` 时是否需按底层网络裁剪） | A1 |
| 10 | 控制面拉取在隧道内的行为（自身包名排除不生效时的兼容口径） | A1 |
| 11 | command server 热切换与 `urlTest` 在 Android 上的结果时延与并发上限 | A0/A1 |
| 12 | 进程死亡 / 划掉任务 / OEM 清理对前台服务与隧道的影响 | A1 |
| 13 | GPL-3.0 分发合规方式 | 发版前 |
| 14 | applicationId、应用名、图标最终确认 | A0 |
| 15 | Always-on VPN / Lockdown 的产品态度 | A2 |
| 16 | Google Play 对 VPN 类应用的政策与国内商店资质 | A3 / 商店发布前 |
| 17 | 真机型号与 Android 版本矩阵 | A0 |
| 18 | Android 返回键 / 预测性返回 / insets 的插件实现方式 | A1 |
| 19 | 测速快照文件格式与清理时机（与 iOS `speeds.json` 对齐） | A1 |
| 20 | UI 设计稿评审与实现分批（见 `android-ui.md` / `android-plan.md`） | A1 前 |

---

## 15. 与 PC / iOS 的关系

- **共享**：品牌与 logo、配置模型与字段、拉取规则、Smart/Global 算法、状态机与错误文案口径、Rust 核心 crate。
- **不共享**：隧道层（PC 是特权 helper + 自建 sing-box；iOS 是 NE 扩展；Android 是 VpnService + libbox）、系统集成（菜单栏/登录项 vs 前台服务/通知）。
- **代码复用**：Rust 核心抽到 `crates/veyl-client-core`，三端依赖同一份；Android 与 iOS 的插件实现同一组命令与事件，UI 各自按平台重做。
- **基线**：共享核心以 iOS 当前已通过测试的实现为基线；PC 的刷新/删除竞态、同步错误落盘、secrets 损坏等问题已在 iOS 版本中规避（B1/B2/B4/B5/B6），抽取时不再回退。
