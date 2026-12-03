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
  - 快照 `profileId == profile_id` 且 `connected`：走 stop → 等 → start(新节点)，失败回退旧配置。
  - 否则（跨配置、未连接）：只写该 profile 的 `selected_node`，**不起/不停隧道**。
  - 连接 A 时选中 B 再点 B 的节点，不会重启 A 的隧道。
- `profile_remove(id)`：若隧道快照的 `profileId == id`，先 disconnect；disconnect 失败则返回错误、不删除配置。
- `connection_status() -> Result<ConnectionSnapshot, ServiceError>`
  - 会先用宿主状态对账；op 锁被 connect 占用时直接返回缓存，不会阻塞 UI。
  - Tauri 序列化 Ok 的快照；失败时返回 `{code, message, reason?, hint?}`。
- 状态更新走事件 `connection-changed`（Tauri 2 事件名 kebab-case）。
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

Rust 侧 `MobileTunnelHost` 调三个命令：

- `tunnelStart`：payload `{ config: String, profileId: String, statusChannel: Channel }`
  - Rust 每次 start 创建一个 `tauri::ipc::Channel<TunnelStatusUpdate>` 放进
    `statusChannel`；Swift 向该 Channel 发送状态对象。
  - **Channel 由 Rust 宿主持有，与 Tunnel 同寿命**；start 时替换。
- `tunnelStop`：payload `{}`
- `tunnelStatus`：payload `{}`，返回同一个状态对象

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

- `substate` 类型已支持，但当前 `TunnelHost` 没有阶段回调，Rust 在 connecting 时暂不发
  `requesting_permission` / `installing_profile`。若 UI 要显示授权/安装阶段，Swift 适配层
  需要额外上报（扩展 `tunnelStatus` 或 Channel payload），再在 Rust 侧填充。
