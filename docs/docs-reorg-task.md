# 任务：docs 文档按功能模块重组

> **状态**：P4 已完成（2026-12-04）：链接、契约版本与章节号校验通过，遗留项已登记；下一步 P5
> **开始**：2026-12-01
> **完成条件**：模块文档全部落地、引用全部迁完、legacy 清空后删除本文件

---

## 1. 目标

把 `docs/` 从「按时间堆叠的任务书、评审记录、交接文档」重组成「按功能模块组织、只保留需求 / 设计 / 流程三类」的常驻文档。

产出结构：

```
docs/
  README.md                 # 索引：模块 → 文档 → 一句话
  architecture.md           # 全局架构（根）
  data-model.md             # 全局数据模型（根）
  requirements.md           # 全局需求入口（根，链到各模块）
  user-segments.md          # 用户分层（根）
  contracts/                # 冻结契约，原地不动
  design/
    ai-chat/                # 对话与 AI
      requirements.md
      design.md
      flows.md
    config-connection/      # 配置与连接
    nodes/                  # 节点
    my-servers/             # 我的服务器（含目标机 agent）
    account-payment/        # 账户与支付
    settings/               # 设置
    platform-runtime/       # 平台与运行时（TUN / Windows / 升级 / i18n）
    client-apps/            # 客户端（pc / Android / iOS）
  testing/                  # 验收与测试手册，独立保留，不纳入模块
  legacy/                   # 旧文档暂存，迁移完成后删除
```

每个模块目录**只放三份文档**：`requirements.md`（要什么）、`design.md`（怎么做）、`flows.md`（用户怎么走）。模块内子主题写进同一份文档的章节，不再按主题拆文件。

## 2. 硬约束

1. **`docs/contracts/` 不动。** 四份契约与代码常量、`scripts/test/contracts.sh` 绑定，已冻结。新文档只引用，不重写、不移动。
2. **事实来源是代码 + 契约，不是旧文档。** 重写时以实际行为（`src/`、`src-tauri/`、`crates/`、`agent/`、`cloudflare/`、`client/`）和 `docs/contracts/` 为准；旧文档只在记不住的决策上做考古。
3. **旧文档不直接删。** 先 `git mv` 到 `docs/legacy/`，模块文档落地、引用迁完后统一清理。
4. **代码注释里的文档引用要跟着迁。** 现有 40+ 处注释按章节号指向 `docs/design/*.md`，模块重写时同步改成新路径。新文档引用只写「路径 + 小节标题」，不写 §编号（编号会漂移）；契约引用保持 §编号。
5. **`src-tauri/claurst/` 是只读子模块，里面的 docs 不动。**
6. **分支与提交**：只在 main，按模块分批提交，每批可独立评审。改代码注释时先看 `git status`，不覆盖其他会话的未提交改动。

## 3. 模块切分（定稿）

| 模块 | 目录 | 覆盖范围 |
|---|---|---|
| 对话与 AI | `design/ai-chat/` | 右栏对话、AI 工具、提示词与内容文档、BYOK/多 Provider、AI 编排协议（产出布局的那一侧） |
| 配置与连接 | `design/config-connection/` | 全局单配置与连接舞台、Proxy/Tun 状态机、流量范围、节点切换与测速、中间控制台（区域本身 + 块词汇表 + 兜底渲染）、网络恢复与退出 |
| 节点 | `design/nodes/` | 客户端视角的节点池与来源分组、导入/编辑/移除、测速与探测、刷新、诊断入口 |
| 我的服务器 | `design/my-servers/` | 买机向导、服务器列表/详情、生命周期与销毁、移动端导出、**目标机 agent（部署、证书、计量、自愈）** |
| 账户与支付 | `design/account-payment/` | 登录与设备身份、账户层与充值、Stripe 支付、订阅、流量计费与账单 |
| 设置 | `design/settings/` | 设置信息架构、连接设置、高级设置 |
| 平台与运行时 | `design/platform-runtime/` | TUN（macOS/Windows）、特权助手、自动升级、i18n、构建发布、运维平台 |
| 客户端 | `design/client-apps/` | pc / Android / iOS 三端：订阅导入、远程配置、连接；与桌面端的边界与分发 |
| 横切 | `docs/contracts/` | 命令 / 事件 / 工具 / 运行时 / 分流 / 目录 / TUN 后端契约（不动） |

**边界规则**：中间控制台横跨「对话与 AI」和「配置与连接」，按**区域所有权**切——
- 区域本身（骨架、块词汇表、状态×块矩阵、无 AI 时的本地兜底渲染、拖拽持久化）→ 配置与连接；
- AI 怎么产出布局（编排协议、传输格式、流式过滤、校验、块白名单）→ 对话与 AI；
- **块词汇表只维护一份**（放配置与连接），AI 文档引用它；两边各写一节「与对方的接口」互相链接。

## 4. 现有文档归属（定稿）

### 4.1 对话与 AI

- `design/ai-first-product.md`、`design/ai-optional.md`、`design/ai-layout.md`
- `design/ai-prompt-loading.md`、`design/ai-docs-management.md`、`prompt-design.md`
- `design/assistant-empty-state.md`、`design/tool-display.md`
- `design/multi-provider.md`、`multi-provider.md`（根）
- `design/ai-tools-inventory.md`、`design/ai-tools-inventory-2026-11-29.md`、`design/ai-tools-decisions.md`、`design/ai-tools-group5-gaps.md`、`design/ai-tools-boundary-audit.md`
- `design/ai-upgrade.md`
- `capabilities.md`（根，AI 提示词的分类依据）
- 存档：`design/ai-relay.md`（已否决）

### 4.2 配置与连接

- 需求侧：`user-flows.md`、`configs-and-nav.md`、`config-execution.md`
- 中间区域（区域所有权归属本模块）：`center-panel.md`、`middle-area-local-rules.md`
- `design/create-config.md`、`design/simplified-config-create.md`、`design/simplified-config-create-ui.md`
- `design/config-switch.md`、`design/global-config-merge.md`、`design/rail-mode-distinction.md`
- `design/connection-transition.md`、`design/connection-stage-probe.md`、`design/connection-repair-actions.md`、`design/connected-no-traffic.md`、`design/dns-fallback-notice.md`
- `design/stage-empty-logged-out.md`、`design/stage-quick-toggles.md`
- `design/port-stability.md`、`design/proxy-crash-cleanup.md`、`design/network-force-reset.md`、`design/quit-dialog.md`
- 存档：`ui-redesign-spec.md`、`design/ui-redesign-proposal.md`、`design/ui-refresh-plan.md`、`design/stage-pages-review.md`

### 4.3 节点（客户端视角）

- 列表与操作：`design/node-list.md`、`node-list-visual.md`、`node-list-grouping.md`、`node-actions-ui.md`、`node-card-sources.md`
- 导入与编辑：`design/node-import-ui.md`、`node-edit.md`、`node-remove.md`
- 刷新与可恢复：`design/node-refresh-unified.md`、`node-rotation-and-sync.md`
- 诊断入口（流程在客户端侧，设备侧细节链接到我的服务器）：`design/node-diagnosis-flow.md`、`node-diagnosis-by-source.md`
- 节点组（未实现，不并入模块）：`design/remote-groups.md`、`remote-groups-ui.md`
- 免费节点：`design/free-node-sources.md`、`seed-publishing.md`、`seed-refresh.md`、`trial-seed-expiry.md`
- 订阅/更新计划：`design/subscription-and-node-refresh-plan.md`
- `shadowsocks.md`（根）
- 存档：`design/node-agent-review.md`、`node-agent-seam-review.md`（评审记录）

### 4.4 我的服务器（含目标机 agent）

- `design/my-servers.md`、`my-servers-rail-entry.md`、`servers-list-detail.md`、`servers-trial-hint.md`
- 详情页：`design/my-server-detail-layout.md`、`my-server-detail-states.md`、`my-server-events.md`
- 向导与开通：`design/server-wizard.md`、`provisioning-lockout.md`、`provider-gone.md`
- `design/byo-digitalocean.md`（未实现，不并入模块）
- `design/shared-firewall.md`
- 移动端导出：`design/mobile-export.md`、`mobile-export-ui.md`、`mobile-export-technical.md`
- **agent 实体**（`agent/` 是独立项目，设计文档全部并入本模块）：
  - 设计素材：`agent/docs/agent-modules.md`、`agent-health.md`、`certificates.md`、`traffic-metering.md`、`agent-metering-failures.md`
  - 现有设计：`design/server-agent.md`、`design/node-agent-mcp.md`、`design/claurst-mcp-integration.md`
  - 评审类进 legacy：`agent/docs/cert-renewal-review.md`、`desired-state-review.md`、`enroll-identity-review.md`、`observability-selfhealing-review.md`、`port-service-review.md`、`rotation-review.md`、`singbox-lifecycle-review.md`
  - `agent/docs/real-machine-checklist.md` → 归 `docs/testing/`
- 运维：`design/ops-platform-rollout.md`、`admin-console.md`、`design/agent-signing-contract.md`

### 4.5 账户与支付

- `design/account-menu.md`、`account-billing-ui.md`、`account-surface-task.md`
- `design/login-and-payment.md`、`software-subscription.md`、`subscriptions-1a-contract.md`
- `design/payment-facts.md`、`payment-tiers.md`、`stripe-migration.md`、`stripe-launch-runbook.md`、`us-entity-payment-setup.md`
- `design/traffic-billing.md`、`billing-notes.md`、`wallet-refresh.md`
- `dodo-compliance-request.md`（根）

### 4.6 设置

- `design/settings-ia.md`、`settings-connection.md`、`settings-advanced.md`
- 存档：`design/settings-review.md`（审查记录）

### 4.7 平台与运行时

- TUN：`tun-mode.md`、`tun-privilege.md`、`tun-privilege-implementation-plan.md`、`tun-architecture-decision.md`、`tun-alternatives-macos.md`、`tun-quic-reject.md`、`tun-dns-forwarder.md`、`tun-diagnostics.md`、`tun-test-readiness.md`
- Windows：`windows-tun.md`、`windows-handover.md`、`windows-tun-w0-w2-handover.md`、`windows-tun-w3-handover.md`、`tun-windows-notes.md`
- 升级：`upgrade.md`、`design/app-auto-update.md`、`design/helper-update.md`、`design/runtime-upgrade/`
- i18n：`design/i18n.md`、`design/i18n-regression.md`
- 构建发布：`build-and-release.md`、`design/environments.md`
- 存档：`design/tun-dns-pf.md`（作废）、`review-tun-privilege.md`

### 4.8 客户端（pc / Android / iOS）

- `client/docs/client-apps.md`（三端需求）
- `client/docs/client-apps-technical.md`（三端技术设计）
- `design/mobile-export.md`、`mobile-export-ui.md`、`mobile-export-technical.md` 的**客户端侧**内容链接到本模块（桌面端的导出入口仍归我的服务器）

### 4.9 根目录保留（全局或不好划分）

`README.md`、`architecture.md`、`data-model.md`、`requirements.md`、`user-segments.md`、`capabilities.md`、`status.md`、`implementation-plan.md`、`v2-plan.md`、`issue-management.md`、`issues/`、`notes/`、`provider-integration.md`、`free-airport-assessment.md`、`review-checklist.md`

### 4.10 独立保留，不纳入模块

- `docs/testing/`（验收手册）
- `docs/test-cases/`、`test-plan.md`、`acceptance-*.md`、`real-device-walkthrough.md`、`smoke-p1-macos.md`

### 4.11 仓库里其他散落文档

| 位置 | 处理 |
|---|---|
| `agent/docs/`（13 份） | 并入我的服务器模块；评审类进 legacy；真机清单进 testing（见 4.4） |
| `client/docs/`（2 份） | 并入客户端模块（见 4.8） |
| `src-tauri/claurst/docs/` | 只读子模块，不动 |

## 5. 执行阶段

| 阶段 | 内容 | 产出 |
|---|---|---|
| P0 | 拍板模块切分与归属 | 本文件（已完成） |
| P1 | 建目录；旧文档整体 `git mv docs/legacy/`；agent/docs、client/docs 分类迁移；`docs/README.md` 改建索引 | 空壳新结构 + 完整 legacy |
| P1.5 | legacy 分级：154 份旧文档逐份判定归属模块 / 类型 / 状态 / 合并目标；明确作废与评审记录移入 `docs/legacy/obsolete/`；写 `docs/legacy/README.md` 索引 | 分级索引 + obsolete 目录（10 份边界已定：2 作废、1 归 testing、7 留作素材） |
| P2 | 逐模块重写三份文档（已完成：八个模块全部落地） | 模块文档 |
| P3 | 同步改代码注释与 README 里的文档引用（按模块），含 `agent/README.md` | 无死引用 |
| P4 | 全仓校验：链接、章节号、contracts 版本一致 | 校验通过记录 |
| P5 | 清理 `docs/legacy/`，删除本任务文档 | 完成 |

**重写顺序**：配置与连接 → 节点 → 我的服务器（含 agent）→ 账户与支付 → 对话与 AI → 设置 → 平台与运行时 → 客户端。

**每份模块文档的最低要求**：

- 写明依据的代码位置与契约版本（如 `contracts/tools.md 3.2.0`）
- 需求：用户可见行为与边界，不含实现细节
- 设计：数据结构、状态机、失败路径、与契约的对应关系
- 流程：正常路径 + 异常路径 + 用户可见结果
- 不记录任务历史、评审过程、人员分工（这些进 commit message）

## 6. 进度追踪

| 模块 | 需求 | 设计 | 流程 | 代码引用已迁 | 备注 |
|---|---|---|---|---|---|
| 配置与连接 | ☑ | ☑ | ☑ | ☑ | 模板已确认 |
| 节点 | ☑ | ☑ | ☑ | ☑ | |
| 我的服务器 | ☑ | ☑ | ☑ | ☐ | 主仓引用已迁；`agent/src` 注释归 agent 会话，未改 |
| 账户与支付 | ☑ | ☑ | ☑ | ☑ | 主仓已迁；`cloudflare/` 引用归其会话 |
| 对话与 AI | ☑ | ☑ | ☑ | ☑ | |
| 设置 | ☑ | ☑ | ☑ | ☑ | |
| 平台与运行时 | ☑ | ☑ | ☑ | ☑ | |
| 客户端 | ☑ | ☑ | ☑ | ☑ | 三端代码与 pc README 已迁；client/docs 源文档保留 |
| README 索引 | ☑ | — | — | — | 模块状态表已更新；八个模块均为已完成 |
| legacy 清理 | ☐ | — | — | — | |

## 7. 已定决策

1. **AI 编排按区域所有权切**：中间区域本身归配置与连接，AI 产出布局的协议归对话与 AI；块词汇表只维护一份。
2. **测试与验收独立在 `docs/testing/`**，不纳入模块；执行记录类文档进 legacy 后删除。
3. **旧 UI 方案全部进 legacy**（`ui-redesign-spec.md`、`ui-redesign-proposal.md`、`ui-refresh-plan.md`），新文档以代码 + veyl-ui skill 为准。
4. **代码注释引用要迁**：按模块最后做，只改相关文件，不覆盖他人未提交改动；新引用用「路径 + 小节标题」。
5. **server-agent / node-agent-mcp / claurst-mcp-integration 归我的服务器**，节点模块只写客户端侧诊断流程。
6. **agent 是独立实体**：`agent/docs` 的设计内容全部并入我的服务器模块，评审记录进 legacy，真机清单进 testing。
7. **客户端独立成第八个模块**：`client/docs` 两份并入 `design/client-apps/`，与桌面端模块的交叉点在移动端导出。

## 8. P2 发现的问题

1. **工具面（已解决，2026-12-04）**：原实现注册 6 个内置文件/终端工具，与 `tools.md` §0 冲突。决定收敛为只读：保留 `Read` / `Glob` / `Grep`，移除 `Edit` / `Write` / `Bash`；外层加路径白名单（内容文档、override、应用/代理日志，越界返回 `path_not_allowed`），权限处理器按真实路径做结果级校验以挡住符号链接遍历；helper / sing-box 日志不开放，诊断走 `RuntimeLogs`。契约升到 `3.62.0`（§0.1），四处版本号已同步。
2. **agent 真机验收**：systemd、二进制下载与控制面联调尚未在真实 Ubuntu 上验收；我的服务器模块文档保留了 `<!-- 待核对 -->`，P4 前统一进行。
3. **平台模块发现的契约不一致（待架构师）**：① `commands.md` §7.10 说 Windows 随包运行时用 Authenticode 验签，代码按 `VEYL_RUNTIME_SHA256` 哈希；② `commands.md` §7.37 只写 dev-channel 连 dev，实际 debug 构建也连 dev；③ `tun-backend.md` 头部「Windows 真机待验收」是否已过期。
4. **待核对**：运行时清单域名 `updates.veyl.app` 的归属与可用性；Windows 当前没有系统 DNS 接管是否为待补缺口；`docs/testing/i18n-regression.md` 设置页仍写 4 个 tab（当前 3 个）。
5. **发布脚本限制**：首个版本只发 DMG 时不能直接用 `release.sh --upload`（脚本固定要求 4 个更新资产），发布前单独处理。
6. **契约检查漂移（已解决，2026-12-04）**：Windows 后台服务三条命令（`tun_service_status` / `install_tun_service` / `os_platform`）早已实现并注册，但不在 `commands.md` §2、`tun_service.rs` 也不在检查器的命令文件表；把它补进契约 §2 第 136–138 行与 §7.43，`commands.md` 升到 `2.118.0`，检查器纳入该文件。`helper-guide-requested` / `helper-guide-settled` 由 App 消费，chatStore 的 switch 补两条无副作用 case。
7. **pc 删除正在使用的配置不会断开（待产品定）**：移动端删除当前配置会先断开隧道，pc 只清本机副本与密钥，运行中的隧道继续到用户手动断开。客户端模块文档按现状记录；是否统一需要产品拍板。
8. **P3 未覆盖的旧引用（归口其它会话）**：`cloudflare/`（control-plane 与 admin 的注释指向旧设计）、`agent/src/*.rs`（指向 `agent/docs` 与旧 traffic-billing）、`client/docs` 源文档自身的上游引用、`client/pc/docs/review-2026-12-02.md` 的记录性引用。主仓与三端客户端的代码 / README 已无死引用；`.claude/skills/veyl-ui/SKILL.md` 已按两个 destination 与紧凑舞台整份重写（2026-12-04）。

## 9. P4 校验记录（2026-12-04）

**范围**：`docs/`（不含 `legacy/`）、根 README、`client/` 与 `agent/` README、契约、代码注释中的文档引用。

1. **Markdown 链接**：120 个 md，模块文档与根文档全部可达。例外：
   - `client/iOS/.../.build/checkouts/swift-rs/README.md` 的 `TODO` 是第三方构建缓存，不属仓库文档；
   - `docs/contracts/tun-backend.md` 头部 4 个上游链接指向已归档文档（契约冻结，待架构师决定是否只改引用）。
2. **代码引用**：主仓、`crates/`、`client/pc`、`agent/README` 已无死引用（`03ffc5f5`）；veyl-ui skill 已重写（`f7964740`）。仍指向旧设计的见 §8.8。
3. **契约版本**：`commands.md` 2.118.0 / `tools.md` 3.62.0 / `events.md` 2.32.0 / `runtime.md` 2.8.0 / `tun-backend.md` 1.9.1 / `routing.md` 1.5.0；模块文档引用与环境一致；代码常量 `tools::envelope` 3.62.0、`runtime` 2.8.0、`events` 2.32.0 与契约一致；`contracts.sh` 通过。`data-model.md` 头部旧版本引用已同步。
4. **章节号**：模块文档只对契约用 §；修 1 处内部 §（`nodes/flows.md`「停机与墓碑」）与 1 处错误契约号（`node_forget` §7.44 → §7.20）。脚本核对：模块文档引用的每个 § 都在契约里有对应标题。
5. **根文档**：`data-model` / `v2-plan` / `review-checklist` / `status` / `user-segments` 的旧引用改为模块文档；`requirements` / `implementation-plan` / `test-plan` 顶部加历史草案说明；`acceptance-*`、`real-device-walkthrough` 作为执行记录保留原样。
6. **测试手册**：`i18n-regression.md` 的设置页清单改为三个 tab；`e2e-acceptance.md` 第 8 章（四 tab 设置改版）标为历史章节。
7. **Android 部分验收（2026-12-04）**：A1-7 / A1-8 主路径真机走查记录已落盘（`e999ad1c`，`client/docs/android-plan.md` §10）；客户端文档改为「主路径已走查，边界项与出口 IP 变化待验，未发版」。
8. **未解决（需决策或外部条件）**：
   - `commands.md` §7.10 说 Windows 随包运行时用 Authenticode 验签，实现是 `VEYL_RUNTIME_SHA256` 构建期哈希（`runtime/signature.rs` 明写「尚未接入 Authenticode」）；契约与实现不一致，待架构师。
   - 端点说明写 dev-channel 构建连 dev、运行时不接受环境变量；实际 debug 构建也连 dev，且 debug 下 `VEYL_CONTROL_PLANE_ENV=production` 可覆盖。待契约同步。
   - `tun-backend.md` 头部「Windows 真机待验收」：仓库内没有 Windows 真机验收记录，暂不改。
   - `updates.veyl.app` 的归属与可用性未核实（运行时升级非主路径）。
   - Windows 没有系统 DNS 接管是否为待补缺口，待平台负责人确认。
   - agent 真机验收仍未进行（§8.2）。
   - `release.sh` 固定要求 5 个资产，首版 DMG-only 不能直接用 `--upload`（§8.5）。
