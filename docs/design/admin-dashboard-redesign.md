# veyl-admin 后台管理器：按账号总览 UI/UX 重设计

> 日期：2026-12-31
> 范围：`cloudflare/admin`（`veyl-admin.ribencong.workers.dev`，Cloudflare Access 保护，Worker 服务端直出 HTML + 内嵌 `client.ts` 浏览器脚本）
> 状态：v1 已实现并同步（批次 A/B/C 已落地；见 §0–§7）。**2026-12-31 追加 v2 信息架构与视觉重设计（§8）：仅设计稿，未改 `cloudflare/admin/src` 与测试。** 用户真实页面反馈「非常混乱、非常不专业」后，v2 在保留 v1 功能与安全约束的前提下重做左侧导航、信息架构与视觉层级；静态原型见 `docs/design/admin-dashboard-v2-prototype.html`（自包含、无外部资源，仅演示）。
> 相关现有文档/文件：`cloudflare/admin/src/render.ts`、`client.ts`、`index.ts`、`cloud.ts`、`ticket.ts`、`cloudflare/admin/ui-tokens.md`、`wrangler.jsonc`，以及控制面结构 `cloudflare/control-plane/migrations/0001_schema.sql`、`0007_at_ready_settlement.sql`、`cloudflare/control-plane/src/index.ts` 中的目录与地区定义。
>
> **Cora 只读调研补充（2026-12-31）**：账号侧 `accounts.id/kind(email|device)/email/status(active|disabled)/merged_into/balance_cents(整数 USD 分)/created_at` 可只读拿到；当前页面只查询有未销毁服务器的账号，零节点账号目前约 6 个，本稿推荐**保留有节点账号为主列表，无节点账号放默认收起的折叠区/开关**，不混入主列表。节点侧可补 `servers.plan`（当前三档 `s-1vcpu-512mb-10gb` / `s-1vcpu-1gb` / `s-1vcpu-2gb`，可读档位为 `1 核 · 512 MB` / `1 核 · 1 GB` / `1 核 · 2 GB`，admin 无共享常量需小映射表）、`region`（`nyc1`/`sgp1` 等 slug 或中文名映射）、`created_at`、`daily_price_cents`（美分/天，真源，不猜价）、`node_port`（用户节点端口）与 `control_port`（agent 健康端口，通常 32100，**勿混用**）、`provider_id`、`ip`/`ipv6`；`name` 是用户可改的展示名，没有 hostname 列（DO droplet 名可由 sid 推导）。控制面无需改动。
>
> 设计检索依据（`ui-ux-pro-max` 实际查询结果）：
> - `ux`：`admin ops dashboard monitoring table cards hierarchy accessibility`、`data table card responsive overflow horizontal scroll`、`accordion disclosure expand collapse aria-expanded focus`；
> - `style`：`data-dense-dashboard`；
> - `product`：`admin ops monitoring dashboard incident triage` / `Status Page / Incident Management`；
> - `--design-system`：`Veyl Admin`（Variance 3 / Motion 2 / Density 6）返回 Minimalism & Swiss Style、深色科技配色与 Fira 字体，**不采用其中深色背景、外部字体和滚动入场效果**：沿用 `ui-tokens.md` 的浅色暖白、系统字体/等宽字体、无阴影、无品牌粉约束，只采纳其数据密集、清晰层级、键盘可达与异常可扫描原则。

---

## 0. 结论摘要

1. **页面从「一张超长表格」改为「账号总览卡片 + 节点列表」**：每个「环境 + 账号」是一张账号卡；账号身份、状态、余额、节点数与问题摘要常驻卡头，节点在桌面用表格呈现，窄屏由同一张表格 DOM 经 CSS 转为响应式行卡片。
2. **账号卡是扫描单位，节点是操作单位**：账号卡和节点都沿用现有问题的排序规则（问题优先、最严重问题降序、prod 优先、稳定排序），不改变「谁不正常先看谁」的主线。
3. **健康详情采用就地手风琴（inline disclosure）**，不是抽屉/弹层：点击「查看健康」在节点下方展开完整健康面板，按钮变为「收起健康」；**全页同一时间最多展开一个健康面板**（全局单开），按 Esc、点收起按钮、再点同一按钮或切到另一个节点都能折叠；新请求通过递增序号 + `AbortController` 取消旧请求，晚到的响应不写入页面。
4. **保留全部现有能力**：Cloudflare Access 邮箱与退出、prod/dev 两套数据、顶部问题横幅与计数、核对云上（`/cloud/count`、`/cloud/diff` 孤儿列表）、账号分组与问题优先排序、查看健康、`POST /ticket` 签只读票（1 小时、写审计、票只在内存和 Authorization 头里）、notes/错误态、无敏感数据输出。
5. **视觉继续沿用 `ui-tokens.md` 的色板和系统字体**，只扩展布局/间距/排版层级；**不做暗色主题**（理由见 §4.3），不引入图标库、图片、外部字体、渐变或阴影。
6. **数据字段已接入**：账号状态/余额、节点档位/地区、节点服务地址等已按 §5 读取并渲染；无节点账号折叠区、工具条筛选、健康手风琴均已实现（见 §1.5、§6.2）；仍留后续的事项见 §5.4。

---

## 1. 设计目标与信息架构

### 1.1 目标与非目标

**目标**

- 管理员打开页面后，能在第一屏回答四个问题：
  1. 现在有多少账号、多少节点，哪些节点/账号需要处理？
  2. 每个账号是谁（邮箱/账号 ID/状态），余额是多少（`$X.XX`）？
  3. 每个账号名下有哪些节点，地区、档位、地址、环境、状态、版本、证书、最后上报分别是什么？
  4. 某个节点具体哪里坏了？点开后能完整查看健康详情，且不把页面拉到失控。
- 让「问题优先」保持可见：顶部问题计数、问题账号排序和节点行内问题提示在视觉上形成一致的信号链。
- 用最少的技术面积完成：仍是单个 Worker、SSR、内嵌无构建脚本、无外部依赖。
- 键盘、读屏、窄屏、浅色/高对比度可读；无横向滚动（桌面宽表也应在最小桌面宽度内成立）。

**非目标（本轮不引入）**

- 不新增节点写操作、重启、销毁、改账户余额等动作；唯一写动作仍是签只读票。
- 不做实时轮询/WebSocket/推送；页面仍是打开时的快照，健康详情是点击时的即时读取。
- 不引入 React/Vue/构建链/图表库/外部 icon/woff2；不改 Cloudflare Access 门禁与 D1 绑定方式。
- 不展示账户登录历史、支付明细、密钥、JWT 原文；不新增财务操作。
- 不改变 `/cloud/count`、`/cloud/diff`、`/ticket` 的对外协议（除非后续单独立项）。

### 1.2 页面分区（自上而下）

```
┌────────────────────────────────────────────────────────────────────────┐
│ 顶栏：Veyl 运维                         已登录 ops@…  [退出]          │
├────────────────────────────────────────────────────────────────────────┤
│ 问题横幅：待处理 N 台 · 已删除 n · 失败 n · 证书 n · 失联 n · 无版本 n │
│            库内 prod P · dev D   [核对云上] [找差异]  状态/错误文案   │
├────────────────────────────────────────────────────────────────────────┤
│ 列表工具条：账号总览   环境 [全部|prod|dev]   仅看待处理 ☐   显示 N/M  │
├────────────────────────────────────────────────────────────────────────┤
│ 账号卡（问题优先排序）                                                  │
│  ┌──────────────────────────────────────────────────────────────────┐  │
│  │ 账号头：邮箱 / 设备账户  [prod] [active]  余额 $X.XX              │  │
│  │         账号 ID [复制]                                           │  │
│  │         3 台节点 · 1 台待处理（证书 1）                          │  │
│  ├──────────────────────────────────────────────────────────────────┤  │
│  │ 节点列表（桌面表格；窄屏同一 DOM 经 CSS 转为响应式卡片）          │  │
│  │ 节点 / 环境 / 状态 / 版本 / 地址 / 证书 / 最后上报 / [查看健康]   │  │
│  │ └─ 健康面板（仅当前展开节点，紧贴该节点下方 tr.health-row）       │  │
│  └──────────────────────────────────────────────────────────────────┘  │
│  ┌──────────────────────────────────────────────────────────────────┐  │
│  │ 下一张账号卡 …                                                    │  │
│  └──────────────────────────────────────────────────────────────────┘  │
├────────────────────────────────────────────────────────────────────────┤
│ 无节点账号（可折叠，默认收起）：N 个账号，仅显示账号头信息              │
├────────────────────────────────────────────────────────────────────────┤
│ notes / 读库失败说明（有才显示）                                       │
└────────────────────────────────────────────────────────────────────────┘
```

说明：

- **顶栏**保留现有 Access 身份显示与 `/cdn-cgi/access/logout` 退出链接，不把邮箱藏进菜单。
- **问题横幅**保留现有计数与云上对账控件，文案继续「写数字不说形容词」；横幅是页面唯一允许整条变色的区域（沿用 `ui-tokens.md` §8）。
- **列表工具条**只做本地过滤，不重新请求 Worker：
  - 环境分段按钮：`全部` / `prod` / `dev`（`aria-pressed`），只切换账号卡的显示；
  - `仅看待处理` 复选开关，只显示含问题节点的账号（无问题时保持禁用/隐藏亦可，默认关闭）；
  - 右侧显示「显示 X / Y 个账号」。
  - 过滤不改变顶部问题横幅的全局计数（首屏快照），避免把告警藏掉；工具条旁用一行小字说明「顶部统计为渲染时全量」。
- **账号卡**是主列表单位；**无节点账号**单独成区（`<details class="idle-accounts">`），默认折叠，避免大量零节点/历史设备账号淹没真正要看的账号。实际实现见 §1.5，查询只包含 `active` 且未合并、无名下未销毁节点的账号。
- **notes/错误态**保留在列表底部或账号列表上方（现有 `options.notes`），读库失败不能渲染成 `$0.00` 或 0 台假象。

### 1.3 账号分组与账号卡结构

每个账号分组键为 `${env}:${accountId ?? ""}`（按账号 ID 先 `trim`，空值为 `null`；prod 与 dev 同名账号绝不混组）。账号卡内结构如下：

1. **账号头（`<article class="account-card" data-env data-account-key data-attention aria-labelledby="account-title-{index}">` 内 `<header class="account-head">`）**
   - 第一行左：账号标题 `<h2 id="account-title-{index}">`（账号卡的 `aria-labelledby` 指向这个标题）：
     - `accounts.email` 非空 → 邮箱原文（转义）；
     - 否则 `accounts.kind === "device"` → `设备账户`；
     - 否则 `未知账户`；
     - 若账号行缺失（仅服务器行存在）标题仍按上述回退，并保留账号 ID。
   - 标题旁：环境 chip（`prod` 实底、`dev` 描边，沿用 token）、账号状态 chip（`active` 用 ok；`disabled` 用 neutral；`merged_into` 非空显示「已合并」，neutral，`title="并入 {merged_into}"`；未知原值 neutral；缺账号显示 `—` missing）。
   - 第二行左：`账号 ID`，等宽字体；仅当账号 ID 非空时显示 **复制账号 ID** 文本按钮（`class="btn btn-text copy-btn"`，`data-copy="{accountId}"`；事件委托调用 `navigator.clipboard.writeText` 写入账号 ID；成功临时显示「已复制」、失败显示「复制失败」，1.5 秒后还原「复制」，无 toast；不复制其他敏感字段，也不触发健康检查）。账号 ID 缺失显示 `—`（missing 色）。
   - 右侧：**余额块**：
     - 标签「余额」（meta），数值 `$X.XX`（20px/600、tabular-nums）；
     - 由 `balance_cents` 除以 100，保留两位小数，固定 USD：`$0.00`、`$3.00`、`$123.45`；`null`/读取失败显示 `—`（不能用 `$0.00` 冒充）。
     - 旁边/下一行：`N 台节点`；有问题时追加「`· M 台待处理（{最严重问题简称}）`」，并用最严重问题的文字/颜色（仅一个信号，避免整卡着色）。
   - 顶栏身份与退出保持顶部，不放进账号卡。
2. **节点列表**
   - 账号卡内是一张语义 `<table class="node-table">`（8 列，见 §1.4），带 `<caption class="sr-only">{账号标题} 的节点</caption>`；账号卡本身是 `<article>`，不嵌套全局大表。
   - 窄屏（<1024px）：**单套表格 DOM + CSS 响应式卡片**，不渲染第二套 `<article class="node-card">` 或 `<dl>`；`@media (max-width:1023px)` 下隐藏 `thead`，把 `.node-table` / `tbody` / `tr` / `td` 转为 block，每个 `tr.node-row` 成为一张卡片，单元格用 `td[data-label]` 的 `::before` 输出列标签；不出现横向滚动。
   - 健康面板始终挂在展开节点行之后的兄弟 `<tr class="health-row"><td colspan="8">…</td></tr>`（桌面与窄屏共用这一结构，见 §3.2）。
   - 账号卡内节点沿用 `sortServers` 排序（问题优先、最严重问题降序、prod 先于 dev、名称、id）。
3. **账号卡问题信号**
   - 账号有需要处理节点时，卡头状态摘要出现「待处理 M 台」；卡本身不整卡着色、不加左侧色条（遵守 `ui-tokens.md` §4/§7 对彩色面积的克制；失败行/失败节点才允许 `--surface-danger` 行背景）。
   - 排序继续 `groupServersByAccount` 的规则：`needsAttention` 优先 → `maxRank` 降序 → 标题/账号 ID → env prod 先于 dev → group key。

### 1.4 节点如何安排：字段、列与信息密度

**桌面表格列（≥1024px，8 列，表头带 `scope="col"`）**

| 列 | 内容 | 样式要点 |
|---|---|---|
| 节点 | 第一行：`servers.name`（500）；第二行 meta：节点 ID（mono、`--text-3`）、`plan` 可读档位、`region` 可读地区；失败时追加 `failure_code · failure_stage`（mono、`--text-3`） | 名称不截断；ID/档位/地区可折行；单元格 `min-width` 允许收缩 |
| 环境 | `prod` / `dev` chip | 沿用现有 chip；保留用户要求的节点 env 可见性 |
| 状态 | `stateChip(state)`；`provider_gone_at !== null` 时显示「云服务商已删除」（danger）；unknown state 显示原值 neutral | 失败行整行 `--surface-danger`；其他行不叠加彩色 |
| agent 版本 | `agent_version`（mono）；空/空白显示 `—`（missing 色） | `active` 且缺版本为 `no_version` 问题 |
| 地址 | **节点服务地址** `${ip}:${node_port}`（mono）；无 IPv4 但有 `ipv6` 时显示 `[ipv6]:node_port`；IPv6 另作次级行/元信息展示，不能当成缺失；`ip`/`ipv6` 都没有时 `—` | 这里用用户节点端口 `node_port`，**不是** `control_port`；两者语义不同，勿混用。`overflow-wrap:anywhere`；健康连接可用性另由 `ip + control_port` 决定（见健康章节） |
| 证书到期 (UTC) | `formatCertExpiry(cert_not_after, now)` 的日期 + 剩余天数/续期窗口/已到期 | tabular-nums；临近/过期仅染文字（danger/warn） |
| 最后上报 | `formatLastSeen(last_seen_at, now)`；缺失 `—` | tabular-nums；超 24h 的 active 节点按现有规则标 warn |
| 操作 | `查看健康` / `收起健康` 按钮；无 `ip` 或 `control_port` 时禁用并带 `title="没有 IP 或控制端口，连不上节点"` | 次按钮（**不再用主按钮样式**）；健康探测使用 `https://${ip}:${control_port}/mcp`，当前浏览器路径要求 IPv4 `ip` + `control_port`（IPv6-only 节点显示地址但健康入口保持禁用，待后续单独支持） |

**粗算宽度预算**：节点列 300–360px、环境 56px、状态 120px、版本 88px、地址 160px、证书 190px、最后上报 96px、操作 112px；合计约 1100–1180px，页面内容最大宽 1240px（padding 32）下可完整显示；1280 宽屏无需横向滚动。若某环境字体/数据超宽，则单元格内部换行优先，**不把表格变成横向滚动条**；窄于 1024px 直接切换为节点卡。

**窄屏响应式行（<1024px，实际实现）**

```
同一张 <table class="node-table">（不新增节点卡 DOM）
@media (max-width:1023px):
  thead 隐藏；table/tbody/tr/td 变 block
  tr.node-row → 卡片（padding 12px 16px，行间 1px --border；失败行 --surface-danger）
    ├ td.cell-node: 节点名 + 元信息（无 ::before 标签）
    ├ td[data-label="环境"]  → 左列 88px「环境」 右列值
    ├ td[data-label="状态"]  → 左列 88px「状态」 右列值
    ├ td[data-label="agent 版本"] / "节点服务地址" / "证书到期 (UTC)" / "最后上报"
    └ td.cell-action: 整宽按钮，44px 高（查看健康 / 收起健康）
  tr.health-row → block，padding 0 16px 12px；内部 .health-panel
```

每个字段单元格以 `grid-template-columns: 88px minmax(0, 1fr)` 展示，`td::before { content: attr(data-label) }` 从 `data-label` 取列名；节点与操作两格不显示前置标签。任何长字段（sha/error/地址）都 `overflow-wrap:anywhere`，不撑破卡片。健康面板仍是节点行后的 `tr.health-row`，不嵌入单元格内部。

**档位（`servers.plan`）可读化**

优先使用显式映射（与 `control-plane/src/index.ts` 的 `PLAN_SLUGS` 当前档位对齐）：

| 原始 slug | 可读档位 |
|---|---|
| `s-1vcpu-512mb-10gb` | `1 核 · 512 MB` |
| `s-1vcpu-1gb` | `1 核 · 1 GB` |
| `s-1vcpu-2gb` | `1 核 · 2 GB` |

> 上表与 Cora 只读调研结果一致：`servers.plan` 当前就是这三档；`s-1vcpu-512mb-10gb` 的展示档位按产品口径写「1 核 · 512 MB」（不再额外解析 slug 中的 `-10gb` 当磁盘卖点）。

规则：

- 命中映射时主文案显示可读档位，原始 slug 放 `title`（以及健康面板的节点元信息行，便于核对）；
- 未命中时不猜，直接显示原始 `plan`（mono），例如 `s-2vcpu-4gb`；
- admin 无共享常量，需在 `render.ts` 维护一张小映射表（不由控制面导出共享，避免跨 Worker 依赖）；如未来要读 `catalog_cache.plans[].label`，只能作为可选覆盖源，失败时回退到上面的显式表/原始 slug（见 §5 待核对项）。

**地区（`servers.region`）可读化**

- 复用控制面已有的 `REGION_NAMES_ZH` 映射表（`nyc1 → 纽约 1`、`sgp1 → 新加坡 1`、`lon1 → 伦敦 1` 等；以 `cloudflare/control-plane/src/index.ts` 当前表为准），显示为 `中文名 (slug)`；未收录显示原始 slug。
- 不猜测未知前缀；不把地区表放进外部资源。

### 1.5 过滤、排序与扫描效率

- 账号排序：保持 `groupServersByAccount` 现有优先级与稳定排序；不在客户端重新按余额或名称重排，避免 SSR 与过滤后顺序不一致。
- 节点行信号：
  - 问题节点由 `issuesOf` 判定，沿用 `gone > failed > cert > stale > no_version` 的严重度；
  - 每行最多一个彩色元素规则保留（失败行整行淡 danger 底；证书/失联只染对应文字；active 只染 ok chip）；
  - `provider_gone_at` 只贡献 `gone` 一条，不重复计失联。
- 工具条过滤（已实现，批次 B）：
  - 纯客户端显示筛选（隐藏不匹配账号卡，不改变 DOM 顺序）；`全部/prod/dev` 分段按钮（`#filter-all` / `#filter-prod` / `#filter-dev`，`data-filter-env` + `aria-pressed`）与 `#filter-attention` 复选框（`仅看待处理`，默认关闭）可组合；账号卡用 `hidden` 属性切换，`data-env` / `data-attention` 提供筛选依据；筛选状态不写入存储、不改变 URL（刷新回到全量）；
  - 计数 `#filter-count` 显示「显示 X / Y 个账号」；无匹配结果时 `#filter-empty` 显示「当前筛选下没有账号。」与 `#filter-clear`「清除筛选」按钮（重置为全部 + 取消仅看待处理，并把焦点移到「全部」按钮）；
  - 若当前展开的健康面板所在账号卡被筛掉，关闭面板（`closeActive(false)` 并取消 in-flight 请求）；未受影响的面板保持展开；无节点账号折叠区不参与筛选；
  - 顶部问题横幅与云上对账不随筛选变化（始终展示全量快照）。
- 空状态：
  - 全部无节点：显示「还没有在管节点。」（保留 notes 若有）；
  - 无节点账号区（已实现，批次 A）：`<details class="idle-accounts">` 默认收起，summary 显示「无在管节点账号 N 个」，展开后只显示账号摘要行（账号标题、环境 chip、状态 chip、账号 ID、余额），不显示节点表；查询条件为 `status = 'active' AND merged_into IS NULL AND NOT EXISTS (未销毁 servers)`，按环境（prod 在前）合并，按标题/ID 排序；不混入主列表。当前查询无 `LIMIT`，作为后续项记录在 §5.4。

---

## 2. 布局方案

### 2.1 桌面端（≥1024px，基准 1440 / 1280）

```
┌──────────────────────────────────────────────────────────────────────────────┐
│ main padding: 32px；内容 max-width: 1240px 居中                              │
│                                                                              │
│  Veyl 运维                                         已登录 ops@x.dev 退出    │
│  ──────────────────────────────────────────────────────────────────────────  │
│  待处理 3 台 · 已删除 1 · 失败 0 · 证书 1 · 失联 1 · 无版本 0   库内 prod 12 · dev 3  [核对云上] [找差异]  [状态] │
│  ──────────────────────────────────────────────────────────────────────────  │
│  账号总览   [全部 8] [prod 6] [dev 2]   ☐ 仅看待处理           显示 8 / 8 个账号 │
│                                                                              │
│  ┌────────────────────────────────────────────────────────────────────────┐  │
│  │ alice@example.com  [prod] [active]        余额 $12.34                 │  │
│  │ 账号 ID acct_abc123 [复制]                  2 台节点 · 1 台待处理（证书）│  │
│  ├────────────────────────────────────────────────────────────────────────┤  │
│  │ 节点             环境 状态      版本   地址             证书到期       操作 │  │
│  │ 东京-1           prod  active    0.1.9  203.0.113.7:8443  2027-01-15…  [查看健康] │
│  │ srv_abc · 1 核…      …                                                  │  │
│  │ └─ 健康面板（展开时，全宽插入当前节点下方）                             │  │
│  └────────────────────────────────────────────────────────────────────────┘  │
│                                                                              │
│  ┌────────────────────────────────────────────────────────────────────────┐  │
│  │ bob@example.com   [dev]  [active]        余额 $0.00                   │  │
│  │ …                                                                      │  │
│  └────────────────────────────────────────────────────────────────────────┘  │
│                                                                              │
│  ▸ 无在管节点账号 4 个（默认收起）                                           │
│                                                                              │
│  notes（若有）                                                               │
└──────────────────────────────────────────────────────────────────────────────┘
```

- 账号卡之间有 16px 垂直间距；账号头 padding 18px 24px（≤1023px 16px），节点表单元格 10px 12px；账号头与节点表之间用 1px `--border` 分隔，不叠阴影。
- 桌面端账号头左右两栏：左身份（可收缩、长邮箱换行），右余额/节点摘要（固定视觉宽度、数字 tabular）；空间不足时（接近 1024px）允许余额块换到下一行，不挤压身份文字。
- 顶部问题横幅保留 40px 行高与状态底色；右侧云上对账控件在同一行，窄一些时自然换行。
- 不使用卡片墙、不用图表、不加侧边栏；页面宽度用于横向信息可扫描性，而不是空卡片装饰。

### 2.2 中等宽度（640–1023px）

- 页面 padding 24px；账号头保持左右两栏，余额块不缩字号、允许换行；
- 节点切换为响应式行卡片（同一张 `<table class="node-table">` 经 CSS 转换，与窄屏同一实现），避免表格挤压或横向滚动；
- 工具条允许换行：环境分段在左，仅看待处理与计数在右；
- 云上对账控件可在横幅下一行显示，但问题计数仍在上方保持可见。

### 2.3 窄屏（<640px，基准 375px）

```
┌──────────────────────────────────┐
│ Veyl 运维                        │
│ 已登录 ops@example.com    退出   │
│ 待处理 3 台 · 已删除 1 · …        │
│ 库内 prod 12 · dev 3             │
│ [核对云上] [找差异]  状态文案     │
│ 账号总览                         │
│ [全部] [prod] [dev]              │
│ ☐ 仅看待处理        显示 8 / 8    │
│ ┌──────────────────────────────┐ │
│ │ alice@example.com            │ │
│ │ acct_abc123 [复制]           │ │
│ │ [prod] [active]              │ │
│ │ 余额 $12.34 · 2 台节点        │ │
│ │ 1 台待处理（证书）            │ │
│ │ ┌──────────────────────────┐ │ │
│ │ │ 响应式节点行（见 §1.4）   │ │ │
│ │ └──────────────────────────┘ │ │
│ └──────────────────────────────┘ │
└──────────────────────────────────┘
```

- 页面 padding 16px；所有按钮/可点行最小高度 44px（尤其「查看健康/收起健康」、复制账号 ID、云上对账）；标题字号不缩到 12px 以下给数据；
- 账号头由两列变单列：标题 → 账号 ID → 标签 → 余额摘要（`余额 $12.34` 与节点数同一行或换行）→ 节点卡；
- 问题横幅与云上工具条各自换行，不做水平滚动；长文案 `overflow-wrap:anywhere`；
- 任何宽度页面 `scrollWidth <= clientWidth`（禁止横向滚动条）。

### 2.4 视觉/布局 token 几何

- 间距按 4px 网格；实际实现未定义 `--space-*` CSS 变量，使用字面量 px：账号头 `18px 24px`（≤1023px 16px）、节点表单元格 `10px 12px`、账号卡间距 16px、按钮高 30px（桌面）/ 44px（窄屏触控关键操作）。
- 实际新增几何 token：`--radius-card: 10px`（账号卡、空态、无节点账号折叠区）、`--radius-inner: 6px`（按钮、环境分段、健康面板、`.ticket` 结果块）；chip 与文本按钮 4px。已同步到 `cloudflare/admin/ui-tokens.md`。
- 账号卡用 `--surface` 底 + 1px `--border`，无阴影；账号头用 `--surface-sunken` + 底部 1px `--border`；健康面板用 `--surface` + `--border-strong`；失败行用 `--surface-danger`。
- 焦点环：全局 `outline: 2px solid var(--focus); outline-offset: 2px`，不得移除；卡片可聚焦元素保持可见焦点。

---

## 3. 健康详情的展开/收起交互与状态机

### 3.0 现状基线（改造前的事实；已由批次 C 实现替代）

改造前实现（`render.ts` + `client.ts`）：

- 每个节点行内一个 `<button data-health ...>查看健康</button>`，点击后在 `load(owner, button, env, id, target)` 中：若该行已有 `owner._veylPanel` 就先 `remove()`，再新建 `tr > td[colspan=9] > div.ticket` 插在该节点行下方；按钮在请求期间 `disabled`，结束后恢复；
- 面板只有 `div.ticket`，没有 `hidden`、`aria-expanded`、`aria-controls` 或「收起」逻辑；**不同节点行可以同时展开多个面板**，每个面板只会在再次点击同一行时被删掉重建；
- 请求链路为 `POST /ticket`（签 1 小时 EdDSA 只读票并写 `ops.ticket.issued` 审计）→ 浏览器直连 `https://${ip}:${control_port}/mcp` 调 `tools/call get_status`（7 秒超时）→ `renderStatus` 渲染 KV 健康表；
- 票只在内存变量与 Authorization 头里；CSP 禁止未带 nonce 的内联脚本、外部脚本/样式/字体/图片，只允许 `connect-src 'self' https://*:32100`；`client.ts` 整段经 `consoleClient.toString()` 嵌页，必须自包含；`wrangler.jsonc` 必须保持 `keep_names: false`。

改造要点：把「加载/渲染」与「展开/收起」拆成两个职责；现有 `load` 保留为填充面板内容的加载器，新增单一的 toggle/关闭状态机负责面板挂载、按钮状态、焦点与取消。上述改造已实现（见 §3.2–§3.4）；旧 9 列/`group-row`/`colspan=9` 断言已在实现批次同步更新为 8 列账号卡结构（测试边界见 §6.2）。

### 3.1 方案权衡

| 方案 | 优点 | 缺点 | 结论 |
|---|---|---|---|
| **A. 节点下方就地手风琴（推荐）** | 保持节点上下文；无遮罩/焦点陷阱；JS 改动最小；SSR 与 `toString()` 约束下易实现；键盘/Esc/读屏成熟 | 展开时仍会增加页面高度 | **采用**；用全局单开 + 明确「收起健康」/Esc 控制长度 |
| B. 右侧抽屉/弹层 | 不拉长列表；可容纳长健康详情；移动端可转底部抽屉 | 需要遮罩、焦点陷阱、inert/背景滚动锁、移动端手势与更多 CSS；会遮住账号卡上下文；对比多节点不方便 | 不采用（除非以后要做多节点对比或持久化监控） |
| C. 行内独立卡片但允许多开 | 可同时对比多台节点 | 正是用户反馈「页面被拉得很长」的根因；DOM 与请求并发管理复杂 | 不采用 |
| D. 独立页面/新标签页 | 页面短、可收藏 | 需要路由与鉴权传递；失去列表上下文，返回成本高 | 不采用 |

**推荐：A（inline disclosure / 手风琴） + 全局最多展开 1 个节点健康面板**。理由：当前痛点是「大量诊断把页面拉长且不能折叠」，不是「缺少独立详情页」；单开手风琴把页面增量限制在一个面板内，同时保留账号卡/节点表的固定扫描节奏。

### 3.2 结构与定位（已实现）

- 节点行（`<tr class="node-row">`）后紧跟健康面板行：**只在展开时挂载** `<tr class="health-row"><td colspan="8">…</td></tr>`，通过 `owner.after(row)` 插在该节点行之后（收起即 `row.remove()`，不用 `hidden` 保留旧数据）；窄屏同一套表格 DOM 下也保持该兄弟行，不嵌入节点行单元格。
- 面板容器：
  - `<section class="health-panel" id="health-panel-{env}-{serverId}" role="region" aria-labelledby="health-title-{env}-{serverId}">`
  - `.panel-head` 内标题 `<h3 id="health-title-{env}-{serverId}">节点健康 · {escapeHtml(name)}</h3>`（无节点名时为「节点健康」；页面 h1 → 账号 h2 → 面板 h3，不跳级）
  - 右上角 `<button type="button" class="btn btn-text" data-health-close aria-label="收起 {name} 的健康信息">收起</button>`（无节点名时 aria-label 为「收起健康信息」；窄屏整高 ≥44px，视觉仍轻）
  - `.panel-body` 内容区：现有 `renderStatus` 输出的 `.kv` 网格/计量/health 行原样迁移，只换外层容器；加载态/错误态按现有 `fail`、`failCauses` 文案保留。
- 触发按钮仍为原生 `<button type="button">`，保留 data 属性 `data-health`、`data-env`、`data-server`、`data-url`、`data-name`（全部 `escapeHtml`），实际维护：
  - `aria-expanded="false|true"`
  - `aria-controls="health-panel-{env}-{serverId}"`（仅展开/加载时存在；收起后移除属性）
  - `aria-label`：初始「查看 {name} 的健康」，展开后「收起 {name} 的健康」（无节点名时分别为「查看健康」「收起健康」；可见文字仍「查看健康」/「收起健康」）
  - 加载中不 `disabled`（允许中途收起/切换）；只有无 `ip` 或 `control_port` 时 disabled + `title`。
- 桌面与窄屏布局：面板始终在 `tr.health-row` 内全宽展示（桌面跨 8 列；窄屏 `.health-row` 为 block 且 `padding: 0 16px 12px`）；内部 `.kv` 两列 `grid-template-columns: minmax(96px, max-content) minmax(0, 1fr)`，`overflow-wrap:anywhere`；不出现面板内部横向滚动。面板 padding 12px 14px，不嵌套卡片过重。

### 3.3 全局状态机

页面维护单一活动面板状态（不把票或健康数据存进全局）：

```
状态（全局）：closed | loading_ticket | loading_node | open_success | open_error
附加：activeNode = { env, serverId, name, triggerButton } | null
     requestSeq（单调递增）/ abortController / timeoutTimer
```

| 当前状态 | 事件 | 动作 | 下一状态 |
|---|---|---|---|
| closed | 点击/键盘激活节点 A 的「查看健康」（有 ip/port） | seq++；创建/替换 `activeNode=A`；插入 A 的 loading 面板（文案「正在签只读票…」）；按钮文本「收起健康」，`aria-expanded=true`、`aria-controls=panelId` | loading_ticket |
| closed | 激活无 ip/port 的按钮 | 不会触发（按钮 disabled + title） | closed |
| loading_ticket | `POST /ticket` 返回 2xx 且含非空 jwt | 发起 `fetch(node/mcp)`，带 Authorization Bearer，7s 超时 AbortController；面板文案「正在读取节点健康…」；ticket 仅留在局部变量 | loading_node |
| loading_ticket | 请求失败 / 非 2xx / 无 jwt | 渲染现有「无法签票」错误（沿用 code 文案） | open_error |
| loading_node | 响应 200 且能解析为 get_status | 调用 renderStatus 渲染完整健康内容；面板标题保留节点名；loading 的 `.panel-status` 节点被内容替换（`aria-busy` 随加载态节点移除） | open_success |
| loading_node | 网络失败 / 超时 / 非 200 / 401 / 解析失败 | 渲染现有错误文案（超时/证书/401/HTTP/格式异常；`failCauses` 保留） | open_error |
| 任意 open/loading | 再次点击同一节点的「收起健康」 | `closeActive(false)`：seq++；abort 进行中的请求并清理定时器；移除面板；按钮恢复「查看健康」/`aria-expanded=false`/移除 `aria-controls`；焦点留在刚点击的触发按钮 | closed |
| 任意 open/loading | 激活另一节点 B | 对 A 执行与「收起」相同的取消与移除（不抢焦点）；在 B 下插入 loading 面板；焦点保持 B 按钮（用户刚操作） | loading_ticket(B) |
| 任意 open/loading | 面板内「收起」按钮 | `closeActive(true)`：关闭面板并把焦点还给 A 的触发按钮 | closed |
| 任意 open/loading | Esc（焦点在 A 触发按钮或 A 面板内） | 关闭面板并把焦点还给 A 的触发按钮；阻止默认/传播仅限本面板，页面其它控件不受影响 | closed |
| 任意 open/loading | Esc（焦点在页面其它位置/云上按钮） | 不处理本面板（`keydown` 仅在目标属于当前触发按钮或当前面板时响应，不跨区域抢焦点/关闭） | 保持不变 |
| open_success / open_error | 面板内「重新读取」（可选 P1，**当前未实现**） | 若后续实现：seq++；保持面板位置，重新走 loading_ticket → loading_node；旧内容替换为 loading 状态，不叠加两个面板 | — |
| 任意 | 收到旧 seq 的异步响应（ticket/fetch/timer） | 直接丢弃，不写 DOM、不更新状态、不恢复按钮；若仍有后续 then 只做引用清理 | 保持不变 |
| 任意 | 页面卸载 | abort 进行中请求、清 timer；不发生额外请求 | — |

**为什么每次展开都重新签票/读取**：沿用现有行为，健康数据是即时状态，不做页面级缓存；收起后丢弃结果，重新展开会重新签一张票并写一条审计。这样不引入新的缓存失效/隐私问题。

**并发请求防串台**：`requestSeq` 在每次启动/取消/切换时递增；`AbortController` 取消 `/ticket` 与节点请求（浏览器支持时）；超时 timer 在 abort/关闭时 `clearTimeout`。快速连点 A→B→A 时只允许最新 seq 渲染；A 晚到的成功/错误不会落到 B 的面板里。

### 3.4 键盘、焦点与 ARIA

- 触发按钮：原生 `<button type="button">`，Enter/Space 原生激活；Tab 顺序与视觉顺序一致（账号卡内节点行从上到下，展开面板的「收起」按钮/内容紧跟在触发按钮之后）。
- 展开时**不自动移动焦点**（保持手风琴模式，读屏可通过 `aria-expanded=true`、`aria-controls` 找到面板）；用户按 Tab 进入面板控件；如果点击面板内「收起」按钮或在面板内按 Esc，则关闭并把焦点还给触发按钮。
- 切换节点：焦点留在新触发按钮上（用户刚点击的控件），不跳到被关掉的旧面板；旧触发按钮状态同步重置。
- 加载/错误反馈（已实现）：
  - loading 容器：`<div class="note panel-status" role="status" aria-live="polite" aria-busy="true">`（先「正在签只读票…」，再「正在读取节点健康…」；不在每次 keydown/timer 时刷屏）；
  - 错误：`.panel-error` 容器 `role="alert"`，标题 `h4` + `p.err`（`failCauses` 时再带说明 `p.note`），`aria-busy` 随加载态节点移除；错误文本与当前一致（不暴露内部栈/密钥）；
  - 成功：沿用 `div.kv`（`.k` / `.v`）网格，**未改为 `<dl>`**，也未给 KV 补 ARIA 角色；可访问性由 `role="region"` + `aria-labelledby` 指向 `h3` 标题提供，不使用 `aria-live` 朗读整块健康数据（避免数百字爆音）。
- 视觉焦点：沿用 `outline: 2px solid var(--focus); outline-offset: 2px`，面板内按钮不例外；`prefers-reduced-motion` 下无过渡（本设计本就不做动画/弹跳）。
- 触控：窄屏所有按钮最小高度 44px，面板「收起」按钮可放在标题行右侧但保留足够命中区，不用 `::after` 跨元素重叠的方式；移动端点击不依赖 hover。
- 颜色之外：状态/错误均由文案（`active`、`云服务商已删除`、错误句子）表达，不单靠颜色。

### 3.5 签只读票与健康内容的衔接

保留现有完整链路并适配新交互：

1. 展开时由浏览器调用 `POST /ticket`（body `{env, server_id}`）；Worker 仍按 Access 验签后的邮箱作为 actor，查询 `servers`（未销毁）并签 EdDSA JWT（`server_id`、`jti`、`exp=now+3600`）。
2. 审计仍写 `audit_log(action="ops.ticket.issued", detail={env, jti, actor})`；**JWT 不进页面 DOM、不进 `textContent`、不进 localStorage/sessionStorage、不进 URL、不进 console/log**。
3. 浏览器用内存中的 JWT 设 `Authorization: Bearer <jwt>`，向 `https://${ip}:${control_port}/mcp` 发 JSON-RPC `tools/call get_status`，7 秒超时；响应解析后立即丢弃 JWT 引用。
4. 面板保留全部现有健康内容与文案：
   - 概览：agent 版本、uptime、证书状态、证书到期/剩余天数/已到期/续期窗口、续期连续失败与最近续期错误、配置来源（live/snapshot/无/未知）、状态文件错误；
   - 计量：未接入/已接入未读取/本次进程已读到、上次运行降级（observed=false）、最后一次成功读取、累计读取字节、规则重建次数、状态文件隔离、读网卡失败、待上报字节；
   - health 键：`desired`、`nft_read`、`report`、`state_read`、`state_write`、`identity_read`、`identity_write`、`enroll`、`logging`、`singbox_apply`、`rotate`、`jti_read`、`jti_write`、`traffic_deduped`、`agent_auth` 及未知键回退原文；连续失败/持续/累计/最近失败/最近错误/恢复累计失败逻辑不改；
   - 节点/面板错误：无法签票、连接被拒绝/证书不受信任、7 秒超时、401 票被拒绝、HTTP 非 200、返回格式异常，文案保持现有语义。
5. 旧 `ui-tokens.md` §9 中的「签票结果 textarea / 复制 JWT」样式是历史残留，当前实现并无可见 JWT 展示；本设计明确**不**新增 JWT 展示与复制按钮（只读票仍是内部机制，非用户可复制凭据）。该旧 §9 已在本轮文档同步中标注为**已废弃**，不再作为实现约束（后续可删除整节），详见 `cloudflare/admin/ui-tokens.md` §9。

### 3.6 空/错误/禁用态

- 无 IP 或端口：按钮禁用，`title` 解释，不发起 `/ticket`。
- 签票接口 503（未配签名密钥）：面板显示「无法签票」+ 现有 code 文案；页面其它部分不受影响。
- 节点不可达/证书不受信任/超时：显示现有「连不上节点」标题、具体原因与常见原因说明；提供「重新读取」入口（若 P1 实现）但不得自动循环重试。
- 401：显示「票被拒绝」及原因（公钥/过期），不显示票内容。
- 400/500/格式异常：沿用现有错误标题与说明。
- 关闭面板/切换节点时若请求仍在途：直接取消，不留下「按钮一直转圈」或孤立 loading 行。

---

## 4. 视觉规范

### 4.1 沿用与扩展 token

**颜色：全部沿用 `cloudflare/admin/ui-tokens.md` 现有值，不新增颜色。**

| 用途 | Token |
|---|---|
| 页面底 | `--bg` `#FAFAF8` |
| 账号卡/面板/结果纸面 | `--surface` `#FFFFFF` |
| 账号头/表头/弱底 | `--surface-sunken` `#F4F4F1`（只用于表头、账号卡头、toolbar 弱底、hover） |
| 失败节点/失败行 | `--surface-danger` `#F4ECEA`（只给失败整行/节点卡底） |
| 边框 | `--border`、`--border-strong` |
| 正文/次要/三级/缺失 | `--text-1` / `--text-2` / `--text-3` / `--text-missing` |
| 主按钮/墨色 | `--action-bg` / `--action-bg-hover` + 白字 |
| 链接（仅真正 `<a>`） | `--link`（不用于普通文字/按钮） |
| 焦点 | `--focus` |
| 状态 chip/横幅 | `--state-ok-*` / `--state-warn-*` / `--state-danger-*` |

约束：

- 品牌粉 `#F6537B` 继续**不出现**；不新增渐变、阴影、毛玻璃、左侧色条、圆点图标。
- 彩色只表达语义：失败行/状态 chip/问题文字/顶部横幅；账号卡本身不整卡上色。
- 主按钮语义只保留给「会发外部请求的页面级动作」；本页「查看健康/收起健康」为**次按钮**，签票按钮（如未来显式化）也必须是次按钮（保证不会误导为写操作）。若页面无主按钮，不强行制造主按钮。
- 新增几何 token（写入 `ui-tokens.md` 后续更新）：`--space-1:4px`、`--space-2:8px`、`--space-3:12px`、`--space-4:16px`、`--space-5:20px`、`--space-6:24px`、`--space-8:32px`；`--radius-card:10px`、`--radius-inner:6px`；账号卡/节点卡/面板不依赖阴影区分层级，用边框与底色区分。

### 4.2 排版层级

| 角色 | 规格 | 备注 |
|---|---|---|
| 页面标题 h1 | 18px / 26px，600 | 可保留 15px 旧值，但 18px 建立页面层级；不改系统字体栈 |
| 账号标题 h2 | 15px / 22px，600 | 邮箱长时允许换行，不省略 |
| 余额数字 | 20px / 28px，600，tabular-nums | 与普通表格数字区分，但不做成巨幅 KPI |
| 节点名称/表头 | 13px / 20px，500 | 数据最低字号 13px |
| 正文/按钮/说明 | 14px / 22px，400/500 | 按钮 13–14px |
| meta/标签/chip/表头辅助 | 12px / 16px，500 | 不用于必须读准的数值 |
| 等宽字段 | 12px / 18px，400 | ID、版本、地址、档位/地区 slug；JWT 不进入页面 |

- 时间、金额、数量使用 `font-variant-numeric: tabular-nums`；mono 列无额外字距。
- 长邮箱/账号 ID/地址/错误信息 `overflow-wrap:anywhere`，不横向撑破卡片。
- 不加载外部字体；保留现有Inter/系统字体栈或退化为系统 sans（`Inter` 仅作本地可选；不请求第三方 CDN）。

### 4.3 暗色主题：本轮不做

**结论：不做暗色主题（`prefers-color-scheme: dark` 不新增第二套色板）。**

理由：

1. 这是 Cloudflare Access 后的运营体检页，现有 `ui-tokens.md` 已明确浅色、无阴影、低彩度；现有页面只有浅色 token，新增暗色需要重新校验每个强调色/状态色对比度（≥4.5:1、焦点 ≥3:1），增加回归面。
2. 本页核心是「准确看数据」而不是长时间沉浸式界面；浅色高对比阅读在工位/共享屏幕/截图沟通中更稳定，且与 Veyl 官网/客户端默认浅色一致。
3. 暗色不是本次用户痛点（痛点是账号总览信息结构与健康展开）；保持实现面积小，避免把 token 系统改成两套。
4. 若未来运维反馈需要暗色，先补一套完整 token 对照表与截图/对比度验收，再单独做主题切换；本次不埋半套暗色样式。

### 4.4 其他视觉细节

- 表头可 sticky（`top: 0` 仅在账号卡内滚动时可不 sticky；页面滚动时账号卡多，不做全局 sticky 表头以免遮挡焦点）；如需账号卡内长列表，再评估。
- 过渡只用于 `background-color 120ms`（hover）与颜色变化；不做位移动画/滚动入场；`prefers-reduced-motion` 下禁用过渡。
- 打印：页面不包含 JWT/密钥等敏感值；`@media print` 可隐藏工具条/按钮/健康面板交互控件，只保留账号与节点摘要（可选实现项，但不能打印出票——票本来就不在 DOM）。

---

## 5. 逐字段来源、换算与缺口

> Cora 已于 2026-12-31 给出只读调研结果（见顶部与 §5.4）；字段现状已按当前实现核对；已采纳项与仍留后续项见 §5.4。

### 5.1 账号与服务器字段

| 展示项 | 来源 | 计算/格式 | 现状与假设 |
|---|---|---|---|
| Access 登录邮箱 / 退出 | Access JWT `email` 声明（`index.ts.verifyAccessJwt`）；退出链接 `/cdn-cgi/access/logout` | 原文转义 | 已实现，保留 |
| 账号分组键 | DB 绑定 `DB_PROD` / `DB_DEV`（`env`）+ `servers.account_id` | `${env}:${accountId ?? ""}` | 已实现（`groupServersByAccount`）；prod/dev 不混组 |
| 账号标题 | `accounts.email`；空则 `accounts.kind === "device"` → 设备账户；否则 未知账户 | HTML 转义 | 已实现 `accountTitle`；缺账号行回退保持 |
| 账号 ID | `accounts.id` / `servers.account_id` | mono；空 → `—` | 已实现：账号 ID 非空时在账号头旁渲染 `.btn-text.copy-btn` 复制按钮；成功「已复制」/失败「复制失败」，1.5s 后还原「复制」，无 toast，不触发健康检查 |
| 账号状态 | `accounts.status`（默认 `active`；合并时 `disabled`）；`accounts.merged_into` | `active` → ok chip；`disabled` → neutral chip；`merged_into` 非空 → 「已合并」neutral（`title="并入 {merged_into}"`）；未知原值 neutral；缺账号 → `—` missing | 已实现：`SERVER_COLUMNS` 已查询 `a.status AS account_status`、`a.merged_into AS account_merged_into`；仍按「未知原值回退」处理以防未来扩展 |
| 账号类型 | `accounts.kind`（`email` / `device`） | 用于账号标题回退（`device` → 「设备账户」）；不在账号头单独显示 `email`/`device` meta | 已实现：`account_kind` 已选，`accountTitle` 使用；不增加独立 meta 芯片 |
| 当前余额 | `accounts.balance_cents` INTEGER（USD 分，非负） | `$` + `Math.floor(cents/100)` + `.` + 两位余数；`null`/账号缺失 → `—` missing；负数/非安全整数 → `—` missing + `title="余额数据异常（原始值）"` | 已实现：已查询 `a.balance_cents AS account_balance_cents`，账号头与无节点账号区均渲染；`wallet_ledger` 为事实源，admin 只读当前快照，不做账本计算 |
| 账号注册时间 | `accounts.created_at`（毫秒） | 可选显示为 `YYYY-MM-DD`（UTC），默认折叠/不占主位 | **当前未 SELECT、未展示**；非需求必须项，本轮不加入主列表 |
| 零节点账号 | `accounts` 表（按环境单独查询）与 `servers` 按 `account_id` 合并 | `status='active'` 且 `merged_into IS NULL` 且不存在未销毁 servers 的账号进入默认收起的 `<details class="idle-accounts">`（「无在管节点账号 N 个」），按 prod 在前、标题、ID 排序 | 已实现（`loadIdleAccounts` / `idleAccountsHtml`，批次 A）；`details` 默认收起，展开行显示标题、环境/状态 chip、账号 ID、余额；当前无 `LIMIT`（见 §5.4）；控制面无需改 |
| 节点名称 | `servers.name` | HTML 转义 | 已有；Cora 确认 `name` 是用户可改的展示名，不是 DO hostname |
| 节点 ID | `servers.id` | mono；空 → `—` | 已有；DO droplet 名如需显示可由 sid 推导，但没有 hostname 列，不伪造 |
| 节点环境 | DB 绑定本身（`DB_PROD` / `DB_DEV`）→ `LabelledServer.env` | chip prod/dev | 已有；prod/dev 为独立库，同邮箱可能各有账号，分组键保留 env |
| 节点地区 | `servers.region`（DO slug，如 `nyc1`/`sgp1`） | 复用控制面 `REGION_NAMES_ZH` 表 → `新加坡 1 (sgp1)`；未知原样 slug；空 → `—` | 已实现：`SERVER_COLUMNS` 已选 `s.region`，`formatRegion` 映射；节点次级行展示，无地区筛选 |
| 档位 | `servers.plan`（DO slug） | 显式映射表（见 §1.4）；未命中显示原始 slug（`title` 保留原值）；空 → `—` | 已实现：`SERVER_COLUMNS` 已选 `s.plan`，`formatPlan` 小映射表；当前三档 `s-1vcpu-512mb-10gb` / `s-1vcpu-1gb` / `s-1vcpu-2gb`；未命中原样回退 |
| 节点状态 | `servers.state`；`servers.provider_gone_at` | `stateChip`：active ok、error/failed danger、其他 neutral；`provider_gone_at !== null` 覆盖为「云服务商已删除」danger | 已有；失败行整行底 `--surface-danger` |
| 失败信息 | `servers.failure_code`、`servers.failure_stage` | 节点 cell 内 mono 附注；空不显示 | 已有 |
| agent 版本 | `servers.agent_version` | 去空白；空 → `—` missing；`active` 缺版本计 `no_version` | 已有 |
| 节点服务地址 | `servers.ip` / `servers.ipv6` + `servers.node_port` | IPv4 主显 `${ip}:${node_port}`；无 IPv4 时 `[ipv6]:${node_port}`；IPv6 另作次级行/元信息；`ip`/`ipv6` 均无 → `—` | 已实现：`SERVER_COLUMNS` 已选 `s.ipv6`、`s.node_port`，`formatNodeAddress` 按用户节点端口 `node_port` 展示；`control_port` 只用于健康入口，**勿混用** |
| 健康探测端点 | `servers.ip` + `servers.control_port` | 仅用于健康按钮可用性（`ip` 非空且 `control_port !== null`）和 `https://${ip}:${control_port}/mcp`；不当作节点展示地址 | 现有 `formatAddress` 把 `ip:control_port` 当「地址」列，本设计拆成「节点服务地址」与「健康探测端点」两个语义；IPv6-only 暂不开放浏览器健康入口 |
| 节点创建时间 / provider | `servers.created_at`、`servers.provider_id`、`servers.daily_price_cents` | 可选放入健康面板的节点元信息或节点次级信息；日价若展示必须直接读 `daily_price_cents`（USD 分/天），**不能按 plan 猜价** | **当前未 SELECT、未展示**：本轮主列表不展示节点创建时间/provider/日价，避免噪音；`cloud.ts` 的差异比对仍只读 `id, provider_id` |
| 证书到期 | `servers.cert_not_after`（unix 秒） | `formatCertExpiry`：UTC 日期 + 剩余整天数；`null`/Invalid → 未签发；≤7 天计入 cert 问题；30 天内仅提示续期窗口 | 已有；单位在 `render.ts` 注释明确为秒；测试已钉住 |
| 最后上报 | `servers.last_seen_at`（毫秒） | `formatLastSeen` 相对时间；`null` → `—`；active 且 >24h 计 stale | 已有；不要在 admin 端把它当账号级在线状态（账号侧无「最后活跃」列） |
| 节点问题集合/排序 | `issuesOf` 派生（`gone`、`failed`、`cert`、`stale`、`no_version`） | 账号 `needsAttention` / `maxRank`；节点 `sortServers`；横幅 `countIssues` | 已有，保持严重度与稳定排序 |
| 库内台数 / notes | `rows` 统计；`loadServers` 读库失败/未绑定 note | 顶部云上控件左侧「库内 prod P · dev D」；notes 显示 | 已有；不要因读库失败显示 0 台假绿 |

### 5.2 云上对账字段

| 展示项 | 来源 | 说明 |
|---|---|---|
| 云上台数 | `GET /cloud/count` → DO `/v2/droplets?per_page=1` → `meta.total` | 现有 `cloud.ts`；只读 token；未配置时固定文案且按钮禁用 |
| 差异/孤儿 | `GET /cloud/diff` → DO droplets 与 prod+dev `servers(id, provider_id)` 比对 | 孤儿字段：`provider_id`、`name`、`ip`、`server_id`（tag `veyl:srv:`）、`account_id`（`veyl:acct:`）、`env`（`veyl:env:`）、`created_at`；页面只显示固定字段不显示原始响应；`truncated` 必须提示结果可能不全 |
| 云上状态文案 | 客户端状态节点（`#cloud-status`） | 保留「核对中…」「云上 X 台 · 库内 Y 台」「未找到差异…」「云上多出 N 台」及错误文案；`aria-live` 建议补上（可选增强，不改变文案） |

### 5.3 健康详情字段（浏览器即时读取，不进 SSR）

来源：`POST /ticket`（`ticket.ts`：EdDSA JWT，`server_id`/`jti`/`exp`，TTL 3600s；`index.ts` 写审计 `ops.ticket.issued`）→ 节点 `https://ip:control_port/mcp` JSON-RPC `tools/call get_status`（7s 超时）→ `client.ts` 解析 `result.content[0].text` 的内层 JSON：

- 顶层：`version`、`uptime_secs`、`now`、`metering_attached`、`metering`、`metering_error`、`cert_state`、`cert`（`not_after`、`renewal_failures`、`last_renewal_error`）、`cert_renewal_failures`、`cert_last_renewal_error`、`desired_source`、`desired_at`、`health`。
- `health` 条目：`count`、`last_at`、`last_error`、`last_ok_at`、`total`、`last_failure_at`（按现有逻辑与已知 key 中文映射；未知 key 原样回退）。
- 缺失/旧版 agent：字段缺失显示 `—`/「未签发」「尚无成功记录」「未知」等，不假装正常；具体文案以现有 `health-panel.test.ts` 为准。
- **假设/待核对（Cora）**：`get_status` 字段在各节点 agent 版本上的分布与旧版本兼容口径；admin 不新增对节点的探测调用，只保留当前 MCP 端点与 7 秒超时。

### 5.4 已采纳/落地与仍留后续

**已采纳并落地**

1. 账号字段完整接入：`id`、`kind(email/device)`、`email`、`status(active/disabled)`、`merged_into`、`balance_cents` 已查询并用于账号卡；`created_at` 未选、未展示（见下方可选项）。
2. 零节点账号采用「主列表只放有未销毁节点的账号 + 默认收起的 `<details class="idle-accounts">` 无在管节点账号区」；只包含 `status='active'`、`merged_into IS NULL` 且不存在未销毁 `servers` 的账号；已在批次 A 实现（查询当前无 `LIMIT`，见后续项）。控制面无需改。
3. 账号状态保留原值 `active`/`disabled`，已合并显示「已合并」+ `title="并入 {merged_into}"`；`accounts.kind` 不单独展示为 meta，只用于 `device → 设备账户` 的标题回退。
4. 余额只读 `accounts.balance_cents` 当前快照，不与 `wallet_ledger` 对账/告警；`null`/缺失显示 `—`，负数/非安全整数显示 `—` 并在 `title` 标注原始值；金额换算测试已钉住（§5.5）。
5. `plan` 用显式映射（未命中原样 slug、`title` 保留原值）；`region` 映射为 `中文名 (slug)`（未收录原样 slug）；本轮不做地区筛选。
6. 节点服务地址使用 `${ip}:${node_port}`（无 IPv4 时 `[ipv6]:${node_port}`）；健康探测单独使用 `ip + control_port`，两者不混用；IPv6-only 节点健康入口仍禁用。
7. 健康面板已改为就地手风琴全局单开：`tr.health-row`（`colspan=8`）紧跟节点行，`section[role=region]` + `h3` 标题、`aria-expanded`/`aria-controls`、Esc/收起按钮归还焦点、请求序号 + AbortController 取消旧请求；成功内容沿用 `.kv` grid（未改为 `<dl>`）。
8. 工具条环境分段与「仅看待处理」筛选已在批次 B 实现；账号 ID 复制按钮、无节点账号折叠区已实现；筛选仅在客户端隐藏账号卡，不影响顶部横幅/云上对账，无匹配时提供「清除筛选」。
9. 旧 `ui-tokens.md` §9 的 JWT 结果块/复制说明与当前实现不符：本轮文档同步已将其标注为**已废弃**；不新增 JWT 展示或复制按钮。
10. 本轮主列表不展示 `servers.created_at`、`provider_id`、`daily_price_cents`，不展示账号级「最后活跃」（无此字段，不伪造）。
11. 测试已同步更新，最终覆盖见 §6.2 与 §7.5（总数 102）。

**仍留后续（不阻塞本轮交付）**

1. **`role=table` 读屏语义**：窄屏 CSS 将 `.node-table` / `tbody` / `tr` / `td` 设为 `display:block` 做响应式卡片，部分读屏可能因此丢失隐式表格语义；后续评估给表格/行/单元格补显式 ARIA `role="table"/"row"/"cell"` 等（不改变视觉布局）。
2. **无节点账号查询 `LIMIT`**：`index.ts` 的 `loadIdleAccounts` 当前无 `LIMIT`，全量渲染无节点账号；若账号数量增长，后续加 `LIMIT`/按需加载或分页（SSR 仍需查询，避免额外接口）。
3. **`ui-tokens.md` §9 旧 JWT 残留**：本轮已标注废弃并补入当前健康面板样式约束（不新增功能）；后续可删除或重写整节，避免历史 textarea/复制说明继续残留。

**未纳入本轮的可选项**（原待确认项，当前实现默认为不展示/不做）：账号级最后活跃、`servers.created_at`/`provider_id`/`daily_price_cents`、地区筛选、完整打印样式；若未来展示日价，必须直接读 `daily_price_cents`（USD 分/天），不能按 plan 猜价。余额与 `wallet_ledger` 的自动对账/告警也不在本页范围。

### 5.5 金额单位核对

按项目约定，涉及金额的展示必须做单位换算核对：

- 规则：`balance_cents` 是 USD 分（整数），1 美元 = 100 分；展示 `$X.XX` 时 `X = cents / 100`，保留两位小数，固定 USD。
- 核对样例（实现测试必须钉住）：
  - `0` 分 → `$0.00`
  - `5` 分 → `$0.05`
  - `300` 分 → `$3.00`（不是 `$0.30`）
  - `12345` 分 → `$123.45`
- 负数/非整数不按正常格式化吞掉异常：显示 `—`（missing 色），并在 `title` 标注 `余额数据异常（原始值）`，不在前端偷偷修正余额。

---

## 6. 实现约束与拆分建议

### 6.1 技术与安全硬约束

1. **单 Worker、无构建链**：继续由 `cloudflare/admin/src/index.ts` 返回 SSR HTML；`render.ts` 生成页面；不引入 React/Vite/外部 JS/CSS；CSS 继续内联或同一 Worker 静态返回，继续受 CSP `style-src 'unsafe-inline'` 控制。
2. **`client.ts` 必须保持 `toString()` 自包含**：页面通过 `(${consoleClient.toString()})(document, fetch)` 注入；函数体内不能引用模块级常量、辅助函数、类型运行时代码或闭包变量；拆分 client 时所有 helper 必须嵌套在 `consoleClient` 内，或通过参数传入（当前只传 `doc` 与 `fetchImpl`）。`wrangler.jsonc` 的 `keep_names: false` 必须保持；实现后用 `wrangler deploy --dry-run` 检查产物无 `__name`。
3. **CSP 不变**：`default-src 'none'; script-src 'nonce-...'; style-src 'unsafe-inline'; connect-src 'self' https://*:32100; frame-ancestors 'none'; base-uri 'none'; form-action 'none'`；不新增外链字体、图片、脚本、iframe；不使用内联事件处理器（`onclick`/`onmouseover` 等），页面脚本只通过 nonce 注入，事件均通过 `addEventListener`/事件委托。
4. **XSS 转义**：所有 DB 值（邮箱、账号 ID、节点名、ID、plan/region、failure_code/stage、账号状态）、Access 邮箱、notes、孤儿字段写入 HTML 前经 `escapeHtml`（包括属性值 `data-*`）；客户端用 `createElement` + `textContent` 构建动态内容，不用 `innerHTML` 拼接服务端/节点文本；错误原文沿用 `truncate` + `textContent`。
5. **票/敏感信息**：JWT 只在内存变量与 Authorization 头；不渲染、不写 storage、不进 URL、不 console；`/ticket` 仍只接受 Access 验签邮箱作为 actor；审计不写 JWT；异常日志只记录错误名/稳定 code。
6. **无外部依赖/字体/图标**：不引入字体文件、icon font、SVG 库；状态用文字 + 现有色 token；如需折叠指示符用 CSS 边框或纯文字「收起/展开」，不用 emoji。
7. **DOM API/测试约束**：`health-panel.test.ts` 的 `FakeEl` 实现了当前 `ClientElement` 接口（`getElementById` 仅按 id 返回、无 `querySelector`/`innerHTML`；`appendChild/after/remove/getAttribute/setAttribute/addEventListener/textContent/focus`）。新客户端实现继续只用这些 API（必要时同步扩展 `ClientElement` 与 `FakeEl`，不引入真实依赖）；`consoleClient` 从稳定的根节点 `#accounts` 启动，事件委托挂在根节点上。
8. **服务端查询**：`index.ts` 的 `SERVER_COLUMNS` 已扩展 `plan`、`region`、`ipv6`、`node_port` 与账号列（`a.kind/status/balance_cents/merged_into` 等别名，来自 `servers LEFT JOIN accounts`）；未查询 `created_at`、`provider_id`、`daily_price_cents`。无节点账号由 `loadIdleAccounts` 按环境单独查询（`active`、未合并、无未销毁 servers，当前无 LIMIT）并在 Worker 中合并；prod/dev 各自只读，不跨库 join。查询失败保持 `notes` + 不显示假数据。
9. **可访问性**：页面使用语义标题层级（h1 → 账号 h2 → 健康 h3）；表格 `scope`、`caption`/`aria-label`；按钮用 `<button type="button">`；焦点可见；错误/状态用 `role=alert`/`role=status`；窄屏触控 ≥44px；`prefers-reduced-motion`。
10. **无敏感数据打印**：页面 HTML/DOM 不出现 JWT、密钥、完整 DB 异常对象；打印样式（如实现）隐藏交互控件但保留账号/节点摘要，不打印票。

### 6.2 实现拆分、落地状态与文件边界

> 批次 A/B 已完成实现；健康手风琴、筛选等第二批改动已实现（当前工作区未提交），待评审/部署。`cloudflare/admin` 测试最终共 102 个（6 个测试文件）。

**实际文件边界**

- 实现代码：`cloudflare/admin/src/render.ts`（账号分组/卡片/节点表/工具条/无节点账号/CSS/健康面板容器）、`cloudflare/admin/src/client.ts`（健康手风琴状态机、复制账号 ID、工具条筛选、云上对账）、`cloudflare/admin/src/index.ts`（`SERVER_COLUMNS`、`loadIdleAccounts`、页面数据装配）。
- 测试：修改 `cloudflare/admin/test/console.test.ts`、`cloudflare/admin/test/health-panel.test.ts`、`cloudflare/admin/test/cloud-panel.test.ts`；未改动 `access.test.ts`（16）、`cloud.test.ts`（11）、`wrangler-config.test.ts`（1）。合计 **6 个测试文件 102 个测试**：access 16 + cloud-panel 6 + cloud 11 + console 30 + health-panel 38 + wrangler-config 1 = 102。
- 文档：`cloudflare/admin/ui-tokens.md`（补记实际几何 token 与账号卡/节点表/响应式/健康面板约束，颜色表未改，§9 旧 JWT 标注废弃）、`docs/design/admin-dashboard-redesign.md`（本设计稿按实现同步）。
- 未改动：`cloud.ts`、`ticket.ts`、`wrangler.jsonc`（保持 `keep_names: false`）。

**批次 A：数据层与账号总览 SSR（已完成实现）**

- 实际落地：`SERVER_COLUMNS` 扩展 `plan`、`region`、`ipv6`、`node_port` 与 `accounts` 的 `kind`/`status`/`balance_cents`/`merged_into`（LEFT JOIN 别名）；未选 `created_at`/`provider_id`/`daily_price_cents`。实现 `formatNodeAddress`、`formatPlan`、`formatRegion`、`formatBalance`、`groupServersByAccount`（分组键 `${env}:${accountId ?? ""}`）、`accountCardHtml`、`rowHtml`、`toolbarHtml`、`idleAccountsHtml` 等；桌面表 8 列 + 账号卡结构；无节点账号查询与默认收起 `<details>` 已在批次 A 实现。
- 测试同步：旧 9 个 `<th>`、`group-row`/`group-count`、`colspan=9` 断言已更新为新结构；`console.test.ts`（30 项）覆盖账号卡 8 列/caption/aria、工具条、无节点账号、空态、金额换算与排序/问题语义等。

**批次 B：页面样式、响应式与筛选（已完成实现，待评审/部署）**

- 实际落地：`render.ts` CSS 段（账号卡、节点表、工具条、环境分段/仅看待处理、无节点 `<details>`、窄屏 `@media (max-width:1023px)` / `(max-width:639px)` 单 DOM 响应式卡片、44px 触控尺寸）；`client.ts` 工具条筛选（环境 + 仅看待处理 + 计数 + 空态 + 清除筛选，隐藏当前面板所在账号卡时关闭面板）；`ui-tokens.md` 同步实际几何 token 与样式约束（颜色表未改）。
- 验收口径（待评审/界面复核）：1280×800 全列无横向滚动、375px 单列无溢出、对比度/焦点/无阴影/无品牌粉；测试覆盖见 `console.test.ts`、`health-panel.test.ts`、`cloud-panel.test.ts`。

**批次 C：健康手风琴与票流程（已实现，待评审/部署）**

- 实际落地：`client.ts` 全局单开状态机（`closeActive` / `load`）；`render.ts` 触发按钮与面板容器契约；`tr.health-row` + `section[role=region]` + `aria-expanded`/`aria-controls`、Esc/收起焦点归还、请求序号/AbortController/超时清理、加载 `role=status`/错误 `role=alert`；JWT 不进入页面文本，无 JWT 复制按钮。
- 测试覆盖：`health-panel.test.ts`（38 项）覆盖手风琴单开/切换/取消/竞态/焦点/Esc/加载错误、账号 ID 复制按钮、筛选等；`console.test.ts`、`cloud-panel.test.ts` 同步保持通过。

**批次 D（原可选，已并入 A/B）**

- 环境分段、仅看待处理、空状态与无节点账号 `<details>` 已分别在批次 B / A 实现，不再单列实现批次；筛选时仅当当前展开面板所在账号卡被隐藏才 `closeActive(false)` 并取消请求，未隐藏则保持展开。

### 6.3 风险与待决项

| 风险/待决 | 影响 | 建议 |
|---|---|---|
| 生产存在旧/未知 `plan`、`region` 或账号状态枚举 | 映射遗漏会导致显示原始 slug 或状态误色 | 已按「显式映射 + 原始值回退」实现；Cora 已确认当前三档/状态枚举，仍保留回退以防历史值 |
| 无节点账号数量增长 | 全量查询并渲染可能使页面变长 | 已用默认折叠排除已合并/非 active；当前查询无 `LIMIT`，数量增长时后续加 `LIMIT`/按需查询 |
| 多节点同时健康检查需求 | 现状不同行可多开，改为全局单开会阻止同屏对比 | 已按用户痛点采用单开；若未来确需对比，再评估「固定到侧栏」或导出，不退回无限多开 |
| 浏览器证书/跨端口连接限制仍是健康读取前提 | 证书不受信任时面板只能展示诊断原因 | 保留现有提示与重试；不绕过浏览器安全模型 |
| 窄屏单套表格 DOM 的读屏表格语义 | CSS `display:block` 可能在部分读屏丢失隐式 table 语义 | 已列后续项：评估为 `.node-table`/行/单元格补显式 ARIA `role="table"/"row"/"cell"`（见 §5.4） |
| 样式改与旧测试断言冲突（9 个表头、group-row、colspan=9、FakeEl DOM 方法） | 批次 A/C 需同步更新测试 | 已同步完成，测试共 102 个；保持服务器排序/严重度语义与票不进入页面文本的断言 |

---

## 7. 验收清单

> 以下为验收口径；批次 A/B/C 的实现与 102 个自动化测试已落地，界面视觉/窄屏/真机项仍需按清单人工复核后再勾选。

### 7.1 功能保留

- [ ] Cloudflare Access 验签仍拒绝缺失/伪造 JWT；页面显示 Access 邮箱，退出链接仍为 `/cdn-cgi/access/logout`。
- [ ] prod 与 dev 数据同时读取、环境隔离；prod/dev 不混组；DB 未绑定/读库失败显示 notes，不显示假 0 台或假 `$0.00`。
- [ ] 顶部问题横幅计数与原口径一致：待处理/已删除/失败/证书/失联/无版本；有 gone/failed 时 danger，有其它问题时 warn，0 时中性。
- [ ] 云上对账：`/cloud/count` 与 `/cloud/diff` 行为、错误文案、`not_configured` 禁用、孤儿列表字段、`truncated` 提示全部保留。
- [ ] 账号分组排序：问题账号优先 → 最高严重度 → 标题/账号 ID → env prod 先于 dev；节点组内顺序不变。
- [ ] 查看健康：所有健康字段（概览/证书/续期/配置来源/状态文件/计量/health 键）与错误文案完整保留；签票仍写审计，票 1 小时、只在内存/头中。
- [ ] 无 IP/端口时健康按钮禁用并解释；无节点/空环境提示正确；notes 显示正常。
- [ ] 页面 HTML/DOM、URL、localStorage、console 中不出现 JWT、签名密钥或完整数据库异常对象。

### 7.2 账号总览数据

- [ ] 账号头显示邮箱或「设备账户/未知账户」、账号 ID、环境、账号状态（含 merged 状态）、余额。
- [ ] 余额换算测试：`0 → $0.00`、`5 → $0.05`、`300 → $3.00`、`12345 → $123.45`；`null` → `—`（missing 色，不是 `$0.00`）。
- [ ] 节点显示名称、ID、可读档位（含未命中 slug 原样回退）、地区（含未知回退）、环境、状态/云上删除、agent 版本、IP:端口、证书到期、最后上报；缺失值统一 `—`/未签发，不借用状态色。
- [ ] 账号有节点问题时在账号头显示待处理数量/最严重问题，不整卡着色、不加左边色条；失败节点行/卡使用既有 danger 视觉且每行最多一个彩色元素。
- [ ] 账号无节点区显示 active 且未合并的无节点账号（默认收起 `<details>`），无节点时页面空状态可用。

### 7.3 健康展开/收起交互

- [ ] 初始状态无健康面板；点击「查看健康」在节点下方展开，按钮变「收起健康」，`aria-expanded=true`、`aria-controls` 指向面板。
- [ ] 再点同一按钮收起，`aria-expanded=false`、移除 `aria-controls`，焦点保持在按钮。
- [ ] 面板内「收起」按钮和 Esc（焦点在面板/触发按钮内）关闭并归还焦点；Esc 在页面其它区域不误关。
- [ ] 打开节点 B 时节点 A 自动收起/移除；A 的进行中请求被 abort/忽略，快速 A→B→A 只渲染最新请求，不串数据、不遗留 loading。
- [ ] 加载态 `role=status`/`aria-busy`，错误态 `role=alert`，成功内容完整；无 IP/端口按钮不触发请求。
- [ ] 关闭/切换/卸载时清理 timer 与 AbortController；不出现按钮永久禁用/转圈。
- [ ] 窄屏 44px 触控高度、面板内 KV 不溢出、无横向滚动；键盘 Tab 顺序与视觉顺序一致。

### 7.4 视觉、响应式与安全

- [ ] 1440 / 1280 / 1024 / 768 / 375 宽度检查：<=1240 内容居中；桌面表格在 1280 无横向滚动，窄屏同一表格 DOM 经 CSS 转为响应式卡片、无 `overflow-x`；长邮箱/ID/地址/错误换行。
- [ ] 仅使用 `ui-tokens.md` 已有颜色；无品牌粉、无阴影、无渐变、无外部字体/图标/图片/CDN 请求。
- [ ] 文本对比度 ≥4.5:1，焦点环可见且 ≥3:1；无仅靠颜色传递状态；`prefers-reduced-motion` 下无动画。
- [ ] 所有 DB/Access 字段在 SSR 中 HTML 转义，客户端动态内容走 `textContent`；含 `<script>`/引号/换行的恶意字段测试不执行脚本、不破属性。
- [ ] `wrangler.jsonc` 仍 `keep_names: false`；`consoleClient.toString()` 自包含（无模块外引用）；`wrangler deploy --dry-run` 产出无 `__name`。
- [ ] CSP 仍拒绝外链/内联脚本（除 nonce）；页面脚本只走 nonce 注入。

### 7.5 测试命令（当前实现；批次 A/B/C 已落地）

```bash
cd cloudflare/admin
npm test
npm run typecheck
# 可选部署前检查：
wrangler deploy --dry-run
```

当前 6 个测试文件共 102 个测试（access 16、cloud-panel 6、cloud 11、console 30、health-panel 38、wrangler-config 1），覆盖：账号字段渲染、金额换算、plan/region 回退、账号状态/合并/缺失账号、问题排序不变、无节点账号、工具条筛选、健康单开/取消/竞态/焦点/ARIA/错误文案、账号 ID 复制、HTML 转义、窄屏单 DOM 结构存在性。

---

## 8. v2/v3 信息架构与视觉重设计（2026-12-31，仅设计稿，未实现）

> 状态：**设计稿（v3，2026-12-31 用户反馈后修订）**。v3 在 v2 壳层基础上把账号区收敛为「单一面板 + 默认折叠摘要行 + 搜索/排序/分页」，并加入折叠详情；本节只改设计文档与静态原型，不改 `cloudflare/admin/src`、`ui-tokens.md` 或测试；实现按 §8.11 拆批推进，B2 实现仍暂停等待用户确认原型。
> 静态原型：`docs/design/admin-dashboard-v2-prototype.html`（自包含 HTML + 内联 CSS/JS，无外部字体/CDN/图标/图片，仅用于看布局与交互，不是生产实现）。
> 历史关系：§0–§7 保留为 v1 的设计与实现记录；与 v2 冲突处以 §8 为准，冲突项在 §8.3.5 列明。

### 8.1 背景、问题诊断与 v2 原则

**用户反馈**：上线后的真实页面「非常混乱、非常不专业」。对照 v1 实现，根因不是颜色，而是缺少控制台骨架与层级：

1. **没有导航层**：顶栏只有标题 + 登录邮箱，下面依次堆叠问题横幅、工具条、账号卡、折叠区、notes，全是同一层级的横向条带；「已充值 / 未充值」「云上对账」没有入口，只能靠工具条筛环境。
2. **状态不进 URL**：筛选（环境、仅看待处理）只存在内存，刷新即丢，无法把「prod 的待处理账号」发给同事。
3. **无节点账号被藏起来**：`<details>` 默认收起，只有邮箱/ID/余额，没有「最后一次 App 活动」和「设备信息」，无法判断是流失、卸载还是换机。
4. **视觉层级扁平**：页面标题 18px、账号标题 15px、正文 14px、表格 13px、元信息 12px，字号差只有 1–3px；余额 20px 是唯一强对比。三条横栏 + 卡片头 + 表头各自用弱底色，缺少「标题—数字—正文—元信息」的清晰台阶。
5. **密度与间距不统一**：账号头 18/24、单元格 10/12、卡间距 16、按钮 30/44 混用字面量；卡片圆角 10、内层 6、chip 4，缺少统一几何 token。
6. **云上对账挤在问题横幅里**：把「全局告警」和「运维动作」混在一条横栏，横幅在 1280 下右侧控件很挤，也没有独立 URL 可分享。
7. **v3 补充：重复卡片与重复表头制造噪声**：每个账号一张卡 + 每卡重复 8 列表头，账号少时看似整齐，账号多或展开无节点账号时页面变成卡片墙；节点/设备信息在默认浏览时并不需要全部展开。v3 改为**单一面板 + 默认折叠摘要行**，只在展开时显示紧凑节点/设备列表。
8. **v3 补充：账号规模增长后缺少搜索与分页**：1000 个账号时全量输出卡片、无搜索/排序/分页不可用；v3 把 `q`/`sort`/`page` 纳入 URL 契约，SSR 只渲染当前页，默认按待处理优先统一排序。

**v2 原则**

- **控制台骨架**：左侧持久导航（≥1280）+ 右侧单一内容列；窄屏导航收进抽屉。导航、页面头、全局横幅、内容区各司其职。
- **一个视图一个标题一个 URL**：`view`（已充值账号 / 未充值账号 / 云上对账）+ `env` + `attention` 全进查询参数；SSR 首屏即按 URL 渲染，无 JS 也能用。
- **账号是一等公民**：有节点账号与无节点账号都按「账号卡」展示；无节点账号补「最后 App 活动 + 设备信息」，不再是隐藏折叠区。
- **层级靠排版与间距，不靠装饰**：无阴影、无渐变、无图表、无毛玻璃、无外部字体；颜色只表达语义；用 22/16/14/13/12 的字号台阶与 4px 网格建立秩序。
- **保留全部既有能力与安全边界**：Cloudflare Access、问题横幅、云上对账、签只读票、健康手风琴、环境筛选、仅看待处理、复制账号 ID、金额/档位/地区、prod/dev 隔离、HTML 转义、CSP、`client.toString()` 自包含、票只在内存。

### 8.2 `ui-ux-pro-max` 实际查询结果与采用/不采用原因

本轮实际执行的查询（脚本 `/Users/wesley/.claude/skills/ui-ux-pro-max/scripts/search.py`）：

| # | 命令 | 主要返回 |
|---|---|---|
| 1 | `--design-system "ops admin console account management sidebar navigation data dense professional"` | Pattern: **Real-Time / Operations Landing**；Style: **Dark Mode (OLED)**；Colors: 深色 `#0F172A` + 绿/红；Typography: **Inter / Inter**；Effects: minimal glow；Avoid: Slow dashboards + decorative charts + hidden error states |
| 2 | `--domain ux "sidebar navigation active state deep linking"` | **Active State**、**Deep Linking**、**Sticky Navigation** |
| 3 | `--domain ux "heading hierarchy sticky navigation touch spacing text reflow hover states"` | **Text Reflow and Spacing**（Critical）、**Heading Hierarchy**、**Touch Spacing** |
| 4 | `--domain ux "hover states active state focus keyboard navigation aria sidebar menu"`（10 条） | **Active State(s)**、**Focus States**、**Keyboard Navigation**、**Hover States**、**Compact Control Semantics**（Critical）、**Focus Not Obscured (Minimum/Enhanced)**、**Deep Linking**、**Skip Links** |
| 5 | `--domain ux "empty state loading error skeleton responsive table overflow mobile"`（10 条） | **Table Handling**、**Mobile First**、**Viewport Meta**、**Touch Friendly**、**Error Messages**（role=alert）、**Overflow Hidden**、**Empty States**、**Error Placement**、**Loading Indicators**（aria-busy）、**Lazy Loading** |
| 6 | `--domain ux "accordion disclosure aria-expanded collapse expand focus"` | **ARIA Labels**、**Focus Appearance**（2px/3:1）、**Focus States**、**Focus Not Obscured**、**Keyboard Navigation** |
| 7 | `--domain ux "responsive sidebar drawer navigation mobile breakpoint"` | **Breakpoint Testing**（320/375/414/768/1024/1440）、**Mobile First**、**Viewport Meta**、**Table Handling**、**Back Button**（history.pushState）、**Touch Friendly** |
| 8 | `--domain ux "color contrast reduced motion status message live region"` | **Reduced Motion**、**Color Contrast**（≥4.5:1）、**Contextual Live Badge Updates**（role=status + aria-atomic）、**Color Only**、**Contrast Readability**、**Excessive Motion** |
| 9 | `--domain style "data dense dashboard admin table sidebar layout hierarchy"` | **data-dense-dashboard**：`--sidebar-width:240px`、`--card-padding:12px`、`--table-row-height:36px`、gap 8px、font 12–14px、sticky headers、filter sidebar |
| 10 | `--domain product "admin operations dashboard monitoring console"` | **Status Page / Incident Management**：Data-Dense Dashboard + Real-Time Monitoring；状态绿 + 事件红 + 维护琥珀；**Analytics Dashboard** 等返回 KPI/热力图/渐变，不采用 |
| 11 | `--domain typography "dashboard data table admin console interface"` | **Dashboard Data**（Fira Code + Fira Sans）、**Minimal Swiss**（Inter 单字族）、**Enterprise SaaS**（Plus Jakarta Sans） |
| 12 | `--domain ux "search input debounce clear button"` / `"search"` / `"no results suggestions"` | **Input Labels**（可见 label，不能只靠 placeholder）、**No Results**（空态给建议/下一步动作，不只显示 0）、**Autocomplete**（输入即反馈，不要必须按 Enter）、**Back Button**（history.pushState） |
| 13 | `--domain ux "pagination page size result count"` / `"pagination accessibility current page"` / `"contextual live badge updates"` | **Contextual Live Badge Updates**（单一 `role=status` + `aria-atomic` 完整短句）、**Active State**（当前页/当前视图明确）、**Deep Linking**（URL 反映状态） |
| 14 | `--domain ux "sort dropdown table"` / `"table handling responsive card"` / `"keyboard navigation focus order"` / `"focus states keyboard disclosure"` | **Table Handling**（宽表改卡片/行，不横向滚动）、**Keyboard Navigation**、**Focus States**、**Focus Not Obscured** |
| 15 | `--domain ux "accordion disclosure aria-expanded single open"` / `"progressive disclosure"` / `"empty states"` / `"aria-expanded collapse expand"` | **ARIA Labels**、**Keyboard Navigation**、**Empty States**（有动作）、**Compact Label Semantics**（静态/交互标签语义分清，不把状态做成可点 pill）、**Loading Indicators**（保留布局与 busy 状态） |
| 16 | `--domain style "data dense dashboard admin list sidebar"` | **data-dense-dashboard**：`--sidebar-width:240px`、`--card-padding:12px`、`--table-row-height:36px`、gap 8px、font 12–14px、filter sidebar、dense but readable；不采用 KPI 卡、多色图表、sticky 表头 |

**逐项取舍（结合现有约束：暖白 token、无外部字体/CDN、CSP 仅 `self` + 32100、无构建链）**

| 技能建议 | 采用/不采用 | 原因与落点 |
|---|---|---|
| Real-Time / Operations Landing：数据密集但可扫描、状态色语义、live 数据需说明时间与 stale、reduced-motion 静态快照 | **部分采用** | 采用「数据密集但可扫描」「状态色只表达语义」「不做自动轮询/实时假象；健康/云上状态标注请求中/失败」「reduced-motion 无动画」。不采用 Hero、营销区块、CTA、实时 ticker——这是内部体检页，不是 landing page。落点 §8.4、§8.6、§8.7。 |
| Dark Mode (OLED)：深色底、高对比、发光效果 | **不采用** | ① 现有 `ui-tokens.md` 是暖白浅色体系，Veyl 客户端默认浅色；② 换暗色要重验每个状态色/焦点色对比度，回归面大且与本次痛点无关；③ 技能里的 `text-shadow` 发光违反无阴影/无装饰约束；④ CSP `default-src 'none'` 下也无须为暗色引入资源。保留浅色暖白，只把侧栏激活项做成墨色实底（`--action-bg`）形成强对比。 |
| Inter / Inter（Google Fonts CDN） | **采用字族，不采用 CDN** | 沿用现有 `--font-sans: Inter, -apple-system, …` 系统栈；不请求 `fonts.googleapis.com`（CSP 会拦，且管理页不该多外部依赖）。数据/ID/版本/地址继续用系统 `--font-mono`。 |
| data-dense-dashboard：filter sidebar、紧凑行高、小间距、12–14px 数据字号 | **采用并收敛** | 采用左侧导航 232px（技能给 240px，收窄 8px 以让 1280 宽度下内容列仍有 984px）、表格行 40px（技能 36px，中文 13px 行高 20 + 上下 10px 留可读性）、间距 4/8/12/16/24/32、表格字号 13、元信息 12。**不采用** KPI 卡、多色数据色、图表、sticky 表头（避免遮挡焦点，见 Focus Not Obscured）。 |
| Status Page / Incident Management：状态绿 + 事件红 + 维护琥珀 | **采用语义** | 沿用现有 `--state-ok/warn/danger` 三组色；问题横幅仍只此一处整条变色；不采用状态页的大面积绿底/时间线图。 |
| Dashboard Data（Fira Code / Fira Sans）、Plus Jakarta Sans | **不采用字体** | 均为外部字体；Fira 只说明「mono 给数据、sans 给标签」的分工，与现有 sans/mono 双栈一致，不需要换字族。 |
| UX **Active State** | **采用** | 侧栏当前视图：`aria-current="page"` + `--action-bg` 底白字 + 600 字重；hover 用 `--surface-sunken`；不靠颜色单独区分（同时有填充 + 字重 + aria-current）。 |
| UX **Deep Linking** + **Back Button** | **采用** | `?view=all|paid|unpaid|cloud&env=all|prod|dev&attention=1`；视图/环境切换 `history.pushState`，仅看待处理用 `replaceState`，监听 `popstate` 还原；SSR 按查询参数直出。健康面板展开**不进 URL**（每次展开签票写审计，不应由深链自动触发）。 |
| UX **Sticky Navigation** + **Focus Not Obscured** | **采用** | 桌面侧栏 `position: sticky; top: 0; height: 100vh`，内容区不设固定头遮挡；<1280 顶部 app bar sticky 52px，`html { scroll-padding-top: 60px }`；焦点环不被粘性条遮住。 |
| UX **Heading Hierarchy** | **采用** | h1 页面视图标题 → h2 分区（在管节点账号 / 无在管节点账号 / 云上对账）→ h3 账号标题 → h4 健康面板标题、设备信息标题。不跳级，不拿标题做样式。 |
| UX **Touch Spacing** + **Touch Friendly** | **采用** | <768 所有可点控件最小 44px 高，相邻触控目标间距 ≥8px（导航项、工具条、按钮、details summary、复制按钮）。 |
| UX **Text Reflow and Spacing** | **采用** | 长邮箱、账号 ID、节点名、地址、错误原文 `overflow-wrap:anywhere`；不用固定高度裁切文本；行高用无单位/固定行高但高度自适应；320px 宽度与 200% 缩放不丢内容。 |
| UX **Hover States** + **Active States** | **采用** | 所有可点元素有 hover 背景变化（120ms 仅 `background-color`）与按下态；`cursor: pointer`；不位移、不缩放。 |
| UX **Focus States** + **Focus Appearance** | **采用** | 全局 `outline: 2px solid var(--focus); outline-offset: 2px`（分段按钮/侧栏项 `-2px`）；焦点色 `#E03A66` 对 `--bg` 4.05:1 ≥3:1，2px 宽度。 |
| UX **Keyboard Navigation** + **Skip Links** | **采用** | 首个 Tab 是「跳到主要内容」skip link；Tab 顺序与视觉顺序一致；抽屉打开时焦点进入并限制在抽屉内，Esc 关闭还焦点。 |
| UX **Compact Control Semantics** + **ARIA Labels** | **采用** | 导航用原生 `<a>` + `aria-current`；筛选用原生 `<button aria-pressed>` / `<input type=checkbox>`；复制按钮补 `aria-label`；抽屉按钮 `aria-expanded` + `aria-controls`。 |
| UX **Contextual Live Badge Updates** | **采用** | 筛选计数、复制反馈、云上状态用 `role="status"` / `aria-live="polite"` + `aria-atomic="true"`，文案是完整短句（「显示 8 / 8 个账号」「已复制账号 ID」），不播裸数字。 |
| UX **Loading Indicators** + **Error Messages** | **采用** | SSR 首屏无需骨架屏；按钮请求期间禁用并保留布局，云上/健康加载态 `role=status aria-busy=true`，错误 `role=alert`；不闪烁 spinner。 |
| UX **Empty States** | **采用** | 每个视图与筛选组合都有空态文案 + 下一步动作（清除筛选 / 切到另一视图），不是空白。 |
| UX **Table Handling** | **采用（卡片化而非横向滚动）** | ≥1024 表格；<1024 同一张表经 CSS 转为卡片行（v1 已实现），并补显式 ARIA table/row/cell 角色；全程不出现横向滚动。 |
| UX **Color Only** + **Color Contrast** | **采用** | 状态/撤销/告警都有文字，不单靠颜色；沿用 v1 已验证的对比度（正文 ≥4.5:1、焦点 ≥3:1）。 |
| UX **Reduced Motion** + **Excessive Motion** | **采用** | 仅 120ms 背景色过渡；`prefers-reduced-motion: reduce` 全部关闭；无入场/位移动画。 |
| UX **Mobile First** + **Breakpoint Testing** | **采用（以现有断点收敛）** | 验收宽度 320/375/768/1024/1280/1440；实现仍以 `max-width` 断点覆盖现有 CSS 结构（避免整仓重写），设计按 4 档描述。 |
| 技能通用建议「用 SVG 图标库（Heroicons/Lucide）」「cursor-pointer」「150–300ms 过渡」 | **不采用** | 无外部依赖/图标库/内联 SVG 约束；过渡统一 120ms 背景色；不引入任何图标文件。 |
| UX **Input Labels** + **No Results** + **Autocomplete**（v3 搜索） | **采用** | 搜索框有可见 label（不只 placeholder），`maxlength=100`，`aria-label` 完整；250ms debounce 后更新结果，Enter 立即触发；clear 按钮有文字与 aria-label；无结果空态显示「没有匹配『q』的账号」+ 清除搜索/筛选动作，不只显示 0。落点 §8.3.6、§8.5、§8.7。 |
| UX **Contextual Live Badge Updates** + **Active State** + **Deep Linking**（v3 搜索/排序/分页） | **采用** | 搜索/筛选结果只用一个 live region（`#filter-count`，`role=status aria-live=polite aria-atomic=true`）播报完整短句；分页摘要静态显示「第 X–Y 个，共 Z 个」；当前页 `aria-current=page`，排序/页码/搜索词全进 URL，前进后退与刷新可还原。 |
| UX **Table Handling** + **Compact Label Semantics**（v3 折叠列表） | **采用** | 不再渲染每个账号重复的 8 列表头；默认折叠摘要行，展开后节点/设备用紧凑两行列表（非宽表），<1024 自然纵向堆叠，无横向滚动。环境用静态标签而非可点 pill；只有异常/待处理使用彩色文字或状态 chip。 |
| UX **ARIA Labels** + **Keyboard Navigation** + **Focus States** + **Focus Not Obscured**（v3 折叠） | **采用** | 展开按钮 `aria-expanded` + `aria-controls`，同一时间只展开一个账号；Tab 顺序与视觉顺序一致；焦点环 2px `--focus`；展开后健康面板按钮、收起按钮、details summary 均可键盘操作；不自动把焦点移走，除非用户主动展开/收起。 |
| data-dense-dashboard（v3 列表密度） | **采用并收敛** | 采用左侧 232px 导航、4px 网格、紧凑摘要行（桌面 60–72px）、搜索/排序/分页工具条；**不采用**多色图表、KPI 卡、每账号重复表头、sticky 表头、装饰性徽章。 |

### 8.3 信息架构、导航与 URL/状态契约（v3）

#### 8.3.1 视图与 URL 契约

| 参数 | 取值 | 默认 | 语义 |
|---|---|---|---|
| `view` | `all` / `paid` / `unpaid` / `cloud` | `all` | 当前主视图：全部账号 / 已充值账号 / 未充值账号 / 云上对账；非法值回退 `all` |
| `env` | `all` / `prod` / `dev` | `all` | 账号视图的环境范围；不影响顶部问题横幅；非法值回退 `all` |
| `attention` | `1` / 缺省 | 关 | 仅看待处理（只对账号视图生效，无节点账号不参与）；其他值视为关 |
| `q` | 搜索词（trim 后最长 100 字符） | 空 | 大小写不敏感子串搜索；空串 = 无搜索；匹配规则见 §8.3.6 |
| `sort` | `attention` / `title` | `attention` | `attention` 待处理优先（默认）；`title` 账号名 A–Z；非法值回退 `attention` |
| `page` | 正整数（从 1 开始） | `1` | 当前页；非整数/小于 1 回退 `1`；超过总页数时夹到最后一页（无结果时按第 1 页处理）；`page=1` 不出现在规范 URL |

- **规范 URL**：`view=all`、`env=all`、`attention` 关、`q` 空、`sort=attention`、`page=1` 时省略对应参数；示例：`/?view=paid&env=prod&q=alice&sort=title&page=2`、`/?view=unpaid&attention=1`、`/?view=cloud`。
- **重置规则**：`view`、`env`、`attention`、`q`、`sort` 任一变化都重置 `page=1`；只有翻页改变 `page`。切到 `cloud` 时 URL 只保留 `view=cloud`，清空 `env`/`attention`/`q`/`sort`/`page`；从 `cloud` 回账号视图回到 `view=all`、`env=all`、`attention=off`、`q=""`、`sort=attention`、`page=1`。
- **无 JS 回退**：侧栏视图是真实 `<a href="?view=…">`；分页是真实 `<a href="?…&page=N">`；工具条是 `<form method="get" action="/">`（隐藏 `view/env/attention`，`q`、`sort` 作为字段，提交按钮仅在无 JS 时可见/可用）；无 JS 整页刷新后 SSR 直出正确页面、选中态、展开态（默认全折叠）与计数。
- **有 JS 增强**：视图/环境/搜索/排序/分页变化更新 URL（`view/env/sort/page` 用 `pushState`，`attention` 与搜索输入用 `replaceState`），同源 `fetch` 目标 URL（`Accept: text/html`，带 Access cookie）取回当前页 HTML，只替换账号列表面板/页面头/侧栏计数等动态区域；不整页刷新、不丢搜索框焦点；`popstate` 从 `location.search` 重新解析并拉取对应页。云上对账面板的 DOM/状态保留在页面内，切到 `cloud` 只做 `hidden` 切换；切回账号视图再拉取账号页。
- **SSR 真正分页**：Worker 只输出当前页账号摘要行及其展开内容所需数据（设备只查当前页无节点账号，见 §8.3.7），不再全量渲染所有账号卡；HTML 大小与响应时间不随总账号数线性增长。
- **保留状态**：账号手风琴展开状态与健康面板都不进 URL；任何搜索/筛选/排序/分页/视图变化都关闭当前展开账号与健康面板并 abort 在途请求；刷新后一律折叠。切换 `view=cloud` 时云上对账已核对结果/孤儿列表保留。
- **健康面板展开不入 URL**：展开会触发 `POST /ticket` 并写审计，深链自动展开会产生意外请求与审计。

#### 8.3.2 侧栏结构（桌面 ≥1280 持久显示；<1280 抽屉）

```
┌────────────────────────┐
│ Veyl 运维               │  ← 品牌区（不是 h1；h1 留给页面视图标题）
│ 运营控制台              │
│                        │
│ 账号                    │  ← 分组标签（12/16 600 --text-2）
│ █ 全部账号          26  │  ← 当前视图：--action-bg 底、白字 600、aria-current="page"
│   已充值账号        14  │
│   未充值账号        12  │
│                        │
│ 运维                    │
│   云上对账              │
│   （未来：审计日志…）    │  ← 可扩展；设计稿不渲染未实现入口
│                        │
│ ────────────────────   │
│ 已登录 ops@…      退出  │  ← Access 身份 + /cdn-cgi/access/logout
└────────────────────────┘
```

- 侧栏宽度 `232px`；背景 `--surface`，右侧 1px `--border`；主内容区背景 `--bg`。桌面 `display:grid; grid-template-columns: 232px minmax(0,1fr)`，侧栏 `position: sticky; top:0; height:100vh; overflow-y:auto`。
- 导航项高度 36px（触控/抽屉内 44px），左右 padding 12px，圆角 6px，项间距 2px；右侧计数 `font-variant-numeric: tabular-nums`，未激活 `--text-3`，激活白字 82% 不透明度（仍 ≥ 4.5:1）。
- 分组之间用 12px 间距 + 分组标签（不画分割线，保持安静）；品牌区下留 20px。
- 底部身份区 `margin-top:auto`：`已登录` 12/16 `--text-2`、邮箱 `--text-1` 500（单行省略 + `title` 完整邮箱）、退出是真实 `<a href="/cdn-cgi/access/logout">`。
- **数据驱动**：`NAV_GROUPS` 数组渲染，不写死项；新增运维入口 = 加一项 + 页面加对应 `data-view-panel` 区块 + SSR 数据；未实现入口不渲染死链。
- **侧栏计数**：`全部 = 已充值 + 未充值`（所有 `status='active' AND merged_into IS NULL` 账号，prod+dev，**不受 env/attention/q/sort/page 影响**）；读库失败时 unknown 不伪装成 0（显示 `—` 或明确未知，不并入未充值）。

#### 8.3.3 视图内容、范围与计数口径

| 视图 | 内容 | 侧栏计数 | 顶部问题横幅 |
|---|---|---|---|
| `all` 全部账号（默认） | 单一面板内的全部在管账号摘要行（有节点 + 无节点统一列表，默认按待处理优先排序） | 全部账号数（prod+dev） | 始终全量服务器问题计数（不受视图/环境/搜索/排序/分页影响），保留库内台数与「云上对账 →」入口 |
| `paid` 已充值账号 | 同上，仅已充值账号 | 已充值账号数（prod+dev） | 同上 |
| `unpaid` 未充值账号 | 同上，仅未充值账号（可能只有无节点账号） | 未充值账号数（prod+dev） | 同上 |
| `cloud` 云上对账 | 库内台数、`核对云上`、`找差异`、状态、孤儿列表；隐藏工具条与账号列表 | 不显示账号计数 | 同上（保留入口链接） |

- **已充值判定（Cora 2026-12-31 确认口径）**：
  ```sql
  EXISTS (SELECT 1 FROM topups t WHERE t.account_id = a.id AND t.status = 'paid')
  OR EXISTS (
    SELECT 1 FROM wallet_ledger w
    WHERE w.account_id = a.id
      AND w.kind = 'topup'
      AND w.amount_cents > 0
      AND w.ref_type IN ('stripe_payment', 'dodo_payment')
  )
  ```
  - 不能看 `balance_cents`；邀请奖励（`kind='topup'` 且 `ref_type='referral'`）不算已充值，归未充值但余额照常显示。
- **主列表范围**：只列 `status='active' AND merged_into IS NULL` 的账号；disabled/已合并/账号行缺失名下的未销毁 server 不进主列表，但横幅仍按全量 server 计数，notes 区显示一行非敏感提示（「另有 N 台节点属于已禁用、已合并或缺失账号，未在账号列表展示」）。
- **读库失败**：沿用 notes；读库失败不能把账号误判成未充值、不能显示 `$0.00` 或 0 台假象；侧栏计数标注未知/不计算（或仅显示已成功读取环境），notes 明示失败环境。无节点账号设备查询失败时 `devicesUnknown=true`、`deviceCount=null`、活动/刷新为 `—`，展开显示「设备读取失败」，绝不显示「0 台 / 暂无设备记录」。
- **数据现状（Cora 2026-12-31 快照）**：prod 无在管节点账号 6 个（已充值 1 / 未充值 5；有设备 5、无设备 1）；dev 无在管节点账号 1 个（已充值 1，有设备 0）。
- **计数关系**：侧栏计数为全量视图总数；工具条环境分段计数 = 当前 `view + q` 下该环境的账号数（不应用 `env` 与 `attention`）；`#filter-count` 文案「显示 X / Y 个账号」中 `X = view+env+attention+q` 匹配总数（即分页总数 Z），`Y = 当前 view 账号总数`（不受 env/attention/q 影响）；分页摘要「第 X–Y 个，共 Z 个」中 `Z = X`，`X–Y` 为当前页切片；顶部横幅始终为全量 server 快照。

#### 8.3.4 顶部问题横幅（保留并瘦身）

- 位置：主内容列最上方（侧栏右侧），横跨内容宽度；仍是页面唯一允许整条变色的区域（warn / danger / 中性，规则沿用 v1 §8）。
- 左侧：`待处理 N 台` + 分项计数（`云服务商已删除 / 失败 / 证书 / 失联 / 无版本`，0 项不显示），写数字不写形容词。
- 右侧：`库内 prod P · dev D`（常驻）+ 真实链接「云上对账 →」（`href="?view=cloud"`，无 JS 也可达）；核对云上/找差异/状态/孤儿列表移入 `cloud` 视图，横幅不再塞交互控件。
- 云上对账协议不变：`/cloud/count`、`/cloud/diff`、错误文案、`not_configured` 禁用、`truncated` 提示全部保留；只是宿主从横幅移到 `cloud` 视图面板。

#### 8.3.5 v1 → v2 → v3 决策变更

| 主题 | v1 | v2 | v3（当前设计） |
|---|---|---|---|
| 账号呈现 | 每个账号一张卡 + 每卡 8 列表头 | 账号卡 + 节点表 + 无节点卡 | **单一面板 + 默认折叠摘要行**；展开后紧凑节点/设备列表，不再重复表头/卡片墙 |
| 分区 | 无 | 在管节点账号 / 无在管节点账号两段 | 不再拆两段；统一列表默认排序：有节点且待处理（严重度）→ 其他有节点（标题）→ 无节点（最后 App 活动倒序 → 标题） |
| 排序 | 固定 | 固定 | `sort=attention`（默认）/ `title`（账号名 A–Z）；不提供「最近 App 活动」给有节点账号，避免口径混淆 |
| 搜索/分页 | 无 | 无 | `q` 搜索（邮箱/账号 ID/节点名/IP/地址/地区）、每页 20、`page` URL、SSR 只输出当前页 |
| 折叠状态 | 无 | 健康面板单开 | 账号摘要行默认折叠；同一时间只展开一个账号；展开状态与健康面板都不进 URL；任何筛选/搜索/排序/分页变化收起并关闭健康 |
| 标题层级 | h1 页面 → h2 账号 → h3 健康 | h1 视图 → h2 分区 → h3 账号 → h4 健康 | h1 视图 → h2 列表（可选 sr-only/标题「账号列表」）→ h3 账号标题 → h4 健康/设备信息标题；不跳级 |
| 视觉噪声 | 多底色卡片 | 减少底色 | 单一面板最多一层边框；行间 hairline；环境 subtle 标签；无 active 绿色 chip；只有异常/待处理使用彩色文字或状态 chip |

#### 8.3.6 搜索、排序、分页契约（v3 新增）

**搜索 `q`**
- 归一化：`q = trim(q).slice(0, 100)`；比较时 `toLowerCase()`；空串 = 不搜索；不做分词/正则，纯子串匹配。
- 匹配字段（任一命中）：账号邮箱（无邮箱时设备账户回退标题）、账号 ID、节点名称、节点 ID、节点 IP / IPv6 / 格式化节点服务地址（`ip:node_port` 或 `[ipv6]:node_port`）、节点地区（中文名与原始 slug）。不匹配余额、状态、版本、设备 ID、任何哈希、`platform/app_version`（避免把敏感/无关字段变成搜索面；设备信息仅在展开可见）。
- 作用范围：对当前 `view + env + attention` 过滤后的账号集合再过滤；搜索变化重置 `page=1`；环境分段计数按 `view + q` 重算。
- 输入交互：输入后 250ms debounce 更新 URL（`replaceState`）与结果；Enter 立即触发（清除 pending timer）；clear 按钮立即清空并重置 `page=1`；输入框有可见 `<label>`、`aria-label="搜索账号、节点或 IP"`、`maxlength=100`、`autocomplete="off"`；clear 按钮有文字「清除」与 `aria-label="清除搜索"`，空串时隐藏。
- 结果播报：`#filter-count` 为唯一 live region：`role="status" aria-live="polite" aria-atomic="true"`，完整短句「显示 X / Y 个账号」；不在每个卡片上设 live region。

**排序 `sort`**
- `attention`（默认，待处理优先）：
  1. 有节点且待处理账号：最高严重度降序（已删除 > 失败 > 证书 > 失联 > 无版本）→ 标题 → 账号 ID → prod 先于 dev → key；
  2. 其他有节点账号：标题 → 账号 ID → prod 先于 dev → key；
  3. 无节点账号：最后 App 活动降序（无活动排后）→ 标题 → 账号 ID → prod 先于 dev → key。
- `title`（账号名 A–Z）：标题大小写不敏感 A–Z → 原始标题 → 账号 ID → prod 先于 dev → key。
- 排序必须先作用于**全部匹配账号**，再分页切片；不能只在当前页内排序。排序变化重置 `page=1`，更新 URL（`pushState`）并重新拉取当前页。排序选择器放在工具条，带可见 label「排序」与 `aria-label="排序"`。

**分页 `page`**
- 每页固定 `PAGE_SIZE = 20`（写进设计/测试；不提供每页条数切换，避免 URL 与测试矩阵膨胀；25 仅作为未来可选项记录，不实现）。
- 统一账号列表分页：合并有节点/无节点账号为一个过滤+排序后的列表，按 `(page-1)*20 .. page*20` 切片；**页内再按账号类型渲染摘要行顺序**（有节点/无节点不再拆成两个独立分页区）。无节点账号仍按有节点在前、无节点在后的默认排序自然排列；不额外渲染分区标题。
- 分页条位于列表上方和下方（同一组数据，两处控件同步）：左侧「第 X–Y 个，共 Z 个」（`tabular-nums`；无结果不显示分页条），右侧紧凑控件「首页 / 上一页 / 第 P / T 页 / 下一页 / 末页」；1000 页级规模不渲染页码列表。边界按钮 `disabled`；当前页文本 `aria-current="page"`；翻页使用 `pushState`，不重置搜索/筛选/排序；无 JS 时是真实 `<a href="?…&page=N">`。
- 非法/超界 `page`：解析失败或 <1 → 1；大于总页数 → 夹到总页数（无结果按 1）；夹取后规范 URL 用 `replaceState` 修正（或 SSR 直接输出夹取后的页）。
- 无结果空态：不显示分页条；`#filter-empty` 显示「没有匹配『q』的账号。」（有搜索词）或「当前筛选下没有账号。」（无搜索词），提供「清除搜索」/「清除筛选」动作；空态使用 `role="status"` 或可见提示，不只显示 0。

#### 8.3.7 1000 用户规模与数据读取

- **推荐**：Worker 内存过滤/排序/分页，HTML 只输出当前页。理由：账号规模在 1000 量级时，每环境一次读账号行（id/kind/email/status/merged_into/balance_cents）+ 一次读 servers 行（含账号状态/余额/充值标记）仅几千行，Worker 内存按 `q`/`view`/`env`/`attention` 过滤、全局排序后切片成本低；避免为多字段 OR 搜索 + 跨表标题排序写复杂动态 SQL，且保留 prod/dev 隔离与确定性排序。
- **侧栏计数 SQL 聚合**：每环境一条聚合查询即可得到 `all/paid/unpaid`（例如 `SELECT COUNT(*) AS total, SUM(CASE WHEN ${PAID_SQL} THEN 1 ELSE 0 END) AS paid FROM accounts a WHERE a.status='active' AND a.merged_into IS NULL`）；聚合失败时该环境计数为 unknown（显示 `—`，不并入未充值）。若实现选择 Worker 内存计算计数，也必须基于完整账号集合而非当前页。
- **当前页设备批量查询**：无节点账号设备/refresh 聚合只对**当前页**无节点账号按 `IN (?,…)` 分块（≤50/块）查询，每环境每页一次，不按账号 N+1，不查历史页账号；当前页无无节点账号时跳过查询。设备查询失败只影响当前页对应账号 `devicesUnknown=true`。
- **查询次数与响应预期**：2 次 servers/账号读取 + 2 次计数聚合（或复用读取结果）+ ≤2 次 funding + ≤2 次当前页设备聚合 ≈ 6–10 条 D1 查询；当前页 20 条摘要行 HTML 约 60–150 KB（含内联 CSS/JS），Worker CPU 几毫秒，p95 目标 <100ms（不含 Access JWT 验签与网络）。不引入外部搜索服务、构建链或 CSP 变化；若未来账号 >10k 或搜索需要前缀/模糊匹配，再评估 D1 索引/FTS，不在本轮范围。

### 8.4 页面结构与区域划分（v3）

#### 8.4.1 桌面（≥1280，基准 1280 / 1440）

```
┌──────────────┬────────────────────────────────────────────────────────────────┐
│ Veyl 运维     │ ┌ 问题横幅 ─────────────────────────────────────────────────┐  │
│ 运营控制台    │ │ 待处理 3 台 · 失败 2 · 证书 1   库内 prod 12 · dev 3  云上对账 → │  │
│              │ └───────────────────────────────────────────────────────────┘  │
│ 账号          │                                                                │
│ █ 全部账号 26 │ 全部账号                                     ← h1 22/30 600     │
│   已充值账号14│ 全部在管账号，共 26 个                         ← 13/20 --text-2 │
│   未充值账号12│ ┌ 工具条（≤2 行）──────────────────────────────────────────┐  │
│ 运维          │ │ [搜索 邮箱/账号 ID/节点名/IP        ][清除]  排序 [待处理优先▾] │  │
│   云上对账    │ │ [全部 26][prod 20][dev 6] ☐ 仅看待处理      显示 26 / 26 个账号 │  │
│              │ └───────────────────────────────────────────────────────────┘  │
│              │ ┌ 账号列表面板（单一面板，仅一层边框，行间 hairline）───────────┐  │
│              │ │ 账号                 环境   摘要                余额     操作    │  │
│              │ │ alice@example.com    prod   2 台节点 · 1 待处理（证书） $12.34 展开节点（2） │
│              │ │ acct_abc123 [复制]                                                  │  │
│              │ ├───────────────────────────────────────────────────────────┤  │
│              │ │ bob@example.com      prod   1 台节点 · 正常      $0.00  展开节点（1） │  │
│              │ │ ...（每页 20 条摘要行；默认全部折叠）                          │  │
│              │ └───────────────────────────────────────────────────────────┘  │
│              │ 第 1–20 个，共 26 个       [首页][上一页] 第 1 / 2 页 [下一页][末页] │
│ ──────────── │                                                                │
│ ops@…   退出  │ notes / 读库失败说明（有才显示，role=alert 若为错误）             │
└──────────────┴────────────────────────────────────────────────────────────────┘
```

- 主内容列：`max-width: 1120px; margin: 0 auto; padding: 24px 32px 48px`；1280 宽下可用内容宽度 = `1280 - 232 - 64 = 984px`。
- 页面头不做卡片：h1 + 一行描述 + 工具条直接放在 `--bg` 上；列表是页面唯一大面板。
- 区块间距：横幅下 20px；页面头下 20px；工具条与列表之间 12px；分页条上下 12px。

#### 8.4.2 展开态（同一页面内，无第二层卡片）

有节点账号展开：
```
│ alice@example.com    prod   2 台节点 · 1 待处理（证书） $12.34  收起 │
│ ├ 节点列表（行间细线，无内嵌卡片边框）                              │
│ │ 东京 1  [active]  证书 3 天后到期             [查看健康]          │
│ │ 1 核 · 512 MB · 新加坡 1 (sgp1) · 203.0.113.7:8443 · 0.1.9 · 证书 2027-01-02 · 最后上报 12 分钟前 │
│ │ （失败行仅该行淡 danger 底；健康面板在节点下方内联展开，h4 标题 + 收起） │
│ └ 巴黎 1  [active]  ...                                   [查看健康] │
```

无节点账号展开：
```
│ erin@example.com     prod   无在管节点 · 6 台设备 · 最后 App 活动 3 天前 $0.00 收起 │
│ ├ 活动摘要：最后 App 活动 3 天前（2026-12-28 14:05 UTC） · 设备数 6 台 · 最近刷新 3 天前（…）│
│ ├ 设备列表（两行紧凑列表，非 6 列表格）                                  │
│ │ macOS  2.1.0  未撤销                                                │
│ │ 创建 2026-09-18 · 最后活动 3 天前 · 最近刷新 3 天前                  │
│ │ Windows 2.1.0 未撤销                                                 │
│ │ 创建 2026-08-01 · 最后活动 6 天前 · 最近刷新 6 天前                  │
│ └ ▸ 还有 4 台设备（原生 details）                                      │
```

- 展开/收起按钮统一在摘要行右侧，文字「展开节点（N）」/「展开设备（N）」/「收起」，`aria-expanded` + `aria-controls`；默认全部折叠，同一时间只展开一个账号。
- 无节点账号无设备：展开后显示「暂无设备记录」；`devicesUnknown=true` 时活动摘要设备数显示 `—`，展开显示「设备读取失败」，不显示 0 台/暂无设备记录。

#### 8.4.3 平板（768–1023）与手机（<768）

```
平板/手机：
[菜单] Veyl 运维      ops@…     退出       ← sticky 52px app bar
问题横幅（自然换行）
全部账号 / 描述
[搜索输入框（整行）] [清除]
[排序下拉] [全部 26][prod 19][dev 7]       ← 换行，不横向滚动
☐ 仅看待处理      显示 26 / 26 个账号
┌ 账号列表面板（单一面板）──────────────┐
│ alice@example.com                     │
│ acct_abc123 [复制]                    │
│ prod · 2 台节点 · 1 待处理（证书）      │
│ 余额 $12.34                 [展开节点（2）] │ ← 44px
│ （展开后节点/设备两行列表纵向堆叠）        │
└───────────────────────────────────────┘
第 1–20 个，共 26 个
[首页][上一页] 第 1 / 2 页 [下一页][末页]   ← 44px 触控
```

- <1280 侧栏为左侧抽屉 280px（手机 `min(320px, 100vw - 48px)`），app bar 含菜单按钮 `#nav-toggle`（`aria-expanded`/`aria-controls="sidebar"`/`aria-label="打开导航"`）、品牌、身份邮箱（省略 + `title`）、退出；抽屉内焦点陷阱/Esc/遮罩关闭由 B4 接 JS。
- <1024 列表一次性表头隐藏，摘要行纵向堆叠；<768 主内容 padding 16px，所有按钮/输入框/分页按钮/展开按钮最小 44px，相邻触控目标间距 ≥8px；工具条自然换行，页面任何宽度 `scrollWidth <= clientWidth`。

### 8.5 组件与字段（v3）

| 组件 | 职责与结构要点 |
|---|---|
| App Shell | 桌面 `grid 232px + 1fr`；<1280 单列 + sticky app bar + 抽屉/遮罩；skip link 为 DOM 首元素指向 `#main` |
| Sidebar | `<nav aria-label="主导航">`；品牌区、数据驱动 `NAV_GROUPS`、`<a aria-current="page">`、底部 Access 身份 + 退出；计数 tabular 右对齐 |
| App Bar（<1280） | 菜单按钮、品牌、Access 邮箱（省略 + `title`）、退出链接 |
| Page Header | `<h1>` 视图标题（22/30 600，≤767 20/28）+ 一行描述（13/20 `--text-2`，含账号数）+ 工具条 |
| Issue Banner | 全量问题计数 + 库内台数 + 「云上对账 →」真实链接 `?view=cloud`；warn/danger/neutral 三态沿用 v1；不放交互控件 |
| Toolbar | ≤2 行：搜索（可见 label + input + clear）、排序下拉（可见 label）、环境分段（`role=group`、`aria-pressed`、计数）、仅看待处理 checkbox、`#filter-count`（`role=status aria-live=polite aria-atomic=true`）、全量说明；cloud 视图隐藏 |
| Account List Panel | 单一面板：`--surface` + 1px `--border` + `--radius-card`；顶部一次性列头（桌面显示，<1024 隐藏）；行间 1px `--border` hairline；无阴影、无卡片套卡片 |
| Account Summary Row | 桌面 grid 列对齐：账号（邮箱 h3 14–16/600 + 账号 ID mono + 紧凑复制按钮）→ 环境 subtle 标签 → 摘要一句话（有节点「N 台节点 · 待处理（原因）」；无节点「无在管节点 · N 台设备 · 最后 App 活动 …」）→ 余额（label 小字 + 16–18/600 tabular）→ 展开按钮（`aria-expanded`、`aria-controls`、44px 触控）；不再显示 active 绿色 chip；只有异常/待处理用彩色文字或状态 chip |
| Expanded Node List | 展开后紧凑列表（非 8 列表格）：每节点两行；第一行节点名 + 状态（healthy 用中性文字/轻 chip，失败/已删除才用状态色）+ 待处理原因 + 「查看健康」按钮；第二行 muted mono 元信息「档位 · 地区 · 节点服务地址 · agent 版本 · 证书到期 (UTC) · 最后上报」；失败行只染该行 `--surface-danger`；行间 hairline；不嵌套卡片边框 |
| Expanded Device List | 展开后活动摘要一行 3 项（最后 App 活动 / 设备数 / 最近刷新，含相对时间 + UTC 绝对时间）；设备紧凑两行列表：第一行 平台 + App 版本 + 状态（未撤销/已撤销），第二行 muted mono「创建 UTC · 最后活动 · 最近刷新」；默认前 2 台，超过用原生 `<details>`「还有 N 台设备」；无设备「暂无设备记录」；读取失败「设备读取失败」；不显示设备 ID 与任何哈希 |
| Health Panel | 沿用 v1：`section[role=region][aria-labelledby]`、h4 标题、收起按钮、加载/错误/成功 KV；全局单开；展开时挂在节点下方内联，不占账号列表行；收起/Esc 还焦点；票只在内存与 Authorization 头 |
| Pagination | 列表上/下两处同步；`第 X–Y 个，共 Z 个` + 首页/上一页/第 P / T 页/下一页/末页；无结果不显示；当前页 `aria-current="page"`；边界禁用；无 JS 真实链接 |
| Empty State | 无匹配文案 + 清除搜索/清除筛选动作；读库失败 notes 不伪装成空数据；`#filter-empty` 保留 |
| Cloud Panel | 库内台数、核对云上/找差异、`#cloud-status`、`#cloud-list`、truncated 提示；`data-view-panel="cloud"` 内，`view=cloud` 显示 |
| Notes / Error | 内容区底部；读库失败/未绑定说明；错误用 `role="alert"` 或明显错误块；不显示假 0 台/假 `$0.00` |
| Copy Button | 文本按钮「复制」→「已复制/复制失败」1.5s 还原；隐藏 live region `#copy-status` 播报；不触发健康检查 |

### 8.6 视觉规范 v3

#### 8.6.1 颜色：沿用暖白 token，不新增色相

- 全部沿用 `cloudflare/admin/ui-tokens.md` §1 色值（`--bg #FAFAF8`、`--surface #FFFFFF`、`--surface-sunken #F4F4F1`、`--surface-danger #F4ECEA`、三级文字、状态色、`--action-bg #14161C`、`--focus #E03A66`）；**品牌粉 `#F6537B` 仍不出现**。
- 侧栏 `--surface` + 右边框 `--border`；主内容 `--bg`；账号列表面板 `--surface` + 1px `--border`；列表行间 `--border` hairline；展开详情背景仍 `--surface`（或极轻 `--surface-sunken` 仅用于活动摘要/节点列表内边距，不嵌套边框）。
- 环境 subtle 标签：`prod` 用 `rgba(20,22,28,.10)` 浅墨底 + `--text-1`；`dev` 用透明底 + `--text-2` + 1px `--border`；不用绿色 chip。
- 状态色只给异常/待处理：失败/已删除行 `--surface-danger` + danger 文字/chip；待处理原因 warn/danger 文字；healthy 节点用中性文字/轻 chip；每屏彩色只出现在问题横幅、状态 chip、失败行、错误文字与焦点环。
- 抽屉遮罩 `rgba(20,22,28,.40)`；无阴影、无渐变、无毛玻璃、无图表、无图标库/emoji。

#### 8.6.2 排版层级

| 角色 | 规格 | 颜色 |
|---|---|---|
| 页面标题 h1 | 22px / 30px，600（≤767：20/28） | `--text-1` |
| 页面描述 | 13px / 20px，400 | `--text-2` |
| 账号摘要标题 h3 | 14–16px / 22px，600；长邮箱换行不省略 | `--text-1` |
| 余额数字 | 16–18px / 24px，600，tabular-nums（不做大 KPI） | `--text-1` |
| 摘要句/正文 | 13px / 20px，400/500 | `--text-1` / `--text-2` |
| 节点名/设备名 | 13px / 20px，500 | `--text-1` |
| 元信息/表头/label | 12px / 16px，500 | `--text-2` / `--text-3` |
| 等宽字段 | 12px / 18px，400 | `--text-2` / `--text-3` |
| 侧栏分组标签 | 12px / 16px，600 | `--text-2` |
| 侧栏导航项 | 14px / 20px，500（激活 600，触控 44px） | `--text-1`；激活白字 |
| 健康/设备信息标题 h4 | 12px / 16px，600 | `--text-2` |

#### 8.6.3 间距、密度与几何 token

| Token | 值 | 用途 |
|---|---|---|
| `--space-1…8` | `4 / 8 / 12 / 16 / 20 / 24 / 32` | 统一 4px 网格；页面 padding 32（≥1280）/24（768–1023）/16（<768） |
| `--sidebar-w` | `232px` | 桌面侧栏；抽屉 280px（手机 `min(320px, 100vw - 48px)`） |
| `--content-max` | `1120px` | 主内容最大宽（1280 下可用 984px） |
| `--topbar-h` | `52px` | <1280 sticky app bar；`scroll-padding-top: 60px` |
| `--radius-card` | `8px` | 账号列表面板、空态、云上结果块 |
| `--radius-inner` | `6px` | 输入框、下拉、按钮、分页按钮、健康面板、导航项 |
| 摘要行高 | 桌面 `60–72px`（min-height 64px；padding `12px 16px`） | 单一面板内摘要行 |
| 列表列头 | 高 `34px`，仅一次；`--surface-sunken`、`--border-strong` 下边线 | 桌面显示，<1024 隐藏 |
| 展开节点行 | 第一行 padding `8px 0`，第二行 `2px 0 8px`，行间 1px `--border` | 紧凑两行列表 |
| 展开设备行 | 同上；活动摘要 padding `10px 0`；details summary min-height 36px（触控 44px） | 紧凑两行列表 |
| 工具条 | 两行以内，gap `8px 12px`；输入框/下拉高 30px（触控 44px） | 搜索 + 筛选 + 排序 |
| 卡间距 / 分区间距 | 12px / 20–28px | 工具条→列表、分页条 |

#### 8.6.4 视觉噪声压缩（v3）

1. **单一列表**：去掉每账号重复卡片与重复 8 列表头；单一面板、一次列头、行间 hairline，列表是唯一大块白面。
2. **默认折叠**：摘要行只保留「谁（邮箱/账号 ID）+ 环境 + 一句话摘要 + 余额 + 展开按钮」；节点/设备细节按需展开，默认页面高度可控。
3. **环境/状态降噪**：环境 subtle 标签，不抢余额和待处理；列表只含 active/未合并账号，不再显示无意义 active 绿 chip；只有待处理/失败才出现彩色文字/状态 chip。
4. **展开详情不嵌套卡片**：节点/设备两行列表用细线和留白分组，不再套第二层边框/表格；健康面板是唯一内嵌描边块。
5. **工具条两行以内**：搜索与排序一行，环境/仅看待处理/计数一行；小字只保留必要标签，不堆叠重复说明。
6. **颜色预算**：每屏彩色只允许出现在问题横幅、状态 chip、失败行、错误文字与焦点环；其余靠字号/字重/留白/底线建立层级。
7. **视觉验收**：第一眼能分辨「侧栏 → 视图标题 → 单一列表 → 折叠详情」四层；1280×800 首屏至少看到 8–10 条摘要行；任意宽度无横向滚动。

### 8.7 交互、状态与键盘（v3）

#### 8.7.1 折叠/展开与健康面板

- 账号摘要行默认全部折叠；点击/Enter/Space 展开按钮打开当前账号详情，同时收起上一个展开账号并关闭其健康面板（全局手风琴单开）；再次点击当前按钮收起。
- 展开状态与健康面板都不进 URL；切换 `view`/`env`/`attention`/`q`/`sort`/`page` 时：收起当前展开账号、关闭健康面板、abort 在途请求，再拉取/渲染新结果。
- 健康面板仍遵循 v1 状态机：全局单开、AbortController + 请求序号、7 秒超时、Esc/收起还焦点、加载 `role=status aria-busy=true`、错误 `role=alert`、票只在内存与 Authorization 头。
- 展开/收起不重新请求 Worker（详情数据已随当前页 SSR 输出；健康数据点击「查看健康」才请求 `/ticket` + 节点 MCP）。

#### 8.7.2 搜索、排序、分页与 URL 同步

- 搜索输入：输入后 250ms debounce；Enter 立即触发；clear 立即清空；每次触发重置 `page=1`，URL 用 `replaceState` 更新 `q`，同源 fetch 目标 URL 并替换账号列表面板/页面头/侧栏计数，保持搜索框焦点与光标。
- 排序：`change` 立即更新 `sort`、重置 `page=1`、`pushState`、fetch 新页；排序选择器保留焦点。
- 环境/视图/仅看待处理：变化重置 `page=1`；`view`/`env` 用 `pushState`，`attention` 用 `replaceState`；视图切换保留当前 `env`/`attention`/`q`/`sort`（`cloud` 除外，清空全部账号筛选）。
- 翻页：`pushState` 更新 `page`，fetch 新页；保留 `view/env/attention/q/sort`；滚动到列表顶部（或页面头），不重置搜索框。
- `popstate`：从 `location.search` 重新解析白名单、夹取 `page`、fetch 并渲染；非法参数回退默认；搜索框值同步为 URL 的 `q`。
- 清除筛选：`env=all`、`attention=off`、`q=""`、`page=1`（保留 `view` 与 `sort`），URL `replaceState`，焦点回到「全部」环境按钮；清除搜索只清 `q` 与 `page`，焦点回到搜索框。
- 无 JS：表单 GET 提交搜索/排序；侧栏/分页是真实链接；整页刷新后 SSR 输出正确页与选中态。

#### 8.7.3 窄屏抽屉、复制与云上对账

- 抽屉触发按钮 `<button type="button" id="nav-toggle" aria-expanded="false" aria-controls="sidebar" aria-label="打开导航">菜单</button>`；打开时焦点进入抽屉并限制，Esc/遮罩/关闭按钮关闭并还焦点；≥1280 无抽屉按钮。
- 复制账号 ID：文本按钮 `aria-label="复制账号 ID {id}"`，成功/失败 1.5s 还原，`#copy-status` 播报，不触发健康检查。
- 云上对账：`view=cloud` 显示 `data-view-panel="cloud"`，保留 `#cloud-lib`/`#cloud-check`/`#cloud-diff`/`#cloud-status`/`#cloud-list` 与 v1 协议/文案；切走再切回保留 DOM 状态；`view=cloud` 时隐藏工具条/账号列表/分页。

### 8.8 响应式汇总（v3）

| 断点 | 侧栏 | 顶栏 | 内容 | 账号列表 | 展开详情 | 触控 |
|---|---|---|---|---|---|---|
| ≥1280 桌面 | 持久 232px sticky | 无 app bar；身份在侧栏底部 | padding 32，max 1120 | 一次性列头 + 摘要行 grid 对齐，行高 60–72 | 节点/设备两行紧凑列表 | 按钮 30px；焦点环 2px |
| 1024–1279 紧凑桌面 | 抽屉 280px + 遮罩 | sticky 52px app bar | padding 24–32 | 列头 + 摘要行；可换行 | 同上 | 同桌面 |
| 768–1023 平板 | 抽屉 280px | sticky 52px app bar | padding 24 | 隐藏列头；摘要行纵向堆叠 | 两行列表 label/value | 关键按钮 ≥44px |
| <768 手机 | 抽屉 `min(320px, 100vw-48px)` | sticky 52px app bar | padding 16；摘要单列；工具条换行 | 摘要单列；展开按钮整宽 44px | 节点/设备单列；details summary 44px | 所有可点控件 ≥44px，间距 ≥8px |

- 验收宽度 320/375/768/1024/1280/1440；每档 `scrollWidth <= clientWidth`；长邮箱/账号 ID/节点名/地址/错误 `overflow-wrap:anywhere`；200% 缩放与 320px 下不裁切不重叠。
- 打印（可选）：隐藏侧栏、app bar、工具条、分页、按钮与健康面板交互控件，保留摘要行与展开详情。

### 8.9 可访问性与键盘焦点顺序（v3）

- **Landmarks**：skip link（DOM 首元素，`:focus` 可见，指向 `#main`）→ `<nav aria-label="主导航">` → `<main id="main" tabindex="-1">` → 问题横幅 `<section aria-label="问题概览">` → 账号列表面板 `<section aria-label="账号列表">`；列表用 `<ul>/<li>` 或等效语义，不伪造表格。
- **标题层级**：h1 视图标题 → h2 列表标题（可为 sr-only「账号列表」）→ h3 账号标题 → h4 健康面板/设备信息标题；不跳级；侧栏分组标签用 `<p>` + `<ul aria-labelledby>`，不占标题。
- **折叠控件**：展开按钮为原生 `<button type="button">`，`aria-expanded="true|false"`、`aria-controls` 指向详情容器 id，文字包含数量（展开节点（2）/展开设备（2）/收起）；详情容器 `hidden` 与 `aria-expanded` 同步；同一时间只展开一个。
- **焦点顺序（桌面）**：skip link → 侧栏导航 → 退出 → 横幅「云上对账 →」→ 工具条（搜索输入 → 清除 → 排序 → 环境分段 3 个 → 仅看待处理）→ 分页（上）→ 账号摘要行（复制 → 展开/收起）→ 展开详情（查看健康/收起/健康面板收起）→ 分页（下）→ 空态/清除/notes。与视觉顺序一致。
- **焦点可见**：`outline: 2px solid var(--focus); outline-offset: 2px`（分段/导航/分页按钮 `-2px`）；`scroll-padding-top: 60px`；`prefers-reduced-motion` 关闭抽屉/按钮过渡；展开/收起不抢焦点（除非用户触发按钮）。
- **ARIA 契约**：
  - 侧栏当前视图 `aria-current="page"`；环境分段 `aria-pressed`；仅看待处理原生 checkbox；抽屉 `aria-expanded` + `aria-controls`。
  - 搜索框可见 `<label>` + `aria-label`；clear 按钮文字 + `aria-label`；`#filter-count` 为唯一结果 live region（`role=status aria-live=polite aria-atomic=true`，完整短句）；分页摘要静态 `tabular-nums`，当前页 `aria-current="page"`；边界按钮 `disabled`。
  - 账号摘要行 `<article>` 或 `<li>`，标题 id 与 `aria-labelledby` 关联；复制按钮 `aria-label="复制账号 ID {id}"`；`#copy-status` `role=status aria-live=polite aria-atomic=true`。
  - 健康面板 `section[role=region][aria-labelledby]` 指向 h4；触发按钮 `aria-expanded`/`aria-controls`/`aria-label`；加载 `role=status aria-live=polite aria-busy=true`；错误 `role=alert`。
  - 状态不单靠颜色：待处理原因/失败 chip/撤销状态都有文字。
- **触控**：<768 所有可点目标 ≥44px，相邻目标间距 ≥8px；不依赖 hover 才能发现操作。
- **对比度**：沿用 v1 已验证组合；侧栏激活白字 on `#14161C` 18.1:1；焦点 `#E03A66` ≥3:1；禁用文字 `--text-3`。

### 8.10 实现约束与新增约束（v3）

- 不改 Cloudflare Access、CSP（仍 `default-src 'none'` + nonce + `connect-src 'self' https://*:32100`）、`wrangler.jsonc`、`cloud.ts`、`ticket.ts` 协议；不引入外部服务、构建链、外部字体/CDN/图标/图片；不新增依赖。
- `client.ts` 仍通过 `consoleClient.toString()` 内联，必须自包含；无构建步骤；`keep_names:false` 不变。
- 搜索/排序/分页的数据契约由 B1.5 定，页面结构由 B2/B3 定，客户端交互由 B4 定；B2/B3 改 `render.ts` 必须串行评审，不并行派给两个会话。
- SSR 只输出当前页账号；不得在 HTML 中输出全部账号数据或设备 ID/哈希；不得因分页改变 prod/dev 隔离、金额/档位/地区/地址/健康/云上协议。
- 读库失败不伪装成未充值、`$0.00`、0 台或空列表；unknown 计数不并入未充值。

### 8.11 实现拆批建议（v3，每批 2–4 文件）

> 按 CLAUDE.md 派活约定：一次一批、按文件边界切，每批交付 → review → 按 review 改 → 再开下一批。均不 commit、不跑构建/整树测试、不启动 App；B2 实现仍暂停等待用户确认原型。

| 批次 | 文件（2–4 个） | 交付内容 | 验收口径 | 不要动 |
|---|---|---|---|---|
| B1 数据与视图模型（已完成，需 B1.5 增量） | `cloudflare/admin/src/views.ts`、`index.ts`、`test/views.test.ts` | SSR 解析 `view/env/attention`；已充值/未充值口径；主列表过滤 disabled/合并；无节点设备批量查询；时间/平台/撤销纯函数；视图/环境计数模型 | 现有 128 个 admin 测试全绿；口径见 §8.3.3 | 不改 CSS/页面结构、client/cloud/ticket/wrangler |
| **B1.5 搜索/排序/分页数据层增量** | `cloudflare/admin/src/views.ts`、`index.ts`、`test/views.test.ts` | `parseViewQuery` 增加 `q/sort/page` 白名单与夹取；统一账号列表（有节点+无节点）过滤/搜索/默认排序/标题排序/全局排序后分页（PAGE_SIZE=20）；侧栏计数聚合（unknown 不并入 unpaid）；当前页无节点设备聚合（只查当前页账号）；空结果与非法 page 回退；测试 | URL 契约、搜索字段/大小写/trim、默认排序与 title 排序、全局排序再分页、1000 用户查询次数、读库失败 unknown、当前页设备不 N+1、无敏感字段/设备 ID | 不改 `render.ts`/`client.ts`/云上/健康协议 |
| **B2 页面壳与单一列表面板（v3 增量）** | `cloudflare/admin/src/render.ts`、`ui-tokens.md`、`test/console.test.ts` | v2/v3 CSS token；App Shell、侧栏、<1280 app bar、Page Header、瘦身横幅、两行工具条（搜索/排序/环境/attention/计数）、单一面板 + 一次列头 + 默认折叠摘要行、展开按钮 aria、SSR 只输出当前页、分页条（上/下）、无结果空态、cloud 面板保留 ID 并可切换显示；skip link；h1/h2/h3 层级；无外部资源/无阴影渐变 | 1280/768/375 无横向滚动；侧栏 active；搜索/排序/分页 DOM 与 URL 初始态；SSR 只渲染当前页；摘要行默认折叠；无重复 8 列表头；banner 计数与库内台数保留；cloud 面板 ID/行为保留；测试 | 不改 `index.ts`/`views.ts`/`client.ts`/`cloud.ts`/`ticket.ts`/`wrangler.jsonc` |
| **B3 折叠详情、节点/设备列表与健康面板** | `cloudflare/admin/src/render.ts`、`test/console.test.ts`、`test/health-panel.test.ts` | 展开详情 DOM/CSS：有节点两行紧凑节点列表（名称/状态/待处理原因/查看健康 + mono 元信息行）、失败行淡 danger 底；无节点活动摘要 + 两行设备列表（前 2 台 + details「还有 N 台设备」、无设备「暂无设备记录」、devicesUnknown「设备读取失败」）；健康面板 h4/ARIA；不展示设备 ID/哈希；金额/档位/地区/地址/转义规则保持 | 展开/收起单开（B4 接 JS 前 SSR/结构正确）；节点/设备字段完整；1280/768/375 无横向滚动；健康面板/票安全语义回归；不出现重复表头/卡片墙 | 不改 `index.ts`/`views.ts`/`client.ts` 状态机、云上协议 |
| **B4 客户端交互与深链（v3 增量）** | `cloudflare/admin/src/client.ts`、`test/health-panel.test.ts`、`test/console.test.ts` | 账号手风琴单开与切换时收起/关闭健康/abort；搜索 250ms debounce/Enter/clear、结果 live region、保持焦点；排序/分页/视图/环境/attention URL 同步（push/replace/popstate）与同源 fetch 局部替换；重置 page=1；抽屉开关/焦点陷阱/Esc/遮罩/滚动锁；复制 live region；清除筛选焦点；健康面板 h4 兼容；无 JS 表单/链接 | 搜索/排序/分页/视图/环境/attention 深链、刷新、前进后退还原；切换收起展开项并关闭健康；fetch 不整页刷新、不丢焦点；非法/超界 page 回退；抽屉焦点不逃逸；复制播报；健康手风琴/取消/焦点回归全部回归通过 | 不改 `index.ts`/`views.ts`、不改云上协议、不改 `render.ts` 结构（DOM 契约先对齐） |
| **B5 云上对账独立视图** | `cloudflare/admin/src/render.ts`（Cloud Panel 结构/样式）、`client.ts`（云上状态 live region/按钮恢复）、`test/cloud-panel.test.ts`、`test/console.test.ts` | `?view=cloud` 视图与 Cloud Panel；横幅只留库内台数 + 链接；`#cloud-status` 改 `role=status aria-live=polite aria-atomic=true`；保留全部错误/truncated/not_configured 行为；切走再切回保留对账 DOM 状态 | `/cloud/count`、`/cloud/diff` 协议与文案不变；核对中禁用/恢复；未配置保持禁用；孤儿字段不变；状态可被读屏播报 | 不改 `cloud.ts`、不改 `index.ts` 路由 |

- 批次关系：B1.5 是 B2/B3/B4 的前置数据契约；B2 与 B3 都改 `render.ts`，必须串行评审；搜索/排序/分页不单开 B2.5，避免与 B2 改同一批文件、同一批测试造成并行冲突。B1.5 可先于 B2 评审/实现，B2 等原型确认后再开工。

### 8.12 v3 验收清单

**功能保留（逐条验收）**
- [ ] Cloudflare Access 验签拒绝缺失/伪造 JWT；页面显示 Access 邮箱；退出仍为 `/cdn-cgi/access/logout`。
- [ ] 顶部问题横幅计数口径不变（待处理/已删除/失败/证书/失联/无版本），全量不受视图/筛选/搜索/排序/分页影响；库内 prod/dev 台数保留；「云上对账 →」真实链接 `?view=cloud`。
- [ ] 云上对账：`/cloud/count`、`/cloud/diff`、错误文案、`not_configured` 禁用、孤儿字段、`truncated` 提示全部保留；入口在 `?view=cloud`；切走再切回不丢对账状态。
- [ ] 签只读票与健康手风琴：全局单开、Esc/收起还焦点、请求取消/竞态、加载/错误态、票不入 DOM/URL/storage/console、每次展开签票写审计；切换展开账号/视图/筛选/搜索/排序/分页时关闭健康并 abort。
- [ ] 环境筛选、仅看待处理、复制账号 ID、金额/档位/地区/地址展示、prod/dev 隔离、缺失值中性色、HTML 转义、CSP、`keep_names:false`、`client.toString()` 自包含全部保留。
- [ ] 已充值判定：`topups.status='paid'` 为主，`wallet_ledger.kind='topup' AND amount_cents>0 AND ref_type IN ('stripe_payment','dodo_payment')` 兜底；不看 `balance_cents`；邀请奖励归未充值但余额照常显示；disabled/已合并账号不进主列表（其服务器问题仍计入横幅并在 notes 提示）。
- [ ] 无节点账号：最后 App 活动（设备级 `MAX(devices.last_seen_at, refresh MAX(used_at), refresh MAX(created_at))` 取账号最大，refresh 30 天裁剪后 `devices.last_seen_at`/`created_at` 兜底，不用 `accounts.created_at`，不计 `mobile_tokens.last_used_at`）；设备数/最近刷新；平台/App 版本（含 unknown）/创建 UTC/最后活动/最近刷新/状态；前 2 台 + details「还有 N 台设备」；无设备「暂无设备记录」；读取失败「设备读取失败」；不展示设备 ID/哈希。

**v3 布局、折叠、搜索、排序、分页与响应式**
- [ ] 单一面板账号列表：不再每账号一张卡/重复 8 列表头；桌面一次性列头仅出现一次；行间 hairline；默认全部折叠；摘要行显示邮箱/账号 ID/环境 subtle 标签/一句话摘要/余额/展开按钮；不显示 active 绿 chip；只有待处理/失败才用彩色文字或状态 chip。
- [ ] 展开手风琴：同一时间只展开一个账号；展开/收起按钮 `aria-expanded`/`aria-controls`，文字「展开节点（N）」/「展开设备（N）」/「收起」；展开状态与健康面板不进 URL；切换 view/env/attention/q/sort/page 收起并关闭健康。
- [ ] 有节点展开：紧凑两行节点列表（名称/状态/待处理原因/查看健康 + 档位·地区·地址·版本·证书 UTC·最后上报）；失败行只染该行淡 danger 底；不嵌套卡片边框；健康面板内联展开（单开/收起/加载错误/票安全）。
- [ ] 无节点展开：活动摘要 3 项（相对 + UTC）；设备两行紧凑列表；默认前 2 台 + details；无设备/读取失败态正确；不显示设备 ID/哈希。
- [ ] 搜索 `q`：邮箱/账号 ID/节点名/节点 ID/IP/地址/地区，大小写不敏感、trim、空串无搜索；250ms debounce、Enter 立即、clear 按钮、可见 label/aria-label、`#filter-count` live region；搜索对当前 view+env+attention 生效并重算环境计数；重置 page=1。
- [ ] 排序 `sort`：`attention`（默认：待处理严重度→其他有节点标题→无节点活动倒序→标题）与 `title`（账号名 A–Z）；工具条可见 label/aria-label；排序作用于全部匹配账号再分页；排序变化重置 page=1 并同步 URL。
- [ ] 分页 `page`：每页 20 固定；统一列表分页；`第 X–Y 个，共 Z 个` + 首页/上一页/第 P / T 页/下一页/末页；1000 页级不渲染页码列表；边界禁用；非法/超界 page 回退/夹取；无结果不显示分页并显示空态动作；无 JS 链接/表单可用。
- [ ] URL/状态：`view/env/attention/q/sort/page` 白名单、规范 URL 省略默认值；深链/刷新/前进后退还原；切 cloud 清空账号参数；有 JS 同源 fetch 局部更新、保持搜索焦点；无 JS 整页可用。
- [ ] 1000 用户规模：侧栏计数 SQL 聚合（或全量内存计数，不基于当前页）；搜索/过滤/排序在 Worker 内存执行后分页；HTML 只输出当前页；设备只查当前页无节点账号；查询次数约 6–10 条；无外部服务/构建链/CSP 变化。
- [ ] 响应式：1280/1024/768/375/320 无横向滚动；<1024 隐藏列头、摘要行纵向堆叠；<768 单列、所有可点控件 ≥44px、间距 ≥8px；工具条 ≤2 行；长邮箱/ID/地址/错误换行不撑破。
- [ ] 可访问性：skip link；h1→h2→h3→h4 不跳级；焦点顺序与视觉一致；焦点环 2px `--focus`；分页当前页 `aria-current`；空态有动作；状态不单靠颜色；`prefers-reduced-motion` 无动画；读库失败不伪装成未充值/`$0.00`/0 台/空列表。
- [ ] 视觉约束：暖白 token；无阴影、无渐变、无毛玻璃、无图标库/emoji/外链资源；品牌粉不出现；单一面板最多一层边框；展开详情不嵌套卡片。

---

## 附录 A：关键 DOM 语义草图（v1 历史，v2 以 §8 为准）

```html
<main>
  <div class="topbar">
    <h1>Veyl 运维</h1>
    <p class="who">… Access email + logout …</p>
  </div>
  <section class="banner" aria-label="问题概览">… counts + cloud reconciliation …</section>
  <div id="cloud-list" class="ticket cloud-list" hidden></div>
  <section class="account-toolbar" aria-label="账号总览筛选">
    <span class="toolbar-title">账号总览</span>
    <div class="filter-env" role="group" aria-label="环境">
      <button type="button" class="seg-btn" id="filter-all" data-filter-env="all" aria-pressed="true">全部<span class="seg-count num">…</span></button>
      …
    </div>
    <label class="filter-attention"><input type="checkbox" id="filter-attention"> 仅看待处理</label>
    <span class="filter-count num" id="filter-count" aria-live="polite">显示 N / N 个账号</span>
    <span class="filter-note">顶部统计为渲染时全量</span>
  </section>
  <p class="empty note filter-empty" id="filter-empty" hidden>当前筛选下没有账号。<button type="button" class="btn btn-text" id="filter-clear">清除筛选</button></p>

  <section id="accounts" aria-label="账号总览">
    <article class="account-card" data-env="prod" data-account-key="prod:acct_abc" data-attention="0"
             aria-labelledby="account-title-0">
      <header class="account-head">
        <div class="account-id">
          <div class="account-title-row">
            <h2 id="account-title-0">alice@example.com</h2>
            <span class="chip chip-prod">prod</span>
            <span class="chip chip-ok">active</span>
          </div>
          <p class="account-meta">账号 ID <code class="mono id">acct_abc</code>
            <button type="button" class="btn btn-text copy-btn" data-copy="acct_abc">复制</button></p>
        </div>
        <div class="account-balance">
          <span class="balance-label">余额</span>
          <strong class="balance-value num">$12.34</strong>
          <span class="balance-meta"><span>2 台节点</span>
            <span class="attention warntext">· 1 台待处理（证书）</span></span>
        </div>
      </header>
      <div class="node-table-wrap">
        <table class="node-table">
          <caption class="sr-only">alice@example.com 的节点</caption>
          <thead><tr>
            <th scope="col">节点</th><th scope="col">环境</th><th scope="col">状态</th><th scope="col">agent 版本</th>
            <th scope="col">节点服务地址</th><th scope="col">证书到期 (UTC)</th><th scope="col">最后上报</th><th scope="col">操作</th>
          </tr></thead>
          <tbody>
            <tr class="node-row">
              <td class="cell-node" data-label="节点">… node name + meta …</td>
              … 其余字段单元格带 data-label …
              <td class="cell-action"><button type="button" class="btn" data-health data-env="prod"
                    data-server="srv_abc" data-url="https://203.0.113.7:32100/mcp" data-name="东京 1"
                    aria-expanded="true" aria-controls="health-panel-prod-srv_abc"
                    aria-label="收起 东京 1 的健康">收起健康</button></td>
            </tr>
            <tr class="health-row">
              <td colspan="8">
                <section id="health-panel-prod-srv_abc" class="health-panel"
                         role="region" aria-labelledby="health-title-prod-srv_abc">
                  <div class="panel-head">
                    <h3 id="health-title-prod-srv_abc">节点健康 · 东京 1</h3>
                    <button type="button" class="btn btn-text" data-health-close
                            aria-label="收起 东京 1 的健康信息">收起</button>
                  </div>
                  <div class="panel-body">
                    <div class="note panel-status" role="status" aria-live="polite" aria-busy="true">正在读取节点健康…</div>
                  </div>
                </section>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </article>
  </section>

  <details class="idle-accounts">
    <summary>无在管节点账号 4 个</summary>
    <div class="idle-list">
      <div class="idle-row">
        <span class="idle-title">idle@example.com</span> …
        <span class="idle-balance num">余额 $0.05</span>
      </div>
    </div>
  </details>
  <p class="note">notes…</p>
</main>
```

> 实现注记：窄屏不渲染 `<article class="node-card">` 或 `<dl>` 双套 DOM；页面只输出这一套 `<table class="node-table">`，`@media (max-width:1023px)` 用 CSS 将 `.node-row` 转为卡片（`data-label` 作为标签），健康面板始终是展开节点后的 `tr.health-row`。

## 附录 B：状态机简图

```
                 activate(A)
     closed ───────────────────────► loading_ticket(A)
       ▲                                   │  POST /ticket ok
       │ abort/cancel/close                ▼
       │                              loading_node(A) ──(200/parse)──► open_success(A)
       │                                   │  (error/timeout/401/format)   │
       │                                   ▼                               │
       │                              open_error(A) ◄──────(re-read)───────┘
       │                                   │
       └──── activate(same) / Esc / close ─┴──── activate(B) ──► loading_ticket(B) (A aborted/removed)
```

- 所有异步回调都先比较 `seq === currentSeq`；不等于当前值则直接 return。
- 全局仅一个活动面板；关闭面板销毁其 DOM，不留隐藏的旧健康数据。
