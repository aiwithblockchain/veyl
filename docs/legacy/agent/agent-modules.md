# Agent 职责地图（本轮优化入口）

> 日期：2026-12-01
> 用途：把 agent 的全部职责按模块列清楚，作为本轮优化的清单与评审边界。
> 相关：`docs/design/node-agent-mcp.md`（控制面契约）、`agent/docs/traffic-metering.md`（计量）、`agent/docs/agent-health.md`（健康表）、`agent/docs/certificates.md`（证书）、`agent/docs/agent-metering-failures.md`（失败语义）

---

## 1. 职责表

| # | 模块 | 负责什么 | 代码 | 外部可见信号 |
|---|---|---|---|---|
| 1 | **入网与身份** | 用 enrollment token 换长期 `server_token`；`state.json` 原子落盘（0600）；丢状态后重入网（已激活机器不因过期销毁，重入网要求 `CF-Connecting-IP` 与 `servers.ip` 一致）；每次重入网换发新 token、旧的立即失效；403/404/409 一轮快重试后改 10 分钟长退避 | `agent.rs`、`state.rs`、`control.rs` | 控制面 `enroll.ok` / `agent.re_enrolled` 审计；健康键 `identity_read` / `identity_write` / `enroll` / `agent_auth` |
| 2 | **期望状态** | 启动与升级时拉 desired-state（端口、密码、sing-box 版本与 sha256）；离线时用本地快照继续服务；版本/哈希不一致显式失败，不静默跑旧版 | `control.rs`、`state.rs`、`agent.rs` | 阶段上报 `installing/verifying/active/failed` |
| 3 | **计量** | 专用 nft 表 `veyl_meter` 统计出站字节；每 30 秒读一次；每 300 秒落盘；`seq` 去重；冷启动基线（宁可少算不重复算）；损坏状态文件隔离 | `traffic.rs` | 健康键 `nft_read`、`state_read` / `state_write`；计量层 `rebuilds` / `quarantines` |
| 4 | **上报** | 256 MB 或 30 分钟空闲窗口上报；`pending_attempt` 先落盘再发（响应丢失可原样重发）；处理 `deduped` 回执；阶段上报与失败日志摘要（最后 30 行） | `traffic.rs`、`control.rs` | 健康键 `report` / `traffic_deduped` / `agent_auth` |
| 5 | **证书** | 本地生成 ECDSA P-256 私钥与 CSR，**leaf 由控制面统一根签发**（CA 私钥永不下发）；到期前 30 天续期；SAN 覆盖当前 IP/Host；指纹与根证书上报控制面 | `cert.rs`、`identity.rs` | 面板「证书状态 / 到期」；控制面 `agent.cert.issued` 审计 |
| 6 | **端口服务** | `0.0.0.0:32100` TLS 监听；**每个请求（含 `initialize`）前置验 Ed25519 一次性票**；jti 重放集落盘；三个工具：`rotate_credentials`、`upgrade_singbox`、只读 `get_status`；监听端有连接上限与握手超时 | `server.rs`、`auth.rs` | 健康键 `jti_read` / `jti_write`；控制面 `agent.token_issued` 审计 |
| 7 | **sing-box 生命周期** | 下载并校验 sha256（200 MiB 上限）、写配置、`sing-box check`、写 systemd unit、启停、验活（本机监听 + 出站探测）、安装前在临时副本上预检 `version`（并 `check` 现有配置）、升级与失败回滚（保留 `.bak`） | `singbox.rs`、`host.rs`、`rotation.rs` | 健康键 `singbox_apply`；阶段 `verifying/active` |
| 8 | **轮换** | 在端口带 30000–30999 内选新端口、生成密码、应用并验活、向控制面确认；任何失败回滚旧配置；`rotated` 报告先冻结在盘上防丢 | `rotation.rs`、`state.rs` | 控制面 `server.rotated` 审计；健康键 `jti_write` |
| 9 | **观测与自愈** | 健康表 15 键（连续失败 / 累计失败 / 最近成功与失败）、`get_status` 实时快照、文件日志与轮转（写入与轮转共用 `logging` 行，两者都恢复才转绿）、敏感信息脱敏、SIGTERM 收尾落盘、状态文件等待上限 10 分钟（超时退出交给 systemd）、unit 启动限制（`StartLimitIntervalSec=300` / `StartLimitBurst=5`，只约束快速崩溃循环）、依赖 systemd `Restart=on-failure` | `health.rs`、`logging.rs`、`agent.rs` | 运维控制台与桌面 App 的「查看健康」；健康键 `logging` |

横切模块：

- `host.rs`：宿主适配层（nft / systemctl / 下载解包），让安装与轮换流程可单测。
- `config.rs`：配置文件（监听地址、端口、路径），dev 与生产同一二进制。
- `client.rs`：桌面侧 MCP 客户端（自签/统一根证书信任），只用于调试与 demo，**不参与线上运行**。

## 2. 不归 agent 管

- 计费、扣款、额度释放 → 控制面（`billing.ts` / `traffic_cycle.ts`）
- 云厂商防火墙与端口放行 → DO 共享防火墙
- 凭据加密封存 → 控制面 `CREDENTIAL_ENC_KEY`
- 端口分配的最终裁决 → 控制面（agent 只在轮换时带内自选并上报确认）
- 健康信息的展示方式与人话文案 → 运维控制台 / 桌面 App（见 `agent-health.md` §4 的字段语义）

## 3. 健康键与模块的对应

| 模块 | 健康键 |
|---|---|
| 入网与身份 | `identity_read`、`identity_write`、`enroll`、`agent_auth` |
| 期望状态 / 配置 | `singbox_apply` |
| 计量 | `nft_read`、`state_read`、`state_write` |
| 上报 | `report`、`traffic_deduped` |
| 端口服务 / 安全 | `jti_read`、`jti_write` |
| 观测 | `logging` |

## 4. 本轮工作安排（2026-12-01 对齐）

| 阶段 | 内容 | 产出 |
|---|---|---|
| 1（当前） | 模块 review：逐模块核对该有的统计是否已有，列缺口 | §5 的清单 |
| 2 | 按 review 结论补统计（agent 健康键/计数，必要时控制面补字段） | 新版本 agent + 契约变更（如有） |
| 3 | 重新设计面板：分组、文案、状态语义、呈现方式；两个展示端共用一张文案表 | `agent-health.md` 的展示模型 |
| 4 | 真机验收：正常 / 注意 / 异常三种剧本 | `agent/docs/real-machine-checklist.md`（九模块汇总） |

**最终效果（验收标准）**：运维打开面板，不读代码、不查日志，10 秒内能回答四个问题——这台机器还能用吗；哪一类工作在坏；坏了影响谁（用户可用性 / 计费 / 安全 / 恢复能力）；下一步该做什么。

## 5. 统计缺口（review 清单）

| 模块 | 已有统计 | 缺什么 | 建议优先级 |
|---|---|---|---|
| 入网与身份 | `identity_read` / `identity_write`、`enroll`、`agent_auth`；控制面 `enroll.ok` / `agent.re_enrolled` 审计 | 已覆盖：enroll/重入网的失败次数与最近错误、一轮内快速重试的计数、403/404/409 长退避 | 已完成（2026-12-01） |
| 期望状态 | `desired`（拉取失败/成功）、`singbox_apply`（含下载与 sha 校验、应用失败） | 同版本不同 sha 不检查属已知假设；运行期对账为设计选择 | 已完成（2026-12-01） |
| 计量 | `nft_read`、`state_read` / `state_write`、`rebuilds`、`quarantines`、`observed`、`pending_bytes`、`last_read_at` | 基本齐全；nft 表重建原因可选 | 低 |
| 上报 | `report`、`traffic_deduped`、`agent_auth`、`pending_bytes`、`last_ok_at` | 基本齐全 | 低 |
| 证书 | `cert_state`、`not_after`、`renewal_failures`（status 的 cert 块，不在健康表） | 纳入面板分组；续期最近错误；证书读取失败（`broken`）的显式统计 | 高 |
| 端口服务 | `jti_read` / `jti_write` | 连接数、TLS 握手失败、令牌拒绝次数、连接上限 shed 次数 | 中 |
| sing-box 生命周期 | `singbox_apply` | 已覆盖：下载/校验、安装前预检、`check`、应用、重启、验活、启动快路径收敛；解包目录已清理 | 已完成（2026-12-01） |
| 轮换 | `rotate`（失败/成功计数）；控制面 `server.rotated` 审计 | busy 拒绝与回滚次数可选 | 已完成（2026-12-01） |
| 观测与自愈 | `logging` | SIGTERM 收尾结果（成功/超时/丢批）、日志轮转失败细分 | 低 |
| 横切 | 无 | 节点时钟与控制面的偏差（影响所有时间判断） | 低 |

## 6. 展示方向（讨论中，待阶段 3 定稿）

- **分组按工作性质**，不按代码模块：启动初始化 / 身份与通行证 / 定时巡更 / 按需操作 / 常驻监听。
- **文案禁止内部术语**：不出现「重放集」「jti」「nft」「desired-state」这类词，一律换成人话（如「一次性通行证记录」「流量计数器」「期望配置」）。
- **每行固定结构**：人话名称 + 触发方式（启动一次 / 每 30 秒 / 每 30 分钟 / 按需）+ 状态 + 影响标签 + 一句话说明。
- **影响标签**：用户可用性 / 计费 / 安全 / 恢复能力 / 仅诊断——红色状态时先看它，决定先救用户还是先救账。
- **状态词**：正常 / 已恢复 / 失败 ×N / 尚未用到 / 已过期；「尚无成功记录」这种歧义表述不再出现。

