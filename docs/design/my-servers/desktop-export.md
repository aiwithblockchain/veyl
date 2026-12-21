# 桌面版导出 UI/UX 设计（第一批）

> 状态：第一批已实现（2026-12-18；真机评审后的交互定稿与布局确认见 §7.6，文档与代码同步状态见 §7.5）。
> 日期：2026-12-18
> 依据：`ui-ux-pro-max`（可访问性、触控与反馈、响应式、渐进披露）、`veyl-ui`（本项目界面硬规则）、
> 现有设计：`docs/design/my-servers/mobile-export-entry.md`、`requirements.md` §7、`design.md` §7、`flows.md` §10；
> 现状代码：`src/components/MobileExport.tsx`、`src/styles/app.css`、`src/i18n/zh.ts` / `en.ts`、
> `src-tauri/src/control_plane/mobile.rs`、`docs/contracts/commands.md` §7.21–§7.23。
> 外部链接与 Release 资产于 2026-12-18 用 GitHub API / curl 核对；待核实项按 §10 分成「实现前必须闭环」与「发布前复核」。

## 1. 背景与范围

页面「在其它设备上使用」现在只面向手机和 veyl-cli：行列表是 sing-box、Shadowrocket、Clash Meta for Android、Hiddify 与兜底行，右侧面板默认以二维码为主。用户要把节点装到另一台电脑时，能选的只有 veyl-cli（`Windows / macOS`），而这台电脑的 Clash 系客户端（Clash Mi、Clash Verge Rev、FlClash）或 Hiddify 桌面端都没有入口；兜底行也只给一条 sing-box 链接，桌面 Clash 用户（例如用 Stash 或其它 Clash 内核 App）复制过去会导入失败。

**第一批范围（用户已确认）**

- 新增 3 行桌面客户端：**Clash Mi**、**Clash Verge Rev**、**FlClash**（导入链接用 `clash`）。
- 现有 **Hiddify** 行补齐桌面平台（继续用 `singbox`），原有 iPhone / Android 入口不动。
- **sing-box** 官方桌面端仍在实验阶段，只做说明 / 次要入口，不成为桌面主行，不进 `mobile_clients_qr` 的平台表。
- **veyl-cli**（推荐默认）、**Shadowrocket**、**Clash Meta for Android** 维持现状。
- 兜底行「我的 App 不在列表里」补第二条 Clash / Mihomo 链接。

**不在第一批（第二批或暂不支持）**

见 §9。`mobile-export-entry.md` 与 `requirements.md` / `design.md` / `flows.md` 等设计通过后再同步。

## 2. 信息架构与行列表

### 2.1 结论：单列扁平列表，不分组

9 行放在同一个 `role="tablist"` 里，不加「电脑」「手机」分组标题。理由：

- 多平台 App（Clash Mi、FlClash、Hiddify 同时覆盖电脑和手机）无法不重复地归进两个分组；拆成「Clash Mi（电脑）」「Clash Mi（手机）」两行会让列表膨胀到 12 行以上，也违背「一个 App 一行」。
- 左列只有 168–200px 宽，分组标题占掉约 48px 高度却只提供很少信息；每行 12px meta 已经能标清支持平台。
- 保持单一 tablist 的漫游焦点（roving tabindex）模型，无障碍最简单。

行顺序：**veyl-cli 仍是第一行且默认选中**；新桌面行紧跟在 veyl-cli 后面，Hiddify 因补齐桌面端上移到桌面行之后、手机行之前；原手机行的相对顺序不变；兜底行固定在最后。

| # | 行 id | 显示名 | meta 文案（zh） | meta 文案（en） | 导入格式（内部，不展示） | 面板形态 |
|---|---|---|---|---|---|---|
| 1 | `veyl-cli` | `veyl-cli` + 推荐徽标 | `Windows / macOS`（不变） | `Windows / macOS` | `singbox` | 纯链接 + 导出配置文件（不变） |
| 2 | `clashmi` | `Clash Mi` | `电脑 + 手机` | `Desktop + mobile` | `clash` | 混合（二维码 + 复制链接） |
| 3 | `clashverge` | `Clash Verge Rev` | `Windows / macOS / Linux` | `Windows / macOS / Linux` | `clash` | 纯桌面（只复制链接） |
| 4 | `flclash` | `FlClash` | `电脑 + 手机` | `Desktop + mobile` | `clash` | 混合（二维码 + 复制链接） |
| 5 | `hiddify` | `Hiddify` | `电脑 + 手机`（原 `iPhone / Android`） | `Desktop + mobile`（原 `iPhone / Android`） | `singbox` | 混合（二维码 + 复制链接） |
| 6 | `singbox` | `sing-box` | `iPhone（需大陆以外 Apple 账号）/ Android`（不变） | 同现有 en 文案 | `singbox` | 手机（不变）+ 桌面实验性次要链接 |
| 7 | `shadowrocket` | `Shadowrocket` | `iOS`（不变） | `iOS` | `shadowrocket` | 手机（不变） |
| 8 | `cmfa` | `Clash Meta for Android` | `仅 Android`（不变） | `Android only` | `clash` | 手机（不变） |
| 9 | `other` | `我的 App 不在列表里` | —（无 meta） | — | `singbox` + `clash` 两条 | 兜底（双链接，见 §5） |

### 2.2 行标题与平台标示

- **行标题只放 App 官方名**（`Clash Mi`、`Clash Verge Rev`、`FlClash`、`Hiddify`），不加「（电脑版）」之类后缀：App 名本身就要短、可扫读，平台差异放到 meta 和右侧下载入口。
- **meta 负责「支持哪些平台」但不铺满五个系统名**：
  - 纯桌面（Clash Verge Rev）：写 `Windows / macOS / Linux`，约 125px，在最窄 168px 列也完整可见。
  - 电脑 + 手机（Clash Mi、FlClash、Hiddify）：写 `电脑 + 手机` / `Desktop + mobile`。五个系统名全写（`Windows / macOS / Linux / iPhone / Android`）在 12px 下约 240px，必然被省略号截断；用「电脑 + 手机」既与页面导语「手机或另一台电脑」用词一致，也不啰嗦。完整平台列表在右侧下载卡里逐项列出（见 §4）。
  - 手机行沿用现有 meta（sing-box 的长提示保留，因为它包含账号地区这个关键约束）。
- 不在行里显示系统版本门槛（如 Windows 10+、macOS 12+）；版本要求由下载页和 Release 说明承载，避免行内信息过载。
- 行高、48px 最小高度、悬停/选中态、推荐徽标样式都不变；列表仍是左列一个描边框。

### 2.3 列表高度与滚动

- 9 行 × 48px ≈ 432px（加边框约 434px）。宽版（容器 ≥460）左列与右栏仍是 `minmax(168px, 200px) minmax(0, 1fr)`、`column-gap: 28px`、`align-items: center`：左列略高于多数右侧面板，居中仍然成立。窗口很矮时整页自然纵向滚动，不给左列做独立滚动条（避免嵌套滚动和焦点滚出视野）。
- 窄版（容器 ≤459）左列整宽在上、面板在下；9 行直接铺开会把面板推到首屏之外，所以给左列加 `max-height: 240px`（约 5 行）与 `overflow-y: auto`，选中行切换时 `scrollIntoView({ block: "nearest" })` 保证选中行留在可视区。列表仍保留边框与整行样式，不退回横向 chip。

## 3. 右侧面板：桌面与混合形态

### 3.1 结论：复用 `importStep`，增加「纯桌面」选项，混合 App 用中性标题

桌面 App 的导入动作是**复制订阅链接 → 在另一台电脑的 App 里粘贴**。二维码对「坐在电脑前装另一台电脑」没有帮助；但 Clash Mi / FlClash / Hiddify 同时也是手机 App，不能删掉二维码。因此面板分三种形态，全部复用现有 `importStep`，不新写一个步骤组件：

| 形态 | 适用行 | QR | 标题 | 说明 | 主 / 次动作 |
|---|---|---|---|---|---|
| **M 手机**（不变） | sing-box、Shadowrocket、CMFA | 200px | `用 {app} 扫码导入` | 现有 | 复制链接（主）+ 重新生成图标 |
| **D 纯桌面**（新增选项） | Clash Verge Rev | 无 | `在 {app} 里粘贴链接` | `在另一台电脑上打开 {app}，到「配置」或「订阅」里粘贴这条链接。` | 复制链接（主）+ 重新生成图标 |
| **B 混合**（新增选项） | Clash Mi、FlClash、Hiddify | 200px | `用 {app} 导入` | `手机上用 {app} 扫码；另一台电脑上，在 {app} 里粘贴这条链接。` | 复制链接（主）+ 重新生成图标 |

实现上是在 `importStep` 现有的 `withQr: false` 与自定义 `title` / `note` 基础上补两种调用方式：

- **D**：`importStep(app, { withQr: false, title: <h3 className="mobile-export__step-title">在 {app} 里粘贴链接</h3>, note: 桌面说明 })`。现有 `withQr: false` 的链接型排版（无码位、整行铺开）已经满足，不需要新布局。自定义标题必须复用 `.mobile-export__step-title` 类（与 `stepTitle()` 现有标记一致）。
- **B**：沿用现有二维码在左、说明与动作在右的排版，只换标题与说明（同样使用 `<h3 className="mobile-export__step-title">用 {app} 导入</h3>`）。不新增平台切换开关：一个开关会多一次点击、还得决定默认值；同一面板里「扫码 / 粘贴链接」两条路都在，桌面用户被说明引导到主按钮，手机用户可以继续扫码。
- **M** 与 veyl-cli 完全不变；veyl-cli 仍是唯一额外带「导出配置文件」的行（后端只支持导出 sing-box JSON；Clash 系文件导出不在本批）。

B 形态的无线框示意（宽版）：

```
┌──────────┐  用 Clash Mi 导入
│  200 QR  │  手机上用 Clash Mi 扫码；另一台电脑上，在 Clash Mi 里粘贴这条链接。
│          │  [ 复制链接 ]  ↻
└──────────┘  链接相当于密码，别转发。
```

D 形态：

```
在 Clash Verge Rev 里粘贴链接
在另一台电脑上打开 Clash Verge Rev，到「配置」或「订阅」里粘贴这条链接。
[ 复制链接 ]  ↻
链接相当于密码，别转发。
```

### 3.2 主次动作与文案层级

- **复制链接是唯一主按钮**（`.btn--primary`），复制后按钮内变成「已复制」再复原——沿用现有实现与 `role="status"`。桌面用户最快的路径就是复制后在另一台电脑粘贴。
- **重新生成**仍是旁边 16px 图标按钮（`.btn--link` + `aria-label="重新生成"`），确认浮层、安全说明「链接相当于密码，别转发。」全部沿用；重新生成会让所有行、所有平台的旧链接一起失效，确认文案不改。
- 不提供桌面二维码大图；下载卡里的手机安装码是另一件事（见 §4）。
- 内部格式（`clash` / `singbox`）**不出现在界面文案里**：
  - Clash Mi / Clash Verge Rev / FlClash 的复制按钮复制 `formats.clash.url`。
  - Hiddify（电脑与手机）复制 `formats.singbox.url`；二维码仍是现有 `singbox` 导入码。
  - 用户只看到 App 名与统一动作，不需要知道内核格式。
- 加载 / 未登录 / 失败状态下 D 形态没有二维码骨架，只显示现有的居中状态文案（`正在读取节点…` / `先登录。` + 登录按钮 / `暂时生成不了。` + 重试），与 veyl-cli 的链接型面板一致。

### 3.3 sing-box 桌面实验性入口（说明性，次要）

sing-box 行保持手机面板不变，只在说明区下方、安全说明之前加一行 13px 次要说明 + 文字链接：

- 文案：`sing-box 官方桌面版还在实验阶段。` + 链接 `查看桌面版`（en：`The official sing-box desktop app is still experimental.` + `See desktop builds`）。
- 链接固定到 `https://github.com/SagerNet/sing-box/releases/latest`，仍走 `openExternal`，不进平台枚举、不进 `mobile_clients_qr` 的返回、也不出现在下载卡平台列表里。它不参与复制链接、不改变现有二维码和 `mobile.scanWith` 标题。
- **只在 `phase.kind === "ok"`（且该行 `singbox` format 存在）时渲染**：`importStep` 只会在 ok 分支显示 `note` / `afterActions` 一类内容，loading / `login_required` / `error` / `no_ready_server`（以及 ok 但缺少该 format 条目）时都不出现这条说明和链接；空态仍只显示三段式空态块。

## 4. 下载入口

### 4.1 入口与卡片形态

- 触发入口不变：标题行右侧的文字按钮 `还没有 App？先下载`，悬停预览、点击固定，Esc 关闭，点击外部关闭；行为与现有 `downloadEntry` 一致。
- 卡片仍是一个浮层（`.mobile-export__download-card`），但**按平台类型分两种呈现**：
  - **电脑平台**（`windows` / `macos` / `linux`）：**不生成、不显示二维码**，改为竖排文字链接列表。每行一个平台名链接：`Windows`、`macOS`、`Linux`（13px `--link` 文字；宽版行高/可点区域 32px，窄版 ≥44px；悬停/聚焦有下划线或 2px `--focus` 描边）。桌面软件在电脑上直接点链接去官方下载，扫码没有意义，也不该放一张不可用/多余的 120 码。
  - **手机平台**（`ios` / `android`）：保持现有 120px 二维码 + 平台名链接的列布局（`iPhone`、`Android`），用于扫码去装手机版。
- **多平台卡片组合**：
  - 只有电脑平台（Clash Verge Rev）：卡片只显示 `Windows / macOS / Linux` 三行链接，不出现分组标题。
  - 只有手机平台（Shadowrocket、CMFA、sing-box 等）：完全不变，仍是 120 码列，不出现分组标题。
  - 同时有电脑和手机（Clash Mi、FlClash、Hiddify）：卡片上半部是「电脑」链接列表，下面一条 `--hair` 1px 分隔线，下面是「手机」二维码列；两组各有一个 12px `--ink-3` 小标题 `电脑` / `手机`（en：`Computer` / `Phone`）。Clash Mi 与 Hiddify 显示 `iPhone` + `Android` 两列；FlClash 只显示 `Android` 一列（没有 iOS 版）。
- 视觉：卡片仍是 `--card` 底、`--hair-strong` 边框、`--r-md`、`--shadow-float`；电脑链接列表宽度约 140px；混合卡宽度约 **296px**（两列 120 码 = 240 + 列间距 24 + 左右内边距 32，带 1px 边框约 298px）；给卡片加 `max-width: min(300px, calc(100vw - 48px))` 防溢出。
- **外部链接策略**：全部沿用现有 `externalLink`（`MobileExport.tsx:471-485`：`<a href={url} onClick={...}>` 里 `event.preventDefault()` 后调 `bridge.openExternal(url)`）；现有实现**没有** `rel` 属性，实现本批时补上 `rel="noreferrer"`，并保持不带 `target`、绝不 `window.open`，任何下载链接只在系统默认浏览器打开，WebView 绝不导航离开 App。链接只来自 Host 固定表和 `FALLBACK_PLATFORMS`，不接受任何用户输入或接口动态 URL；文案与链接之间没有隐藏跳转。
- **兜底渲染与按平台合并**：`FALLBACK_PLATFORMS` 与 Host 表保持同一份镜像，但 `downloadEntry` 不能继续整组 `clientQr[app.id]?.platforms ?? FALLBACK_PLATFORMS[app.id]`：旧 Host 对 `hiddify` 只回 `ios` / `android` 时，整组替换会让新前端的 Hiddify 下载卡缺少 Windows / macOS / Linux 链接。改为**按 platform 逐项合并**（以每条 client 的固定平台顺序为骨架：Host 返回的同一 platform 覆盖 URL/码，Host 没返回的 platform 用 `FALLBACK_PLATFORMS` 补齐）；桌面平台本来就没有码，不会出现「先出码后消失」；手机平台的码在 `mobile_clients_qr` 返回后补上。若采用「新前端只服务同版本 Host」的约束也必须在实现说明里写死，但推荐逐项合并，兼容热更新与旧 Host。新增行要在切到该行时懒加载 `loadClientQr(id)`。
- 窄版（≤519 / ≤459）：标题行换行时下载触发按钮可能落到第二行左侧，卡片 `right: 0` 会向左溢出。≤519 时卡片改为 `left: 0; right: auto; max-width: calc(100vw - 48px)`；手机二维码列允许换行（`flex-wrap: wrap`），保证 320–459 宽也不出横向滚动。（落地修改：沿用触发容器右对齐，只收紧 `max-width`，不改为 `left: 0`，见 §7.6。）

### 4.2 每行各平台的最终展示文案与链接来源

平台标签固定为 `Windows`、`macOS`、`Linux`、`iPhone`、`Android`（`PLATFORM_LABELS` 扩为 5 项；`iPhone` 沿用现有 ios 标签，`Android` 不变）。链接卡片里点击平台名打开对应链接；下载源优先官方 GitHub Releases（`/releases/latest` 或 `/releases/latest/download/<稳定文件名>`），iOS 用 App Store。**不凭记忆写 URL**，下表逐项注明核对结果。

| 行（client id） | 平台 | 卡片文案 | 链接 | 来源 / 核对（2026-12-18） |
|---|---|---|---|---|
| `clashmi` | windows | Windows | `https://github.com/KaringX/clashmi/releases/latest` | 官方 GitHub Releases latest（latest 当前 v1.0.34.2003，含 `clashmi_*_windows_x64.exe/.zip`）；curl 200 |
| `clashmi` | macos | macOS | `https://github.com/KaringX/clashmi/releases/latest` | 同上（含 `clashmi_*_macos_universal.dmg/.pkg`）；官网 `https://clashmi.app/download` 也已核实 200，但为缩短主机白名单不用官网 |
| `clashmi` | linux | Linux | `https://github.com/KaringX/clashmi/releases/latest` | 同上（含 AppImage / deb / rpm） |
| `clashmi` | ios | iPhone | `https://apps.apple.com/us/app/clash-mi/id6744321968` | App Store，iTunes lookup 确认名称为 Clash Mi；curl 200；上架地区限制需实现前核实 |
| `clashmi` | android | Android | `https://github.com/KaringX/clashmi/releases/latest` | 官方 GitHub Releases latest（APK 文件名带版本号，不能直链固定文件） |
| `clashverge` | windows / macos / linux | Windows / macOS / Linux | `https://github.com/clash-verge-rev/clash-verge-rev/releases/latest` | 官方 README 指向 GitHub Releases；latest 当前 v2.6.0，含 Windows setup.exe、macOS dmg、Linux deb/rpm；官网 `https://www.clashverge.dev/` 为文档站，不作下载入口 |
| `flclash` | windows / macos / linux | Windows / macOS / Linux | `https://github.com/concord-net/FlClash/releases/latest` | 官方仓库（旧路径 `chen08209/FlClash` 已重定向到 `concord-net/FlClash`，白名单只写规范仓库）；latest 当前 v0.9.6，含 Windows installer/portable zip、macOS dmg、Linux AppImage/deb/rpm；官网 `https://concord-net.github.io/FlClash/` 已核实 200，但不用作下载入口 |
| `flclash` | android | Android | `https://github.com/concord-net/FlClash/releases/latest` | 同上（含 `android-arm64/armv7/amd64.apk`） |
| `hiddify` | windows | Windows | `https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Windows-Setup-x64.exe` | 官方 Release 稳定文件名（现有 Hiddify 行已用同仓库 `latest/download` 的 APK）；2026-12-18 实测 200；大版本发布前复查资产名 |
| `hiddify` | macos | macOS | `https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-MacOS.dmg` | 同上；2026-12-18 实测 200；大版本发布前复查资产名 |
| `hiddify` | linux | Linux | `https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Linux-x64.AppImage` | 同上；2026-12-18 实测 200；大版本发布前复查资产名 |
| `hiddify` | ios | iPhone | `https://apps.apple.com/us/app/hiddify-proxy-vpn/id6596777532`（不变） | 现有表 |
| `hiddify` | android | Android | `https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Android-universal.apk`（不变） | 现有表 |
| `singbox` | ios / android | iPhone / Android | 现有表不变 | 现有表；桌面实验性链接见 §3.3 |
| `shadowrocket` | ios | iPhone | 现有表不变 | 现有表 |
| `cmfa` | android | Android | 现有表不变 | 现有表 |
| `veyl-cli` | — | 还没有 veyl-cli？去官网下载 | `${siteOrigin}/${en ? "en/" : ""}#download` | 现有逻辑（Host 返回的 https `site_url`） |

说明：

- Clash Mi、Clash Verge Rev、FlClash 的 Windows / macOS / Linux 都指向同一个 `releases/latest` 页面。卡片里**仍按平台各列一行链接**（保证用户看到支持哪些平台、点哪个系统都到官方页），不做「三行合成一行」的视觉分组——行数少、认知成本低，且未来某个平台换成独立链接时无需改卡片结构。
- `hiddify.com` 从外部访问 TLS 不稳定（见契约 §7.23 备注），不作为任何入口；`dot.clashmi.app/client.html?tag=…` 这类带查询参数的第三方分发跳转同样不进白名单。
- Hiddify 桌面三个稳定资产名已于 2026-12-18 实测 200；若上游后续改了稳定文件名，链接会 404，所以在每个大版本发布前按上表 HEAD 复查一遍，必要时改为 `releases/latest` 页面（卡片不依赖具体文件名，只需改 Host 表）。

## 5. 兜底行「我的 App 不在列表里」

**结论：保留单行，但给两条链接。** 现状只有 sing-box 一条链接，桌面 Clash 用户（例如 Stash、其它 Mihomo 内核 App，以及第二批之前的 Karing / Clash Nyanpasu）拿到的格式不对；直接在页内给两条并写清分别适用什么，比让用户猜或去问 AI 更省事。

- 标题：沿用 `在你的 App 里粘贴链接`。
- 说明改为：`节点是同一份，换 App 或设备不会丢。支持 sing-box 的 App 复制第一条链接，Clash / Mihomo 系的 App 复制第二条；读不了就从上面挑一个。`
- 动作区：
  - 主按钮 `.btn--primary`：`复制 sing-box 链接`（复制 `formats.singbox.url`；复制成功后按钮内变「已复制」，失败显示现有失败文案）；
  - 下方次按钮 `.btn--ghost`：`复制 Clash / Mihomo 链接`（复制 `formats.clash.url`；同样独立的复制反馈）；
  - 旁边的「重新生成」图标与确认浮层只保留一个，旋转后两条链接一起失效（同一账户令牌），提示文案不变；
  - 安全说明「链接相当于密码，别转发。」保留。
- 两条链接来自同一次 `mobile_export_get` 的 `formats`，**不需要新增契约字段或命令**。
- 布局：链接型面板（无二维码）内动作区上下两行，主按钮在上；窄版按钮自然全宽/换行，不并排挤压。若两按钮并排宽度不足，不要缩字号或截断按钮文案。
- **状态模型与实现说明**：现有 `importStep` 只有单个 `copyState` + `copyTimerRef` + 一个主复制按钮（空闲文案恒为 `topup.copyLink`），无法直接给出两个独立反馈按钮。实现时二选一并在代码里统一：
  1. 扩展 `importStep` 支持 `copyTargets`（例如 `Array<{ key: "singbox" | "clash"; format: Format; idleLabelKey: "mobile.other.singboxCopy" | "mobile.other.clashCopy"; variant: "primary" | "ghost" }>`），保留单一标题、重新生成按钮与安全说明；
  2. 或为 `other` 行单独渲染链接型面板（复用同一套 `.mobile-export__step-title` / `.mobile-export__actions` / `.mobile-export__confirm` 样式）。
- **复制反馈状态**：按目标格式分 key 保存（如 `Record<"singbox" | "clash", CopyState>` + `Record<"singbox" | "clash", number | null>` 定时器），每个按钮独立调用 `copy(url, key)`：成功态 1500ms、失败态 2000ms 后只清自己那一项；复制一个按钮不会清掉另一个按钮的「已复制/复制失败」。切行（`selectRow`）、点重新生成（`startRotate` 打开确认前）、`mobile_export_get` 重新加载（进入 loading / 旋转成功返回新数据）三种时机都要清空所有 key 的状态并 `clearTimeout`，组件卸载时也清理定时器。两个按钮各自把文案包在 `<span role="status">` 里，沿用现有读屏播报方式；空闲时分别显示「复制 sing-box 链接」「复制 Clash / Mihomo 链接」，成功都显示「已复制」、失败都显示现有失败文案。重新生成仍是单一按钮、单一确认浮层，旋转后同一令牌下两条链接一起失效。

## 6. 状态、边界与可访问性

### 6.1 页面状态

| 状态 | 新增行 / 混合行的表现 |
|---|---|
| loading（`mobile_export_get` 进行中） | 手机形态与混合形态仍显示 200 二维码骨架 + `正在读取节点…`；纯桌面行（Clash Verge Rev）无骨架，只显示 `正在读取节点…`（与 veyl-cli 相同）。列表可正常切换。 |
| `login_required` | 所有行共用现有 `先登录。` + 登录说明 + 登录按钮；不显示二维码/复制按钮；下载入口仍可用。 |
| `error` / 生成失败 | 所有行共用 `暂时生成不了。` + `重试`；下载入口仍可用。 |
| `no_ready_server` | 沿用已有独立三段式空态（`none` / `provisioning` / `unavailable`），与选中哪一行无关；不显示该行的 app 专属标题、二维码、骨架、复制或重新生成。新增桌面行不改变三种动作（新建节点 / 查看服务器）。`provisioningBody` 改为同时提到链接与二维码，避免纯桌面行说「这里会生成二维码」不准确。 |
| `mobile_clients_qr` 失败 / 未返回 | 下载卡按 platform 逐项合并 `FALLBACK_PLATFORMS` 渲染（缺失平台补兜底链接，无 QR）；桌面平台不依赖该接口出码；旧 Host 只回手机平台时桌面链接仍从兜底补齐。 |

- 切行时保留现有状态机：复制状态、重新生成确认、下载卡开合、焦点回退逻辑不因行数增加改变；兜底行两个复制按钮的各自反馈按 §5 在切行/旋转/重载时统一清零。重新生成会让所有行的旧链接一起失效，`clientQr` 的下载链接不含令牌，不需要清缓存。

### 6.2 窄窗口与长列表

- 宽版（容器 ≥460）：两栏，左列 9 行不独立滚动，整页滚动；右栏面板与下载卡按 §4 处理。
- 窄版（容器 ≤459）：列表整宽在上，`max-height: 240px` 内部滚动，约 5 行可见，选中行滚入视野；面板在下方 `margin-top: 20px`；避免 9 行把面板推到首屏外，也不引入横向滚动。
- 下载卡在窄版：≤519 时左对齐触发按钮并限制 `max-width`，二维码列可换行；卡内链接/码不被裁切。（落地修改：沿用右对齐 + `max-width`，见 §7.6。）
- 触控：行高仍 ≥48px；下载触发按钮与卡内链接在窄版保持 ≥44px 的可点区域（宽版 32px 行高，窄版 ≥44px）；主按钮在 `≤459` 沿用现有 36px 按钮高度但整行可点（现有约定），若评审要求触控统一可升到 44px，作为样式评审项记录。

### 6.3 无障碍（tablist / 键盘 / 读屏）

- 左列仍是一个 `role="tablist"`（垂直、`aria-label="客户端列表"`）；每行 `role="tab"`、`aria-selected`、`id` 与 `aria-controls` 指向右侧面板；面板 `role="tabpanel"`、`aria-labelledby` 指回当前行。**不覆盖 `aria-label`**：tab 的可访问名由行内可见文本串联而成，包含 App 名、推荐徽标与 meta，例如 `veyl-cli 推荐 Windows / macOS`、`Clash Verge Rev Windows / macOS / Linux`、`Clash Mi 电脑 + 手机`；现有测试用 `^name` 前缀匹配 tab 名也依赖这一点。推荐徽标因此也会被读屏读到，不需要额外的 `aria-describedby`。
- 漫游 tabindex：只有当前选中行 `tabIndex=0`，其余 `-1`；`ArrowUp` / `ArrowDown` 在 9 行间移动并切换选中（自动激活，沿用现有实现），**两端循环**（在第一行按 ↑ 到最后一行、最后一行按 ↓ 回第一行，与现有 `onListKeyDown` 的取模逻辑及 `MobileExport.test.tsx:290-306` 测试一致）；`Home` / `End` 跳到首尾。**Tab 顺序与现状测试一致**：顶栏「问 AI」（导出页无返回按钮，见 §7.6）→ tablist（单一停靠点）→ 标题行里的下载触发按钮 → 面板主按钮（复制链接）→ 重新生成图标 → 其余动作/次按钮（如兜底行的第二个复制按钮、veyl-cli 的导出按钮、打开后的下载卡链接 / 确认浮层按钮按 DOM 顺序）。不要把「复制链接」写在下载触发按钮之前，也不要改列表中已测试的键行为；新增兜底双按钮按 DOM 顺序为「复制 sing-box 链接」→「复制 Clash / Mihomo 链接」→「重新生成」。
- 新增/变更的交互：
  - 下载触发按钮已有 `aria-expanded` / `aria-controls`；卡片打开后里面的外部链接可键盘到达。Esc 只处理就地浮层：先「重新生成确认」（取消），再「下载卡」（关闭并把焦点还给触发按钮）；无浮层时不操作、不离开页面（§7.6）。
  - 外部链接的公开下载 URL 不是机密，可出现在 `href`；导入链接（含令牌）仍绝不进 `href`、可见文本、`alt`、`title`、事件日志或 AI 上下文。
  - 下载卡里的手机二维码 `alt="" aria-hidden="true"`（装饰），链接文字 `iPhone` / `Android` 承担可访问名；电脑链接文字即 `Windows` / `macOS` / `Linux`，不靠图标或颜色区分。
  - 混合面板的 200 二维码 `alt="导入二维码"`（沿用 `mobile.qrAlt`）；纯桌面面板没有二维码图片，因此不存在空 alt 或读屏停顿。
  - 焦点可见：所有新增链接、按钮使用现有 2px `--focus` `:focus-visible` 样式；外链不用仅 hover 可达（点击/键盘均可打开）。
  - 间距/对比度沿用 `--ink` / `--ink-2` / `--ink-3` / `--link` token，不新增颜色；12px 辅助文字对比度与现有页面一致。
- 无新增动效；沿用现有 120ms/160ms 过渡与 `prefers-reduced-motion` 关闭。

### 6.4 i18n 键位清单（zh / en）

新增：

| key | zh | en |
|---|---|---|
| `mobile.meta.desktop` | `Windows / macOS / Linux` | `Windows / macOS / Linux` |
| `mobile.meta.desktopMobile` | `电脑 + 手机` | `Desktop + mobile` |
| `mobile.pasteWith` | `在 {app} 里粘贴链接` | `Paste the link into {app}` |
| `mobile.desktopHint` | `在另一台电脑上打开 {app}，到「配置」或「订阅」里粘贴这条链接。` | `On another computer, open {app} and paste this link under Profiles or Subscriptions.` |
| `mobile.importWith` | `用 {app} 导入` | `Import with {app}` |
| `mobile.bothHint` | `手机上用 {app} 扫码；另一台电脑上，在 {app} 里粘贴这条链接。` | `Scan with {app} on your phone, or paste this link into {app} on another computer.` |
| `mobile.download.computer` | `电脑` | `Computer` |
| `mobile.download.phone` | `手机` | `Phone` |
| `mobile.singbox.desktopNote` | `sing-box 官方桌面版还在实验阶段。` | `The official sing-box desktop app is still experimental.` |
| `mobile.singbox.desktopLink` | `查看桌面版` | `See desktop builds` |
| `mobile.other.singboxCopy` | `复制 sing-box 链接` | `Copy sing-box link` |
| `mobile.other.clashCopy` | `复制 Clash / Mihomo 链接` | `Copy Clash / Mihomo link` |

修改：

| key | zh | en |
|---|---|---|
| `mobile.meta.both` | 删除（被 `mobile.meta.desktopMobile` 取代；Hiddify 不再使用「iPhone / Android」） | 同左 |
| `mobile.otherNote` | `节点是同一份，换 App 或设备不会丢。支持 sing-box 的 App 复制第一条链接，Clash / Mihomo 系的 App 复制第二条；读不了就从上面挑一个。` | `It's the same node set, so switching apps or devices loses nothing. Use the first link for sing-box apps and the second for Clash / Mihomo apps. If neither works, pick an app above.` |
| `mobile.noReady.provisioningBody` | `建好后这里会给出链接和二维码。可以先去服务器列表看进度。` | `Once it's ready, you'll get a link and QR code here. You can check progress in the server list in the meantime.` |

沿用不改：`mobile.intro`（已写「手机或另一台电脑」）、`mobile.scanWith`、`mobile.downloadFirst`、`mobile.linkIsSecret`、`mobile.noReady.noneBody` / `unavailableBody` / 标题与按钮、`topup.copyLink`、`chat.copy.copied`、`chat.copy.failed`、现有 `mobile.meta.singbox` / `ios` / `androidOnly` / `veylcli.meta`。

## 7. 契约交接

### 7.1 client id 与平台枚举

- 在现有 `mobile_clients_qr`（§7.23）的 client 枚举中新增：
  - `clashmi`（Clash Mi）
  - `clashverge`（Clash Verge Rev）
  - `flclash`（FlClash）
  - 现有 `singbox` / `hiddify` / `cmfa` / `shadowrocket` 保留；错误提示的 client 列表同步补全，未知 client 仍是 `INVALID_ARGUMENT / reason: "unknown_client"`。
- 平台枚举 `MobilePlatform`（Rust `serde(rename_all = "lowercase")`）扩为：
  - `ios` / `android` / `windows` / `macos` / `linux`（Rust 变体建议 `Ios` / `Android` / `Windows` / `MacOs` / `Linux`，序列化为小写）。
- 各 client 的固定平台顺序（Host 表与前端 `FALLBACK_PLATFORMS` 一致）：
  - `clashmi`：`windows`, `macos`, `linux`, `ios`, `android`
  - `clashverge`：`windows`, `macos`, `linux`
  - `flclash`：`windows`, `macos`, `linux`, `android`
  - `hiddify`：`windows`, `macos`, `linux`, `ios`, `android`
  - `singbox` / `shadowrocket`：`ios`, `android` / `ios`（不变）；`cmfa`：`android`（不变）
- 不新增 `desktop` 这种聚合平台，也不为 sing-box 桌面实验版加平台项（它只是 UI 固定次要链接，见 §3.3）。

### 7.2 `mobile_clients_qr` 返回结构

**需要小幅扩展，不新建命令：**

```jsonc
{
  "platforms": [
    { "platform": "windows", "url": "https://github.com/...", "qr_data_url": null },
    { "platform": "ios", "url": "https://apps.apple.com/...", "qr_data_url": "data:image/svg+xml;base64,…" }
  ]
}
```

- `platforms` 数组形状、顺序、命令名不变；`qr_data_url` 由 `String` 改为可空（Rust `Option<String>`，JSON 为 `string | null`）。桌面平台**不生成二维码**（PNG/SVG 都不生成），`qr_data_url` 恒为 `null`；手机平台维持返回 `data:image/svg+xml;base64,…`（现有二维码就是 SVG，不是 PNG）。
- 这样同一个混合 App（Clash Mi / FlClash / Hiddify）一次返回就能同时驱动下载卡的「电脑链接 + 手机二维码」两组，避免第二个接口；前端 `downloadEntry` 按 platform 逐项与 `FALLBACK_PLATFORMS` 合并（见 §4.1），旧 Host 缺桌面平台时由兜底补齐。
- 命令仍不要求登录、不访问网络、不触碰令牌；只返回固定官网下载链接与公开二维码。更新 `docs/contracts/commands.md` §7.23：删掉「Clash Verge 是桌面 GUI，不在此枚举内」的备注，改成新的 client 与平台表；同步 `src-tauri/src/control_plane/mobile.rs` 的 `CLIENT_PLATFORM_URLS` / `MobilePlatform` / `MobileClientQr`，以及前端 `src/agent/bridge.ts` 类型与 `MobileExport.tsx` 的 `FALLBACK_PLATFORMS`、`PLATFORM_LABELS`（5 项）。详细同步清单见 §7.4 / §7.5。

### 7.3 外链白名单：现有前缀表追加 4 条，不是 host 白名单

`openExternal` 的 Host 校验在 `src-tauri/src/agent/commands.rs` 的 `OPEN_EXTERNAL_PREFIXES`，是一份**路径前缀**白名单，配合 `external_url_allowed` / `prefix_matches`：先按 `url::Url` 归一化，再做「前缀 + 路径段边界」匹配（`…/shadowrocket` 不会命中 `…/shadowrocket-other`；带 `..`、`%2e`、userinfo 的输入拒绝）。注释与契约 §7.6 都明确**不是 host 级、不放开整站**——不得退化成 host/suffix 判断，也不要把匹配改成「精确匹配」。

当前代码有 **10 条**前缀（契约 §7.6 正文仍写「当前 6 条」，是落后于代码的旧描述，随本次一并修正）：

- `https://platform.deepseek.com/`
- `https://apps.apple.com/app/sing-box-mt`
- `https://apps.apple.com/us/app/shadowrocket`
- `https://apps.apple.com/us/app/hiddify-proxy-vpn`
- `https://sing-box.sagernet.org/`
- `https://github.com/SagerNet/sing-box`
- `https://github.com/hiddify/hiddify-app`
- `https://github.com/MetaCubeX/ClashMetaForAndroid/`
- `PROD_SITE_URL`、`DEV_SITE_URL`（veyl-cli 官网下载链接 `${siteOrigin}/[en/]#download` 已由这两条覆盖）

**本批只追加 4 条前缀**（保持前缀 + 路径段边界匹配，不改精确匹配；`OPEN_EXTERNAL_PREFIXES` 数组长度随之 10 → 14）：

- `https://github.com/KaringX/clashmi`（覆盖 `releases/latest` 与未来子路径）
- `https://github.com/clash-verge-rev/clash-verge-rev`
- `https://github.com/concord-net/FlClash`
- `https://apps.apple.com/us/app/clash-mi`（覆盖 `/id6744321968`）

其余全部由已有前缀覆盖，无需新增：

- Hiddify Windows / macOS / Linux 稳定资产链接落在 `https://github.com/hiddify/hiddify-app` 前缀的 `/releases/latest/download/…` 子路径下；原有 Android APK 同理。
- sing-box 桌面实验性链接落在 `https://github.com/SagerNet/sing-box` 前缀的 `/releases/latest` 子路径下。
- sing-box / Shadowrocket / Hiddify 的 App Store 链接继续由现有三条 Apple 前缀放行。

需要放开的完整下载 URL（均为公开、无查询参数、固定字符串；不来自 `site_url` 之外的动态来源）：

- `https://github.com/KaringX/clashmi/releases/latest`
- `https://github.com/clash-verge-rev/clash-verge-rev/releases/latest`
- `https://github.com/concord-net/FlClash/releases/latest`
- `https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Windows-Setup-x64.exe`
- `https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-MacOS.dmg`
- `https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Linux-x64.AppImage`
- `https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Android-universal.apk`（现有）
- `https://apps.apple.com/us/app/clash-mi/id6744321968`
- 现有 `singbox` / `shadowrocket` / `cmfa` / `hiddify` 的 `apps.apple.com` 与 GitHub 链接不变
- veyl-cli 的官网下载链接继续由现有 `site_url`（仅 `https://`）+ `#download` 规则生成，不变

以下官网 / 第三方路径**不进白名单**（可做来源记录，但不加网站前缀）：

- `https://clashmi.app/download`（已核实 200，内容含 App Store 与 GitHub 链接；未选用）
- `https://www.clashverge.dev/`（文档站；未选用）
- `https://concord-net.github.io/FlClash/`（官网；未选用）
- `https://dot.clashmi.app/client.html?tag=…`（带参数跳转，禁止接入）
- `hiddify.com`（从外网 TLS 不稳定，禁止接入）

`commands.rs` 里 `OPEN_EXTERNAL_PREFIXES` 上方注释「GitHub 只放开 ClashMetaForAndroid 与 hiddify-app 两个仓库」也随本批更新为新的仓库/App 列表。实现前需闭环的第三方兼容性核实项见 §10。

### 7.4 契约版本升级与同步（已落地 `2.122.0`）

`docs/contracts/commands.md` 原版本 `2.121.0`。本次改 §7.23 的 client / platform 枚举、`qr_data_url` 可空（以及 §7.6 白名单条目）属于结构变更，已升版本到 `2.122.0` 并同步：

1. **文件头**：顶部契约版本 `2.121.0` → `2.122.0`。
2. **§16 矩阵与新增条目**：矩阵里 `contracts/commands.md` 行的版本与摘要追加本次变更；新增 `### 2.122.0` 变更记录（写明 §7.23 client 新增 3 个、platform 扩 5 值、`qr_data_url` 可空、§7.6 前缀清单按实际补齐——旧 6 项已有 `platform.deepseek.com` 与 `sing-box.sagernet.org`，缺的是 `apps.apple.com/us/app/hiddify-proxy-vpn`、`github.com/SagerNet/sing-box`、`PROD_SITE_URL`、`DEV_SITE_URL`，补上后再追加本批 4 条 → 14 条）。现有 2.121.0 历史条目不动。
3. **§7.23 标题与正文/表**（约 2268–2308 行）：标题现仍写 `{ url: string, qr_data_url: string }`，正文的 `MobileClientsQrArgs` / `MobileClientsQrData` 仍只有 `ios | android` 且 `qr_data_url: string`，表只有 6 行——全部更新为新枚举、5 个平台值、`qr_data_url: string | null`、7 个 client 的完整固定映射表与平台顺序；删除「Clash Verge 是桌面 GUI，不在此枚举内」备注；更新「为什么有的平台落在 release 页而不是安装包」的说明（新增稳定文件名仅 Hiddify；Clash Mi/Verge/FlClash 用 `releases/latest`；桌面条目的码为 null）。
4. **索引**（索引表 #108，约 318 行）：`mobile_clients_qr` 行现写返回 `{ url, qr_data_url }`、备注「四个官方客户端各一枚下载码」——改为 `{ platforms: [{ platform, url, qr_data_url }] }`（`qr_data_url` 可空）与新的 7 个 client / 平台说明。
5. **§7.6 白名单清单**：把「当前 6 条」修正为实际 14 条——旧清单已有 `platform.deepseek.com`、`sing-box.sagernet.org`，漏写的是 `apps.apple.com/us/app/hiddify-proxy-vpn`、`github.com/SagerNet/sing-box`、`PROD_SITE_URL`、`DEV_SITE_URL` 4 项（补齐后 10 条），再追加本批新增的 4 条前缀，并保留前缀 + 路径段边界判据说明。

**明确不升版本、不改的文件**：

- `docs/contracts/tools.md`、`events.md`、`runtime.md` 不动：本批仅 UI，不新增或修改 AI 工具，也不新增事件/运行时命令。
- 信封版本不变：`CONTRACT_VERSION`（3.64.0）与 `EVENT_CONTRACT_VERSION`（2.32.0）都不动；`envelope` 字面量不涉及本批。

**测试与类型同步清单**：

- `src-tauri/src/control_plane/mobile.rs`：`clients_qr_gives_one_entry_per_platform`（补新 client、平台顺序、桌面 `qr_data_url == None`、手机仍为 data URL）、序列化测试（`windows/macos/linux` 小写、nullable 字段、桌面 null）、`unknown_client` 错误文案里的 client 列表更新。
- `src/agent/bridge.ts`：`MobileClientId` 增 `clashmi` / `clashverge` / `flclash`；`MobilePlatform` 增 `windows` / `macos` / `linux`；`MobileClientQr.qr_data_url` 改 `string | null`。
- `src/components/MobileExport.tsx`：`FALLBACK_PLATFORMS` 镜像新表（桌面 qr null）、`PLATFORM_LABELS` 扩 5 项、`downloadEntry` 改按 platform 合并（§4.1）、`loadClientQr` 覆盖新 id、兜底行双复制状态（§5）。
- 前端测试 `src/components/MobileExport.test.tsx`：新行与三形态面板、下载卡电脑链接无二维码/混合分组/旧 Host 逐项补齐、兜底双按钮独立反馈与切行清零、键盘循环与 Tab 顺序保持（下载触发先于复制按钮）。

### 7.5 文档与注释同步清单

2026-12-18 落地状态（除注明外均已完成；改动在工作区，尚未提交）：

- [已完成] `docs/design/my-servers/requirements.md` §7：九行顺序、桌面/混合行说明、兜底行双链接（sing-box + Clash / Mihomo）、下载卡电脑链接与混合分组、无返回按钮与 Esc 行为。
- [已完成] `docs/design/my-servers/design.md` §7：界面按九行，并补桌面/混合形态、下载卡分组与无返回按钮。
- [已完成] `docs/design/my-servers/flows.md` §10：九行客户端顺序、三形态面板、下载卡、空态与 `provisioningBody` 新文案。
- [已完成] `docs/design/my-servers/mobile-export-entry.md` §2.3 / §2.5 / §2.6 / §4.2 / §5：去返回按钮与 Esc 退出、九行列表、桌面/混合面板、下载卡分组、兜底双按钮、sing-box 桌面说明、i18n 键位与空态 `provisioningBody` 更新。
- [已完成] `src/styles/app.css` 注释「左栏列表（6 行）」→「左栏列表（9 行）」（约 9182 行），并新增窄版列表限高、下载卡分组与电脑链接样式。
- [已完成] `docs/contracts/commands.md` 2.122.0（§7.23 / §7.6 / §16 / 索引 #108 / §15.5 矩阵）与 `src-tauri/src/agent/commands.rs` `OPEN_EXTERNAL_PREFIXES`（14 条）及注释。
- [已完成] 后端 `src-tauri/src/control_plane/mobile.rs`、前端 `src/agent/bridge.ts` / `tauriBridge.ts` / `mockAgent.ts`、`src/components/MobileExport.tsx`、i18n（zh / en 各 1917 keys）与测试（`MobileExport.test.tsx` / `MobileExport.layout.test.tsx`、agent bridge 测试、`App.servers.test.tsx`）。
- [待办] 按 §8 真机验收步骤走查；各桌面链接与 Hiddify 稳定资产名按 §10.2 在每个大版本发布前复核实测。

### 7.6 落地补记（2026-12-18 真机评审后）

**交互定稿**

- 页头去掉「‹ 返回我的服务器」按钮（导出页与「我的服务器」无级联关系），右上角只留「不会操作？问 AI」；`.mobile-export__topbar` 改为右对齐，`.mobile-export__back` 样式删除。
- Esc 不再退出页面：只处理就地浮层——「重新生成」确认浮层 → 取消；下载卡 → 关闭并把焦点还给触发按钮；无浮层时不操作（焦点在页面外或其它弹层时不处理）。离开导出页走左栏服务器行（点行即回详情）、activity 图标（回列表根并清选中）或空态动作。
- `MobileExport` 的 `onBack` prop 删除，`App.tsx` 对应传入行删除；`App.tsx` 同时删除 `mobileExportTriggerRef` / `mobileExportReturnFocus` 与 `closeMobileExport(returnFocus)` 参数，`openMobileExport` 不再记录触发元素，离开后焦点由被点目标接管；i18n `mobile.backRoot` 删除（zh / en 各 1917 keys）。

**下载卡 hover 修复**

- 触发项与卡片间有 8px 间距（卡片 `top: calc(100% + 8px)`），从触发项移向卡片会经过间隙触发 mouseleave，此前会立刻收起。
- 实现：移出后延迟 150ms（`DOWNLOAD_HOVER_CLOSE_MS`）收起；进入卡片 / 触发容器（同一个 `.mobile-export__download`）取消定时；切行、Esc、点外部、卸载清理定时器。
- 测试：`下载卡：悬停移出后移进卡片，超过 150ms 仍保持打开且链接可点` 覆盖 mouseOut wrapper → mouseOver 卡片内链接 → 过 200ms 卡片仍打开且可点；另有 149/150ms 边界与卸载清理断言。

**实测截图后的布局确认**

- 电脑平台链接竖排 140px 列表（行高 32px，窄版 ≥44px）。
- 卡片宽度：混合卡 298px（`--mixed`），纯桌面卡 174px（`--desktop`）；分组标题 12px `--ink-3`；电脑 / 手机两组间 1px `--hair` 分隔线（上下 margin 12px）。
- 窄版下载卡沿用触发容器右对齐（基础 `right: 0`），≤519 只收紧 `max-width: calc(100vw - 48px)` 并允许手机二维码列换行；不改为 `left: 0`（否则会从标题行右侧的触发按钮向右溢出内容卡片）。
- `src/styles/app.css` 注释已更新为「左栏列表（9 行）」。

## 8. 用户视角的桌面真机验收步骤

前置：一台已登录 Veyl 的 Mac（开发机/测试机），账户里至少有一台已就绪的付费服务器；另外准备 Windows 10/11 电脑、macOS 12+ 电脑各一台（Linux 可选）。

1. **入口与列表**：打开「我的服务器」→ 左栏底部「在其它设备上使用」。确认默认选中 veyl-cli 且显示推荐徽标；列表顺序为 veyl-cli、Clash Mi、Clash Verge Rev、FlClash、Hiddify、sing-box、Shadowrocket、Clash Meta for Android、我的 App 不在列表里；无分组标题；meta 无异常截断；键盘 ↑↓/Home/End 能逐行移动并切换右侧面板，且在首尾按 ↑/↓ 会循环到另一端。
2. **Clash Mi（macOS）**：选 Clash Mi，看到「用 Clash Mi 导入」+ 二维码 + 主按钮「复制链接」。点「还没有 App？先下载」，卡片上半部有 Windows / macOS / Linux 三行链接，下半部有 iPhone / Android 二维码；点 macOS 链接在系统浏览器打开 `github.com/KaringX/clashmi/releases/latest`。下载安装 Clash Mi（或 `brew install --cask clash-mi`），选「从链接导入 / 粘贴配置链接」，粘贴后出现节点；连接后访问外部网站成功。
3. **Clash Mi（Windows 10/11）**：在 Windows 电脑上复制 Veyl 里的链接（或通过聊天工具把链接传过去，注意链接相当于密码），安装 Clash Mi Windows 版并粘贴导入；确认节点列表与连接成功。
4. **Clash Verge Rev**：选 Clash Verge Rev，右侧无二维码、标题「在 Clash Verge Rev 里粘贴链接」，复制链接；下载卡只有 Windows / macOS / Linux 三行链接。在 Windows 或 macOS 上安装 Clash Verge Rev，在「配置 / 订阅」粘贴链接新建配置，确认节点出现、可连接。
5. **FlClash**：选 FlClash，复制链接；下载卡有 Windows / macOS / Linux + 仅 Android 二维码。在 Windows（或 macOS/Android）安装后用链接导入，确认可用；macOS 首次打开若被 Gatekeeper 拦（上游未公证）按正常提示处理，记录为上游行为而非 Veyl 故障。
6. **Hiddify 桌面**：选 Hiddify，确认面板仍显示二维码且标题为「用 Hiddify 导入」，复制链接（sing-box 格式）；下载卡的 Windows / macOS / Linux 链接分别落到官方稳定资产（可下载）且 iPhone / Android 二维码保留。在 Windows 或 macOS 安装 Hiddify，用链接导入，确认节点出现并连接。
7. **兜底行**：选「我的 App 不在列表里」，看到两个复制按钮；「复制 sing-box 链接」可导入 sing-box（或 Hiddify），「复制 Clash / Mihomo 链接」可导入 Clash 系 App；两个按钮的「已复制」/失败反馈各自独立（复制 A 不清 B 的反馈），切行或重新生成时两者一起清零；点一次重新生成后两条旧链接一起失效，新链接都能导入。
8. **空态与错误**：0 台服务器账户打开页面，所有行（含桌面行）显示「还没有可用的服务器节点」+「新建节点」，不出现面板标题和码位；建机中账户显示「服务器正在建机」+「查看服务器」文案提到链接和二维码；有服务器但全部未就绪显示 unavailable 空态。退出登录显示登录引导；断网/模拟失败显示重试；加载中桌面行不出现二维码骨架。
9. **窄窗口与无障碍**：把窗口缩到容器 ≤459，列表最多约 5 行高且可滚动，选中行滚入视野，面板在下方可见；下载卡不溢出屏幕；用键盘 Tab 走完「问 AI → tablist（单一停靠点）→ 下载触发 → 复制主按钮 → 重新生成 → 兜底第二复制按钮 / 卡内链接」，Esc 依次关闭确认浮层 / 下载卡，无浮层时不离开页面；读屏读出的 tab 名包含 App 名、推荐徽标与 meta。
10. **链接与外链**：逐个点下载卡内每个平台链接，确认在系统默认浏览器打开官方 GitHub / App Store，不是 App 内 WebView；检查导出链接不出现在可见文本、日志或标题；最后确认 sing-box 行的桌面实验性说明链接指向 `github.com/SagerNet/sing-box/releases/latest`。

## 9. 不做什么

- 第二批客户端不进入本批：Karing、Clash Party、Clash Nyanpasu 不添加行、不添加下载链接；v2rayN、Stash、Surge 暂不支持（Stash 仅通过兜底行的 Clash 链接间接覆盖，不单独列行）。
- 不做 Clash YAML 配置文件导出（仅有 veyl-cli 的 sing-box JSON 导出），不给桌面行加二维码大图，不做平台切换开关/自动识别当前系统。
- 不把 sing-box 官方桌面端升为正式桌面行，不进平台枚举或下载卡。
- 不新增官网/第三方分发链接到外链前缀白名单（`OPEN_EXTERNAL_PREFIXES` 只追加 §7.3 的 4 条仓库 / App 前缀，保持前缀 + 路径段边界）；不引入 `hiddify.com` 或 `dot.clashmi.app`。
- 不改动 veyl-cli、Shadowrocket、CMFA 的现有导入与下载链接（除 Hiddify meta 与混合面板标题按上文调整）。
- 设计阶段曾约定本批只交付设计文档、不改代码、测试、i18n、CSS；第一批后已落地，现状见 §7.5 / §7.6。

## 10. 风险与待核实

### 10.1 实现前必须闭环

- **手机端扫码支持**：Clash Mi（iOS/Android）与 FlClash（Android）是否支持扫二维码导入链接需查官方文档或真机确认；若不支持，混合面板保留二维码但把手机侧说明改为「手机复制链接到 App 里粘贴」，或去掉该 App 的手机二维码（仅保留电脑链接），需在实现前定夺。
- **FlClash 订阅格式兼容**：上游 README 称基于 `Concord core`（不是直接叫 ClashMeta）；需确认其订阅与 `clash` 格式（Clash/Mihomo YAML）兼容；确认前不要按「ClashMeta」对外写文案。
- **Clash Mi iOS 上架地区**：App Store 链接按美国区给出（id6744321968）；需确认目标用户常用区是否可下载，并决定是否像 sing-box 一样在 meta / 面板加地区或 Apple 账号提示。

### 10.2 发布前复核

- Hiddify 三个桌面稳定资产文件名（`Hiddify-Windows-Setup-x64.exe`、`Hiddify-MacOS.dmg`、`Hiddify-Linux-x64.AppImage`）已于 2026-12-18 实测 200；`latest/download` 链接一旦上游改名会 404，每个大版本发布前按 §4.2 表 HEAD 复查，必要时改为 `releases/latest` 页面（只需改 Host 表与兜底镜像）。
- Clash Mi / Clash Verge Rev / FlClash 的 `releases/latest` 链接与当前资产列表随上游发布会变化，发布前按 §8 真机复核每个平台都能落到官方下载页；官网 `clashmi.app/download` / `concord-net.github.io/FlClash/` 与 `hiddify.com` 的可用性变化不影响白名单（未接入），但如需新增来源必须重新评估。
- 下载链接只指到 GitHub Releases latest 页（Clash Mi / Clash Verge Rev / FlClash），用户需在页面里自行选择系统与架构（x64/arm64）的安装包；这是为了不在 Veyl 里硬编码版本化资产名，代价是用户可能选错架构，产生额外下载/求助摩擦，已在设计里接受并在真机验收时记录。
- FlClash 的 macOS DMG 上游未公证，首次打开可能触发 Gatekeeper；属于上游发布形态，不算 Veyl 缺陷，验收时记录即可。
- 窄版列表限高 240px 会隐藏其余行，需要靠滚动与选中行滚入视野保证可发现；下载卡在窄版沿用触发容器右对齐（`right: 0`）+ `max-width` 收紧 + 手机码列换行（见 §7.6），发布前仍可按 320、375、459 三档复核。
- 混合面板用中性标题与同时展示二维码/复制链接，对纯桌面用户的视觉焦点仍有一半在二维码上；若真机走查觉得桌面用户偏向扫码，可再评估默认按当前选中行加一个小型「电脑 / 手机」切换，但本批按更少点击的方案落地。
- 外部链接与 Release 资产均为第三方维护，核对时间为 2026-12-18；上线前和每次客户端更新时需按 §8 真机复核。
