# 文档索引

> 文档按**功能模块**组织。每个模块目录最终只有三份常驻文档：
> `requirements.md`（要什么）、`design.md`（怎么做）、`flows.md`（用户怎么走）。
> 模块目录目前只有「配置与连接」写好了三份文档并作为模板；其余模块在 P2 按同一结构逐模块重写。
> 本次重组的进度与范围见 [docs-reorg-task.md](docs-reorg-task.md)。

---

## 模块文档

| 模块 | 目录 | 覆盖范围 | 状态 |
|---|---|---|---|
| 对话与 AI | `design/ai-chat/` | 右栏对话、AI 工具、提示词与内容文档、BYOK / 多 Provider、AI 编排协议 | P2 待重写 |
| 配置与连接 | `design/config-connection/` | 全局单配置与连接舞台、Proxy / Tun 状态机、流量范围、节点切换与测速、中间控制台与块词汇表 | 已完成，模板已确认 |
| 节点 | `design/nodes/` | 客户端视角的节点池与来源分组、导入/编辑/移除、测速、刷新、诊断入口 | P2 待重写 |
| 我的服务器 | `design/my-servers/` | 买机向导、服务器列表/详情、DO 自带账号、生命周期与销毁、移动端导出、目标机 agent | P2 待重写 |
| 账户与支付 | `design/account-payment/` | 登录、余额与订阅、Stripe、流量计费、账单 | P2 待重写 |
| 设置 | `design/settings/` | 设置信息架构、连接设置、高级设置 | P2 待重写 |
| 平台与运行时 | `design/platform-runtime/` | TUN（macOS / Windows）、特权助手、自动升级、i18n、构建发布、运维平台 | P2 待重写 |
| 客户端 | `design/client-apps/` | pc / Android / iOS 三端：订阅导入、远程配置、连接；与桌面端的边界与分发 | P2 待重写 |

**边界约定**：中间控制台按区域所有权切——区域本身、块词汇表、兜底渲染归「配置与连接」；AI 如何产出布局归「对话与 AI」。块词汇表只维护一份。

## 全局文档（根目录）

| 文档 | 讲什么 |
|---|---|
| [architecture.md](architecture.md) | 全局架构与进程边界 |
| [data-model.md](data-model.md) | 数据模型 |
| [requirements.md](requirements.md) | 全局需求入口 |
| [user-segments.md](user-segments.md) | 用户分层与判断基准 |
| [capabilities.md](capabilities.md) | 能力清单与分类（AI 提示词的同源依据） |
| [status.md](status.md) | 当前工作进展 |
| [implementation-plan.md](implementation-plan.md) | 实现规划与里程碑 |
| [v2-plan.md](v2-plan.md) | 推迟到 V2 的功能与约束 |
| [issue-management.md](issue-management.md) | 问题管理模块 |
| [provider-integration.md](provider-integration.md) | 第三方服务商接入 |
| [free-airport-assessment.md](free-airport-assessment.md) | 免费机场接入评估 |
| [review-checklist.md](review-checklist.md) | 提交前的验收门禁 |

## 契约

`docs/contracts/` 是已冻结的接口契约：命令、事件、工具、运行时、分流、目录、TUN 后端。它们与代码里的 `contract_version` 常量、`scripts/test/contracts.sh` 绑定。**不要为了适配实现去改契约**；契约需要变更时先报架构师。

## 测试与验收

| 位置 | 内容 |
|---|---|
| `docs/testing/` | 真机验收手册（登录支付、免费节点、TUN、agent 真机清单等） |
| `docs/test-cases/` | 分模块测试用例与执行记录 |
| [test-plan.md](test-plan.md) | P1 测试计划 |
| [acceptance-p1.md](acceptance-p1.md) | P1 验收用例 |
| [acceptance-p1-report.md](acceptance-p1-report.md) | P1 验收执行记录 |
| [acceptance-ui-refactor.md](acceptance-ui-refactor.md) | UI 重构真机验收手册 |
| [real-device-walkthrough.md](real-device-walkthrough.md) | macOS 系统代理真机走查 |
| [smoke-p1-macos.md](smoke-p1-macos.md) | P1 macOS 集成冒烟报告 |

## 旧文档（legacy）

原 `docs/design/` 全部文档、根目录的任务书与旧设计文档、`agent/docs/` 的设计与评审记录，已整体移到 `docs/legacy/`：

- `legacy/design/` — 原设计文档与原型（含 `prototype/`、`runtime-upgrade/`）
- `legacy/root/` — 原根目录的阶段性设计、任务书、交接文档
- `legacy/agent/` — agent 设计素材；`legacy/agent/reviews/` 为评审记录

**这些只用于考古，不要照着实现。** 事实来源是代码和 `contracts/`；模块文档落地后 legacy 会统一清理。

## 任务文档

[docs-reorg-task.md](docs-reorg-task.md) — 本次文档重组的模块切分、归属、阶段与进度；全部完成并清理 legacy 后删除。
