# 节点刷新统一调度（阶段 2）

> 日期：2026-11-30
> 状态：待评审（Mira）
> 上游：`docs/design/subscription-and-node-refresh-plan.md`、`docs/design/free-node-sources.md`、`docs/design/node-rotation-and-sync.md`、`docs/design/subscriptions-1a-contract.md`
> 契约落点：`commands.md` 2.101.0（§7.29、§7.40）、`events.md` 2.30.0（§4.33）、`data-model.md` 12（设置键登记）
> 实现现状：种子 / 公开免费 / 订阅三类已在后端常驻循环里（`src-tauri/src/lib.rs`）；我的服务器仍由前端 `src/myservers/useServerSync.ts` 定时与手动触发。本设计把四类收进同一条循环与同一个手动入口。

---

## 1. 范围与不变量

**做**：一个后台循环调度四类刷新、一个手动聚合命令 `node_refresh_all`、一组开关读写命令 `node_refresh_settings_get/set`、一个进度事件 `node-refresh-progress`、三个类级开关、托管类检查时间戳与账号代次。

**不做**：不改四类各自的刷新算法与匹配规则；不新增 AI 工具；不做按类自定义间隔；不改订阅 1a 的刷新语义与错误分类；不在本阶段做「刷新历史」落库。

不变量：

1. **统一的是调度与入口，不是刷新实现**：每一类仍调用自己的服务层（§8），不写第二套刷新逻辑。
2. **顺序固定** 托管 → 试用 → 公开免费 → 订阅；**类间串行**（前一类结束才开始下一类），**类内独立**（一类的失败不阻断后续类；订阅类内每个订阅独立失败）。
3. **`0` 档 = 只手动**：四类都不自动跑，**含启动检查**。这一条同时改掉 §7.29 从 2.98.0 起「0 时只保留启动检查」的旧措辞。
4. **手动遵守每类开关与硬前置**：未登录、试用已结束、未同意公开免费、类开关关闭、正在同步，一律记为 `skipped`，不是失败、不回错误信封。
5. **刷新只写库，不重建运行配置**：沿用四类既有语义，下一次连接生效。
6. **凭据不出网、不进日志**：订阅 URL、节点密码不进事件、报告与日志；日志只带订阅 id 与状态码。

---

## 2. 产品口径

### 2.1 设置行

「节点刷新」行内包含：

| 元素 | 说明 |
|---|---|
| `刷新间隔` | 沿用 §7.29 的六档 `0 / 120 / 240 / 360 / 600 / 1440`，默认 `360`；存 `server_sync_interval_minutes`，不新增间隔键 |
| 三个开关 | `我的服务器` / `试用节点` / `订阅`；读写用 `node_refresh_settings_get` / `node_refresh_settings_set`（§4.6） |
| 公开免费节点 | **只读状态行**：`已开启` / `未开启（去控制台开启）`；不提供开关、不新增键，状态只由 `community_nodes_consent` 决定 |
| `立即同步` | 手动聚合入口，调 `node_refresh_all` |

开关存储：

| 开关 | 设置键 | 默认 | 读回规则 |
|---|---|---|---|
| 我的服务器 | `node_refresh_servers_enabled` | `1` | 缺失 / 非法按 `1`（开），读不写库 |
| 试用节点 | `node_refresh_seed_enabled` | `1` | 同上 |
| 订阅 | `node_refresh_subscriptions_enabled` | `1` | 同上 |

公开免费节点没有自己的键：同意状态仍由 `community_nodes_consent` 决定，撤销同意会删节点与凭据（现有「关闭公开免费节点」流程），设置页这一行只展示、不操作。

### 2.2 开关置灰

| 开关 | 置灰条件 |
|---|---|
| 我的服务器 | 不置灰。未登录时本轮自动跳过，原因显示「未登录」；登录后下一轮生效 |
| 试用节点 | `trial_status.state = "expired"`（到期清理已删节点，开关没有可开关的对象） |
| 订阅 | 订阅列表为空时置灰；列表增减由 `subscription-changed` 事件驱动重读，不轮询 |

公开免费节点不是开关，没有置灰概念：只展示同意状态；未开启时文案带入口「去控制台开启」。

### 2.3 `0` 档的后果（已拍板，明确记录）

选「手动」后：

- 四类都不自动刷新，**启动时也不检查**；
- 界面上这一档写明 `仅手动（启动时也不刷新）`；
- 新设备首次启动不会自动导入试用节点与公开免费节点，需要用户点一次「立即同步」；
- 订阅本来就遵守这一口径（1c），本次只把种子与公开节点从「启动检查一次」改为「完全不跑」。

### 2.4 文案（zh / en，供 Ivo 落地）

设置行：

| key | zh | en |
|---|---|---|
| `settings.sync.now`（改文案） | `立即同步` | `Sync now` |
| `settings.sync.manualHint` | `仅手动（启动时也不刷新）` | `Manual only (nothing refreshes at startup either)` |
| `settings.sync.enable.servers` | `我的服务器` | `Server nodes` |
| `settings.sync.enable.seed` | `试用节点` | `Trial nodes` |
| `settings.sync.enable.subscriptions` | `订阅` | `Subscriptions` |
| `settings.sync.community.on` | `公开免费节点：已开启` | `Public nodes: on` |
| `settings.sync.community.off` | `公开免费节点：未开启（去控制台开启）` | `Public nodes: off (turn on in the console)` |

逐类状态行：

| 状态 | zh | en |
|---|---|---|
| 等待 | `等待` | `Waiting` |
| 同步中 | `同步中…` | `Syncing…` |
| `updated` | `已更新 {count} 个节点` | `Updated {count} nodes` |
| `unchanged` | `已是最新` | `Already up to date` |
| `skipped / signed_out` | `已跳过（未登录）` | `Skipped (not signed in)` |
| `skipped / account_changed` | `已跳过（账号已切换）` | `Skipped (account changed)` |
| `skipped / trial_expired` | `已跳过（试用已结束）` | `Skipped (trial ended)` |
| `skipped / not_consented` | `已跳过（未开启公开免费节点）` | `Skipped (public nodes off)` |
| `skipped / disabled` | `已跳过（已关闭）` | `Skipped (turned off)` |
| `skipped / not_due` | `已跳过（还没到刷新时间）` | `Skipped (not due yet)` |
| `skipped / no_subscriptions` | `已跳过（还没有启用的订阅）` | `Skipped (no subscriptions on)` |
| `skipped / in_flight` | `已跳过（正在同步）` | `Skipped (already syncing)` |
| `offline` | `失败（暂时连不上）` | `Failed (couldn't reach the service)` |
| `invalid` | `失败（内容无法解析）` | `Failed (content could not be parsed)` |
| `error / local_write` | `失败（保存失败）` | `Failed (couldn't save)` |
| `error`（其它） | `失败` | `Failed` |

定时轮里跳过的类不发事件（契约 §4.33）：设置页拿到 `reason` 为空的 `skipped` 时，用本地事实还原原因，不留空白「已跳过」——公开组已同意 → `not_due`；种子开关开且试用未结束 → `not_due`；订阅开关开且没有启用订阅 → `no_subscriptions`，否则 `not_due`；开关关闭 → `disabled`；托管类无法区分未登录与未到时间，保持「已跳过」。

总结句（一轮结束时只显示一条）：

| 情况 | zh | en |
|---|---|---|
| 有更新 | `本轮更新了 {count} 个节点` | `Updated {count} nodes this round.` |
| 无更新、无失败 | `已是最新` | `Everything is up to date.` |
| 有失败 | `{count} 类同步失败，稍后再试` | `{count} kinds failed. Try again later.` |
| 全部跳过 | `已跳过，没有可同步的内容` | `Nothing to sync.` |
| 后台正在跑 | `后台同步中…` | `Syncing in the background…` |

> **与现有界面的差异**：现在按钮文案是 `立即刷新`（`settings.sync.now`），提示词 `resources/prompts/zh/product.md` / `en/product.md` 1.1 也写「立即刷新 / 立即刷新」。本设计按 PMC 口径改为「立即同步」；落地时 i18n 与两份提示词必须同一批改，否则契约检查的提示词口径会与界面不一致。若产品决定保留「立即刷新」，只回退文案，语义不变。

---

## 3. 调度

### 3.1 循环

- 位置：`src-tauri/src/lib.rs` 现有节点刷新循环（每分钟醒来一次、每轮重读设置，设置改动下一轮生效）。
- 一次「运行」= 按固定顺序把本轮参与的类各跑一遍，产出 `run_id`。
- **运行级互斥**：同一时刻只允许一次运行（手动或定时）。手动撞上时立即返回**正在跑那一轮的 `run_id`** 与四类 `skipped / in_flight`（§4.3），设置页据此挂到该轮的进度事件，而不是「已跳过就完事」；定时撞上时静默放弃本轮。

### 3.2 到期判据

| 类 | 判据 | 持久化 |
|---|---|---|
| 我的服务器 | `node_refresh_servers_checked_at` 为 0、超过间隔，**或** `node_refresh_servers_epoch` ≠ 当前 `auth::session_epoch()` | 两个**新增键**：每次真正尝试后同时写时间戳与代次。登出 / 换号后代次变化即到期；重启后也能判断 |
| 试用节点 | `seed_cache.checked_at` 为 0 或 `now - checked_at >= interval` | 沿用 `seed_cache.checked_at` |
| 公开免费 | 缓存 `checked_at` 为 0 或已过期 | 沿用 `community_nodes_cache.checked_at` |
| 订阅 | 沿用 1c：每个启用的订阅按 `last_checked_at` 判到期，从未尝试（0）视为到期 | `subscriptions.last_checked_at` |

- 除持久化判据外，进程内还有一份「本进程上次尝试时间」：失败也记，避免同一进程里失败后每 60 秒重试；手动路径不受它限制（手动即强制）。
- 手动尝试失败也推进托管类的 `checked_at`，避免失败后每分钟重试（与订阅 1c 的口径一致）。
- 前置不满足（未登录 / 开关关闭）**不推进** `checked_at`：那不是一次尝试。

### 3.3 顺序与并发

1. 托管 → 试用 → 公开免费 → 订阅。
2. 类间串行：托管跑完（含失败）才进入试用，依此类推。
3. 类内：
   - 托管、试用、公开免费各是一次调用，天然独立；
   - 订阅类对**每个到期且启用的订阅**各起一个独立任务并发执行（沿用 1c 的按 id spawn），类结束时汇总；单条失败不影响其他条。
4. 定时运行里，**开关关闭的类不参与**：不跑、不发事件（避免每分钟噪声）。手动运行里四类都参与，关闭的类返回 `skipped / disabled`。

### 3.4 日志

- 运行开始与结束各一条 `info`：`run_id`、`trigger`、四类结果（`source=state(reason)`）。
- 类级：`updated` → `info`；`unchanged` → `debug`；失败（`offline` / `invalid` / `error`）→ `warn`；定时跳过 → `debug`；手动跳过 → `info`。
- 订阅逐条日志带 `run_id` 与 `subscription_id`。
- 不写订阅名称、订阅 URL、节点密码、邮箱；不写服务器 IP。

---

## 4. 手动命令 `node_refresh_all`

### 4.1 入参与返回

```json
{ }
```

返回 `NodeRefreshReport`（§5）。无参数，因此**没有入参非法分支**。

### 4.2 错误

- 只有 `store` 不可用（数据库打不开 / 设置不可读）→ `INTERNAL / internal`。
- 其余一律以返回值表达：类级失败、跳过、离线都不抛错误信封。
- 与单类命令的差别：`my_server_sync` 并发时返回 `BUSY / sync_in_flight`、`default_profile_refresh` 过期时返回 `PRECONDITION_FAILED / trial_expired`、`subscription_refresh` 并发时返回 `CONFLICT / refresh_in_progress`——聚合入口把这些**翻译成 `skipped`**（§4.4），不再让用户看到错误。

### 4.3 运行中撞车

- 已有运行（手动或定时）在跑：本次调用**立即返回**，四类都是 `{ state: "skipped", reason: "in_flight" }`，**`run_id` 是正在跑的那一轮**（不是新生成的），`started_at = finished_at = 调用时刻`。界面用这个 `run_id` 挂到该轮的 `node-refresh-progress`。
- 不排队、不等待。

### 4.4 各类的执行与映射

| 类 | 前置不满足 → `skipped` | 执行 | 结果映射 |
|---|---|---|---|
| 我的服务器 | 开关关 → `disabled`；未登录 → `signed_out` | 调用 `control_plane::servers::sync_all`（与 `my_server_sync` 同一实现） | `data.changed` 非空 → `updated`；无变化且 `data.failed` 空 → `unchanged`；无变化且 `data.failed` 非空 → `error`；并发 `BUSY` → `skipped / in_flight`；**返回后仍登录但会话代次变了 → `skipped / account_changed`（结果丢弃）**；其余错误按 §4.4.1 映射。`data` 原样带回（`updated` / `unchanged` / `error` 时非空，其余为 `null`） |
| 试用节点 | 开关关 → `disabled`；`trial_status.state = "expired"` → `trial_expired` | 调用 `seed::refresh`（与 `default_profile_refresh` 同一实现，强制检查） | `changed = true` → `updated`；`reason = null` 且未变化 → `unchanged`；`reason = offline` → `offline`；`invalid_content` → `invalid`；`local_write` → `error`（`reason = local_write`）；撞上另一条刷新（`Busy`）→ `skipped / in_flight` |
| 公开免费 | 开关关 → `disabled`；未同意 → `not_consented` | 调用 `community_nodes::refresh`（与 `community_nodes_refresh` 同一实现） | `updated` / `unchanged` 直传；`offline` 且 `reason = offline` → `offline`；`invalid_content` → `invalid`；`local_write` → `error`（`reason = local_write`）；`not_consented` → `skipped / not_consented`；撞上另一条刷新（`Busy`）→ `skipped / in_flight` |
| 订阅 | 开关关 → 类级 `disabled`；**手动轮里没有任何启用的订阅** → `skipped / no_subscriptions`、`items: []`；定时轮里没有到期的订阅 → 不参与、也不产生该项 | 对每个启用的订阅调用 `subscriptions::refresh`（与 `subscription_refresh` 同一实现）；停用的订阅跳过 | 逐条：`updated` / `unchanged` / `offline` / `invalid` 直传；停用 → `skipped / disabled`；并发 `refresh_in_progress` → `skipped / in_flight`；不存在（并发删除）或写库失败 → `error` |

- **单类命令并发时阻塞排队，聚合入口统一 `skipped / in_flight`**：`default_profile_refresh`、`community_nodes_refresh`、`CatalogRefresh` 的 community 分支在另一条刷新进行中时等待，不返回 `refresh_in_progress`；订阅 `subscription_refresh` 的 per-id 并发仍返回 `CONFLICT / refresh_in_progress`（不变）；`node_refresh_all` 遇到运行中一律记 `skipped / in_flight`。

#### 4.4.1 托管类的控制面错误口径

托管同步迁到后端后，错误码按控制面现有映射（`src-tauri/src/control_plane/error.rs`）翻译，不另造一套：

| 控制面返回 | 契约码 / `reason` | 类状态 |
|---|---|---|
| 5xx | `UPSTREAM_ERROR / provider_unavailable`（`retryable = true`，`error.rs:327-333`） | `offline` |
| 网络错误 / 连不上控制面 | `UPSTREAM_ERROR / provider_unavailable` | `offline` |
| 请求超时 | `TIMEOUT / timeout` | `offline` |
| 401 | `PRECONDITION_FAILED / auth_required` | `error` |
| 403（`device_revoked` / `account_blocked`） | `PERMISSION_DENIED / <reason>` | `error` |
| 上游信封自身 `code = INTERNAL` | `INTERNAL / internal` | `error` |
| 其它上游错误码 | `<上游码> / <details.reason>` | `error` |

- **5xx 不是 `INTERNAL`**：`UPSTREAM_ERROR / provider_unavailable` 表示服务端暂时不可用、可重试；只有上游信封**自己**回 `code = INTERNAL` 时才归 `INTERNAL`。
- 类状态的 `reason` 取 `details.reason`（上表第二列），缺失时回落到错误 `code`；不使用 `message` 文本。
- `BUSY / sync_in_flight` 是并发撞车，不进本表，按 `skipped / in_flight` 处理。
- **匿名闸门**：发请求前先查一次登录态，未登录立即 `skipped / signed_out`，不向控制面发请求、也不触发匿名设备注册；`sync_all` 返回后再查一次，**仍登录但会话代次变了** → `skipped / account_changed`，期间登出 → `skipped / signed_out`；两种情况都丢弃结果、不推进时间戳与代次（旧代次的记录本就因代次不一致而到期）。
- **整轮 60 秒预算**：托管类的一次 `sync_all` 有硬超时（逐台取凭据是串行的）；超时按 `offline`（`UPSTREAM_ERROR / provider_unavailable`）收尾，继续跑后三类，不拖住整轮。

订阅**类级状态**按固定优先级聚合：任一条 `updated` → `updated`；否则任一条 `error` → `error`；否则任一条 `offline` → `offline`；否则任一条 `invalid` → `invalid`；否则任一条 `unchanged` → `unchanged`；全为 `skipped` → `skipped`（`reason` 取第一条）。

### 4.5 不设总超时

各类沿用现有超时（种子 / 公开的 HTTP 请求超时、控制面请求超时、订阅每条 10 秒）。命令等全部类跑完才返回；界面靠 `node-refresh-progress` 显示进度，不靠命令返回。

---

### 4.6 设置读写命令

照 `server_sync_interval_get/set` 的既有风格，只加开关的读写；间隔仍由原命令读写，不另开一套。

```ts
type NodeRefreshSettings = {
  interval_minutes: 0 | 120 | 240 | 360 | 600 | 1440;
  servers_enabled: boolean;
  seed_enabled: boolean;
  subscriptions_enabled: boolean;
};
```

| 命令 | 入参 | 返回 | 规则 |
|---|---|---|---|
| `node_refresh_settings_get` | `{}` | `NodeRefreshSettings` | 只读、不写库。间隔与 `server_sync_interval_get` 同一读法（缺失 / 非法回 `360`）；三个开关缺失 / 非法按 `true` |
| `node_refresh_settings_set` | `{ servers_enabled?, seed_enabled?, subscriptions_enabled? }` | `NodeRefreshSettings` | 部分更新：只写传了的字段，其余不动；全部省略是合法 no-op。非布尔 → `INVALID_ARGUMENT / invalid_value`；写库失败 → `INTERNAL`。不写间隔、不发事件、不触发刷新（下一轮循环生效） |

- 值存 `settings` 表，`"1"` / `"0"`；公开免费节点不在这条命令里（沿用 `community_nodes_consent`）。
- 设置页打开时用 `get` 拉一次；切开关时逐项 `set`，返回形状即最新值，不再二次读。

### 4.7 已知缺口：托管结果校验发生在提交之后

`sync_all` 返回后才校验「登录态 / 代次是否仍一致」；它内部的服务器镜像与节点凭据写入已经发生，**无法事后回滚**。本次保证的是三件事：

1. 不推进 `checked_at` / `epoch`；
2. 不发变化事件（`changed` / `failed`）；
3. 不把 `data` 交给界面。

换号瞬间完成的那次同步可能已在库里留下新账号的镜像 / 凭据，但界面与调度状态不会把它当成当前账号的结果。

**后续待办**：把托管同步拆成「拉取（只读，不落库）」与「提交（校验代次后落库）」两段，从根上消除这个窗口。

---

## 5. 命令契约：`NodeRefreshReport`

```ts
type NodeRefreshSource = "servers" | "seed" | "community" | "subscriptions";

type NodeRefreshState = "updated" | "unchanged" | "offline" | "invalid" | "skipped" | "error";

type NodeRefreshSkipReason =
  | "signed_out"        // 托管：未登录
  | "account_changed"   // 托管：返回后仍登录但会话代次变了（结果丢弃）
  | "trial_expired"     // 试用：已结束
  | "not_consented"     // 公开免费：未同意
  | "disabled"          // 类开关关闭，或该订阅已停用
  | "no_subscriptions"  // 订阅：没有任何启用的订阅
  | "in_flight";        // 同类已在同步（手动 / 定时撞车）

type NodeRefreshClassResult = {
  state: NodeRefreshState;
  reason: string | null;      // skipped → 七个 skip reason；offline / invalid → 细分码；error → details.reason（缺失取错误码）；updated / unchanged → null
  node_count: number;         // 该类当前节点数
  added: number;
  removed: number;
};

type NodeRefreshServersResult = NodeRefreshClassResult & {
  data: ServerSyncData | null; // 与 my_server_sync 同形状；skipped / offline 时为 null
};

type NodeRefreshSubscriptionResult = NodeRefreshClassResult & {
  subscription_id: string;     // 'sub_...'；不返回名称与 URL
};

type NodeRefreshSubscriptionsResult = NodeRefreshClassResult & {
  items: NodeRefreshSubscriptionResult[];
};

type NodeRefreshReport = {
  run_id: string;              // 'nrf_' + 16 hex
  trigger: "manual" | "scheduled";
  started_at: string;          // ISO 8601
  finished_at: string;         // ISO 8601
  servers: NodeRefreshServersResult;
  seed: NodeRefreshClassResult;
  community: NodeRefreshClassResult;
  subscriptions: NodeRefreshSubscriptionsResult;
};
```

规则：

1. 四个字段**恒定存在**，顺序固定 `servers` → `seed` → `community` → `subscriptions`；没有「不参与的类」这一说。
2. `reason` 的取值按 `state` 分域：`skipped` 只取七个 skip reason；`updated` / `unchanged` 恒为 `null`；`offline` / `invalid` 取该类细分码（托管 `provider_unavailable` / `timeout`、种子与公开 `offline` / `invalid_content`、订阅 `offline` / `timeout` / `fetch_failed` / `secret_unavailable` / `invalid_url` / `not_subscription` / `not_node_text`）；`error` 取 `details.reason`（如 `auth_required` / `device_revoked` / `internal` / `local_write`），缺失时取错误码（大写，如 `NOT_FOUND` / `INTERNAL`）。
3. 计数口径：
   - `node_count`：托管 = 本地 `source = "owned"` 节点数；试用 / 公开 = 该类缓存节点数；订阅 = `subscription_nodes` 去重后的节点数（跨订阅共用的只算一次）。
   - `added` / `removed`：托管 = 同步前后 `source = "owned"` 节点 id 集合的差；其余沿用各自返回的计数；订阅类为各条之和（共享节点可能被两个订阅各计一次，只用于展示，不用于对账）。
   - **订阅类的两层数字不能相加**：类级 `node_count` 是去重后的总数，`items[].node_count` 是各订阅自己的节点数；`added` / `removed` 之和也可能大于去重后的净变化。界面只用类级状态，不用这些数做对账。
4. 单类失败不影响其他类的字段；报告总是完整返回。
5. 不返回订阅名称 / URL、节点密码；`servers.data` 是**用户自己的**服务器列表（与 `my_server_sync` 同形，含自己的服务器 IP / 端口与名称），不是订阅节点的地址泄露。日志与事件仍不写服务器 IP。

---

## 6. 事件 `node-refresh-progress`

契约正文见 `events.md` §4.33。要点：

```ts
type NodeRefreshProgressPayload = {
  contract_version: "2.30.0";
  run_id: string;
  trigger: "manual" | "scheduled";
  source: "servers" | "seed" | "community" | "subscriptions";
  phase: "started" | "finished";
  state: NodeRefreshState | null;   // started 恒为 null
  reason: string | null;            // started 恒为 null
  node_count: number;               // started 为 0
  added: number;                    // started 为 0
  removed: number;                  // started 为 0
  changed?: ServerSyncChanged[];    // 仅 servers 的 finished 出现；出现时恒为数组（无变化 / 跳过为 []）
  failed?: ServerSyncFailure[];     // 同上
  emitted_at: string;               // ISO 8601
};
```

- 每次运行：**真正执行的类**发 `started` + `finished` 两条；**跳过的类只发一条 `finished`**（不发 `started`）。每类最多两条；订阅类不逐条发，只发类级。
- `source = "servers"` 的 `finished` 额外带本轮变化事实：`changed`（端口 / 密码变化的节点，`ServerSyncChanged[]`）与 `failed`（逐台失败，`ServerSyncFailure[]`），形状沿用 `commands.md` §7.28。无变化、跳过、离线时是空数组；**`started` 与其它类不带这两个字段**。定时轮没有命令返回，界面靠它们做「端口变了 / 密码变了 / 哪台失败」的提示。
- 定时轮里没有到期的订阅时，订阅类不参与、也不产生 `no_subscriptions` 项（那是手动轮的事实）。
- 前端可以只订阅 `finished`；设置页打开时用于更新逐类行，关闭时用于记住「最近一轮」。
- 事件不携带订阅名称、URL、密码。

---

## 7. UI 行为

1. 点「立即同步」后，四行先全部显示 `等待`，收到 `started` 的行变 `同步中…`，收到 `finished` 的行按 §2.4 显示结果；四类都结束后显示总结句。
2. **设置页展示「最近一轮」报告，不分手动还是定时**：页面开着时，定时轮在行内原地更新，行上标 `trigger = scheduled`；页面关着时后台照跑，回来能看到最近一轮（存在 App 内存，不落库，重启清空）。定时轮跳过的类不发事件，行文本按 §2.4 的本地还原规则写清原因，不留空白「已跳过」。
3. **撞车要挂上正在跑的那一轮**：手动调用返回正在跑的 `run_id` 与四类 `skipped / in_flight`（§4.3），界面不显示「已跳过就完事」，而是订阅该 `run_id` 的进度事件，按后台轮继续更新；总结行显示「后台同步中…」。
4. 托管类完成后用报告里的 `data.servers` 刷新「我的服务器」列表，并按现有规则提示端口 / 密码变化；定时轮没有命令返回，改用 `finished.changed` / `finished.failed` 做同样处理。
5. 失败不自动重试；用户可以再点一次。错误提示沿用现有「哪类失败 + 原因 + 稍后再试」的三段式，不新增组件。
6. 订阅类在设置页只显示类级一行；逐条结果留在返回值里，本阶段不展开。
7. 左栏「同步节点配置」入口改为触发 `node_refresh_all`；`my_server_sync` 保留到前端迁移完成后再退休。

---

## 8. 与实现的关系

| 项 | 现状 | 本阶段 |
|---|---|---|
| 后台循环 | `lib.rs` 已跑种子 / 公开 / 订阅 | 增加托管类（按 `checked_at` 到期）与四类顺序、运行级互斥 |
| 托管同步 | `control_plane/servers.rs::sync_all`，由 `my_server_sync` 与前端定时调用 | 保留 `my_server_sync` 直到前端迁移完成；左栏「同步节点配置」与设置页改走 `node_refresh_all` |
| 设置读写 | 间隔已有 `server_sync_interval_get/set` | 新增 `node_refresh_settings_get/set` 读写三个开关，间隔不另开 |
| 账号代次 | `auth::session_epoch()`（`control_plane/auth.rs:175`） | 托管类把代次存进 `node_refresh_servers_epoch`，代次变化即到期 |
| 试用 | `seed::refresh` / `default_profile_refresh` | 保留命令；聚合入口调同一实现 |
| 公开免费 | `community_nodes::refresh` | 同上 |
| 订阅 | `subscriptions::refresh` / `refresh_scheduled`、`due_subscription_ids` | 保留；聚合入口逐条调用 `subscriptions::refresh` |
| 前端定时 | `src/myservers/useServerSync.ts` 有启动同步与 `setInterval` | **撤掉定时与启动触发**，只保留手动入口与「上次尝试同步时间」展示；否则会与后端循环双跑 |
| 事件常量 | `runtime/manager.rs` 的 `EVENT_CONTRACT_VERSION`（Rust）、`src/agent/protocol.ts` 的 `AGENT_EVENTS` / `AgentEventMap`（前端） | 同步到 `2.30.0` 并新增事件（Evan / Ivo） |

---

## 9. 设置键登记

| 键 | 值 | 默认 / 读回 | 写入方 |
|---|---|---|---|
| `node_refresh_servers_enabled` | `"0"` / `"1"` | 缺失 / 非法按 `"1"` | 设置页开关 |
| `node_refresh_seed_enabled` | `"0"` / `"1"` | 同上 | 设置页开关 |
| `node_refresh_subscriptions_enabled` | `"0"` / `"1"` | 同上 | 设置页开关 |
| `node_refresh_servers_checked_at` | 十进制 Unix 毫秒，`0` = 从未尝试 | 缺失 / 非法按 `0` | 后端循环 / `node_refresh_all` 每次真正尝试后写 |
| `node_refresh_servers_epoch` | 十进制 `auth::session_epoch()` 值 | 缺失 / 非法按 `0`（与当前代次不等，立即到期） | 同上，与时间戳同时写 |
| `server_sync_interval_minutes` | 六档之一 | 沿用 §7.29 | 已有命令 |
| `community_nodes_consent` | `"0"` / `"1"` | 沿用 §7.38 | 已有命令 |

---

## 10. 验收矩阵

| # | 场景 | 期望 |
|---|---|---|
| 1 | 间隔 360，四类都可用 | 一轮按 托管→试用→公共→订阅 执行；四类各一对 `node-refresh-progress`（共 8 条） |
| 2 | 间隔 0 | 重启后不跑任何类；`node_refresh_all` 仍可手动跑四类 |
| 3 | 托管开关关 | 定时轮不跑托管、不发托管事件；手动轮返回 `skipped / disabled` |
| 4 | 未登录 | 托管类 `skipped / signed_out`，其他三类照常；不写 `node_refresh_servers_checked_at` |
| 5 | 试用已结束 | 试用类 `skipped / trial_expired`，不发错误；其他三类照常 |
| 6 | 未同意公开免费 | 公共类 `skipped / not_consented`；同意后下一轮恢复 |
| 7 | 没有启用的订阅 | 订阅类 `skipped / no_subscriptions`、`items: []`（不得报 `unchanged`） |
| 8 | 某订阅停用 | 该条 `skipped / disabled`，其他订阅照常 |
| 9 | 手动时定时正在跑 | 手动立即返回**该轮的 `run_id`** 与四类 `skipped / in_flight`；不排队、不产生第二组事件；界面挂到该轮进度 |
| 10 | 一类失败（如公开离线） | 该类 `offline`，后续类照常执行；报告与事件都有完整四类 |
| 11 | 托管同步部分服务器失败 | 类状态按 §4.4；`data.failed` 与 `finished.failed` 保留逐台失败 |
| 12 | 订阅并发刷新撞车 | 该条 `skipped / in_flight`，类状态按优先级聚合 |
| 13 | 托管同步后重启 | 未到期不跑；到期才跑（`node_refresh_servers_checked_at` + `node_refresh_servers_epoch` 生效） |
| 14 | 刷新导致当前节点被删 | 沿用各类既有回落与 `config-changed`，聚合入口不吞事件 |
| 15 | 订阅 URL / 密码 | 报告、事件、日志中都不出现；只有 `subscription_id`。`servers.data` 只含用户自己的服务器信息 |
| 16 | store 不可用 | 命令返回 `INTERNAL / internal`；不返回半份报告 |
| 17 | 登出 / 换号 | 托管类代次不一致，下一轮立即到期；未登录不写代次与时间戳 |
| 18 | 定时轮的托管完成 | `finished` 带 `changed` / `failed`（与 `ServerSyncData` 同形；无变化 / 跳过为 `[]`）；`started` 与其它类不带这两个字段 |
| 19 | 公开免费未开启 | 设置页显示只读状态行「未开启（去控制台开启）」，没有开关 |
| 20 | 定时轮进行中打开设置页 | 行内原地更新并标 `scheduled`；页面关掉不中断，回来看到最近一轮 |
| 21 | 种子 / 公开本地写入失败（`local_write`） | `error / local_write`，文案「失败（保存失败）」，不显示「内容无法解析」 |
| 22 | 托管同步超过 60 秒 | 按 `offline` 收尾，后三类照常执行；整轮不被拖住 |
| 23 | 同步返回前换号（仍登录） | 托管类 `skipped / account_changed`，结果与变化事件都不落地，`checked_at` / `epoch` 不推进 |

---

## 11. 未决事项

1. **按钮文案** `立即同步` vs 现有 `立即刷新`：本设计按 PMC 口径写「立即同步」，落地需同步 i18n 与两份产品提示词（§2.4 注）。若保留旧文案，语义不变。
2. **托管类未登录时是否置灰**：本设计不置灰（登录后自动生效，跳过原因显示「未登录」）；若产品希望置灰，只需改 UI，不改契约。

---

## 12. 阶段 3：AI 入口（`tools.md` 3.49.0）

本阶段只动 AI 工具面，不改刷新实现。

### 12.1 `CatalogRefresh` 增加 `source`

- `source: "veyl" | "community"`，默认 `"veyl"`。
- `veyl`：行为与 3.48.0 逐字一致（试用到期 → `PRECONDITION_FAILED / trial_expired`）。
- `community`：刷新公开免费节点。**用户已同意后允许 AI 触发**（2026-11-30 产品拍板）；同意是硬前置——`community_nodes_consent` 为假时立即 `PRECONDITION_FAILED / consent_required`，不联网、不写库、不改同意状态；已同意后的失败与 `commands.md` §7.38 同语义（`state = offline` 以 `data` 返回，有缓存沿用旧节点）；刷新进行中**阻塞排队等待**。
- 两种来源都**不碰订阅与我的服务器**。
- **重建差异**：用户在控制台点「确认使用」触发的 `community_nodes_refresh` 在已连接且有变化时会重建一次运行配置（短暂断连），让公开节点立即可测 / 可切；AI 经 `CatalogRefresh(source=community)` 触发的刷新**只写库、不重建**，节点在下次连接后生效。

### 12.2 `DefaultProfileStatus` 扩为只读状态汇总

- 保留 `DefaultProfileResult` 的顶层种子字段（含顶层 `node_count`）不动；追加顶层 `seed_enabled` 与两个分组：
  - `public_free`：`consented` / `node_count` / `last_checked_at`（ISO 8601，从未为 `null`）；
  - `servers`：`checked_at`（`node_refresh_servers_checked_at`，ISO 8601，从未为 `null`，`enabled = false` 时也保留）/ `enabled`（`node_refresh_servers_enabled`）/ `logged_in`。
- `content` 必须包含四类事实（模型只看 `content`）：试用、种子、公开免费节点、我的服务器；时间一律说「上次尝试同步于」，未同意 / 未登录如实说明，不报错。
- **不含订阅**。

### 12.3 两条边界

- **开启只能由用户点「确认使用」；已同意后允许 AI 刷新**（2026-11-30 产品拍板）：未同意只报 `consent_required`；已同意时 AI 可经 `CatalogRefresh(source=community)` 触发刷新；任何情况下 AI 不代开、不改变同意状态（同意 / 撤销也没有 AI 工具）。
- **订阅不开放**：任何工具都不返回订阅信息；用户问订阅时引导到控制台的订阅分组。

### 12.4 版本同步

`tools.md` 升 **3.49.0**，工具数仍 36。四处同步：`tools.md` 头（本次）、`commands.md` §15.5 矩阵与 §16（本次）、`tools/envelope.rs` 的 `CONTRACT_VERSION`、`tools/boundary_tests.rs` 字面量（后两处由 Evan 改，本会话不动 Rust）。
