# Android 客户端技术设计（veyl-android）

- 日期：2026-12-02，2026-12-03 按 iOS 已落地能力修订，2026-12-04 回写 A0 结论
- 状态：定稿（A0 spike 已完成，A1 起进入实现）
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
- **自身流量**：libbox 自己的出站连接**必须**走 `PlatformInterface.autoDetectInterfaceControl(fd)` → `VpnService.protect(fd)`；应用自身整包是否经 TUN，用 `addDisallowedApplication(自己的包名)`（A0 真机已确认生效；失败机型则接受控制面走隧道，与 iOS 一致）。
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

系统代理模式、本地文件导入（FR-2/CA-2 延后到第二版，第一版只做链接）、启动自动连接（FR-9，默认关且第一版不提供）、开机自启（FR-13，移动端不适用）、扫码、账号/支付、节点组、流量统计、多语言、App 内的常驻 VPN 开关（系统的 always-on 设置已支持，见 §6）、按需连接（on-demand）、桌面专属的菜单栏 / 关窗后台 / 无主界面形态（FR-14/15/16）。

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
        libs/libbox.aar     gitignore，脚本构建
    gen/android/            Tauri 生成的 Android 工程（提交；手工改动见 §11）
crates/veyl-client-core/
  src/                      从 client/iOS/src-tauri/src 抽出的平台无关业务模块 + Tauri 移动桥
```

> `client/iOS/src-tauri/src` 抽出后保留同名模块作为 `pub use veyl_client_core::…` 的转发层，保证 iOS 现有 `crate::tunnel::…` 引用不变；抽取批次**唯一的临时差异是 UA 版本号**（`veyl-ios/1.0.2` → `0.1.0`），P0-4b 已改为由 App 注入 UA（iOS 仍传 `veyl-ios/1.0.2`），核心只保证原样透传并由 verbatim 测试覆盖；P0-5 起选择器 tag 也由各端传入（iOS 仍是 `veyl-ios-local`）；其余行为不变（[`android-plan.md`](android-plan.md) P0）。

### 3.2 标识与平台参数

| 项 | 值（A0 最终确认） |
|---|---|
| applicationId | `org.dessage.veyl.android`（与 iOS 的 `org.dessage.veyl.ios` 同属 `org.dessage` 域） |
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
- **`@Command` 方法在主线程执行**：阻塞实现（如 `speedTest` 的 urlTest 等待）必须切到后台线程，
  完成后回主线程 `resolve/reject`；否则命令期间 WebView 无法重绘，按钮状态与排队点击都会失真。
- `state` 五态：`idle / connecting / connected / disconnecting / failed`。
- `substate` 仅 `connecting` 时出现：`requesting_permission`、`starting_service`。共享核心的 `TunnelSubstate` 需新增 `StartingService`（对 iOS 是加法，不影响现有序列化）。
- 传输层错误码用小写 wire 码：`start_failed / stop_failed / unsupported / invalid_state / switch_failed / secret_failed`。**状态里的 `error.code` 有两个来源**：Rust 状态机产生的是小写 wire 码；Kotlin 宿主上报的授权 / 撤销 / 超时等是 UPPER_SNAKE（`VPN_PERMISSION_DENIED`、`VPN_REVOKED`、`TUNNEL_START_TIMEOUT`…）。例外：宿主返回 `VPN_PERMISSION_DENIED` 时，Rust 映射为 `TunnelError::PermissionDenied` 并以同一 UPPER_SNAKE 码透传（其余 Rust 自产码仍小写）。UI 依据 `state` 与 `message/hint` 展示，**不得按 code 字符串硬编码匹配**（同 `client/iOS/docs/tunnel-contract.md`）。

**注册方式（Tauri 2.13 已确认）**：

- 插件 crate `build.rs`：`tauri_plugin::Builder::new(COMMANDS).android_path("android").build()`。
- Kotlin 包名 / 类名：`org.dessage.veyl.tunnel` / `VeylTunnelPlugin`。
- `src/lib.rs`：`api.register_android_plugin("org.dessage.veyl.tunnel", "VeylTunnelPlugin")`。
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
| `openTun(options): Int` | `VpnService.Builder` 填 address / route / dns / mtu → 返回 `pfd.fd`；fd 由进程级运行时持有并负责关闭（不 `detachFd`） |
| `autoDetectInterfaceControl(fd)` | `protect(fd)`（**必须**；否则 libbox 出站回环） |
| `findConnectionOwner(...)` | API 29+ 用 `ConnectivityManager.getConnectionOwnerUid`；**未命中、地址为空、API < 29 或调用异常时直接抛**（Go 侧按 error 处理，A0 实现），因此 API 24–28 上进程规则不可用。返回类型是 `ConnectionOwner`（v1.12.17 是 int32，这是最关键的签名变化）。v1.14.4 **没有 `useProcFS` 方法** |
| `startDefaultInterfaceMonitor` / `close…` | `ConnectivityManager.NetworkCallback` |
| `getInterfaces` | `NetworkInterface.getNetworkInterfaces()` + `ConnectivityManager` |
| `localDNSTransport` / `readWIFIState` / `clearDNSCache` | 最小实现或空实现；A0 按 AAR 签名补齐 |
| 其余（shell / bridge / tailscale） | 空实现；A0 实测启动路径不会调用它们 |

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
- libbox 启动失败 → `TUNNEL_START_FAILED`，附内核首条错误（A0 原样输出；截断与打码在 A1-2 实现）。
- **启动超时以先到者为准**：Rust 侧命令 / await 60 s；Kotlin 内部两段各 55 s——①系统授权弹窗（`requesting_permission`）55 s，比 60 s 略短，让机器先收敛、避免 core 先失败后又被「授权超时」文案覆盖；②启动阶段（`starting_service` 起算，`prepareStart` 会重置）55 s。Kotlin 先触发时上报 `TUNNEL_START_TIMEOUT` 并主动 `close` + `stopForeground` + `stopSelf`；Rust 先触发时统一映射为小写 `start_failed`。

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

> **A0 实测（2026-12-04）**：配置必须用控制面「移动端导出」的原样内容，`route.rules` 里的 `sniff` 与 `hijack-dns` 不能删。只保留 tun + dns 而没有 `hijack-dns` 时，DNS 会作为普通 UDP 被代理到 tun 内的 DNS 地址（如 `172.18.0.2:53`），形成自环。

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
  - 从最近任务划掉 App = 结束整个进程（v0.1.5 起）：连接中先同步停隧道（关 libbox 与 TUN、删明文配置快照）并显式 `stopService`（清掉 AMS 的 start-requested 记录，避免按 crashed service 再拉起），退出在 `super.onDestroy()` 这一步完成（Tauri 的 `_exit` 可能在该调用返回前就结束进程，未结束时由末尾 `halt(0)` 兜底，两者都跳过 native 终止器）；重开 App 需重新连接；按 Home 不影响隧道。例外：系统开了 always-on VPN 时，划掉后系统可能重新拉起 VpnService 并恢复连接。App 每次启动/回前台先调 `tunnelStatus()`，服务在跑且带配置 → 恢复为 `CONNECTED`；服务不在 → IDLE。
  - `onStartCommand` 返回 `START_NOT_STICKY`；空 Intent / VpnService action 且没有持久化配置时立即 `stopSelf`（有配置则恢复，见下）。
  - 服务进程被系统杀死 → 隧道停止；下次启动仍以 `tunnelStatus()` 为准。
  - **always-on VPN：支持**。系统以 null Intent 或 `android.net.VpnService` action 拉起服务时，
    从 Keystore 密文（`always-on.config` / `always-on.profileId`）恢复上次手动连接的装配结果：
    不需要 Activity、不再请求授权，状态机与通知照常（连接中 → 已连接）。`<service>` 声明
    `android.net.VpnService.SUPPORTS_ALWAYS_ON=true`（对应 AOSP
    `VpnService.SERVICE_META_DATA_SUPPORTS_ALWAYS_ON`）。
  - 恢复失败（密文损坏、内核起不来）：保留服务与错误通知、不 `stopSelf`——lockdown 下隧道
    没起来会断网，服务无声消失只会更难排查；下一次系统拉起或用户打开 App 再重试。
    没有持久化配置时仍干净收尾（停前台、清活动标记、`stopSelf`），不伪造连接。
  - 已知行为：用户在 App 里断开后服务停止，但系统仍可能在开机 / 网络变化时按 always-on
    再次拉起并恢复连接；本版不做抑制。
  - 配置过期：持久化的是「上次手动连接」的结果，节点变更需在 App 里重新连接一次才会刷新。
    删除配置时 core 调 `secretsDelete(profileId)`，Kotlin 删除成功后若该 account 正是持久化的
    profileId，会一并清掉 `always-on.config` / `always-on.profileId`，开机不再恢复已删除的配置；
    断开本身不删除（always-on 需要）。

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

- `android:allowBackup="false"`：避免配置与令牌进入系统备份。libbox 运行期还会把含节点凭据的装配结果明文写到 `filesDir/configuration.json`（崩溃时复制进 `crash_reports/<时间>/`），Kotlin 在所有隧道终止路径、command server 关闭之后 best-effort 删除该文件；`crash_reports/` 副本暂不处理（当前没有导出日志功能）。该项只挡云备份——Android 12+ 的 D2D 迁移在部分 OEM 机型上无法从 manifest 关闭（官方文档明确）。残余窗口：进程被强杀且之后从未创建过 Service 时，快照会留到下一次终止再删（应用私有目录且云备份已关）。
- 不写外部存储；不导出配置（第一版不做）。
- Keystore 密钥别名 `veyl.subscription.v1`；解密失败 / 条目损坏时**删除并按缺失处理**，允许重新导入覆盖（PC 评审 B5）。
- 卸载 App 会带走私有目录与 Keystore 条目；首次启动按 `profiles.json` 回收孤儿目录与临时文件（共享核心 `Store::recover`）。

---

## 8. VpnService 与 libbox

### 8.1 VpnService 生命周期

- `VpnService.prepare(context)` 返回非 null 时拉起系统授权；结果经 Activity 回调交给插件（A0 已确认 Tauri 插件 Activity 的 `startActivityForResult` 入口）。
- 授权成功后 `startForeground`，再启动 libbox；失败/断开时必须 `stopForeground` + `stopSelf`。
- **A0 已验证**：`VpnService.prepare` 从 Tauri 插件 Activity 用 `startActivityForResult` 拉起，允许/拒绝两条分支都走 `@ActivityCallback`；`specialUse` 前台服务在 Android 15 真机被接受。
- **前台服务类型**：`android:foregroundServiceType="specialUse"`，并声明
  `<property android:name="android.app.PROPERTY_SPECIAL_USE_FGS_SUBTYPE" android:value="vpn"/>`；
  权限 `FOREGROUND_SERVICE`、`FOREGROUND_SERVICE_SPECIAL_USE`。A0 已在 Android 15 真机确认被接受；Play 声明要求留 A3。
- 通知：低重要性常驻通知，内容「已连接 · 展示名」，动作「断开」，点击打开 App；展示名对含 `.` / `:` 的 tag 打码，避免锁屏暴露节点地址。
- Android 13+ 首次连接请求 `POST_NOTIFICATIONS`；被拒不影响隧道，但通知不可见，需在设置页提示。

Manifest 需要（**由插件 build.rs 用 `tauri_plugin::mobile::update_android_manifest` 注入**；`gen/android` 只当生成物，不手改）：

```xml
<uses-permission android:name="android.permission.FOREGROUND_SERVICE"/>
<uses-permission android:name="android.permission.FOREGROUND_SERVICE_SPECIAL_USE"/>
<uses-permission android:name="android.permission.POST_NOTIFICATIONS"/>
<uses-permission android:name="android.permission.ACCESS_NETWORK_STATE"/>

<service
    android:name="org.dessage.veyl.tunnel.VeylVpnService"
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

- AAR 由 `client/Android/scripts/build-libbox-android.sh` 构建：锁定 `v1.14.4`，浅克隆到 `~/.cache/veyl-android/libbox/v1.14.4/src`（`VEYL_LIBBOX_BUILD_DIR` 可覆盖），执行
  ```
  go run ./cmd/internal/build_libbox -target android -platform android/arm64,android/arm
  ```
  一次产出 `libbox.aar`（API 24）与 `libbox-legacy.aar`（API 21，去掉 naive outbound）；脚本只把 `libbox.aar` 拷到插件 `android/libs/`，并计算记录 sha256（同时写 `libbox.aar.sha256`）。AAR 不入库。
- `-javapkg=io.nekohasekai` / `-libname=box` 是 `build_libbox` 源码里写死的 gomobile 参数，**不是它的命令行 flag**；`build_libbox` 的 flag 只有 `-target` / `-platform` / `-debug`。脚本不会自动安装 gomobile。
- 工具链要求：Go ≥ 1.25.5（`go.mod`）；OpenJDK 17（`build_libbox` 强校验 `java --version` 含 `openjdk 17`）；Android SDK（`licenses/android-sdk-license`、`build-tools`、`platforms/android-24+` 的 `android.jar`）；`$(go env GOPATH)/bin` 下同时有 `gomobile` 与 `gobind`（`github.com/sagernet/gomobile` v0.1.12，与 go.mod 对齐）。
- NDK：可复现版本 `28.0.13004108`；脚本按「显式 `ANDROID_NDK_HOME` → `<sdk>/ndk/28.0.13004108` → `<sdk>/ndk` 最高版本（`sort -V`）」选择，用非固定版本会警告（本机 27 也能构建通过，但与官方产物不完全一致）。
- **2026-12-04 实测**：libbox v1.14.4，AAR `sha256 6c7ad926aef72571821cb4fed73e9e38adecc7281a9b49d597e117f404b7b21b`；sing-box `v1.14.4 @ c005f35300ce76427dc285481ec5695f5b179cd2`；ABI `arm64-v8a` + `armeabi-v7a`，约 55 MB；构建环境 NDK 28.0.13004108 / gomobile v0.1.12 / go 1.27.3 / Temurin 17。
- 启动顺序：`Libbox.setup(SetupOptions)` → `CommandServer(handler, platform)` → `start()` → `startOrReloadService(config, OverrideOptions())`。**`CommandServer.start()` 必须先于 `startOrReloadService`**（它负责建立 command.sock）。停止：`closeService()` → `close()`。
- `PlatformInterface.openTun(TunOptions)` 返回 **int fd**（不是 `ParcelFileDescriptor`）：实现里用 `VpnService.Builder` 建 TUN 后返回 `pfd.fd`；fd 由进程级运行时统一持有和关闭。
- `PlatformInterface.getInterfaces()` **必须返回真实网卡表**：libbox 用 `updateDefaultInterface` 传来的 index 在接口表里按 index 查找，空表会导致默认接口恒为 nil，出站全部报 `no available network interface`。`flags` 用 Linux IFF 值：UP `0x1`、BROADCAST `0x2`、LOOPBACK `0x8`、POINTOPOINT `0x10`、RUNNING `0x40`、MULTICAST `0x1000`。
- v1.14.4 的 `PlatformInterface` 共 26 个方法，签名一律以 AAR `javap` 为准。与 openmesh 参考的 v1.12.17 相比，关键变化是 `findConnectionOwner` 返回 `ConnectionOwner`（原 int32），另有 shell / bridge / neighbor / notification 等方法的增删；具体差分以 AAR 为准，不在文档里逐一维护。
- `SetupOptions`（A0 取值）：`basePath` / `workingPath` = `filesDir`，`tempPath` = `cacheDir`，`logMaxLines` 3000，`debug=true`，`crashReportSource="veyl-android"`，`appVersion` / `appMarketingVersion`，`oomKillerEnabled=false`，`powerReportEnabled=false`。日志转发到 Android log（A0 为 `debug=true` 原样输出；打码与截断在 A1-2 实现）。
- 内核首条错误 A0 原样回传（截断与打码在 A1-2 实现）；不把完整配置写日志。

### 8.3 自身流量与回环

两件事分开处理：

1. **libbox 的出站连接**（连节点、下载规则集）：必须 `protect(fd)`。实现 `PlatformInterface.autoDetectInterfaceControl(fd)` → `VpnService.protect(fd)`，并让 `usePlatformAutoDetectInterfaceControl()` 返回 `true`。这是 libbox 的既定契约，openmesh 与 SFA 都这样做；不实现会出现出站回环。
2. **App 自身整包是否经 TUN**（Rust 订阅拉取、WebView）：
   - 首选 `VpnService.Builder.addDisallowedApplication(context.packageName)`，让自身流量绕过 VPN；这样订阅刷新不依赖隧道是否健康。
   - **A0 已真机验证生效**（日志 `ok`，见 §8.3）；若后续机型失败，退回「控制面走隧道」——与 iOS 当前口径一致，不阻塞连接；此时只保证 libbox 出站被 `protect`。
   - 不使用 `addAllowedApplication`（需要枚举其它应用，不可维护）。

**A0 真机结果（2026-12-04）**：`protect(fd)` 反复 `ok`，无出站回环；`addDisallowedApplication(自身包名)` 返回 `ok`，自身流量不被 TUN 接管，控制面可直连，因此不需要退回「控制面走隧道」。

### 8.4 进程模型

**第一版：同进程前台服务**（Tauri App、Rust 核心、Kotlin 插件、VpnService、libbox 同一进程）。

理由：

- 插件命令、状态 Channel、command client 都在同一进程，链路最短；iOS 已验证的状态机与 reconcile 逻辑可以直接复用。
- 拆 `:tunnel` 进程会引入配置交接（Binder / Intent）、状态回传（AIDL / Messenger / 文件）、命令转发三套接口，每个都要单独定契约与测试，A0/A1 成本翻倍。
- v0.1.5 起从最近任务划掉 App = 结束整个进程：连接中先同步停隧道（关 libbox 与 TUN、删明文配置快照）并显式 `stopService`（避免 AMS 按 crashed service 重启），退出在 `super.onDestroy()` 这一步完成——`_exit` 可能在该调用返回前就结束进程，未结束时由末尾 `halt(0)` 兜底；两者都跳过 native 终止器（旧路径下 tao 在最后一个窗口销毁后调 `std::process::exit`，其 C/C++ 终止器与 WebView / HWUI、libbox（Go）线程竞争已销毁的 pthread mutex，真机（SM-F711U1 / Android 14）实测 FORTIFY abort）。真机（0.1.5 发布包）3 轮划掉中 2 轮无 halt 行（走 Tauri 退出路径：`run_return` 返回后紧接 `_exit`，日志无 halt 行即未走到 Kotlin 兜底）、1 轮由 `halt(0)` 收尾。重开 App 需重新连接；按 Home 不结束进程。always-on 开启时系统仍可能在划掉后重新拉起服务。

**为将来拆分留接缝**（第一版就做，成本很低）：

- 配置在启动 libbox 前先原子写入 `filesDir/veyl/running/config.json`（含 profileId、writtenAt 信封），服务从文件读，不依赖主进程内存。
- 服务状态同时写 `filesDir/veyl/running/status.json`（starting / ready / failed + 节点 + 时间），插件 `tunnelStatus` 优先读内存，读不到读文件。
- 命令全部走「插件 → 服务单例」的进程内调用；将来把单例换成 Binder 代理即可，Rust 侧不变。

**升级条件**：划掉任务在 v0.1.5 起会主动停隧道并结束进程；若产品要求划掉后隧道继续，再把 VpnService 声明为 `android:process=":tunnel"`，把 `config.json` / `status.json` 升级为正式交接契约。该改动只动 manifest 与 Kotlin 插件，Rust 核心不变。

### 8.5 系统约束

- 手动连接只能由用户前台动作启动（Android 12+ 后台启动限制）；always-on 的时间点由系统策略决定，不做开机自启与自动重连。
- 从最近任务划掉 App 会结束进程：连接中先停隧道（关 libbox 与 TUN、删明文配置快照）并显式 `stopService`（清 AMS start-requested，不再按 crashed service 重启），退出在 `super.onDestroy()` 这一步完成（连接中 `_exit` 可能在该调用返回前结束进程，未结束时由 `halt(0)` 兜底；未连接划掉不进 halt 分支，同样由 Tauri 退出路径结束）；重开需重新连接；按 Home 不结束进程。例外：always-on 开启时系统可能重新拉起 VpnService 并恢复连接。App 启动/回前台仍必须先 `tunnelStatus()`，以服务状态为准（§6）。
- `onStartCommand` 返回 `START_NOT_STICKY`；空 Intent / VpnService action 且无持久化配置时 `stopSelf`，不伪造连接。
- 系统回收服务后隧道停止；`onRevoke`、`onDestroy` 必须清理 libbox 与通知。
- **Always-on VPN：支持系统设置（A2-4）**。系统以 null Intent / `android.net.VpnService` action 拉起时，从 Keystore 密文（`always-on.config` / `always-on.profileId`）恢复上次手动连接的配置，不经 Activity、不再请求授权；恢复失败保留服务与错误通知让 lockdown 下的断网可见，无配置时 `stopSelf`。App 内不提供开关。已知窄窗口（不是 bug）：恢复线程已进入 `launchWorker` 后，手动连接会因 start-in-progress 守卫被忽略，命令可能由恢复流程的 `CONNECTED` 满足、跑的是密文旧配置；`restoreToken` 只覆盖读盘与待投递窗口，要让手动启动抢占恢复线程需要更大改动。
- **Private DNS（系统 DoT）不影响 hijack-dns**：VPN 网络的 DNS 由 `Builder.addDnsServer` 固定为隧道内的 `172.18.0.2` / `fdfe:dcba:9876::2`，系统解析器把查询发进 TUN；`dns_mode: "hijack"` 下 `{protocol:"dns", action:"hijack-dns"}`（sniff 之后）直接应答。Private DNS 的关 / 自动 / 开启只作用于底层物理网络的解析器，不会绕过 VPN 的 DNS 地址。依据 AOSP 网络模型与配置结构的判断，Android 15 已走查，其余版本未测（见 §12.4）。
- **IPv6 不做按底层网络裁剪**：mobile export 的 TUN 同时声明 `172.18.0.1/30` 与 ULA `fdfe:dcba:9876::1/126`，auto_route 下 `openTunFromLibbox` 在 v6 地址存在时补 `::/0`（与 SFA 同口径）。底层网络没有 IPv6 时，v6 流量进隧道后由代理远端出网；命中「直连」规则的 v6 目标会失败并按正常 AAAA→A 回落，与不装 VPN 时一致。`getInterfaces()` 返回真实接口表（link-local 去掉 `%scope`），libbox 只按 index 找默认接口，不依赖全局 v6 地址。结论：**无需改动**（依据 sing-box v1.14.4：配置只给 TUN 地址，`protocol/tun/inbound.go` 的 `Inet6RouteAddress` 只来自配置的 `route_address`；API 33+ 的 `::/0` 由 `openTunFromLibbox` 补，更低版本来自 `experimental/libbox/service.go:64` 的 `BuildAutoRouteRanges`）。
- **crashed-service 重启后新实例只执行了 onCreate（修复前 v0.1.4 及以前的 Android 15 真机观察）**：划掉任务后系统按 start-requested 重启服务，日志里新实例只出现 onCreate；`onStartCommand` 是否投递无法从日志确认，旧进程的前台态与通知会残留。`onCreate` 挂 1.8 s 兜底按防御保留：未收到命令 + 运行时 IDLE + 活动标记（`filesDir/veyl/tunnel-active`）存在时，清前台通知、清标记并 `stopSelf()`；标记只在 `startTunnel` 写入，正常但投递慢的启动不会被误杀。v0.1.5 真机验收仍观察到一次 `Scheduling restart of crashed service … for start-requested`（进程退出时服务仍在 start-requested）；补丁批次起划掉时在退出前显式 `stopService` 清掉该记录，`onCreate` 兜底继续保留为防御。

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
| `TUNNEL_START_TIMEOUT` | Kotlin 侧 55 s 内未就绪（系统授权弹窗或启动阶段） | 重试；弱网下稍后 |
| `TUNNEL_STOP_TIMEOUT` | Kotlin 侧断开 8 s 未完成，已强制收尾 | 重新检查连接状态 |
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

- 环境（A0 实测）：Temurin JDK 17；Android SDK `platforms;android-36` / `android-37.0`、`build-tools;36.0.0` / `37.0.0`；NDK `28.0.13004108`（`27.0.12077973` 也能构建，会警告）；`adb`（platform-tools）；Rust targets `aarch64-linux-android`、`armv7-linux-androideabi`、`x86_64-linux-android`。
- Gradle / AGP / Kotlin（`gen/android`）：AGP 9.5.2、Kotlin 2.2.10；app `compileSdk` / `targetSdk` 37、`minSdk` 24，jvmTarget / Java 源目标 1.8。`tauri-android` 库自身 compileSdk 36。
- `gen/android` 已入库（含 `settings.gradle`、根 `build.gradle.kts`、`app/`）。其中有两处**手工改动**，重新 `tauri android init` 前必须备份并重放：
  1. 根 `build.gradle.kts` 的 `allprojects { repositories { flatDir { dirs(rootProject.file("../../plugins/veyl-tunnel/android/libs")) } } }`——插件模块声明了 flatDir，但 libbox 的解析发生在消费方（app）上下文，只在插件模块里声明不够；
  2. `gradle.properties` 的 `systemProp.http(s).nonProxyHosts` 公共仓库直连白名单。
- 插件：Kotlin 源放在 `src-tauri/plugins/veyl-tunnel/android/`，由 `android_path` 接入；`gen/android` 重新生成不会丢插件源码。插件 `build.rs` 用 `tauri_plugin::mobile::update_android_manifest` 注入 VpnService 声明与权限，**不手改 manifest**。
- libbox：`scripts/build-libbox-android.sh` 从锁定 tag 构建、计算并记录 sha256 后放到插件 `android/libs/libbox.aar`（整个 `libs/` gitignore）；版本、sha256、ABI 与工具链版本见 §8.2。
- 开发服务器：本机 Wi-Fi 开了客户端隔离，`tauri android dev` 连不上开发服务器；改用 USB + `adb reverse tcp:1420 tcp:1420` 并设 `TAURI_DEV_HOST=127.0.0.1`，或走有线。真机验证也走 `npx tauri android build --debug --apk` + `adb install`。
- 签名：keystore 从环境 / 密钥管理读取，不入库；AAB / APK 按渠道出。
- 体积：APK/AAB 构建后实测；超阈值时按 ABI split（libbox 默认只出 arm64-v8a + armeabi-v7a）。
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
- 生命周期：划掉后进程结束、隧道停止（重开 App 才能重连）；开启 always-on 时，系统可能重新拉起并恢复连接。另验重启 App 的状态恢复、空 Intent 重建服务、always-on 启动。
- 节点切换：热切换不断流、出口 IP 变化；热切失败回退重启；切换失败回退原配置。
- 测速：连接中测单节点 / 全部；结果三态；冷启动读上次快照；未连接时测速被拒。
- 分流：Smart/Global 生效且能恢复；切换后重启隧道。
- 刷新：手动刷新后节点数更新；401 保留旧配置与隧道；规则源不可达时可见失败（CA-12）。
- 异常：飞行模式、系统杀进程、配置零节点、启动/断开超时。
- 兼容：Private DNS 关 / 自动 / 开启三档各一次（结果见 §12.4）；IPv6 可用 / 不可用各一次；Android 13+ 通知权限拒绝。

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
| CA-9 退出 | **平台改写**：App 内断开或系统撤销后隧道关闭；从最近任务划掉 = 停隧道并结束进程（v0.1.5 起），以重开 App 后的状态为准。例外：always-on 开启时系统可能重新拉起并恢复连接 |
| CA-10 断网恢复 | 第一版不承诺自动恢复；真机验证「断网后可一键重连」 |
| CA-11 日志 | 适用 |
| CA-12 冷启动规则集 | 适用：首次连接拉取成功；规则源不可达时可见失败 |
| CA-13 关窗与唤回 | 桌面专属，N/A |

---

### 12.4 兼容矩阵（Android 版本）

真机记录只有 Android 15（SM-F711U1）；其余版本一律「未测 / 依据 API 文档判断」，**不得当成已验证**。

| 能力 | Android 15（已测） | Android 13–14 | Android 7–12（minSdk 24） |
|---|---|---|---|
| VPN 授权 `VpnService.prepare` + Activity 回调 | ✅ 允许 / 拒绝分支均走通（A0） | 依据 API 文档判断 | 依据 API 文档判断 |
| 前台服务类型 | ✅ `specialUse` + `PROPERTY_SPECIAL_USE_FGS_SUBTYPE` 被接受 | 依据 API 文档判断：SDK < 34 走两参 `startForeground` | 走两参 `startForeground`（`startForegroundCompat` 分支） |
| 通知 | ✅ 常驻通知与「断开」动作在真机出现（A2-1a） | 未测（Android 13+ 才有 POST_NOTIFICATIONS） | 不适用（无运行时通知权限） |
| crashed-service 重启 | ⚠️ 观察到重启（onStartCommand 未确认） | 未测 | 未测 |
| Private DNS | ✅ 关 / 自动 / 开启三档走查：hostname 档系统 DoT 探测在底层失败，隧道内解析不受影响 | 未测 | 未测 |
| 底层 IPv6（无） | ✅ ULA 地址 + `::/0`（策略表 1072），断开无残留 | 未测 | 未测 |
| 底层 IPv6（有） | 未测 | 未测 | 未测 |
| 空 Intent / always-on 拉起 | ✅ 已走查（记录见 android-plan A2-4） | 未测 | 未测 |

---

## 13. 里程碑

| 阶段 | 内容 | 出口条件 |
|---|---|---|
| **P0 共享核心** | 新建 `crates/veyl-client-core`，把 iOS 已验证的 Rust 模块搬入，iOS 留转发层 | core 与 iOS 两条 `cargo test` 全绿、真机连接回归通过；交叉 review |
| **A0 spike（约 5–6 天，含结论回写）** | 空 Tauri Android 工程 + Kotlin 插件 + libbox + VpnService；硬编码一份 dev profile | ✅ 2026-12-04：真机连上并上网；libbox Kotlin API、前台服务类型、minSdk/ABI、`protect` 与自身包名排除均已确认（§14） |
| **A1 产品闭环（3–4 周）** | 导入链接、配置列表、连接/断开、节点热切换与回退、Smart/Global、测速与冷缓存、手动刷新、错误与日志、Material 3 界面 | A-1…A-9 在真机通过 |
| **A2 加固（1–2 周）** | 进程死亡/撤销/飞行模式、401、Private DNS、IPv6、通知权限、打包与 GPL 材料、真机矩阵 | 真机清单全绿；APK 可分发给内测 |
| **A3 商店（按需）** | Google Play VPN 政策、国内商店资质、商店材料 | 政策核实通过；AAB 可提交 |

> P0 是唯一会动 iOS 的阶段，必须单独一批、单独 review、单独提交；Android 的 A0 可以在 P0 之前并行开始（A0 用硬编码配置，不依赖共享核心）。

---

## 14. A0 结论与遗留事项

A0 于 2026-12-04 收口：真机 SM-F711U1 上 TUN 建立、出站走 shadowsocks、系统标记 VPN `CONNECTED` + `VALIDATED`，浏览器可上网。

### 14.1 待核实项结论

| # | 事项 | 结论 |
|---|---|---|
| 1 | libbox v1.14.4 Kotlin API 签名 | **已核实**（AAR `javap`）：`PlatformInterface` 26 个方法；`openTun(TunOptions) → int`；`SetupOptions` 字段见 §8.2；`CommandServer.start()` 先于 `startOrReloadService`。`CommandClient` 留 A1-8 实测。 |
| 2 | Android 14/15 前台服务类型 | **已核实**：`specialUse` + `PROPERTY_SPECIAL_USE_FGS_SUBTYPE=vpn` 在 Android 15 被接受；Play 声明要求留 A3。 |
| 3 | minSdk / ABI / NDK / Go / gomobile | **已确定**：minSdk 24；ABI `arm64-v8a` + `armeabi-v7a`；NDK 可复现版本 28.0.13004108（27 可用但警告）；go 1.27.3；gomobile v0.1.12；AAR sha256 `6c7ad926…b7b21b`。 |
| 4 | Tauri 插件注册 / Channel / 线程模型 | **插件注册已核实**（ping 真机通过）；`Channel` 类型为 `app.tauri.plugin.Channel`（`__CHANNEL__:<id>` 反序列化），实际使用在 A1-3 验证；同步命令阻塞 wry 的 IPC executor（不在 UI 线程），等待 Activity 结果或长命令需改异步。 |
| 5 | `addDisallowedApplication(自身包名)` | **已核实生效**：日志 `ok`，自身流量不经 TUN，控制面直连。 |
| 6 | `protect(fd)` 调用时机与失败日志 | **已核实**：`autoDetectInterfaceControl` 反复 `ok`，无回环。 |
| 7 | `VpnService.prepare` 授权回调 | **已核实**：插件 Activity `startActivityForResult` + `@ActivityCallback`，允许/拒绝两条分支可用。 |
| 8 | `gen/android` 覆盖与提交策略 | **已定**：`gen/android` 入库；根 `build.gradle.kts` 的 `allprojects` flatDir 与 `gradle.properties` 直连白名单是手工改动，重跑 `tauri android init` 前备份重放（§11）。 |
| 9 | IPv6 / Private DNS | 推迟 **A2-2**（A0 用 IPv4 验证；profile 带 `::/0` 与底层无 IPv6 的行为待测）。 |
| 10 | 控制面拉取在隧道内的行为 | 自身包名排除生效，走底层网络直连；**A1-9** 复核 401/刷新路径。 |
| 11 | command server 热切换 / `urlTest` 时延与并发 | 推迟 **A1-8**。 |
| 12 | 进程死亡 / 划掉任务 / OEM 清理 | 推迟 **A1-2 / A2-1**。 |
| 13 | GPL-3.0 分发合规 | 发版前（A2-3）。 |
| 14 | applicationId / 应用名 / 图标 | **已定**：`org.dessage.veyl.android`、`veyl`、粉色 blob 图标（源自 iOS AppIcon）。 |
| 15 | Always-on VPN / Lockdown | 已完成 **A2-4**（系统设置支持；Android 15 开机恢复已走查，记录见 android-plan A2-4；lockdown 行为未单独走查）。 |
| 16 | Google Play VPN 政策 / 国内商店 | 推迟 **A3**。 |
| 17 | 真机型号与版本矩阵 | 已有 SM-F711U1（Android 15）；完整矩阵在 **A2-2**。 |
| 18 | 返回键 / 预测性返回 / insets | **A1-4/A1-5**；A1-4 已用 history 在浏览器模拟，真机验证在 A1-5。 |
| 19 | 测速快照格式与清理 | **A1-7/A1-8**（对齐 iOS `speeds.json`）。 |
| 20 | UI 设计稿与实现分批 | `android-ui.md` 已定稿，按 A1-4～A1-7 实现。 |

### 14.2 A0 遗留问题与去向

| 问题 | 影响 | 去向 |
|---|---|---|
| 状态机窄竞态：`stop` 发生在 `STARTING` 且 start 线程尚未返回时，紧接着 `connect` 可能收到「隧道已在运行」 | 亚秒级误报 | **A1-2**（给启动加超时与状态机） |
| `getInterfaces().next()` 抛异常会越过 JNI 到 Go | 极端情况下进程 abort | **A1-2**（整体兜底） |
| `NetworkInterface.metered` 恒 false | hybrid/fallback 策略下非默认接口 expensive 不准 | **A1-2** |
| Private DNS / IPv6 / 真机版本矩阵 | 与 §14.1 #9 对应 | **A2-2** |
| `CommandServerHandler.serviceStop()` 在 libbox 线程回调，当前直接调 `stopTunnel` | 线程模型未定义 | **A1-3**（统一切主线程/串行队列） |
| VPN 启动后接口监测可能失聪（`registerDefaultNetworkCallback` 返回 tun 或收不到底层变化） | 切换网络后出口不更新 | **A2-2** |
| 通知权限未请求、小图标用 launcher 图 | Android 13+ 通知可能不显示 | **A1-2 / A1-3** |
| `SetupOptions.fixAndroidStack` 未开启 | 特定机型栈修复缺失 | **A1-2** 评估 |
| `exported` / `build.rs` 注入失败只打 warning | 注入失败会静默 | **A1-2**（构建期显式失败） |
| `reload` 路径可能二次 `establish()` | 热重载后 TUN 泄漏风险 | **A1-8** |

---

## 15. 与 PC / iOS 的关系

- **共享**：品牌与 logo、配置模型与字段、拉取规则、Smart/Global 算法、状态机与错误文案口径、Rust 核心 crate。
- **不共享**：隧道层（PC 是特权 helper + 自建 sing-box；iOS 是 NE 扩展；Android 是 VpnService + libbox）、系统集成（菜单栏/登录项 vs 前台服务/通知）。
- **代码复用**：Rust 核心抽到 `crates/veyl-client-core`，三端依赖同一份；Android 与 iOS 的插件实现同一组命令与事件，UI 各自按平台重做。
- **基线**：共享核心以 iOS 当前已通过测试的实现为基线；PC 的刷新/删除竞态、同步错误落盘、secrets 损坏等问题已在 iOS 版本中规避（B1/B2/B4/B5/B6），抽取时不再回退。
