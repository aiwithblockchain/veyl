# iOS 节点测速设计

- 日期：2026-12-03
- 状态：设计稿，待评审
- 范围：iOS 客户端「节点好不好用」的延迟测速。只写设计，不改代码。
- 上游：[`client-apps.md`](client-apps.md)、[`client-apps-technical.md`](client-apps-technical.md) §6、[`ios-technical.md`](ios-technical.md) §4/§5/§6/§8
- 事实边界：libbox 1.14.4 的头文件、`experimental/libbox` 源码、`daemon` gRPC 实现、`common/urltest`、`protocol/group/selector.go`，以及本仓库扩展/插件的现有代码。文中标注了行号；未在真机验证的部分集中在 §15。

---

## 0. 结论摘要

- **iOS 的真实约束**：`NEPacketTunnelProvider` 扩展只在 VPN 建立后运行；未连接时没有 sing-box service，也就没有 URLTest 的宿主。**测速只能在隧道内进行**，与 Hiddify 等客户端的做法一致；未连接时不做「临时内核」探测。
- **连接后自动测速**：隧道 `ready` 后，扩展在非 DEBUG 构建里自动对**当前运行配置的全部节点**跑 URLTest（≤4 并发、单节点 16s 最终判定），结果通过 `speedChannel` 推给主 App，并落一份 App Group 快照；失败节点保持 `unreachable`/`untested`，**不阻断连接**。
- **推荐路径 A：测速在扩展内执行**。主 App 用 `sendProviderMessage` 触发/拉取；扩展用**进程内 `LibboxCommandClient`** 连自己的命令服务器 socket，调 `urlTest(tag)`，从 `SubscribeOutbounds` 取 `urlTestTime`/`urlTestDelay`。**主 App 不链接 Libbox**。
- **只做真实 URLTest**：libbox 的 `StartedService.URLTest` 通过节点发真实 HTTP HEAD（默认 `https://www.gstatic.com/generate_204`）。禁止裸 TCP/ICMP；不做「先切 selector 再测」。
- **三态**：`ok`（带延迟 ms）/ `unreachable` / `untested`。未测过永远显示「未测速」，不显示 `0 ms`，也不显示「良好」。
- **热切换可行**：`LibboxCommandClient.selectOutbound(groupTag, outboundTag)` 在 1.14.4 可用；服务器要求 group 是 `*group.Selector`、tag 是成员，成功后在**不重启隧道**的情况下原地换 selected。用户点「切换」/「切到最快」走这条；失败再回退到现有 stop→start 重启路径。
- **首次连接默认节点**：沿用 `selected_node`，否则 selector 的默认（服务端第一个节点）。自动测速完成后再提示「最快：X（N ms），是否切换」，**不自动切**（与「测速后由用户选节点再连」的既有产品决定一致）。
- **未连接时**：按钮禁用，文案改为「连接后自动测速」；节点列表展示**上次缓存结果**（持久化，见 §9），没有缓存就 `untested`。
- **结果来源的坑**：libbox 测试失败会 `DeleteURLTestHistory`，outbound 的 `urlTestTime/urlTestDelay` 回到 0，和「从没测过」无法区分。扩展必须按「本次请求过的 tag」推断 `unreachable`，见 §8。

---

## 1. 硬口径（不可违反）

1. **真实 URLTest/delay**：只调用 libbox 的 `urlTest`，由 sing-box 通过节点发 HTTP HEAD。禁止用 `connect()`/裸 TCP/ICMP 测端口或连通性。
2. **三态**：`ok` / `unreachable` / `untested`。`untested` 是默认值；「进行中」是 UI 瞬态，不落缓存。
3. **不显示假数据**：未测过不能显示为 `0`，也不能显示「良好」；测速失败与未测过要分开。
4. **测速本身不改变当前出口**：测速只对目标 outbound 发 HEAD，不调用 `selectOutbound`。只有用户显式点「切换 / 切到最快」才调 `selectOutbound`（§3D）。
5. **只在连接态测速**：没有运行中的 service 就不测；自动测速在 `ready` 之后触发，未连接时显示缓存与「连接后自动测速」。
6. **不阻断连接**：自动测速异步跑，连接先可用；测速失败只影响节点状态，不影响隧道。

---

## 2. 事实边界与证据

### 2.1 URLTest 的真实实现

- `LibboxCommandClient` 暴露 `- (BOOL)urlTest:(NSString*)outboundTag error:(NSError**)error;`（`Libbox.objc.h:660`）。
- `LibboxCommandServer` 的 `URLTest` 被 gomobile **跳过**：`// skipped method CommandServer.URLTest with unsupported parameter or return types`（`Libbox.objc.h:790`）。所以**扩展的 Swift 不能直接调服务器的 URLTest**，必须走 `LibboxCommandClient`。
- 客户端 `URLTest` 只是发一个 gRPC：`URLTestRequest{OutboundTag}`（`experimental/libbox/command_client.go:599-609`）。
- 服务器 `StartedService.URLTest`（`daemon/started_service.go:717-758`）：
  - `serviceStatus.Status != ServiceStatus_STARTED` → `os.ErrInvalid`（未连接/启动中）；
  - `outboundManager.Outbound(tag)` 找不到 → gRPC `codes.NotFound`；
  - 如果 outbound 是 `*group.URLTest` → `go urlTest.CheckOutbounds()`（测全部成员）；
  - 如果是 `adapter.OutboundGroup`（如 selector）→ `go group.URLTestOutbounds(...)`（测全部成员）；
  - **普通节点 outbound** → `go urltest.URLTest(boxService.ctx, "", outbound)`：成功 `StoreURLTestHistory`，失败 `DeleteURLTestHistory`。
  - 关键：**RPC 立即返回**，测试在 goroutine 里异步跑；RPC 不返回延迟，结果从订阅流里来。
- `common/urltest/urltest.go:83-160`：
  - `link == ""` 时默认 `https://www.gstatic.com/generate_204`；
  - `http.MethodHead`，`CheckRedirect = ErrUseLastResponse`；
  - `http.Client.Timeout = C.TCPTimeout`；`constant/timeout.go:9-10` 里 `TCPConnectTimeout = 5s`、`TCPTimeout = 15s`。
  - 所以**单节点最坏 15s**，不是 5s。这一点直接决定 §7 的超时设计。

### 2.2 结果从哪里来

- 客户端 `SubscribeOutbounds`（`command_client.go:569-584`）→ 服务器 `StartedService.SubscribeOutbounds`（`daemon/started_service.go:1154-1190`）：
  - 订阅 `urlTestObserver`；history 的 `Store/Delete` 都会 `notifyUpdated`；
  - 每次推送 `OutboundList`，每个 item 的 `UrlTestTime = history.Time.Unix()`、`UrlTestDelay = history.Delay`；没有 history 时两者为 0。
- Swift 侧：`LibboxCommandClientHandler` 的 `writeOutbounds:` 收到 `LibboxOutboundGroupItemIterator`（`Libbox.objc.h:231-249`）；`LibboxOutboundGroupItem` 有 `tag/type/urlTestTime/urlTestDelay`（`Libbox.objc.h:1311-1321`）。
- **失败会删 history**：`DeleteURLTestHistory` 后 item 回到 time=0/delay=0，与从未测过完全相同。所以「unreachable」必须由**发起方记住这次请求过哪个 tag**来判定（§8）。

### 2.3 扩展内命令服务器与 App Group socket

- 扩展启动时 `LibboxSetupOptions.basePath = App Group 根`，`commandServerListenPort` 默认 0，`commandServerSecret` 默认空（`Libbox.objc.h:1496-1520`）。
- 端口为 0 时服务器监听 `filepath.Join(sBasePath, "command.sock")`（`command_server.go:130-160`）；客户端 `dialTarget()` 同样连 `sBasePath/command.sock`（`command_client.go:140-160`）。
- 现有扩展已调用 `LibboxNewCommandServer(nil, platformInterface, &error)` 并 `start()`（`PacketTunnelProvider.swift:90-98`），socket 已存在，只是当前没有客户端用它。
- 客户端要订阅 outbounds：`LibboxCommandClientOptions.addCommand(LibboxCommandOutbounds)`（`Libbox.objc.h:663-670`、`1983`），然后 `connect()`；handler 的 `writeOutbounds` 收结果。
- **standalone 客户端没有 handler**，只适合 fire-and-forget（`selectOutbound` 等）；它拿不到 `writeOutbounds`，也就拿不到 URLTest 结果。**要结果必须用带 handler 的 `LibboxNewCommandClient`**，并 `AddCommand(LibboxCommandOutbounds)`。

### 2.4 Network Extension 消息通道

- 扩展：`NEPacketTunnelProvider` 继承 `NETunnelProvider`，可重写 `-handleAppMessage:completionHandler:`（`NETunnelProvider.h:71-76`）；completion 非 nil 时必须调用。
- 主 App：`NETunnelProviderSession.sendProviderMessage:returnError:responseHandler:`（`NETunnelProviderSession.h:42-51`）；session 从 `manager.connection as? NETunnelProviderSession` 取；错误包含 `NEVPNErrorConfigurationInvalid/Disabled`。
- 现有插件 `VeylTunnelPlugin` 已持有 `NETunnelProviderManager`（`VeylTunnelPlugin.swift:52-57、237-255`），加一个 `sendProviderMessage` 即可，不需要主 App 链接 Libbox。

### 2.5 `selectOutbound`（热切换）是否可用

**可用。** 证据：

- 头文件：`LibboxCommandClient` 暴露 `- (BOOL)selectOutbound:(NSString*)groupTag outboundTag:(NSString*)outboundTag error:(NSError**)error;`（`Libbox.objc.h:637`）。
- 客户端：`SelectOutbound` → gRPC `SelectOutboundRequest{GroupTag, OutboundTag}`（`command_client.go:586-597`；`daemon/started_service_grpc.pb.go:273-281`）。
- 服务器 `StartedService.SelectOutbound`（`daemon/started_service.go:757-776`）：
  - `boxService == nil` → `os.ErrInvalid`；
  - group 不存在 → `codes.NotFound`；
  - group 不是 `*group.Selector` → `codes.InvalidArgument`；
  - tag 不是 selector 成员 → `codes.NotFound`；
  - 成功后在内存里换 selected。
- `Selector.SelectOutbound`（`protocol/group/selector.go:138-160`）：
  - 原子 `Swap`；如果用到 CacheFile 会持久化（我们的 profile 丢弃了 `experimental`，没有 cache_file，所以**不落盘**，由 App 自己持久化 `selected_node`）；
  - `interruptGroup.Interrupt(s.interruptExternalConnections)`；`interruptExternalConnections` 来自 selector 的 `interrupt_exist_connections`（`selector.go:54-73`）。我们的服务端 profile 没有设置该字段，默认 **false**。
- `common/interrupt/group.go:50-65`：`Interrupt(false)` 只关闭 `!isExternal` 的连接（内部连接/URLTest），**用户的外部连接不会被关闭**。
- 结论：
  - 热切换**不重启隧道**，NE 状态保持 connected；
  - **已有用户连接继续走旧节点**直到结束，新连接走新节点——不是逐包原子切换，也不是「所有流立刻改道」；
  - 如果服务端将来在 selector 里打开 `interrupt_exist_connections`，切换会断开已有连接；我们的装配必须保持 false（`assemble.rs` 不改这个字段）。
- 热切换的目标 group：主选择器（`route.final` 指向的 selector；当前 profile 是 `proxy`）。App 用与 `assemble::select_node` 相同的规则取 selector tag，连同 node tag 一起发给扩展。

---

## 3. 可行路径对比

### A. 扩展内 URLTest + 自动测速 + 热切换（推荐）

```
App(React/Rust) ──tunnelStart──▶ 扩展
  payload: config, profileId, statusChannel, speedChannel, selectorTag?

扩展 ready 后（非 DEBUG）
  → TunnelSpeedTester 自动测全部节点（≤4 并发）
  → urlTest(tag) × N，writeOutbounds 收结果
  → speedChannel 推结果 + 写 App Group speed 快照

App
  → Rust 缓存结果 + speed-changed 事件
  → UI 显示进度/延迟/"最快：X，是否切换"
  → 用户点切换 → sendProviderMessage(selectOutbound)
      → 扩展 client.selectOutbound(selectorTag, tag)
      → 不重启隧道；App 持久化 selected_node
  → 失败回退 stop→start（现有 switch 路径）
```

- 优点：主 App 不链接 Libbox；扩展本来就持有 service 与命令服务器；自动测速与热切换都在扩展内完成；NE 消息是标准通道；URLTest 天然要求 service STARTED。
- 代价：扩展里多一个本地 command client（gRPC loopback）+ outbounds 订阅 + speedChannel；`handleAppMessage` 的线程/生命周期要管；appex 内存略增。
- 证据：`NETunnelProvider.handleAppMessage` / `sendProviderMessage`；`LibboxCommandClient.urlTest` / `selectOutbound`；`SubscribeOutbounds`；`command.sock`；服务器 `URLTest` 的 STARTED 检查；`Selector.SelectOutbound` 的 interrupt 语义。

### B. 主 App 直接连 App Group socket 的 `LibboxCommandClient`

```
App → LibboxSetup(basePath=AppGroup) → LibboxNewCommandClient(handler, AddCommand(Outbounds))
    → connect(AppGroup/command.sock) → urlTest(tag) / selectOutbound(...) → writeOutbounds
```

- 优点：App 进程直接拿结果/直接切换；同一个 client 以后还能做 `serviceReload`、groups/status。
- 代价：**主 App 要链接 Libbox**（静态 `ar`；App 二进制和 Go runtime 都长大，README 里「主 App 不链接 Libbox」要改）；App 进程要 `LibboxSetup`；App/扩展共享 command secret；App 还要处理订阅/重连/线程。
- 结论：作为后续选项；第一版不为测速与热切换把 Libbox 搬进 App。

### C. 其他方式（列出，不采用）

| 方式 | 做法 | 代价/风险 |
|---|---|---|
| 连接后测首字节 | 对当前节点发一个 HTTP 请求，量首字节 | 只能测当前节点；测其它节点要先 `selectOutbound`，会改变用户出口 |
| 先切 selector 再测 | `selectOutbound` 到目标节点 → 发请求 → 切回 | 用户流量会短暂走目标节点；失败时可能停在错误节点；不可接受 |
| `NetworkQualityTest` | 客户端 `startNetworkQualityTest` 真跑吞吐 | 不是延迟探测；流量/耗时大；不满足「URLTest/delay」口径 |
| `STUNTest` | 客户端 `startSTUNTest` | 测 NAT 类型/STUN，不是节点延迟 |
| 裸 TCP/ICMP | 自己连节点端口/ICMP | 项目硬禁；且不能证明代理可用 |
| 未连接时临时内核 | 扩展外起临时 service/TUN 探测 | 内存/时序/系统限制代价高，第一版不做 |

### D. 热切换 vs 重启切换

- **热切换（首选）**：`selectOutbound` 成功后，NE 不重启；已有用户连接不断（默认 `interrupt_exist_connections=false`），新连接走新节点。App 立即持久化 `selected_node`，下次连接/重启按它装配。
- **回退重启**：如果 `selectOutbound` 失败（没有 selector、tag 不在成员里、service 未 STARTED、命令通道不可用），回退到现有 `Tunnel::switch_node`（stop → 等 → start），期间 UI 显示「切换中（重连）」，会有短暂断流。
- **切换目标**：主选择器。Smart/Global 注入的 `veyl-ios-local` 只影响分流规则，节点切换仍然改 `proxy` 的 selected；`route.final = proxy` 不变。

---

## 4. 推荐架构（路径 A）

```
┌──────────── 主 App（Tauri + React）────────────┐
│ NodeSheet / useProfiles                        │
│   speedTest / switchOutbound / speedStatus      │
│ Rust Service: 校验 + 缓存 + 批量 + 事件          │
│ Tauri plugin veyl-tunnel (Swift):               │
│   tunnelStart 里创建 statusChannel + speedChannel│
│   sendProviderMessage(urlTest / selectOutbound) │
└──────────────────────┬─────────────────────────┘
                       │ 命令/消息
┌──────────────────────▼─────────────────────────┐
│ 扩展 PacketTunnelProvider                       │
│  startTunnel → ready 后自动测速（非 DEBUG）      │
│  TunnelSpeedTester                              │
│   LibboxCommandClient(handler, Outbounds)       │
│     connect(AppGroup/command.sock)              │
│     urlTest(tag) × ≤4 / selectOutbound(tag)     │
│   writeOutbounds → urlTestTime/urlTestDelay     │
│   speedChannel 推结果 + AppGroup speed 快照      │
│  handleAppMessage: 手动测速 / 热切换 / 拉快照    │
└──────────────────────┬─────────────────────────┘
                       │ 命令服务器 socket（已有）
                 sing-box service（运行中）
```

- 扩展 `startOrReloadService` 成功后创建/连接 `TunnelSpeedTester` 的 client；`stopTunnel` 时 `disconnect`/释放。
- **自动测速在 `setReady` 之后异步触发**，不阻塞 `startTunnel` 的 completion；连接立即可用。
- App 的 Rust 只负责「哪些 tag、何时、缓存、事件、热切换/回退」，不接触 Libbox。

---

## 5. 数据模型

```ts
type SpeedState = "ok" | "unreachable" | "untested";
type SpeedErrorCode = "TIMEOUT" | "UNREACHABLE" | "URLTEST_FAILED" | "NOT_READY";

type NodeSpeed = {
  tag: string;
  state: SpeedState;
  delay_ms?: number;        // 只有 ok 有；1..65535
  error?: SpeedErrorCode;   // unreachable/untested 的可选原因
  tested_at?: number;       // 毫秒时间戳；只有 ok/unreachable 有
};

type SpeedBatch = {
  profile_id: string;
  phase: "auto" | "manual" | "done";
  results: NodeSpeed[];
  in_flight?: string[];     // 仅进度推送
  updated_at: number;
};
```

- `untested` 默认无 `delay_ms`、无 `tested_at`。
- `unreachable` 必有 `error`（`TIMEOUT` 或 `UNREACHABLE`）。
- `URLTEST_FAILED` / `NOT_READY` 时节点仍是 `untested`（测试没能产生网络判决），但带 `error` 供 UI 文案；不是 `unreachable`。
- 结果**不落 `profiles.json`**；持久化见 §9。

消息形状（建议）：

```json
// App → Extension（手动测速；auto 由扩展自己发起）
{ "cmd": "urlTest", "tags": ["node-a", "node-b"] }

// App → Extension（热切换）
{ "cmd": "selectOutbound", "groupTag": "proxy", "outboundTag": "node-b" }

// App → Extension（拉取 App Group 快照）
{ "cmd": "getSpeed" }

// Extension → speedChannel
{ "profileId": "p1", "phase": "done", "updatedAt": 1796256000456,
  "results": [
    { "tag": "node-a", "state": "ok", "delay_ms": 123, "tested_at": 1796256000123 },
    { "tag": "node-b", "state": "unreachable", "error": "UNREACHABLE", "tested_at": 1796256000456 },
    { "tag": "node-c", "state": "untested", "error": "URLTEST_FAILED" }
  ] }
```

- 一次手动消息最多 4 个 tag（扩展侧再兜底限流）；自动测速由扩展按 4 并发跑全部节点。

---

## 6. 何时可测 / 自动测速

| 连接状态 | 可测 | 行为 |
|---|---|---|
| `idle` / `failed` | 否 | 没有运行中的 service；UI 禁用，文案「连接后自动测速」；展示上次缓存（§9） |
| `connecting` | 否 | service 未 STARTED；UI 禁用 |
| `connected`（ready 后） | **是** | **扩展自动测一次全部节点**；用户也可手动「全部测速」/单节点重测；可测当前与非当前节点，测速不切 selector |
| `disconnecting` | 否 | 正在停 service；UI 禁用 |
| 切换节点/分流中（重启路径） | 否 | 经历 `disconnecting → connecting`；UI 禁用，切换完成后再允许 |
| 热切换中 | 是（不重启） | `selectOutbound` 很快；UI 可短暂显示「切换中」 |

- **自动测速触发**：`startTunnelBlocking` 在 `writer.setReady` 之后、非 DEBUG 构建里调用 `TunnelSpeedTester.autoTestAll()`。它异步跑，不阻塞 `startTunnel` 的 completion。
- **自动测速范围**：当前**运行配置**的全部节点（outbounds 里排除 `direct/block/dns/selector/urltest` 的类型）。不要用 selector tag 一次测全部（那会绕过 4 并发控制）。
- **自动测速失败**：节点保持 `unreachable`/`untested`；连接不受影响；UI 显示「部分节点测速失败」与重试。
- **首次连接默认节点**：`selected_node`（如果仍在节点集合里），否则 selector 的默认（服务端第一个节点）。自动测速完成后如果最快的不是当前节点，UI 提示「最快：X（N ms），是否切换」，**不自动切**。
- **未连接时**：显示上次缓存结果 + 「连接后自动测速」；按钮禁用。

---

## 7. 批量、并发与超时

- **并发上限 4**：扩展的 `TunnelSpeedTester` 用 4 个 in-flight；自动与手动都走它。原因：appex 内存、4 条 HEAD 的连接开销、避免一次把几十个节点全打出去。
- **单节点超时**：
  - libbox 内部 HTTP 超时 **15s**（`C.TCPTimeout`），连接超时 5s（`C.TCPConnectTimeout`）。
  - 任务给的「建议 5s」是产品 UX 预算；如果 5s 就判 `TIMEOUT`，黑洞节点会被误判（libbox 可能 15s 才返回失败）。
  - **建议**：单节点最终判定等待 **16s**（15s + 1s），UI 在 5s 后显示「较慢，仍在测速」；5s 只作为提示，不作为最终判决。若产品坚持硬 5s，需接受「黑洞/慢节点可能被误报 TIMEOUT」并在文案上说明。
- **自动测速总时长**：`ceil(N/4) × 16s` 最坏；实际可达节点很快。自动测速不设总 deadline（它在后台跑），但每批 4 个各自 16s。
- **手动批次**：App 每批最多 4 个 tag；App 外层等待 20s（含 IPC/扩展调度），超时按 `TIMEOUT/NOT_READY` 处理。
- **测试 URL**：libbox 固定 `https://www.gstatic.com/generate_204`（`URLTestRequest` 只有 `OutboundTag`，没有 URL/超时字段）。这意味着：
  - 不能按用户/地区换探测 URL；
  - 如果 gstatic 在用户网络不可达，节点会被判 `unreachable`，即使它对其它站点可用。第一版接受，写进限制；将来要可配 URL 需要 libbox 侧改动或改用其它真实请求方式。
- **不得在测速路径调 `selectOutbound`**：测速只发 HEAD；只有用户显式的「切换」动作才调。

---

## 8. 结果判定（关键算法）

扩展的 `TunnelSpeedTester` 对每个请求的 tag 记录：`requestedAt`（墙钟）、`inFlight`、`lastItem`。`writeOutbounds` 每次推送更新各 tag 的 `urlTestTime/urlTestDelay`。

判定规则：

1. **ok**：该 tag 在本次请求后出现了 `urlTestDelay > 0` 的更新（`urlTestTime >= requestedAt` 的秒级时间，或「请求后的第一次变化」）。`delay_ms = urlTestDelay`。
   - 若出现 `urlTestTime > 0 && urlTestDelay == 0`（亚毫秒成功，极少见），按 ok 处理，UI 显示 `<1 ms`，不显示 `0 ms`。
2. **unreachable**：
   - 请求后收到该 tag 的更新，但 history 已不存在（`urlTestTime == 0 && urlTestDelay == 0`）→ `UNREACHABLE`；libbox 失败会删 history，这是正常失败路径。
   - 到 16s deadline 仍没有正延迟 → `TIMEOUT`。
3. **untested**：
   - 从未请求过；
   - 或 `urlTest` RPC 本身失败（`NotFound` → `URLTEST_FAILED`；service 未 STARTED / client 未连 → `NOT_READY`）。这两种没有产生网络判决，节点保持 `untested`，带 `error` 供 UI 显示「测速失败/连接后自动测速」。
4. **不能只靠 outbounds item 的 0 区分**：失败删 history 与从未测过都是 0；必须靠「本次请求过的 tag」集合。
5. **同一秒风险**：`urlTestTime` 是 `history.Time.Unix()` 秒级；同一秒内前一次测试的 history 可能被误认为本次结果。做法：每个 tag 同时只允许一个 in-flight；请求后忽略「未变化」的推送，等第一次变化；并在请求前把该 tag 的期望时间记到秒级，必要时用一次 `getSpeed`/重测兜底。真机上验证。

---

## 9. 缓存与失效（包含未连接时的「上次结果」）

- **内存缓存**：Rust `Service` 的 `HashMap<profile_id, HashMap<tag, NodeSpeed>>`；UI 通过 `speed-changed` 事件/命令读取。
- **持久化（跨 App 重启，满足「连接前显示上次缓存」）**：
  - 扩展在自动/手动测速结束后写一份 App Group 快照：`AppGroup/veyl/speeds/<profileId>.json`（`profileId`、`updatedAt`、`results[]`；不含任何凭据）。
  - App 的插件通过 `getSpeed` 读快照；Rust 把它写进自己的缓存，并可在沙盒 `profiles/<id>/speeds.json` 留一份（非敏感）。
  - App 启动/进入未连接状态时读 `speeds.json` → 节点行显示「上次测得 · X 分钟前」；没有缓存则 `untested`。
- **失效（清空）**：
  - `profile_refresh` 成功（配置/节点可能变化）；
  - `profile_remove` / 重新导入同名新配置；
  - 节点集合变化（刷新后 tag 集合与缓存不一致）；
  - 热切换不失效（节点没变）；重启隧道也不失效（节点没变，但 UI 在未连接时标注「上次结果」）。
- **节点列表来源（必须钉住）**：测速与 UI 的 tag 必须来自**当前运行配置**的 outbounds，而不是「刷新后但尚未重连」的新 raw。否则会出现「新节点不在运行中的 service 里 → `URLTEST_FAILED`」。建议 Rust 在 `connect` 时缓存本次装配的节点集合（含主 selector tag），自动测速由扩展从 outbounds 反推同一集合；刷新后清缓存，重连后按新配置重建。
- **显示**：`tested_at` 供 UI 显示「测得 X 分钟前」；断开后仍显示上次结果，但标注「连接后自动刷新」。

---

## 10. UI / 文案与流程

### 10.1 断线时（idle / failed）

- 节点行显示**上次缓存结果**（如有），标注「上次测得 · X 分钟前」；没有缓存显示「未测速」。
- 测速按钮禁用；文案「**连接后自动测速**」（替换原来的「连接后可测」）。
- 不显示 `0 ms`/「良好」。

### 10.2 连接后

1. `ready` 后扩展自动测速；节点行显示「测速中…」+ spinner；顶部进度「测速中 3/8」。
2. 结果逐批更新：`ok` 显示「123 ms」；`unreachable` 显示「不可用」/「超时」；失败可「重试」。
3. 测速完成且最快节点不是当前节点：顶部提示「**最快：X（123 ms），是否切换**」（按钮「切换」/「忽略」）；**不自动切**。
4. 用户点「切换」/任意非当前节点的「切换」：
   - 热切换（`selectOutbound`）→ 无重启，当前标记移动；已有连接不断，新连接走新节点；
   - 热切换失败 → 回退 stop→start，显示「切换中（重连）」；
   - 成功后持久化 `selected_node`。
5. 手动「全部测速」/单行「重测」：每批 4 个；只更新本次批次的节点。

### 10.3 节点行状态

| 状态 | 显示 | 交互 |
|---|---|---|
| `untested`（无 error） | 「未测速」（灰，无数字） | 行尾「测速」 |
| `untested` + `NOT_READY` | 「连接后自动测速」（灰） | 禁用 |
| `untested` + `URLTEST_FAILED` | 「测速失败」 | 「重试」 |
| 进行中（UI 瞬态） | 「测速中…」+ spinner | 禁用该行 |
| `ok` | 「123 ms」；`<1 ms` 显示 `<1 ms` | 「重测」/「切换」（非当前） |
| `unreachable` + `UNREACHABLE` | 「不可用」 | 「重试」/「切换」 |
| `unreachable` + `TIMEOUT` | 「超时」 | 「重试」/「切换」 |
| 当前节点 | 行内「当前」标记 + 上述状态 | 同样可重测 |

- 顶部「全部测速」；进行中显示进度；失败不自动清空其它节点。
- 颜色不是唯一信息：状态文字 + 图标（accessibility label 带上延迟/状态）。
- 文案（`zh.ts`）：`speed_test`=测速、`speed_testing`=测速中…、`speed_untested`=未测速、`speed_auto_after_connect`=连接后自动测速、`speed_unreachable`=不可用、`speed_timeout`=超时、`speed_failed`=测速失败、`speed_retry`=重试、`speed_test_all`=全部测速、`speed_current`=当前、`speed_fastest`=最快、`speed_switch`=切换、`speed_switch_hint`=最快：{name}（{ms} ms），是否切换？、`speed_last_tested`=上次测得 {time} 前。

---

## 11. 错误码与映射

| code | 触发 | 节点状态 | UI |
|---|---|---|---|
| `TIMEOUT` | 16s 内没有正延迟 | `unreachable` | 超时 + 重试 |
| `UNREACHABLE` | 测试完成但 history 被删（libbox 失败） | `unreachable` | 不可用 + 重试 |
| `URLTEST_FAILED` | `urlTest` RPC 错误（outbound not found / gRPC） | `untested` | 测速失败 + 重试 |
| `NOT_READY` | 扩展/session/service 不可用（未连接、启动中、client 未连） | `untested` | 连接后自动测速（禁用） |
| — | 从未测过 | `untested` | 未测速 |

- `ok` 不带 error；`unreachable` 必须带 error；`untested` 可带 error 或为空。
- **热切换错误**：`selectOutbound` 失败（`NotFound`/`InvalidArgument`/`NOT_READY`）不写进节点测速状态；UI 提示「切换失败，已回退重连」；回退的 stop→start 再失败才报 `SWITCH_FAILED`。
- 服务端/扩展的原始错误字符串只进日志，不进 UI；UI 只认这些码。

---

## 12. iOS 后台限制与扩展内存

- **自动测速**：在扩展 `ready` 后、扩展进程内跑；即使 App 在后台，扩展仍可完成，结果写 App Group 快照 + speedChannel；App 回前台读快照/事件。
- **手动测速**：只由 App 前台发起；后台不主动开始新测试。
- **进行中切后台**：App 可能被挂起；扩展继续；`sendProviderMessage`/speedChannel 的 response 回到前台后处理；不要因为切后台就伪造失败。
- **扩展内存**：测速增加的是本地 command client + outbounds 订阅 + 最多 4 条 HTTP HEAD + 结果快照；仍受 appex jetsam 限制，4 并发是上限；I0/I1 真机测内存峰值（设计 §8.2 的扩展内存约束不变）。
- **libbox 的 OOM killer** 已开；测速不要制造持续大量连接。

---

## 13. 安全

- **App Group socket / 快照**：`command.sock` 与 `veyl/speeds/<id>.json` 在 App Group 容器内，只有 App/扩展可访问；命令服务器能做 `serviceReload/stop/selectOutbound`，建议在 `LibboxSetupOptions.commandServerSecret` 设置一个随机 secret（App 与扩展从 App Group 读同一个值），路径 A 只需扩展自己设置。
- **不做私有 API**：路径 A 只用 `NETunnelProviderSession` / `handleAppMessage` / libbox 公开接口；不碰 `packetFlow` 私有 KVC。
- **日志**：测速只记 tag、状态、延迟、错误码；不记节点地址/密码；节点 tag 本身在 UI 可见，但日志里不追加地址。
- **URLTest URL**：固定 gstatic；响应体被丢弃（`resp.Body.Close()`），不解析用户数据。
- **热切换**：`selectOutbound` 只改运行中 selector 的 selected；不写配置文件、不落 libbox cache（我们的 profile 没有 `cache_file`）；`selected_node` 由 App 持久化。
- **不自动切**：自动测速只给提示，切换必须由用户点击；避免「测速把用户出口改掉」。

---

## 14. 验收

**前置**：真机、已连接、当前配置至少 2 个节点，其中 1 个可用、1 个不可用（服务器不可达/端口错），App 前台，非 DEBUG 构建。

> **多节点热切换已验证**（2026-12-03，iOS 1.0.2，iPhone 11 Pro Max）：第 4、5 行真机通过，证据与未单独取证项见 §15 #16。

| # | 操作 | 期望 |
|---|---|---|
| 1 | 首次连接 | 默认节点 = `selected_node` 或 selector 默认；连接立即可用；随后自动测速开始 |
| 2 | 自动测速 | 进度可见；≤4 并发；可用节点 `ok` + 合理延迟；不可用节点 `unreachable`；不阻断上网 |
| 3 | 最快提示 | 最快不是当前节点时出现「最快：X，是否切换」；**不自动切** |
| 4 | 点「切换」 | 热切换成功：NE 不重启、状态保持 connected；当前标记移动；已有下载/连接不断，新连接走新节点；`selected_node` 持久化 |
| 5 | 热切换失败（人为构造 selector 缺失/命令失败） | 回退 stop→start，UI 显示「切换中（重连）」；仍失败报 `SWITCH_FAILED` |
| 6 | 断开 | 测速按钮禁用，文案「连接后自动测速」；显示上次缓存（「上次测得 X 前」），没有就 `untested` |
| 7 | 刷新配置 | 该配置的测速缓存清空，节点回到 `untested` |
| 8 | 测非当前节点 | 成功；测速本身不改当前出口（测速前后 UI 当前节点一致） |
| 9 | 黑洞节点（可选） | 16s 内 `TIMEOUT`，不是立即 `0` |
| 10 | App 重启后未连接 | 能读到上次缓存；不显示 `0 ms`/「良好」 |
| 11 | 扩展内存 | 4 并发 + 自动测速下无 jetsam/被杀；记录峰值 |

**硬检查**（评审时逐条看代码）：
- 测速只调用 libbox `urlTest`；搜索不到自写的 TCP/UDP/ICMP 探测。
- `untested` 永远不会被渲染成 `0 ms`/「良好」。
- 测速路径不调用 `selectOutbound`；只有用户显式「切换」才调用。
- 失败路径有 `unreachable` + 错误码；`URLTEST_FAILED`/`NOT_READY` 不被伪装成 `ok`。
- 自动测速不阻塞 `startTunnel` 的 completion；失败不影响连接。
- 热切换失败能回退重启；`selected_node` 在成功后持久化。
- App Group socket/secret 没有明文泄漏到日志/仓库。

---

## 15. 待核实

1. 扩展内 `LibboxCommandClient` 连自己的 `command.sock` 的线程/队列模型（appex 里 `handleAppMessage` 的调用线程 + Go callback）。
2. App Group 容器路径 + `command.sock` 是否在 Unix socket 路径长度限制内（`/private/var/.../AppGroup/<uuid>/command.sock`）。
3. 自动测速在 `ready` 后立即启动时，outbounds 订阅是否已收到完整列表（客户端 `connect` 的初始推送时序）。
4. `urlTestTime` 秒级与同秒重测的误判；是否需要「请求后第一次变化」的严格版本。
5. 15s libbox 超时与 5s UX 的最终取舍（见 §7）。
6. `sendProviderMessage` 在 App 挂起/回前台时的 response 交付；自动测速的 speedChannel 在 App 挂起时是否会丢（因此需要 App Group 快照）。
7. 4 并发 + 自动测速下 appex 内存峰值与是否被 jetsam。
8. 不可用节点的真实失败形态（connection refused vs 黑洞）与 `UNREACHABLE`/`TIMEOUT` 分布。
9. gstatic 204 在目标地区的可达性；不可达时的误报范围。
10. 当前运行配置的节点集合/主 selector tag 来源（§9），以及刷新未重连时的 UI 行为。
11. `LibboxCommandClient.selectOutbound` 在 1.14.4 iOS 切片的实际表现（成功/失败码、对已有连接的影响）；`interrupt_exist_connections` 保持 false 的装配验证。
12. 热切换后 `selected_node` 持久化与下次 `runtime_config` 的一致性（App 重启/重连）。
13. App 进程不链接 Libbox 的约束是否保持（路径 A）；若将来走路径 B，App 体积/内存预算。
14. 扩展 `handleAppMessage` 在隧道启动中/停止中的时序（`NOT_READY`）。
15. 命令服务器 secret 的存储位置与轮换；`veyl/speeds/<id>.json` 的清理与重装行为。
16. **多节点热切换真机验收（已验证，2026-12-03，iOS 1.0.2，iPhone 11 Pro Max）**：条件——同一配置 ≥2 个可用节点、隧道 `connected`、非 DEBUG 构建。结果——旧金山-cheap ↔ 新加坡双向切换，日志 `selectOutbound proxy -> 旧金山-cheap ok` / `-> 新加坡 ok`，插件返回 ok；区间内无新的 `tunnel ready`，隧道未重启、未断流；强杀 App 重开后 hero 仍显示新加坡、计时器继续（01:52），`tunnel-status.json` 的 `node` 持久化与 reconcile 生效；「更快」提示正确（旧金山 460 ms < 新加坡 539 ms），「切换节点」入口可见。**未单独取证**——连接中刷新订阅后节点集仍为冻结旧集合；「忽略」按钮本次未单独操作。

---

## 16. 实现批次拆分建议

按项目约定「一次一个批次、2–4 文件、每批交付 → 评审 → 再下一批」。

| 批次 | 内容 | 文件（约） |
|---|---|---|
| **S0 设计/契约** | 本文 + `client/iOS/docs/tunnel-contract.md` 增加自动测速、speedChannel、`selectOutbound`、错误码与 `NOT_READY` 语义 | 2 |
| **S1 扩展测速器 + 自动测速 + 热切换** | 新增 `TunnelSpeedTester.swift`（本地 `LibboxCommandClient`、outbounds 订阅、自动测速、判定、`selectOutbound`）；`PacketTunnelProvider.swift` 加 `handleAppMessage`/speedChannel/ready 后自动测速/client 生命周期；`SharedConstants.swift` 加超时/错误码 | 3 |
| **S2 插件/Rust 桥** | `plugins/veyl-tunnel/ios/Sources/VeylTunnelPlugin.swift` 加 `speedTest`/`selectOutbound`/`getSpeed` 与 speedChannel；`src/models.rs` 加 `NodeSpeed`/`SpeedBatch`；`src/mobile.rs` 加 speed 通道与 `select_outbound` 桥 | 3 |
| **S3 Rust 核心** | `src/service.rs` 测速结果缓存/事件/自动结果合并/热切换与回退；`src/commands.rs` 加 `speed_test`/`speed_status`/`switch` 热路径；`src/lib.rs` 注册 | 3 |
| **S4 UI** | `NodeSheet.tsx` 自动测速进度、延迟/状态、最快提示与切换、上次缓存；`profileApi.ts`/`useProfiles.ts` 接入；`zh.ts` 文案 | 3–4 |
| **S5 验收** | Rust 单测（判定/缓存/热切换回退）+ 真机验收清单 | 2–3 |

- 依赖顺序：S0 → S1 → S2 → S3 → S4 → S5；S2/S3 可并行但 S3 依赖 S2 的 DTO/通道形状，建议串行。
- S1 先做「硬编码 tag 的扩展内 URLTest + selectOutbound + Console 日志」的 spike，确认 socket/结果/15s/热切换；再进入 S2。
- 每批不 commit、不跑完整 App；S1 的扩展 target 可用 `xcodebuild -target veylTunnel` 单独编译验证。

---

## 17. 与现有文档的关系

- `ios-technical.md` §5「原样使用服务端 profile」不变：测速只是对运行中的 outbound 发 HEAD，不改配置；热切换只改运行中 selector 的 selected。
- `ios-technical.md` §6 的状态机不变：测速是独立能力；热切换不引入新的连接状态（NE 保持 connected），回退重启才走 `disconnecting/connecting`。
- `tunnel-contract.md` 需要新增：`speedTest`/`selectOutbound`/`getSpeed` 命令与消息、`NodeSpeed`/`SpeedBatch` 形状、四个测速错误码、`NOT_READY`、自动测速时机、speedChannel、App Group 快照、热切换回退。
- PC 的 `GET /proxies/{tag}/delay`（Clash API）是同一语义；移动端用 libbox 的 `urlTest`，不能因为没有 Clash API 就退回裸 TCP。
- 与「测速后不自动连接、由用户选节点」的既有产品决定一致：自动测速只提示最快，不自动切。
