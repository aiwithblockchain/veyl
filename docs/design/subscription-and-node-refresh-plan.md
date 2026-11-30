# 订阅实体化与节点更新计划

> 日期：2026-11-30
> 状态：阶段 1（1a / 1b / 1c）已完成；阶段 2 进行中（用户恢复监督后继续，Mira 设计评审已回收并按结论修订）
> 决策：先做订阅实体化；`CatalogRefresh` / `DefaultProfileStatus` 的改造延后到阶段 3

---

## 0. 当前任务状态（2026-11-30）

### 已完成

- **AI 工具去 `config_id`**：8 个工具入参移除，契约 `tools.md` 3.45.0；已提交 `a5cc119`。
- **剩余工具梳理**：VpnDisconnect、MyServerFailure、DefaultProfileStatus、DiagRun、RouteSetMode、RouteGet、NetRepair、NodeProbe、JobGet 的口径修复；契约 `tools.md` 3.47.0；已提交 `e4d7a28` / `31d7aff`，并推送（main 到 `465c55b`）。
- **订阅 1a（数据 / 引擎 / 命令 / 契约）**：`subscriptions` / `subscription_nodes`、刷新引擎与 `node_remove` 守卫、7 条命令、事件 2.29.0、tools 3.48.0；提交 `6b6c535`，修复 `1e66452`；契约 `commands.md` 2.100.0 于 `b7e2998`。
- **订阅 1b（管理 UI）**：自定义节点内的订阅 / 手动分组、编辑与删除、去掉一次性链接导入、测速与搜索并入订阅节点；提交 `b6a6a91`；e2e 用例 E2-07–E2-16 于 `9e0bece`。
- **订阅 1c（定时刷新）**：接进后台刷新循环，独立任务、0 档只手动、与手动刷新共用 in-flight；提交 `819eef0`。
- 过滤 `community_nodes` 后 `cargo test --lib`：1458 通过、0 失败（1c 落地后）；此前 1b 的 `npm test` 1712 全过、typecheck 干净。

### 未完成 / 待办

- 全量 `cargo test --lib` 仍会被并行批次的 `community_nodes` 两个用例死锁卡住（互相等 `Store::conn` 的锁），与本线改动无关。
- 阶段 1 双评审留下的 P2（非阻塞）：坏行计数、短列表整组删除阈值、只支持 Shadowsocks 的界面引导、SCHEMA 7 重建的升级提示、定时运行 K 条订阅的事件放大（已有 350ms 去抖缓解）等。
- 本计划阶段 2–3。

### 0.1 阶段 2 暂停点（2026-11-30，用户要求暂停监督）

**用户已拍板**：托管节点收进后端调度；阶段 2 的分工如下，**尚未开始实现、未写任何文件**。

已定的设计口径（来自 Evan 的方案与 PM 的四个拍板）：

1. 四类来源（托管 / 试用 / 公共免费 / 订阅）由同一个后台循环调度，同一全局间隔 + 每类开关；公共免费沿用同意状态，不新增开关。
2. 手动「立即同步」= 新命令 `node_refresh_all`：顺序固定 托管 → 试用 → 公共免费 → 订阅，类间串行、类内独立；订阅 N 条按条独立。
3. 逐类进度 = 新事件 `node-refresh-progress`（started / finished，`run_id` + `trigger`），手动与定时都发；定时运行也可见。
4. **0 档统一为「只手动」**：四类含启动检查都不自动跑；§7.29 旧措辞一并改。
5. 手动遵守每类开关与硬前置：未登录 / 试用过期 / 未同意 → `skipped`，不报错。
6. 托管持久化 `node_refresh_servers_checked_at`；`progress(finished, source=servers)` 后前端重拉服务器列表。
7. 错误口径：401 → `auth_required`、403 吊销 → `PERMISSION_DENIED`、网络 → `provider_unavailable` / `TIMEOUT`、**5xx → `provider_unavailable`（可重试，不是 INTERNAL）**。
8. 契约目标版本：commands **2.101.0**（新命令与设置键）、events **2.30.0**（新事件），`runtime/manager.rs` 与前端常量同步。

**分工**

| 角色 | 任务 | 边界 |
|---|---|---|
| Evan | 后端：统一循环、托管迁入、匿名设备注册闸门（请求前后各查登录态）、四类失败隔离、日志汇总 | `src-tauri/src/`（lib.rs / agent/commands.rs / 新 refresh 模块 / store/settings）；旧单类命令保留 |
| Wen | `docs/design/node-refresh-unified.md` 新建 + commands.md 2.101.0 + events.md 2.30.0 + 设置键与 §7.29 措辞 | 只写文档，不改实现 |
| Ivo | 设置页：间隔 + 四个来源开关（置灰规则）、「立即同步」逐类状态与总结、托管完成后重拉列表；移除 `useServerSync` 前端定时器 | `src/components/Settings.tsx`、`src/i18n/*`、`styles/app.css`、`src/myservers/useServerSync.ts` |
| Mira | 设计评审：0 档语义、开关×前置组合矩阵、进度事件是否够、重复点击/与定时撞车 | 只评审 |
| Raul | 实现评审：契约/实现一致、并发闸门、日志无敏感信息 | 实现完成后 |

**当前进度（2026-11-30，用户恢复监督后继续）**：Mira 设计评审已回收（详见下），PM 已按结论定稿全部口径；Wen 正在改设计文档与契约（commands 2.101.0 / events 2.30.0），Evan 同步按结论修订实现；Ivo 待契约更新后开工。工作区产物仍**未提交**，测试未跑。

- Wen：已写 `docs/design/node-refresh-unified.md`（新，未跟踪），并改了 `docs/contracts/commands.md`（2.101.0）、`events.md`（2.30.0）、`routing.md`、`data-model.md` 与契约检查器。
- Evan：已实现 `src-tauri/src/node_refresh.rs`（新，未跟踪）、`agent/commands.rs` 的 `node_refresh_all`、`lib.rs` 循环收敛（删除 `first` 与 5 分钟启动延迟）、`community_nodes::last_checked_at`、`store/subscriptions::distinct_node_count`。
- Ivo：前端未开始；Mira：设计评审**已回收**（无 P0 架构问题；要求先定三处口径再进实现：公共免费是否真的不新增开关、开关与 `checked_at` 缺命令级契约、账号代次与错误分档；另有 9 条 P1、11 条 P2，明细在 Mira 会话）；测试与提交均未做。
- Wen 已按 Evan 的更正在设计稿 §4.4.1 与 commands §7.40 重写托管错误口径（5xx/网络 → `UPSTREAM_ERROR / provider_unavailable` 可重试归 offline；401 → `auth_required`；403 → `device_revoked/account_blocked`；只有上游自报 INTERNAL 才归 INTERNAL）。

**恢复后待决**：
1. Mira 的三处口径（公共免费开关形态、设置键/`checked_at` 的命令级契约、账号代次与错误分档）——先补契约再让 Ivo 动手，否则前后端会各写一套。
2. 聚合入口的种子类：**用户已直接回复「补上合并」**，Evan 据此在工作区补了 `merge_after_refresh`（`seed.rs` 新增可复用实现，`node_refresh.rs` 手动种子类在 updated/unchanged 后并入，定时路径不并入）——未提交、未评审。恢复后按实现评审结论处理。
3. 过渡期前端 `useServerSync` 定时器仍在，会与后端循环撞车（表现为 `skipped/in_flight`），前端撤掉后消失；启动时两边各同步一次同理。Ivo 实现时一并移除。
4. 评审顺序：Raul 评审 Evan 的现有实现（Mira 的设计评审已回收，见上）；随后 Ivo 按补全后的契约实现前端；最后用户跑 `cargo test` / `npm test`，PM 提交。

**恢复后的第一步**：先定 Mira 提出的三处口径并补进契约（Wen），同时拍板种子 `merge_after_refresh`；然后 Raul 评审 Evan 的现有实现、Ivo 按契约做前端；最后用户跑 `cargo test` / `npm test`，PM 提交。（Wen 与 Evan 的产物已在工作区，见上。）

### 当前已定的产品方向

- 节点来源共四类：**托管（owned）**、**Veyl 试用（seed）**、**URL 订阅（url）**、**公共免费（community）**；手动（manual）不算自动更新来源。
- 先做订阅实体化 + 手动更新 + 定时更新 + 订阅页（阶段 1）。
- 再统一设置里的「节点配置同步」：支持四类来源，手动更新时逐类显示状态动画（阶段 2）。
- 最后再决定 `CatalogRefresh` / `DefaultProfileStatus` 的实现范围（阶段 3）。

---

## 1. 现状盘点

| 来源 | 现在怎么来 | 现在怎么更新 | 缺口 |
|---|---|---|---|
| 托管 `owned` | 控制面 `my_server_sync` 写入本地节点行 | 前端 `useServerSync` 按「节点配置同步」间隔调 `my_server_sync` | 没有后端统一调度；本地有 `last_synced_at`，但 AI 可见的 `MyServers` 不返回 |
| Veyl 试用 `seed` | 随包 / 内置种子源，`CatalogRefresh` 或后台循环刷新 | 后台循环按同一间隔 + 试用闸门 | 无 |
| URL 订阅 `url` | `NodeImport` 一次性导入，**URL 不落库**；导入只增不删 | **没有更新机制** | 无订阅实体、无更新语义、无 UI、无定时 |
| 公共免费 `community` | 用户点「已知晓」后，`community_nodes_refresh` 整组替换 | 后台循环按同意状态 + 同一间隔 | 并行批次开发中，尚未落库 |
| 手动 `manual` | 用户逐项填写 | 不需要自动更新 | — |

### 1.1 当前界面事实（2026-11-30 核对代码）

节点列表按**来源三分**：`我的服务器`（`owned`）/ `自定义节点`（`url` + `manual`）/ `免费节点`（`seed` + `community`）。

- **订阅不是独立入口，是「自定义节点」的一部分**，与手动节点同组；
- 订阅目前只通过 `NodeImportDialog` 的 URL 模式**一次性导入**，没有订阅实体、没有列表、没有「更新订阅」按钮；
- 订阅节点只能改名，连接参数锁定；移除文案里已经预留了「下次刷新订阅还会出现」的说法，但实现不存在；
- 数据库没有 `subscriptions` 表，也没有 `nodes.subscription_id`。

所以本计划不再新建「订阅页」destination，而是把订阅管理放进**自定义节点**组内。

### 1.2 阶段 1 前置安全修复（P0）

`NodeImport` 的 `url` 与 `text` 目前在 schema 里没有标 `sensitive`，AI 调用时订阅地址（通常直接含节点密码）会明文落进 `tool_calls.args_json`。阶段 1 开工前先把这两个字段标为 `sensitive: true`，让审计与 `args_preview` 打码；这是既有问题，不是订阅改造引入的，但订阅实体化会放大它。

两个直接结论：

1. **订阅不能直接塞进 `CatalogRefresh`**：工具手里没有可刷新的对象（URL 没存），而且「只增不删」的导入语义不等于「更新订阅」。
2. **后台循环目前只跑 seed + community**；托管由前端 hook 驱动，订阅完全缺席。要统一四类，调度必须收口到后端。

---

## 2. 阶段 1：订阅实体化（最硬的一块）

### 2.1 目标

把「一个订阅地址」变成可持续管理的实体：能新增、手动更新、定时更新、看状态；更新是**整组替换**而不是重复导入。

### 2.2 非目标（本阶段不做）

- 不做 AI 工具（读取或触发订阅更新都留到阶段 3 之后）。
- 不做订阅分享、导出、多设备同步。
- 不改托管节点的同步通道（仍走控制面 `my_server_sync`）。
- 不做「订阅内挑选节点」；订阅导入的节点整体属于该订阅。

### 2.3 数据模型（草案，待架构评审）

新增 `subscriptions` 表（名字可改）：

```sql
id            TEXT PRIMARY KEY          -- sub_xxx
name          TEXT NOT NULL             -- 默认取订阅地址的域名或用户改名
url_ref       TEXT NOT NULL             -- 指向 secrets.enc 的引用，明文 URL 不落普通表
enabled       INTEGER NOT NULL DEFAULT 1
etag          TEXT
last_checked_at INTEGER                 -- 最近一次尝试时间
last_success_at INTEGER                 -- 最近一次成功时间
last_result   TEXT                      -- updated / unchanged / offline / invalid
last_error    TEXT
created_at    INTEGER NOT NULL
updated_at    INTEGER NOT NULL
```

节点关联必须用**关联表**，不能用 `nodes.subscription_id`：

```sql
subscription_nodes(
  subscription_id TEXT NOT NULL,
  node_id         TEXT NOT NULL,
  remote_key      TEXT NOT NULL,   -- hash(server, port, method)，订阅内稳定身份
  remote_name     TEXT,            -- 订阅里的原始名称，用于改名时保留本地名
  PRIMARY KEY (subscription_id, node_id)
)
```

原因：所有订阅共用 `source = "url"`，而 `nodes` 上有全局唯一索引 `(source, source_key)`（`001_init.sql`），同一节点只能有一行。若把 `subscription_id` 放在节点行上，A 订阅的整组替换会误删 B 订阅仍在列的节点，B 下一轮再补回，来回抖动并丢改名。关联表允许一个节点属于多个订阅；替换时只删「不再被任何订阅引用」的行。

**订阅内匹配键**：不能用现有 `source_key`——它是 `sha256(name, server, port, method)`（`nodes.rs`），服务商改名就会被当成新节点，旧行被删、改名、当前节点与凭据引用一起丢。订阅内按 `(server, port, method)` 匹配并保存 `remote_key` / `remote_name`。

**迁移代价**：新增表要 bump `SCHEMA_VERSION`；本地库版本不符会整库重建（`migrations.rs` 的「发布前不做增量迁移」），本地配置、聊天与审计会清空。这是既有策略，阶段 1 前需产品确认接受。

**安全**：订阅 URL 常含节点密码，必须走 `secrets.enc`；日志、事件、工具返回值、UI 错误文案都不出现完整 URL。

### 2.4 更新语义（必须逐条定死）

1. **整组替换**：成功拉到 N 个节点时，以该订阅的最新集合为准。
2. **保留用户改名**：订阅内按 `(server, port, method)` 匹配旧行；名称以本地改过的值为准，连接参数以订阅为准。远端改名只更新 `remote_name`，不替换本地名称。
3. **当前节点被删**：若当前节点属于该订阅且新集合里没有它，按现有回落规则替换——全局配置剩余节点里的第一个（激活配置优先），与公开免费节点同一条 `reconcile_current`；没有剩余节点时置空。替换结果要告诉用户。
4. **离线 / 解析失败**：保留旧节点，只记录失败；不清空、不删节点。
5. **部分坏行**：能解析的照常更新，坏行计数；整段无可解析节点才按失败处理。
6. **重复节点**：同一节点出现在两个订阅里时共用一行节点、在 `subscription_nodes` 里有多条关联；任一方仍引用就不能删。手动节点与订阅节点仍然各占一行（来源不同），沿用 `NodeImport` 的判重口径。
7. **更新期间正在连接**：只更新库，不重建运行配置；下一次连接生效。是否触发热重建需单独评审（与 `node_attach` 的既有规则对齐）。
8. **订阅改名**：只改 `subscriptions.name`，不影响节点与关联。
9. **删除订阅**：一律连带删除只属于该订阅的节点（没有「是否同时移除」的选项）；仍被其他订阅引用的节点保留、只解除关联。若当前节点被移除，按第 3 条替换。
10. **停用订阅**：定时刷新跳过，不删已有节点；**手动「立即更新」仍允许**，只影响定时任务。
11. **`url_ref` 解不开**（`secrets.enc` 丢失或密钥变化）：该订阅置 `invalid`，不联网、不删节点；界面显示「上次更新失败」与原因。没有「重新填写地址」的入口，改地址 = 删除后重建（1a §3.4）。
12. **孤儿 url 行**（历史导入、没有订阅关联的 `source = "url"` 节点）：保持现状，不自动归属任何订阅；用户新建订阅后按 `(server, port, method)` 命中则建立关联。

### 2.5 UI：自定义节点内的订阅管理

订阅属于「自定义节点」，不新增 activity bar destination。

- 自定义节点组内分两类展示：**手动节点**（逐条，可逐个编辑/删除）与**订阅节点**（按订阅分组）；
- **订阅节点不提供逐个删除**：删除只能通过「删除订阅」（连带删除独有节点）或「更新订阅」完成；后端 `node_remove` 也会拒绝有订阅关联的节点；
- 组头提供「管理订阅」入口，列出：订阅名称、节点数、上次更新时间、状态（正常 / 离线 / 解析失败）、启用开关（**1b 实际实现**：组头是「添加订阅」，每条订阅用自己的 `⋯` 菜单做改名 / 启停 / 删除，没有单独的「管理订阅」列表；见 `b6a6a91`）；
- 新增订阅：粘贴 HTTPS 地址 → 解析预览 → 保存并首次导入；
- 单条操作：立即更新、改名、启用/停用、删除订阅；
- 订阅下的节点仍按现有规则显示「自定义」，不新增来源标签；订阅只作为分组与管理单位。

待定（设计阶段定）：手动与订阅是同一列表用分段/筛选区分，还是两个子分组；订阅节点在当前「自定义」列表里的排序与折叠方式。

### 2.6 定时更新

- 沿用现有 `server_sync_interval_minutes`（后端循环已经在读它），阶段 1 不新增间隔设置。
- 每个订阅**独立任务**：单独超时、单独失败、互不影响；同一订阅同时只允许一个刷新在跑（手动与定时共用 in-flight 标记）。
- 手动「立即更新」与后台定时共用同一实现，避免两套语义。

### 2.7 验收

- 新增订阅后节点进入全局配置，并在「自定义节点」组内按订阅分组显示。
- 订阅端删掉一个节点 → 更新后本地消失（前提是没有其他订阅仍引用它）；改名保留。
- 订阅端给节点改名 → 本地名称不变，连接参数更新。
- 断网更新 → 报离线、节点不动。
- 订阅 URL 不出现在日志、事件、错误文案。
- 当前节点属于被删节点时，替换结果可见且不会断线（未连接）或按既定规则处理（已连接）。

---

## 3. 阶段 2：设置里的统一更新任务 + 手动动画

前置：阶段 1 的订阅实体已落库。

### 3.1 目标

把设置里的「节点配置同步」升级为**四类来源的统一更新任务**：

| 来源 | 更新动作 | 前置条件 | 失败语义 |
|---|---|---|---|
| 托管 `owned` | `my_server_sync` | 已登录 | 控制面不可达 → 保留现状 |
| Veyl 试用 `seed` | 种子刷新 | 试用未过期 | 到期 → 跳过并说明 |
| URL 订阅 `url` | 逐个订阅刷新 | 至少一个启用的订阅 | 单条失败不影响其他 |
| 公共免费 `community` | 公共节点刷新 | 用户已同意 | 未同意 → 跳过，不代开 |

### 3.2 设置项形态（待定）

- 一个全局间隔（沿用现在的 0/120/240/360/600/1440），加每类来源的启用开关；
- 或每类来源各自一个间隔。

推荐：**一个全局间隔 + 每类开关**，减少设置复杂度；某类不需要就关掉。

### 3.3 手动更新动画

点「立即同步」后：

1. 按固定顺序逐类执行（建议：托管 → 试用 → 订阅 → 公共免费）；
2. 每类一行状态：等待 → 进行中（转圈）→ 成功（节点数 / 更新数）/ 跳过（原因）/ 失败（原因）；
3. 全部完成后给一句总结，例如「4 类已更新，公共免费节点未开启，已跳过」；
4. 动画只是进度呈现，不阻塞用户离开页面；失败不自动重试。

待定：内联在设置行下方，还是弹层。推荐内联，保持设置页的轻量。

### 3.4 验收

- 四类都开启时，手动更新逐类显示状态，最后给总结。
- 某类前置条件不满足时显示「跳过 + 原因」，不是失败。
- 自动更新与手动更新走同一实现。
- 更新期间连接不受影响（只写库）。

---

## 4. 阶段 3：CatalogRefresh / DefaultProfileStatus 的范围

前置：阶段 1–2 稳定。方案见此前讨论，暂定：

- `CatalogRefresh` 增加 `source`：`veyl`（默认）/ `community`；只刷新公开目录，**不碰订阅与托管**。
- `DefaultProfileStatus` 增加公共免费状态读取：是否开启、节点数、上次更新时间；仍为 `ReadOnly`。
- 未同意时刷新返回 `PRECONDITION_FAILED / consent_required`，AI 不能代开。
- 契约 `tools.md` 与 `commands.md` 矩阵同步。

**是否把订阅、托管也暴露给 AI，本阶段再拍板，不在阶段 1–2 预设。**

---

## 5. 分工与节奏

| 阶段 | 设计 | 实现 | 评审 | 集成 |
|---|---|---|---|---|
| 1a 订阅数据与引擎 | 架构 + 本文件补充 | 后端：Store / 订阅刷新引擎 / 命令 / 契约 | 独立评审（Mira / Vera） | PM 跑门禁、提交推送 |
| 1b 订阅 UI | 交互设计 | 前端：自定义节点组内的订阅管理 | 独立评审 | PM |
| 1c 定时更新 | 沿用 1a 设计 | 后端调度 + 手动/定时共用引擎 | 独立评审 | PM |
| 2 统一更新 + 动画 | 交互设计 | 后端调度 + 设置 UI | 独立评审 | PM |
| 3 工具范围 | PM + 架构 | 工具层 | 独立评审 | PM |

阶段 1 的依赖顺序：**契约 → 1a → 1b / 1c**。1b 与 1c 可以在 1a 完成后并行，但 1c 必须复用 1a 的引擎与 in-flight 标记。

### 5.1 阶段 1a 的契约清单

- `commands.md`：新增订阅命令（列表 / 新增 / 更新 / 改名 / 启用停用 / 删除）进命令总表与 §15.5 矩阵；
- `data-model.md`：`subscriptions`、`subscription_nodes`、`SCHEMA_VERSION`；
- `events.md`：`node-list-changed` 新 reason（是否新增 `subscription_refreshed` 还是复用 `url_import`，评审定）与事件版本；
- `tools.md`：阶段 1 不新增 AI 工具，但若订阅状态进入 `ConfigDetail` 的节点来源，需同步来源中文（`url`→订阅保持不变）；
- 工具审计安全修复：`NodeImport` 的 `url` / `text` 标 `sensitive`。

协作约束：

- 全部在 main，不建分支；子会话不 commit，PM 集成。
- 一个文件一个写者；先落契约/设计，再派实现。
- `cargo test` 由用户执行；PM 只跑静态契约检查。
- 派活复用现有会话，不新开任务型会话。

**分工（2026-11-30 确认）**：阶段 1a 实现 → Evan · 高级开发；1a 评审 → Raul · 独立评审。阶段拆分共 3 个交付阶段（1 再分 1a/1b/1c），已与产品确认。

---

## 6. 待拍板的决策

1. ~~**本地库清空是否接受**~~ **已拍板（2026-11-30）：接受重建**。新增订阅表按现行「发布前不做增量迁移」策略 bump `SCHEMA_VERSION`，旧库整库重建；发布后必须改成真正的增量迁移。
2. 当前节点被订阅删掉时的替换顺序（同订阅第一个 → 其他来源 → 置空）。
3. 设置里是一个全局间隔 + 每类开关，还是每类独立间隔？
4. 手动更新动画：内联还是弹层？
5. 订阅更新是否触发热重建（已连接时）。
6. 阶段 2 是否把托管也收进后端调度（目前由前端 hook 驱动）。
7. 停用订阅时，手动「立即更新」是否仍允许执行。

已定：节点关联用 `subscription_nodes` 关联表；订阅内按 `(server, port, method)` 匹配，不用含 name 的 `source_key`。

---

## 7. 依赖与风险

- **依赖并行批次**：公共免费节点（`community_nodes`）与其契约 2.98.0 尚未落库；阶段 1 的订阅实现不依赖它，但阶段 2 的统一更新依赖。
- **安全风险**：订阅 URL 含凭据，存储与日志必须按 `aivpn-secrets-policy` 处理；`NodeImport` 的 `url` / `text` 当前未打码，阶段 1 前必须修。
- **语义风险**：订阅更新从「只增」变成「整组替换」，必须防止误删仍被其他订阅引用的节点；靠 `subscription_nodes` 关联与 `remote_key` 匹配，不能在节点行上放 `subscription_id`。
- **迁移风险**：bump schema 会清空本地库；发布后必须改成真正的增量迁移，不能沿用「重建」策略。
- **调度风险**：四类更新共用间隔后，任何一类慢或卡住不能拖垮其他类；逐类超时、失败隔离、单订阅 in-flight。

---

## 8. 评审记录

- **Mira（2026-11-30，b051751）**：P0 三条（关联表、匹配键不能含 name、审计泄露）、P1 三条（迁移清库、契约清单、漏状态）、P2 四条（间隔复用、独立任务、标签矛盾、阶段切分）。已并入本文：§1.2、§2.3、§2.4、§2.6、§2.7、§5、§5.1、§6。
