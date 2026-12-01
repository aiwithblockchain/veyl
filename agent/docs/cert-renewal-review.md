# 证书续期模块评审与测试计划

> 日期：2026-12-01
> 评审：Vera（代码评审）；复核：协调会话
> 所审版本：agent `a4e88c0`（0.1.10）、控制面 `ff5b5be`；门禁 261 + 42 项全绿
> 相关：`agent/docs/certificates.md`、`docs/design/agent-signing-contract.md`、`agent/docs/agent-modules.md`

---

## 1. 结论

- **P0 / P1：无。**
- 正确性成立：30 天续期窗口、`legacy/stale/broken` 四态、每次换 key、迁移判定、CSR 的 SAN 只用于拒绝、续期失败时旧叶继续服务、永久失败按 6 小时重试，均符合契约。
- 耐久性成立：五件套（cert/key/meta/sans/ca）走 tmp + fsync + rename，`meta` 作提交标记，备份与启动恢复齐全，权限正确；换叶与 accept 无竞态（accept 每次从磁盘构建 acceptor）。
- 发现 **1 条 P2**（自锁）与若干 P3，详见下节。

## 2. P2-1：install 成功但 reload 失败会永久停在旧叶

**链路**（`identity.rs:269-289`）：

1. `issue_leaf` 调 `identity.install_issued`，内部 `cert::install_leaf` 成功（磁盘五件套已换新）；
2. 紧接着 `identity.reload()` 读文件失败（磁盘抖动、权限、EIO 等窄条件）→ `issue_leaf` 记失败返回；
3. 下一轮 `cert_tick` 调 `needs_new_cert()`，它**读磁盘**，看到新叶状态良好 → 返回 false，不再尝试续期；
4. `server.rs:765-776` 的 `TlsAcceptorCache` 以**内存里的 leaf 指纹**为缓存键，内存仍是旧值 → 永远命中旧 acceptor，继续服务旧叶；
5. 控制面 `cert_not_after` 已写入新到期日，`get_status` 读磁盘显示新证书 → **页面全绿**；
6. 旧叶在 ~30 天后过期，所有客户端握手失败，页面仍然全绿，直到进程重启。

**触发概率**低（需要 install 成功、紧接着读失败），**后果是永久的**。这是评审里唯一需要修的缺陷。

**修法（约 5 行）**：`cert_tick` 每次触发时先比对「磁盘上的叶指纹」与「内存指纹」，不同就调 `reload()`；`reload` 失败则记 `renewal_failures` 并保持旧叶服务。可配一条单测：先 install 新叶但不 reload，跑 tick，断言 acceptor 指纹已更新。

## 3. P3（记录，不阻塞）

1. `cert.rs:316-323` 优先采信控制面返回的 `not_after`，不与证书自身有效期交叉校验；建议以证书为准或取 min。（2026-12-01 已采纳：取两者较小值，并**保留**「只接受正数」的守卫——控制面返回 0/负数只可能来自其自身 bug，但一旦发生会让节点每 6 小时重签一次，这一行校验的成本远低于后果。）
2. 已过期的证书仍报 `cert_state=current`、`servable=true`，页面没有色度（`cloudflare/admin/src/render.ts` 只按 `cert_not_after` 判 7 天预警）。
3. 运维页不渲染 `renewal_failures` / `last_renewal_error`；建议直接在证书那一行显示，**不新增健康键**（证书已有自己的字段）。
4. 冷节点永久失败会 6 小时循环、不回退重入网——写进运维说明即可。
5. 旧根在 2 年内不可吊销（契约已明示，属已知边界）。
6. 控制面只在到期前 **7 天**预警（`CERT_WARN_MS`），而续期窗口是 **30 天**：续期连续失败时，页面会先绿 23 天。建议把预警口径与 30 天窗口对齐，或单独显示「已进入续期窗口但未完成续期」。

## 4. 测试计划

**已有（全绿）**：30 天窗口、失败时旧叶可服务、失败计数与脱敏、换 key、迁移判定、控制面签发与 SAN 白名单（`control-plane/test/agent_cert.test.ts`、`certs.test.ts`）。

**可用测试代码补强**（2026-12-01 已全部补齐，agent 269 项全绿）：

- `ensure_leaf` / `issue_leaf` 端到端：`CertIssuer` 窄接口 + 假签发器 `dev_sign_csr`；
- 续期往返：29 天窗口叶 → 新叶落盘并被下一个连接使用；
- 失败与恢复：签发失败时旧叶继续握手、计数增长，恢复后清零；
- P2-1 自愈：install 不 reload → `sync_from_disk` 后握手结果改变；
- 换根：内存与磁盘的 CA 都等于新根（桌面信任值）；
- 活跃连接：换叶不打断已建立的连接，新连接拿到新叶。

**只能真机验证**：systemd / cloud-init 生命周期、DO 元数据取 IP、生产根 secret、NTP、桌面端按指纹 pin 与重新拉取、长 SSE 连接跨换叶。

**本地集成测试（补充中）**：假控制面（实现 cert 签发）+ 临时证书目录 + 真实 TLS 握手，可覆盖「触发续期 → 新叶被服务」「签发失败 → 旧叶继续服务、计数增长、恢复清零」「install 不 reload → 自愈后新连接拿到新叶」。不需要 root、不需要真机。

## 5. 真机最小剧本（延后统一执行）

> **执行时机（2026-12-01 决定）**：不为本模块单独发版验证。等其余模块的 review 与补充完成后，统一升级 agent、建一台新节点，再一次性执行本剧本；届时本文件与各模块的验收项合并成一份真机清单。
>
> 真机不可替代的只有三件事：systemd 重启链、生产根私钥真签、桌面真实重连。其余均已被本地 269 项测试覆盖。

> **2026-12-01 复核更正**：原步骤 2「把 `ca-cert.pem` 改名制造续期失败」**不成立**——`install_leaf` 会写 `leaf_key`、`leaf_cert`、`ca_cert`、`leaf_sans`、`leaf_meta` 五件套，改名后下一次续期会把 CA 文件原样写回，节点自动恢复。要制造续期失败必须让**控制面不可达**（例如临时把 `ENROLL_BASE_URL` 的主机指向 127.0.0.1，或在出口 drop 该地址），其余步骤不变。

1. 建机后确认 `cert_state=current`、`cert_not_after` 正常；
2. 把节点上 `leaf-meta.json` 的 `not_after` 改到 `now + 29d`，重启 agent；
3. 预期：日志出现 `replaced the TLS leaf`；控制面 `cert_not_after` 跳到两年后；指纹变化；桌面端不重启即可重连；
4. 让控制面不可达（hosts 指向 127.0.0.1 或出口 drop），把 `not_after` 再改到 `now + 29d` 并重启 agent；
5. 预期：旧叶继续服务、`renewal_failures` 增长、页面显示「连续失败 N 次」与最近错误；恢复控制面可达后，下一轮续期成功、计数清零。

> 需要节点 root（DO 控制台）。剧本第 2、4 步会短暂影响该节点，建议在 dev 节点执行。

## 6. 收尾评审（2026-12-01）

所审：main 上的 `89b69c2`、`f2d7e3f`、`29b85b0`、`3a5300d`、`593f2a3`、`dfae408`、`cb8f8b7`、`4bcda97`；agent 269、admin 69 全绿。**结论：P0/P1/P2 无，模块可收尾，进入下一模块。**

三条记录（不阻塞）：

1. `cert_renewal_failures` 等字段**顶层为准，cert 块内为历史兼容**；下个大版本收敛成一处。
2. 活跃连接用例是**裸 TLS 回归守卫**，不经过线上的 hyper 连接对象；它证明的是「换叶不动已建立的 TLS 会话」。
3. 真机验证延后统一执行；在此之前对外只说「代码完成，269/69 全绿」，**不说「已验证可用」**。
