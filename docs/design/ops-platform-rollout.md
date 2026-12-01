# 运维平台与根证书：分阶段与分工

> 日期：2026-11-27
> 状态：**排期草案，待拍板**。2026-11-28 更新：第一版以 Cloudflare Access 网页形式上线，没有做原生 App；登录与客户端身份的现状与取舍见 §10。
> 相关：`agent/docs/certificates.md`（证书设计）、`agent/docs/agent-health.md`（双钥匙与 get_status）、`admin-console.md`（旧版看板草案，部分已被本文件取代）

---

## 0. 结论

方案可行。两条轨道互相独立，可以并行；唯一必须先完成的是一件契约，不是代码。

| 轨道 | 内容 | 回答什么问题 |
|---|---|---|
| **A · 证书** | 控制面签叶证书，统一根 | 浏览器访问节点不再逐台点确认 |
| **B · 运维平台** | 双钥匙 + worker + App 直连 agent | agent 现在读得到网卡吗 |

---

## 1. 根证书与运维平台的关系（2026-12-01 更正）

第一版落地的是 Worker 直出的网页（见 §10.1），没有原生 App：Worker 连不到 agent，实际是**浏览器**直连 `https://IP:32100/mcp`。叶证书由统一根签发，因此：

- **网页版要在浏览器里看到节点数据，必须先安装统一根证书**——P9 是前置，不是可选；
- 未重签的自签节点在装根之前无法从页面访问（存量节点在 P8 重签后恢复正常）；
- 将来若做原生 App，它可以按控制面下发的指纹固定验证，不依赖浏览器根证书——那是另一条路径，不改变本版的顺序。

两条轨道唯一的交集是都改 agent，所以它们的 agent 改动由同一个会话顺序完成。

---

## 2. 阶段表

工期按「一个熟悉这块代码的工程师，含自测」估；日历时间按并行后的关键路径估。

| 阶段 | 内容 | 谁 | 人日 | 依赖 | 完成标志 |
|---|---|---|---|---|---|
| **P0** | 生成根密钥并写入 Cloudflare secret | 用户 | 0.5h | — | 控制面能读到根证书 |
| **P1** | 契约冻结（§7 六条） | 我 | 0.5d | — | 文档定稿 + Felix 评审通过 |
| **P2** | 证书 · 控制面签发 | 会话 A | 1.5d | P1 | `wrangler dev` 用真实 CSR 签出叶证书 |
| **P3** | 运维 · agent 双钥匙 | 会话 B（第 1 批） | 1d | P1 | 单测覆盖四种票型；两把公钥相等时编译失败 |
| **P4** | 运维 · worker（登录 / 清单 / 签票） | 会话 C | 1.5d | P1、P3 契约 | 用管理员邮箱登录后拿到一台机器的票 |
| **P5** | 运维 · 命令行链路验证 | 会话 C | 0.5d | P4、agent 发版 | 对真节点打印 `get_status` |
| **P6** | 证书 · agent 侧（CSR / 续期 / issuer 判据） | 会话 B（第 2 批） | 1.5d | P1、P2 契约 | 冷启动节点拿到根签发的叶证书 |
| **P7** | 运维 · App 界面 | 会话 D | 2.5d | P5 | 列表 + 详情 + 「现在查」可用 |
| **P8** | 发版与迁移 | 我 | 0.5d + 观察 | P3、P6 | 新节点全部根签发；存量节点自动重签 |
| **P9** | 浏览器装根证书（前置） | 用户 | 0.5h | P8 | 浏览器访问节点不弹警告、页面数据可用 |

### 2.1 日历排布

| 时间 | 并行在做 |
|---|---|
| 第 1 天上午 | P0、P1 |
| 第 1 天下午 – 第 3 天 | P2（控制面）∥ P3（agent 双钥匙） |
| 第 3 天 – 第 4.5 天 | P4（worker）∥ P6（agent 证书） |
| 第 4.5 天 – 第 5 天 | P5（验证器）+ 第一次 agent 发版 |
| 第 5 天 – 第 7.5 天 | P7（App）∥ P8 的迁移观察 |
| 第 8 天 | P8 收尾、P9 |

关键路径约 **8 个工作日**；每条交付都要过交叉评审，实际按 10 天排更稳。

### 2.2 发版顺序是硬约束

**控制面必须先于 agent 上线。** 新版 agent 只认 `enroll(csr)` 与 `POST /v1/agent/cert`；反过来先发 agent，撞上没有签发端点的控制面，换证请求是 404、被当成不可重试，冷节点永远不监听，最后由 enrollment TTL 收机器。

同一条约束的另一面：**控制面不能回退到没有 `/v1/agent/cert` 的版本**。已经升级的节点一旦丢了证书就再也换不回来，只能重建。

---

## 3. 分工与文件边界

一条硬规则：**同一时间一个文件只有一个写者。** 下面按文件划开，会话之间不重叠。

### 会话 A · 控制面签发（P2）

- 新建 `cloudflare/control-plane/src/certs.ts`：读根证书、验 CSR、构造 SAN、签叶证书
- 改 `cloudflare/control-plane/src/servers.ts`：`agentEnroll` 收 CSR；新增 `agentCert`；激活前签叶证书
- 改 `cloudflare/control-plane/src/index.ts`：路由 `POST /v1/agent/cert`
- 改 `cloudflare/control-plane/src/env.d.ts`：`ROOT_CA_KEY_PEM`、`ROOT_CA_CERT_PEM`
- **不需要迁移**：`cert_fingerprint`、`ca_pem` 两列已经存在

### 会话 B · agent（P3 然后 P6，顺序做）

两批都由同一个会话做，原因是都要改 `agent/src/agent.rs`，两个人同时改必冲突。

- 第 1 批（P3）：`auth.rs`、`server.rs`、`agent.rs`
- 第 2 批（P6）：`cert.rs`、`identity.rs`、`control.rs`、`agent.rs`

### 会话 C · 运维 worker（P4、P5）

- 改 `cloudflare/admin/src/index.ts`，必要时拆成 `auth.ts` / `tickets.ts` / `servers.ts`
- 改 `cloudflare/admin/wrangler.jsonc`：新增 `OPS_TOKEN_SIGNING_JWK`（secret）、`ACCESS_TEAM_DOMAIN` 与 `ACCESS_AUD`（vars）、`DB_PROD` / `DB_DEV` 两个库绑定
- 新建命令行验证器（`scripts/ops/status.*`）：拿票 → 连 `IP:32100/mcp` → `get_status`

~~登录不用新写一套：App 走产品现有的邮箱验证码登录，拿到的 access token 直接带给 worker；worker 用同一个 `TOKEN_SIGNING_JWK` 自验，再查 `accounts` 表拿邮箱、比对白名单。~~

**已被 §10 取代。** 第一版落地的是 Cloudflare Access 网页，App 没有开始做。若以后要做 App，按 §10.2 在「内嵌登录页」与「Service Token」之间选，不走产品账号体系——那会把「只有我能进」这条规则复制成两份。

### 会话 D · 运维 App（P7）

- 新建 `client/ops/`（桌面优先，手机端等链路验证完再做）
- 复用 `client/pc` 的 Tauri 壳、登录组件、证书固定逻辑
- 只读：列表、详情、`get_status`

### 会话 E · 评审

Felix 在 P1 契约定稿、以及每一批代码交付后各评一次。按现有规矩：子会话不 commit，我按显式路径提交。

---

## 4. 三处不能并行

1. **契约没定，四路不许开工。** 否则 enroll 请求体、错误码、票型各写各的，合并时全是返工。
2. **`agent.rs` 只由会话 B 改**，两批顺序执行。
3. **agent 只发一次版。** 双钥匙和 CSR 一起进同一个版本，避免线上同时存在两个半成品版本；P5 的真机验证排在这次发版之后。

---

## 5. 每阶段的验收

| 阶段 | 验收（可复现的动作） |
|---|---|
| P2 | 真 CSR 签出叶证书，`issuer` 是根、SAN 来自 `servers.ip`；带 `SAN=accounts.google.com` 的 CSR 被拒并写审计 |
| P3 | 业务票能调写工具；运维票只能调 `get_status`；运维票不消费 `jti`；两把公钥配成同一把时编译失败 |
| P4 | 白名单邮箱能拿到 `{ip, port, ticket}`；非白名单邮箱 403；审计有一条签票记录 |
| P5 | 对真节点返回 `metering.consecutive_read_failures == 0` 且 `last_read_at` 是几十秒内 |
| P6 | 冷启动节点 enroll 后叶证书 issuer 是根；断网重启仍能起 TLS；剩余不足 30 天触发续期；issuer 不等于根时重签 |
| P7 | 列表显示全部机器；详情显示 health 与 uptime；「现在查」有真实返回，不可达时显示「不可达」而不是「离线」 |
| P8 | 新节点全部根签发；存量节点在 24 小时内自动重签，没重签的在看板上能看出原因 |

---

## 6. 风险与回退

| 风险 | 上界 | 回退 |
|---|---|---|
| 根私钥泄露 | 可签任意站点证书（浏览器信任根） | 换根 + 浏览器重装；SAN 白名单把签发面收窄到节点 IP |
| 签发端点被刷 | 只能签自己那台的 IP | server token 鉴权 + 审计 |
| 运维票泄露 | 1 小时内读任意一台状态 | 只读、不消费 jti、到期自失效 |
| 运维 worker 被攻破 | 能签只读票 | 拿不到写权限——能力由钥匙决定，不由 claim 决定 |
| agent 重签时控制面不可达 | 节点暂时起不了 TLS | 不做本地兜底；控制面恢复即恢复 |
| 控制面回退到没有 `/v1/agent/cert` 的版本 | 已升级节点换不了证，冷节点永不监听 | **只能前进不能回退**；回退前先确认没有节点在跑新 agent |
| App 遇到证书重签 | 指纹变化导致 TLS 失败 | 每次从控制面取最新指纹，下一轮自愈 |

---

## 7. P1 契约要拍板的六条

1. enroll 是否带 CSR；格式定 DER + base64（rcgen 原生输出，Worker 侧不用再转 PEM）。
2. `POST /v1/agent/cert` 的请求体、响应体、错误码，以及续期与重签是否共用这一个端点。
3. 叶证书有效期 2 年、剩余 30 天续期；续期失败每 6 小时重试，不阻塞主循环。
4. agent 是否继续上报 `ca_pem`。**建议不再上报**——根证书归控制面所有，agent 手里没有，控制面直接写 `ca_pem` 即可，少一条可能写错的路径。
5. 运维票的 claims 与行为：有效期 1 小时、`server_id` 必须匹配、不消费 `jti`。
6. 运维 worker 的三个端点（机器清单、签票、健康查询）的路径与返回结构。

---

## 8. 还没定的两件事

- **App 形态**：建议第一版只做桌面端，手机端等 P5 链路验证完再排。手机端多出来的工作是分发（TestFlight / 侧载）和固定证书在 iOS 上的可行路径。第一版实际用网页替代了 App，App 推迟到确需无人值守轮询时再做——登录方式见 §10。
- ~~**运维票的审计落在哪**~~ **已落地（2026-11-28）**：写业务库 `audit_log`，`action = 'ops.ticket.issued'`，`detail` 带 `{env, jti, actor}`；保留 365 天，每天 UTC 03:17 只清理 `ops.` 开头的行。独立运维库（`veyl-ops`）暂不启用。

---

## 9. 证书可见性（运维平台功能）

### 9.1 要回答的问题

- 这台机器的叶证书到哪天？
- 它续期成功了吗？没成功的话，最后一次报什么错？

### 9.2 列表新增一列

| 列 | 内容 |
|---|---|
| 证书到期 | 绝对日期 + 剩余天数，例如 `2028-11-27 · 730 天` |

着色三档：

| 剩余 | 含义 |
|---|---|
| > 30 天 | 正常 |
| ≤ 30 天 | **需要看**——正常节点进入窗口后几小时内就会续上，停在这里说明续期没成功 |
| ≤ 7 天或已过期 | **需要处理**——到期后客户端直接连不上 |

### 9.3 详情

「现在查」调 `get_status`，按 `cert_state` 显示：

| `cert_state` | 界面 | 说明 |
|---|---|---|
| `current` | 到期日 + 剩余天数 | 统一根签发 |
| `legacy` | 「存量自签，等待迁移」 | 旧 CA 签的叶，属正常存量 |
| `stale` | 红色「证书待修复」 | 非自签但不是当前根签发，必须重签 |
| `broken` | 红色「证书不可用」 | 文件缺失/损坏/不配对，节点可能已经连不上 |

`cert` 块里的 `renewal_failures` 与 `last_renewal_error` 在能连上时一起显示。**不要用 `cert: null` 判断状态**——它同时覆盖了上面三种非 current 的情况。

### 9.4 数据来源

- **历史/半实时**：D1 `servers.cert_not_after`（unix 秒）。控制面每次签发成功时写入，迁移编号从 `0020` 起。
- **实时**：`get_status` 的 `cert` 块，能连上才有。

**告警依据是「到期日不再前进」，不是「收到失败事件」。** 续期失败时网络往往正是不通的，失败事件送不上来；而到期日停在原处是控制面自己能看见的事实。

---

## 10. 登录与客户端身份（2026-11-28）

### 10.1 现状：只有网页，只有一条门

第一版落地的是 Worker 直出的网页（`veyl-admin.ribencong.workers.dev`），没有原生 App。原因是硬的：Worker 连不到 agent（实测见 §10.5），能直连 `IP:32100` 的是浏览器；网页里签票、浏览器直连，正好绕开这个限制。

所以现在「登录」只有一件东西：**Cloudflare Access**。

| 项 | 值 |
|---|---|
| 应用 | `Veyl Admin`，覆盖 production 与 preview/deployment |
| 策略动作 | **Allow**，Include = **Email = 管理员邮箱** |
| 登录方式 | **邮箱一次性验证码**（2026-11-28 实测登录页：`Log in to Veyl Admin` → `Email` → `Send login code`） |
| Worker 自验 | `Cf-Access-Jwt-Assertion`，RS256 + JWKS，校验 `aud`/`exp`/`nbf`/`iss`/`email` |

Worker 侧实现见 `cloudflare/admin/src/index.ts` 的 `verifyAccessJwt`，各项约束的设计理由见 `admin-console.md` §4。

产品账号体系（`accounts` 表）**不参与**运维鉴权。把「只有我能进」写成两边各一份，改一处忘一处就会出现两套策略各说各话——这是 2026-11-28 明确否掉的做法。

### 10.1.1 运维公钥必须先于建机配置（2026-12-01）

`OPS_TOKEN_PUBLIC_JWK` 只在 **enroll / re-enroll** 时下发给节点，`/desired-state` 不携带。因此：

- 必须在**发版与控制面部署之前**配好该变量，再建机；这条写入 P8 的完成标志；
- 已入网的节点不会自动获得运维票能力（agent 侧该字段为 `None`，运维票一律 401 `bad_signature`），需要删 `state.json` 重入网或重建；生产当前 0 台节点，dev 两台重建即可；
- 运维公钥轮换同样需要节点重入网，本版不做热更新通道。

### 10.2 App 要拿票，必须先过 Access

App 是「非浏览器客户端」。它不能凭空声明「我是这个邮箱」——Access 要的是**有人证明自己拥有这个邮箱**（收验证码并输入）。所以 App 只有两条路：

| | **A · 内嵌登录页（WebView）** | **B · Service Token** |
|---|---|---|
| 凭据 | 走完登录后 Access 下发的会话 | `CF-Access-Client-Id` + `CF-Access-Client-Secret` |
| 有效期 | Access 会话时长（应用里可设定，到期需重新登录） | 创建时选 duration（可 `8760h`），到期可 Refresh |
| 无人值守 | 会话过期后**静默停止**——不是报错，是没数据 | 长期有效，适合轮询 |
| 新增配置 | 无，完全复用现有 Allow 策略 | 同一个 Access 应用里**再加一条 Service Auth 策略** |
| 泄露后果 | 会话期内可签票 | 可签票，直到 Rotate / 删除 |
| App 侧工作 | 内嵌 WebView + 从 cookie store 取 `CF_Authorization` | 只加两个请求头 |

结论：人在电脑前顺手看 → A 够；要夜里也在查 → 只有 B 靠得住。

### 10.3 Service Token 的机制（已对官方文档核对）

- 请求头固定为 `CF-Access-Client-Id` / `CF-Access-Client-Secret`；它不是 Cloudflare API Token。
- **只有 `Service Auth` 动作的策略能授权。** 官方原文：Access 会忽略 Allow 策略，也会忽略请求里带的 `CF_Authorization` cookie。所以邮箱那条 Allow 策略对 App 无效——两条策略并存，各管各的。
- 过门后 Worker 收到的 JWT **没有 `email`**，只有 `common_name`（值 = 该 Token 的 Client ID）和一个「本次是服务令牌」的标记。
- 因此 `cloudflare/admin/src/index.ts:163` 现在这句 `email` 非空检查会把服务令牌打成 401。要放宽成：
  `email === 管理员邮箱` **或** `common_name === OPS_SERVICE_TOKEN_ID`。
  注意是**只认那一个 Client ID**，不是「任何服务令牌」。
- 生命周期：创建时选 duration → 可 Refresh（重置到期）→ 可 Rotate（1 小时 ~ 30 天过渡期）→ 删除即吊销。失败的尝试（secret 错、过期、未授权）进 Access 认证日志。

**安全等价**：Token 在 = 登录态在。放 macOS 钥匙串，不进仓库、不进日志；与 `OPS_TOKEN_SIGNING_JWK` 同级对待。

### 10.4 过门之后还缺什么

Service Token 只解决「过门」。进门能做什么由 Worker 决定：

| 能力 | 现状 | App 需要 |
|---|---|---|
| `POST /ticket` 签只读票 | 已是 JSON | 直接可用，只需带 Access 凭据 |
| 节点清单 | 服务端直出 HTML | **缺一个 JSON 接口**（env、id、name、state、ip、control_port、cert_not_after、last_seen_at、provider_gone_at） |
| 访问 agent | 票签好后直连 `https://<ip>:32100/mcp`，不经过 Cloudflare | 可用；TLS 用 `ca_pem`（`cloudflare/control-plane/src/servers.ts:1385`）做**请求级 pin**，不写系统钥匙串 |

### 10.5 轮询的现实边界

- **网页**：页面开着才能轮询；后台标签页会被浏览器节流（Chrome 约 1 次/分钟，Safari 更严）；关页即停，且不落库、无历史。
- **App**：常驻即可轮询，但电脑睡眠同样停止；要真正无人值守得做菜单栏形态 + 后台运行。
- **Worker cron**：**不可用**，已实测（fetch 被 1003 拦、`node:tls` 两种用法都失败）。不要再把「云端定时巡检 agent」当备选。

### 10.6 票的成本决定了轮询很便宜

运维票有效期 `TICKET_TTL_SECONDS = 3600`（`cloudflare/admin/src/ticket.ts:12`），且 `jti` **不消费**（`agent/src/auth.rs:86`）——同一张票一小时内可反复调 `get_status`。

因此轮询不需要每次签票：签一张，一分钟查一次，一小时换一张。审计量 = 节点数 × 24 条/天，而不是节点数 × 1440。

---

## 11. 待重构：「查看健康」的触发方式（2026-11-30 记录，暂不实施）

### 11.1 问题

运维页上所有实时信息——计量数字、健康表、控制面认证——**只有人点「查看健康」那一刻才会去读**。没人点，等于不存在。

由此产生三个后果：

- 计费已经停了、令牌已经失效，页面仍然全绿，直到有人想起来去点
- 「失联」阈值是 24 小时（`render.ts` 的 `STALE_MS`），业务层可接受，运维层偏慢：从出事到页面提醒最长要一天
- **「行还在、但机器手里的令牌对不上」这类情况，台数对账查不出来**（云上台数与库内行数完全一致），只能靠点开健康面板看到 `agent_auth` 变红

### 11.2 决定

- 失联阈值**本次不改**（24 小时继续）
- 等运维层重构时一并解决，不单独打补丁

### 11.3 重构时要解决的方向（初步，未评审）

- 从「点击时拉一次」变成「主动监控」：初步设想是桌面 App 定时查询，网页保留手动入口
- 「查看健康」展示什么、多久刷新一次、异常时怎么提醒，重新设计
- 覆盖「数量对得上但对账对不上」的令牌失效场景（已有 `agent_auth` 健康键可用）
- 不改 agent 的 `get_status` 契约，改动都在观测端

### 11.4 不在本次范围

- 桌面监控 App 本身（形态、登录、分发）——单独讨论
