# 全 App 界面与用户体验审查台账（阶段 0）

> 审查人：Hazel（UI/UX 审查，只读）
> 日期：2026-12-18
> 基线：`main` @ `9579ee07`；`git status --short src/` 为空（本次只审已提交前端代码）。工作区其余未提交改动（`client/pc`、`docs/contracts/commands.md`、Rust 后端、`desktop-export.md` 设计稿）不在本次代码审查范围；桌面版导出设计稿 `docs/design/my-servers/desktop-export.md`（sha1 `7555a381…`）纳入核对。
> 约束：未改任何代码、测试、i18n、CSS、其他文档；未跑构建、未启动 App、未 commit。唯一写入本文件。
> 限制：纯静态审查（源码 + CSS + i18n + 现有设计文档）。真实渲染、VoiceOver/NVDA 实际朗读、字体度量、窗口缩放后的视觉结果无法静态确认，相关条目已标「待真机/界面核实」。

## 0. 方法与规范依据

### 0.1 ui-ux-pro-max 实际查询

本次实际运行 `search.py` 查询并引用的规则（域 / 规则名 / 严重度）：

| 域 | 查询要点 | 命中的规则（依据） |
|---|---|---|
| `ux` | focus trap modal drawer escape | Focus States（High）、Focus Appearance（Medium）、Focus Not Obscured (Enhanced/Minimum)（Medium/High）、Keyboard Navigation（High） |
| `ux` | form error summary focus validation | Focusable Error Summary（High）、Error Messages（High，aria-live/role=alert）、Error Placement（High，aria-describedby）、Form Labels（High）、Submit Feedback（High） |
| `ux` | toast auto dismiss status live region | Toast Notifications（Medium，3–5s 自动消失、仅非关键信息）、Contextual Live Badge Updates（High）、Auto-Rotating Content Controls（High） |
| `ux` | empty state / loading skeleton / error recovery | Empty States（Medium）、Loading Indicators（High，稳定骨架/aria-busy）、Error Recovery（Medium，给恢复路径） |
| `ux` | text reflow / reduced motion / confirmation | Text Reflow and Spacing（Critical）、Chip Collection Reflow（High）、Reduced Motion（High）、Excessive Motion（High）、Confirmation Dialogs（High）、Confirmation Messages（Medium） |
| `ux` | contrast / compact label | Color Contrast（High，4.5:1）、Contrast Readability（High）、Compact Label Overflow（High）、Screen Reader（Medium，语义 HTML/ARIA） |
| `web` | touch target size icon button / dark mode | Touch Target Size（Critical：iOS 44pt / Android 48dp；web 单独评估 WCAG 2.5.8 24 CSS px 及例外）、Icon Button Labels（Critical）、Light/Dark Contrast（High：语义 token、两主题都测） |
| `icons` | icon button accessible label | `icon-context-accessibility`：装饰图标 `aria-hidden`；交互控件必须有可访问名并暴露状态（`aria-pressed`/`aria-expanded`） |
| `react` | accessible dialog aria-modal | Manage focus properly（High：模态焦点陷阱、关闭归还焦点）、Announce dynamic content（Medium：aria-live） |
| `color` / `typography` | dark mode contrast token / body text size | 命中返回的是产品色板与字体配对（与桌面 App token 无直接关系），**未采用**；颜色与字号以 `veyl-ui` §4 为准 |

### 0.2 veyl-ui 不变量与锁定规则

审查与建议均以 `.claude/skills/veyl-ui` 及模块设计文档为硬约束，**不建议**改动以下已锁定内容：

- 两个平级 destination：客户端（连接舞台、无左栏、无配置列表）与我的服务器（左栏 280 + 中间详情/向导/导出）；右栏永远是 AI；设置与账户入口在 activity bar 底部；账户不在设置里。
- 一屏只有一个实心主按钮（舞台 hero 主按钮）；状态色只做点/描边，不做按钮填充；`--link` 只给文字链接、`--focus` 只给聚焦描边与选中条。
- 浅色默认、跟随系统深色；离线无外部字体/无 CDN；正文 14px、最小 12px（11px 仅小标签）。
- 首次安装一屏三个入口（DeepSeek Key / 其他 AI / 不用 AI），不拆多步；连接舞台常驻、空池由后台准备试用；服务器详情不提供连接入口；桌面版导出入口在「我的服务器」左栏底部。
- 本次**未发现**违反上述锁定规则而需要推翻的 IA/交互问题；下面的问题均为执行层的可访问性、响应式、状态反馈、文案与一致性。

### 0.3 标记说明

- ● 已查；◐ 部分已查/静态可推断但需运行确认；— 不适用或未覆盖；**待核实**：无法静态确认，需真机/界面核实。
- 行号均为基线 `9579ee07` 的行号。

## 1. 覆盖矩阵

| 界面 / 状态 | 结构布局 | 浅/深色 | 对比度 | 键盘焦点 | 读屏/ARIA | 加载/空/错误 | 窄屏响应 | 文案/i18n | 动效 |
|---|---|---|---|---|---|---|---|---|---|
| 1. 首启 / Onboarding（AI Key、其他 AI、不使用 AI、登录入口） | ● | ◐（P1-02 无深色） | ● | ● | ◐（P1-04 自定义表单错误未关联、P1-11 无 main） | ●（校验点 aria-hidden + `aria-busy`；错/跳过） | ◐（P2-05 标题 701–900） | ◐（P1-03 硬编码英文） | ●（全局 reduced-motion + 首启 dots 停止） |
| 2. 三栏壳层、activity bar、左栏（服务器列表 / 抽屉 / 拖拽 / 助手 tab） | ● | ● | ◐（P1-01 左栏 4.39） | ◐（P0-02 抽屉伪模态；`PaneHandle` 方向键/Home/End 已查 ●） | ◐（抽屉 `aria-modal` 不实） | ●（左栏骨架 `role=status aria-busy`；空/错误/重试） | ◐（<1024 抽屉；断点 `src/ui/breakpoints.ts`） | ● | ● |
| 3. 控制台（未连接 / 连接中 / 已连接 / 已连接不通 / degraded / 零配置 / 到期卡 / 测速 / 快速开关） | ● | ● | ●（舞台文字对 --canvas/--card 达标） | ◐（P1-06 节点行 listbox；快速开关菜单/确认条/Esc 已查 ●） | ◐（P1-06；hero `aria-live` + sr-only 已查 ●） | ●（`ConnectionOverlay` busy + 10s 慢提示；空池到到期卡） | ◐（hero 48px 固定带与长节点名/英文长句 **待核实**） | ◐（P2-01 11px 提示） | ● |
| 4. 节点区列表与详情（来源 tab、搜索、测速、NodeImportDialog、空态） | ● | ● | ● | ●/◐（tab 方向键/Home/End 已查；导入弹层 trap+Esc+字段错误关联已查 ●） | ◐（P2-04 tablist/tabpanel 与列表容器角色不一致） | ●（各组空态/错误/重试/仅显示可用） | ◐ | ● | ● |
| 5. 我的服务器（列表/空态/详情/四段进度/墓碑/新建向导/余额弹层/登录/充值） | ◐（P1-11 中间区缺 `<main>`） | ● | ● | ◐（P0-02 登录弹层无 trap；向导 radiogroup 方向键已查 ●） | ◐（P0-02、P1-04） | ●（错误 `role=alert`、状态 `role=status`、骨架 busy 覆盖较全） | ◐（**待界面核实** 900 宽向导两栏/摘要卡） | ●（i18n key 1907/1907 对齐） | ● |
| 6. 在其它设备上使用 / 桌面版导出 | ●（9 行、三形态面板、混合/桌面下载卡、兜底双复制已实现；复审 @ `MobileExport.tsx` `54ce8cc2…`，P2-08 修复后 `49667afb…` / CSS 区块 `6b8deaed…`） | ● | ● | ◐（桌面导出触发/桌面链接 ≥44、单/双复制状态机、tablist 方向键/Esc/焦点归还已查 ●；窄版手机平台链接与 veyl-cli 官网链接仍约 41px，随 P1-10/B1-2；真机键盘 **待核实**） | ●/◐（tablist/tabpanel/aria-labelledby、`aria-expanded`、双复制 `role=status` 已查 ●；P2-08 下载卡收起时 `aria-controls` dangling 已按开合修复并补测试，2026-12-18 已解决；读屏真机 **待核实**） | ●（空态 `mobile.noReady.*`、加载骨架/错误重试、sing-box 说明条件已查） | ●/◐（`@container` 320/459/519 静态已查；320–519 与 460–519 卡片位置/不裁切真机 **待核实**） | ●（新增/修改 key 已核，zh/en 1923/1923、mobile 54/54 对齐） | ●（骨架 pulse 与行 hover 过渡受全局 reduced-motion 关） |
| 7. AI 右栏（停靠 / 收起 tab / 浮层 / 空态 / 消息 / 工具卡 / 提问卡 / 对话框 / 输入框 / 历史） | ● | ● | ● | ◐（P1-07 提问卡出现无焦点；浮层/历史删除确认 trap+Esc 已查 ●；Composer Enter/IME 已查 ●） | ◐（P1-07 无 live region；P1-04 提问错误无 role=alert） | ●（setup 空态主按钮、无 Key、预设问题、blocked `role=status`） | ●（浮层 400 / max-width calc(100vw-80px)） | ● | ● |
| 8. 设置页（AI / 连接 / 高级；语言、遇到问题、诊断、重置、端口） | ● | ● | ● | ◐（P0-01 并排溢出；tab 方向键/Home/End、咨询 trap 挂遮罩、Esc 链已查 ●） | ◐（P1-04/P1-05；P2-04 少量） | ◐（P1-08 providersLoading 无 busy；P1-09 providerTest 无 live） | ◐（P0-01；640 内网格 160+1fr 在最小窗 900 可容） | ◐（P1-03 Base URL/API Key 硬编码） | ● |
| 9. 账户弹层（登录 / 余额 / 充值 / 账单 / 退出 / 邀请） | ● | ● | ● | ●（trap、Esc、充值/邀请嵌套 inert/return；`BillingLedgerTable` 表头 scope 已查） | ◐（P1-04 钱包错误无 role=alert；登录字段错误未绑输入） | ●（充值 pending/paid role=status 聚焦、失败 role=alert） | ◐（**待界面核实** 320–519 仅容器/窄窗） | ● | ● |
| 10. 全部弹窗 / 确认框 / 轻提示 / 错误 / 加载 / 空态 | ◐（P0-02 伪模态清单；内联 `role=alertdialog` 仅 autoFocus+Esc） | ● | ● | ◐（P0-02） | ◐（P1-04） | ◐（P1-08 启动空白屏；P1-09 提示时长/角色） | ◐ | ◐ | ● |
| 11. 全局 token / 字号 / 间距 / 断点 / 焦点 / 触控目标 / 动效 | ● | ◐（P1-02 首启例外） | ◐（P1-01） | ◐（P1-05） | ◐（P1-11 地标） | — | ●（`tauri.conf.json:17-20` 宽 1200 / 高 800 / 最小 900×600；`shellLayout` 1440/1200/1024/低于 1024） | ◐（P1-03；key 对齐 ●） | ●（`app.css:803` 全局 reduced-motion；skeleton/dots 均覆盖） |

补充说明：

- **登录入口**：首启页不设登录入口，符合 `veyl-ui` §5.1「一屏三个入口」锁定；登录入口位于账户弹层与「我的服务器」未登录空态（`MyServersPage.tsx:207-224`）、移动导出无就绪行（`MobileExport.tsx:569-571`）。未列为问题。
- **「节点组 / 配置列表」**：按 `veyl-ui` §8 当前基线不存在独立节点组/配置列表，全局单配置、节点按来源分三组；本次按来源 tab + 组头 + NodeImportDialog 审查。
- **320–519 窄屏**：桌面窗口 `minWidth: 900`，整窗无法到 320–519；该区间的 `@container`（移动导出内）与 640/700/760 媒体查询已静态查阅，整窗视觉需靠缩放/测试壳模型**核实**。
- **未做**：真实读屏（VoiceOver/NVDA）、实时键盘走查、320/375/459/519/768/1024/1200/1440 截图、深浅色与中英文暗访；留待用户/真机验收。
- **做得好的基线**：全局 `:focus-visible` 2px 令牌描边；`--focus` 对卡片 4.23、画布 4.05、左栏 3.45（非文字 3:1 达标）；深色 token 完整；reduced-motion 全局兜底；`useFocusTrap` 已覆盖设置/账户/助手浮层/诊断/退出/充值等大多数弹层；错误与恢复路径（重试、报告问题、去充值）在主要流程里已具备；zh/en key 1907 对齐（脚本比对，无缺漏）。

## 2. 问题台账

### 2.1 P0（阻断 / 严重体验）

#### P0-01 设置「咨询 AI」并排在 900–1035px 窗口溢出，助手被裁出视口

- **模块与位置**：设置页 · `src/styles/app.css:1174-1193`（`.modal-backdrop` padding 24）、`:1206-1214`（`.modal--settings`）、`:1216-1236`（`.settings-backdrop.is-consulting` padding-left 48 / gap 24、设置宽 560、`.settings-assistant` 宽 380）；`src-tauri/tauri.conf.json:19` `minWidth: 900`；全文件无针对 `is-consulting` 的 `@media`/`@container` 规则。
- **严重级别**：P0
- **用户影响**：窗口宽度在最小允许值 900–1035px 时点「咨询 AI」，所需宽度 = 48 + 560 + 24 + 380 + 24 = 1036px，超出视口；助手面板右侧（输入框/发送/关闭区域）被裁切或产生横向溢出，用户无法完整阅读与回复；键盘 Tab 进入不可见区域，违反 Focus Not Obscured。默认窗口 1200px 不受影响，所以开发常用宽度下不易发现。（具体裁切表现 **待界面核实**。）
- **规范依据**：ui-ux-pro-max `ux` Focus Not Obscured (Minimum)（High）、Focus Not Obscured (Enhanced)（Medium）、Text Reflow and Spacing（Critical）、Chip Collection Reflow（High）；`veyl-ui` §1.1/§1.2（咨询时设置与助手并排是锁定交互，只改断点布局不改 IA）。
- **建议修法**：保留并排交互，增加窄窗规则（建议断点 ≥1060px 才并排）：`@media (max-width: 1059px)` 下把 `.settings-backdrop.is-consulting` 改为纵向堆叠或收成助手浮层（如设置保持 `min(560px, 100vw - 48px)`，助手改为 `width: min(380px, 100vw - 48px)` 并允许 `flex-wrap` 换行/下方展示，或用现有 400px 浮层形态），并确保设置本体与助手各自可滚动、无横向滚动；`aria-modal` 语义与焦点陷阱范围随之保持一致（当前 trap 挂 `backdropRef` 已覆盖两者）。
- **验收点**：窗口宽 900 / 1024 / 1059 / 1060 / 1200，浅色/深色、中/英：打开设置 → 咨询 AI 后两块都完整在视口内、无横向滚动条；Tab 焦点在可见控件间循环；Esc 先收助手/再关设置的行为不变；`Settings.layout.test.tsx` / 新增断点测试。

#### P0-02 多处 `aria-modal` 弹层没有焦点陷阱 / 关闭归还焦点（伪模态）

- **模块与位置**：
  - 窄屏左栏抽屉：`src/components/MyServersRail.tsx:350-358`（`role="dialog" aria-modal="true"`，仅 backdrop `onMouseDown` 关闭；无 `useFocusTrap`、无 Esc；触发按钮 `:295-303` 只有 `aria-expanded` 无 `aria-controls`）。
  - 权限引导：`src/components/HelperPermissionDialog.tsx:94`（只 `primaryRef.current?.focus()`）、`:253-256`（`aria-modal`），无 Tab 陷阱、无焦点归还。
  - 登录弹层：`src/components/MyServerLogin.tsx:161-167`（仅全局 Esc）、`:269-271`（`aria-modal`），仅靠输入 `autoFocus`（`:297, :344`），无 Tab 陷阱。
  - 控制台订阅弹层：`src/components/ConnectionStage.tsx:2946-2956`（`role="dialog" aria-modal="true"`，仅 `autoFocus` + Esc），无 Tab 陷阱/归还；内联 `role="alertdialog"`（`:2717-2730` 社区关闭确认、`:2884-2895` 移除节点确认）同样只有 `autoFocus` + Esc，焦点可逃出确认区。
- **严重级别**：P0
- **用户影响**：键盘与读屏用户在窄窗（900–1023）打开服务器抽屉时，Tab 会走到抽屉背后的页面，`aria-modal` 对读屏谎报「背景不可用」；Esc 关不掉抽屉，关闭后焦点丢失（未回触发按钮）。授权引导、登录、订阅/移除确认同样可把焦点 Tab 到背景或丢失，读屏用户可能完全不知道弹层在哪里。
- **规范依据**：ui-ux-pro-max `react` Manage focus properly（High：焦点陷阱 + 关闭归还）、`ux` Keyboard Navigation（High）、Focus States（High）、Focus Not Obscured；`icons` 交互控件须可访问名与状态；仓库已有 `useFocusTrap`（`src/ui/focus.ts`）。
- **建议修法**：统一复用 `useFocusTrap(open, ref)`（打开移入、Tab 循环、关闭归还）+ Esc 处理（尊重 IME 组合，`isComposingEvent`）+ 遮罩点击；抽屉触发按钮补 `aria-controls`；内联 alertdialog 若不遮挡页面，至少把焦点限制在确认区并 Esc 归还触发按钮（或统一做成小 modal）；保持现有视觉与文案不变。
- **验收点**：900px 宽开抽屉：初始焦点在抽屉内，Tab/Shift+Tab 循环不出抽屉，Esc 关闭并回到抽屉触发按钮，背景控件 Tab 不可达；授权/登录/订阅/移除确认各自通过同样的键盘测试；补单测（参考 `AssistantOverlay.test.tsx` / `QuitDialog.test.tsx`）。

### 2.2 P1（值得系统优化的体验与界面问题）

#### P1-01 左栏 11–13px 文字用 `--ink-3`，浅色下对 `--rail` 4.39:1，低于 AA 4.5:1

- **模块与位置**：`src/styles/app.css:8` `--rail: #E9E8E3`、`:13` `--ink-3: #6E6A62`；使用处 `.rail__sub:5991`、`.rail__label:6020`（11px）、`.rail__count:6026`（11px）、`.rail__empty-text:6062`、`.rail__drawer-count:6377`（11px）、`.rail-server__price:8968`（11px）、`.rail-server__state:8975`（12px）、`.rail-server__meta:8990`（12px）。实测比值：`--ink-3` on `--rail` **4.39**；on `--canvas` 5.15、on `--card` 5.38、深色 on `--rail` 5.03（均达标）。
- **严重级别**：P1
- **用户影响**：我的服务器左栏（列表元信息、地区、价格、状态、计数、空态说明）在浅色下对低视力/强光环境可读性不足，不满足 WCAG AA 正文 4.5:1；占比最广的是服务器列表的 12px 状态/地区行。
- **规范依据**：ui-ux-pro-max `ux` Color Contrast（High：正常文字 ≥4.5:1）、Contrast Readability（High：不要灰字压灰底）；`veyl-ui` §4.1 `--ink-3` 为弱化/标签色但未豁免对比度。
- **建议修法**：仅在 `--rail` 背景上下文把这些文字提升到 `--ink-2`（5.79:1），或为左栏定义专用 token（如 `--ink-3-on-rail`，调到对 `#E9E8E3` ≥4.5 的值，例如接近 `#615D55`），同时保留主/次/弱三级层次（主 `--ink`、元信息 `--ink-2` 或新 token）；不要改动全局 `--ink-3` 以免影响已有达标组合；深色覆盖同步核对。
- **验收点**：脚本复算所有浅/深 token 组合，正文/标签均 ≥4.5:1；左栏截图浅色/深色核对层次未糊成一片；现有样式测试若有断言颜色一并更新。

#### P1-02 首启 / Onboarding 写死浅色 token，系统深色模式下整屏发白

- **模块与位置**：`src/styles/app.css:3604-3616`（`.first-run` 自定义 `--first-run-canvas: #FAFAF8` 等全套浅色值）、`:3678-3686`（输入框 `background: #FFFFFF`）、`:3701-3708`（hover `#24262E`、disabled `#E3E0D9`）；`:3952-3958` 只有 max-width 700 的标题规则，全文件无 `.first-run` 的 `prefers-color-scheme: dark` 覆盖。
- **严重级别**：P1
- **用户影响**：系统处于深色模式时，首启页是整屏亮白背景 + 白输入框，与之后的应用深色界面断裂，夜间首启刺眼；输入框/边框/错误色都不跟随语义 token，后续改主题会继续漂移。
- **规范依据**：ui-ux-pro-max `web` Light/Dark Contrast（High：使用语义 token、两主题都要测；不要把浅色灰直接复用到深色）；`veyl-ui` §4「默认浅色，跟随系统深色；两套都完整可用」、§7「颜色只用 §4.1 的 token」。
- **建议修法**：把首启样式改为消费 `:root` 语义 token（`--canvas`、`--card`、`--ink`/`--ink-2`/`--ink-3`、`--hair`/`--hair-strong`、`--link`、`--focus`、`--red`、`--btn-primary-hover` 等），或至少补齐完整深色覆盖；移除硬编码 `#FFFFFF`、`#24262E`、`#E3E0D9`；浅色视觉保持不变；焦点环改用全局 2px `--focus`（同时见 P1-05）。
- **验收点**：浅/深色 × 默认/其他 AI/校验中/错误四态截图核对，深色下无白色面、错误红/链接粉可读、输入框焦点清晰；`prefers-color-scheme` 切换无需刷新即生效。

#### P1-03 首启与设置表单硬编码英文文案，中文界面出现英文标题/字段名

- **模块与位置**：`src/components/Onboarding.tsx:220-222` `<h1>Veyl keeps your line open.</h1>`；`:286` `Base URL`、`:294` placeholder `https://api.example.com`、`:331` `API Key`、`:392` `DeepSeek API Key`（`zh.ts:9-34` / `en.ts:11-39` 无对应 key）；`src/components/Settings.tsx:2016` `<span>Base URL</span>`、`:2047` `<span>API Key</span>`（`settings.provider.name` 等其余字段已走 i18n）。
- **严重级别**：P1
- **用户影响**：中文环境首启第一眼是全英文主标题与「Base URL / API Key / DeepSeek API Key」；设置里 AI 服务商表单同一张表单中英混排；英文环境主标题也无法本地化，新语言无法只靠 i18n 文件切换。
- **规范依据**：ui-ux-pro-max `ux` Form Labels（High：可见标签、统一可读）、Text Reflow（关键文案不能靠硬编码宽度）；`veyl-ui` §6「中文。按钮用动词短语 2–6 字；固定用词」（如无特例，界面文案应进 i18n）。
- **建议修法**：将主标题、字段标签、示例 placeholder 收进 `zh.ts` / `en.ts`（en 保持现值；zh 主标题文案需 PM/产品定稿，例如品牌短句的中文版，不要在代码里直接自拟）；`Base URL` / `API Key` 可保留技术术语但须由 key 控制并在中文侧统一写法；检查所有 `zh.ts`/`en.ts` key 对齐。
- **验收点**：中文/英文切换后首启（Key / 其他 AI）与设置 → AI → 编辑服务商全部文案来自 i18n；新增 key 在 zh/en 同步；`Onboarding.test.tsx` 更新。

#### P1-04 表单字段关联与错误播报缺口（首启自定义、设置服务商、账户钱包、提问卡/确认框、登录）

- **模块与位置**：
  - `Onboarding.tsx:284-360`：自定义 AI 表单三个输入（`#first-run-base-url`、`#first-run-model`、`#first-run-provider-key`）无 `aria-invalid`/`aria-describedby`（hint 也未关联）；`customError` 只有一个 `role="alert"`（`:354`），不指明哪个字段；DeepSeek Key 已有 `aria-invalid`/`aria-describedby`（`:404-405`，可作范本）。
  - `Settings.tsx:2005-2014`（API 类型：`div > span + select` 未绑定 label）、`:2039-2045`（模型：`div > span + input` 未绑定）、`:2068`（`providerError` `<p>` 无 `role="alert"`）、`:2071-2085`（`providerTest` 文本无 `role="status"`）、`:2610-2612`（`domainError` 无 `role="alert"`）；`:2075` 保存按钮忙碌无 `aria-busy`。
  - `AccountSurface.tsx:593-604`：钱包读取错误 `.account-surface__error` 无 `role="alert"`（内部带重试按钮，但错误本身不会被播报）。
  - `AskQuestionCard.tsx:242` `.ask-card__error` 无 `role="alert"`；`AskQuestionDialog.tsx:274` `.ask-question__error` 无 `role="alert"`（回答失败静默）。
  - `MyServerLogin.tsx:305, :352` 错误有 `role="alert"`，但输入框未设 `aria-invalid`/`aria-describedby` 绑定到错误/hint。
- **严重级别**：P1
- **用户影响**：读屏用户在自定义 AI 表单填错时只听到一句概括错误，不知道是哪一项；设置保存/测试/域名开关失败、钱包余额读取失败、提问卡回答失败都不会被播报（错误只在视觉上出现）；键盘用户在某些字段上得不到正确的标签名。
- **规范依据**：ui-ux-pro-max `ux` Error Messages（High：role=alert/aria-live）、Error Placement（High：字段旁具体错误 + `aria-describedby`）、Form Labels（High：`label for` 或包裹）、Focusable Error Summary（High：失败提交后焦点移到错误摘要/首个无效字段）、Submit Feedback（High）；`react` Announce dynamic content（Medium）；`icons` guideline 状态暴露。
- **建议修法**：自定义 AI 表单把三个字段的错误分别绑定 `aria-invalid` + `aria-describedby`，或加焦点可落、字段可跳转的错误摘要并在提交失败时移动焦点；设置里「API 类型」「模型」用 `<label htmlFor>` 或包裹 label；`providerError`、`domainError`、钱包错误、`ask-card__error`、`ask-question__error` 加 `role="alert"`；`providerTest` 状态加 `role="status"`；保存按钮加 `aria-busy`；登录输入框绑定错误 id。
- **验收点**：单元测试断言各错误节点 `role="alert"` / 描述关联；键盘提交空表单后焦点落到错误摘要或首个无效字段；用读屏（**待真机核实**）确认错误被读出。

#### P1-05 多处输入框 `outline: 0` 仅换边框色；首启焦点环 1px，与全局 2px 不一致

- **模块与位置**：`src/styles/app.css:1623-1626`（`.settings-input input/textarea:focus` `outline: 0; border-color: var(--link)`）、`:1639`（`.settings-sync__select:focus`）、`:3467-3470`（`.provider-field input/select:focus`）、`:3578-3581`（`.node-import__field input/select:focus`）、`:4061-4064`（`.invite-prompt__input:focus`）；`Onboarding.tsx` 相关 `:3743-3747`（`.first-run__*:focus-visible { outline: 1px solid var(--first-run-focus) }`）；全局规范在 `:188-193`（2px、offset 2）。
- **严重级别**：P1
- **用户影响**：键盘用户在设置、导入节点、邀请、首启表单中移动焦点时，只有 1px 边框颜色变化，容易丢失当前位置；1px 描边在 Retina 外接屏/低对比显示下更难辨认；与全局 2px 焦点环不一致，焦点可见性依赖屏幕。
- **规范依据**：ui-ux-pro-max `ux` Focus States（High：所有交互控件可见焦点环，含弹窗内）、Focus Appearance（Medium：建议 ≥2px、3:1 对比）；`veyl-ui` §4.1 `--focus`。
- **建议修法**：对所有可聚焦输入/下拉去掉「仅换边框」的做法，统一 `:focus-visible` 2px `var(--focus)` outline（offset 1–2px）或采用 Composer 的 `focus-within` 边框 + 3px 柔和外环；首启 1px 描边改 2px；保留现有布局不跳动。
- **验收点**：键盘遍历设置/导入/邀请/首启/登录表单，每个控件聚焦时 ≥2px 可见焦点指示且对相邻背景 ≥3:1；浅/深色截图核对。

#### P1-06 节点行把可交互按钮嵌进 `role="option"`，且无 listbox 键盘模型

- **模块与位置**：`src/components/ConnectionStage.tsx:1599-1620`（`div role="option" tabIndex={0}`，带 `aria-selected`，内嵌诊断/问 AI/更多按钮 `:1645-1720` 与菜单 `:647-716`）；`:2172`、`:2221`、`:2828` 多个 `role="listbox"`；`:2527-2538` 节点容器在 owned/manual 时 `role="listbox"`、free/custom 时 `role` 消失；来源 tab 用 `role="tablist"`（`:2461-2476`）但 `aria-controls` 都指向同一 `#stage-node-list`，该节点不是 `role="tabpanel"`。
- **严重级别**：P1
- **用户影响**：ARIA APG 的 listbox 要求 option 内不能有可获得焦点的交互子元素；VoiceOver/NVDA 可能把整行读成一个 option 而吞掉子按钮，导致「智能诊断 / 问 AI / 更多」无法通过读屏发现或操作；Tab 进入这些按钮时焦点在 option 内部，读屏上下文混乱；列表没有 ArrowUp/Down 选择语义，与 `role=listbox` 声明的模式不符；不同来源 tab 的容器角色在 listbox/无角色间切换，读屏模式不稳定。
- **规范依据**：ui-ux-pro-max `ux` Screen Reader（Medium：语义 HTML/ARIA 用对，不要 div soup + 错误 ARIA）、Keyboard Navigation（High：Tab 顺序和键盘可完成全部操作）；`icons` guideline（交互控件有可访问名与状态）；`react` 可访问名称查询建议。
- **建议修法**：优先把节点行改为语义列表（`<ul role="list">` / `<li>`）：行主体用 `<button>` 承担选中，诊断/问 AI/更多作为同级 `<button>` 放在行尾；保留现有 Enter/Space 行为（若仍走 roving tabindex 则只用 `aria-current="true"` 标记选中，不用 `option/listbox`）。若保留 tab 语义，给 `#stage-node-list` 补对应 `role="tabpanel"` 或被激活 tab 的 `aria-labelledby`，或退化为普通按钮组以匹配当前键盘行为；不要改变视觉行高/操作布局。
- **验收点**：读屏实测（**待真机核实**）能分别读出节点名、当前选中、延迟和每个行内按钮并能激活；Tab 顺序 = 行选择 → 行内操作；移除 `role=option` 后现有测试（连接/切换/更多菜单）仍绿。

#### P1-07 AI 消息流没有 live region；内联提问卡出现时不移动焦点也不播报

- **模块与位置**：`src/components/ChatView.tsx:83-118`（`.chat__scroll` tabIndex=-1、`.chat__list` 普通 div，无 `role="log"`/`aria-live`/`aria-busy`；消息更新只在近底时自动滚动 `:91-96`）；`src/components/AskQuestionCard.tsx:185-245`（提问卡无 `role="alert"`/`aria-live`，出现时无焦点移动）；`src/components/MessageItem.tsx` 无朗读语义；`.chat__scroll:focus { outline: none }`（`app.css:250-252`）。
- **严重级别**：P1
- **用户影响**：读屏用户在 AI 流式回答和工具卡出现时听不到任何新内容，不知道回复何时开始/结束；AI 提出内联问题（需要选择选项/输入）时，若用户焦点在输入框或别处，没有播报也没有焦点引导，容易漏答直至过期。视觉用户长文生成时若上滚阅读，没有「回到底部/新内容」提示（另见 P2-02）。
- **规范依据**：ui-ux-pro-max `react` Announce dynamic content（Medium：aria-live 动态更新）、`ux` Error Messages 的 live region 思路 / Screen Reader、Loading Indicators（流式状态用 busy 表达）；`ai-chat/design.md` §10 不变量不影响本改法。
- **建议修法**：给消息列表加 `role="log"` + `aria-live="polite"` + `aria-relevant="additions text"`（流式增量注意节流，完成时用 status 播报「回复已完成」）；内联提问卡出现且可见时用 `role="alert"`/焦点移入提问卡（或至少公告 + 「有问题待回答」状态），保持 `Composer` 现有回答路径不变；回复生成中给容器 `aria-busy`。不改消息排列与视觉。
- **验收点**：读屏（**待真机核实**）能听到新回复、完成状态与提问卡出现；用键盘/读屏能在提问卡出现后直接到达选项；补充 ChatView/AskQuestionCard 测试断言 role/live 属性。

#### P1-08 启动空白屏无可见/可读状态；设置服务商加载无 `aria-busy`、测试结果无 live

- **模块与位置**：`src/App.tsx:3257`（`!appUpdate.loaded` 返回 `<div className="app-boot" aria-hidden />`）、`:3270`（`!onboardingLoaded` 同）、`:3280-3281`（`!stageReady` 同）；`src/styles/app.css:1055-1058`（`.app-boot` 只有背景色，无内容/无动画）；对比 `:3263` 的安装中状态有 `role="status"` 文案；`src/components/Settings.tsx:1826-1831` `providersLoading` 只渲染 `settings.ai.reading` 文本（无 `role="status"`/`aria-busy`）；`:2071-2085` `providerTest` 文本无 live。
- **严重级别**：P1
- **用户影响**：启动读盘/读配置或安装包检查慢时，用户看到一块空白画布且读屏完全沉默，容易被当成启动失败/卡死（此前专门为安装更新加了文案，说明这是已知担忧但另三条路径遗漏）；设置里读取服务商、测试连接时读屏用户得不到进行中反馈。
- **规范依据**：ui-ux-pro-max `ux` Loading Indicators（High：稳定骨架/进度 + `aria-busy`，不要冻结界面/长时间无解释）、Empty States（Medium）；`react` Announce dynamic content。
- **建议修法**：给启动空白路径一个轻量可见状态（品牌字标或细进度，带 `role="status" aria-busy="true"`），延迟 >200–300ms 再显示以避免纯本地瞬时启动闪烁；设置服务商加载容器加 `role="status" aria-busy`；`providerTest` 结果用 `role="status"`（错误用 alert，见 P1-04）。
- **验收点**：模拟延迟启动（可用测试 mock）时出现可见状态且读屏可读；快速启动不闪；设置加载/测试中状态有 busy 声明；补单测。

#### P1-09 操作确认提示 1.5s 自动消失且不可手动关闭；错误 toast 用 `role="status"`

- **模块与位置**：`src/components/StageQuickToggles.tsx:42`（`ANNOUNCE_MS = 1500`）、`:104-112`（成功公告 1.5s 后清空）、`:452-460`（成功 `role="status"`、失败 `role="alert"`，无关闭按钮）；`:126, :193, :286` 在下一次切换/提交时无条件 `setNotice(null)`（连错误也清）；`src/App.tsx:3719-3732`（`.app-toast` 无论 level 都用 `role="status"`，`--error` 也是 status；info 4s 自动消失 `:313-316`，error 常驻可关闭）。
- **严重级别**：P1
- **用户影响**：接管方式/流量范围切换成功的确认（含切换后的目标值）只显示 1.5s，阅读慢的用户/读屏用户还没读完就消失，且没有关闭或历史可查；失败的提示会在用户下一次点其他开关时被清掉（尽管带「报告问题」）；错误 toast 用 polite 的 `role="status"`，读屏可能延迟播报或被后续播报打断。
- **规范依据**：ui-ux-pro-max `ux` Toast Notifications（Medium：自动消失 3–5s、只用于非关键信息）、Confirmation Messages（Medium：成功需简短确认）、Error Messages（High：错误用 alert/live）、Contextual Live Badge Updates（High：一个合适的原子状态）。
- **建议修法**：成功 notice 延长到 4–5s 或保留到下一次主动操作并给关闭/收起按钮（不抢主按钮）；错误保持 `role="alert"` 且不因无关操作被静默清掉（或仅在用户关闭/重试后清）；`app-toast--error` 改 `role="alert"`（或 `aria-live="assertive"`）；清理定时器在卸载时完成。
- **验收点**：fake timers 测试成功提示 ≥4s、可关闭；错误在两个连续切换中仍在；toast error 节点 `role="alert"`；读屏实测（**待真机核实**）错误立即播报。

#### P1-10 多处核心按钮/行内操作命中目标偏小（<24px 高或 24–28px）

- **模块与位置**：`src/styles/app.css:1528-1536` `.modal__close` 28×28；`:6033-6043` `.icon-btn` 28×28；`:6610-6617` `.ai-panel__icon` 28×28；`:6800-6810` `.ai-history__action` 24×24；`:8343-8352` `.stage-node__more` 24×24 且默认 `opacity: 0; pointer-events: none`（仅 hover/focus-within/selected/展开时显示）；`:5069-5096` `.copy-btn` 高 26 / `.copy-btn--icon` 26×26；`:841-852` `.msg__copy`（11px 字 + padding 3px 7px ≈ 17px 高）；`:9369-9374` `.mobile-export__download-trigger`（13px×1.3 ≈ 17px 高）；`:1262-1270` `.settings-consult`（13px×1.6 ≈ 21px 高）；`:3772-3780` `.first-run__link`（≈ 21px 高）；`:8579-8600` `.stage-runway`（12px 行高 + 下方 10px ≈ 28px 高）。对比已有扩区范例：`.stage-quick__chip::after`（`:8624`，命中约 44 高）、`.stage-node__repair/ask::after`（`:8323-8327`）、`.mobile-export__link::after`（`:9321-9325`，约 32 高）。
- **严重级别**：P1
- **用户影响**：小窗口或触控板/触屏用户点击「复制已复制」「在其它设备上使用→下载入口」「咨询 AI」「首启获取 Key/其他 AI」「余额预估」「历史重命名/删除」「节点更多」时容易点偏或误触邻近控件；`.stage-node__more` 依赖 hover 才显形，触屏/无悬停设备难以发现；部分 <24px 高按钮仅靠间距例外勉强达标。
- **规范依据**：ui-ux-pro-max `web` Touch Target Size（Critical：iOS 44pt / Android 48dp；web 按 WCAG 2.5.8 24 CSS px 与例外单独评估）、`ux` Touch Target Size（High）、Touch Spacing（8px）；`icons` 交互控件可发现性。
- **建议修法**：沿用仓库已有 `::after` 扩区模式把上述文字触发/小图标按钮的命中区扩到 ≥44×44（视觉尺寸不变，保持与邻控件的 8px 间距不重叠）；`.stage-node__more` 在触屏/窄宽或行选中时保持可见；`msg__copy`/下载触发/咨询 AI/首启链接至少达到 24×24 连续命中区，建议 44 高；`icon-btn`/`modal__close`/`ai-panel__icon` 扩到 36–44 命中区或保持视觉 28 用伪元素扩区；避免扩区覆盖其他可点区域。
- **验收点**：逐控件测量命中矩形（≥24×24，目标 ≥44 高；相邻 8px 不重叠）；320–519 容器宽度与 900 窗口无重叠误触；键盘焦点环仍围绕可见形状；样式测试/截图核对间距未被撑开。

#### P1-11 地标缺失：「我的服务器」中间区与首启页根元素不是 `<main>`

- **模块与位置**：`src/components/MyServersPage.tsx:139, :153, :195, :208, :232, :265, :275` 所有分支根元素均为 `<div className="myservers …">`；`src/App.tsx:3405-3470` 在 servers destination 直接渲染 `MyServersRail` + `MyServersPage`（无外层 `<main>`）；对比向导 `App.tsx:3436` 有 `<main>`、`MobileExport.tsx:905` 有 `<main>`、`ConnectionStage.tsx:2242` 有 `<main>`；`Onboarding.tsx:215` 根为 `<div className="first-run">`。
- **严重级别**：P1
- **用户影响**：读屏用户用 landmarks/「跳到主内容」时，在「我的服务器」列表/详情/空态与首启页找不到 main 地标，需要在 nav/aside 与杂项区域里翻找；同一应用内不同页面地标结构不一致。
- **规范依据**：ui-ux-pro-max `ux` Screen Reader（Medium：用 `<main>` 等语义 HTML）、Keyboard Navigation（High：可预测的导航顺序）；`veyl-ui` §1 三栏布局不排斥语义地标。
- **建议修法**：把 `MyServersPage` 所有空态/详情分支收进单一 `<main className="myservers">`（或在 App.tsx 包一层），保证同屏唯一；`Onboarding` 根改 `<main>`（其内容独立成页）；不改视觉与 DOM 层级样式。
- **验收点**：每个 destination/首启页仅 1 个 `<main>`，读屏地标列表含导航（nav）、左栏（aside/complementary）、主内容（main）；现有测试中依赖 `div.myservers` 选择器的同步调整或保留类名。

### 2.3 P2（可排后或可接受项）

#### P2-01 部分说明/提示类文字用 11px，处于规范边缘

- **位置**：`src/styles/app.css:286-292`（`.msg__role` 11px）、`:342-349`（`.msg__notice` 11px）、`:744-753`（`.composer__hint` 11px）；`veyl-ui` §4.2 允许 11px 仅用于小标签/时间。
- **影响**：消息角色、输入框提示在 14px 正文旁明显偏小，英文长提示更吃力。
- **依据**：ui-ux-pro-max `web` Base Font Size / 可读性（正文至少 12，界面正文 14）；`veyl-ui` §4.2「正文最小 12px」。
- **建议**：把提示性的 `.msg__notice`/`.composer__hint` 提到 12px，纯标签（`.msg__role`/时间）保留 11px；逐处界面核对行高，属排版微调。
- **验收点**：11px 仅用于短标签；正文提示 12px 不引起换行溢出（中英文长句截图核对）。

#### P2-02 AI 长会话滚动体验与性能：无「回到底部/新回复」提示、无列表虚拟化

- **位置**：`src/components/ChatView.tsx:81-101`（仅近底时自动跟随，无跳转按钮/新消息标记）、`:83-118`（全部消息一次性渲染）；`app.css:250-252`（`.chat__scroll:focus { outline: none }`，程序聚焦后无可见焦点）。
- **影响**：长回答/长会话中用户上滚阅读后，新内容到来没有可见提示；数千条消息的工具卡渲染变慢；点预制问题后焦点落到无角色无可见指示的滚动容器，读屏可能不报位置。
- **依据**：ui-ux-pro-max `ux` Focus States（High）、Performance 分类（长列表建议虚拟化/保留布局）；`veyl-ui` §2 AI 卡片只渲染 `action_card`。
- **建议**：上滚离开底部且流式进行时显示「有新内容 ↓」按钮（点击回底）；`.chat__scroll` 增加可访问角色/名称或焦点落点改为消息列表 `role=log`（与 P1-07 协同）；长会话虚拟化视性能实测再定（**待界面核实**）。
- **验收点**：上滚后新消息出现按钮且键盘可达；点击回底；读屏聚焦消息区有名称；长会话滚动流畅。

#### P2-03 移动导出当前实现细节：随桌面导出第一批一并按设计稿替换（已解决，2026-12-18 复审）

- **状态**：已由桌面导出第一批解决（随未提交前端批次待提交）。原三处问题均已替换：`externalLink` 统一 `rel="noreferrer"`、无 `target`、`preventDefault` 后走 `openExternal`（`MobileExport.tsx:747-768`）；`mergePlatforms` 按 platform 逐项合并 `FALLBACK_PLATFORMS`，桌面平台强制不出码（`:280-298`）；兜底行 `copyTargets` 双按钮各存状态/定时器，切行、打开/执行重新生成、重载与卸载清理（`:632-655`、`:846-855`、`:916-937`）；9 行顺序、三形态面板、混合 298 / 纯桌面 174 下载卡、分组标题/分隔线、sing-box 实验说明与 `rel="noreferrer"`、无返回按钮与 Esc 仅处理就地浮层均已落地（`app.css` 导出版块 `6b8deaed…`）。
- **原位置（基线 `9579ee07`）**：`src/components/MobileExport.tsx:471-484`（无 `rel="noreferrer"`）、`:716-723`（整组回落）、`:378-420` 附近单复制状态；`src/styles/app.css:9396-9405` 下载卡固定宽/定位。
- **复审范围与所审 sha1（2026-12-18）**：`src/components/MobileExport.tsx` `54ce8cc2f9db59f2d524cf8edf76e38298538f52`、`src/components/MobileExport.test.tsx` `853e4894c17a841f0dc1f1e5de194fa6c9fdf6ef`、`src/components/MobileExport.layout.test.tsx` `43e9f88297ea72e6a57265a11543f936f4ae9913`、`src/i18n/zh.ts` `2f61dd9f79cf5052915961275114df4670973ab6`、`src/i18n/en.ts` `a04f241ee0c1b823e8b14241e7acacae57675e31`；`src/styles/app.css` 复审开始时为 `0d2c8d8b0c30a48291828edd2dc3b600474363d5`，复审过程中其他未提交批次更新了该共享文件，当前整体为 `6a99886d1e37c1c9142da690295fecf04d55953c`，本次仅对桌面导出版块负责（该区块 `6b8deaed157b317c518ca95c2341b6f5911bc979`，复核与所读一致）。设计依据 `docs/design/my-servers/desktop-export.md`（`2f6e86b4e9eeb951d22e6ca455385de62086c27a`）§2–§7。
- **范围区分（其他未提交批次影响）**：`app.css` 同时含 B1-1 等非桌面导出改动，`zh.ts`/`en.ts` 同时含 B1-3/B1-7c 等键；本次只审桌面导出相关 CSS 区块与 `mobile.*` / 沿用复制文案，未对这些共享文件里其他批次的改动重新评审。工作区其余未提交文件（`App.tsx`、Rust 后端、`Settings` / `Onboarding` / `StageQuickToggles` 等）不在本次复审范围；桌面导出的 App 接线沿用 Mira 之前审过的版本。zh/en 总 key 1923/1923、`mobile.*` 54/54 同序，`mobile.meta.both` 已删。
- **复审结论**：桌面版导出范围内**未发现新增 P0/P1**；与 `desktop-export.md` §2–§7 的 9 行顺序、三形态面板与状态分支、逐平台合并、150ms 悬停宽限、点击钉住/Esc/点外部与焦点归还、双复制独立反馈、Tab/方向键/Home/End、外链 `rel="noreferrer"` 无 `target`、sing-box 实验说明条件、i18n key 值逐项核对一致；`MobileExport.layout.test.tsx` 的 CSS 契约断言覆盖到窄版规则。新增 1 条基线遗留 P2（见 P2-08）；1 条窄版命中区残余归入 P1-10（见下）。
- **残余（不另编号）**：P2-08（下载触发按钮收起时 `aria-controls` 悬空）已于 2026-12-18 修复并评审通过（见下）；P1-10 范围内，窄版（≤519 容器）手机平台链接与 veyl-cli 官网链接仍是通用 `.mobile-export__link::after` 约 41px 高（桌面链接 44、触发项约 45、sing-box 实验说明链接约 45 已达标），随 B1-2 一并处理；宽版桌面导出触发项命中区约 32px 高，符合设计宽版规格。
- **待真机/界面核实（仅检查项，非静态结论）**：320/375/459/519 及 460–519 容器下卡片右对齐、最大宽度、混合卡 298 在窄面板的左缘重叠/裁切与列表内部滚动 + `scrollIntoView`；浅/深色下新增文案/链接/焦点环对比；VoiceOver 读 9 个 tab 名（含推荐与 meta）、下载卡电脑/手机分组与链接、隐藏下载码 `alt="" aria-hidden`、单/双复制 `role=status`；纯键盘走完整 Tab 顺序、重新生成确认 Esc/焦点归还、下载卡 Esc/点外部/悬停 150ms 手感；真机点击各平台外链确认走系统浏览器且不离开 WebView；reduced-motion 下骨架/过渡。
- **依据**：`docs/design/my-servers/desktop-export.md` §4/§5/§6/§7；ui-ux-pro-max `ux` Compact Label Overflow/Toast 状态一致性。
- **验收点**：按 `desktop-export.md` §8 真机走查与 `MobileExport.test.tsx` / `MobileExport.layout.test.tsx` 全绿（本次未运行测试，按约束由用户执行）。

#### P2-04 来源 tab 与容器的 ARIA 收尾

- **位置**：`src/components/ConnectionStage.tsx:2461-2476`（`role="tablist"` 未声明 `aria-orientation`；每个 tab 的 `aria-controls="stage-node-list"` 指向同一元素，而该元素 `:2527-2538` 只在部分 tab 有 `role="listbox"`，无 `role="tabpanel"`）；`src/components/StageQuickToggles.tsx:330-357`（chips 有 `aria-haspopup="listbox"`/`aria-expanded`，缺 `aria-controls` 指向菜单 id）。
- **影响**：读屏用户切换来源时不确定当前面板位置；chips 展开后与菜单的关联弱。
- **依据**：ui-ux-pro-max `icons` guideline（暴露 `aria-expanded`/控件关联）、`ux` Screen Reader。
- **建议**：与 P1-06 一起整理：面板容器统一角色或去掉 tab 语义；chips 补 `aria-controls`/菜单 id；如 tab 横向一排无需方向键则保持现状，但补 `aria-orientation="horizontal"` 更明确。
- **验收点**：ARIA 检查无 dangling `aria-controls`；tab 切换面板关系可被读屏识别（**待真机核实**）。

#### P2-05 首启标题在 701–900px 区间的溢出风险

- **位置**：`src/styles/app.css:3647-3658` `.first-run__title { width: max-content; max-width: 640px; white-space: nowrap }` + `.first-run__shell { max-width: 400px }`（`:3625-3633`）；`:3952-3958` 仅在 `max-width: 700px` 恢复正常换行。
- **影响**：701–900px 窗口下，英文 24px 标题可能比 400px 壳更宽、向两侧溢出，与品牌/表单对齐错位（**待界面核实**，取决于系统字体宽度）。
- **依据**：ui-ux-pro-max `ux` Text Reflow and Spacing（Critical：窄宽不得裁切/溢出）、Compact Label Overflow。
- **建议**：把换行断点提高到壳宽相关值（如 480px）或默认 `white-space: normal; max-width: 100%`；与 P1-03 的 i18n 标题一起改。
- **验收点**：701/768/800px 宽截图标题完整不溢出，中英文都正常换行。

#### P2-06 确认对话框对中文选项文案的正则匹配在英文会话有风险

- **位置**：`src/components/AskQuestionDialog.tsx:92-103`（`/升级|更新/`、`/取消|暂不|稍后…/` 等中文正则决定 `upgradeAnswer`/`cancelAnswer`/`confirmAnswer`）；`:121-130` 附近默认焦点用 `cancelAnswer` 的索引计算。
- **影响**：若英文会话下 Host 返回英文选项（如 "Upgrade and restart" / "Cancel"），`cancelAnswer` 回落为 `"取消"`（不在 options 中），`cancelIndex=-1`，默认焦点与回传值匹配可能落到确认项，存在误触破坏性操作风险（**待真机/界面核实**：取决于 Host 回传文案语言）。
- **依据**：ui-ux-pro-max `ux` Confirmation Dialogs（High：破坏性操作默认应安全）、Error Recovery；`ai-chat/design.md` §10 不变量 6（英文会话使用英文工具描述与提示词）。
- **建议**：先用真机/契约确认 Host 在英文会话传回的 options 与 `default_index`；若可能英文，改为基于 `default_index`/结构化字段判断确认/取消，取消类文案同时匹配中英文并保留「找不到取消时默认焦点不落确认」的安全回退。
- **验收点**：中/英文会话下四类确认框默认焦点在安全项（含 issue_submit 强制取消）；点击回传值与 Host 选项字面量一致；补单测。

#### P2-07 文档与实现的口径差异：首启页 vs 试用首启「直达舞台」

- **位置**：`docs/design/trial-onboarding/design.md:14-19`（用户方向：首启直接落在连接舞台，不做开始选择/引导）；`src/config/onboarding.ts:37-42`（`shouldShowOnboarding`：无可用 AI 且未跳过时显示首启页）；`veyl-ui` §5.1（首次安装全屏一屏三个入口）。
- **影响**：不是界面缺陷；两份设计文档对「首次安装第一屏」描述不一致，评审/测试可能据此误判。
- **依据**：`veyl-ui` 与模块文档同步要求；阶段 0 只记录。
- **建议**：由 PM/Lena 在 W7 文档同步时统一表述（例如首启页仅在 AI 未配置且未跳过时出现，跳过/配置后直达舞台并进入试用自动准备），不在本轮 UI 改动中改变行为。
- **验收点**：`trial-onboarding/design.md`、`veyl-ui` 与代码 gate 描述一致。

#### P2-08 桌面导出下载触发按钮在卡片收起时 `aria-controls` 指向不存在的节点（基线遗留，2026-12-18 已解决）

- **状态**：已解决（2026-12-18 复审 + Mira 评审通过可提交）。修复后内容 sha1：`src/components/MobileExport.tsx` `49667afb5b12774fb60fd1df153fc05ab438144f`、`src/components/MobileExport.test.tsx` `7f8986fcb1a555fb9e6c83501e5f6f094402ec3e`（修自 `54ce8cc2…` / `853e4894…`）。触发按钮改为 `aria-controls={downloadOpen ? "mobile-export-download-card" : undefined}`，保留 `aria-expanded={downloadOpen}`、卡片 id 与点击/悬停/Esc/焦点归还逻辑；测试补充收起态无 `aria-controls`、展开后指向现存卡片 id、点外部与 Esc 关闭后移除的断言。仅改上述两个文件（`MobileExport.layout.test.tsx` 为其他会话的 `13ba42a7…`，本项未改）；未 commit、未跑测试/构建。
- **位置**：`src/components/MobileExport.tsx:1111-1112`（`aria-expanded={downloadOpen}` 同时恒定渲染 `aria-controls="mobile-export-download-card"`）；`:1117-1120`（卡片只在 `downloadOpen` 时挂载并生成该 id）。基线 `9579ee07` 同位置已有此写法（当时行 `:734-735` / `:742`），桌面导出第一批延续未改；修复位置 `:1111-1115`。
- **影响**：卡片收起/未悬停/未钉住时，辅助技术读到的 `aria-controls` 是悬空 IDREF；与本次 B2-2/P2-04 刚统一的「只在弹出层展开时挂 `aria-controls`」口径不一致。不影响点击/Esc/焦点归还，属 ARIA 清理项。
- **依据**：ui-ux-pro-max `ux` Screen Reader（语义/ARIA 用对）、`icons` guideline（暴露 `aria-expanded`/关联控件）；P2-04 / B2-2 的避免 dangling `aria-controls` 口径。
- **建议修法**：触发按钮改为 `aria-controls={downloadOpen ? "mobile-export-download-card" : undefined}`（保留 `aria-expanded={downloadOpen}`），或让卡片常驻 DOM 仅隐藏；补测试断言开合时 `aria-controls` 的值与目标存在性。
- **验收点**：收起/悬停打开/点击钉住三态下 `aria-controls` 不指向不存在节点，`aria-expanded` 与实际一致；现有下载卡 hover/Esc/点外部/焦点归还测试仍绿（**待真机读屏核实**）。
- **残余 / 待核实**：修复已落地并复审，但真实读屏（VoiceOver/NVDA）在收起/悬停/钉住三态下的朗读与焦点归还仍需真机核实；按约束未运行测试/构建，定向与整树 vitest 由用户执行。

## 3. 主题聚合与建议分批

### 3.1 主题聚合

1. **模态与键盘可访问性**（P0-01、P0-02、P1-05、P1-06、P1-11）：所有 `aria-modal` 统一焦点陷阱/Esc/归还；焦点可见性；节点行语义；地标。
2. **视觉基线：token / 深色 / 对比度 / 命中目标**（P1-01、P1-02、P1-10、P2-01、P2-05）：左栏对比度、首启 token 化、触控目标扩区、11px 说明文字、标题溢出。
3. **表单与状态反馈**（P1-04、P1-08、P1-09）：字段/错误关联、`role=alert`/`status`、busy、toast/notice 时长与角色。
4. **AI 对话可访问性**（P1-07、P2-02、P2-06）：live region、提问卡焦点、长会话滚动、确认选项语言。
5. **文案与 i18n**（P1-03、P2-07）：硬编码英文清理、zh/en 对齐、设计文档口径。
6. **移动/桌面导出**（P2-03）：随 `desktop-export.md` 第一批实现统一做，不单独返工。

### 3.2 建议批次（按文件边界；每批 2–4 文件；P0 优先）

> 文件冲突规则：`src/styles/app.css` 与 `src/i18n/zh.ts` / `src/i18n/en.ts` 是全 App 共享文件，**同一时刻只能有一个子会话编辑**；下表「app.css 串行队列」的批次按顺序做，其余不碰这些共享文件的批次可并行。每批验收都需要：定向 vitest 由用户跑（≤4 核）、真机/界面核对、Mira 评审，子会话不 commit。

#### 第一波：P0（立即，互不冲突可并行）

| 批次 | 内容 / 对应问题 | 改动文件 | 并行说明 |
|---|---|---|---|
| B0-1 | 设置「咨询 AI」窄窗响应式（P0-01） | `src/styles/app.css`（仅 .settings-backdrop/.settings-assistant 相关段）、`src/components/Settings.layout.test.tsx`（或 Settings.network.test.tsx 增加用例） | 独占 app.css；其余批次不碰 CSS |
| B0-2 | 左栏抽屉真模态：`useFocusTrap` + Esc + 归还焦点 + 触发按钮 `aria-controls`（P0-02） | `src/components/MyServersRail.tsx`、`src/components/MyServersRail.test.tsx` | 不碰 CSS，可与 B0-1 并行 |
| B0-3 | 权限引导 + 登录弹层焦点陷阱/Esc/归还（P0-02） | `src/components/HelperPermissionDialog.tsx`、`src/components/HelperPermissionDialog.test.tsx`、`src/components/MyServerLogin.tsx`、`src/components/MyServerLogin.test.tsx` | 与 B0-2 不重文件，可并行 |
| B0-4 | 控制台订阅弹层与内联确认的焦点管理（P0-02） | `src/components/ConnectionStage.tsx`、`src/components/ConnectionStage.test.tsx` | 不碰 CSS，可与 B0-1/2/3 并行 |

#### 第二波：全局基线与表单（app.css/i18n 串行，组件并行）

| 批次 | 内容 / 对应问题 | 改动文件 | 依赖/说明 |
|---|---|---|---|
| B1-1 | 左栏对比度 token、首启深色 token 化、焦点环 2px 统一、标题溢出、11px 提示微调（P1-01、P1-02、P1-05、P2-01、P2-05） | `src/styles/app.css` | 接在 B0-1 之后（app.css 串行） |
| B1-2 | 触控命中区扩区（P1-10，纯 CSS 部分） | `src/styles/app.css` | 接在 B1-1 之后（app.css 串行），与 B1-1 可合批评审但不宜并行编辑 |
| B1-3 | 首启文案 i18n + 自定义表单字段错误关联 + 根 `<main>`（P1-03、P1-04 首启部分、P1-11 首启部分） | `src/components/Onboarding.tsx`、`src/i18n/zh.ts`、`src/i18n/en.ts`、`src/components/Onboarding.test.tsx` | 独占 i18n 文件（串行）；zh 主标题文案需 PM 先定；与 B0 批并行 |
| B1-4 | 设置服务商/域名错误、模型/API 类型标签、providersLoading aria-busy、providerTest live（P1-03 设置部分、P1-04、P1-08 部分） | `src/components/Settings.tsx`、`src/components/Settings.network.test.tsx`（或 Settings.layout.test.tsx） | 不碰 CSS/i18n（若新增 key 需等 B1-3 之后串行）；可在 B1-1 实现后跑 |
| B1-5 | 启动空白状态与加载可感知（P1-08 App 部分） | `src/App.tsx`、`src/styles/app.css`（.app-boot 段）、（若有无 App 测试则新增/更新） | 修改 app.css 需排在 B1-2 之后；App.tsx 与其他批不冲突 |
| B1-6 | 操作反馈时长/角色：StageQuickToggles 成功提示时长+关闭、清空策略、app-toast error 改 alert（P1-09） | `src/components/StageQuickToggles.tsx`、`src/components/StageQuickToggles.test.tsx`、`src/App.tsx` | 与 B1-5 都改 App.tsx，需先后做或合并成一批评审；不碰 CSS |
| B1-7 | 账户钱包错误/提问卡/提问对话框错误 role=alert + 登录字段错误绑定（P1-04 其余部分） | `src/components/AccountSurface.tsx`、`src/components/AskQuestionCard.tsx`、`src/components/AskQuestionDialog.tsx`、（测试对应文件选 1–2 个） | 不碰 CSS/i18n；可与 B0/B1-4 并行 |

#### 第三波：结构、AI 与收尾

| 批次 | 内容 / 对应问题 | 改动文件 | 依赖/说明 |
|---|---|---|---|
| B2-1 | 我的服务器根 `<main>`（P1-11 剩余）+ 列表/空态可访问名清理 | `src/components/MyServersPage.tsx`、`src/components/MyServersPage.test.tsx` | 小批次，可随时做 |
| B2-2 | 节点行语义重构（listbox/option → 列表/按钮或完整模型）+ 来源 tab/容器 ARIA 收尾（P1-06、P2-04） | `src/components/ConnectionStage.tsx`、`src/components/ConnectionStage.test.tsx`、`src/components/StageQuickToggles.tsx`（aria-controls）、`src/styles/app.css`（如选择器变动需要） | 必须等 B0-4 评审通过（同文件）；改 CSS 时排 app.css 队尾 |
| B2-3 | AI 消息流 live region、提问卡出现聚焦/播报、ChatView 滚动提示与焦点（P1-07、P2-02） | `src/components/ChatView.tsx`、`src/components/ChatView.test.tsx`、`src/components/AskQuestionCard.tsx`（若 B1-7 已改则协调）、`src/styles/app.css`（回底按钮样式） | 依赖 B1-7 对 AskQuestionCard 的改动；改 CSS 排 app.css 队尾 |
| B2-4 | 桌面版导出第一批实现（P2-03，按 `desktop-export.md` §2–§7 拆成 2–3 个更小批次：数据/兜底 → 组件/键盘 → 样式/文案/测试）；同时替换现有 `externalLink`/回落/复制状态 | `src/components/MobileExport.tsx`、`src/components/MobileExport.test.tsx`、`src/i18n/zh.ts`、`src/i18n/en.ts`、`src/styles/app.css` 等 | 需与后端待提交批次（`mobile.rs`/`commands.rs`）对齐契约后再派；i18n/app.css 排在共享文件队尾 |
| B2-5 | 英文会话确认框安全回退与选项匹配核实、文档口径同步、全量回归（P2-06、P2-07） | `src/components/AskQuestionDialog.tsx`（待真机核实后再定改法）、`docs/design/trial-onboarding/design.md`（Lena）、`docs/design/...` 受影响验收清单 | 最后一批；先真机验证英文 Host 回传再决定是否改代码 |

### 3.3 不违反锁定规则的核对

- 以上所有修法均保留：两个 destination、客户端无左栏、右栏 AI、设置三 tab + 顶部咨询 AI、账户独立弹层、舞台唯一主按钮、状态色/强调色用途、浅色默认与深色 token 体系、服务器详情不提供连接入口、移动/桌面导出入口位置。
- 未建议新增依赖、字体、组件库、新的目的地或新的产品功能；P0-01 只调窄窗布局断点，P1-07 只加 live/焦点语义，P1-06 只调整行/列表 ARIA 语义，均不改变现有可见信息架构与文案口径（除 P1-03 需 PM 确认中文标题文案）。

## 4. 待真机 / 界面核实清单（阶段 2 前尽量补齐）

1. P0-01：900/1024/1059px 窗口点「咨询 AI」后的实际裁切/滚动表现。
2. P0-02 / P1-06 / P1-07：VoiceOver（macOS）实际朗读节点行内按钮、AI 流式回复与提问卡的顺序与可达性。
3. P2-05：701–900px 宽首启标题实际宽度是否溢出。
4. P2-06：英文会话下 `AskQuestionDialog` 四类确认框的 options 文案、`default_index` 与默认焦点。
5. 320–519 容器宽度（移动导出内）及 900×600 最小窗口下：向导摘要栏、设置 640 内网格、移动导出卡片、弹窗长内容的溢出/滚动。
6. P1-05 / 深色：设置/首启/导入表单焦点环在真实 macOS 渲染与浅/深色下的可见度。
7. 全 App 动效在 `prefers-reduced-motion: reduce` 下实机确认（静态已确认全局 0.01ms 规则 + 首启 dots 关闭）。
