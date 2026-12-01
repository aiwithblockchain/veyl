# 端口服务（MCP 监听端点）：评审结论与验收清单

> 日期：2026-12-01
> 评审：Vera（代码与流程）、Clara（过度设计 / 不可能场景）
> 所审版本：`6ea3986`；修复提交 `78dd147`（agent）、`ea53dd7` / `a7ec199`（控制面测试）、`23ae1c6`（设计文档）
> 相关：`docs/design/node-agent-mcp.md` §6/§7、`agent/docs/agent-health.md` §5、`docs/design/ops-platform-rollout.md` §1/§10.1

---

## 1. 结论

- **P0/P1：无。代码侧可收尾。** 鉴权链（双钥匙、能力由钥匙决定、allowlist 默认拒绝、业务票消费 jti / 运维票不消费、server_id/exp/alg 校验）正确。
- **P2 两条均为上线前置，不是代码缺陷：**
  1. 运维公钥只在 enroll/re-enroll 下发，`/desired-state` 不带——必须先配 `OPS_TOKEN_PUBLIC_JWK` 再发版/建机；已入网节点需重入网或重建。已写入 `ops-platform-rollout.md` §10.1.1 与 `agent-health.md` §5.1。
  2. 网页直连要求浏览器先安装统一根证书；rollout 文档已更正，P9 从「可选」提为「前置」。
- Clara：无过度设计；连接上限、握手超时、退避、限频都针对真实威胁。

## 2. 本轮改动（已提交）

| 提交 | 内容 |
|---|---|
| `78dd147` | 首请求 10 秒超时替代首字节守护；批体一律 400；回显/日志截 64；`exp` 30 秒容差并与 jti 修剪对齐；`get_status.listener`（连接/shed/accept 失败/握手超时/gate 拒绝按原因）；`admin_origin` 可配并启动校验；删死代码；20 处锁 `into_inner`；单次 JSON 解析；文档同步 |
| `ea53dd7` | 控制面：agent-token 失败分支测试；缺签名钥/KEY_ID 对齐 503 |
| `a7ec199` | 控制面：agent-token 鉴权失败 401 直测 |
| `23ae1c6` | 设计文档：浏览器根证书前置、运维公钥下发顺序 |

## 3. 评审中修掉的问题

- **P1（本批回归）**：30 秒时钟容差与 jti 修剪不同步，导致过期业务票在窗口内可重复使用 → 两处修剪改为 `exp + 容差`，补「窗口内只能消费一次」用例。
- **P2**：首字节守护只挡零字节连接（发 1 字节 `P` 即可永久占槽）→ 改为「首请求到达」标志 + 10 秒超时，覆盖 h1、半截 preface；h2 未编译，若启用需重评（已留注释）。
- 回环放行从字符串前缀改为精确 host 匹配，防止 `localhost.evil.com` 绕过。

## 4. 已知边界

- h2 未启用：preface 由 hyper-util 直接拒绝，首请求守护的覆盖范围以此为前提。
- keep-alive 空闲连接由 hyper 的 header 超时关闭（既有行为，文档已写明）。
- `listener` 是进程级计数，重启归零；不是健康键。
- 业务票 `jti` 落盘在持锁下整表重写 + fsync，毫秒级、频率低，接受。
- **单测覆盖不到的计数**：`shed_total` 需要 257 个并发连接才能触发、`handshake_timeouts` 需要 10 秒不握手的连接，均未写单测；只在真机上观察。
- **首请求超时的副作用**：TLS 完成后超过 10 秒才发第一个请求的客户端会被断开。正常 rmcp 客户端不会这样，但弱网/冷启动需在真机留意。
- `serve_http` 内部的 `connection_builder(FIRST_REQUEST_TIMEOUT)` 用的是常量而非入参（生产两者相等）；将来若参数化更短超时，注意两处同步。

## 5. 真机验收清单（延后统一执行）

1. **桌面 rmcp 真实 TLS**：一次性票 + 自签/统一根证书，`initialize`、`tools/list`、`get_status` 全链路。
2. **浏览器直连**：装统一根后 `fetch(https://IP:32100/mcp)` 可用（含先导航过警告再 fetch 的路径）；未装根时明确失败且页面有指引。
3. **Access → `/ticket`**：真实登录下签运维票，`get_status` 可读、`upgrade_singbox` 被拒。
4. **槽位与拒绝**：构造 256 个「握手后静默」连接，确认 10 秒内被回收、`listener.shed/gate_rejections` 计数正确。
5. **时钟偏差**：节点时钟快/慢各 20 秒，验证合法票在容差内通过、过期票被拒且归因为 `expired`。
