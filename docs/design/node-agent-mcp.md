# 节点 agent 与 MCP 自救链路

> 日期：2026-11-21
> 状态：**方案待评审**。只出设计，不改代码。
> 上游：`node-rotation-and-sync.md`（问题清单）、`claurst-mcp-integration.md`（claurst 的 MCP 能力调研）、`shared-firewall.md`（端口带）
> 结论一句话：**节点上跑我们的 agent，它既是 sing-box 的安装者与管理者，也是一个只暴露 `rotate_credentials` / `upgrade_singbox` 两个工具的远端 MCP server；桌面端用 claurst 自带的 MCP 客户端调用它，修复失败就引导重建。**

---

## 1. 适用范围

- **只解决端口级故障**：机器在线（ping 通）、服务端口从本地不可达（TCP 超时），但境外可连。
- **IP 级封锁不在范围**：整机 TCP 不可用一律销毁重建（已拍板）。
- 前提：共享防火墙使用固定端口带（`shared-firewall.md` §3.2），轮换端口不需要改 DO 规则。

## 2. 架构

```
桌面 App
  ├─ 界面按钮「智能修复」 / AI 工具调用（确认卡）
  └─ claurst MCP client（rmcp）──HTTPS/Streamable HTTP──┐
                                                        │
云服务器（root）                                          │
  ├─ veeyl-agent（我们的二进制，systemd）  ←──────────────┘
  │    ├─ MCP server，只暴露 rotate_credentials / upgrade_singbox
  │    ├─ sing-box 的安装/升级/配置/重启
  │    └─ 出站请求：登记、上报；期望状态只在启动与升级时各拉一次
  └─ sing-box（Shadowsocks 入站，端口在 30000–30999 内）
```

agent 是**机器的管理员**：cloud-init 只负责把它装上并启动，之后 sing-box 的安装与变更都由它完成。

## 3. 源码、构建与分发

- **源码位置**：仓库根目录新建 `agent/`，独立 Rust 项目（不并进 `src-tauri` 的 workspace，避免把 Tauri 依赖拖进来）。
- **构建脚本**：`scripts/agent/build-release.sh` 做本地校验（`cargo test --features dev` + host release 构建 + sha256）；`--tag` 推送 `agent-v<版本>` 触发 `.github/workflows/agent-release.yml`，在 CI 里构建 `linux amd64/arm64` 的 musl 静态二进制。产物是裸二进制 + `SHA256SUMS`。
- **分发**：与 sing-box 同一套逻辑——上传到 GitHub Release，控制面配置里钉死版本号与 sha256；cloud-init 只负责下载、校验、安装 agent。控制面目前只有一组 `AGENT_DOWNLOAD_URL` / `AGENT_SHA256`，先按 amd64；arm64 需要按架构再加一组（见 §12 遗留）。
- **升级**：v1 不做自更新。agent 版本由重建决定；控制面在下发期望状态时核对版本与 sha256，不一致就上报失败，而不是静默跑旧版本。

## 4. 安装

cloud-init 从「装 sing-box、写配置、起服务、上报三阶段」收缩为：

1. 下载 `veyl-agent`（版本与 sha256 写死在控制面下发/镜像里）
2. 写 systemd unit（root、开机自启、失败重启）
3. 把 enrollment token 交给它
4. 启动

agent 随后：

1. 用 token 换取「期望状态」：`server_id`、端口、密码、sing-box 版本与下载地址（sha256 固定）
2. 下载并校验 sing-box → 写配置 → `sing-box check` → 起 systemd 服务
3. 按 `installing / verifying / active` 三阶段上报（沿用现有控制面收上报的逻辑）

**端口和密码的真源因此从服务器搬到控制面**：agent 拉下来应用，而不是自己生成再回传。

## 5. 登记与发现

**契约新增四条控制面接口**（写进 `my-servers.md` §19.6，控制面接口版本随之升一档）：

| 接口 | 鉴权 | 用途 |
|---|---|---|
| `POST /v1/agent/enroll` | `Authorization: Bearer enr_…`（enrollment token，cloud-init 写进 agent 配置） | 领取期望状态与长期 `server_token`；**在 enrollment TTL 内、服务器未销毁时可重放**，每次换发新 `server_token` 并作废旧 token（§5.1） |
| `POST /v1/agent/fail` | `Authorization: Bearer enr_…`（同一个一次性 token） | cloud-init 装机失败时回传：消费 token 并销毁服务器，不留计费实例 |
| `POST /v1/agent/report` | `Authorization: Bearer agt_…`（`server_token`） | 上报阶段（`installing / verifying / active / failed / rotated`）、服务端口、agent 与 sing-box 版本；同时登记控制端口、TLS 指纹与自签 CA |
| `GET /v1/agent/desired-state` | `Authorization: Bearer agt_…` | 拉取最新期望状态（端口、密码、sing-box 版本与 sha256）；后续轮换与升级都走它 |
| `POST /v1/servers/{id}/agent-token` | 账户访问令牌（与服务器列表同一套） | 桌面端取这台节点的 agent 端点 + TLS 指纹 + 一次性 Ed25519 令牌 |

`/v1/agent/*` 的响应一律带 `Cache-Control: no-store`；除 enroll/fail 外，令牌与凭据都不进日志。

**重入网的额外约束（2026-11-30）**：已激活的服务器（`enrollment_used_at` 非空）**不受 enrollment TTL 限制**——`state.json` 丢失后，重入网是它唯一的恢复路径，过期即销毁会让用户机器消失（曾是一个 P0）。为避免入网令牌被复制到别处使用，已激活机器的重入网要求 **`CF-Connecting-IP` 与 `servers.ip` 或 `servers.ipv6` 任一一致**，不一致回 `403 origin_ip_mismatch`，**不轮换令牌、不销毁**；请求缺来源 IP 头、或两侧期望值（`servers.ip` / `servers.ipv6`）都为空时放行（本地 dev 没有真实来源 IP；代码只放行、不记日志）。`servers.ipv6` 为空的存量机器，来源是 IPv6 时无法判定，放行并记 `origin_ipv6_unknown`。首次入网不做此校验。

`POST /v1/agent/enroll` 响应示例：

```json
{
  "server_id": "srv_…",
  "server_token": "agt_…",
  "desired": {
    "port": 30412,
    "password": "<明文，仅此一次下发>",
    "control_port": 32100,
    "singbox": { "version": "1.14.4", "sha256": "…", "url": "https://…/sing-box-1.14.4-linux-amd64.tar.gz" }
  },
  "token_public_key": "{\"kty\":\"OKP\",\"crv\":\"Ed25519\",\"x\":\"…\"}"
}
```

- `singbox.url` 指向 sing-box 官方发布的 **tar.gz**；`sha256` 是该压缩包的摘要。版本与地址由控制面 env（`SING_BOX_VERSION` / `SING_BOX_SHA256` / `SING_BOX_DOWNLOAD_URL`）配置。
- `token_public_key` 是**字符串**形式的 Ed25519 公钥 JWK（只含 `kty` / `crv` / `x`），agent 用它离线验证桌面端的令牌，不需要再回调控制面。
- `server_token` 只在 enroll 响应里出现；控制面只存哈希（`servers.server_token_hash`）。
- **重放语义（2026-11-22 定）**：enrollment token 已消费、仍在 `enrollment_expires_at` 内、服务器未销毁时，再次 enroll 会换发新的 `server_token`（旧 token 立即失效）、按旧凭据重封（同一 host / 端口 / 密码，不重新生成），并写 `agent.re_enrolled` 审计；同一服务器 5 分钟内最多 3 次，超出 `429 rate_limited`。这是 agent 丢 `state.json` 或首次 enroll 响应丢失后的恢复路径。
- **403 / 404 的长退避（2026-12-01）**：agent 一轮 3 次快重试后，若最后一次是 `403`（来源 IP 不符，控制面日志带 `origin` / `family`）或 `404`（控制面查不到该 enrollment token——服务器已销毁并清理，或 token 不对；这台机器无法自愈，应重建），改等 10 分钟再开下一轮，日志写明原因；**403 不轮换令牌、不销毁服务器**。`429` / 5xx / 传输错误仍走 60→240 秒的快退避。`409` 是终态，第一次应答就等 10 分钟。
- 已销毁返回 `409 destroyed`；**未激活且已过期**返回 `409 expired`（并销毁服务器——这是"建机没成功"的清理）。这两个是终态，agent 应写明确日志并长退避，不要短时间内反复重试。**已激活的服务器不会因过期被销毁**：它走重入网换发新令牌（见上文重入网约束）。
- 密码 32 位十六进制（16 字节随机），端口取 `servers.node_port`，host 取 `servers.ip`；三者封存进 `credentials`，也是 `desired-state` 的真源。
- `node_id` 在 enroll 时由控制面生成并写回 `servers.node_id`；`report active` 只沿用它，不再另外生成。

`POST /v1/agent/report` 请求体：`{ stage, port?, password?, error?, log_excerpt?, agent_version?, singbox_version?, control_port?, cert_fingerprint?, ca_pem? }`。

- `log_excerpt` 只在 `failed` 上报时带：agent 把本地日志的最后 30 行（纯文本，agent 侧已脱敏）附上，上限 2000 字，控制面截断后写进 `audit_log.detail`。机器随即销毁，这是本地日志唯一存活的副本。

- 合法 `stage`：`installing` / `verifying` / `active` / `failed` / `rotated`；其它值返回 `400 invalid_stage`，不改状态。
- `installing` / `verifying` 只允许向前推进（乱序回 `200 {ok:true, ignored:true}`），与旧 enroll 一致。
- `active` 走激活语义：`node_id`（enroll 时的值）、订单 `ready`、服务器 `active`、at_ready 订单结算第 0 天。
  - **幂等**：机器已经是 `active` / `healthy` 时再报 `active`，直接返回 `200 {ok:true, already_active:true}`，不重复激活、不销毁；并发两次也只有一个真正激活，另一个按成功处理。
  - 机器还在进度阶段（booting/installing/verifying）而 `port` 与 `servers.node_port` 不一致：按 `port_mismatch` 销毁（配置真漂移了）。
  - 机器**已经 active** 而端口不一致：只可能是轮换后的旧报文竞态，返回 `200 {ok:true, ignored:true}`，**不销毁**。
- `failed` **只在装机阶段销毁**：当前状态为 `booting` / `installing` / `verifying` 时按阶段写失败码（`install_failed` / `verify_failed` / `service_inactive`）并销毁；已经是 `active` / `healthy` 的机器只写 `last_error` 与 `agent.report.failed` 审计，返回 `200 {ok:true, recorded:true}`，**不销毁**——否则一次期望状态配错（版本 / URL / sha）就会把在跑的付费机器批量销毁。`error` 原文截断 300 字后写入 `servers.last_error`。
- `rotated` 是**轮换结果的同步**，不是失败路径：
  - 请求：`{ stage: "rotated", port, password, cert_fingerprint? }`；
  - 校验：`port` 必须在 `30000-30999` 内、`password` 长度 ≥ 16、端口没有被同账户其它未销毁服务器占用（`servers(account_id, node_port)` 唯一索引兜底）；
  - 通过后：更新 `servers.node_port`，用 `CREDENTIAL_ENC_KEY` 重封 `{host, port, password, method}` 写回 `credentials`，写 `server.rotated` 审计（只记端口），返回 `200 {ok:true, port}`；
  - **任何情况都不销毁**；校验失败返回 `409` + `port_out_of_band` / `password_too_short` / `port_taken` / `server_destroyed`，由 agent 回滚到旧配置。
- 每次上报都刷新 `last_seen_at`，并登记 `agent_version` / `singbox_version` / `control_port` / `cert_fingerprint` / `ca_pem`（缺失字段保留上一次的值；`singbox_version` 传空串也保留原值）。成功上报会清空 `servers.last_error`，`failed` 才会重新写入。`ca_pem` 是 agent 自签 CA 的 PEM，桌面端优先用它建立信任。

`POST /v1/agent/fail` 由 cloud-init 的 `trap` 调用（请求体可为空）：只接受「enrollment token 未消费、服务器未销毁」的行；消费 token 后销毁服务器、关单并写 `agent.install_failed` 审计。已消费或已销毁一律 `409`。

`GET /v1/agent/desired-state` 响应：

```json
{
  "server_id": "srv_…",
  "desired": {
    "port": 30412,
    "password": "…",
    "control_port": 32100,
    "singbox": { "version": "1.14.4", "sha256": "…", "url": "https://…" }
  }
}
```

`POST /v1/servers/{id}/agent-token` 响应：

```json
{
  "endpoint": "https://203.0.113.10:32100/mcp",
  "cert_fingerprint": "AA:BB:…",
  "ca_pem": "-----BEGIN CERTIFICATE-----\n…",   // check-secrets:allow 文档示例
  "token": "<Ed25519 JWT，claims { server_id, jti, exp }，60 秒>",
  "key_id": "agent-2026-11"
}
```

- `endpoint` 是**完整 URL**（含 agent MCP 的路径 `/mcp`）：客户端直接用，不要自行拼接路径或端口。
- `ca_pem` 是 agent 上报的自签 CA PEM（未登记时为 `null`）。桌面端**优先用 CA 建立信任**，缺失时才退回 `cert_fingerprint` 指纹 pin。

- 只有 `servers.state ∈ {active, healthy}` 且 agent 已登记 `ip` 与 `cert_fingerprint` 时才签发；否则 `409`（`not_ready` / `agent_not_registered`）。
- 令牌用**独立密钥** `AGENT_TOKEN_SIGNING_JWK` 签名（`key_id` 由 `AGENT_TOKEN_KEY_ID` 配置，不与 `CREDENTIAL_SIGNING_JWK` 共用）；`jti` 由 agent 侧记账保证一次性。

要点：

- 控制面原来的 enroll 是「服务器生成凭据、回传控制面封存」；改成「控制面生成凭据、下发给 agent」，凭据真源随之搬到控制面。
- `server_token` 每个服务器一把，可单独轮换；泄漏只影响一台机器。
- 桌面端不保存任何节点地址；调用前向控制面要「这台节点的 agent 端点 + 一次性令牌」。控制面不可达时，AI 与「智能修复」都不可用——这一点要在 UI 上明确，不是静默失败。

## 6. 鉴权

- 桌面端向控制面申请一张**短时效（60 秒）、一次性、Ed25519 签名**的令牌，内容是 `{server_id, jti, exp}`。
- 桌面端把它放进 `Authorization: Bearer`，调用 agent 的 MCP 端点。
- agent 内置控制面公钥，**离线验签**；同时检查 `jti` 未用过、`exp` 未过期、`server_id` 是自己的。
- agent 不持有任何长期密钥；控制面侧记录签发与使用（审计）。

## 7. 传输与 TLS

MCP 远端传输用 Streamable HTTP。节点没有域名、也拿不到 Let's Encrypt 证书，所以：

- **不需要购买证书**。公共 CA 签发要验证域名归属（HTTP-01 / DNS-01），裸 IP 拿不到；商业 CA 的 IP 证书按台计价、要逐年续期，不划算。方案用的是自签证书，成本为零。
- **每台节点自己生成一套 CA + leaf**，不是全局共用一张。这样攻破一台机器拿到的证书冒充不了另一台；代价是信任由我们自己管（控制面下发指纹/CA），不依赖公共 CA 背书。
- **推荐**：agent 首次启动生成自签证书，指纹随登记上报；桌面端按指纹 pin（等价于 TOFU + 固定）。控制面是唯一的指纹来源，桌面不信任任何未经控制面告知的证书。
- **已验证（2026-11-21）**：rmcp 1.8 的 `StreamableHttpClientTransport::with_client` 可以把自定义 `reqwest::Client` 注入进去，`add_root_certificate`（信任自定义 CA）与自建 rustls verifier（SHA-256 指纹 pin）都实测可用；四组对照见 `claurst-mcp-integration.md` §4.1 与 `scripts/dev/tls-probe/`。
  - 但 **claurst 的 `McpClient` 用不了**：`connect_http` 写死 `from_config`，`McpServerConfig` 没有 TLS 字段，自签证书连不上，且不改子模块无法注入。
  - 因此桌面端**直连 rmcp**（自己建 reqwest client），不复用 `claurst_mcp::McpClient`。rmcp 1.8 依赖 reqwest 0.13，Veyl 侧加依赖时注意版本一致。
  - 首版建议信任**自签 CA 文件**而不是整张证书指纹：轮换 leaf 证书时不用改桌面端信任；CA 轮换才需要控制面重新下发。
- 明文 HTTP + 令牌**不接受**：令牌是 root 级操作的凭据，必须走 TLS；`danger_accept_invalid_certs` 同样不接受（等于放弃校验）。

### 7.1 监听端点的资源边界（2026-11-30）

审计确认过一条**未鉴权、远端可重复**的可用性风险：`accept()` 的一次瞬时错误（EMFILE 等）曾让 `serve()` 返回 Err，被监督逻辑当作致命、触发 10 秒重启循环；而连接是每连接一个 spawn、握手无超时、并发无上限。现在：

- `accept` 错误只 warn + 100 ms 退避 + 继续，只有取消才退出（启动期错误仍然致命）
- TLS 握手 10 秒超时，慢连接丢弃
- 并发上限 256，拿不到槽位直接 shed（不 spawn、不阻塞 accept）；槽位随连接结束释放

**残余风险（已收窄）**：256 个槽位从握手成功一直占到连接结束。连接完成 TLS 后 10 秒内**没有任何请求到达 router**（不只是没发首字节）就断开并归还槽位；只看首字节不够——hyper-util 的 HTTP 版本嗅探在凑够 24 字节前没有计时器，发一个 `P` 再静默即可永久占槽。已发过请求的连接按正常 keep-alive 服务（空闲超过 10 秒由 hyper 的 header 超时关闭，槽位同样归还）。能持续开新连接的对端仍可占满槽位造成短时不可用，这是公网端点的固有性质：**它降级服务，不会让 agent 崩溃或重启**。

节点上的 `LimitNOFILE` 在 systemd unit 里设为 `infinity`（sing-box 与 veyl-agent 都是），所以 FD 上限不再是 1024。

## 8. 工具

只暴露两个，都不接受版本号 / URL / 哈希：

| 名称 | 参数 | 行为 |
|---|---|---|
| `rotate_credentials` | `{ reason?: "blocked" \| "user" }` | 生成新密码与端口带内的新端口 → 写配置 → `sing-box check` → 重启 → 验活（本机监听 + 出站连通）→ 成功则把新值上报控制面并返回 `{ok:true, port}` |
| `upgrade_singbox` | `{}` | 用自身 `server_token` 拉一次 desired-state → 读目标版本 → 与本机已装版本比较 → 相同返回 `upgraded:false`；不同则下载、校验 sha256、备份旧二进制、替换、重启、验活、上报 `active`，返回 `{installed, target, upgraded}` |

- 返回体**不含密码、URL 或哈希**；锁定目标版本只由控制面的 desired-state 决定，调用方无法指定。
- `upgrade_singbox` 失败时把旧二进制换回并重启，不销毁机器、不清凭据；**restore 失败时保留 `.bak` 供下次恢复**；与轮换共用同一把 busy 锁，后到返回 `agent_busy`。
- 轮换失败分两类：`retryable`（重启、验活、控制面不可达或 5xx 这类瞬时失败；进程内重试一次后仍失败即按 `fatal` 处理）与 `fatal`（配置写坏、`check` 失败、sing-box 起不来）——后者 UI 引导重建。升级的 `retryable` 包括 `agent_busy`、控制面瞬时错误与重启/验活失败；回滚也失败时才是 `fatal`，UI 引导重建。
- 不做任意命令执行、不做参数化的路径/端口选择（端口由 agent 在带内选，密码由 agent 生成）。

## 9. 端到端流程

```
用户点「智能修复」（或 AI 调用工具 → 确认卡）
  → 桌面请求控制面：签发一次性令牌 + 返回 agent 端点/指纹
  → 桌面 MCP 调用 rotate_credentials
  → agent 换端口+密码、重启、验活
  → agent 上报新值；控制面重封 credential（Worker 自己解封→重封，无需人工 key）
  → 桌面下次同步拿到新端口与密码
  → 手机端订阅刷新同样生效
```

失败：agent 返回 fatal，或调用超时 → UI 显示「自动修复失败，需要重建节点」并就地给重建入口。

升级走同一条门票通道：详情页「检查升级」→ 桌面取一次性令牌 → MCP 调 `upgrade_singbox` → agent 自拉控制面目标版本并安装 → 返回 `{installed, target, upgraded}`；失败回滚旧二进制，不销毁机器。

图形版如下。两张图都以 HEAD 的实现为准，边上标注对应接口或文件；HTTP 错误码取自 `servers.ts` 的实际返回。

### 9.1 时序图：从 cloud-init 到手机刷新

```mermaid
sequenceDiagram
    autonumber
    participant CI as cloud-init
    participant CP as 控制面 Worker
    participant AG as veyl-agent
    participant SB as sing-box
    participant UI as 桌面 App
    participant PH as 手机客户端

    CI->>AG: 下载/校验二进制 → systemd 启动（配置含 enroll_url 与 enr_…）
    AG->>CP: POST /v1/agent/enroll（Bearer enr_…，servers.ts:1044）
    alt 首次 enroll
        CP-->>AG: 200 server_id + server_token + desired(port/password/singbox) + token_public_key
    else TTL 内重放（reEnroll，servers.ts:945）
        CP-->>AG: 200 新 server_token（旧立即失效），复用旧凭据；5 分钟超过 3 次 → 429
    else 已销毁 / 已过期
        CP-->>AG: 409 destroyed / expired（仅未激活机器因 expired 被销毁）
    end

    Note over AG: MCP 控制端口在首次 apply 之前就已监听（agent/src/agent.rs:210）
    AG->>CP: POST /v1/agent/report {installing}（Bearer agt_…）
    AG->>SB: 下载/校验 sing-box → 写配置 → check → 启动（agent/src/rotation.rs:543）
    AG->>CP: POST /v1/agent/report {verifying, cert_fingerprint, ca_pem}
    AG->>SB: 验活：本机监听 + 出站探测
    AG->>CP: POST /v1/agent/report {active, port, versions}
    CP-->>AG: 200 {ok:true}（已激活则 already_active）
    Note over AG,CP: 之后不再轮询；升级由桌面端「检查升级」触发，agent 用自身令牌现拉一次 desired-state

    UI->>CP: POST /v1/servers/{id}/agent-token（账户 access token，servers.ts:1450）
    CP-->>UI: endpoint + ca_pem/指纹 + Ed25519 JWT（60s、jti）
    UI->>AG: MCP initialize（Bearer JWT；自签 CA 优先，缺失时按指纹 pin）
    AG->>AG: 离线验签 + exp + jti 未用 + server_id 匹配（agent/src/auth.rs）
    UI->>AG: tools/list → tools/call rotate_credentials {reason:"user"}
    AG->>CP: report {installing, new_port}
    AG->>SB: 写新配置 → check → 重启 → 验活
    alt 控制面接受轮换
        AG->>CP: report {rotated, port, password, cert_fingerprint}
        CP->>CP: 更新 node_port + 重封 credential + 审计（同一 D1 batch）
        CP-->>AG: 200 {ok:true, port}
        AG-->>UI: {ok:true, port}
    else 控制面拒绝 / 超时
        CP-->>AG: 409 port_out_of_band / port_taken / 5xx / 超时
        AG->>SB: 回滚旧配置（rotation.rs，restore）
        AG-->>UI: error（retryable / fatal）
    end
    UI->>CP: 同步我的服务器 → 新端口与密码
    PH->>CP: GET /v1/mobile/profile（下一次刷新）
```

### 9.2 失败分支图

```mermaid
flowchart TD
    A["cloud-init 装机"] -->|"trap: POST /v1/agent/fail（Bearer enr_…）"| F{"token 未消费且未销毁?"}
    F -->|是| FD["消费 token → 销毁 → agent.install_failed"]
    F -->|"否 409"| FX["不重复销毁（already_used / server_destroyed）"]

    E["agent 启动 enroll<br/>agent/src/agent.rs:340（ensure_identity @1060）"] --> R{"enroll 响应"}
    R -->|200| OK["持有 server_token"]
    R -->|409 destroyed| T1["终态：重建；退避 10 分钟"]
    R -->|409 expired（未激活）| T2["控制面已销毁：重建；退避 10 分钟"]
    R -->|"已激活，或 TTL 内重放 200"| RE["换发 server_token，复用凭据<br/>5 分钟最多 3 次"]
    R -->|429| RL["rate_limited：退避后重试"]
    R -->|404 unknown_token| N["长退避 10 分钟后继续重试<br/>token 未知＝已销毁/清理，节点无法自愈，应重建"]

    P["report failed<br/>servers.ts:1201"] --> PS{"当前 state"}
    PS -->|"booting / installing / verifying"| PD["写失败码 → 销毁 → 409"]
    PS -->|"active / healthy"| PR["只写 last_error + 审计 → 200 recorded"]

    Q["report active"] --> QP{"port 与 node_port 一致?"}
    QP -->|"否，且未 active"| QD["port_mismatch → 销毁"]
    QP -->|"否，但已 active"| QI["200 ignored（轮换后的旧报文）"]
    QP -->|是| QA["激活 / already_active"]

    G["MCP rotate_credentials"] --> GA["apply + verify"]
    GA -->|失败| GB["回滚旧配置；不报 failed；节点继续服务"]
    GA -->|成功| GC["report rotated"]
    GC -->|200| GD["提交新端口 + 重封凭据"]
    GC -->|"409 port_out_of_band / password_too_short / port_taken / server_destroyed"| GE["回滚旧配置"]
    GC -->|超时 / 不可达| GF["回滚旧配置"]

    H["控制面不可达"] --> H1{"agent 启动时"}
    H1 -->|有持久化 desired| H2["用 last_desired 继续服务；不再轮询"]
    H1 -->|无| H3["MCP 可用但没有配置；升级会拒绝（no config），只能重建或重启 agent 重新安装"]
    H --> H4["桌面取 agent-token 失败 → agent_token_unavailable"]

    S["state.json 丢失 / 损坏<br/>agent/src/state.rs:155"] --> S1["备份损坏文件 → 冷启动"]
    S1 --> S2{"服务器已激活，或 token 仍在 TTL 内?"}
    S2 -->|是| S3["re-enroll 换发新 server_token"]
    S2 -->|否| S4["409 expired → 销毁 → 重建（仅未激活机器）"]
```

## 10. 桌面端接入（路线 B，已由调研确认）

- 不改 `mcp_manager`（会话工具列表构造时冻结，改它会侵入主流程）。
- 新增一个原生工具 `NodeRotateCredentials`：内部**直接用 rmcp 的 client**（`with_client` + 自定义 reqwest client，信任自签 CA 或按指纹 pin）连接节点 MCP 端点，完成 `initialize → tools/list → tools/call`。不能用 `claurst_mcp::McpClient`（它写死 `from_config`，见 §6）。
- 复用现有工具的确认卡、超时、审计；AI 与界面按钮走同一个执行入口。
- 证据与备选路线见 `claurst-mcp-integration.md`。

## 11. 安全边界

- **绑定面约束**：agent 只允许绑定两个端口——控制端口 `32100` 与 sing-box 的 SS 端口。机器无 root 密码、无 SSH，能起进程的只有 agent，所以这条由代码保证，不依赖运维纪律。
- **带外入口**：cloud-init 会停用并禁用 SSH；机器出问题时**云厂商 console 仍是唯一的带外入口**。
- 控制端口暴露在公网：只接受带有效一次性令牌的 MCP 请求；`initialize` 之前即验令牌。
- 工具集只有两个（`rotate_credentials` / `upgrade_singbox`），都不接受自由参数；升级的目标版本由控制面的 desired-state 决定，调用方不能指定 URL / 版本 / 哈希。
- 令牌一次性 + 60 秒过期；同一节点并发修复只允许一个在跑。
- 所有调用记审计（谁、何时、结果）；密码与令牌不进日志。
- 控制端口不做防封（已拍板）：流量近零，被封即重建。

## 12. 已定决策

2026-11-21 产品负责人逐条拍板，全部按建议执行：

| # | 问题 | 决定 |
|---|---|---|
| 1 | TLS 是否可行 | **已验证**：rmcp 1.8 `with_client` 可注入自定义 reqwest client，加根证书与指纹 pin 均可用；claurst 的 `McpClient` 用不了，桌面端直连 rmcp（§7 / `claurst-mcp-integration.md` §4.1） |
| 2 | agent 用什么写 | **Rust 静态二进制（musl）**，独立 `agent/` 项目，systemd 管理 |
| 3 | 自更新第一版做不做 | **不做**：版本由重建决定；控制面下发期望状态时核对版本与 sha256，不一致即失败 |
| 4 | 一次性令牌的签名密钥 | **单独一把**，不共用 `CREDENTIAL_SIGNING_JWK`，便于独立轮换 |
| 5 | 修复失败的判定口径 | 超时按 retryable **重试一次**；第二次失败、`sing-box check` 失败、进程起不来 → **fatal**，UI 引导重建 |
| 6 | 存量机器 | **不迁移**：直接销毁，新机器才带 agent |
| 7 | CA 轮换怎么下发 | v1 只做「登记时下发 CA/指纹」；轮换 = agent 重新生成证书并重新登记，控制面更新记录 |

遗留（不阻塞开工，实施时补齐）：

- **已定**：GitHub Release，tag `agent-v<版本>`，资产 `veyl-agent-linux-{amd64,arm64}` + `SHA256SUMS`，发布物是裸二进制（`.github/workflows/agent-release.yml`）。
- **arm64 待补配置**：控制面目前只有一组 `AGENT_DOWNLOAD_URL` / `AGENT_SHA256`，先按 amd64；要支持 arm64 需要按架构再加一组配置。
- **已定（2026-11-22）**：`server_token` 在每次 enroll（含 TTL 内的重放换发）时重签，旧值立即失效；节点被销毁即作废。
- **已定（2026-11-22）**：`agent/` 自 `4173443` 起经过状态机、安全、可观测性三次评审，必修与应修项已按 §5 / §7 落地；遗留项（并发修复串行化、控制端口限流、arm64 第二组配置）见 `docs/status.md`。
- 期望状态里是否携带多套端口候选（本期不需要，端口由 agent 轮换时自己选）。

## 13. 验收

1. 新建一台机器：cloud-init 只装 agent；agent 完成 sing-box 安装并上报 active。
2. 断开 sing-box 服务后点「智能修复」：能重启恢复。
3. 模拟端口被封（改防火墙踢掉该端口后）：点修复 → 端口更换 → 桌面同步 → 手机刷新 → 两端恢复可用。
4. 伪造令牌/过期令牌/重放令牌：agent 拒绝，且不改变任何配置。
5. 修复失败（把 sing-box 二进制删掉）→ UI 提示重建。
