# Legacy 文档分级索引

> P1.5 分级结果。旧文档共 **154 份 .md** 已全部判定：
> **88 份现行**、**31 份被取代（仍可作素材）**、**7 份未实现（不并入模块）**、**27 份作废（已移入 `obsolete/`）**；
> 另有 **1 份**（`i18n-regression.md`）归入 `docs/testing/`。
> （现行里含原型说明 `design/prototype/README.md` 1 份，归在「原型与截图」组，不单列模块表。）
>
> - 「现行」与「被取代」留在 `legacy/design/`、`legacy/root/`、`legacy/agent/`，供 P2 写模块文档时只读。
> - 「作废」在 `legacy/obsolete/`，**只做考古，不要照着实现**。
> - 事实来源始终是代码与 `docs/contracts/`；本索引只解决「旧文档里哪些还能用、用到哪」。

---

## 一、对话与 AI（`design/ai-chat/`）

| 文件 | 类型 | 状态 | 合并目标 |
|---|---|---|---|
| `design/ai-first-product.md` | 需求素材 | 被取代 | `ai-chat/requirements.md`「AI 入口与界面」 |
| `design/ai-optional.md` | 需求素材 | 现行 | `ai-chat/requirements.md`「AI 可选与统一入口」 |
| `design/ai-layout.md` | 设计素材 | 现行 | `ai-chat/design.md`「编排协议：传输、流式过滤、校验」 |
| `design/ai-prompt-loading.md` | 设计素材 | 现行 | `ai-chat/design.md`「提示词加载与会话」 |
| `design/ai-docs-management.md` | 设计素材 | 被取代 | `ai-chat/design.md`「内容文档」；工具面以 `contracts/tools.md` 为准 |
| `design/ai-tools-inventory.md` | 决策记录 | 被取代 | `ai-chat/design.md`「工具清单」；以 2026-11-29 版为准 |
| `design/ai-tools-inventory-2026-11-29.md` | 决策记录 | 现行 | `ai-chat/design.md`「工具清单」 |
| `design/ai-tools-decisions.md` | 决策记录 | 现行 | `ai-chat/design.md`「工具取舍」 |
| `design/ai-tools-group5-gaps.md` | 决策记录 | 现行 | `ai-chat/design.md`「工具缺口」 |
| `design/ai-tools-boundary-audit.md` | 评审记录 | 被取代 | `ai-chat/design.md`「工具边界」 |
| `design/assistant-empty-state.md` | 设计素材 | 现行 | `ai-chat/flows.md`「空态」 |
| `design/tool-display.md` | 设计素材 | 现行 | `ai-chat/design.md`「工具过程展示」 |
| `root/multi-provider.md` | 设计素材 | 现行 | `ai-chat/design.md`「BYOK / 多 Provider」 |
| `root/prompt-design.md` | 设计素材 | 现行 | `ai-chat/design.md`「系统提示词」 |
| `design/helper-guide-tool-wait.md` | 设计素材 | 现行 | `ai-chat/flows.md`「AI 切 Tun 授权闭环」（交叉 platform-runtime） |

## 二、配置与连接（`design/config-connection/`）

| 文件 | 类型 | 状态 | 合并目标 |
|---|---|---|---|
| `root/center-panel.md` | 设计素材 | 现行 | `config-connection/design.md`「中间区骨架与块词汇表」 |
| `root/configs-and-nav.md` | 设计素材 | 被取代 | 配置列表/导航未落地；当前为全局单配置 |
| `root/config-execution.md` | 设计素材 | 现行 | `config-connection/flows.md`「确认后执行」 |
| `root/middle-area-local-rules.md` | 设计素材 | 被取代 | 块规格未落地；当前为固定骨架 + `action_card` |
| `root/user-flows.md` | 需求素材 | 被取代 | `config-connection/flows.md`「首次启动与主流程」 |
| `design/create-config.md` | 设计素材 | 被取代 | 已被 `simplified-config-create.md` 取代；新建配置向导未落地 |
| `design/simplified-config-create.md` | 设计素材 | 未实现 | —（新建配置向导未落地；配置由加节点懒创建） |
| `design/simplified-config-create-ui.md` | 设计素材 | 未实现 | —（同上） |
| `design/config-switch.md` | 设计素材 | 未实现 | —（无配置切换入口；全局单配置） |
| `design/global-config-merge.md` | 设计素材 | 现行 | `config-connection/design.md`「单配置收敛」 |
| `design/rail-mode-distinction.md` | 设计素材 | 未实现 | —（无配置左栏与接管方式标记） |
| `design/connection-transition.md` | 设计素材 | 现行 | `config-connection/design.md`「连接状态机」 |
| `design/connection-stage-probe.md` | 设计素材 | 现行 | `config-connection/flows.md`「手动测速」 |
| `design/connection-repair-actions.md` | 设计素材 | 被取代 | `config-connection/flows.md`「测不通的动作」；`node-diagnosis-flow.md` 已宣布该方案作废 |
| `design/connected-no-traffic.md` | 设计素材 | 现行 | `config-connection/design.md`「已连接无流量」 |
| `design/dns-fallback-notice.md` | 设计素材 | 现行 | `config-connection/flows.md`「DNS 降级提示」 |
| `design/stage-empty-logged-out.md` | 设计素材 | 被取代 | `config-connection/design.md`「未登录空态」 |
| `design/stage-quick-toggles.md` | 设计素材 | 现行 | `config-connection/design.md`「快速切换」 |
| `design/port-stability.md` | 设计素材 | 现行 | `config-connection/design.md`「本地代理端口」 |
| `design/network-force-reset.md` | 设计素材 | 现行 | `config-connection/flows.md`「强制重置网络」 |
| `design/quit-dialog.md` | 设计素材 | 现行 | `config-connection/design.md`「退出确认」 |
| `design/proxy-crash-cleanup.md` | 设计素材 | 现行 | `config-connection/design.md`「异常退出还原代理」 |

## 三、节点（`design/nodes/`）

| 文件 | 类型 | 状态 | 合并目标 |
|---|---|---|---|
| `design/node-list.md` | 设计素材 | 被取代 | `nodes/design.md`「节点列表与测速」（第一代） |
| `design/node-list-visual.md` | 设计素材 | 被取代 | `nodes/design.md`「列表视觉与测速表现」 |
| `design/node-list-grouping.md` | 设计素材 | 现行 | `nodes/design.md`「按来源分组」 |
| `design/node-actions-ui.md` | 设计素材 | 被取代 | 当前为智能诊断 / 问 AI；无同步 / 智能修复动作 |
| `design/node-card-sources.md` | 需求素材 | 现行 | `nodes/requirements.md`「试用与自建同池」 |
| `design/node-import-ui.md` | 设计素材 | 现行 | `nodes/flows.md`「导入节点」 |
| `design/node-edit.md` | 设计素材 | 现行 | `nodes/flows.md`「编辑节点」 |
| `design/node-remove.md` | 设计素材 | 现行 | `nodes/flows.md`「移除节点」 |
| `design/node-refresh-unified.md` | 设计素材 | 现行 | `nodes/design.md`「统一刷新调度」 |
| `design/node-rotation-and-sync.md` | 设计素材 | 被取代 | `nodes/design.md`「可恢复性与轮换」（仅 §3 定稿） |
| `design/node-diagnosis-flow.md` | 设计素材 | 现行 | `nodes/flows.md`「诊断与自救」 |
| `design/node-diagnosis-by-source.md` | 设计素材 | 现行 | `nodes/flows.md`「按来源分流诊断」 |
| `design/remote-groups.md` | 设计素材 | 未实现 | —（无节点组 destination 与相关命令） |
| `design/remote-groups-ui.md` | 设计素材 | 未实现 | —（同上） |
| `design/free-node-sources.md` | 需求素材 | 现行 | `nodes/requirements.md`「免费节点来源」 |
| `design/seed-publishing.md` | 设计素材 | 现行 | `nodes/design.md`「种子发布」 |
| `design/seed-refresh.md` | 设计素材 | 被取代 | 无独立入口，随统一刷新 |
| `design/trial-seed-expiry.md` | 设计素材 | 现行 | `nodes/design.md`「试用过期」 |
| `design/subscription-and-node-refresh-plan.md` | 设计素材 | 被取代 | `nodes/design.md`「订阅与节点更新」 |
| `root/shadowsocks.md` | 设计素材 | 被取代 | `nodes/design.md`「Shadowsocks 支持」（未落地） |

## 四、我的服务器（`design/my-servers/`）

| 文件 | 类型 | 状态 | 合并目标 |
|---|---|---|---|
| `design/my-servers.md` | 设计素材 | 现行 | `my-servers/design.md`「买机与服务器主体」 |
| `design/my-servers-rail-entry.md` | 设计素材 | 现行 | `my-servers/flows.md`「左栏新建入口」 |
| `design/servers-list-detail.md` | 设计素材 | 现行 | `my-servers/design.md`「列表 + 详情」 |
| `design/servers-trial-hint.md` | 设计素材 | 现行 | `my-servers/design.md`「免费节点只读说明」 |
| `design/my-server-detail-layout.md` | 设计素材 | 现行 | `my-servers/design.md`「详情页分区」 |
| `design/my-server-detail-states.md` | 设计素材 | 现行 | `my-servers/design.md`「详情页状态区」 |
| `design/my-server-events.md` | 设计素材 | 被取代 | 创建时间线界面已下线，命令保留 |
| `design/server-wizard.md` | 设计素材 | 现行 | `my-servers/design.md`「新建向导」 |
| `design/byo-digitalocean.md` | 设计素材 | 未实现 | —（无 BYO 实现） |
| `design/provisioning-lockout.md` | 设计素材 | 现行 | `my-servers/design.md`「创建中禁止销毁」 |
| `design/provider-gone.md` | 设计素材 | 现行 | `my-servers/design.md`「机器被删后的停机」 |
| `design/shared-firewall.md` | 设计素材 | 现行 | `my-servers/design.md`「共享防火墙」 |
| `design/mobile-export.md` | 需求素材 | 现行 | `my-servers/requirements.md`「移动端导出」 |
| `design/mobile-export-ui.md` | 设计素材 | 现行 | `my-servers/design.md`「导出页面（v8）」 |
| `design/mobile-export-technical.md` | 设计素材 | 现行 | `my-servers/design.md`「导出技术设计」 |
| `design/server-agent.md` | 设计素材 | 现行 | `my-servers/design.md`「目标机 agent」 |
| `design/node-agent-mcp.md` | 设计素材 | 现行 | `my-servers/design.md`「agent / MCP 自救」 |
| `design/claurst-mcp-integration.md` | 设计素材 | 现行 | `my-servers/design.md`「MCP 接入」 |
| `design/admin-console.md` | 设计素材 | 被取代 | 草案，以实现为准 |
| `design/agent-signing-contract.md` | 契约/设计 | 现行 | `my-servers/design.md`「agent 签发」 |
| `design/ops-platform-rollout.md` | 设计素材 | 现行 | `my-servers/design.md`「运维平台与根证书」（文档头部状态已过期，以代码为准） |
| `agent/agent-modules.md` | 设计素材 | 现行 | `my-servers/design.md`「agent 职责地图」 |
| `agent/agent-health.md` | 设计素材 | 现行 | `my-servers/design.md`「agent 健康」 |
| `agent/certificates.md` | 设计素材 | 现行 | `my-servers/design.md`「证书体系」（文档头部状态已过期，以代码为准） |
| `agent/traffic-metering.md` | 设计素材 | 现行 | `my-servers/design.md`「流量计量」 |
| `agent/agent-metering-failures.md` | 决策记录 | 现行 | `my-servers/design.md`「计量失败」 |

## 五、账户与支付（`design/account-payment/`）

| 文件 | 类型 | 状态 | 合并目标 |
|---|---|---|---|
| `design/account-billing-ui.md` | 设计素材 | 现行 | `account-payment/design.md`「账户入口与账单」 |
| `design/login-and-payment.md` | 需求/设计素材 | 现行 | `account-payment/design.md`「登录与支付」（文档头部状态已过期，以代码为准） |
| `design/software-subscription.md` | 设计素材 | 被取代 | `account-payment/design.md`「订阅模型」 |
| `design/subscriptions-1a-contract.md` | 决策记录 | 被取代 | `account-payment/design.md`「订阅契约」；已并入 `contracts/` |
| `design/payment-facts.md` | 决策记录 | 被取代 | —（Dodo 历史，Stripe 已取代） |
| `design/payment-tiers.md` | 设计素材 | 现行 | `account-payment/design.md`「充值档位」 |
| `design/stripe-migration.md` | 决策记录 | 现行 | `account-payment/design.md`「Dodo → Stripe」 |
| `design/stripe-launch-runbook.md` | 执行手册 | 现行 | `account-payment/design.md`「Stripe 上线」 |
| `design/us-entity-payment-setup.md` | 决策记录 | 现行 | `account-payment/design.md`「美国主体与收款」 |
| `design/traffic-billing.md` | 设计素材 | 现行 | `account-payment/design.md`「流量额度与计费」（文档头部「App 侧未接」已过期，以代码为准） |
| `design/billing-notes.md` | 决策记录 | 被取代 | `account-payment/design.md`「计费结论」；草稿 |
| `design/wallet-refresh.md` | 设计素材 | 现行 | `account-payment/flows.md`「余额刷新」（文档头部状态已过期，以代码为准） |
| `design/referral-rewards.md` | 设计素材 | 现行 | `account-payment/design.md`「推荐奖励」（文档头部状态已过期，以代码为准） |
| `design/referral-binding-window.md` | 设计素材 | 现行 | `account-payment/flows.md`「邀请码对话框」（文档头部状态已过期，以代码为准） |
| `root/dodo-compliance-request.md` | 决策记录 | 被取代 | `account-payment/design.md`「支付主体历史」 |

## 六、设置（`design/settings/`）

| 文件 | 类型 | 状态 | 合并目标 |
|---|---|---|---|
| `design/settings-ia.md` | 设计素材 | 被取代 | `settings/design.md`「设置 IA」；以 2026-11-16 覆盖为准 |
| `design/settings-advanced.md` | 设计素材 | 现行 | `settings/design.md`「高级设置」 |
| `design/settings-connection.md` | 设计素材 | 现行 | `settings/design.md`「连接设置」 |

## 七、平台与运行时（`design/platform-runtime/`）

| 文件 | 类型 | 状态 | 合并目标 |
|---|---|---|---|
| `root/tun-mode.md` | 设计素材 | 现行 | `platform-runtime/design.md`「TUN 模式」 |
| `root/tun-privilege.md` | 设计素材 | 现行 | `platform-runtime/design.md`「特权通道」 |
| `root/tun-architecture-decision.md` | 决策记录 | 被取代 | `platform-runtime/design.md`「提权选型」 |
| `root/tun-alternatives-macos.md` | 决策记录 | 被取代 | `platform-runtime/design.md`「macOS 两条路」 |
| `root/tun-diagnostics.md` | 设计/诊断素材 | 现行 | `platform-runtime/flows.md`「TUN 诊断」 |
| `root/tun-windows-notes.md` | 调研素材 | 现行 | `platform-runtime/design.md`「Windows 调研」 |
| `root/windows-tun.md` | 设计素材 | 现行 | `platform-runtime/design.md`「Windows TUN」 |
| `root/windows-channel-auth-hash.md` | 设计素材 | 现行 | `platform-runtime/design.md`「Windows 通道鉴权」 |
| `design/tun-dns-forwarder.md` | 设计素材 | 现行 | `platform-runtime/design.md`「DNS 转发器」 |
| `design/helper-update.md` | 设计素材 | 现行 | `platform-runtime/design.md`「helper 更新」 |
| `design/helper-permission-flow.md` | 设计素材 | 现行 | `platform-runtime/design.md`「helper 权限」 |
| `design/proxy-guard-smappservice.md` | 设计素材 | 现行 | `platform-runtime/design.md`「代理看门狗」 |
| `design/app-auto-update.md` | 设计素材 | 现行 | `platform-runtime/design.md`「App 自动升级」 |
| `root/upgrade.md` | 设计素材 | 现行 | `platform-runtime/design.md`「升级方案」 |
| `design/i18n.md` | 设计素材 | 现行 | `platform-runtime/design.md`「中英切换」 |
| `root/build-and-release.md` | 设计素材 | 现行 | `platform-runtime/design.md`「构建与发布」 |
| `design/environments.md` | 设计素材 | 现行 | `platform-runtime/design.md`「dev / prod 环境」 |
| `design/ai-upgrade.md` | 设计素材 | 现行 | `platform-runtime/design.md`「运行时升级」（交叉 ai-chat） |

## 八、客户端（`design/client-apps/`）

旧 `docs/` 里没有客户端文档；`client/docs/` 由另一个会话持有，P2 再协调迁移。

## 九、跨模块 / 根

| 文件 | 类型 | 状态 | 合并目标 |
|---|---|---|---|
| `design/issue-report.md` | 设计素材 | 现行 | 根 `issue-management.md`「用户上报」 |
| `design/issue-report-api.md` | 设计素材 | 现行 | 根 `issue-management.md`「问题墙 API」 |
| `root/phase-1-requirements.md` | 需求素材 | 被取代 | 跨模块：对照 `requirements.md` / `architecture.md` 的后端条目 |
| `root/phase-1-technical-design.md` | 设计素材 | 被取代 | 跨模块：进程边界与运行时设计 |
| `root/phase-1-5-requirements.md` | 需求素材 | 被取代 | 跨模块：常驻、引导、自诊断 |
| `root/phase-1-5-technical-design.md` | 设计素材 | 被取代 | 跨模块：常驻、退出、节点切换 |

## 十、原型与截图（按组使用）

| 位置 | 内容 | 用途 |
|---|---|---|
| `design/prototype/` | 主界面重塑原型：账号面、诊断、首启 AI、免费节点、新建节点、服务器、设置、流量、试用过期等 HTML + `screenshots/` | 视觉对照；与代码冲突时以代码与 `veyl-ui` skill 为准 |
| `design/prototype/README.md` | 原型说明 | 同上 |
| `design/runtime-upgrade/screenshots/` | 运行时升级界面截图 | `platform-runtime` 视觉参考 |

## 十一、作废与考古（`legacy/obsolete/`）

> 只用于追溯「为什么当时不这么做」，不要照着实现。

| 文件 | 作废原因 |
|---|---|
| `obsolete/design/ai-relay.md` | 已否决（2026-11-16）：不做 AI 中转 |
| `obsolete/design/account-menu.md` | 2026-11-26 起废弃：头像浮层已删除 |
| `obsolete/design/stripe-account-switch.md` | 已废弃（2026-12-03）：不再做双账户切换 |
| `obsolete/design/tun-dns-pf.md` | 方案作废：pf route-to 被真机否定 |
| `obsolete/design/tun-quic-reject.md` | 不采纳，曾实现后回滚 |
| `obsolete/design/ui-redesign-proposal.md` | 存档：布局方向已被后续界面取代 |
| `obsolete/design/ui-refresh-plan.md` | 存档：两套设计并存期的过渡方案 |
| `obsolete/design/stage-pages-review.md` | 页面评审记录 |
| `obsolete/design/node-agent-review.md` | 交叉评审记录 |
| `obsolete/design/node-agent-seam-review.md` | 接缝评审记录 |
| `obsolete/design/settings-review.md` | 设置界面审查记录 |
| `obsolete/design/singbox-upgrade-task.md` | 已完成的执行任务 |
| `obsolete/design/account-surface-task.md` | 已实现的任务书；现状以代码与账户界面为准 |
| `obsolete/root/ui-redesign-spec.md` | 本文已作废，不要照它实现 |
| `obsolete/root/review-tun-privilege.md` | 特权通道安全评审记录 |
| `obsolete/root/tun-test-readiness.md` | TUN 测试就绪报告（执行记录） |
| `obsolete/root/tun-privilege-implementation-plan.md` | 实施计划已完成；架构判断见 `tun-architecture-decision.md` / `tun-privilege.md` |
| `obsolete/root/windows-handover.md` | Windows 交接记录 |
| `obsolete/root/windows-tun-w0-w2-handover.md` | Windows TUN W0–W2 交接与验证记录 |
| `obsolete/root/windows-tun-w3-handover.md` | Windows TUN W3 交接与验证记录 |
| `obsolete/agent/reviews/cert-renewal-review.md` | 证书续期评审与测试计划 |
| `obsolete/agent/reviews/desired-state-review.md` | 期望状态评审结论 |
| `obsolete/agent/reviews/enroll-identity-review.md` | 入网与身份评审结论 |
| `obsolete/agent/reviews/observability-selfhealing-review.md` | 观测与自愈评审结论 |
| `obsolete/agent/reviews/port-service-review.md` | 端口服务评审结论 |
| `obsolete/agent/reviews/rotation-review.md` | 轮换评审结论 |
| `obsolete/agent/reviews/singbox-lifecycle-review.md` | sing-box 生命周期评审结论 |

---

## 判定口径与保留的边界情况

- 只有**文档自身或任务文档明确**写了「作废 / 已否决 / 不采纳 / 存档 / 已被取代」，或**纯评审、执行、交接记录**，才移入 `obsolete/`。
- 正文里局部的「作废」字样（例如某个旧章节、某个 API 字段）不算整份作废，仍保留为素材。
- 以下是**保留但标「被取代」**的边界情况，P2 写作时按代码补正：
  - `phase-1-*`、`phase-1-5-*`：自身标「存档」，但后端与进程边界素材仍有价值；
  - `design/connection-repair-actions.md`：被 `node-diagnosis-flow.md` 宣布作废，保留作素材；
  - `design/ai-tools-boundary-audit.md`：审计记录，但工具边界结论仍可用；
  - `design/subscriptions-1a-contract.md`：已并入契约，保留作追溯。
- `design/i18n-regression.md` 已按测试手册归入 `docs/testing/`，不再算模块素材。
- 标「未实现」的文档描述的功能在当前代码中不存在（节点组、配置列表/切换、新建配置向导、左栏接管标记），不并入模块，只作历史参考。
- 标「被取代」但部分未落地的：`middle-area-local-rules.md`、`node-actions-ui.md`、`seed-refresh.md`、`admin-console.md`，P2 按代码补正。
