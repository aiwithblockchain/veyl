# 订阅 1a 契约草案（数据 + 命令 + 事件）

> 日期：2026-11-30
> 状态：草案，待 Mira / 架构评审后并入 `commands.md` / `data-model.md` / `events.md`
> 上游：`docs/design/subscription-and-node-refresh-plan.md`（b051751，评审修订 `41c48ad`）
> 范围：阶段 1a——订阅数据模型、刷新引擎、Host 命令、事件与契约；**不含 UI（1b）与定时调度（1c）**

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
  created_at      INTEGER NOT NULL,
  updated_at      INTEGER NOT NULL
);
```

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

`source = "url"` 的 `source_key` 改为 `sha256(server \x1f port \x1f method)`，**不含名称**。

- `node_id = nod_ + sha256(source \x1f source_key)` 前 16 位，因此远端改名不会换 id；
- 与 community 的「不含名称」口径一致；seed / manual / owned 的键不变；
- 现库按既定策略整库重建，不保留旧 url 行，无需兼容旧键（已拍板 2026-11-30）。

### 2.4 schema 版本

`SCHEMA_VERSION` 6 → **7**。新增两张表；`nodes` 无 DDL 变更，仅 `source_key` 计算口径改变。

### 2.5 `last_result` / `last_reason`

| `last_result` | 含义 | `last_reason` 取值 |
|---|---|---|
| `never` | 从未尝试 | `null` |
| `updated` | 刷新成功且有变化 | `null` |
| `unchanged` | 刷新成功但内容没变（ETag 或内容哈希一致） | `null` |
| `offline` | 拉取失败，沿用旧节点 | `offline` / `timeout` / `fetch_failed` |
| `invalid` | 地址不可用或内容不可解析，沿用旧节点 | `secret_unavailable` / `insecure_url` / `invalid_content` / `not_subscription` |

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
2. 拉取并解析；失败**不落库**，返回 `UPSTREAM_ERROR / fetch_failed`、`TIMEOUT` 或 `INVALID_ARGUMENT / invalid_content | not_subscription`；
3. 创建订阅、节点与关联，全部在一个事务里；节点并入全局配置；
4. 返回 `SubscriptionDetail`。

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
  reason: string | null;              // offline / timeout / fetch_failed / invalid_content / not_subscription / secret_unavailable
};
```

- **失败以返回值表达，不报错**：拉取失败、内容无效时返回 `state = offline | invalid`，节点保持原样，只有「订阅不存在」「凭据不可用」「正在刷新」是错误；
- 同一订阅同时只允许一个刷新：第二个请求 → `CONFLICT / refresh_in_progress`，`retryable = true`；
- 只写库，不重建运行配置；
- 成功后更新 `last_*`、`etag`，并按 §4 的语义更新节点。

### 3.7 `subscription_delete`

```json
{ "subscriptionId": "sub_...", "removeNodes": true }
```

```ts
type SubscriptionDeleteData = {
  removed_nodes: number;              // 实际删掉的节点行
  kept_nodes: number;                 // 仍被其他订阅引用、只解除关联的节点
  current_node_changed: boolean;
  replacement_node_name: string | null;
};
```

- `removeNodes = false`：只删订阅与关联；节点留在节点池（保持 `source = "url"`，无订阅归属）；
- `removeNodes = true`：删除只属于该订阅的节点；仍被其他订阅引用的节点只解除关联；
- 当前节点被删时按 §4.4 替换；
- 返回后发事件（§6）。

---

## 4. 刷新引擎语义

### 4.1 拉取

- 请求带 `If-None-Match: etag`；304 → `unchanged`，不动节点；
- 200 且内容哈希与上次一致 → `unchanged`；
- 解析支持与 `NodeImport` URL 相同（base64 ss、明文 ss、Clash `proxies`、sing-box `outbounds`）。

### 4.2 匹配

订阅内按 `remote_key = sha256(server \x1f port \x1f method)` 匹配；远端名称只写进 `remote_name`。

### 4.3 用户改名保留

- 新 `remote_name` 与旧 `remote_name` 相同 → 不改本地名；
- 不同：若 `node.name == 旧 remote_name`（用户没改过）→ 更新为新的 `remote_name`，计 `renamed`；否则保留本地名；
- 连接参数（端口/方法/密码）始终以订阅为准。

### 4.4 当前节点被删

按顺序回落：同订阅第一个可用节点 → 其他来源第一个可用节点 → `null`。回落结果写入 `current_node_id`，返回 `current_node_changed = true` 与 `replacement_node_name`；随后发 `config-changed(updated)`（与 community 回落同一口径）。

### 4.5 节点删除与共享

远端消失的节点：删除本订阅关联；若该节点仍被其他订阅引用，保留节点行；否则删除节点行与其 `secrets.enc` 条目。删除节点时一并清理所有配置的 `config_nodes` 关联。

### 4.6 事务

一次刷新 = 一个事务：解析结果确定后，节点新增/更新/删除/关联与 `subscriptions` 的 `last_*` 一起提交；任何一步失败整体回滚，`last_result` 记录失败但节点不变。

### 4.7 历史孤儿

没有订阅关联的 `source = "url"` 节点保持现状；新建订阅时若 `remote_key` 命中，则建立关联并纳入管理。

---

## 5. 定时（1c 预留，不在 1a 实现）

1. 每个启用的订阅一个独立任务，独立超时、独立失败；
2. 同一订阅与手动刷新共用 in-flight 标记；
3. 间隔沿用 `server_sync_interval_minutes`；`0` = 只手动；
4. 失败只更新 `last_*`，不影响其他订阅；
5. 停用订阅时定时跳过；手动是否允许刷新**待定**（建议允许，并在返回里标明 `enabled = false`）。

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

---

## 8. 契约落点清单

| 文件 | 变更 |
|---|---|
| `docs/contracts/data-model.md` | §3 `subscriptions` / `subscription_nodes` 两张表；`nodes.source_key` 对 url 的口径；`SCHEMA_VERSION` 7；文档版本 +1 |
| `docs/contracts/commands.md` | 7 条命令进总表与 §15.5 矩阵；错误码与 reason 登记；版本 +1 |
| `docs/contracts/events.md` | `subscription-changed`；`node-list-changed` 三个 reason；版本 +1 |
| `docs/contracts/tools.md` | `NodeImport` 的 `url` / `text` 标 `sensitive`；版本 +1 |
| `src-tauri/src/store/migrations/001_init.sql` | 两张新表；`SCHEMA_VERSION` 7 |
| 代码 | `store/subscriptions.rs`、`subscription` 刷新引擎、`agent/commands.rs` 7 条命令、`lib.rs` 注册 |

---

## 9. 验收矩阵

| # | 场景 | 期望 |
|---|---|---|
| 1 | 新建订阅，首次导入 12 个节点 | 订阅详情 12 个；节点来源 url；并入全局配置 |
| 2 | 非 HTTPS 地址 | `INVALID_ARGUMENT / insecure_url`，不落库 |
| 3 | 订阅地址 404 / 离线 | 创建失败不落库；已有订阅刷新返回 `offline`，节点不变 |
| 4 | 远端删 1 个、加 1 个 | `added=1, removed=1`，节点集合同步 |
| 5 | 远端改名，用户没改过 | 本地名跟随，`renamed=1`，node_id 不变 |
| 6 | 远端改名，用户改过 | 本地名保留 |
| 7 | 同一节点属于两个订阅 | 只一行节点；A 刷新不删 B 的节点 |
| 8 | 当前节点被远端删除 | 回落并返回 `current_node_changed`，发 `config-changed(updated)` |
| 9 | 删除订阅，`removeNodes=false` | 节点保留、关联删除 |
| 10 | 删除订阅，`removeNodes=true` | 只删独有节点；共享节点保留 |
| 11 | 并发刷新同一订阅 | 第二个 `CONFLICT / refresh_in_progress` |
| 12 | `secrets.enc` 丢失 | `invalid / secret_unavailable`，节点不变 |
| 13 | AI 调 `NodeImport` 带订阅 URL | `args_json` 与预览为 `***` |
| 14 | 刷新成功但内容未变（ETag / 哈希） | `state=unchanged`，节点不动 |

---

## 10. 待评审确认

1. `last_result` / `last_reason` 的枚举是否够用（需要区分 `timeout` 与 `offline` 吗）。
2. `subscription_update` 是否只允许改名；改地址用删除重建是否可接受。
3. 停用订阅时是否允许手动刷新（建议允许）。
4. `node-list-changed` 是否新增三个 reason，或复用 `url_import` + `subscription-changed`。
5. 删除订阅且 `removeNodes=true` 时，UI 是否还要二次确认（1b 决定）。
