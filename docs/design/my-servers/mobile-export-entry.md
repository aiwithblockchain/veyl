# 「在其它设备上使用」入口与页面流：设计方案

> 状态：已实现（入口与页面级解耦 `467c34b1` / `cd034d3a`，无就绪服务器空态 `d202c39b`；桌面导出第一批见 `desktop-export.md`；2026-12-18 真机评审后的交互定稿见 §2.3 / §2.6）。
> 依据：`product-designer`（信息架构与用户旅程）、`ui-ux-pro-max`（导航与可发现性条目）、`veyl-ui`（本项目硬规则）、
> 现状代码：`src/components/MyServersRail.tsx`、`src/components/MobileExport.tsx`、`src/App.tsx`；
> 现有文档：`docs/design/my-servers/requirements.md` §7、`design.md` §7、`flows.md` §10。

## 1. 现状与问题

> 历史记录（改造前的现状，已过时；当前交互见 §2.3 / §2.6）。

现状：

- 入口在「我的服务器」左栏底部，「新建节点」实心主按钮下方的一行 13px 文字（电话图标 + 「在其它设备上使用」）；窄窗口收进抽屉，同样位于底部。
- 点击后中间区换成导出页（`MobileExport`），仍属于「我的服务器」destination；左栏的入口行与当前选中的服务器行同时显示选中态。
- 顶栏返回按钮写的是「返回『服务器名』」，返回后落到那台服务器的详情。
- 页面内容与选中的服务器无关：导出的是账户级远程配置（邮箱账户 + 至少一台节点就绪的服务器），客户端侧扫码导入的是同一份配置。

用户反馈的两个问题：

1. **入口不够显眼**：被实心主按钮压在下面，只有一行 13px 灰字，读起来像主按钮的注脚。
2. **上下文耦合别扭**：页面与服务器无关，但返回按钮写着具体服务器名，左栏还同时高亮那台服务器，暗示「导出属于这台机器」。

## 2. 设计结论

### 2.1 属于哪个 destination

**保留在「我的服务器」destination，但把页面定义为 destination 级页面，不是服务器详情的一层。**

理由：

- 导出能力的前提是「账户里有已就绪的付费服务器」；入口门禁（登录 + 服务器列表可读；没有就绪服务器也显示入口，页内给空态）与服务器列表同源，放在服务器 destination 不需要第二套门禁。
- `veyl-ui` §1 明确只有两个 destination（「我的服务器」中间区包含移动端导出），§3 把移动端导出定义为「我的服务器里的一层」。彻底换 destination 会改动锁定的信息架构，而收益主要是措辞与高亮，不值得。
- 「客户端」destination 被锁定为连接舞台：一屏只有一个主按钮、节点区按来源分 tab。把一个只对付费节点开放、与连接无关的导出动作放进去，会与连接主流程抢注意力，也违反「卖服务器而不是卖席位」的现有叙事。
- 账户弹层（头像）承载登录、余额、账单、退出；导出是「把节点装到别的设备」，不是账户财务操作，放进去反而更难被发现。

因此：**不做 destination 级的彻底解耦，做页面级解耦**——不依赖选中的服务器、不设页内返回按钮（Esc 只处理就地浮层，见 §2.3）、打开时不再高亮某台服务器。

### 2.2 入口

- 入口固定在「我的服务器」左栏最底部（与滚动区同级、不随服务器列表滚动），是一个贴左右与底边的全宽 footer 区：与左栏同底 `--rail`（导航层比内容底 `--canvas` 压深一档）、无浮动边，上方 1px `--hair-strong` 发丝线与列表分隔，内边距上下 8px、左右 0（横向内边距在入口行上，悬停背景横贯全宽）；footer 里是整宽 40px 的入口行（电话图标与 13/500 `--ink` 文案同色，右侧 `--ink-3` chevron；悬停整行 `--bg-hover`，选中 2px `--focus` 左竖条 + 文字 600，不铺白色底）。这样列表与底部入口有清晰界线，入口又不是浮出来的白卡。「新建节点」实心按钮在列表区顶部（上 8px / 下 12px 外边距，与第一张卡片拉开），只在有服务器时出现在左栏；0 台时左栏不渲染新建按钮，整屏唯一主按钮是中间空态的「新建节点」；标题行不放 ＋ 图标。
- **抽屉保持既有顺序**：新建节点 ghost 按钮在顶部（与停靠左栏同一条门禁：有服务器且列表可读时才渲染，0 台时不出现），入口行固定在抽屉底部 footer（试用旁注之后，上方发丝线、同底）；抽屉整层同铺 `--rail`，footer 才不露异色。
- 入口行整宽、40px 高：电话图标 14px 与 13px / 500 `--ink` 文字同色 + 右侧 chevron（`--ink-3`）；背景透明，悬停 `--bg-hover`；focus-visible `--focus` 2px 内描边。它不升级成实心按钮，沿用连接舞台的主按钮唯一原则（`veyl-ui` §2），避免同屏两枚同权重按钮。
- 导出页打开时：入口行显示选中态；**服务器行不再显示选中态**（`selectedId` 按 `mobileExportOpen ? null : myServers.selectedId` 条件传值），页面内容与任何一台机器无关。「新建节点」仍在列表顶部，可随时新建。

### 2.3 离开与 Esc 语义（2026-12-18 真机评审定稿）

- 顶栏不再有返回按钮：导出页与「我的服务器」无级联关系，页头右上角只留「不会操作？问 AI」。原「返回我的服务器」按钮与 `mobile.backRoot` 已删除。
- Esc 只处理就地浮层：「重新生成」确认浮层 → 取消；下载卡 → 关闭并把焦点还给触发按钮；无浮层时不操作、不离开页面。焦点在页面外（右栏输入框或其它弹层）时不处理。
- 离开导出页走左栏服务器行（点行即回该服务器详情）、activity 图标（回列表根并清掉选中服务器）或空态动作（「查看服务器」/「新建节点」）。打开导出页时服务器行不高亮、只入口行显示选中，当次进入不改选中服务器。
- 焦点：打开时进页面标题；离开后由被点目标（服务器行 / activity 图标 / 空态动作）接管。

### 2.4 是否先选配置/节点组

**不选，直接导出当前配置。** `veyl-ui` §1/§3 锁定「只有一套全局配置、没有配置列表、没有节点组」；节点按来源分三组，导出的是账户级远程订阅（只含付费且节点已就绪的服务器，免费与试用不包含，空态说明见 `mobile.noReady.unavailableBody`）。页面只在标题下说明范围，不引入选择步骤。

### 2.5 页面文案

| 位置 | 文案 |
|---|---|
| 标题 | `在其它设备上使用`（不变） |
| 导语 | `把你买来的节点装到手机或另一台电脑。按提示扫码、复制链接或导出文件。` |
| 页头 | 右上角只有 `不会操作？问 AI`；无返回按钮（§2.3） |
| 范围说明 | 并入导语，不加第二行技术说明；不出现「订阅」「配置格式」这类词（`veyl-ui` §6） |
| 空态（`none`，0 台服务器） | 标题 `还没有可用的服务器节点`；说明 `新建一台服务器后，就能用二维码或链接把它装到手机或另一台电脑。`；主按钮 `.btn--primary` `新建节点`（直接打开新建节点向导） |
| 空态（`provisioning`，有服务器在 creating/booting/installing/verifying） | 标题 `服务器正在建机`；说明 `建好后这里会给出链接和二维码。可以先去服务器列表看进度。`；ghost `查看服务器`（收起导出页回服务器列表） |
| 空态（`unavailable`，有服务器但都未就绪且不在建机中） | 标题 `还没有可用的服务器节点`；说明 `免费和试用节点不能导出到其它设备。新建一台服务器后，就能用二维码或链接把它装到手机或另一台电脑。`；ghost `新建节点`（已有服务器时左栏顶部已有实心新建，此处保持 ghost） |

`mobile_export_get` 返回 `no_ready_server` 时，所有 App 行（含 veyl-cli 与「我的 App 不在列表里」）共用同一套三段式空态（标题 + 说明 + 动作），不显示 app 专属「用 X 扫码导入」标题与码位（二维码/骨架/复制/重新生成）；客户端列表、下载入口、问 AI（提示词状态仍 `no_ready_server`）、底部归属句保留。i18n 键为 `mobile.noReady.*`（`title` / `provisioningTitle` / `noneBody` / `provisioningBody` / `unavailableBody` / `newNode` / `viewServers`；旧 `mobile.paidOnly`、`mobile.goCreate` 已删除）。

导语替换现有的「选你要用的设备或 App，还没有就先装一个。」：新导语先说「导出的是什么」（买来的节点，不是当前连接的单个节点），再说「怎么用」（扫码、复制链接或导出文件，覆盖 veyl-cli 的第三条路径），直接回答页面与服务器的关系。

### 2.6 客户端列表九行与页面交互（桌面导出第一批，2026-12-18；详见 `desktop-export.md`）

行列表固定为 9 行（单一 `tablist`、无分组标题；推荐徽标只有 veyl-cli；左列 168–200px）：

| # | 行 | meta（zh） | 面板形态 |
|---|---|---|---|
| 1 | veyl-cli（推荐、默认选中） | `Windows / macOS` | 纯链接：复制链接、导出配置文件、官网下载入口（不变） |
| 2 | Clash Mi | `电脑 + 手机` | 混合（200 码 + 复制链接 + 重新生成；导入格式 clash） |
| 3 | Clash Verge Rev | `Windows / macOS / Linux` | 纯桌面（无码；标题「在 Clash Verge Rev 里粘贴链接」；复制链接 + 重新生成；导入格式 clash） |
| 4 | FlClash | `电脑 + 手机` | 混合（导入格式 clash） |
| 5 | Hiddify | `电脑 + 手机` | 混合（导入格式 singbox） |
| 6 | sing-box | `iPhone（需大陆以外 Apple 账号）/ Android` | 手机（不变）+ 桌面实验性说明链接 |
| 7 | Shadowrocket | `iOS` | 手机（不变） |
| 8 | Clash Meta for Android | `仅 Android` | 手机（不变） |
| 9 | 我的 App 不在列表里 | — | 兜底双链接 |

- **三种面板形态**：手机沿用「用 {app} 扫码导入」+ 200 码 + 复制链接 + 重新生成；混合用中性标题「用 {app} 导入」与说明「手机上用 {app} 扫码；另一台电脑上，在 {app} 里粘贴这条链接。」+ 200 码；纯桌面无二维码，标题「在 {app} 里粘贴链接」、说明「在另一台电脑上打开 {app}，到「配置」或「订阅」里粘贴这条链接。」，加载 / 未登录 / 失败时只留状态文案、不显示操作标题。三种形态都以复制链接为唯一主按钮（`.btn--primary`）。
- **sing-box 桌面说明**：仅在 `ok` 且该格式存在时，说明区下方加一行 13px 次要说明「sing-box 官方桌面版还在实验阶段。」+ 链接「查看桌面版」→ `https://github.com/SagerNet/sing-box/releases/latest`（走 `openExternal`，不进平台枚举与下载卡）。
- **兜底行「我的 App 不在列表里」**：标题「在你的 App 里粘贴链接」，说明「节点是同一份，换 App 或设备不会丢。支持 sing-box 的 App 复制第一条链接，Clash / Mihomo 系的 App 复制第二条；读不了就从上面挑一个。」；动作区上下竖排两个按钮——主按钮 `.btn--primary`「复制 sing-box 链接」、ghost「复制 Clash / Mihomo 链接」，各自独立复制反馈（成功 1500ms / 失败 2000ms 后只清自己；切行、重新生成、重载、卸载时一起清零）；旁边只有一个「重新生成」图标与确认浮层，轮换后两条链接一起失效；不给码也不给下载入口。
- **下载卡**（标题行右侧显眼的二级按钮「下载客户端」/ `Download app`，点击展开；点击外部或 Esc 关闭，Esc 关闭时焦点归还触发按钮；不再悬停预览）：电脑平台（Windows / macOS / Linux）**不生成二维码**，是竖排 140px 文字链接列表（行高 32px，窄版 ≥44px）；手机平台保留 120 码 + 平台名链接（iPhone / Android）。只有电脑平台时是纯桌面卡（宽 174px，三行链接、无分组标题）；只有手机平台时保持原样；同时有电脑和手机（Clash Mi、FlClash、Hiddify）时分两组（宽 298px）：上「电脑」链接列表（12px `--ink-3` 标题）、中间 1px `--hair` 分隔线（上下 margin 12px）、下「手机」二维码列（标题同款；Clash Mi / Hiddify 为 iPhone + Android，FlClash 仅 Android）。触发项与卡片间有 8px 间距；卡片打开后保持展开直到点击外部或 Esc，不再随移出触发容器而收起。窄版 ≤519 卡片沿用右对齐、`max-width` 收紧，手机码列可换行。
- **窄版（容器 ≤459）**：左列 9 行限高 240px 内部滚动（约 5 行），选中行 `scrollIntoView({ block: "nearest" })`；面板在下方。
- **i18n**：新增 12 个 key（`mobile.meta.desktop`、`mobile.meta.desktopMobile`、`mobile.pasteWith`、`mobile.desktopHint`、`mobile.importWith`、`mobile.bothHint`、`mobile.singbox.desktopNote`、`mobile.singbox.desktopLink`、`mobile.other.singboxCopy`、`mobile.other.clashCopy`、`mobile.download.computer`、`mobile.download.phone`）；删除 `mobile.meta.both` 与 `mobile.backRoot`（`mobile.backTo` 更早删除）；修改 `mobile.otherNote`、`mobile.noReady.provisioningBody`；zh / en 各 1917 keys。

## 3. 备选与推荐

| 方案 | 做法 | 优点 | 代价 / 风险 |
|---|---|---|---|
| **A（推荐）** | 留在「我的服务器」，页面级解耦：入口提为独立行、无页内返回按钮（页头只留问 AI）、打开时不高亮服务器 | 不动锁定 IA；门禁与服务器列表同源；改动面小；入口更显眼 | 「服务器 destination」与「账户级内容」的语义差仍在，需要靠文案与高亮消除 |
| B | 移到账户弹层，作为账户级动作；用一个跨 destination 的页面层承载 | 语义最纯：导出属于账户 | 入口藏在头像后面，可发现性反而下降；需要跨 destination 页面层与返回栈；改动面大 |
| C | 移到客户端 destination 的节点区（标题行右侧动作） | 与「节点/配置」心智一致 | 违反 `veyl-ui` §1/§3 锁定基线；付费节点专属功能出现在免费/自建节点旁会混淆；与连接主流程抢空间 |

推荐 **A**。B 只有在用户明确要求「导出和服务器彻底无关」时才值得做；C 不建议。

依据：

- `product-designer` 信息架构：动作应放在用户完成该任务时会看的地方。用户要「把节点装到手机」时，起点是「我的服务器」——因为可导出的节点正是买来的服务器节点；换 destination 不会减少认知负担，只会增加一条新路径。
- `ui-ux-pro-max` Navigation / Back Button（High）：离开必须可预期。真机评审后定稿去掉页内返回按钮（导出页没有「父级」），离开走左栏服务器行 / activity 图标 / 空态动作（§2.3）。
- `veyl-ui` §1 两个 destination（移动端导出在「我的服务器」中间区）、§2 连接舞台的主按钮唯一原则、§3 移动端导出属于「我的服务器」。

## 4. 方案 A 版式要点

### 4.1 入口（停靠左栏与抽屉的差异）

- 停靠左栏顺序：滚动区顶部是**新建节点主按钮** → 服务器行 → 试用旁注；滚动区外面、左栏最底部是**导出入口 footer**（贴左右与底边、不随列表滚动）。抽屉保持既有顺序：ghost 新建在顶部（门禁与主按钮同一条，0 台时不渲染），入口行固定在抽屉底部 footer。
- footer：`margin: 0 -16px -16px`、`padding: 8px 0`、上方 1px `--hair-strong` 发丝线、背景 `--rail`（与左栏同底）；抽屉里 `margin: 0 -14px -16px`、`padding: 8px 0`，抽屉整层同铺 `--rail`。
- 新建节点主按钮：`margin: 8px 8px 12px`，上 8 与标题行、下 12 与第一张服务器卡片拉开；左右 8px 与列表内边距（`.rail-servers` 的 `padding: 0 8px`）同一档，按钮左右缘与服务器卡片齐平；高度 40px、占满列表列宽、`--ink` 实心，仅停靠左栏渲染。
- 入口行：40px、整宽、`padding: 0 24px 0 34px`（左 34 与服务器行文字对齐、右 24 贴近卡片右缘；抽屉里 `0 24px`）、背景透明、电话图标 14px 与 13px / 500 文字同为 `--ink`、右侧 chevron（`--ink-3`，`margin-left: auto`）；悬停整行 `--bg-hover`（背景横贯左栏/抽屉全宽）；focus-visible `--focus` 2px 内描边；无白色底、无描边、无圆角。
- 打开导出页时：入口行选中态是 `inset 2px 0 --focus` 左竖条 + 文字 600，不铺白色底；新建节点仍在列表顶部；服务器行全部取消选中。
- 门禁：只对邮箱账户开放；未登录（含设备身份/会话过期）、列表加载中/读取失败时不渲染入口。已登录且列表可读即显示入口——不再要求至少一台节点就绪，0 台、建机中、全部不可用都显示；打开导出页无就绪服务器时按 `none` / `provisioning` / `unavailable` 三态给空态（见 §2.5 与 `requirements.md` §7）。窄窗口抽屉同一条门禁。

### 4.2 页面

- 宽 ≥460：顶栏（只有右上角「不会操作？问 AI」）在卡片外；卡片内 22px 标题、导语、左客户端列表（168–200px）+ 右详情两栏、归属句。版式沿用现状，不改码尺寸与下载入口；九行列表与面板形态见 §2.6。
- 窄 ≤459：列表整宽在上、详情在下（margin-top 20），左列限高 240px 内部滚动，沿用最近一版回退；不回到 chip。
- 加载 / 未登录 / 无就绪服务器 / 正常四种状态：无就绪服务器按 `none` / `provisioning` / `unavailable` 三态给空态与动作（0 台主按钮「新建节点」；建机中 ghost「查看服务器」；其它未就绪 ghost「新建节点」）；门禁不因解耦而改变；纯桌面行在加载 / 未登录 / 失败时只留状态文案、不显示操作标题。
- 焦点：打开时焦点进页面标题（现有行为）；离开后由被点目标接管（§2.3）。

## 5. 改动范围（已实现）

- `src/App.tsx`：`selectedId` 改为条件传值 `mobileExportOpen ? null : myServers.selectedId`（**保留 `myServers.selectedId` 本身**，点服务器行离开后还要落回那台详情）；移除 `<MobileExport>` 的 `onBack` 传入（页头已无返回按钮）；同时删除 `mobileExportTriggerRef` / `mobileExportReturnFocus` 与 `closeMobileExport(returnFocus)` 参数，`openMobileExport` 不再记录触发元素——离开后焦点由被点目标（服务器行 / activity 图标 / 空态动作）接管，登录弹层接管焦点前先收起导出页（§2.3）。
- `src/components/MobileExport.tsx`：删除 `onBack` prop 与返回按钮（实现里从未有过 `backToName`）；导语 key 换新文案；九行列表、手机 / 纯桌面 / 混合三种面板、下载卡电脑链接与分组、兜底双按钮、sing-box 桌面说明（§2.6）；Esc 只处理就地浮层。
- `src/components/MyServersRail.tsx`：停靠左栏把新建节点按钮移到列表区顶部（有服务器时才渲染；0 台时不渲染，唯一主按钮在中间空态）；标题行不放 ＋ 图标；入口做成列表外、左栏底部的整宽行（发丝线分隔、无卡片底/描边/圆角、chevron）；抽屉保持既有顺序（ghost 新建在顶部、门禁与主按钮一致，入口行在底部）；选中态与 `mobileSelected` 的联动保持。
- `src/styles/app.css`：footer 区（贴边负外边距、`--hair-strong` 发丝线、`--rail` 底、8px 0 内边距）与入口行样式（40px、透明底、左 34 / 右 24 内边距、chevron 间距、hover、选中左竖条）；新建按钮外边距 `8px 8px 12px`（左右与列表内边距对齐）；导航层 token `--rail`（浅 `#E9E8E3` / 深 `#1E2126`）铺 activity bar、左栏与抽屉；另含窄版列表限高、下载卡分组与电脑链接样式（`desktop-export.md` §7.6）。
- `src/i18n/zh.ts` / `src/i18n/en.ts`：删除 `mobile.backRoot`（`mobile.backTo` 更早删除）与 `mobile.meta.both`；新增 12 个 key、修改 `mobile.otherNote` / `mobile.noReady.provisioningBody`（清单见 §2.6）；`mobile.intro` 更新；`rail.useOnPhone` 不变。
- 测试：`src/components/MobileExport.test.tsx`（九行与三形态面板、下载卡电脑链接 / 混合分组 / 旧 Host 逐项补齐、兜底双按钮独立反馈与清零、点「下载客户端」展开下载卡、点击外部/Esc 关闭并归还焦点、Esc 只收就地浮层不离开页面、无返回按钮）；`src/components/MobileExport.layout.test.tsx`；`src/components/MyServersRail.test.tsx`（入口顺序、导出页打开时服务器行无选中态）；`src/App.servers.test.tsx`（入口打开中间页与入口行选中、导出页打开时服务器行不高亮、从列表根点 activity 图标离开仍在列表根、点服务器行回详情、切 destination 不残留导出页；Esc 不离开页面的断言在 `MobileExport.test.tsx`）；`src/App.aiOptional.test.tsx`（按入口名打开导出页）。
- 文档：同步 `docs/design/my-servers/requirements.md` §7、`design.md` §7、`flows.md` §10 与 `desktop-export.md`；`veyl-ui` §3「移动端导出是『我的服务器』里的一层」的「页面级、不依赖选中服务器」补句仍待有权限的会话落笔（`.claude` 目录本会话不可写；§8 当前基线没有这句，不引用）。

## 6. 风险与待确认

- 入口 footer 在左栏底部、层级低于实心新建按钮：靠发丝线与整宽 footer 区形成导航区，不使用白色卡片底、描边、`--link` / `--focus` 填充，也不做成实心墨色。若用户仍觉得不显眼，只加 hover 深度或文字权重，不改回主按钮。新建节点置顶占用列表区一行高度，列表行数少时与入口 footer 上下呼应，属用户确认的布局。
- 打开导出页期间不再高亮服务器、页头也没有返回按钮；若用户仍觉得与服务器耦合，说明需要方案 B（换 destination），再评估。
- 验收状态：已做桌面 UI 聚焦复审与部分真机客户端导入验收；宽 / 窄两档版式、深色主题与读屏走查仍待补。
