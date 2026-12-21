# 全 App 界面与用户体验优化计划

> 状态：阶段 0 审查已完成并通过 Mira 复核；桌面版导出第一批 UI 正在前置实施（2026-12-18）
> 范围：Veyl 桌面主客户端（`src/` 全部界面、`src/styles/`、i18n、弹窗与状态）；不含 `client/pc`（veyl-cli）、Android、控制面。若某个体验修复必须改 Rust 契约/后端，再单独拆批。
> 约束：遵守 `.claude/skills/veyl-ui` 的三条不变量与锁定规则，不引入新依赖/外部字体/组件库，不顺手扩大产品范围；所有改动由子会话实现，Mira 交叉评审，用户执行测试与真机/界面验收，用户说「提交」才 commit。

## 阶段与产出

### 阶段 0：全 App 审查（只读）
- 执行：Hazel，加载并使用 `ui-ux-pro-max` 技能（ux / color / typography / icons / web / react 等查询）。
- 产出：`docs/design/ui-optimization/audit.md` — 全 App 问题台账，每条含编号、界面/文件位置、P0/P1/P2、用户影响、规范依据、建议修法、验收点；附覆盖矩阵与分批建议。
- 覆盖：首启/引导、三栏外壳与左栏（配置/节点组/服务器）、控制台各连接状态与节点卡/免费试用卡、节点组列表与详情、我的服务器列表/详情/进度/向导、在其它设备上使用（手机导出 + 桌面版导出）、AI 右栏（停靠/收起/浮层/消息/工具卡/提问/输入框/历史）、设置各模块、账户弹层、所有弹窗/确认框/轻提示/错误/加载/空态、全局 token/字号/对比度/焦点/触控目标/动效/窄屏/深色/中英文。
- 准入：只写审查文档，不改代码/测试/i18n/CSS，不 commit、不跑构建/启动 App。

### 阶段 1：计划定稿与分批
- Mira 复核审查台账的完整性与是否违反锁定规则。
- 我按主题和文件边界整理成可执行批次，交用户确认后开始实现。
- 初步主题顺序（最终以审查结果为准）：
  - W0 全局基线：焦点可见、触控目标、对比度/字号、reduced-motion、溢出与滚动、全局 token。
  - W1 导航与壳层：activity bar、左栏三类列表、拖拽与窄屏抽屉、返回/退出路径。
  - W2 控制台与节点：五种连接状态、主按钮唯一性、流量范围、节点卡、免费试用卡与空态。
  - W3 我的服务器与导出：列表/空态/详情/进度、新建向导、手机导出与桌面版导出。
  - W4 AI 右栏：停靠/浮层、消息与工具卡、提问交互、输入框、历史与空态。
  - W5 设置、账户、首启与对话框：设置各模块、账户弹层、充值账单、Onboarding、弹窗与 toast。
  - W6 文案、i18n 与主题回归：中英文对齐、错误三段式、固定用词、深色模式、响应式。
  - W7 全量回归与文档同步。
- P0 缺陷从审查结果直接摘出优先做小批次。

### 阶段 2：分批实现与闭环
- **分工实现（用户明确要求）**：按文件边界把批次分给多个子会话并行推进，不能全部压在同一个会话。可用角色：
  - Hazel（UI/设置页）：界面设计、布局、视觉与交互实现；
  - Alice（veyl-cli / 前端）：独立模块的前端实现与脚本；
  - Hugo（桌面端后端）：确需 Rust/契约配合的批次；
  - Lena（文档）：设计文档/验收文档同步；
  - Mira（交叉评审）：每批独立评审与回归检查。
- 每批通常 2–4 个文件；同一文件同一时刻只给一个会话，两个会话不碰同一批文件。
- 每批流程：派单（改动文件、验收判定、禁止项）→ 子会话交付 → Mira 评审 → 按意见修改 → 用户跑测试并在真实界面验收 → 下一批。子会话不 commit、不跑构建/启动 App；共享 checkout 不整仓格式化、只暂存显式路径。
- 涉及交互/信息架构变化先更新设计说明再过实现；纯样式/小缺陷可直接随批。

### 阶段 3：全量验收与收尾
- 测试：`tsc` 与整树 vitest 由用户跑（最多 4 核）；每批定向测试，最后整树回归。
- 人工验收矩阵：宽度 320 / 375 / 459 / 519 / 768 / 1024 / 1200 / 1440；浅色 / 深色；中文 / 英文；纯键盘（Tab、方向键、Home/End、Esc）；读屏名称；reduced-motion；长列表与错误/加载/空态。
- 同步受影响的设计文档与验收清单；按用户指示提交。

## 当前挂起项

- 桌面版导出后端第一批（`mobile.rs`、`commands.rs`、`commands.md`）与前端第一批（FE-1..FE-6，含用户要求的去掉返回/Esc 退出、下载卡 hover 150ms、窄窗右侧不裁切）均已通过 Mira 评审（可提交，残余 P2 记录在评审笔记），未提交；等用户说「提交」。
- UI/UX 批次进度：
  - Mira 已通过可提交：B0-1、B0-2、B0-3、B0-4（含 P2 增量）、B1-1（app.css 6a99886d；P2 2 条）、B1-2（app.css 3a2402ee；P2 3 条）、B1-3（含 P1 修复；Onboarding d327afbd / 测试 671e654c）、B1-4（P2 已并入 B1-7c）、B1-5a（App.tsx b97b137e / App.boot.test.tsx c9c37296 / zh d33cca98 / en 7e0b99d6；P2 2 条）、B1-5b（app.css f128a0b9；P2 1 条）、B1-6（P2 3 条）、B1-7、B1-7b、B1-7c（Settings ed6e4af1 / 测试 5d95c85a / zh 2f61dd9f / en a04f241e；P2 2 条 + 占位符备注）、B2-1、B2-2（ConnectionStage.tsx bca3e38b / test 3feacd86 / App.shell.test.tsx 645d6c02 / App.trial.test.tsx 65c45959 + StageQuickToggles aria-controls ed0caefc / 4268fe3f）、桌面导出遗留 P2 清理（App.tsx c152a02f / MobileExport.layout.test.tsx 13ba42a7；P2 2 条）、P2-08 修复（MobileExport.tsx 49667afb / test 7f8986fc；P2 1 条）、B2-3a（chatStore.ts c2c81645 / ChatView.tsx 42a5ab46 / test bca724b1 / AskQuestionCard.tsx 61a96752 / test 0ad86246）、B2-3b（ChatView 2339f4f7 / test 1c67344e / AskQuestionCard test 2c48cbe4 / app.css 577e2f09 / zh 09ec7c80 / en 3c4f8c26；P2 3 条：按钮自动隐藏时焦点落 body、切 session 重置/测试可补、region/log 同名读屏可能读两次）、B2-5 AskQuestionDialog P2-06 安全回退（AskQuestionDialog.tsx ec9d7887 / test f50f6a95；P2 2 条，其中裸 keep 待英文选项引入前收紧）、B2-5 CSS 残余 P2（app.css e4c51dc4 / MobileExport.layout.test.tsx 27640759；P2 2 条：hover 注释口径、命中盒几何需真机目视确认）、B2-5 ChatView 残余 P2（ChatView.tsx 2d2d1282 / ChatView.test.tsx e3282788；P2 3 条：渲染期 ref 副作用未来并发渲染注意、焦点归还与 WKWebView focusout 顺序需真机确认并建议补 2 条测试、log 去名后读屏真机听一次）、B2-5 StageQuickToggles 残余 P2（StageQuickToggles.tsx ed1eadad / test 6e65ffcc；P2 2 条：双 chip 不可用/无 chip 行时提示焦点兜底为空、第 7 条测试未单独钉 commitMode 开头 clearOkNotice 路径；测试文件另有 timer 计数断言失败待 Hazel 改为校验 4000ms 定时器本身）。
  - 测试修复已 Mira 复审「5 个失败修复增量可提交」：ConnectionStage.test.tsx 26730e7c（Hugo）；MyServerLogin.tsx efa90362（两个 form 加 noValidate）；StageQuickToggles.test.tsx 7e805f91（timer baseline 增量断言）；MobileExport.test.tsx cefe577d（ghost 2000ms advance 1400 + hover aria-controls 断言）（Hazel）。
  - B2-5 收尾进行中（2026-12-18 继续推进）：
    - 评审中：无。
    - 已完成：Alice CSS 残余 P2、Hugo ChatView 残余 P2、Hazel StageQuickToggles 残余 P2（ed1eadad/6e65ffcc 版）及测试增量修复（6de302ff，spy 4000ms 定时器登记与 clearTimeout handle）均已审可提交；整树 vitest 129 文件 2159 用例通过，仅剩前述 2 条失败已修复待用户重跑；Lena 文档口径同步（trial-onboarding/design.md eca1014b、config-connection/flows.md de201131、mobile-export-entry.md e53fbc39，sha1 与 diff check 已核）；Mira 已审完 P2-06。
  - 待用户执行：重跑定向/全量 vitest（≤4 核）确认 5 个失败修复；App 真机界面走查（app.css/CSS、窄窗、深浅色、键盘、读屏、启动状态、回底提示、触控命中区），以及桌面导出客户端验收剩余项（Clash Mi Android 可选；Clash Verge Rev/Hiddify/FlClash 其他平台；FlClash macOS 为上游 Gatekeeper 提示）。用户说「提交」后再组织分组提交（注意工作区含大量已审未提交文件，按显式路径暂存）。
  - 已完成：桌面导出 UI 聚焦复审已回写 `audit.md`（sha1 6779180458bc109960d060afb642842ec40582d2）：P2-03 已解决，未发现新增 P0/P1，新增基线遗留 P2-08 已修并标记已解决；覆盖矩阵第 6 行已更新。
- **桌面版导出 UI 的评审增强**（回应「新 UI 是否纳入全 App 优化 review」）：
  - `audit.md` 已完成并覆盖该项：P2-03（旧 MobileExport 实现细节随桌面导出第一批一并替换）、P1-10（下载触发按钮命中区偏小）、覆盖矩阵第 6 行（MobileExport 现有 6 行已查、桌面导出按设计稿待实现）、B2-4（W3 桌面导出批次）。
  - FE-4/FE-5 合入后，Mira 代码评审必须同时对照 `desktop-export.md` §2–§7 与 `audit.md`（P2-03、P1-10 及焦点/触控目标/对比度/深色 token/窄屏/键盘/aria 通用标准）。
  - 实现落地后，Hazel 对真实界面做一次聚焦 UI/UX 复审（含浅色/深色、窄窗、键盘与命中区），把结论/新发现补入 `audit.md` 覆盖矩阵第 6 行并更新 P2-03 状态；在开始 W3/B2-4 前核对，确保不重复返工、不留空档。
- veyl-cli 1.0.9 版本号与 `client/pc/scripts/release-dmg.sh`（工具链默认值 + 公证/Gatekeeper 门禁）已提交 `351376ad`（未 push）。
- 阶段 0 审查台账：`docs/design/ui-optimization/audit.md` 已完成，Mira 复核通过（含 P1 修法补充与 P2 订正，见 `review-ui-optimization-audit.md`）。
