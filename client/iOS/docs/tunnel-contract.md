# iOS 隧道契约（Rust 已实现，Swift 待接）

- 日期：2026-12-03
- 状态：**Rust 侧已实现并有单测；Swift 宿主待接**。
- 对应代码：`client/iOS/src-tauri/src/tunnel.rs`、`mobile.rs`、`service.rs`、`commands.rs`。

## 命令

- `connect(profile_id: String) -> ()`
  - 显式传 id，不依赖 UI 先调 `profile_select`。
  - 若传入的不是 active，先切 active 再连；失败回滚 active。
- `disconnect() -> ()`
- `switch_node(profile_id: String, tag: String) -> ()`
  - **显式传配置 id**，不依赖 active。
  - 校验 profile 存在、tag 属于该 profile。
  - 快照 `profileId == profile_id` 且 `connected`：**优先热切换**——取运行配置的主选择器
    （`route.final` 指向的 selector，否则第一个 selector）作为 group，调 `selectOutbound(group, tag)`；
    成功则只写 `selected_node`，隧道不重启、快照保持 connected（`node` 更新），并发 `connection-changed`。
  - 热切换失败（`not_ready` / `not_found` / `invalid_argument` / 其它）回退到 stop → 等 → start(新节点)，
    失败再回退旧配置。
  - 否则（跨配置、未连接）：只写该 profile 的 `selected_node`，**不起/不停隧道**。
  - 连接 A 时选中 B 再点 B 的节点，不会重启 A 的隧道。
- `profile_remove(id)`：若隧道快照的 `profileId == id`，先 disconnect；disconnect 失败则返回错误、不删除配置。
- `connection_status() -> Result<ConnectionSnapshot, ServiceError>`
  - 会先用宿主状态对账；op 锁被 connect 占用时直接返回缓存，不会阻塞 UI。
  - Tauri 序列化 Ok 的快照；失败时返回 `{code, message, reason?, hint?}`。
- `connection_speeds(profile_id: String) -> SpeedSnapshot`
  - 先读扩展经 `speedChannel` 推送、按 profile 缓存在内存里的最新快照。
  - 内存为空时调插件 `speedSnapshot { profileId }` 读 App Group `speeds.json`
    （上次会话的结果），读到后标 `fromCache: true` 并放进内存缓存。
  - 都没有时返回 `{ profileId, results: [] }`（`updatedAt`、`fromCache` 省略）。
  - 不触发测速。
- `profile_nodes(profile_id: String) -> Vec<NodeBrief>`
  - 已连接且就是这套配置时，返回**连接时冻结的节点集合**；刷新拿到的新配置在重连前
    不用于 UI/测速，避免拿新 tags 打旧隧道（会全部 URLTEST_FAILED）。
  - 未连接或其它配置时读 `store` 里的最新 raw。
- 刷新成功、重新导入、删除配置都会清掉对应 profile 的测速缓存。
- 状态更新走事件 `connection-changed`（Tauri 2 事件名 kebab-case）。
- 测速快照走事件 `speeds-changed`，payload 即 `SpeedSnapshot`，事件名 kebab-case。
- connect / disconnect / switch_node 返回 void；不要以为返回值就是稳定状态。
- `switch_node` 回退成功时命令仍返回成功；UI 看到快照 `connected + error=switch_failed`
  应视为「已回退、连接仍在」，**不得断开界面**。

## ConnectionSnapshot

- 字段 **camelCase**：`profileId`、`node` 等；不要发 `profile_id` / `selected_node`。
- `state` 五态：`idle / connecting / connected / disconnecting / failed`。
- `substate` 复用 `TunnelSubstate`，小写：
  `"requesting_permission" | "installing_profile"`，**仅 `state = "connecting"` 时出现**。
- `since` 是 **ISO-8601 UTC 字符串**（例如 `2026-12-03T00:00:00Z`），不是毫秒数。
- `node` 是打码后的展示名，可为空。
- `error` 与其它命令一致：`{ code, message, reason?, hint? }`。

## Swift 宿主接口与传输

Rust 侧 `MobileTunnelHost` 调这些命令：

- `tunnelStart`：payload
  `{ config: String, profileId: String, statusChannel: Channel, speedChannel: Channel }`
  - Rust 每次 start 创建一个 `tauri::ipc::Channel<TunnelStatusUpdate>` 放进
    `statusChannel`，同时创建一个 `tauri::ipc::Channel<SpeedSnapshot>` 放进 `speedChannel`；
    Swift 向两个 Channel 发送对象。
  - **两个 Channel 都由 Rust 宿主持有，与 Tunnel 同寿命**；start 时替换。
- `tunnelStop`：payload `{}`
- `tunnelStatus`：payload `{}`，返回同一个状态对象
- `selectOutbound`：payload `{ group: String, outbound: String }`
  - 主 App 插件把它转成 `{"cmd":"selectOutbound","group":…,"outbound":…}` 发给扩展；
    扩展返回 `{ "ok": true }` 或 `{ "ok": false, "error": "not_ready|not_found|invalid_argument" }`。
  - Rust 只有看到 `ok == true` 才认为成功；resolved 的 `ok:false` 与 reject 一样回退重启。
  - **当前插件还没暴露这个 Tauri command**（下面「已知待补」）；在补上之前热切换
    必然回退到 stop → start，行为仍然正确，只是会短暂断开。
- `speedSnapshot`：payload `{ profileId: String }`
  - 读 App Group `veyl/speeds.json` 并返回同一个 `SpeedSnapshot` 形状；没有文件/解析失败
    时 resolve `null`。Rust 把 `null`、reject、`profileId` 不匹配都当无缓存。
  - 该命令正在 Swift 侧补；未接之前 Rust 冷启动仍返回空快照，不影响实时推送。

`StatusPayload` 形状（Channel payload 与 `tunnelStatus` 返回一致）：

```json
{
  "state": "failed",
  "substate": "installing_profile",
  "profileId": "…",
  "node": "…",
  "error": { "code": "start_failed", "message": "…", "reason": "…", "hint": "…" },
  "updatedAt": "2026-12-03T00:00:00.123Z"
}
```

- `substate` / `profileId` / `node` / `error` 均可省略。
- **`state = "failed"` 时必须带 `error`**；Swift 从扩展的 `tunnel-status.json` 读取原因后回传。
- `updatedAt` 是 ISO-8601 UTC（建议带毫秒）；Rust 会丢弃 `updatedAt <= 当前缓存` 的迟到事件。
- 状态由 Rust 串行消费：Channel 回调 → mpsc → 单 worker `apply_tunnel_status` → 发 `connection-changed`。
- **Swift 不要再发 Tauri `tunnel-status` 事件给 Rust**（`trigger` 只到 JS）；`connection-changed` 只由 Rust 发。

调用时机：

1. `connect(profile_id)`：Rust 完成校验与装配（experimental 丢弃、log=warn、Smart/Global 与节点选择）后调用一次 `tunnelStart`。
   **`tunnelStart` 必须在隧道真正 ready 后才返回 Ok**，否则 Rust 会过早标记 connected。
2. `disconnect()`：Rust 先 `tunnelStatus` 对账；若 NE 仍在跑，调 `tunnelStop`，随后轮询
   `tunnelStatus` 直到 `idle | failed`（`connecting` / `disconnecting` 继续等）。
   **stop 与等待各自 10s，最坏 20s**。
3. 已连接时 `switch_node(profile_id, tag)`：仅当快照就是该 profile 且 connected 时，
   Rust `tunnelStop` → 等 `idle|failed`（同上，最坏 20s）→ `tunnelStart(新配置)`（最长 60s）；
   新配置失败会再 `tunnelStart(旧配置)` 一次（再最长 60s）。跨配置或未连接只写偏好，不碰隧道。
4. 启动与每次 connect/disconnect 前都会先 `tunnelStatus` 对账。

NEVPNStatus 映射建议：disconnected/invalid → idle；connecting/reasserting → connecting；connected → connected；disconnecting → disconnecting；其它 → failed。

超时：start 60s；stop 10s；等待 idle/failed 10s。任何 start 的 Err 在 Rust 侧统一映射为 `start_failed`（细节留给宿主日志）。

## 错误码的两套来源（UI 不要按字符串匹配）

- 设计/UI 文案表里的错误码是 **UPPER_SNAKE**：`VPN_PERMISSION_DENIED`、`TOKEN_INVALID`、`NO_NODES` …
- Swift↔Rust 传输层（reject / Channel error）用 **小写 wire 码**：
  `start_failed` / `stop_failed` / `unsupported` / `invalid_state` / `switch_failed` / `secret_failed`。
- 两套有意不同。UI 应依据 `state`、`error` 是否存在与 `message/hint` 展示，**不要硬编码匹配 code 字符串**。

## 测速（`speed_test`）

- 命令：`speed_test(profile_id: String, tags: Vec<String>) -> Vec<SpeedTestResult>`
  - 仅在 **已连接且快照 profileId == profile_id** 时可用；否则 `NOT_READY`。
  - 不调 `selectOutbound`、不切 selector、不改连接状态。
  - 一次建议 ≤4 个 tag，由 UI 分批。
- Swift 桥：`speedTest { tags }`，返回 `{ results: [...] }`（也接受裸数组）。
- 自动测速推送：扩展落盘 `veyl/speeds.json`，主 App 插件每 0.5s 比对 `updatedAt`
  后经 `speedChannel` 推送整包快照；Rust 按 `profileId` 缓存并发 `speeds-changed`。

`SpeedSnapshot`（`speedChannel` payload 与 `connection_speeds` 返回一致）：

```json
{
  "profileId": "…",
  "updatedAt": "2026-12-03T00:00:00.500Z",
  "results": [
    { "tag": "node-a", "state": "ok", "delayMs": 88, "testedAt": 1796256000500 }
  ],
  "fromCache": true
}
```

- `fromCache` 只在冷启动读到上次会话的 `speeds.json` 时出现；实时推送与空快照省略。

- 扩展 wire 里 `profileId` / `updatedAt` 是 camelCase；`delay_ms` / `tested_at` 是 snake_case，
  由 `SpeedTestResult` 的 serde alias 接受。Rust 对 UI 一律序列化为 camelCase。
- 扩展多带的 `schemaVersion` 字段会被忽略。
- `results` 缺省时按空数组处理；`profileId` 缺失的快照仍会发 `speeds-changed`，但不进缓存。
- 缓存只在内存，不落 `profiles.json`；刷新成功、重新导入、删除配置会失效对应缓存。
- 配置删除不保证立刻清空 App Group `speeds.json`（下次启动冷读时按 `profileId` 过滤）。
- `SpeedTestResult`（UI DTO，camelCase）：

```json
{
  "tag": "node-a",
  "state": "ok",
  "delayMs": 123,
  "error": "UNREACHABLE",
  "testedAt": 1796256000123
}
```

- **扩展 wire 用 snake_case**（`delay_ms` / `tested_at`）；Rust 的 `SpeedTestResult`
  同时接受 snake_case 与 camelCase，但对 UI 统一序列化为 camelCase。转换只在 Rust 做。
- `state`：`ok | unreachable | untested`；`untested` 不带 `delayMs`/`testedAt`。
- 错误码：`TIMEOUT` / `UNREACHABLE` / `URLTEST_FAILED` / `NOT_READY`。
  `ok` 不带 error；`unreachable` 必带 error；`untested` 可带 `URLTEST_FAILED`/`NOT_READY`。
- 结果只存在 Rust/UI 内存，不落 `profiles.json`。

## 与 ProfileView 的边界

- `ProfileView`（配置列表 DTO）保持 `client-apps-technical.md` §6.1 的 **snake_case**：
  `node_count` / `last_synced_at` / `sync_state` / `selected_node` / `traffic_scope` …
- 并且 `ProfileView` **不序列化 `source`**（host / secret_ref 都不出 Rust）。
- 连接快照用 camelCase 是**有意不同**，两套 DTO 不要统一。

## 已知待补

- **插件命令 `selectOutbound` / `speedSnapshot` 尚未暴露**：
  - `VeylTunnelPlugin.swift` 目前只有 DEBUG 直发 provider message 的验证路径，没有
    `@objc public func selectOutbound(_ invoke:)`。Rust 已按
    `debug_call("selectOutbound", …)` 调用；在插件补上之前会 reject，
    `switch_node` 自动回退 stop → start（正确但会短暂断开）。补的时候照 `speedTest`
    的写法解析 `{group, outbound}`、转发 `{"cmd":"selectOutbound",…}` 并 resolve 扩展的
    `{ok, error?}` 即可。
  - `speedSnapshot` 同理：读 App Group `veyl/speeds.json`，resolve 快照或 `null`。
    未接之前 `connection_speeds` 冷启动返回空快照。
- `substate` 类型已支持，但当前 `TunnelHost` 没有阶段回调，Rust 在 connecting 时暂不发
  `requesting_permission` / `installing_profile`。若 UI 要显示授权/安装阶段，Swift 适配层
  需要额外上报（扩展 `tunnelStatus` 或 Channel payload），再在 Rust 侧填充。
