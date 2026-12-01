# 统一真机验收清单（agent 0.1.11）

> 日期：2026-12-01
> 状态：**待执行**。按 2026-12-01 决定，各模块不为单独发版验证；全部模块评审完成后，统一升级 agent、建节点、一次跑完本清单。
> 汇总自：`cert-renewal-review.md`、`enroll-identity-review.md`、`desired-state-review.md`、`rotation-review.md`、`port-service-review.md`、`singbox-lifecycle-review.md`、`observability-selfhealing-review.md`
> 版本：agent `0.1.10` → `0.1.11` 的版本号提升与构建**需用户明确命令**，本清单不代表已发版。

---

## 0. 执行前提（全部满足再开始）

- [ ] **迁移先于控制面**：目标环境已应用 `0021_servers_ipv6.sql`（`wrangler d1 migrations list` 确认），再部署控制面 worker。
- [ ] **运维公钥先于建机**：`OPS_TOKEN_PUBLIC_JWK` 已写入目标环境 secret。它只在 enroll / re-enroll 下发，`/desired-state` 不携带；已入网节点需重入网或重建才能获得运维票能力。
- [ ] **控制面先于 agent**：新版 agent 依赖 `/v1/agent/cert`；部署后**不允许回退**到没有该端点的控制面（已升级节点换不了证）。
- [ ] **桌面端新版就绪**：轮换 180 秒预算 + spawn 任务 + 消费 `pending_rotation`（桌面线交付）。
- [ ] **统一根证书已安装**：浏览器链路（B6/B7）之前装好，否则节点页直连必失败。
- [ ] **节点资源**：一台基线节点 A（成功路径）+ 一台一次性节点 B（破坏性演练）。只有一台时，阶段 D 放到最后，跑完即销毁。
- [ ] **带外通道**：节点需 root 时通过 DO console；节点已关闭 SSH。
- [ ] **基线已核对**（不重复跑）：2026-12-01 已实测轮换成功 3 次、跨 UTC 周期流量逐字节对齐、日费在北京 07:17 扣、跨月清零。

---

## 1. 阶段 A：发版与建机

| # | 检查 | 预期 | 来源 |
|---|---|---|---|
| A1 | 构建产物版本与签名 | `veyl-agent --version` 为 0.1.11；sha256 与发布记录一致 | 发版流程 |
| A2 | cloud-init 安装日志 | 无 `stage=` 失败；`/run/veyl-agent/ready` 在 60 秒内出现 | 入网 |
| A3 | 首次 enroll | 日志 `enrolled`；控制面有 `cert_not_after`；端口在 30000–30999 | 入网 |
| A4 | 证书 | `cert_state=current`，issuer 为统一根，`cert_not_after` 约两年后 | 证书 |
| A5 | 健康面板 | agent 版本 0.1.11、uptime 合理、15 个健康键（`enroll` 为入网模块后补）、未测量键显示「尚无成功记录」而非绿色 | 观测 |
| A6 | 桌面连接 | 测速成功、连接后出口 IP = 节点 IP | 建机基线 |
| A7 | 流量记账 | 本地产出与 `pending_bytes` 对齐；上报后控制面计数单调增长 | 计量/上报 |

## 2. 阶段 B：链路与只读入口

| # | 检查 | 预期 | 来源 |
|---|---|---|---|
| B1 | 桌面 rmcp 真实 TLS | 一次性票 + 统一根证书下 `initialize` / `tools/list` / `get_status` 全链路可用 | 端口服务 |
| B2 | 运维票只读 | Access 登录 → `/ticket` 签票 → `get_status` 可读，`upgrade_singbox` 被拒（工具越权） | 端口服务 |
| B3 | 浏览器直连 | 未装根时明确失败且有指引；装根后 `fetch(https://IP:32100/mcp)` 可用（含先导航过警告再 fetch 的路径） | 端口服务 |
| B4 | 配置来源 | 「配置来源」显示 `live`；断开控制面后重启显示 `snapshot` 且继续服务；两者都没有时显示 `none` 且不自启 sing-box | 期望状态 |
| B5 | 轮换成功 | 桌面更换端口/密码：端口变化、桌面不重启重连、控制面 `server.rotated` 审计、`pending_rotation` 先出现后清空 | 轮换 |
| B6 | 升级成功 | `upgrade_singbox` 真实替换二进制、重启、验活、版本上报更新；`singbox_apply` 绿 | sing-box |

## 3. 阶段 D：故障演练（破坏性，用节点 B）

### D1 证书

- [ ] **续期成功**：把 `leaf-meta.json` 的 `not_after` 改到 `now + 29d`，重启 agent。日志出现 `replaced the TLS leaf`；控制面到期日跳到两年后；指纹变化；桌面不重启重连。
- [ ] **续期失败**：让控制面不可达（`hosts` 指向 127.0.0.1 或出口 drop），再把 `not_after` 改到 `now + 29d` 并重启。旧叶继续服务、`renewal_failures` 增长、页面显示连续失败与最近错误；恢复可达后计数清零。
- 注意：改名 `ca-cert.pem` **不能**制造失败——`install_leaf` 会写回五件套，会自动恢复。

### D2 入网与身份

- [ ] **IPv6 出口重入网**：`curl -6/-4 https://<cp>/cdn-cgi/trace` 确认出口族；删除 `state.json` 后重启。预期重入网 200、token 换发、`cert_not_after` 与端口不变；若 403 记录 `origin=` / `family=` / `expected_v4|v6`。
- [ ] **隐私扩展风险**：确认出口源地址是否随隐私扩展变化；变化时本修复不生效（不比改动前差），记录实际行为。
- [ ] **装机失败上报**（可选）：让 cloud-init 在 ready 前失败，确认 `/v1/agent/fail` 上报并销毁，不重复消费 token。

### D3 期望状态

- [ ] **真实 409**：让 `server_token` 失效或服务器已销毁，节点重启后应回退快照继续服务，`desired` 键变红并保留原因。
- [ ] **真实 sha 失配**：控制面下发一个错误 sha，`singbox_apply` 变红，旧二进制不受影响。

### D4 轮换

- [ ] **验活失败回滚**：阻断出站探测（或本机监听不可达）后点轮换。配置回到旧端口、节点不断线、`rotate` 键变红带原因。
- [ ] **控制面拒绝**：构造 `port_out_of_band` / `port_taken`。回滚旧配置、节点不断线。
- [ ] **桌面超时**（桌面线）：预算 180 秒；超时后不自动重试，提示「可能仍在进行」。

### D5 sing-box 生命周期

- [ ] **错架构资产**：用另一架构 URL 配正确 sha。安装被预检拒绝，旧二进制字节不变、节点继续服务，`singbox_apply` 有 `install` 失败记录。
- [ ] **坏二进制自愈**：`chmod -x` 或截断现有二进制后执行 `upgrade_singbox`。备份不探测，新版本装上并 active，`installed` 为 `unknown`。
- [ ] **升级回滚**：放一个 sha 正确但启动即退出的 ELF。restart/verify 失败后恢复 `.bak`、重启并回到旧版本。
- [ ] **磁盘满**：在下载 / 解包 / 安装各阶段填满磁盘。错误进 `singbox_apply`，旧二进制未受影响。
- [ ] **systemd 时序**：冷启动时 sing-box 延迟 5 秒绑定端口，节点仍报 `active`、不发 `failed`。
- [ ] **真死节点**：让 sing-box 无法启动。约 30 秒内只发一次 `failed`，`get_status` 有 `startup:` 记录。

### D6 端口服务

- [ ] **槽位与拒绝**：构造 256 个「握手后静默」连接，确认 10 秒内被回收、`listener.shed_total` / `gate_rejections` 计数正确。
- [ ] **首请求超时**：TLS 完成后超过 10 秒才发首请求的连接被断开（弱网/冷启动时留意，属预期）。
- [ ] **时钟偏差**：节点时钟快/慢各 20 秒，合法票在容差内通过，过期票被拒且归因为 `expired`。

### D7 观测与自愈

- [ ] **正常停止**：`systemctl stop veyl-agent`，计量最终窗口落盘、`counter_last` 与冻结报告完整。
- [ ] **硬杀**：`kill -9` 后重启，最多丢一个 300 秒窗口，计数器补齐。
- [ ] **状态文件不可读**：`chmod 000 state.json` 后重启。单元 active、32100 不监听、无 ready；10 分钟后进程退出、systemd 重启并留 error；持续命中后单元 `failed`，console `systemctl reset-failed` 可再起。
- [ ] **快速崩溃循环**：startup panic 桩验证 300 秒内 5 次后单元 `failed`，记录 journal 增速。
- [ ] **磁盘满与轮转**：填满磁盘制造写失败；把 `agent.log.1` 换成非空目录制造轮换失败。两义分别记账、互不清账；两者都恢复后才转绿。
- [ ] **脱敏**：真实轮换后 grep 日志与 `get_status.last_error`，无密码、token、`agt_`/`enr_` 原文。
- [ ] **面板渲染**：重启后立刻打开健康页，零值行是「尚无成功记录」灰色；恢复后的行显示「正常 · X 前 / 曾失败」。
- [ ] **失败段语义**：连续写失败多行后 `count` 仍为 1、`last_failure_at` 持续前移、`last_error` 保留首条。
- [ ] **开发模式**：`log.file: null` 启动，确认健康页对 `logging` 的展示含义。
- [ ] **启动期 SIGTERM**：启动过程中发送 SIGTERM，进程按默认动作退出。

## 4. 阶段 E：收尾

- [ ] 恢复所有人为改动：`not_after`、`state.json`、`hosts`、权限、磁盘占用、`systemctl reset-failed`。
- [ ] 账目复核：余额、流水、流量计数与节点实际一致；演练期的失败上报没有造成误扣。
- [ ] 把每个条目的结果、日志摘录、发现问题回填到本文件与对应模块文档的「已验证」位置。
- [ ] 对外措辞：在真机完成前只说「代码完成，310 项测试全绿」，**不说「已验证可用」**。

---

## 5. 结果记录格式

| 编号 | 结果 | 证据（日志 / 截图 / 时间） | 备注 |
|---|---|---|---|
| A1 | 待执行 | | |
| … | | | |

## 6. 覆盖说明

- 本地已覆盖：agent 310 项测试、控制面 570 项测试（`update.test.ts` 2 条为既有失败，与本轮无关）。
- 只有真机能验证：systemd / cloud-init 生命周期、生产根私钥真签、真实 GitHub 资产下载、真实网络中断与时钟偏差、桌面真实重连、DO 元数据。
- 已知无法在单节点一次跑完：跨 UTC 周期清零、日费扣款时点（2026-12-01 已单独核对通过，不重复）。
