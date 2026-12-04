# 统一真机验收清单（agent 0.1.11）

> 日期：2026-12-01（首次执行）
> 状态：**首轮完成**。dev 节点 `srv_dR3X39PiJs4ZfTtdsbukKA`（sfo3，`134.199.218.19`）已完成阶段 A、B 与 D1/D2/D4/D6/D7 主要项，IPv6 重入网已覆盖；D5、D3 与 D7 剩余项按单测覆盖或前提关闭。生产已完成迁移与发布（`61ac3eec`）。仅「装机失败上报」保持为可选项。
> 汇总自：`cert-renewal-review.md`、`enroll-identity-review.md`、`desired-state-review.md`、`rotation-review.md`、`port-service-review.md`、`singbox-lifecycle-review.md`、`observability-selfhealing-review.md`
> 版本：agent 0.1.11（已发布 `agent-v0.1.11`）

---

## 0. 执行前提（全部满足再开始）

- [x] **迁移先于控制面**：dev D1 已应用 `0021_servers_ipv6.sql`；生产未应用。
- [x] **运维公钥先于建机**：dev 与 prod 的 `OPS_TOKEN_PUBLIC_JWK` 均已配置。
- [x] **控制面先于 agent**：dev worker 已部署（`2f102c78`），固定 agent 0.1.11 与 sha256。
- [x] **桌面端新版就绪**：180 秒预算已存在（`src-tauri/src/agent/upgrade.rs`、`commands.rs`）。
- [x] **统一根证书已安装**：浏览器可直连节点并打开健康页。
- [x] **节点资源**：本次只有一台新节点，破坏性演练直接在其上完成；节点可重建。
- [x] **带外通道**：所有 root 操作经 DO console。
- [x] **基线已核对**（不重复跑）：2026-12-01 已实测轮换成功 3 次、跨 UTC 周期流量逐字节对齐、日费在北京 07:17 扣、跨月清零。

---

## 1. 阶段 A：发版与建机

| # | 检查 | 结果 | 证据 |
|---|---|---|---|
| A1 | 构建产物版本与签名 | ✅ | 发布 `agent-v0.1.11`；本地复算 amd64 sha256 `9911740555a1…` 与 SHA256SUMS 一致 |
| A2 | cloud-init 安装日志 | ✅ | 节点在 60 秒就绪窗口内 active 且 ready；无 failure_code |
| A3 | 首次 enroll | ✅ | `enroll.ok`（sing-box 1.14.4）；首端口 30752，在 30000–30999 内 |
| A4 | 证书 | ✅ | `cert_state=current`，统一根签发，`cert_not_after` 约两年后，指纹已登记 |
| A5 | 健康面板 | ✅ | 0.1.11、15 个键（含 `enroll`）、未测量键显示「尚无成功记录」 |
| A6 | 桌面连接 | ✅ | 桌面连上节点（出口 IP 未单独记录，连接与测速可用） |
| A7 | 流量记账 | ✅ | 首发上报控制面 442,822,874 字节；节点读取 442,829,708，差 6,834 为 2 秒新增 |

## 2. 阶段 B：链路与只读入口

| # | 检查 | 结果 | 证据 |
|---|---|---|---|
| B1 | 桌面 rmcp 真实 TLS | ✅ | `rotate_credentials` 业务票调用 200（3.1 秒）；`get_status` 正常 |
| B2 | 运维票只读 | ✅（读） | `capability="ops"` 的 `get_status` 200；越权写由单测覆盖，真机未单独构造 |
| B3 | 浏览器直连 | ✅ | admin 页经浏览器直连节点读健康页（`get_status`，1 ms） |
| B4 | 配置来源 | ✅ | 健康页「控制面实时」；`/etc/hosts` 阻断期间日志「control plane unreachable; using the persisted desired state」且继续服务 |
| B5 | 轮换成功 | ✅ | 30752→30538、30538→30163 两次成功；`server.rotated` 审计；3.1–4.6 秒 |
| B6 | 升级成功 | ⬜ 部分 | 仅验证同版本空操作（无替换、无审计、端口版本不变）；真实替换留到 D5 |

## 3. 阶段 D：故障演练

### D1 证书 ✅

- [x] **续期成功**：`not_after` 改 29 天后重启 → `needs_new_cert=true` → 1.4 秒装入新叶 → 上报控制面；指纹 `de160f75…` → `e9d898bb…`，到期日跳两年。
- [x] **续期失败**：`/etc/hosts` 指向 127.0.0.1 后重启 → 旧叶继续服务，日志「keeping the existing certificate until the next retry」。
- [x] **恢复**：撤销阻断并重启 → 新叶 `3d31d528…` 装上并上报，失败未留痕。
- 注意：改名 `ca-cert.pem` **不能**制造失败——`install_leaf` 会写回五件套，会自动恢复。

### D2 入网与身份

- [x] **IPv4 丢状态重入网**：删除 `state.json` 后重启 → `agent.re_enrolled`、换发 token、端口 30538 不变、重新签发叶证书（`8d9d8375…`）并上报。
- [x] **IPv6 出口重入网**：节点实际有公网 IPv6（`2604:a880:4:1d0:0:3:f54a:6000`，`curl -6` 出口确认）。用 hosts 固定到 Cloudflare AAAA 强制走 v6：先把库里 `servers.ipv6` 改成错误值 → 重入网 **403**（绑定校验生效）；改回真实值后 **200**，`agent.re_enrolled`、新叶 `ebbe7b90…`、端口 30163 不变。
- [x] **隐私扩展风险**：DO 分配的是静态地址，两次探测一致，未见随隐私扩展变化。
- [ ] **装机失败上报**（可选）：未执行，记为可选项。

### D3 期望状态（2026-12-01 决定关闭）

- [x] **真实 409**：agent 侧 `fetch_desired_stops_on_a_409_and_records_it`、控制面 desired-state 401/409 用例（`a69b9b5`）覆盖；且「控制面不可达 → 回退快照继续服务」已在 B4 的阻断演练中真实出现。
- [x] **真实 sha 失配**：`sha_mismatch_never_installs` 覆盖；真机需临时改控制面资产，收益低。

### D4 轮换（部分）

- [x] **验活失败回滚**：`iptables` 丢弃 1.1.1.1:443 后轮换 → 两次验活失败 → `rotation failed; restored the previous config from=Some(30538)`，节点不断线，控制面端口不变；撤销阻断后再次轮换成功（→30163）。
- [ ] **控制面拒绝（409）**：未构造 `port_out_of_band` / `port_taken`。
- [ ] **桌面超时**（桌面线）：未构造。

### D5 sing-box 生命周期（2026-12-01 决定关闭）

前提：DO 机器可靠、只跑我们的 sing-box、磁盘不会无故打满、网络正常。按此前提，D5 只有一个自然发生的场景——**真实升级**，且必须与客户端随包运行时一起升级（服务端不得高于客户端）。其余均为 bug 恢复路径，以单测覆盖，不再单独真机演练。

- [x] **真实升级**：随下一次客户端运行时升级一起验证（D5 唯一自然项；本批不临时改版本）。
- [x] **错架构资产**：单测覆盖预检；如需验证安全网可在 dev 单节点做一次，非必需。
- [x] **坏二进制自愈**：单测覆盖；0.1.11 有预检后该状态理论上不再产生。
- [x] **升级回滚**：单测覆盖；真机需人为构造「过预检但运行即崩」的二进制，成本高。
- [x] **磁盘满**：按前提排除。
- [x] **systemd 时序**：单测覆盖监听窗口逻辑。
- [x] **真死节点**：单测覆盖；真机验证会触发控制面销毁，按前提不做。

### D6 端口服务（部分）

- [x] **槽位与首请求超时**：从本机并发发起 256 个「TLS 握手后静默」连接，2.6 秒内全部握手成功；持有 15 秒后，节点日志恰好 **256 条** `no request within the timeout; dropping the connection`，`ss` 显示 32100 无残留连接，槽位全部回收。
- [x] **shed 分支**：再打 300 个静默连接，**256 个握手成功、44 个被立即重置**（正好等于上限与超出数）；节点日志按速率限制只打印 1 条 `connection shed`（`dropped` 序号），总数以客户端重置数 44 为准；`ss` 仍无残留。
- 观测缺口：`shed_total` 只在 `get_status.listener` 里，面板不展示，本轮只能通过客户端重置数与日志推断；记入面板重设计阶段。
- [ ] **时钟偏差 ±20 秒**：按「DO 可信、NTP 正常」前提记录为设计覆盖，未演练（票的 30 秒容差由 `auth.rs` 单测覆盖）。

### D7 观测与自愈（部分）

- [x] **正常停止**：`systemctl stop` → `shutting down`、`Deactivated successfully`；重启后 `mode="restored"`、计数连续。
- [x] **硬杀**：SIGKILL 后约 10 秒被 systemd 拉起；计量从 49,088,447 → 49,110,663 字节连续。
- [x] **状态文件不可读**：用同名目录占位 → 单元 active、32100 不监听；600 秒后 `stayed unreadable for the whole wait limit; exiting`，进程 exit 1，systemd 10 秒后重启进入等待；恢复文件后正常。
- [x] **快速崩溃循环**：连续 `pkill -9` 6 次（间隔 12 秒）→ 第 5 次后单元 `failed`（`start request repeated too quickly`）；`systemctl reset-failed` 后可再起。
- [x] **脱敏**：`grep '(agt_|enr_)…'` 与 `grep password` 于 agent.log 均无命中。
- [x] **面板渲染**：重启后零值行显示「尚无成功记录」；恢复后的行显示「正常 · X 前（累计失败 N 次）」。
- [x] **失败段语义**：D4 的两次 apply 失败使 `配置应用` 显示「累计失败 2 次」，轮换失败 1 次，随后成功清零连续计数。
- [x] **磁盘满与轮转**：按「磁盘不会无故打满」前提关闭；两义隔离与失败转移由 logging / traffic 单测覆盖。
- [x] **开发模式**（`log.file: null`）：仅开发配置；未测量语义由单测覆盖（`a69b9b5`）。
- [x] **启动期 SIGTERM**：信号处理安装前的窗口极短，且启动期还没有计量窗口可丢，未演练。

## 4. 阶段 E：收尾（部分）

- [x] 恢复人为改动：`/etc/hosts`、`state.json`、`not_after` 触发后已由续期重写、`reset-failed`。
- [x] 账目复核：首发 442.8 MB 与控制面一致；失败演练未产生误扣。
- [x] 全量条目回填：本文件为验收记录的唯一来源，模块文档不再单独标注。
- [x] 对外措辞：只引用本文件所列已通过项，不笼统称「已验证可用」。
- [x] **生产发布**：2026-12-01 完成。生产 D1 先导出备份（`/tmp/prod-backup-before-0021.sql`），再应用 `0021_servers_ipv6.sql` 与 `0022_referral.sql`；随后部署 worker `61ac3eec`（agent 0.1.11 + 新 sha256）。冒烟：`servers` 含 `ipv6` 列，worker 根路径与 `/v1/catalog` 均 200。生产业务表为空（账户/服务器/订单/流水均为 0），未做重建，按与 dev 相同的升级逻辑处理。
- [x] **生产 worker 第二次发布（2026-12-02）**：带上 IPv6 回填修复 `5ea7f06a`，先补应用 `0023_topup_referral.sql`，部署 `90812ab3`；自定义域名 `veyl.dessage.xyz` 的 `/` 与 `/v1/catalog` 均 200。注意：`*.workers.dev` 在本机被 VPN 的 DNS 劫持到错误地址，验证一律走自定义域名。

---

## 5. 执行记录

| 项 | 结果 | 证据 / 时间（UTC） | 备注 |
|---|---|---|---|
| 节点 | `srv_dR3X39PiJs4ZfTtdsbukKA`，sfo3，134.199.218.19 | 2026-12-01 07:47 建机 | 无 IPv6 |
| 发版 | `agent-v0.1.11`，amd64 sha `991174…` | 07:22 构建，07:29 发布 | 本地复算一致 |
| A1–A5 | ✅ | 07:47–07:57 | — |
| A7 | ✅ | 首发上报 08:24:45，442,822,874 B | 与节点读取差 6,834 B |
| B4 snapshot | ✅ | 07:50 阻断期间 | 日志 persisted desired |
| B5 轮换 | ✅ | 07:55（30538→30163）、07:49（30752→30538） | 3.1–4.6 秒 |
| D1 续期/失败/恢复 | ✅ | 07:49 / 07:50 / 07:51 | 指纹三次变化 |
| D2 IPv4 重入网 | ✅ | 07:52 | `agent.re_enrolled` |
| D4 回滚/恢复 | ✅ | 07:54 / 07:55 | 回滚到 30538 |
| D7 停止/硬杀/崩溃循环 | ✅ | 07:59 / 08:00 / 08:02 | StartLimit 生效 |
| D7 状态文件上限 | ✅ | 08:14 开始等待，08:24 退出 | 600 秒上限 |
| 首次上报 | ✅ | 08:24:45 | 累计 442.8 MB |
| D6 256 静默连接 | ✅ | 09:08:54 | 256/256 握手，256 条超时回收，0 残留 |
| D6 300 连接 shed | ✅ | 09:1x | 256 握手 + 44 重置；超时累计 512 |
| D2 IPv6 重入网 | ✅ | 10:36 错误 v6 → 403；10:37 正确 v6 → 200 | 端口 30163 不变，新叶 ebbe7b90 |

### 观察与待办

- `systemctl kill -s KILL` 会报 “auxiliary processes: Invalid argument”，但主进程仍被杀掉；后续演练直接用 `pkill -9`。
- 代理等待状态文件期间 MCP 不监听，健康页只能显示「连接被拒绝」；与 `enroll`/`identity_read` 条目的已知边界一致。
- 桌面把 retryable 的轮换失败显示为「节点可能暂时连不上」，语义偏网络故障；已记给桌面线。
- admin 运维页需单独部署才会显示新标签（本次已部署 `32d44bfe`）。
- 20 分钟等待期间 nft 计数持续累计，恢复后一次性补账，没有丢窗口。
- D5 按「DO 可靠 / 只跑我们的 sing-box / 磁盘不会无故满 / 网络正常」的前提关闭：唯一自然项真实升级随下一次客户端运行时升级一起验证，其余以单测覆盖。
- D6 的 256 静默连接实测：全部在 10 秒窗口被回收，日志与连接数一一对应；这批超时告警**未做速率限制**，持续洪泛时每秒约 25 行 warn，属可接受的 journal 噪声，若将来遇到再限流。
- IPv6 演练发现：`servers.ipv6` 建机时为空（DO 创建响应里 v6 尚未分配），后续补 IP 路径只回填 `ip`。本次真机演练按实际地址手工回填（方案 A）；控制面修复已提交 `5ea7f06a`（三处补查缺 v6 也触发、重入网限流后为存量行补一次 v6、补查用 4 秒超时），已部署 dev（`05274d80`，冒烟 200），生产随下次 worker 发布带上。存量行第一次 IPv6 重入网仍走既定的 `origin_ipv6_unknown` 放行分支。
- 健康语义再确认（12-02）：dev 节点一次业务票轮换后，面板「重放集写入」与「轮换」同时转为「正常」；运维票只读不消费 jti，两行在纯只读期间保持「尚无成功记录」属预期。

## 6. 覆盖说明

- 本地已覆盖：agent 323 项测试、控制面 572 项测试（`update.test.ts` 2 条为既有失败，与本轮无关）、admin 72 项。
- 只有真机能验证：systemd / cloud-init 生命周期、生产根私钥真签、真实 GitHub 资产下载、真实网络中断与时钟偏差、桌面真实重连、DO 元数据。
- 已知无法在单节点一次跑完：跨 UTC 周期清零、日费扣款时点（2026-12-01 已单独核对通过，不重复）；IPv6 重入网需要开 IPv6 的节点。

---

## 7. 剩余验收项的测试覆盖对照（2026-12-01）

| 验收项 | 测试覆盖 | 用例 |
|---|---|---|
| B6 真实升级（替换 / 空操作 / 回滚） | ✅ | `rotation.rs` `upgrade_installs_the_desired_version_and_reports_active`、`upgrade_is_a_no_op_when_the_version_already_matches`、`a_failed_upgrade_puts_the_previous_binary_back_and_reports_failed`、`a_failed_restore_keeps_the_backup_for_the_next_attempt` |
| D2 IPv6 重入网 | ✅（控制面） | `agent.test.ts`：IPv6 相符放行、不符 403、存量行 `origin_ipv6_unknown`、缺头放行 |
| D2 装机失败上报 | ✅ | `agent.test.ts`：错误令牌 401、failed 上报销毁并关单、日志摘要截断 |
| D3 期望状态 409 | ✅ | `agent.rs` `fetch_desired_stops_on_a_409_and_records_it`、`fetch_desired_gives_up_after_three_failures`；控制面一侧用例见 §7.1 缺口 1（已补） |
| D3 sha 失配 | ✅ | `singbox.rs` `sha_mismatch_never_installs` |
| D4 控制面拒绝轮换 | ✅ | `rotation.rs` `rotated_rejection_rolls_back_the_old_config`；`agent.test.ts` 端口越界/占用 409、rotated 撞并发销毁 409 |
| D4 桌面超时 | ✅ | `node_rotate.rs` 断言 `MCP_TIMEOUT == 180s`；`upgrade.rs` 超时文案测试 |
| D5 错架构资产 | ✅ | `singbox.rs` `a_bad_asset_never_replaces_the_installed_binary`、`a_staged_binary_with_the_wrong_version_is_not_installed`、`a_staged_binary_that_rejects_the_installed_config_is_not_installed` |
| D5 坏二进制自愈 | ✅ | `an_unexecutable_binary_is_replaced_on_the_next_ensure`、`an_upgrade_heals_a_node_whose_binary_cannot_run` |
| D5 升级回滚 | ✅ | `a_failed_upgrade_puts_the_previous_binary_back…`、`an_unreadable_version_on_both_sides_keeps_the_backup…` |
| D5 systemd 时序 | ✅ | `a_node_comes_up_late_is_not_reported_failed`、`a_matching_node_that_is_not_listening_restarts_once` |
| D5 真死节点 | ✅ | `a_node_that_never_listens_is_reported_failed_once` |
| D6 连接上限与计数 | ✅ | `server.rs` `a_full_connection_table_sheds_without_waiting`、`get_status_reports_the_listener_counters`；256 静默连接已真机压测（见 D6） |
| D6 首请求超时 | ✅ | `a_connection_with_no_request_is_dropped_after_the_timeout`、`a_connection_that_sent_a_request_is_not_killed_by_the_timeout` |
| D6 时钟偏差 | ✅ | `auth.rs` `roundtrip_and_expiry`、`a_ticket_inside_the_skew_window_still_replays_once`；`server.rs` `an_expired_ticket_is_refused` |
| D7 磁盘满与轮转 | ✅ | `logging.rs` 写/轮转失败与两义隔离、`a_log_file_that_cannot_be_opened_is_recorded`；`traffic.rs` `a_state_file_write_failure_is_visible_in_health` |
| D7 正常停止 / 硬杀 | ✅（落盘） | `traffic.rs` `shutdown_flush_with` 系列；systemd 重启行为只能真机 |
| D7 状态文件 10 分钟上限 | ✅ | `agent.rs` `a_state_file_that_never_heals_ends_startup_with_an_error` |
| D7 崩溃循环 | ⚠️ 字符串级 | `cloud_init.test.ts` 断言 `StartLimitIntervalSec` / `StartLimitBurst`；真实命中只能真机 |
| D7 面板渲染 / 失败段语义 | ✅ | admin `health-panel.test.ts` |

### 7.1 测试缺口（已补 / 待补）

1. **控制面 `/v1/agent/desired-state` 的 409 `server_destroyed` 与 401 `unknown_token`**：原用例只有成功、配置非法 503、轮换——已补（`a69b9b5`，另含 `no_credentials` 409）。
2. **下载 200 MiB 上限与流式中途失败**：原用例只有拒绝明文 http——已补（`a69b9b5`，抽取 `save_body` 用合成流测试两分支）。
3. **`log.file: null` 的展示语义**：原无用例——已补（`a69b9b5`，无文件时 `logging` 行保持未测量）。
4. **启动期 SIGTERM**：仍需进程级集成测试，暂列真机项。
5. **真实 256 并发 socket**：逻辑已测，压力测试暂不补。
