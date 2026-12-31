# veyl-admin 第一屏：配色与视觉规范

> 日期：2026-11-28（2026-12-31 更新：同步账号总览/健康面板实际实现的几何 token 与组件样式约束；颜色表未改）
> 适用：`cloudflare/admin` 这个 Worker 服务端直出的 HTML（无前端框架、无构建步骤）。
> 定位：一张**体检表**，不是仪表盘。一屏看完所有机器，只关心「谁不正常」。
> 依据：`ui-ux-pro-max` 的 `typography` 命中 **Minimal Swiss（Inter 单字族）**，与本页目标一致；`color` 命中的中性浅色系只作参考，最终色值**全部取自 Veyl 客户端 `src/styles/app.css` 已有 token**，不引入第二套色板。

---

## 0. 被否掉的建议与原因

`--design-system` 对本查询返回的是 **Dark + Glassmorphism**（背景 `#0F172A`、毛玻璃、Z 轴层次）。它违反了三条硬约束：浅色、不要卡片墙、不要阴影堆叠，所以**不采用**。本页保持浅色、无阴影、无大面积色块，以账号卡/节点表与一条横幅为主。

同理不采用状态页那套「大面积绿底」：整页彩色会让真正的告警淹没在色彩里。

---

## 1. 颜色 token

所有值都是 Veyl 客户端已有颜色的原值或其透明叠加，未新造色相。

### 1.1 背景与分隔

| Token | 值 | 用途 | 说明 |
|---|---|---|---|
| `--bg` | `#FAFAF8` | 页面底色 | 与客户端 `--canvas` 相同 |
| `--surface` | `#FFFFFF` | 表格纸面、签票结果块 | 表格是本页唯一的大面积白色 |
| `--surface-sunken` | `#F4F4F1` | 表头行底 | |
| `--surface-danger` | `#F4ECEA` | 失败行整行底色 | `--red` 7% 叠在 `--bg` 上 |
| `--border` | `rgba(20,22,28,.10)`（实心约 `#E8E8E8`） | 表格行分隔线 | 与客户端 `--hair` 相同 |
| `--border-strong` | `rgba(20,22,28,.18)`（实心约 `#D5D5D6`） | 表头下边线、按钮描边、结果块描边 | 与客户端 `--hair-strong` 相同 |

### 1.2 文字（三级 + 缺失）

| Token | 值 | 对比度 | 用途 |
|---|---|---|---|
| `--text-1` | `#14161C` | 17.3:1 / `--bg` | 机器名称、按钮文字、正文重点 |
| `--text-2` | `#5B5850` | 6.8:1 / `--bg` | 列头、次要数值、说明文字 |
| `--text-3` | `#6E6A62` | 5.15:1 / `--bg`；5.38:1 / 白 | 元信息、ID、时间戳 |
| `--text-missing` | `#6E6A62` | 同上 | **仅用于缺失值**，见 §6 |

三级之外**不再有第四级灰**。再淡就过不了 4.5:1，也会让「缺失」和「次要」混为一谈。

### 1.3 主色、链接与状态

| Token | 值 | 对比度 | 用途 |
|---|---|---|---|
| `--action-bg` | `#14161C` | 白字 18.1:1 | 主按钮底（墨色，不是品牌粉） |
| `--action-bg-hover` | `#2A2D36` | 白字 13.75:1 | 主按钮悬停 |
| `--action-text` | `#FFFFFF` | — | 主按钮文字 |
| `--link` | `#C2185B` | 5.62:1 / `--bg` | **只用于真正的链接**（如节点 ID 可跳转时） |
| `--focus` | `#E03A66` | 4.05:1 / `--bg` | 焦点环（非文本对比需 ≥3:1，通过） |
| `--state-ok-bg` | `#E6EEE9` | 文字 6.33:1 | 正常状态 chip 底 |
| `--state-ok-text` | `#14613D` | — | 正常状态文字 |
| `--state-warn-bg` | `#F2EEE4` | 文字 6.03:1 | 待处理状态 chip 底 / 横幅底 |
| `--state-warn-text` | `#7A5100` | — | 待处理文字 |
| `--state-danger-bg` | `#F4ECEA` | 文字 6.93:1 | 失败状态 chip 底 / 失败行底 |
| `--state-danger-text` | `#8F2F26` | — | 失败文字 |

**品牌粉 `#F6537B` 在本页完全不出现。** 客户端里它只做装饰；体检表上任何非语义的颜色都会稀释告警信号。

---

## 2. 排版

| Token | 字体与字号 | 用途 |
|---|---|---|
| `--font-sans` | `Inter, -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif` | 全页正文 |
| `--font-mono` | `"SF Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace` | 节点/账号 ID、agent 版本、IP:port、节点服务地址、健康面板值 |
| `--text-title` | 15px / 22px，600 | 账号标题（页面 h1 实际为 18px/26px 600，见下方补充） |
| `--text-body` | 14px / 22px，400 | 横幅、按钮、说明 |
| `--text-cell` | 13px / 20px，400 | 表格数值 |
| `--text-meta` | 12px / 16px，500 | 列头、chip 文字、时间 |
| `--text-mono` | 12px / 18px，400 | ID / 版本 / 地址 / 健康面板值 |

规则：

- 13px 是**数据的最低字号**；12px 只给列头与元信息，绝不用于必须读准的值。
- 证书到期日、最后上报时间加 `font-variant-numeric: tabular-nums`，数字列上下对齐。
- mono 列不加 `letter-spacing`，等宽字本身已有字距。
- Inter 建议自托管 woff2，不从第三方 CDN 取：这是 Access 后面的管理页，少一个外部请求少一处依赖。

**2026-12-31 实际实现补充**：页面 `h1` 为 18px/26px 600；账号标题 `h2` 为 15px/22px 600（对应 `--text-title`）；余额 `.balance-value` 为 20px/28px 600、`tabular-nums`。JWT 不进入页面，`--font-mono` 用于节点/账号 ID、版本、地址与健康面板值。

---

### 2.1 几何 token（实际实现）

| Token | 值 | 用途 |
|---|---|---|
| `--radius-card` | `10px` | 账号卡 `.account-card`、空态 `.empty`、无节点账号折叠区 `.idle-accounts` |
| `--radius-inner` | `6px` | 按钮 `.btn`、环境分段容器 `.filter-env`、健康面板 `.health-panel`、结果块 `.ticket` |

- 未新增 `--space-*` CSS 变量：间距直接使用 4px 网格上的字面量 px（常见 `4 / 6 / 8 / 10 / 12 / 14 / 16 / 18 / 20 / 24 / 32`，按组件取值）；设计稿中的 `--space-1..8` 未落地。
- chip 与 `.btn-text` 文本按钮保持 `4px` 圆角；不引入更大圆角。

---

## 3. 表格规格

| 项 | 值 |
|---|---|
| 行高 | `44px`（`td` 设 `height: 44px`、`vertical-align: top`；行内按钮 30px，窄屏操作按钮 44px） |
| 单元格内边距 | `10px 12px`（窄屏响应式行内改为 `3px 0`，见 §3.2） |
| 表头高度 | `36px`，`background: var(--surface-sunken)`，`padding: 0 12px` |
| 表头文字 | `--text-meta`、`--text-2`、`border-bottom: 1px solid var(--border-strong)`、`white-space: nowrap` |
| 行分隔 | `border-bottom: 1px solid var(--border)`；最后一行不加 |
| 斑马纹 | **不用**。44px 行高 + 分隔线已经够扫读，斑马纹会与失败行底色打架 |
| 表格容器 | 放在账号卡 `.account-card` 内（`.node-table-wrap`）；表格本身**不要**外框、阴影、圆角，边框与圆角由账号卡承担 |
| 横向溢出 | 桌面不横向滚动，单元格内换行优先；`<1024px` 用同一张表经 CSS 转为响应式行卡片（见 §3.2），**不用** `overflow-x: auto` |

列与字体的对应（桌面 8 列，`th scope="col"`）：

| 列 | 字体 / 颜色 |
|---|---|
| 节点（名称 + 节点 ID/档位/地区 meta） | `--text-cell` / `--text-1` / 500；meta 用 `--text-mono` / `--text-3` 或 `--text-2` |
| 环境 | chip（§4） |
| 状态 | chip（§4）；`云服务商已删除` 用 danger |
| agent 版本 | `--text-mono` / `--text-2`；缺失 `--text-missing` |
| 节点服务地址 | `--text-mono` / `--text-2`；缺失 `--text-missing` |
| 证书到期 (UTC) | `--text-cell` / tabular-nums；临近或已过按 §7 上色 |
| 最后上报 | `--text-cell` / tabular-nums；超时按 §7 上色 |
| 操作 | 次按钮 `.btn`（§5）；无 IP/控制端口时禁用 |

### 3.1 账号卡与节点表样式约束（实际实现）

| 元素 | 规格 |
|---|---|
| 账号卡 `.account-card` | `background: var(--surface)`、`border: 1px solid var(--border)`、`border-radius: var(--radius-card)`、`overflow: hidden`；卡间垂直间距 16px（`#accounts` flex column gap）；无阴影、不整卡上色 |
| 账号头 `.account-head` | `background: var(--surface-sunken)`、`padding: 18px 24px`（≤1023px 16px）、`border-bottom: 1px solid var(--border)`、flex wrap、`gap: 16px`、两端对齐 |
| 账号标题/元信息 | 标题 `h2` 15/22 600、`overflow-wrap:anywhere`；`.account-meta` 12/16 500 `--text-2`；账号 ID `.mono.id` 用 `--text-3`；复制按钮 `.btn.btn-text.copy-btn` 高 24px，成功「已复制」/失败「复制失败」1.5s 后还原「复制」，无 toast |
| 余额块 `.account-balance` | 右对齐纵向 flex、gap 2px；标签与摘要 12/16 500 `--text-2`；数值 `.balance-value` 20/28 600 tabular-nums；窄屏改为左对齐并占满一行 |
| 节点表 `.node-table` | 宽 100%、`border-collapse: collapse`、13/20；`th` 高 36px、padding `0 12px`、`--surface-sunken` 底、`--border-strong` 下边线；`td` 高 44px、padding `10px 12px`、`vertical-align: top`、`--border` 下边线；失败行 `tr.is-failed td` 背景 `--surface-danger` |
| 工具条 `.account-toolbar` | 13/20、flex wrap、gap `10px 16px`、margin-top 16px；环境分段容器 `.filter-env` 用 `--radius-inner`、1px `--border-strong` 描边；`.seg-btn` 高 30px、padding `0 12px`、`aria-pressed="true"` 用 `--action-bg` 白字；计数/说明 12/16 `--text-2` |
| 无节点账号 `.idle-accounts` | 造型同账号卡（`--surface` + 1px `--border` + `--radius-card`）；`summary` `min-height: 44px`、padding `10px 16px`、13/20 500；`.idle-row` flex wrap、padding `10px 0`、顶部 1px `--border` 分隔；余额 `.idle-balance` 13/20 `--text-2`、靠右、nowrap，窄屏取消 `margin-left:auto` |
| 焦点/过渡 | `.btn:focus-visible` 用 `outline: 2px solid var(--focus); outline-offset: 2px`；`.seg-btn:focus-visible` 同样 outline 但 `outline-offset: -2px`；`.btn` 只过渡 `background-color 120ms`，`prefers-reduced-motion` 下关闭过渡 |

### 3.2 响应式约束（单套表格 DOM + CSS 卡片）

- 断点：`@media (max-width: 1023px)` 与 `@media (max-width: 639px)`；只输出一套 `<table class="node-table">` DOM，不渲染 `<article class="node-card">` / `<dl>` 第二套结构，不出现横向滚动条。
- `≤1023px`：`main padding: 24px`；工具条 gap `8px 12px`；`.account-head padding: 16px`；余额块 `align-items: flex-start; text-align: left; flex-basis: 100%`。
  - `.node-table, tbody, tr, td` 变 `display: block; width: 100%`，`thead` 隐藏；
  - `tr.node-row` 作为卡片：`padding: 12px 16px`、底部 1px `--border`（最后一行不加）；失败行 `background: var(--surface-danger)`、内部 `td` 背景透明；
  - `tr.node-row td` 用 grid `88px minmax(0, 1fr)`、gap 8px、padding `3px 0`、无边框；`td::before { content: attr(data-label) }` 输出 12/18 500 `--text-2` 标签；
  - `td.cell-node` 与 `td.cell-action` 取消标签并改 block；节点格 `padding: 0 0 8px`，操作格 `padding-top: 10px`，操作按钮整宽高 44px、`line-height: 42px`；
  - `tr.health-row` 为 block、`padding: 0 16px 12px`、底部 1px `--border`、`--surface` 底；其 `td` padding/边框/底色归零；
  - `.idle-row` 顶对齐，`.idle-balance` 取消靠右。
- `≤639px`：`main padding: 16px`；`.btn, .seg-btn { min-height: 44px }`，`.seg-btn` 高 44px / 行高 42px；`.btn-text { height: auto; min-height: 44px; padding: 0 12px }`；`.filter-attention { min-height: 44px }`；`.account-head` padding 16px。

### 3.3 健康面板样式约束（实际实现）

| 元素 | 规格 |
|---|---|
| 面板行 `.health-row td` | 面板挂在节点行后同一张表内；桌面 padding `10px 12px 12px`、背景 `--surface`；窄屏 `.health-row` 为 block 且 `padding: 0 16px 12px`，内部 `td` 无 padding/边框/底色 |
| 面板容器 `.health-panel` | `background: var(--surface)`、`border: 1px solid var(--border-strong)`、`border-radius: var(--radius-inner)`、`padding: 12px 14px`；无阴影 |
| 标题行 `.panel-head` | flex 两端对齐、gap 12px、margin-bottom 8px；`h3` 12/16 500 `--text-2`（「节点健康 · {name}」）；右侧 `.btn.btn-text` 收起按钮（窄屏触控 ≥44px） |
| 加载/错误 | 加载 `.note.panel-status`：13/20 `--text-2`、`role=status aria-live=polite aria-busy=true`；错误 `.panel-error`：`role=alert`，`h4` 12/16 600 `--text-1`，`.err` 13/20 `--state-danger-text` on `--state-danger-bg`、padding `6px 10px`、圆角 4px；补充 `.note` 12/20 |
| 成功 KV | `.kv` grid `minmax(96px, max-content) minmax(0, 1fr)`、gap `2px 16px`、12/20；`.k` `--text-2`；`.v` `--text-1`、等宽、`word-break: break-all`；缺失用 `.missing`，告警/危险沿用状态文字色 |
| 交互约束 | 全局同一时间只展开一个面板；收起即移除 `tr.health-row`；`section[role=region][aria-labelledby]` 指向 `h3`；触发按钮维护 `aria-expanded` / `aria-controls`；JWT 只在内存与 Authorization 头，不进入面板 DOM，不提供 JWT 复制按钮 |

---

## 4. 环境标签与状态：只用底色 + 文字色

统一 chip：`height 20px`、`padding 0 6px`、`border-radius 4px`、`font: var(--text-meta)`、`line-height: 20px`、无图标、无边框（danger 行内除外）。

| 标签 | 底色 | 文字色 | 说明 |
|---|---|---|---|
| `prod` | `rgba(20,22,28,.10)`（约 `#E3E3E2`，`--text-1` 对比 14.08:1） | `--text-1` | 底色更实：出错代价最高的一类，视觉上「更重」 |
| `dev` | `transparent` | `--text-2`，加 `1px solid var(--border)` 描边 | 描边而不是底色，保持轻 |
| `active` | `--state-ok-bg` | `--state-ok-text` | |
| `installing` | `--state-warn-bg` | `--state-warn-text` | |
| `failed` | `--state-danger-bg` | `--state-danger-text` | |

全部靠色相 + 明度区分，不引入第三种维度（不加图标、不加圆点、不加左侧色条）。当前账号/节点状态：`active`→ok；`disabled`、`已合并`、未知原值→neutral；`云服务商已删除`→danger；颜色全部取自 §1。

---

## 5. 按钮与焦点

| 类型 | 规格 |
|---|---|
| 主按钮 `.btn-primary` | `height 30px`、`padding 0 12px`、`border-radius var(--radius-inner)`、`background var(--action-bg)`、`color #FFF`、`font 13px/30px 500`；hover `--action-bg-hover`；当前页面未使用主按钮 |
| 次按钮 `.btn` | `height 30px`、`padding 0 12px`、`border-radius var(--radius-inner)`、`background var(--surface)`、`border 1px solid var(--border-strong)`、`color var(--text-1)`、`font 500 13px/28px`；hover 底色 `--surface-sunken`；用于查看/收起健康、核对云上、找差异 |
| 文本按钮 `.btn-text` | 叠加在 `.btn` 上：`height 24px`、`padding 0 8px`、`border-radius 4px`、`font-size 12px`、`line-height 22px`；用于账号 ID 复制与面板内「收起」；≤639px `height: auto; min-height: 44px; padding: 0 12px` |
| 环境分段 `.seg-btn` | 高 30px、padding `0 12px`、`font 500 13px/28px`、`background var(--surface)`、`color var(--text-2)`、右侧 1px `--border-strong` 分隔；`aria-pressed="true"` 用 `--action-bg` 白字；≤639px 高 44px / 行高 42px |
| 禁用 | 底色 `rgba(20,22,28,.06)`、文字 `--text-3`、`cursor: default`，不加透明度动画 |
| 焦点 | `.btn` 用 `outline: 2px solid var(--focus); outline-offset: 2px`；`.seg-btn` 同 outline 但 `outline-offset: -2px`；**不移除默认焦点环** |
| 过渡 | `.btn` 只过渡 `background-color 120ms`，不位移、不缩放；`prefers-reduced-motion` 下关闭过渡 |

本页当前没有主按钮；签票是内部机制（旧版可视签票结果/JWT 复制说明已废弃，见 §9），「查看健康/收起健康」「核对云上」「找差异」都是次按钮，账号 ID 复制与面板「收起」用文本按钮。

---

## 6. 缺失值：中性、明确、不像正常

缺失值必须一眼看出「这里没有数据」，但**不能**借用状态色——否则会变成假告警。

| 场景 | 渲染 |
|---|---|
| 没有上报时间 | `—`（U+2014） |
| 无证书 / 未签发 | `未签发` |
| 无版本 / 任何空单元格 | `—` |

统一规则：

- 一律 `color: var(--text-missing)`，即 `#6E6A62`。
- **禁止**用 `--text-1` 显示缺失值：那是「有数据」的颜色。
- **禁止**用任何 `--state-*` 颜色显示缺失值：缺失不是故障，是没查过。
- 不加斜体、不加删除线、不加问号图标。

---

## 7. 使用规则：颜色只出现在该出现的地方

1. `--state-warn-*` 与 `--state-danger-*` **只允许**出现在满足以下任一条件的行或某几个单元格上：
   - `state = failed`；
   - 证书已过期，或 7 天内到期；
   - 最后上报超过 24 小时；
   - agent 版本缺失。
2. **失败行**是唯一允许整行变底色的地方（`--surface-danger`），且每屏最多这样处理真正失败的行。
3. `--state-ok-*` 只出现在 `active` 的 chip 里；页面上**没有别的地方**可以是绿色。
4. `--link` 只给真正的 `<a>`；普通文字即使可点也不要染成链接色。
5. 时间戳与证书日期的「临近/超时」只染**文字**不染底，避免和状态 chip 抢注意力。
6. 任何一行最多一个彩色元素。如果一行既失败又超时，只保留失败（danger）那一处，其余用 `--text-2`。
7. 汇总横幅（§8）是页面上唯一允许整条变色的横条。

---

## 8. 汇总横幅

问题横幅位于账号总览工具条上方：`min-height: 40px`、`padding: 6px 2px`、无圆角、无卡片，只用一条底边与下方内容分隔。

| 情况 | 样式 |
|---|---|
| 待处理 0 台 | 文字 `待处理 0 台`，`--text-2`，底色透明，底线 `--border` |
| 有待处理 | `--state-warn-bg` 底 + `--state-warn-text` 字，底线 `--border-strong` |
| 有 failed | `--state-danger-bg` 底 + `--state-danger-text` 字 |

文案写数字，不写形容词：`待处理 3 台`，不写「有异常需要关注」。

---

## 9. 签票结果（已废弃）

> 2026-12-31 注：旧版「只读票 · 有效期 1 小时」+ `<textarea readonly>` 展示 JWT + 复制按钮的样式说明与当前实现不符，已废弃并清理，不再作为实现约束。

当前实现中：

- 签票只作为健康读取的内部步骤：JWT 只存在于内存变量与 `Authorization: Bearer` 请求头，不进入页面 DOM、`textContent`、storage、URL 或 console/log；页面不提供 JWT 文本或复制按钮。
- 健康结果在节点行后的 `tr.health-row` 内就地展开（`.health-panel`，`role="region"` + `aria-labelledby` 指向 `h3`），样式约束见 §3.3；加载/错误分别使用 `.panel-status`（`role=status`）与 `.panel-error`（`role=alert`）。
- `.ticket` 类保留为描边容器（`--surface` + `--border-strong` + `--radius-inner` + `padding 12px 14px`），当前复用于云上差异列表 `#cloud-list`（`div#cloud-list.ticket.cloud-list`）；不要再按旧 `textarea`/复制 JWT 方案实现。
- 账号 ID 的「复制」按钮是 `.btn.btn-text`，成功/失败显示「已复制」/「复制失败」1.5s 后还原，无 toast。

---

## 10. 落地与自查

CSS 变量直接写进页面的 `<style>`（或一个 `admin.css`），无构建步骤。落地后逐条核对：

- [ ] 全页无 `box-shadow`、无 `backdrop-filter`、无渐变。
- [ ] 除失败行与状态 chip 外，没有任何彩色像素。
- [ ] 所有文字对比度 ≥ 4.5:1；焦点环 ≥ 3:1。
- [ ] 缺失值全部是 `—` 或「未签发」，颜色为 `--text-missing`。
- [ ] 一屏 1280×800 能看见全部列，无需横向滚动。
- [ ] 焦点可以用 Tab 走完：账号 ID 复制按钮 → 工具条筛选（环境/仅看待处理）→ 节点行「查看健康」→ 展开后健康面板的「收起」；Esc 在面板内收起并把焦点还给触发按钮。
- [ ] 页面 DOM 不出现 JWT 文本框或 JWT 复制按钮；账号 ID 复制按钮与健康面板收起按钮可键盘操作。
- [ ] 没有任何 emoji 与图标库引用。
