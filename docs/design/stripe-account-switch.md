# Stripe 收款账户切换：个人账户 → 美国公司

> 日期：2026-12-01
> 状态：**已废弃（2026-12-03）**。产品决定不再保留个人账户的 live 配置，也不再做双账户切换：
> 控制面只认一对 `STRIPE_SECRET_KEY` / `STRIPE_WEBHOOK_SECRET`，公司账户就绪后直接配置这一对。
> 本文件仅作历史记录，配置以实现与 `wrangler.jsonc` 为准。
> 关联：`docs/design/payment-tiers.md`（充值档位）、`cloudflare/control-plane/src/payments/stripe.ts`、`cloudflare/control-plane/src/webhooks/stripe.ts`

## 0. 结论先行

| # | 项 | 结论 |
|---|---|---|
| 1 | 目标 | 拿 EIN 前用个人账户 release，拿到后切美国公司账户，**不停机、不漏单** |
| 2 | 做法 | 两套 secret 并存 + 一个 `STRIPE_ACTIVE_ACCOUNT` 开关；建会话只读激活的那套，webhook **依次用两套验签** |
| 3 | 数据 | **不加字段、不做迁移**：余额在我们自己的库，扣费与收款账户无关 |
| 4 | 切换 | 改一个环境变量并重发；24 小时内的旧会话靠双密钥验签正常入账 |
| 5 | 退款 | **本期不支持**：小规模测试、渠道可控，假设不退款；需要时按 `topups` 里的 session id 去两个账户各搜一次 |
| 6 | 兼容 | 未配置新变量时回落到现有 `STRIPE_SECRET_KEY` / `STRIPE_WEBHOOK_SECRET`，先发代码不炸 |

一句话：**建会话按开关选密钥，验签两把都试；不记录来源、不加表，切换只改一个变量。**

---

## 1. 目标与非目标

### 1.1 目标

- 未来约 6 周，用个人 Stripe 账户在 release 版上给少量渠道收款；
- EIN 到位、公司账户可用后，切换过程**不需要停充值**、不需要用户重新授权；
- 切换瞬间仍在进行中的 Checkout 会话（最长 24 小时）能正常回调入账。

### 1.2 非目标

- 不记录「这笔是哪個账户收的」：日常扣费不需要；退款/拒付本期按人工处理；
- 不做按账户的对账报表；
- 不迁移历史交易、不改用户余额（余额始终在控制面 D1 里）；
- 不做 Connect / 分账。

---

## 2. 现状

- 建会话：`payments/stripe.ts` 用 `STRIPE_SECRET_KEY` 调 Stripe Checkout；
- 回调：`webhooks/stripe.ts` 用 `STRIPE_WEBHOOK_SECRET` 验签后匹配 `topups` 入账；
- 入账幂等键是本地 `topups.id`，与收款账户无关。

---

## 3. 配置

新增两组变量（dev / 生产各一套，值用 `wrangler secret put` 设置，不进仓库）：

| 变量 | 说明 |
|---|---|
| `STRIPE_SECRET_KEY_PERSONAL` | 个人账户的 secret key |
| `STRIPE_WEBHOOK_SECRET_PERSONAL` | 个人账户 webhook 端点的签名密钥 |
| `STRIPE_SECRET_KEY_COMPANY` | 公司账户的 secret key |
| `STRIPE_WEBHOOK_SECRET_COMPANY` | 公司账户 webhook 端点的签名密钥 |
| `STRIPE_ACTIVE_ACCOUNT` | `personal` 或 `company`，决定**新建会话**用哪套 |

**解析规则（建会话）：**

```
company  → 需要 STRIPE_SECRET_KEY_COMPANY + STRIPE_WEBHOOK_SECRET_COMPANY 同时存在
personal → 需要 STRIPE_SECRET_KEY_PERSONAL + STRIPE_WEBHOOK_SECRET_PERSONAL 同时存在
未设置（undefined）→ 回落 STRIPE_SECRET_KEY / STRIPE_WEBHOOK_SECRET（兼容与回滚）
其他值（含空串、纯空白、大小写不符）→ fail closed，不回落
```

- **成对检查**：建会话时该账户的 secret key 与 webhook secret 必须同时配置。只有 key、没有 webhook secret，会话建出来也收不到回调，等于丢单——所以缺一个就返回 `502 checkout_unavailable`。
- **模式校验**：沿用 `retrieveCheckoutSession` 现有规则，`ENVIRONMENT=production` 只接受 `sk_live_`，dev 只接受 `sk_test_`；不匹配视同未配置。

**验签规则（webhook）：** 收集所有已配置的 webhook secret（personal、company、以及若存在的旧 `STRIPE_WEBHOOK_SECRET`），**逐个尝试**，任一通过即放行；全部失败返回现有的 `401 invalid_signature`。不做「哪把验过」的落库。

**回跳页（`/payment/return`）：** `retrieveCheckoutSession` 也改成**依次尝试两把 secret key**——切换后 24 小时内，旧账户创建的会话只能在旧 key 下查到；只用激活账户的 key 会让用户看到「查不到这笔」。

---

## 4. 切换流程

1. 个人账户先上线：配置 `*_PERSONAL`，`STRIPE_ACTIVE_ACCOUNT=personal`，重发；完整跑通一笔充值。
2. EIN 到位、公司 Stripe 账户验证通过后：配置 `*_COMPANY`，重发（此时 `ACTIVE` 仍是 personal，行为不变）。
3. 把 `STRIPE_ACTIVE_ACCOUNT` 改成 `company`，重发。**新会话进公司账户，旧会话仍能回调入账。**
4. 观察 24 小时，确认期间没有「已付款未到账」。
5. **不需要在系统里记录切换日期**：两个账户都在同一人名下、都可管控；营收划分以 Stripe 各账户自己的报表为准，系统不做。

Stripe Dashboard 侧每个账户各注册一次 webhook，指向同一个 URL，订阅现有四个事件；两个账户都把 statement descriptor 设为 `VEYL`，避免用户账单上出现两套抬头。

---

## 5. 失败模式

| 情况 | 行为 |
|---|---|
| `ACTIVE` 指向未配置的账户（缺 key 或缺 webhook secret） | 建会话返回 `502 checkout_unavailable`，不产生半截会话 |
| `ACTIVE` 是未知值 | 同上，`502`，不回落到任何账户 |
| 所有 webhook secret 都没配 | 回调返回 `401 invalid_signature`，日志记 `no_webhook_secret` |
| 回调来自旧账户 | 双密钥验签通过，按 `metadata.topup_id` 正常入账 |
| 回跳页查的是旧账户的会话 | 两把 key 依次试，仍能查到状态 |
| 同一事件重复投递 | 沿用现有事件表与账本幂等，不受影响 |

---

## 6. 测试

1. `ACTIVE=personal` 时建会话用的是个人 key；`company` 时用公司 key；
2. `ACTIVE` 指向未配置账户 → 502，不建会话；
3. 未设置 `ACTIVE` 且只有旧 `STRIPE_SECRET_KEY` → 行为与现在完全一致；
4. webhook 用个人 secret 签名、`ACTIVE=company` 时仍能入账；
5. 两套 secret 都验不过 → 401 `invalid_signature`；
6. 只配置一套 secret 时，验签不会因另一套为空而报错；
7. 激活账户只有 secret key、没有 webhook secret → 建会话 502，不产生会话；
8. `STRIPE_ACTIVE_ACCOUNT` 是未知值（如 `Personal`）→ 502，不回落；
9. 回跳页查旧账户的 session → 两把 key 依次试后能查到状态；
10. 生产环境配 `sk_test_`（或 dev 配 `sk_live_`）→ 视同未配置，建会话 502。

---

## 7. 明确不做

- 不记录收款账户、不加 `topups` / `payments` 字段；
- 不做退款与拒付自动处理（本期假设不退款；人工按 session id 到两个账户查）；
- 不做按账户的营收报表：两个账户各自的 Stripe 报表就是分账依据。

---

## 8. 上线顺序

| 步 | 动作 |
|---|---|
| 1 | 代码合并（默认行为不变，未配新变量时回落旧变量） |
| 2 | 生产：配置 `*_PERSONAL`（live）→ `ACTIVE=personal` → 重发 → 小额实测（**已完成**，Version `59e5e262`） |
| 3 | EIN 后：配置 `*_COMPANY` → 重发（ACTIVE 不变）→ 验证可建会话 |
| 4 | 切 `ACTIVE=company` → 重发 → 观察 24 小时 |

**回滚**：把 `STRIPE_ACTIVE_ACCOUNT` 变量**删除**（不要设成空串——空串会被判为未知值并 fail closed），重发即回落到旧 `STRIPE_SECRET_KEY`。前提是旧变量一直保留：它们是回滚的唯一退路，不要清理。

**dev**：不设该变量，继续使用旧 `STRIPE_SECRET_KEY`（test 模式）。新逻辑由控制面用例覆盖，不在 dev 重复配置。
