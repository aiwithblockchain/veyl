# veyl-admin 运维控制台：配色与视觉规范（v3）

> 日期：2026-11-28（2026-12-31 更新：v3 信息架构、几何 token、侧栏/列表/分页约束；颜色表未改）
> 适用：`cloudflare/admin` 这个 Worker 服务端直出的 HTML（无前端框架、无构建步骤）。
> 定位：内部运维控制台——**单一面板账号列表 + 默认折叠摘要行 + 搜索/排序/分页**，一屏看清谁待处理；云上对账独立成 `?view=cloud` 视图。
> 设计依据：`docs/design/admin-dashboard-redesign.md` §8 与静态原型 `docs/design/admin-dashboard-v2-prototype.html`。
> 配色依据：`ui-ux-pro-max` 的 `typography` 命中 **Minimal Swiss（Inter 单字族）**；色值全部取自 Veyl 客户端 `src/styles/app.css` 已有 token，不引入第二套色板。

---

## 0. 被否掉的建议与原因

- `--design-system` 返回 **Dark + Glassmorphism**（深色、毛玻璃、Z 轴层次）：违反浅色、无阴影、无装饰的硬约束，**不采用**。
- 不采用状态页的大面积绿底、KPI 卡、多色图表、粘性表头、图标库、emoji、外部字体/CDN。
- v1 的「每账号一张卡 + 每卡重复 8 列表头」已废弃；v3 收敛为单一列表面板（见 §3）。

---

## 1. 颜色 token

所有值都是 Veyl 客户端已有颜色的原值或其透明叠加，未新造色相。

### 1.1 背景与分隔

| Token | 值 | 用途 | 说明 |
|---|---|---|---|
| `--bg` | `#FAFAF8` | 页面底色 / 主内容区 | 与客户端 `--canvas` 相同 |
| `--surface` | `#FFFFFF` | 侧栏、账号列表面板、展开详情、云上面板 | 面板是页面唯一的大面积白色 |
| `--surface-sunken` | `#F4F4F1` | 列表列头底、hover 底 | |
| `--surface-danger` | `#F4ECEA` | 失败行/失败节点行底色 | `--red` 7% 叠在 `--bg` 上 |
| `--border` | `rgba(20,22,28,.10)`（实心约 `#E8E8E8`） | 行分隔线、侧栏右边框、面板描边 | 与客户端 `--hair` 相同 |
| `--border-strong` | `rgba(20,22,28,.18)`（实心约 `#D5D5D6`） | 列头下边线、按钮/输入框描边 | 与客户端 `--hair-strong` 相同 |

### 1.2 文字（三级 + 缺失）

| Token | 值 | 对比度 | 用途 |
|---|---|---|---|
| `--text-1` | `#14161C` | 17.3:1 / `--bg` | 账号标题、按钮文字、正文重点 |
| `--text-2` | `#5B5850` | 6.8:1 / `--bg` | 列头、摘要句、说明文字 |
| `--text-3` | `#6E6A62` | 5.15:1 / `--bg`；5.38:1 / 白 | 元信息、ID、时间戳 |
| `--text-missing` | `#6E6A62` | 同上 | **仅用于缺失值**，见 §6 |

三级之外**不再有第四级灰**。

### 1.3 主色、焦点与状态

| Token | 值 | 对比度 | 用途 |
|---|---|---|---|
| `--action-bg` | `#14161C` | 白字 18.1:1 | 激活导航项、激活分段按钮、主按钮底（墨色，不是品牌粉） |
| `--action-bg-hover` | `#2A2D36` | 白字 13.75:1 | 主按钮悬停 |
| `--focus` | `#E03A66` | 4.05:1 / `--bg` | 焦点环（非文本对比需 ≥3:1，通过） |
| `--state-ok-bg` | `#E6EEE9` | 文字 6.33:1 | 仅节点健康态（v3 账号摘要行不再显示 active 绿 chip） |
| `--state-ok-text` | `#14613D` | — | 正常状态文字 |
| `--state-warn-bg` | `#F2EEE4` | 文字 6.03:1 | 待处理横幅底 / 警告 chip 底 |
| `--state-warn-text` | `#7A5100` | — | 待处理文字 |
| `--state-danger-bg` | `#F4ECEA` | 文字 6.93:1 | 失败横幅底 / 失败行底 / 错误块 |
| `--state-danger-text` | `#8F2F26` | — | 失败文字 |

**品牌粉 `#F6537B` 在本页完全不出现。**

---

## 2. 排版

| 角色 | 规格 | 颜色 |
|---|---|---|
| 页面标题 `h1` | `22px / 30px`，600（≤767：`20px / 28px`） | `--text-1` |
| 页面描述 | `13px / 20px`，400 | `--text-2` |
| 侧栏品牌名 | `16px / 24px`，600 | `--text-1` |
| 侧栏副标题 / 分组标签 | `12px / 16px`，600 | `--text-3` / `--text-2` |
| 侧栏导航项 | `14px / 20px`，500（激活 600、白字） | `--text-1` |
| 账号摘要标题 `h3` | `15px / 22px`，600；长邮箱换行不省略 | `--text-1` |
| 余额数字 | `17px / 24px`，600，`tabular-nums`（不做大 KPI） | `--text-1` |
| 摘要句 / 正文 | `13px / 20px`，400/500 | `--text-1` / `--text-2` |
| 节点名/设备名 | `13px / 20px`，500 | `--text-1` |
| 元信息 / 列头 / label | `12px / 16px`，500 | `--text-2` / `--text-3` |
| 等宽字段 | `12px / 18px`，400 | `--text-2` / `--text-3` |
| 健康/设备信息标题 `h4` | `12px / 16px`，600 | `--text-2` |

规则：

- `--font-sans`：`Inter, -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif`；`--font-mono`：`"SF Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace`。
- 13px 是数据最低字号；12px 只给列头/元信息/label。
- 时间、数量、余额、分页摘要加 `font-variant-numeric: tabular-nums`。
- mono 列不加 `letter-spacing`。不引入外部字体/CDN。

### 2.1 几何 token（v3 实际实现）

| Token | 值 | 用途 |
|---|---|---|
| `--space-1…8` | `4 / 8 / 12 / 16 / 20 / 24 / 28 / 32px` | 4px 网格间距 |
| `--sidebar-w` | `232px` | 桌面持久侧栏宽；<1280 抽屉 `280px`（手机 `min(320px, 100vw - 48px)`） |
| `--content-max` | `1120px` | 主内容最大宽 |
| `--topbar-h` | `52px` | <1280 sticky app bar 高；`html { scroll-padding-top: 60px }` |
| `--radius-card` | `8px` | 账号列表面板、空态、云上面板 |
| `--radius-inner` | `6px` | 输入框、下拉、按钮、分页按钮、健康面板、导航项 |

- 桌面主内容 `padding: 24px 32px 48px`；`≤1023px` `24px`；`≤767px` `16px 16px 40px`。
- 不新增圆角、阴影、渐变、毛玻璃。

---

## 3. 页面骨架、侧栏与单一账号列表面板

### 3.1 App Shell 与侧栏

| 区域 | 规格 |
|---|---|
| skip link | DOM 首元素 `<a class="skip-link" href="#main">跳到主要内容</a>`，聚焦时贴顶显示 |
| 桌面 ≥1280 | `.app-shell` grid `232px minmax(0,1fr)`；侧栏 `position: sticky; top: 0; height: 100vh; overflow-y: auto`，`--surface` 底 + 右侧 1px `--border` |
| `<1280` | 单列 + sticky app bar `52px`（`#nav-toggle`、品牌、身份邮箱、退出）；侧栏改固定抽屉（`#sidebar-close`、`#backdrop`），CSS/DOM 就位，交互由客户端批次接 |
| 侧栏导航 | `NAV_GROUPS` 数据驱动：账号（全部/已充值/未充值）、运维（云上对账）；真实 `<a href="?view=…">`，`min-height: 36px`（触控 44px）、圆角 6px；当前项 `aria-current="page"` + `--action-bg` 白字 600；计数 `tabular-nums` |
| 侧栏计数 | 来自全量 `viewModel.counts`，不受 env/attention/q/sort/page 影响；unknown 明确显示「（未知 N）」，**绝不并入未充值** |
| 侧栏底部 | `已登录` + 邮箱（单行省略 + `title`）+ 退出 `<a href="/cdn-cgi/access/logout">` |

### 3.2 页面头、横幅与工具条

- `h1` 按视图输出：全部账号 / 已充值账号 / 未充值账号 / 云上对账；描述一行含账号数。
- 顶部问题横幅：全量待处理计数 + 分项 + 库内 prod/dev 台数 + 「云上对账 →」真实链接 `?view=cloud`；`min-height: 40px`、`padding: 6px 12px`、`margin-bottom: 20px`、无圆角；warn/danger 底色规则同 §8。横幅**不放交互按钮**。
- 工具条 ≤2 行：
  - 搜索表单 `method="get" action="/"`，可见 `<label for="filter-search">搜索</label>`、`#filter-search`（`maxlength=100`、`aria-label="搜索账号、节点或 IP"`、`autocomplete="off"`）、清除按钮 `#filter-search-clear`（无 q 时 hidden）、隐藏 `view/env/attention/sort` 字段；无 JS 提交按钮只在 `<noscript>` 显示。
  - 排序 `<select id="filter-sort" name="sort" aria-label="排序">`：`attention` 待处理优先（默认）/ `title` 账号名 A–Z。
  - 环境分段保留 `#filter-all` / `#filter-prod` / `#filter-dev`、`data-filter-env`、`aria-pressed`，计数来自 `viewModel.envCounts`（view+q，忽略 env/attention）。
  - `#filter-attention` 仅看待处理；`#filter-count` 是唯一 live region（`role=status aria-live=polite aria-atomic=true`），完整短句「显示 X / Y 个账号」。
  - 输入框/下拉/分段高 `30px`（触控 44px），圆角 `--radius-inner`，focus 2px `--focus`。

### 3.3 单一账号列表面板（v3）

| 元素 | 规格 |
|---|---|
| 面板 `.account-panel` | `#accounts` 作为客户端兼容根容器；`--surface` + 1px `--border` + `--radius-card`；**只有一层边框、无阴影、无卡片套卡片** |
| 列头 `.list-head` | 高 `34px`、`--surface-sunken` 底、`--border-strong` 下边线、12/16 500 `--text-2`；**整个面板只出现一次**；grid 列 `minmax(0,1.35fr) 56px minmax(0,1.45fr) 112px auto`；`aria-hidden="true"`（列表用 `<ul>/<li>`，不伪造 table 角色） |
| 账号行 `.account-row` | `<li>`，行间 1px `--border` hairline；摘要 `.account-summary` 同列 grid、`min-height: 64px`、`padding: 12px 16px`；默认全部折叠 |
| 账号列 | `<h3>` 标题 15/22 600 + 账号 ID mono + 复制按钮（`data-copy`、`aria-label="复制账号 ID {id}"`） |
| 环境列 | subtle `env-tag`：prod 浅墨底 + `--text-1`；dev 透明底 + `--text-2` + 1px `--border`；**不用绿色 chip** |
| 摘要列 | 有节点：`N 台节点 · M 台待处理（原因）` 或 `N 台节点 · 正常`；无节点：`无在管节点 · N 台设备 · 最后 App 活动 …`；设备读取失败用「设备读取失败」，不显示 0 台；只有待处理/失败用彩色文字 |
| 余额列 | label 12/16 + 数值 17/24 600 tabular-nums；缺失 `—` 用 `--text-missing`，异常带 title |
| 操作列 | 展开按钮文本「展开节点（N）」/「展开设备（N）」/「收起」，`aria-expanded`、`aria-controls="account-detail-N"`；默认折叠 |
| 折叠占位 | `<div id="account-detail-N" class="account-detail" hidden>`；展开后内容由后续批次填充（节点/设备两行紧凑列表、活动摘要、健康面板内联） |
| 展开详情（设计约束） | 不嵌套卡片边框；节点/设备用两行紧凑列表 + 行间 hairline；失败节点行只染该行 `--surface-danger`；活动摘要 3 列；设备默认前 2 台 + `<details>`；不显示设备 ID/哈希 |

响应式：

- `≤1023px`：隐藏 `.list-head`；`.account-summary` 改纵向 flex；余额横向；展开按钮整宽 44px。
- `≤767px`：所有可点控件 `min-height: 44px`，间距 ≥8px；工具条自然换行；无横向滚动。
- `≤1279px`：`.appbar` 显示，侧栏抽屉化。

### 3.4 分页与空态

- 上下两处 `.pagination` 同步（`data-pagination`）：左「第 X–Y 个，共 Z 个」tabular，右「首页 / 上一页 / 第 P / T 页 / 下一页 / 末页」。
- 有 href 的用真实 `<a class="page-btn" href="?…&page=N">`（保留 view/env/attention/q/sort）；边界用 `<button disabled>`；当前页 `aria-current="page"`；不渲染页码列表；无结果时两处分页条 `hidden`。
- 空态 `#filter-empty`：有 q 显示「没有匹配「q」的账号。」+ 清除搜索；无 q 显示「当前筛选下没有账号。」+ `#filter-clear` 清除筛选。

### 3.5 健康面板样式约束（沿用并适配 v3）

| 元素 | 规格 |
|---|---|
| 面板容器 `.health-panel` | `--surface`、1px `--border-strong`、`--radius-inner`、`padding: 12px 14px`；无阴影；挂在展开的节点下方内联 |
| 标题行 `.panel-head` | flex 两端对齐、gap 12px、margin-bottom 8px；`h4` 12/16 600 `--text-2`；右侧 `.btn.btn-text` 收起按钮（触控 ≥44px） |
| 加载/错误 | `.panel-status`：13/20 `--text-2`、`role=status aria-live=polite aria-busy=true`；`.panel-error`：`role=alert`，`h4` 12/16 600 `--text-1`，`.err` 13/20 `--state-danger-text` on `--state-danger-bg`、padding `6px 10px`、圆角 4px |
| 成功 KV | `.kv` grid `minmax(96px, max-content) minmax(0, 1fr)`、gap `2px 16px`、12/20；`.k` `--text-2`；`.v` `--text-1`、等宽、`word-break: break-all`；缺失 `.missing`，告警/危险沿用状态文字色 |
| 交互约束 | 全局同一时间只展开一个面板；`section[role=region][aria-labelledby]`；触发按钮维护 `aria-expanded`/`aria-controls`；JWT 只在内存与 Authorization 头，不进 DOM/storage/URL |

---

## 4. 环境标签与状态

- 账号列表环境用 `env-tag`：`prod` = `rgba(20,22,28,.10)` 底 + `--text-1`；`dev` = 透明底 + `--text-2` + 1px `--border` 描边。**不再显示 active 绿色 chip**。
- 节点状态（展开详情）：healthy 用中性文字/轻 chip；`failed`/云服务商已删除用 danger；`booting` 等过程态 neutral。
- 颜色只出现在：问题横幅、待处理/失败文字或状态 chip、失败节点行、错误文字、焦点环。状态不单靠颜色，必须带文字。

---

## 5. 按钮、输入与焦点

| 类型 | 规格 |
|---|---|
| 主按钮 `.btn-primary` | 高 30px、`padding 0 12px`、`--radius-inner`、`--action-bg` 白字；hover `--action-bg-hover`（当前页未使用） |
| 次按钮 `.btn` | 高 30px、`padding 0 12px`、`--radius-inner`、`--surface` + 1px `--border-strong`、`--text-1`；hover `--surface-sunken`；用于展开、核对云上、找差异、健康 |
| 文本按钮 `.btn-text` | 高 24px、`padding 0 8px`、圆角 4px、12px；用于复制账号 ID、面板收起、清除搜索/筛选；≤767px `min-height: 44px` |
| 搜索/排序/清除 | 高 30px、`--radius-inner`、1px `--border-strong`、`--surface`；focus 2px `--focus`；≤767px 44px |
| 分页 `.page-btn` | 高 30px、`padding 0 10px`、`--radius-inner`、1px `--border-strong`；链接与按钮同款；禁用 `rgba(20,22,28,.06)` 底 + `--text-3` |
| 焦点 | 全局 `outline: 2px solid var(--focus); outline-offset: 2px`（分段/导航项 `-2px`）；不依赖 hover 发现操作 |
| 过渡 | 只过渡 `background-color 120ms`；`prefers-reduced-motion` 全部关闭；不位移、不缩放 |

---

## 6. 缺失值：中性、明确、不像正常

| 场景 | 渲染 |
|---|---|
| 没有上报时间 / 无版本 / 任何空单元格 | `—`（U+2014） |
| 无证书 / 未签发 | `未签发` |
| 设备读取失败 | `设备读取失败`（不显示 0 台/暂无设备） |
| 余额缺失/异常 | `—`（异常带 title） |

- 一律 `color: var(--text-missing)`；禁止用 `--text-1` 或 `--state-*` 显示缺失值；不加斜体/删除线/图标。
- 读库失败不伪装成未充值、`$0.00`、0 台或空列表；notes 用 `role="alert"` 提示失败环境。

---

## 7. 颜色使用规则

1. `--state-warn-*` / `--state-danger-*` 只用于待处理/失败相关元素与横幅。
2. 失败节点行是唯一允许整行变底色的地方（`--surface-danger`）。
3. 账号摘要行不出现 `active` 绿色 chip；绿色只用于节点健康态。
4. 任何一行最多一个彩色元素；失败行只保留失败色。
5. 横幅是唯一允许整条变色的横条。
6. 无阴影、无渐变、无毛玻璃、无品牌粉、无外链资源、无图标库/emoji。

---

## 8. 汇总横幅

问题横幅位于主内容列最上方：`min-height: 40px`、`padding: 6px 12px`、无圆角、只用底边分隔。

| 情况 | 样式 |
|---|---|
| 待处理 0 台 | `待处理 0 台`，`--text-2`，透明底，`--border` 底线 |
| 有待处理 | `--state-warn-bg` + `--state-warn-text`，`--border-strong` 底线 |
| 有 failed/gone | `--surface-danger` + `--state-danger-text` |

文案写数字不写形容词；右侧常驻「库内 prod P · dev D」与「云上对账 →」链接，核对/找差异按钮在 cloud 视图面板内。

---

## 9. 云上对账视图

- `?view=cloud` 显示 `data-view-panel="cloud"`，隐藏账号面板；`#cloud-lib`（`data-total`）、`#cloud-check`、`#cloud-diff`、`#cloud-status`、`#cloud-list` 保留且 ID 唯一。
- `.cloud-panel`：`--surface` + 1px `--border` + `--radius-card` + `padding 16px`；`.cloud-list` 描边容器 `--border-strong` + `--radius-inner`，差异行等宽换行。
- 签票/健康票安全语义不变：JWT 只在内存与 Authorization 头，不进入 DOM、storage、URL、日志。

---

## 10. 落地与自查

- [ ] 全页无 `box-shadow`、无 `backdrop-filter`、无渐变、无 `url(`、无外链资源/图标库/emoji。
- [ ] 品牌粉 `#F6537B` 不出现；色值全部来自 §1。
- [ ] 所有文字对比度 ≥ 4.5:1；焦点环 ≥ 3:1。
- [ ] 缺失值全部是 `—`/`未签发`/`设备读取失败`，颜色 `--text-missing`。
- [ ] 1280/1024/768/375/320 无横向滚动；<1024 隐藏列头；<768 触控 ≥44px。
- [ ] 侧栏当前视图 `aria-current="page"`；skip link 首元素指向 `#main`；标题 h1→h2→h3→h4 不跳级。
- [ ] 单一面板只出现一次列头；账号摘要行默认折叠、`aria-expanded`/`aria-controls` 有效；无 active 绿色 chip。
- [ ] 搜索/排序/分页/空态/云上面板 ID 与文案符合 §3.2–§3.4、§9。
- [ ] 页面 DOM 不出现 JWT 文本框或 JWT 复制按钮；账号 ID 复制按钮与健康面板收起按钮可键盘操作。
