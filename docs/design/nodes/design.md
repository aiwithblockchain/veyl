# 节点 · 设计

> 依据：`src/agent/protocol.ts`（NodeSummary / Subscription / Community / Probe 类型）、
> `src/agent/bridge.ts`（节点与订阅命令）、`src/config/useNodeProbes.ts`、`src/config/useSubscriptions.ts`、
> `src/components/ConnectionStage.tsx`、`src/components/NodeImportDialog.tsx`、`src/myservers/pendingServerNodes.ts`、`src/myservers/tombstones.ts`；
> Rust：`nodes.rs`（解析）、`subscriptions.rs`、`community_nodes.rs`、`seed.rs`、`node_refresh.rs`、`tools/probe_batch.rs`；
> 契约：`commands.md 2.124.0`（§4.0–§4.8、§7.19、§7.38–§7.41、§7.44）、`events.md 2.32.0`（§4.10、§4.11、§4.19、§4.20、§4.24、§4.32、§4.33）、`runtime.md 2.8.0`。

## 1. 数据模型

- `NodeSummary`：`node_id`、`name`、`server`、`port`、`method`、`protocol: "shadowsocks"`、
  `source: "seed" | "community" | "url" | "manual" | "owned"`、`created_at`。**不返回密码。**
- 订阅：`SubscriptionSummary`（`id`、`name`、`enabled`、`node_count`、`url_host`、`last_checked_at`、
  `last_success_at`、`last_result`、`last_reason`）与 `SubscriptionDetail`（含节点清单，不含密码）。
- 公开免费：`CommunityNodesStatus`（`consented`、`node_count`、`checked_at`、`source`）。
- 测速：`NodeProbeData`（`status`、`reachable`、`latency_ms`、`probe_method`、`checked_at`、`error`）。
- 全部节点属于唯一全局配置；"节点池"就是这套配置的节点集合。

## 2. 来源与入池

- 五种来源的写入路径：
  - `seed`：试用流程从种子缓存物化；刷新只更新已存在的种子节点。
  - `community`：用户同意后从固定公开列表整组导入。
  - `url`：订阅创建或刷新时解析导入；同一节点可被多个订阅引用。
  - `manual`：手动添加，五个字段。
  - `owned`：我的服务器就绪后由客户端同步凭据并 attach。
- 入池统一走全局配置；池子为空时由 `node_attach` 懒创建（`commands.md` §4.0）。
- 去重键：
  - 种子：来源内容键（`source_key`），到期写排除表，防止复活。
  - 公开免费：去重键含密码哈希，列表改名不换 id。
  - 订阅：身份是 `(server, port, method)`，远端改名不换 id、不丢用户改名。
- 已有全局配置时不能新建第二套；所有来源都往同一行配置的 `config_nodes` 里加。

## 3. 导入解析

- 只支持 Shadowsocks；支持的方法见 `nodes.rs` 的 `SUPPORTED_METHODS`，**不收 `none`**。
- 订阅内容最多 1 MiB；解析顺序：Clash `proxies:` 子集 → base64 解码 → 已展开的 `ss://` 列表；
  也接受 sing-box `outbounds` 中 `type: shadowsocks` 的部分。
- 订阅地址必须是 HTTPS；带 userinfo 的地址拒绝，避免凭据进入日志与错误文案。
- 跳过项按原因返回：`unsupported_scheme` / `unsupported_method` / `malformed` / `duplicate` / `subscription_empty`。
- 密码只在内存与本机 `secrets.enc` 中出现；订阅 URL 只进 `secrets.enc`，接口只回 `url_host`。

## 4. 订阅

- 创建：拉取并解析成功才落库；失败不写任何数据。
- 刷新：整组替换；失败**不动节点**；成功只删除不再被任何订阅引用的节点（共用节点保留）。
- 当前节点被刷新移除：切到剩余列表的第一个；没有剩余则清空；结果里带 `current_node_changed` 与替换名。
- **刷新只写库，不重建运行配置**：正在连接的旧节点继续工作到下次连接；界面用「配置已变更」提示。
- 启用/停用：只改状态，不删节点、不立即刷新；停用后不参与定时刷新，手动刷新仍可执行。
- 删除订阅：独有节点连带删除，共用节点只解除关联；当前节点被移除时同样给替换或清空结果。
- 订阅节点在界面上只能改名；参数与逐条删除由订阅管理承担。

## 5. 编辑、移除与墓碑

- `node_update`（`commands.md` §7.33）：`manual` 可改全项，`url` 只改名，`owned` / `seed` 拒绝
  （`node_not_editable`）。密码留空表示不改（只写不读）。
- `node_password_get`（`commands.md` §7.44，仅 UI）：编辑手动节点弹窗（`NodeImportDialog` 编辑态，
  `source = manual`）密码字段旁「查看密码 / 隐藏密码」；只读返回已保存的明文密码（原样不 trim），
  仅在只读区域展示——不回填到可编辑输入框、不参与保存，点「隐藏密码」或关闭弹窗即清除显示，前端不缓存。
  仅 `manual` 显示按钮（`url` / `owned` / `seed` / `community` → `PRECONDITION_FAILED / node_password_unavailable`）；
  节点不存在 `NOT_FOUND / node_not_found`，凭据缺失 `PRECONDITION_FAILED / node_credentials_missing`，
  secrets 读取失败 `INTERNAL / keychain_failed`。只读无副作用：不写库 / 凭据、不发事件、不动运行时 / 连接、
  不写日志（本命令服务层不打日志；Host 通用错误告警沿用现有 `error_value`，不含密码），不把密码加入 `NodeSummary` 或节点列表；不注册 AI 工具。
- 参数变化时若该节点正在运行：先停运行时再重建；只改名不停。结果区分 `disconnected` / `paramsChanged` / 重建结局。
- `node_remove`（§7.32）：只接受 `url` / `manual`；订阅关联节点 → `node_in_subscription`，
  托管 / 免费节点 → `node_not_removable`；删除当前节点前先停运行时。
- `node_forget`（§7.20）：删除本地节点行；服务器停机删除的墓碑由「我的服务器」调用。
  级联清配置绑定与 `current_node_id`。
- 墓碑判定：服务器 `state = "destroyed"` 且存在 `local_node_id`；该 id 仍在节点池里即为悬挂节点。
  悬挂节点显示「停机删除」，禁止连接，删除入口只在「我的服务器」。

## 6. 测速

- `node_probe`（`commands.md` §4.4）：只走 Clash delay；三态 `ok` / `unreachable` / `untested`；
  `probe_method` 只有 `clash_delay` 与 `none`，**没有裸 TCP**。
- 批量 `node_probe_all`（§4.6）：并发 16，全局单批次；关闭面板不取消，
  只有 `node_probe_cancel`（§4.7）或进程退出会结束。
- 进度与结束事件：`node-probe-progress`（`events.md` §4.19）、`node-probe-finished`（§4.20）。
- 已连接时若批量测速的运行配置快照缺少本批任一节点、凭据已过期或没有运行配置快照（例如定时公开节点刷新只写库、重启后接手 TUN），整批改走基于当前库渲染的临时探针运行时，不打断现有连接；快照覆盖本批仍用当前 Clash。已连接 TUN 时探针出站仍按系统路由（可能经当前 TUN 转发），结果代表当前路由下的真实 Clash delay。
- 取消原因：用户取消；或用户发起连接（`reason = connected`）。批次结果带 `config_id`，不串配置。
- `untested` 不并入 `unreachable`；`reachable === true` 但没有延迟按测不通处理，避免冒称可用。
- 批量入口隐藏条件：Host 不支持批量命令（`available = false`）。

## 7. 刷新编排

- 四类：`servers` → `seed` → `community` → `subscriptions`；类间串行、类内独立，单类失败不影响其它类。
- 统一间隔复用 `server_sync_interval_minutes`：0 / 120 / 240 / 360 / 600 / 1440 分钟；默认 360；0 = 仅手动。
- 定时轮每分钟醒一次，只跑到期的类；手动轮跳过「到期」判断，但仍受各来源闸门约束。
- 闸门：
  - servers：需要登录；未登录跳过且不记录尝试。
  - seed：试用已结束跳过；手动轮回报 `trial_expired`。
  - community：未同意跳过；不联网。
  - subscriptions：只跑启用的订阅，逐条判断是否到期。
- 失败重试：**固定间隔**，没有指数退避。成功时间戳只在成功时推进；进程内另有「上次尝试」表，
  防止定时轮每分钟重试；重启后最多多试一次。
- 并发：同一时刻只允许一轮。手动撞上在飞的轮次立即返回四类 `skipped`（带正在跑的 `run_id`）；
  定时轮静默放弃。
- 进度：`node-refresh-progress`（`events.md` §4.33）；最终报告 `NodeRefreshReport` 含四类结果。
- 单类结果：`updated` / `unchanged` / `skipped(reason)` / `offline` / `invalid` / `local_write`。
- 刷新不删节点（试用到期除外）；失败保留旧值。

## 8. 免费节点

### Veyl 试用

- 首次成功连接 `source = seed` 的节点时写入开始时间，只写一次；试用 7 天。
- 到期清理在连接后与刷新时检查：一次事务里写排除、删配置关联、修当前节点、删节点行与缓存、写结束时间。
- `trial-expired`（`events.md` §4.24）每台机器只发一次；到期后定时刷新跳过种子来源。
- 种子刷新只更新「已经绑定过的」种子节点：不凭空物化；新增/移除/当前替换都会更新到节点池。

### 公开免费节点

- 固定来源 `https://radarhub.top/sing-box.json`；站点约每 6 小时重建内容，App 按统一间隔拉取。
- 同意状态写设置，不联网；首次同意后立即刷新一次。未同意时刷新直接返回 `not_consented`。
- 整组替换；撤销同意即清空这些节点、关联与凭据，并停止刷新。
- 刷新可能重建运行配置：当前节点被移除/替换时，返回 `runtime_rebuild`
  （`applied` / `skipped` / `failed(restored)`），界面据此提示是否需要重连（`commands.md` §7.38）。

## 9. 事件与刷新

- `node-list-changed`（`events.md` §4.10）：`reason` 覆盖种子刷新、公开节点刷新/撤销、URL 导入、手动创建、
  删除、绑定变化、凭据轮换、服务器同步、节点更新。UI 收到后重读配置。
- `node-switched`（§4.11）：当前节点变化；未连接时只写库。
- `subscription-changed`（§4.32）：订阅增删改与刷新。
- `trial-expired`（§4.24）：免费节点到期清理完成。
- UI 以 `config_detail` 为节点事实来源；事件只触发重读与轻量合并。

## 10. 诊断入口

- 只有 `owned` 节点在「测不通 / 运行配置过期」时给「智能诊断」；入口在节点行。
- 客户端步骤：连通性（ICMP + 控制端口 TCP）→ 代理可用性（Clash delay）→ 同步配置 →
  运行态与配置 → 更换连接密码 → 重新测一次 → 交给 AI。
- 诊断动作由用户逐步点击；不自动修复、不自动换节点。
- 服务器 agent 的部署、证书、MCP 协议与运维归 `../my-servers/design.md`「目标机 agent」；
  本文只描述客户端入口与步骤。

## 11. 关键不变量

1. 节点属于唯一全局配置；不能新建第二套配置来承载节点。
2. 密码不进入任何返回、事件或日志；订阅 URL 只进 `secrets.enc`，只回 host。
3. 订阅刷新失败不动节点；成功是整组替换，共用节点按引用保留。
4. 刷新只写库，不重建运行配置；公开节点刷新例外，按 `runtime_rebuild` 如实返回。
5. 测速只有 Clash delay；`untested` 不并入不可达。
6. 试用节点到期即删除并写排除，不能通过刷新复活。
7. 公开免费节点必须经用户明确同意；撤销即清空。
8. 停机删除的节点保留为墓碑直到用户删除，期间禁止连接。
