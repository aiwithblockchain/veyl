# 入网与身份模块：评审结论与验收清单

> 日期：2026-12-01
> 评审：Vera（代码与流程）、Clara（过度设计 / 不可能场景）；实现：Noah（经 singbox-agent 排期）
> 所审版本：`e3c96bd` + 工作区；修复提交 `634bce4`（后续收敛提交见下）
> 相关：`docs/design/node-agent-mcp.md` §5/§9.2、`agent/docs/agent-modules.md`、`agent/docs/cert-renewal-review.md`

---

## 1. 结论

- **P0：无。P1 一条（已修复）**：已激活机器重入网的 IP 绑定只比 IPv4，而 DO 建机开了 IPv6、agent 客户端不限制地址族，IPv6 出口的节点会永久 403 —— 恰好锁死 `state.json` 丢失后的唯一恢复路径（agent 只把 409 当终态，403 无限重试）。
- 修复：`servers.ipv6` 迁移 0021、建机写回 v6、重入网按双族归一化比较、存量行 v6 来源放行并记 `origin_ipv6_unknown`。
- 状态机、`state.json` 耐久性、token 生命周期三项评审均正确，无需改动。
- **部署顺序（硬约束）**：先 `wrangler d1 migrations apply …`，再部署 worker；顺序反了建机 UPDATE 会因缺列整条失败。

## 2. 未随本批处理的 P3

| # | 内容 | 处置 |
|---|---|---|
| 1 | IPv6 零压缩 / 前导零不归一（DO 与 CF 都守 RFC 5952，现实可接受） | 记录，以后解析成 8 组再比 |
| 2 | 「来源 v4、只知 v6」不对称分支 | 记录，ip/ipv6 同一笔写回，实际不可达 |
| 3 | 存量行放行（可持有 enrollment token 才能利用） | 记录，可选升级：`provider_id` 调 `getDroplet` 回填 |
| 4 | 后补 IP 的路径（`servers.ts` 986/1502/1990/2159）不回填 ipv6 | 记录，低优先级 |
| 5 | 403/404 非终态，无限重试（agent 侧） | 待补：403/404 走 10 分钟长退避 |
| 6 | 契约 §5/§9.2 与代码三处漂移（TTL 重放、404 退出、缺头 warn） | 待补文档 |
| 7 | `server_token` 失效后无自动重入网 | 记录，运维手册说明 |
| 8 | `apply_enrollment` 返回 bool 无人用 | 记录 |

## 3. 统计缺口（待补）

- **`enroll` 健康键**：入网/重入网失败次数与最近错误；卡住时页面本来就看不到（与 `identity_read` 同性质）。
- 控制面 `origin_ip_mismatch` 日志已带地址族与两侧地址，不再新增字段。
- 重入网次数用控制面 `agent.re_enrolled` 审计即可。

## 4. 测试缺口（待补）

- agent 的 enroll 循环没有注入缝，六条路径（首次 / 已激活重入网 / 未激活过期 / 已销毁 / 429 / 404）都测不到；建议照 `CertIssuer` 抽 `EnrollApi`，用暂停时钟覆盖退避与终态。
- 控制面已覆盖：重放、限流、已激活不销毁、IP 不符、缺 ip/缺头、404/401、sweep 三种超时；本批补了 IPv6 匹配 / 不符 / 存量放行 / 缺头不回归。

## 5. 真机验收清单（延后统一执行）

1. **IPv6 出口重入网**：在节点上确认出口族（`curl -6/-4 https://dev.veyl.dessage.xyz/cdn-cgi/trace`），删除 `state.json` 后重启 agent；预期重入网 200、token 换发、控制面 `cert_not_after` 与端口不变。若 403，记录日志里的 `origin=` / `family=` / `expected_v4|v6`。
2. **IPv6 隐私扩展风险**：若节点出口源地址随隐私扩展变化，本修复不生效（不比改动前差）；真机上专门跑一次上条，确认是否落在该情形。
3. **`/v1/agent/fail` 链路**（可选）：装机失败时 cloud-init trap 上报并销毁，不重复消费 token。
4. 真机前必须先套迁移 0021，再部署 worker。

## 6. 收尾（2026-12-01）

- 修复提交：`634bce4`（功能 + 迁移 0021）、`f4a5e0a`（按 Clara 意见收敛冗余分支 + 两处文档）。
- 评审：Vera 对两笔均判**可提交**（0 P0/P1/P2）；Clara 判**通过**（无过度设计，三处收敛已落实）。
- 遗留一句措辞漂移：`node-agent-mcp.md` §5 仍写「缺该头时放行并记 warn」，代码只放行不 warn——并入下一次契约文档批次修正，不阻塞。
- 部署尚未发生：先 apply 0021 再部署 worker；生产随统一发版。
