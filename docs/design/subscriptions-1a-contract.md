# 订阅 1a 契约草案（数据 + 命令 + 事件）

> 日期：2026-11-30
> 状态：已评审并并入（2026-11-30）：命令见 `commands.md` 2.100.x，数据见 `data-model.md` 10–11，事件见 `events.md` 2.29.0。1a 已落地（`6b6c535`；文档提交 `9b19d04`，订阅修复 `1e66452`），1b 见 `b6a6a91`，1c 见 `819eef0` 与本文 §5
> 上游：`docs/design/subscription-and-node-refresh-plan.md`（b051751，评审修订 `41c48ad`）
> 范围：阶段 1a——订阅数据模型、刷新引擎、Host 命令、事件与契约；1b（UI）与 1c（定时）已分别落地（`b6a6a91`、`819eef0`），本文只维护 1a 的命令契约与实现说明

---

## 1. 范围与不变量

**做**：订阅实体、订阅节点关联、手动刷新引擎、7 条 Host 命令、事件与契约、`NodeImport` 审计打码。

**不做**：订阅 UI、后台定时、AI 工具、订阅分享/导出、订阅内挑选节点、修改订阅地址（用删除后重建）。

不变量：

1. 一个节点可以属于多个订阅（关联表），但 `nodes` 里仍只有一行（`(source, source_key)` 唯一）。
2. 订阅节点的稳定身份是 `(server, port, method)`，不含名称；远端改名不改变节点 id，也不丢用户改名。
3. 订阅 URL 是凭据：只进 `secrets.enc`，任何返回值、日志、事件、错误文案都不出现完整 URL，只给 host。
4. 刷新失败不改变节点集合；成功刷新是**整组替换**，只删除不再被任何订阅引用的节点。
5. 刷新只写库，不重建运行配置；下一次连接生效（与 `node_attach` 的既有规则一致）。

---

## 2. 数据模型

### 2.1 `subscriptions`

```sql
CREATE TABLE subscriptions (
  id              TEXT PRIMARY KEY,             -- 'sub_' + 16 hex
  name            TEXT NOT NULL,
  url_ref         TEXT NOT NULL,                -- secrets.enc key: 'subscription:<id>:url'
  enabled         INTEGER NOT NULL DEFAULT 1,
  etag            TEXT,                         -- 上次响应的 ETag；没有为 NULL
  last_checked_at INTEGER NOT NULL DEFAULT 0,   -- Unix ms；0 = 从未尝试
  last_success_at INTEGER NOT NULL DEFAULT 0,   -- Unix ms；0 = 从未成功
  last_result     TEXT NOT NULL DEFAULT 'never'
                  CHECK (last_result IN ('never','updated','unchanged','offline','invalid')),
  last_reason     TEXT,                         -- 稳定 reason 码，见 §2.5
  content_hash    TEXT,                         -- 规范化节点集的 sha256；用于 unchanged 判定
  created_at      INTEGER NOT NULL,
  updated_at      INTEGER NOT NULL
);
```

`content_hash` 的计算对象是**规范化节点集**，不是原始响应体（服务商只调整顺序不能算更新）：

1. 解析出节点后按 `(server, port, method, name, password)` 排序（必须是全序：同一 endpoint 重复出现且只有名称/密码不同时，只用前三个字段排序会保留输入顺序，调序就会被误判成更新）；
2. 每个节点拼一行 `server \x1f port \x1f method \x1f password \x1f name`；
3. 对所有行做 sha256。

密码变化会改变哈希（必须更新）；远端改名也会改变哈希（需要把新名称写进 `remote_name`）。只存哈希，不存节点明文。

- `name` 默认取 URL 的 host（如 `example.com`），可改；允许重名。
- `url_ref` 只存引用，明文 URL 由 `secrets.enc` 保存；`secrets.enc` 丢失/解不开 → `last_result = invalid`、`last_reason = secret_unavailable`。

### 2.2 `subscription_nodes`

```sql
CREATE TABLE subscription_nodes (
  subscription_id TEXT NOT NULL REFERENCES subscriptions(id) ON DELETE CASCADE,
  node_id         TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
  remote_key      TEXT NOT NULL,   -- sha256(server \x1f port \x1f method)
  remote_name     TEXT,            -- 订阅里的原始名称，用于判断本地是否改过名
  position        INTEGER NOT NULL,
  PRIMARY KEY (subscription_id, node_id),
  UNIQUE (subscription_id, remote_key)
);
CREATE INDEX idx_subscription_nodes_node ON subscription_nodes(node_id);
```

### 2.3 `nodes` 的 URL 来源键

`source = "url"` 的 `source_key` 改为 `sha256(server \x1f port \x1f method)`，**不含名称**。这个口径同时作用于订阅刷新与 `NodeImport` 的 URL 路径（两者共用 `add_parsed_nodes` / `nodes::source_key`），不只是新命令。

- `node_id = nod_ + sha256(source \x1f source_key)` 前 16 位，因此远端改名不会换 id；
- 与 community 的「不含名称」口径一致；seed / manual / owned 的键不变；
- 现库按既定策略整库重建，不保留旧 url 行，无需兼容旧键（已拍板 2026-11-30）；
- **同一 endpoint 的合并**：同一 `(server, port, method)` 即使名称或密码不同也只保留一行（`(source, source_key)` 唯一）。同一订阅内重复出现时**首个胜出**并记一条 warn；跨订阅密码不同的冲突分两段：**首次采纳不覆盖**——本订阅还没有该节点的关联、而节点已被别的订阅引用时，沿用已有密码（先到先得）；建立关联之后各订阅照常写密码，以**最近成功更新**的订阅为准。

### 2.4 schema 版本

`SCHEMA_VERSION` 6 → **7**。新增两张表；`nodes` 无 DDL 变更，仅 `source_key` 计算口径改变。

### 2.5 `last_result` / `last_reason`

| `last_result` | 含义 | `last_reason` 取值 |
|---|---|---|
| `never` | 从未尝试 | `null` |
| `updated` | 刷新成功且有变化 | `null` |
| `unchanged` | 刷新成功但内容没变（ETag 或内容哈希一致） | `null` |
| `offline` | 拉取失败，沿用旧节点 | `offline` / `timeout` / `fetch_failed` |
| `invalid` | 地址不可用或内容不可解析，沿用旧节点 | `secret_unavailable` / `invalid_url` / `not_subscription` / `not_node_text` / `local_write` |

`last_checked_at` 每次尝试都更新；`last_success_at` 只在 `updated` / `unchanged` 时更新。

---

## 3. Host 命令

命名与参数遵循现有 UI 命令：入参 camelCase，返回 snake_case；错误走统一信封。

### 3.1 `subscription_list`

```json
{ }
```

```ts
type SubscriptionSummary = {
  id: string;
  name: string;
  enabled: boolean;
  node_count: number;
  url_host: string;                 // 只回显域名，不返回完整 URL
  last_checked_at: string | null;   // ISO 8601；从未尝试为 null
  last_success_at: string | null;
  last_result: "never" | "updated" | "unchanged" | "offline" | "invalid";
  last_reason: string | null;
  created_at: string;
  updated_at: string;
};

type SubscriptionListData = { subscriptions: SubscriptionSummary[] };
```

按 `created_at` 升序。`node_count` 来自 `subscription_nodes`，不是 `nodes` 总量。

### 3.2 `subscription_get`

```json
{ "subscriptionId": "sub_..." }
```

```ts
type SubscriptionDetail = SubscriptionSummary & {
  nodes: Array<{
    node_id: string;
    name: string;
    server: string;
    port: number;
    method: string;
    current: boolean;               // 是否为全局配置的当前节点
  }>;
};
```

不返回密码。`NOT_FOUND / subscription_not_found`。

### 3.3 `subscription_create`

```json
{ "url": "https://...", "name": "机场 A" }
```

`name` 可省略，默认 URL host。行为：

1. 只接受 `https`，否则 `INVALID_ARGUMENT / insecure_url`；
2. 拉取并解析；失败**不落库**，返回 `UPSTREAM_ERROR / fetch_failed`、`TIMEOUT` 或 `INVALID_ARGUMENT / not_subscription | not_node_text`；
3. 创建订阅、节点与关联，全部在一个事务里；节点并入全局配置；
   **首次导入不自动选择当前节点**：当前节点为空时保持为空，由用户选择（与 `NodeImport` 的 URL 路径一致）；
4. 返回 `SubscriptionDetail`。

URL 校验：除 `https` 外，拒绝带 userinfo 的地址（`https://user:pass@host/...`）→ `INVALID_ARGUMENT / invalid_url`，避免把账号密码当订阅地址保存。

审计：`url` 不落日志、不进事件；命令参数在 `ui_log` 里也只记 host。

### 3.4 `subscription_update`

```json
{ "subscriptionId": "sub_...", "name": "新名字" }
```

仅改名。只改 `subscriptions.name` 与 `updated_at`。返回 `SubscriptionSummary`。

**改地址 = 删除后重建**，1a 不提供改 URL。

### 3.5 `subscription_set_enabled`

```json
{ "subscriptionId": "sub_...", "enabled": false }
```

只改 `enabled`；不删节点、不刷新。停用后定时任务跳过；手动刷新是否允许见 §5.7。返回 `SubscriptionSummary`。

### 3.6 `subscription_refresh`

```json
{ "subscriptionId": "sub_..." }
```

```ts
type SubscriptionRefreshData = {
  state: "updated" | "unchanged" | "offline" | "invalid";
  node_count: number;
  added: number;
  removed: number;
  renamed: number;                    // 远端改名同步到本地的数量（用户没改过名的）
  current_node_changed: boolean;
  replacement_node_name: string | null;
  reason: string | null;              // offline / timeout / fetch_failed / not_subscription / not_node_text / invalid_url / secret_unavailable
};
```

- **失败以返回值表达，不报错**：拉取失败、内容无效、`secrets.enc` 解不开时返回 `state = offline | invalid`，节点保持原样。只有「订阅不存在」「正在刷新」「写库失败」（`INTERNAL / internal`）是错误；
- 同一订阅同时只允许一个刷新：第二个请求 → `CONFLICT / refresh_in_progress`，`retryable = true`；
- 停用订阅**允许手动刷新**（只影响定时任务，不影响手动）；返回里不额外带 `enabled`，调用方本来就知道；
- 只写库，不重建运行配置；
- 成功后更新 `last_*`、`etag`、`content_hash`，并按 §4 的语义更新节点。

### 3.7 `subscription_delete`

```json
{ "subscriptionId": "sub_..." }
```

```ts
type SubscriptionDeleteData = {
  removed_nodes: number;              // 实际删掉的节点行
  kept_nodes: number;                 // 仍被其他订阅引用、只解除关联的节点
  current_node_changed: boolean;
  replacement_node_name: string | null;
};
```

- **删除订阅一律连带删除它独有的节点**：没有 `removeNodes` 选项，避免留下无归属的 url 节点；
- 仍被其他订阅引用的节点只解除关联，不删行；
- 删除节点时**显式清理 `subscription_nodes` 与 `config_nodes`**，再删 `nodes` 行与 `secrets.enc` 里的节点密码（不依赖级联，沿用 `configs::delete` 的先例）；
- 删订阅时同时删除 `subscription:<id>:url` 密钥；
- 当前节点被删时按 §4.4 替换；
- 返回后发事件（§6）。

### 3.8 `node_remove` 的订阅节点守卫

既有的 UI 命令 `node_remove` 允许删除 url / manual 节点；1a 起增加一条：

- 若该节点在 `subscription_nodes` 里有任何关联 → `PRECONDITION_FAILED / node_in_subscription`，`details` 带 `subscription_id`；必须先更新或删除订阅；
- 没有订阅关联的历史孤儿 url 节点仍允许逐个删除（新库不会再有，见 §4.7）；
- manual 节点行为不变。

订阅节点**没有逐个删除入口**：UI 隐藏按钮（1b），Host 在这里拒绝。

---

## 4. 刷新引擎语义

### 4.1 拉取

- 请求带 `If-None-Match: etag`；304 → `unchanged`，不动节点；
- 200 且 `content_hash`（§2.1 的规范化节点集 sha256）与上次一致 → `unchanged`；
- 解析支持与 `NodeImport` URL 相同（base64 ss、明文 ss、Clash `proxies`、sing-box `outbounds`）。

### 4.2 匹配

订阅内按 `remote_key = sha256(server \x1f port \x1f method)` 匹配；远端名称只写进 `remote_name`。

同一订阅内出现重复 `remote_key`（同一 endpoint、不同名称或密码）：**首个胜出**，其余跳过并记 warn；`UNIQUE (subscription_id, remote_key)` 兜底。跨订阅的密码冲突同样是「首次采纳不覆盖、之后以最近成功更新为准」。

### 4.3 用户改名保留

- 新 `remote_name` 与旧 `remote_name` 相同 → 不改本地名；
- 不同：若 `node.name == 旧 remote_name`（用户没改过）→ 更新为新的 `remote_name`，计 `renamed`；否则保留本地名；
- 连接参数（端口/方法/密码）始终以订阅为准。

### 4.4 当前节点被删

**复用 `community_nodes::reconcile_current`**：全局配置剩余节点列表的第一个（激活配置优先），不按来源挑。该 helper 已经处理「原来的是谁、换成了谁」与 `config-changed(updated)`，订阅刷新直接调用，不另写一套回落顺序。

返回 `current_node_changed = true` 与 `replacement_node_name`；没有剩余节点时为 `null`。

**不停运行时**：删除/刷新导致的当前节点变化只写库；正在连接的后台组件继续用启动时的配置，下一次连接生效。与 community 现有行为一致；与 UI `node_remove`「先停隧道」不同，这是刻意取舍（订阅刷新可能批量删节点，不应因一次刷新断线）。

### 4.5 节点删除与共享

远端消失的节点：删除本订阅关联；若该节点仍被其他订阅引用，保留节点行；否则删除节点行与其 `secrets.enc` 条目。删除节点时一并清理所有配置的 `config_nodes` 关联。

### 4.6 事务与失败记录

- **数据事务**：解析结果确定后，节点新增/更新/删除/关联与 `subscriptions` 的成功字段（`last_*`、`etag`、`content_hash`）在同一事务提交；任何一步失败整体回滚，节点不变。
- **失败记录在数据事务之外**：拉取失败、解析失败或数据事务回滚后，另开一个小事务只写 `last_checked_at` / `last_result` / `last_reason`。这是为了让「失败也留痕」不被回滚掉；两者不能放在同一个事务里。
- **凭据不随事务回滚**：`secrets.enc` 不是 SQLite 事务的一部分。实现必须收集本次**新写**的节点密码 ref，失败时逐个删除（与 `add_parsed_nodes` 的做法一致）；已有节点被覆盖的密码无法回滚，接受这个窗口——远端密码已是新的，下一次刷新会重新对齐哈希，连接使用新密码。这一限制写进实现注释。
- 失败记录写不进去只记日志，不阻断返回。

### 4.7 历史孤儿

没有订阅关联的 `source = "url"` 节点保持现状；新建订阅时若 `remote_key` 命中，则建立关联并纳入管理。

- 现库在 schema 6 → 7 时按既定策略整库重建，**历史孤儿不会进入 1a 的新库**；不需要一次性清理脚本，也不提供 AI 批量删除入口。
- 孤儿 url 节点仍允许 `node_remove` 逐个删除；一旦被订阅关联，就走 §3.8 的守卫。
- 发布后若还有跨版本遗留，必须用数据迁移处理，不能依赖重建。

---

## 5. 定时刷新（1c 已实现，`819eef0`；1a 只做手动）

1. 每个启用的订阅一个独立任务：并发起跑、独立超时、独立失败，一个订阅慢或失败不拖住其他订阅，也不拖住种子与公开节点；
2. 间隔沿用 `server_sync_interval_minutes`；**`0` = 只手动，完全不自动刷新——启动时也不刷**（这一点与种子 / 公开节点的启动检查不同）；
3. 到期判据用持久化的 `last_checked_at`：从未尝试（0）视为到期；失败也推进 `last_checked_at`，所以失败不会每分钟重试；`last_success_at` 只记录成功；
4. 起跑前再确认一次 `enabled`：从「列出到期」到任务真正开始之间被停用的订阅跳过；
5. 同一订阅与手动刷新共用 per-id in-flight 标记：定时撞上手动时按「跳过」处理，不记失败；
6. 刷新与手动是同一条实现（`subscriptions::refresh`），失败只更新 `last_*`，不影响其他订阅；
7. 日志只带订阅 id 与 `state` / `reason`，不出现 URL。

---

## 6. 事件

### 6.1 新增 `subscription-changed`

```ts
type SubscriptionChangedPayload = {
  contract_version: string;
  id: string;
  change: "created" | "updated" | "enabled" | "refreshed" | "deleted";
  node_count: number;
  emitted_at: string;
};
```

不携带 URL、密码。UI 收到后重拉 `subscription_list`；`change = "refreshed"` 时同时刷新订阅详情。

### 6.2 `node-list-changed` 新增 reason

| reason | 触发 |
|---|---|
| `subscription_created` | 新建订阅并导入节点 |
| `subscription_refreshed` | 刷新导致节点集合变化 |
| `subscription_deleted` | 删除订阅导致节点集合变化 |

`changed_node_ids` 超过 200 条仍给空数组，沿用现有规则。

### 6.3 当前节点回落

发 `config-changed(updated)`（`config_id` 为全局配置 id），与 community 回落一致；不发 `node-switched`（不是用户切换）。

---

## 7. `NodeImport` 审计打码（P0，1a 内完成）

- `NodeImport` 的 `url` 与 `text` 增加 `"sensitive": true`；
- 效果：`args_preview` 与 `tool_calls.args_json` 里显示 `***`，不再保留含密码的订阅地址或整段 ss:// 文本；
- 工具行为、返回与描述不变；契约 `tools.md` 版本 +1 并记录。

**已知缺口（不在 1a 修）**：契约要求 Host 在把 schema 交给模型前剥离 `sensitive` 关键字，但当前实现没有剥离（`password` 字段一直如此，provider 实际接受）。1a 只新增标注意义，不改变这个链路；另开任务处理「模型 schema 与审计 schema 分离」，避免破坏现有打码。

---

## 8. 契约落点清单

| 文件 | 变更 |
|---|---|
| `docs/data-model.md`（不是 `docs/contracts/`） | §3.2 两新表、§3.7 `source_key` 对 url 的口径、`SCHEMA_VERSION` 7；文档版本 +1 |
| `docs/contracts/commands.md` | §2 命令总表与对应章节、错误码/reason、§16 变更记录（版本 2.100.0） |
| `docs/contracts/events.md` | `subscription-changed`；`node-list-changed` 三个 reason；版本 2.29.0，同步 `runtime/manager.rs` 的 `EVENT_CONTRACT_VERSION` |
| `docs/contracts/tools.md` | `NodeImport` 的 `url` / `text` 标 `sensitive`；版本 3.48.0，同步 `tools/envelope.rs` 常量与 `boundary_tests.rs` 字面量 |
| `src-tauri/src/store/migrations/001_init.sql` | 两张新表；`SCHEMA_VERSION` 7 |
| `src-tauri/src/nodes.rs` | url 来源的 `source_key` 改为不含 name（与订阅共用） |
| `src-tauri/src/tools/services.rs` | `add_parsed_nodes_on` 按来源选择键公式；URL 导入与订阅共用 |
| 代码 | `store/subscriptions.rs`、订阅刷新引擎、`agent/commands.rs` 7 条命令、`lib.rs` 注册 |

---

## 9. 验收矩阵

| # | 场景 | 期望 |
|---|---|---|
| 1 | 新建订阅，首次导入 12 个节点 | 订阅详情 12 个；节点来源 url；并入全局配置；当前节点保持为空（不自动选择） |
| 2 | 非 HTTPS 地址 | `INVALID_ARGUMENT / insecure_url`，不落库 |
| 3 | 订阅地址 404 / 离线 | 创建失败不落库；已有订阅刷新返回 `offline`，节点不变 |
| 4 | 远端删 1 个、加 1 个 | `added=1, removed=1`，节点集合同步 |
| 5 | 远端改名，用户没改过 | 本地名跟随，`renamed=1`，node_id 不变 |
| 6 | 远端改名，用户改过 | 本地名保留 |
| 7 | 同一节点属于两个订阅 | 只一行节点；A 刷新不删 B 的节点 |
| 8 | 当前节点被远端删除 | 回落并返回 `current_node_changed`，发 `config-changed(updated)` |
| 9 | 删除订阅 | 独有节点删除、关联删除、`subscription:<id>:url` 密钥删除 |
| 10 | 同一节点属于两个订阅，删其中一个 | 节点保留，只解除被删订阅的关联 |
| 10a | 对订阅关联节点调用 `node_remove` | `PRECONDITION_FAILED / node_in_subscription`，不删节点 |
| 11 | 并发刷新同一订阅 | 第二个 `CONFLICT / refresh_in_progress` |
| 12 | `secrets.enc` 丢失 | `invalid / secret_unavailable`，节点不变 |
| 13 | AI 调 `NodeImport` 带订阅 URL | `args_json` 与预览为 `***` |
| 14 | 刷新成功但内容未变（ETag / 哈希） | `state=unchanged`，节点不动 |
| 15 | `subscription_get` 传不存在的 id | `NOT_FOUND / subscription_not_found` |
| 16 | 新建订阅省略 `name` | 默认名称为 URL host |
| 17 | 历史孤儿 url 节点与新建订阅同 endpoint | 建立关联，不新建节点行 |
| 18 | 停用订阅后手动刷新 | 允许，返回正常结果；定时任务跳过 |
| 19 | 两个订阅同 endpoint、不同密码 | 只一行节点；首次采纳不覆盖已有密码，建立关联后最近成功更新的订阅密码生效 |
| 20 | 删除订阅 | `subscription:<id>:url` 与独有节点密码从 `secrets.enc` 清除 |
| 21 | 启停订阅 | 只改 `enabled`，节点与当前节点不变 |
| 22 | 刷新后节点顺序 | 订阅内按 `position` 保存并返回 |
| 23 | 同一订阅内重复 endpoint | 首个胜出，其余跳过并记 warn，`added` 不重复计数 |
| 24 | 订阅地址含 userinfo | `INVALID_ARGUMENT / invalid_url`，不落库 |
| 25 | 仅调整节点顺序，内容不变 | `state=unchanged`（哈希按规范化排序，不受顺序影响） |
| 26 | 只改密码 | `state=updated`，node_id 不变，密码更新 |
| 27 | 刷新删掉当前节点且正在连接 | 不停运行时，回落到剩余第一个，下一次连接生效 |
| 28 | 数据事务失败 | 新写节点密码被清理，失败记录为 `invalid / local_write` |

---

## 10. 已定与留给 1b 的事项

已定（2026-11-30，Mira 评审）：

1. `last_result` / `last_reason` 保留 `timeout` 与 `offline` 两档：超时与不可达对用户是不同动作。
2. `subscription_update` 只允许改名；改地址 = 删除后重建。
3. 停用订阅允许手动刷新，只影响定时任务。
4. `node-list-changed` 新增三个 reason（`subscription_created` / `refreshed` / `deleted`）。

留给 1b：

5. 删除订阅的二次确认形态（固定连带删除独有节点，需明确告知会影响哪些节点）。
