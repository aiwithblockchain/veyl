# iOS 节点测速设计

- 日期：2026-12-03
- 状态：设计稿，待评审
- 范围：iOS 客户端「节点好不好用」的延迟测速。只写设计，不改代码。
- 上游：[`client-apps.md`](client-apps.md)、[`client-apps-technical.md`](client-apps-technical.md) §6、[`ios-technical.md`](ios-technical.md) §4/§5/§6/§8、[`ios-speed-test.md`](ios-speed-test.md) 本文
- 事实边界：libbox 1.14.4 的头文件、`experimental/libbox` 源码、`daemon` gRPC 实现、`common/urltest`，以及本仓库扩展/插件的现有代码。文中标注了行号；未在真机验证的部分集中在 §15。

---

## 0. 结论摘要

- **推荐路径 A：测速在扩展内执行**。主 App 通过 `NETunnelProviderSession.sendProviderMessage` 把「测哪些节点」发给扩展；扩展的 `PacketTunnelProvider.handleAppMessage` 用一个**进程内 `LibboxCommandClient`** 连自己的命令服务器 socket，调 `urlTest(tag)`，从 `SubscribeOutbounds` 取 `urlTestTime` / `urlTestDelay`，再通过 completion 返回结果。**主 App 不链接 Libbox**。
- **只做真实 URLTest**：libbox 的 `StartedService.URLTest` 就是对指定 outbound 发一次真实 HTTP HEAD（默认 `https://www.gstatic.com/generate_204`）。禁止裸 TCP / ICMP；不做「先切 selector 再测」。
- **三态**：`ok`（带延迟 ms）/ `unreachable` / `untested`。未测过永远显示「未测速」，不显示 `0 ms`，也不显示「良好」。
- **可测时机**：只在 `connected`。`idle / connecting / disconnecting / failed` 一律 `NOT_READY`，UI 禁用并说明「连接后可测」。
- **并发与超时**：批量并发 ≤4；libbox 内部 HTTP 超时是 **15s**（`C.TCPTimeout`），不是 5s。设计取「单节点最终判定 16s + 5s 慢速提示」，见 §7。
- **结果来源的坑**：libbox 测试失败会 `DeleteURLTestHistory`，outbound 的 `urlTestTime/urlTestDelay` 回到 0，和「从没测过」无法区分。扩展必须按「本次请求过的 tag」推断 `unreachable`，见 §8。

---

## 1. 硬口径（不可违反）

1. **真实 URLTest/delay**：只调用 libbox 的 `urlTest`，由 sing-box 通过节点发 HTTP HEAD。禁止用 `connect()`/裸 TCP/ICMP 测端口或连通性。
2. **三态**：`ok` / `unreachable` / `untested`。`untested` 是默认值；「进行中」是 UI 瞬态，不落缓存。
3. **不显示假数据**：未测过不能显示为 `0`，也不能显示「良好」；测速失败与未测过要分开。
4. **测速不改变当前出口**：不调用 `selectOutbound`，不切 `selector` 的 `default`；当前节点与非当前节点都能测，用户流量继续走原选择。
5. **只在连接态可用**：没有运行中的 sing-box service 就没有 URLTest 的宿主；未连接不做「临时内核」探测（代价见 §3C）。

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
- `LibboxNewCommandClient(handler, options)` / `LibboxNewStandaloneCommandClient()`（`Libbox.objc.h:2091-2115`）。注意：
  - **standalone 客户端没有 handler**，只适合 fire-and-forget（`selectOutbound` 等）；它拿不到 `writeOutbounds`，也就拿不到 URLTest 结果（`command_client.go` 的 `getClientForCall` 对 standalone 不调 handler）。
  - **要结果必须用带 handler 的 `LibboxNewCommandClient`**，并 `AddCommand(LibboxCommandOutbounds)`。

### 2.4 Network Extension 消息通道

- 扩展：`NEPacketTunnelProvider` 继承 `NETunnelProvider`，可重写 `-handleAppMessage:completionHandler:`（`NETunnelProvider.h:71-76`）；completion 非 nil 时必须调用。
- 主 App：`NETunnelProviderSession.sendProviderMessage:returnError:responseHandler:`（`NETunnelProviderSession.h:42-51`）；session 从 `manager.connection as? NETunnelProviderSession` 取；错误包含 `NEVPNErrorConfigurationInvalid/Disabled`。
- 现有插件 `VeylTunnelPlugin` 已持有 `NETunnelProviderManager`（`VeylTunnelPlugin.swift:52-57、237-255`），加一个 `sendProviderMessage` 即可，不需要主 App 链接 Libbox。

---

## 3. 可行路径对比

### A. 扩展内 URLTest + 主 App `sendProviderMessage`（推荐）

```
App(React/Rust) → plugin speedTest → sendProviderMessage
  → Extension PacketTunnelProvider.handleAppMessage
      → 本地 LibboxCommandClient(handler, AddCommand(Outbounds))
      → urlTest(tag) × 并发 4
      → writeOutbounds 读 urlTestTime/urlTestDelay
  → completion 返回 JSON
→ App 缓存 + 事件/命令结果 → UI
```

- 优点：主 App 不链接 Libbox（体积/Go runtime/内存都留给扩展）；扩展本来就持有 service 与命令服务器；NE 消息是标准 VPN 通道；URLTest 天然要求 service STARTED。
- 代价：扩展里多一个本地 command client（gRPC loopback）+ outbounds 订阅；`handleAppMessage` 的线程/生命周期要管；appex 内存略增。
- 证据：`NETunnelProvider.handleAppMessage` / `sendProviderMessage`；`LibboxCommandClient.urlTest`；`SubscribeOutbounds`；`command.sock`；服务器 `URLTest` 的 STARTED 检查。

### B. 主 App 直接连 App Group socket 的 `LibboxCommandClient`

```
App → LibboxSetup(basePath=AppGroup) → LibboxNewCommandClient(handler, AddCommand(Outbounds))
    → connect(AppGroup/command.sock) → urlTest(tag) → writeOutbounds
```

- 优点：App 进程直接拿结果，不需要扩展的 handleAppMessage；同一个 client 以后还能做 `selectOutbound`、`serviceReload`、groups/status 等。
- 代价（决定不选它做第一版）：
  - **主 App 要链接 Libbox**（静态 `ar`，当前只有扩展链接；App 二进制和 Go runtime 都会长大，README 里「主 App 不链接 Libbox」的现状要改）；
  - 主 App 进程要 `LibboxSetup`（basePath/secret/工作目录），引入一份本不属于 App 的全局初始化；
  - App 与扩展共享 `commandServerSecret`（否则 App 连不上）；
  - App 的 `LibboxCommandClient` 还要处理订阅/重连/线程。
- 结论：**作为后续选项**。如果将来 App 需要直接控制隧道（热切、groups 状态），再升级；第一版不值得为测速把 Libbox 搬进 App。

### C. 其他方式（列出，不采用）

| 方式 | 做法 | 代价/风险 |
|---|---|---|
| 连接后测首字节 | 对当前节点发一个 HTTP 请求，量首字节 | 只能测当前节点；测其它节点要先 `selectOutbound`，会改变用户出口 |
| 先切 selector 再测 | `selectOutbound` 到目标节点 → 发请求 → 切回 | 用户流量会短暂走目标节点，失败时可能停在错误节点；不可接受 |
| `NetworkQualityTest` | 客户端 `startNetworkQualityTest` 真跑吞吐 | 不是延迟探测；流量/耗时大；不满足「URLTest/delay」口径 |
| `STUNTest` | 客户端 `startSTUNTest` | 测 NAT 类型/STUN，不是节点延迟 |
| 裸 TCP/ICMP | 自己连节点端口/ICMP | 项目硬禁；且不能证明代理可用 |

---

## 4. 推荐架构（路径 A）

```
┌──────────── 主 App（Tauri + React）────────────┐
│ NodeSheet / useProfiles                        │
│   speedTest(profileId, tags[]) → profileApi     │
│ Rust Service: 校验 + 缓存 + 批量切分            │
│ Tauri plugin veyl-tunnel (Swift): speedTest     │
│   → NETunnelProviderSession.sendProviderMessage │
└──────────────────────┬─────────────────────────┘
                       │ JSON {cmd:"urlTest", tags:[...]}
┌──────────────────────▼─────────────────────────┐
│ 扩展 PacketTunnelProvider.handleAppMessage      │
│  TunnelSpeedTester (新)                         │
│   LibboxCommandClient(handler, Outbounds)       │
│     connect(AppGroup/command.sock)              │
│     urlTest(tag) × ≤4                          │
│   writeOutbounds → urlTestTime/urlTestDelay     │
│   completion(JSON results)                      │
└──────────────────────┬─────────────────────────┘
                       │ 命令服务器 socket（已有）
                 sing-box service（运行中）
```

- 扩展只在 `startOrReloadService` 成功后创建/连接 `TunnelSpeedTester` 的 client；`stopTunnel` 时 `disconnect`/释放。
- `handleAppMessage` 只做协议解析与转发；测试逻辑在 `TunnelSpeedTester`（独立文件，便于单测/评审）。
- App 的 Rust 只负责「哪些 tag、何时、缓存、错误映射」，不接触 Libbox。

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
```

- `untested` 默认无 `delay_ms`、无 `tested_at`。
- `unreachable` 必有 `error`（`TIMEOUT` 或 `UNREACHABLE`）。
- `URLTEST_FAILED` / `NOT_READY` 时节点仍是 `untested`（测试没能产生网络判决），但带 `error` 供 UI 文案；不是 `unreachable`。
- 结果**不落 `profiles.json`**：延迟是瞬态，只存在内存缓存与 UI。

命令/消息形状（建议）：

```json
// App → Extension
{ "cmd": "urlTest", "tags": ["node-a", "node-b", "node-c", "node-d"] }

// Extension → App
{ "results": [
  { "tag": "node-a", "state": "ok", "delay_ms": 123, "tested_at": 1796256000123 },
  { "tag": "node-b", "state": "unreachable", "error": "UNREACHABLE", "tested_at": 1796256000456 },
  { "tag": "node-c", "state": "untested", "error": "URLTEST_FAILED" }
]}
```

- 一次消息最多 4 个 tag（扩展侧再兜底限流）。
- App 的 Rust 批量切分：每 4 个发一次，UI 按批更新。

---

## 6. 何时可测

| 连接状态 | 可测 | 行为 |
|---|---|---|
| `idle` / `failed` | 否 | 扩展没有运行中的 service；`sendProviderMessage` 失败或扩展返回 `NOT_READY`；UI 显示「连接后可测」，节点保持 `untested` 或上次结果 |
| `connecting` | 否 | service 未 STARTED；`NOT_READY`；UI 禁用 |
| `connected` | **是** | 可测当前节点与非当前节点；不切 selector |
| `disconnecting` | 否 | 正在停 service；`NOT_READY`；UI 禁用 |
| 切换节点/分流中 | 否 | 实际经历 `disconnecting → connecting`；UI 禁用，切换完成后再允许 |

- **当前节点**：可测，测的是它自己的 outbound。
- **非当前节点**：可测；`urlTest(tag)` 只让该 outbound 发一次 HEAD，不改 `selector` 的 `default`，用户流量仍走当前选择。
- **未连接时不做临时内核探测**：启动一个临时 libbox service 的成本（额外 TUN/内存/时序）远高于收益；第一版明确不支持，UI 说明「连接后可测」。

---

## 7. 批量、并发与超时

- **并发上限 4**：扩展的 `TunnelSpeedTester` 用 4 个 in-flight；App 每批最多 4 个 tag。原因：appex 内存、4 条 HEAD 的连接开销、避免一次把几十个节点全打出去。
- **单节点超时**：
  - libbox 内部 HTTP 超时 **15s**（`C.TCPTimeout`），连接超时 5s（`C.TCPConnectTimeout`）。
  - 任务给的「建议 5s」是产品 UX 预算；如果 5s 就判 `TIMEOUT`，黑洞节点会被误判（libbox 可能 15s 才返回失败）。
  - **建议**：单节点最终判定等待 **16s**（15s + 1s），UI 在 5s 后显示「较慢，仍在测速」；5s 只作为提示，不作为最终判决。若产品坚持硬 5s，需接受「黑洞/慢节点可能被误报 TIMEOUT」并在文案上说明。
- **批次超时**：每批 4 个，批 deadline 16s；App 的 `sendProviderMessage` 外层等待 20s（含 IPC/扩展调度），超时按 `TIMEOUT/NOT_READY` 处理。
- **测试 URL**：libbox 固定 `https://www.gstatic.com/generate_204`（`URLTestRequest` 只有 `OutboundTag`，没有 URL/超时字段）。这意味着：
  - 不能按用户/地区换探测 URL；
  - 如果 gstatic 在用户网络不可达，节点会被判 `unreachable`，即使它对其它站点可用。第一版接受，写进限制；将来要可配 URL 需要 libbox 侧改动或改用其它真实请求方式。
- **不得调 `selectOutbound`**：测速路径里不出现切换；当前出口不变。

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
   - 或 `urlTest` RPC 本身失败（`NotFound` → `URLTEST_FAILED`；service 未 STARTED / client 未连接 → `NOT_READY`）。这两种没有产生网络判决，节点保持 `untested`，带 `error` 供 UI 显示「测速失败/连接后可测」。
4. **不能只靠 outbounds item 的 0 区分**：失败删 history 与从未测过都是 0；必须靠「本次请求过的 tag」集合。
5. **同一秒风险**：`urlTestTime` 是 `history.Time.Unix()` 秒级；同一秒内前一次测试的 history 可能被误认为本次结果。做法：每个 tag 同时只允许一个 in-flight；请求后忽略「未变化」的推送，等第一次变化；并在请求前把该 tag 的期望时间记到秒级，必要时用一次 `tunnelStatus`/重测兜底。真机上验证。

---

## 9. 缓存与失效

- **位置**：Rust `Service` 的内存缓存 `HashMap<profile_id, HashMap<tag, NodeSpeed>>`；不落 `profiles.json`。UI 通过命令/事件读取。
- **失效（清空）**：
  - `profile_refresh` 成功（配置可能变化 / 节点重建）；
  - `profile_remove` / 重新导入同名新配置；
  - 节点集合变化（刷新后 tag 集合与缓存不一致）；
  - App 进程重启（内存缓存自然丢失）。
- **保留**：
  - 仅切换 `selected_node` / `traffic_scope`：节点没变，保留；
  - 断开/重连同一配置：保留上次结果，但 UI 在未连接时显示「连接后可测」并禁用按钮；
  - 连接状态变化不把结果改成 0。
- **节点列表来源（必须钉住）**：测速的 tag 必须来自**当前运行配置**的 outbounds，而不是「刷新后但尚未重连」的新 raw。否则会出现「新节点不在运行中的 service 里 → `URLTEST_FAILED`」。建议 Rust 在 `connect` 时缓存本次装配的节点集合，测速只用它；刷新后清缓存，重连后按新配置重建。
- **显示上次结果**：`tested_at` 供 UI 显示「测得 X 分钟前」（可选）；断开后仍显示结果但标注不可测。

---

## 10. UI / 文案

节点行（`client/iOS/src/components/NodeSheet.tsx` 的节点列表）：

| 状态 | 显示 | 交互 |
|---|---|---|
| `untested`（无 error） | 「未测速」（灰，无数字） | 行尾「测速」按钮 |
| `untested` + `NOT_READY` | 「连接后可测」（灰） | 禁用 |
| `untested` + `URLTEST_FAILED` | 「测速失败」 | 「重试」 |
| 进行中（UI 瞬态） | 「测速中…」+ spinner | 禁用该行 |
| `ok` | 「123 ms」；`<1 ms` 显示 `<1 ms` | 可重测 |
| `unreachable` + `UNREACHABLE` | 「不可用」 | 「重试」 |
| `unreachable` + `TIMEOUT` | 「超时」 | 「重试」 |
| 当前节点 | 行内「当前」标记 + 上述状态 | 同样可测 |

- 顶部「全部测速」：只测当前运行配置的节点；按 4 个一批；显示「测速中 8/12」。
- 不显示「良好」除非有真实 `ok`；`untested` 永远不显示数字或「良好」。
- 颜色不是唯一信息：状态文字 + 图标（accessibility label 带上延迟/状态）。
- 失败不自动清空其它节点的结果；只更新本次批次的节点。
- 连接状态非 `connected` 时所有测速入口禁用，文案「连接后可测」。
- 文案（`zh.ts`）：`speed_test`=测速、`speed_testing`=测速中…、`speed_untested`=未测速、`speed_not_ready`=连接后可测、`speed_unreachable`=不可用、`speed_timeout`=超时、`speed_failed`=测速失败、`speed_retry`=重试、`speed_test_all`=全部测速、`speed_current`=当前。

---

## 11. 错误码与映射

| code | 触发 | 节点状态 | UI |
|---|---|---|---|
| `TIMEOUT` | 16s 内没有正延迟 | `unreachable` | 超时 + 重试 |
| `UNREACHABLE` | 测试完成但 history 被删（libbox 失败） | `unreachable` | 不可用 + 重试 |
| `URLTEST_FAILED` | `urlTest` RPC 错误（outbound not found / gRPC） | `untested` | 测速失败 + 重试 |
| `NOT_READY` | 扩展/session/service 不可用（未连接、启动中、client 未连） | `untested` | 连接后可测（禁用） |
| — | 从未测过 | `untested` | 未测速 |

- `ok` 不带 error。
- `unreachable` 必须带 error。
- `untested` 可带 error（`URLTEST_FAILED`/`NOT_READY`）或为空（从未测）。
- 服务端/扩展的原始错误字符串只进日志，不进 UI；UI 只认这四个码。

---

## 12. iOS 后台限制与扩展内存

- **前台触发**：测速只由 App 前台发起（`scenePhase == active`）；后台不主动开始新测试。
- **进行中切后台**：App 可能被挂起，扩展的测试继续；`sendProviderMessage` 的 response 在回到前台后处理；UI 的「测速中」保留到 response 或批 deadline；不要因为切后台就伪造失败。
- **扩展内存**：测速增加的是本地 command client + outbounds 订阅 + 最多 4 条 HTTP HEAD；结果列表很小。仍受 appex jetsam 限制，4 并发是上限；I0/I1 真机测内存峰值（设计 §8.2 的扩展内存约束不变）。
- **libbox 的 OOM killer** 已开（`oomKillerEnabled = true`）；测速不要制造持续大量连接。

---

## 13. 安全

- **App Group socket**：`command.sock` 在 App Group 容器内，只有 App/扩展可访问；命令服务器能做 `serviceReload/stop/selectOutbound`，建议在 `LibboxSetupOptions.commandServerSecret` 设置一个随机 secret（App 与扩展从 App Group 读同一个值），路径 A 只需扩展自己设置。
- **不做私有 API**：路径 A 只用 `NETunnelProviderSession` / `handleAppMessage` / libbox 公开接口；不碰 `packetFlow` 私有 KVC。
- **日志**：测速只记 tag、状态、延迟、错误码；不记节点地址/密码；节点 tag 本身在 UI 可见，但日志里不追加地址。
- **URLTest URL**：固定 gstatic；响应体被丢弃（`resp.Body.Close()`），不解析用户数据。

---

## 14. 验收

**前置**：真机、已连接、当前配置至少 2 个节点，其中 1 个可用、1 个不可用（服务器不可达/端口错），App 前台。

| # | 操作 | 期望 |
|---|---|---|
| 1 | 连接后打开节点列表 | 所有节点「未测速」，没有 `0 ms`，没有「良好」 |
| 2 | 点「全部测速」 | 最多 4 个并发；可用节点 `ok` + 合理延迟；不可用节点 `unreachable`；其它未测节点仍 `untested` |
| 3 | 单节点重测 | 只更新该行；失败可「重试」 |
| 4 | 断开 | 测速按钮禁用，「连接后可测」；不把结果改成 `0`/`良好` |
| 5 | 刷新配置 | 该配置的测速缓存清空，节点回到 `untested` |
| 6 | 测非当前节点 | 成功；当前节点/出口不变（测速前后出口 IP 与 UI 当前节点一致） |
| 7 | 切换节点/分流 | 切换中禁用；切换完成后可测 |
| 8 | 黑洞节点（可选） | 16s 内 `TIMEOUT`，不是立即 `0` |
| 9 | 后台/回前台 | 不伪造结果；response 到达后更新 |
| 10 | 扩展内存 | 4 并发下无 jetsam/被杀；记录峰值 |

**硬检查**（评审时逐条看代码）：
- 只调用 libbox `urlTest`；搜索不到自写的 TCP/UDP/ICMP 探测。
- `untested` 永远不会被渲染成 `0 ms`/「良好」。
- 测速路径不调用 `selectOutbound`。
- 失败路径有 `unreachable` + 错误码；`URLTEST_FAILED`/`NOT_READY` 不被伪装成 `ok`。
- App Group socket/secret 没有明文泄漏到日志/仓库。

---

## 15. 待核实

1. 扩展内 `LibboxCommandClient` 连自己的 `command.sock` 的线程/队列模型（appex 里 `handleAppMessage` 的调用线程 + Go callback）。
2. App Group 容器路径 + `command.sock` 是否在 Unix socket 路径长度限制内（`/private/var/.../AppGroup/<uuid>/command.sock`）。
3. `urlTest` 的 outbounds 更新是否会在测试完成时立即推送；`urlTestObserver` 的合并/频率。
4. `urlTestTime` 秒级与同秒重测的误判；是否需要「请求后第一次变化」的严格版本。
5. 15s libbox 超时与 5s UX 的最终取舍（见 §7）。
6. `sendProviderMessage` 在 App 挂起/回前台时的 response 交付；LTE/Wi-Fi 切换。
7. 4 并发 + 15s 下 appex 内存峰值与是否被 jetsam。
8. 不可用节点的真实失败形态（connection refused vs 黑洞）与 `UNREACHABLE`/`TIMEOUT` 分布。
9. gstatic 204 在目标地区的可达性；不可达时的误报范围。
10. 当前运行配置的节点集合来源（§9），以及刷新未重连时的 UI 行为。
11. `LibboxCommandClient` 的 `LibboxCommandOutbounds` 常量在 Swift 的可用性（头文件已导出，确认 import 后可见）。
12. App 进程不链接 Libbox 的约束是否保持（路径 A）；若将来走路径 B，App 体积/内存预算。
13. 扩展 `handleAppMessage` 在隧道启动中/停止中的时序（`NOT_READY`）。
14. 命令服务器 secret 的存储位置与轮换。
15. 节点重建（服务端换 server 但 tag 相同）时，缓存是否按刷新清空（§9 已规定清空）。

---

## 16. 实现批次拆分建议

按项目约定「一次一个批次、2–4 文件、每批交付 → 评审 → 再下一批」。

| 批次 | 内容 | 文件（约） |
|---|---|---|
| **S0 设计/契约** | 本文 + `client/iOS/docs/tunnel-contract.md` 增加测速命令/消息/错误码/not-ready 语义 | 2 |
| **S1 扩展测速器** | 新增 `TunnelSpeedTester.swift`（本地 `LibboxCommandClient` + outbounds 订阅 + 判定）；`PacketTunnelProvider.swift` 加 `handleAppMessage` 与 client 生命周期；`SharedConstants.swift` 加超时/错误码 | 3 |
| **S2 App 插件桥** | `plugins/veyl-tunnel/ios/Sources/VeylTunnelPlugin.swift` 加 `speedTest`（`sendProviderMessage`）；`src/models.rs` 加 `NodeSpeed`/`SpeedError` DTO；`src/mobile.rs` 加 speed 桥 | 3 |
| **S3 Rust 核心** | `src/service.rs` 校验/批量/缓存/失效；`src/commands.rs` 加 `speed_test`；`src/lib.rs` 注册命令 | 3 |
| **S4 UI** | `NodeSheet.tsx` 节点行状态/按钮/进度；`profileApi.ts`/`useProfiles.ts` 接入；`zh.ts` 文案 | 3–4 |
| **S5 验收** | Rust 单测（判定/缓存/错误映射）+ 真机验收清单 | 2–3 |

- 依赖顺序：S0 → S1 → S2 → S3 → S4 → S5；S2/S3 可并行但 S3 依赖 S2 的 DTO/命令形状，建议串行。
- S1 先做「硬编码 tag 的扩展内 URLTest + Console 日志」的 spike，确认 socket/结果/15s；再进入 S2。
- 每批不 commit、不跑完整 App；S1 的扩展 target 可用 `xcodebuild -target veylTunnel` 单独编译验证。

---

## 17. 与现有文档的关系

- `ios-technical.md` §5「原样使用服务端 profile」不变：测速只是对运行中的 outbound 发 HEAD，不改配置。
- `ios-technical.md` §6 的状态机不变：测速是独立的能力，不引入新的连接状态。
- `tunnel-contract.md` 需要新增：`speedTest` 命令/消息、`NodeSpeed` 形状、四个错误码、`NOT_READY` 语义、批量/超时、缓存失效。
- PC 的 `GET /proxies/{tag}/delay`（Clash API）是同一语义；移动端用 libbox 的 `urlTest`，不能因为没有 Clash API 就退回裸 TCP。
