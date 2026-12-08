# 配置与连接 · 设计

> 依据：`src/agent/protocol.ts`（ConfigSummary / RuntimeSnapshot / RuntimeView / HealthSnapshot / Layout）、
> `src/config/useVpnSession.ts`（启动、停止、节点切换、配置加载）、`src/config/runtimeAuthority.ts`（状态权威）、
> `src/ui/dataPlane.ts`（数据面判定）、`src/ui/actionCard.ts`（动作卡校验）、`src/ui/usePaneLayout.ts` + `src/ui/layout.ts`（分栏持久化）、
> `src/App.tsx`（外壳、模式/范围处理、恢复网络、退出）、`src/components/StageQuickToggles.tsx`；
> 契约：`commands.md 2.118.0`、`events.md 2.32.0`、`runtime.md 2.8.0`、`routing.md 1.7.1`。

## 1. 数据模型

- `ConfigSummary`：`config_id`、`name`、`connect_mode`（`system_proxy` / `tun`）、`routing_mode`（`direct` / `proxy_all`）、
  `node_count`、`listen_port`（旧字段，界面不读）、`is_active`、`current_node_id`、时间戳。
- `ConfigDetail`：在 summary 上增加 `nodes: NodeSummary[]`、`dns`、`tun_excludes`、`layout`、`layout_revision`。
- `NodeSummary`：`source` 为 `seed` / `community` / `url` / `manual` / `owned`；不返回密码。
- `RuntimeSnapshot` / `RuntimeView`：`state`、`mode`、`config_id` / `node_id`、`health`、`traffic`、`mixed_port`、
  `port_fallback`、`connected_since`、`node_latency_ms`、`system_dns`、`last_error` 等。
- `HealthSnapshot`：`process`、`clash_api`、`data_plane`、`exit_ip`、`consecutive_failures`、`checked_at`。
- `RuntimeState` 七态：`idle` / `starting` / `running` / `degraded` / `restarting` / `stopping` / `failed`（`runtime.md` §2.1）。

## 2. 全局单配置

- 后端只有一行全局配置；节点池即 `config_nodes`。配置解析顺序固定：`is_active = 1` → `last_used_at` 最新 → `created_at` 最早（`commands.md` §3.0）。
- `config_create`：已有全局配置 → `CONFLICT / config_exists`，不建新行（§3.2）。参数校验先于该判断。
- `config_activate`：对全局配置幂等成功（`changed: false`）；其它 id → `CONFLICT / single_config`（§3.5）。
- `config_delete`：全局配置不可删 → `PRECONDITION_FAILED / only_config`；不需要的节点从节点池移除（§3.4）。
- 全局配置的唯一创建路径是懒创建：`node_attach` / 导入时池子为空则创建（§4.0）。
- UI 仍会读 `config_list` 取 active 与 summary，但**不渲染配置列表，也不调用 `config_activate`**；切换语义只存在于 Host 层。

## 3. 运行时状态机

### 3.1 用户状态映射

| UI 状态 | 判定 |
|---|---|
| 未连接 | `idle` |
| 正在连接 | 本地 `connection = starting`，或 `RuntimeState = starting / restarting` |
| 已连接 | `running`（非数据面不通） |
| 连接不稳定 | `degraded` |
| 已连接，不通 | `running` 且 `dataPlaneDown(runtime) = true` |
| 连接失败 | `failed` |
| 正在断开 | 本地 `connection = stopping`，或 `RuntimeState = stopping` |

`dataPlaneDown` 是唯一判定函数（`src/ui/dataPlane.ts`）：`state === "running"`、`health.data_plane === false`、
且 `checked_at` 在 30 秒内；`degraded` 不算数据面不通，两个词不叠加。

### 3.2 事件与权威

- 状态迁移走 `runtime-state-changed`（`events.md` §4.1），健康走 `runtime-health-changed`（§4.2）。
- App 与 `useVpnSession` 共用 `createRuntimeAuthority`：状态事件按 `emitted_at` 与 `from/to` 判新旧；
  本地 start/stop 成功结果以 `markLocal` 覆盖滞后的快照；快照只在「同阶段或更新」时覆盖。
- 为什么需要权威：事件、快照、本地结果三路并发，任一滞后的快照写回都会让顶部状态倒退。

### 3.3 健康与重启

- `process` / `clash_api` 连续 3 次失败 → `degraded`；30 秒未恢复 → 自动重启。
- 崩溃重启最多 3 次，退避 1 / 2 / 4 秒；连续 `running` 满 60 秒清零重启计数（`runtime.md` §3.4）。
- `data_plane` 失败**不迁移状态**，只更新快照；不做自动换节点或自动重连。
- `failed` 不自动重试；主按钮变为「重新连接」，由用户触发。
- 已连接不通时，状态词仍显示「已连接，不通」，同时提供重新连接 / 更换节点；不显示「已断开」。

### 3.4 启动与停止

- `runtime_start`（`commands.md` §7.1）：省略 `configId` 用 active；节点集为空 → `no_nodes`；
  同一套已连接 / 启动中 → 幂等；目标另一套或已有连接 → 先停旧再起，不并行。
- 启动失败不回退到别的配置或节点。
- 被新一轮 start / stop 取代的启动：收尾自己的实例，返回 `PRECONDITION_FAILED / cancelled`，不返回快照。
- `runtime_stop`（§7.2）：**先撤系统代理，再停运行时**；代理撤销失败则中止断开并保持运行。
- 运行期操作锁等待上限 20 秒；超时返回 `TIMEOUT / runtime_busy`，不等于连接失败，可重试。
- Tun 连接在停旧连接之前做后台助手 readiness 预检；未就绪返回 `helper_requires_approval` /
  `helper_requires_reinstall` / `helper_registration_failed`，未停连、未写库。

## 4. 接管方式切换

`config_set_mode`（`commands.md` §3.7）是唯一会因改配置而主动断开的命令。

| 情况 | 行为 |
|---|---|
| 与库值相同 | 不停连、不重启，`changed: false` |
| 不是正在连接的配置 | 只写库 |
| 正在连接 | 停旧 → 写库 → 用新模式启动 |
| 新模式启动失败 | 写回旧模式并重启；成功 → `restored: true`、`changed: false`；仍失败 → `restored: false` |
| 写回也失败 | 库仍是新模式、连接断开：`restored: false`、`changed: true` |
| 连接中且未确认 | `PRECONDITION_FAILED / confirmation_required` |
| 目标 Tun 且助手未就绪 | 停连前拒止，`details` 不含 `restored` |

- 成功后发 `config-changed(updated)`；连接变化走既有 `runtime-state-changed` 完整序列，不新增事件。
- 切换会重新生成运行配置，**其它待生效改动也会一并应用**；界面不得承诺「只改接管方式」。
- 界面结果：成功 announce；停连前拒止直接显示原因；有回滚过程显示「正在恢复…」；回滚结果读不到时不猜。

## 5. 流量范围切换

`route_set_mode`（`commands.md` §10.2）只接受 `direct` / `proxy_all`。

- 已连接且 `direct ↔ proxy_all`：Clash API selector 热切，`effective = current_connection`，不断流。
- 未连接：只写库，`effective = next_connection`。
- 旧数据的 `proxy_selected`：界面不展示范围入口；跨家族切换要求 `confirmReconnect`，携带后停运行时 → 写库 → 启运行时，重连失败不抛错。
- 运行中的 Tun：停连前做同一 readiness 预检，三种 reason 与 §7.1 一致。
- 同一模式幂等，不发事件。
- 成功后发 `routing-changed`；界面更新本地覆盖值，失败保持原值并就地提示。

## 6. 节点切换与测速

- `node_switch`（`commands.md` §4.3）：未连接只写库；已连接由 Host 热切换，不断流。
- 未连接时点击节点只更新本地选中；点「连接」前先 `node_switch`，失败则停在原地，不假装在连接。
- `node_probe`（§4.4）：三态 `ok` / `unreachable` / `untested`；`probe_method` 只有 `clash_delay` 与 `none`，**没有裸 TCP**。
- 批量测速 `node_probe_all`（§4.6）：并发 16，全局单批次；关闭面板不取消，只有 `node_probe_cancel` 或进程退出结束。
- 进度 / 结束事件：`node-probe-progress`（`events.md` §4.19）、`node-probe-finished`（§4.20）。
- 批次结果按 `configId` 归属；切换配置后旧批次结果不串台。
- 行内「测不通」只由 `reachable === false` 或「可达但无延迟」推出；`untested` 保持未测。

## 7. 中间控制台与布局

### 7.1 舞台骨架

固定结构：更新提示（可选）→ 状态行 / 主按钮 → 接管方式与流量范围 chip → 节点列表（按来源分组）→ 底部动作卡。
没有 AI 时骨架仍完整可用；动作卡来自已持久化的布局，通常为空，不影响任何操作。

### 7.2 块词汇表与持久化

- `BlockType`：`empty_hint`、`proxy_card`、`source_choice`、`update_hint`、`action_card`（`events.md` §4.13）。
  `issue_card` 是本地叠加层，不在 AI 可写的词汇表里。
- 布局按配置存 `layouts` 表；`config_detail` 返回 `layout` 与 `layout_revision`；事件 `layout-updated` 带单调递增 `revision`。
- 非法布局**整份丢弃**：未知块、重复块、越界 props、非法字符串都按整份非法处理，保留上一版并记原因码。
- 当前 UI 只消费 `action_card`：`readActionCards` 只取该类型，逐张校验 id / 标题 / 说明 / 动作数量与长度；
  命中价格、IP、端口、版本号、地区名等禁用内容时整张卡不渲染。
- 其它块类型仍在契约词汇表中，但当前舞台不渲染；无 AI 或布局为空时走固定骨架，即本地兜底。

### 7.3 分栏拖拽

- 只有两侧分栏可拖：左栏（`#config-rail`，仅我的服务器）与助手栏；舞台内部的块顺序不可拖。
- 宽度偏好持久化在 `localStorage`：`veyl.ui.railWidth.v1`、`veyl.ui.assistantWidth.v1`（`veyl-ui` 版式换版时键跟着换）。
- 拖动时按断点与相邻栏算最大宽度；单击不写偏好，拖动过才写；双击复位；方向键 / Home / End 支持键盘调整。
- 抽屉模式下左栏不可拖；助手收起时不可拖。

## 8. 事件与刷新

- `config-changed`（`events.md` §4.9）：created / updated / deleted / activated；UI 收到后重读列表与详情。
- `node-list-changed`（§4.10）、`node-switched`（§4.11）：节点池或当前节点变化。
- `routing-changed`（§4.14）：范围或规则变化；`layout-updated`（§4.13）：布局变化。
- UI 以 `config_detail` 为详情事实来源；事件只做触发刷新与轻量合并，避免事件乱序导致状态回退。

## 9. 恢复、重置与退出

- `proxy_recovery_report`（`commands.md` §7.13）：启动时读上次异常退出后的代理还原结果；
  `restored` / `already_restored` / `left_alone` / `failed`，无恢复为 `null`。失败提示去强制重置。
- `net_repair`（§7.4）：UI 只用 `restore_direct`（撤代理 → 停运行时 → 删渲染配置 → 直连探测）；
  `flush_dns` / `set_proxy` / `clear_proxy` 留给 AI 工具。入口在设置 › 高级 › 修复网络 ›「清除残留代理」。
- `network_force_reset`（§7.9）：无参数、恒八步、顺序固定；单步失败不中断；`ok: false` 时 `verified` 必须为 false；
  与连接并发时结果不确定，期间连接请求得到 `runtime_busy`，界面不得判为连接失败。
- 退出：只有 Cmd+Q / 菜单「退出 Veyl」发 `quit-requested`（`events.md` §4.7.4），未连接也发；
  UI 回 `quit_decision`（`commands.md` §7.8.4）：`background` 隐藏窗口、连接保持；`quit` 断开后退出；30 秒无决策按后台。
  托盘退出与系统注销/关机不弹应用内确认。

## 10. 关键不变量

1. 同一时刻最多一个 sing-box；`stopping` 之前系统代理必须已关闭（`runtime.md` §3.3）。
2. `failed` 不自动重试；不因连接失败回退到别的配置或节点。
3. `data_plane` 失败不迁移状态；不自动换节点、不自动重连。
4. 全局配置只有一行：不能新建第二套、不能删除、激活幂等。
5. 接管方式切换失败必须按 `restored` / `changed` 如实呈现，不假设已回到原值。
6. 测速只有 Clash delay 与 `none`，`untested` 不得并入不可达。
7. 非法布局整份丢弃；动作卡非法时整张不渲染。
8. 退出流程：清理失败不阻塞退出，也不得留下指向死端口的系统代理。
