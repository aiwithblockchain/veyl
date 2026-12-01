# 推荐奖励：首次充值双向返额度

> 日期：2026-12-01
> 状态：**待实现**（本文只定设计与验收，不改代码）
> 关联：`docs/design/payment-tiers.md`（充值档位）、`docs/design/login-and-payment.md`（登录与余额）、`docs/contracts/commands.md`（契约）、`cloudflare/control-plane/src/wallet.ts`、`cloudflare/control-plane/src/webhooks/stripe.ts`、`cloudflare/control-plane/src/auth_email.ts`

## 0. 结论先行

| # | 项 | 结论 |
|---|---|---|
| 1 | 奖励形式 | **余额额度**，不是「节点使用权」。不引入券、不绑定机型、不过期 |
| 2 | 触发条件 | 被推荐人**绑定推荐码之后的第一次付费充值**入账成功时，且该账号从未结算过推荐奖励 |
| 3 | 奖励比例 | 首次充值金额的 **10%**，单边封顶 **300 分（$3）** |
| 4 | 双向 | 被推荐人与推荐人**各得同等额度** |
| 5 | 数据模型 | `accounts` 表加 **3 列**，不新建表、不做状态机 |
| 6 | 正确性 | 账本幂等键 `(ref_type='referral', ref_id)` + Stripe webhook 重试；先记账后标记 |
| 7 | 开关 | `REFERRAL_ENABLED`，关闭时绑定与发奖都不执行 |
| 8 | 不做 | 不做多级分销、不做退款追回、不做券/权益模型 |

一句话：**被推荐人首次充值成功时，双方各得首充金额 10% 的余额，单边最多 $3；数据只加三列，发奖靠现有账本原语保证只发一次。**

---

## 1. 目标与非目标

### 1.1 目标

- 给早期渠道推广一个可追踪、可结算的激励；
- 奖励成本随收入线性变化，不存在「首单倒挂」；
- 实现尽量小：不新增表、不新增状态机、不把复杂逻辑放进支付路径。

### 1.2 非目标（明确不做）

- **多级分销**（A 邀 B、B 邀 C，A 还拿奖励）：传销结构，风险远大于收益；
- **退款/拒付追回**：首单被退概率低，追回需要负账本与状态回滚；靠封顶与月上限兜底；
- **券 / 权益模型**：不发「15 天中型节点使用权」，只发余额；
- **推荐码白名单、渠道专属码、活动码**：第一版只有「个人推荐码」一种。

---

## 2. 现有基础（不改的部分）

`wallet.ts` 的 `recordLedgerEntry` 是所有余额变动的唯一原语，已具备本文依赖的三条性质：

1. **只追加**：账本只写不改，余额是账本的结果；
2. **幂等**：同一 `(ref_type, ref_id)` 只会成功记一次，重复调用返回 `duplicate`，不会重复入账；
3. **原子**：账本行与余额更新在同一个 D1 batch 里。

Stripe webhook（`webhooks/stripe.ts` 的 `creditTopup`）在非 2xx 时会被 Stripe 重投，因此「中途失败 → 重跑 → 幂等补齐」是现成能力，不需要自己写重试。

---

## 3. 数据模型

新增迁移 `cloudflare/control-plane/migrations/0022_referral.sql`：

```sql
ALTER TABLE accounts ADD COLUMN referral_code TEXT;
ALTER TABLE accounts ADD COLUMN referred_by TEXT;
ALTER TABLE accounts ADD COLUMN referral_settled_at INTEGER;

CREATE UNIQUE INDEX accounts_referral_code
  ON accounts(referral_code) WHERE referral_code IS NOT NULL;
```

| 字段 | 含义 |
|---|---|
| `referral_code` | 自己的推荐码；惰性生成 |
| `referred_by` | 被谁的码推荐（推荐人 `accounts.id`）；注册时写一次，此后不可改 |
| `referral_settled_at` | 奖励已结算的时间；`NULL` 表示还没结算 |

**「只在第一次充值」的判定就是 `referral_settled_at IS NULL`**，不额外存充值次数。

### 3.1 推荐码生成

- 格式：`ref_` 前缀 + 8 位**小写字母与数字**（`[a-z0-9]`，去掉 `0/o/1/l` 等易混淆字符）。**不用 `randomId()` 的 base64url**——它混合大小写且含 `-`/`_`，与「统一小写比对」自相矛盾，唯一索引也区分大小写；
- **惰性生成**：在 `GET /v1/wallet` 读取时若为空则生成并落库；唯一索引冲突时重新生成重试（最多 3 次），而不是直接失败；
- 比对前只去首尾空格，**不转大小写**：码本身只有一种写法，用户输入大写视为无效；
- **只给邮箱账户（`kind='email'`）生成与下发**；匿名 device 账户不生成、不返回推荐码，也不能作为推荐人。

---

## 4. 注册与绑定

### 4.1 接口

`POST /v1/auth/email/verify` 请求体新增**可选**字段：

```json
{ "email": "...", "code": "...", "device_id": "...", "secret_hash": "...", "referral_code": "ref_ab12cd34" }
```

### 4.2 规则

1. 只有**新建邮箱账户**时处理 `referral_code`；账户已存在（老用户登录）一律忽略；
2. 码不存在、码属于自己、`REFERRAL_ENABLED=false` → **忽略，不影响登录**；
3. 写入 `referred_by`；若并发导致同一账户被写两次，以先写入为准（`UPDATE ... WHERE referred_by IS NULL`）；
4. 不允许事后补绑：登录后再传码无效；
5. **推荐码只属于 `kind='email'` 的账户**：匿名 device 账户不生成码、不能作为推荐人。这条同时堵住「用自己的 device 码绑到邮箱账户」的自荐路径；
6. 绑定发生在新建邮箱账户时。**不存在「绑定前的历史充值」**：匿名 device 账户不能充值（`topups.ts` 要求 `kind='email'`），合并也只搬 devices / orders / servers，不搬 `topups`、不并余额。所以被推荐人的第一笔充值必然发生在绑定之后。

> 设计取舍：绑定失败**不能阻断登录**。用户填错一个码不该被挡在门外，代价是错码等于没填。

---

## 5. 发奖流程

### 5.1 触发点与「首充」的准确含义

触发点：`webhooks/stripe.ts` 的 `creditTopup()` 中，在「账本入账成功或 `duplicate`」并且 `topups.status` 已置 `paid` 之后，调用：

```
await settleReferral(env, topup.account_id, topup.denomination_cents)
```

**「首次」指绑定推荐码之后的第一次付费充值**。按现有实现，这与「账户的第一笔充值」是同一件事：匿名 device 账户不能充值（`topups.ts` 校验 `kind='email'`），合并也不搬运 `topups` 与余额。保留「绑定之后」的措辞，是为了将来若允许补绑，口径不需要再改。

`duplicate` 也要调用——重投时正好由幂等补齐。

### 5.2 `settleReferral` 逻辑

```
if (!REFERRAL_ENABLED) return
row = SELECT id, kind, status, referred_by, referral_settled_at FROM accounts WHERE id = ?
if (!row || !row.referred_by || row.referral_settled_at != null) return
if (row.kind != 'email' || row.status != 'active') return
if (row.referred_by == row.id) return

reward = min(floor(cents * REFERRAL_PERCENT / 100), REFERRAL_MAX_CENTS)
if (reward < 1) return

// 推荐人可能已在合并中被并入别的账户：解析到终态；解不出就只发被推荐人那份
referrer = resolveTerminalAccount(row.referred_by)   // 沿 merged_into 走到底，可能为 null
canPayReferrer = referrer != null
  && referrer.status == 'active'
  && referrer.id != row.id
  && countSettledThisMonth(referrer.id) < REFERRAL_MONTHLY_CAP   // 软限制，见 §8

// 被推荐人那份先写；两笔都幂等。已知失败（missing_account / unavailable 等）只跳过，
// 只有 D1 真正抛异常才上抛成 5xx，让 Stripe 重投。
recordLedgerEntry(referee, +reward, kind='topup', refType='referral', refId='referee:' + refereeId)
if (canPayReferrer) {
  recordLedgerEntry(referrer.id, +reward, kind='topup', refType='referral', refId='referrer:' + refereeId)
} else {
  log(`referral_skipped referrer=...`)
}

UPDATE accounts SET referral_settled_at = ? WHERE id = ? AND referral_settled_at IS NULL
```

- `referrer` 为 `null` 或不可用时**只跳过推荐人那笔**，绝不继续解引用（否则空指针会把 webhook 打成 5xx 无限重投）；
- 月上限超限同样只跳过推荐人那笔，被推荐人照常得奖，`referral_settled_at` 照常写。

- `kind` 固定写 `"topup"`：账本 `kind` 只用于人读，账单分类看 `ref_type`（`billing_report.ts`），不需要新增枚举值；
- 推荐人那份用 `referrer.id`（合并后的终态账户）记账，`ref_id` 仍以被推荐人 id 命名，保证幂等键稳定。

### 5.3 为什么这样写就安全

- **先记账、后写 `referral_settled_at`**：中途崩溃只会导致重跑，不会出现「标记已发但没发钱」；
- **`ref_id` 稳定**：重投时第二笔返回 `duplicate`，不重复入账；
- **并发**：两个 webhook 同时到，账本唯一索引只会让一笔成功，另一笔拿 `duplicate`，都继续往下走；
- **不新增状态机**：`pending/paid` 这种状态由 `referral_settled_at` 是否为空表达。

### 5.4 边界

| 情况 | 处理 |
|---|---|
| 推荐人账户不存在 | 记日志，跳过推荐人那笔，照常写 `referral_settled_at`（避免 webhook 无限重试） |
| 推荐人已停用 / 被清理 | 同上；先沿 `merged_into` 解析到终态账户再判断 |
| 推荐人是匿名 device 账户 | 不应发生（device 不生成码）；若历史数据里存在，按「跳过推荐人那笔」处理并记日志 |
| 被推荐人是匿名账户 | 直接返回：只有邮箱账户参与结算 |
| 绑定前已有历史充值 | 不可发生（device 不能充值、合并不搬充值）；规则仍按「绑定后第一笔」定义（§5.1） |
| 首次充值金额低于 10 分 | `reward < 1`，不发，也不标记（下次合规充值还能触发） |
| 被推荐人首充失败/未支付 | webhook 不触发，不结算 |
| 首充后退款 | 不追回，`referral_settled_at` 保持已写；敞口靠封顶与月上限兜住（§8） |

---

## 6. 配置

`cloudflare/control-plane/wrangler.jsonc`（dev 与生产各一份）：

| 变量 | 默认值 | 说明 |
|---|---|---|
| `REFERRAL_ENABLED` | `"false"` | 总开关；上线时置 `"true"` |
| `REFERRAL_PERCENT` | `"10"` | 首充金额的百分比，双边各一份 |
| `REFERRAL_MAX_CENTS` | `"300"` | 单边封顶（分） |
| `REFERRAL_MONTHLY_CAP` | `"10"` | 每个推荐人每月最多结算次数 |
| `REFERRAL_DAILY_BUDGET_CENTS` | `"10000"` | 全局每日发放上限（分），两笔合计 |
| `REFERRAL_MONTHLY_BUDGET_CENTS` | `"100000"` | 全局每月发放上限（分），两笔合计 |

预算超限时记 `budget_exceeded` 日志、跳过本次结算但照常写 `referral_settled_at`：不重试，也不让预算恢复后补发一笔更大的。

- 预算与月上限都是**软限制**（先读后写），并发下可能略超一次，接受；
- 预算按 `2 × reward` 预留：推荐人那笔不发放时实际只用一份，剩余预算会偏保守地跳过整次结算——宁可少发，不越过上限；
- 任何一个预算变量写了非法值，**整体按关闭处理**（fail closed），与 `REFERRAL_PERCENT` 等变量一致；缺省则用默认值。

**默认关闭**，避免合并即生效。

关闭时 `/v1/wallet` **不返回 `referral_code`**：界面整块不渲染，避免向用户展示一个填了也不生效的功能。

---

## 7. 契约与客户端

### 7.1 契约（`docs/contracts/commands.md` 升至 `2.104.0`）

> 当前版本是 `2.103.0`（`docs/contracts/commands.md:3`）。**不要写成 2.82.0**——那是 11 月 26 日的旧条目，照写等于降版覆盖历史。

| 命令 | 变化 |
|---|---|
| `my_server_login_verify` | 入参增加可选 `referral_code?: string \| null`；旧客户端不传即无推荐 |
| `my_server_wallet` | 返回增加可选 `referral_code?: string \| null` |

两处都**只增可选字段**，旧客户端不受影响。

### 7.2 Host（`src-tauri`）

- `login_verify(email, code)` → `login_verify(email, code, referral_code)`，请求体带上该字段；
- `MyServerWallet` 透传 `referral_code`。

### 7.3 界面

#### 7.3.1 填写邀请码（`MyServerLogin.tsx`，第一步「邮箱」）

- 位置：邮箱输入框**和它的说明之后**，一行**文字按钮**「有邀请码？」（`settings-link` + `--ink-2`），默认收起；
- 点击后在按钮下方展开输入框，label「邀请码」，placeholder `ref_xxxxxxxx`，紧跟一行 12px 说明；同一个按钮变成「收起邀请码」；
- 展开时焦点直接落到邀请码输入框（用户点这个按钮就是为了填码）；收起不自动发生，切到验证码步骤再退回邮箱，已填内容保留；
- **说明分组**：邮箱说明紧跟邮箱框（6px），邀请码说明紧跟邀请码框（6px），两组之间留 10px——两句说明不能连成一段；
- **颜色**：可选入口用正文灰 `--ink-2`（hover `--ink`），不用 `--link` 品红；品红只留给真正的文字链接，否则在单色表单里会读成报错，还会压过主按钮；
- **只在 `my_server_login_verify` 时随请求提交**，不放进发码请求；
- 客户端只做 `trim()` 和 32 字符上限，不做格式校验——填错由服务端静默忽略，不阻断登录；
- 无障碍：按钮带 `aria-expanded` + `aria-controls`，输入框有 `<label>` 关联。

#### 7.3.2 展示自己的邀请码（`AccountSurface.tsx`）

- 位置：**充值块之后、流量块之前**，一条 hairline 分隔的轻量块，不打断「余额 → 充值」的主线；
- 结构：一行 `邀请码` 标签 + 等宽字体码值 + 右侧文字按钮「复制」；下方一行 12px muted 说明；
- 复制行为复用账户面板邮箱「复制」的既有实现：写剪贴板后按钮变「已复制」约 2 秒；失败时提示「复制失败，请手动选择」，同时给码值加 `user-select: all`；
- 只有 `wallet.referral_code` 非空时才渲染整块；未登录、加载中、读取失败都不渲染（不占位、不留空行）；
- 码值超长时截断显示（`ref_` + 8 位不会超），不做换行；
- 无障碍：复制按钮有 `aria-label`「复制邀请码」；「已复制」用 `role="status"` 播报。

#### 7.3.3 文案 key（中英同批）

| key | 中文 | English |
|---|---|---|
| `referral.loginToggle` | 有邀请码？ | Have an invite code? |
| `referral.loginToggleOpen` | 收起邀请码 | Hide invite code |
| `referral.loginLabel` | 邀请码 | Invite code |
| `referral.loginPlaceholder` | `ref_xxxxxxxx` | `ref_xxxxxxxx` |
| `referral.loginHint` | 你和邀请你的好友各得首充金额的 10%，单边最高 $3 | You and your friend each get 10% of the first top-up, up to $3 each |
| `referral.own.title` | 邀请码 | Invite code |
| `referral.own.hint` | 好友首次充值后，你们各得充值金额的 10%，单边最高 $3 | When a friend makes their first top-up, you both get 10% of it, up to $3 each |
| `referral.copy` | 复制 | Copy |
| `referral.copyAria` | 复制邀请码 | Copy invite code |
| `referral.copied` | 已复制 | Copied |
| `referral.copyFailed` | 复制失败，请手动选择 | Couldn't copy — select it manually |

#### 7.3.4 界面测试要点

- 登录第一步默认看不到输入框；点「有邀请码？」后出现，按钮变为「收起邀请码」，焦点落在邀请码框；
- 邮箱说明在邮箱框与邀请码入口之间，邀请码说明在邀请码框之后——两句不连成一段；
- 填了码、切到验证码步骤、再退回邮箱，码仍在；
- 不填码登录 → 请求体不带该字段（或为空），与现行为一致；
- 账户面板：有码时显示并可复制，2 秒后恢复「复制」；无码时整块不渲染；
- 剪贴板拒绝（权限被拒）→ 显示失败提示且不崩溃。

### 7.4 账单（独立类别）

推荐奖励在账单里**单独显示**，不与真实充值混在一起：

- `billing_report.ts` 的 `EntryKind` 增加 `"referral"`，`KIND_BY_REF_TYPE.referral = "referral"`；
- `TOTALS_SQL`：`topup_cents` 只算 `stripe_payment` / `dodo_payment`；新增 `bonus_cents` 只算 `ref_type = 'referral'`；
- 摘要行：`本期 充值 {topup} · 邀请奖励 {bonus} · 扣费 {charge}`；`bonus_cents = 0` 时不显示「邀请奖励」段，两种情形都带「本期」前缀；
- 明细行类别显示「邀请奖励 / Referral bonus」；
- 契约 `my_server_billing_ledger` 的 `totals` 增加可选 `bonus_cents?: number`，旧客户端忽略即可；
- 旧客户端读到未知 `kind` 时按「其他」渲染，不报错——实现时确认客户端映射有兜底。

> 取舍：相对「并入充值」多一个契约字段和一段摘要文案，换来的是用户不会把邀请奖励误认成计费错误，客服也能直接对上账本。

---

## 8. 风控

| 风险 | 措施 |
|---|---|
| 自己推荐自己 | 注册时校验 `referrer_id != referee_id`；绑定与发奖各判一次 |
| 一账号多次被推荐 | `referred_by` 只写一次（`WHERE referred_by IS NULL`） |
| 刷小号薅奖励 | 奖励只在**真实付费充值**后发放；单边封顶 $3；每推荐人每月上限 10 次 |
| 退款套利 | 第一版不追回；上限已把单次损失压到 $3/边 |
| 码被猜中 | 码为随机串，且绑定只在注册时、只影响一次奖励 |
| 开关失效 | `REFERRAL_ENABLED` 默认关闭；关闭时绑定与发奖都短路 |
| 用匿名 device 账户当推荐人 | 推荐码只对邮箱账户生成，device 账户没有码 |
| 月上限并发越界 | **软限制**：`countSettledThisMonth` 先读后写，两个被推荐人并发时可能多结算 1 次。接受，不做原子计数——上限的作用是压总量，不是精确计费 |
| 码冲突 | 惰性生成时唯一索引冲突就重新生成，最多 3 次 |
| 同一人开小号自荐 | **接受**：本质是「首单 20% 折扣」，额度成本约为面值一半，加手续费后仍为正毛利；靠全局预算与月上限封顶，不做支付工具去重（复杂度高、易误伤正常用户） |
| 拒付（chargeback） | **已知缺口**：全站没有退款/拒付处理，奖励发出后银行仍可能划走本金并收争议费。当前靠预算封顶；运营收到 dispute 后人工记负账，自动回冲列入后续 |
| 被刷时止血 | 关 `REFERRAL_ENABLED` 或调低预算；已发额度不回滚 |

**单次推荐的账面成本**（最低档 $6 首充，1GB 档 $0.40/天 vs 上游约 $0.20/天，即毛利约 50%）：

| 项 | 金额 |
|---|---|
| 用户实付 | $6.00 |
| Stripe 手续费（2.9% + $0.30） | −$0.47 |
| 用户可用服务价值（$6.00 + 双方各 $0.60 中属于他的一侧） | $6.60 |
| 上游成本（服务价值 × 50%） | −$3.30 |
| 这一单加这一次推荐后的毛利 | **≈ $2.23（37%）** |

- 额度成本 = 面值 × (1 − 毛利率)，不是面值；毛利假设变了，这个数要跟着改；
- 双方各 $3 封顶时，毛利仍为正，不会出现「首单倒挂」。

**最大敞口**：单个新账号被推荐并首充，最多送出 $6 额度（两边各 $3）；靠月上限、全局预算与开关控制总量。

---

## 9. 测试用例

服务端（`cloudflare/control-plane/test/`）：

1. 被推荐人首次充值 $6 → 双方各 +60 分，`referral_settled_at` 写入；
2. 同一账号第二次充值 → 不再发；
3. 同一 webhook 重投两次 → 只入账一次（第二笔 `duplicate`）；
4. 推荐人不存在 → 被推荐人照常得奖，推荐人跳过，`settled_at` 仍写入；
5. 自荐（码属于自己）→ 绑定时忽略；
6. 码不存在 → 登录成功但 `referred_by` 为空；
7. `REFERRAL_ENABLED=false` → 绑定与发奖都不发生；
8. 首充 $100 → 单边封顶 300 分；
9. 推荐人当月第 11 次 → 不结算；
10. 无 `referral_code` 的账户读 wallet → 惰性生成且唯一。

客户端 / 契约：

11. `my_server_login_verify` 不传 `referral_code` → 与现行为完全一致；
12. `my_server_wallet` 返回 `referral_code` → 账户面板显示并可复制；
13. 账单里 `referral` 行显示为「邀请奖励」、只计入 `bonus_cents`，不计入充值或扣费合计；
14. 匿名 device 账户读 wallet → **不生成、不返回**推荐码；
15. **防御性**：手工插入 `topups` 到 device 账户（绕过接口）再合并 → 邮箱账户不因此被当成「已充过值」，奖励仍以自己第一笔为基数（正常路径不可达）；
16. **防御性**：手工把推荐人账户置为 `merged_into` → 奖励发给终态账户，`ref_id` 仍以被推荐人命名；终态解不出时只发被推荐人那份且 webhook 返回 2xx；
17. 推荐码大小写：输入大写或含非法字符 → 视为无效，登录照常成功；
18. 首充后立即退款 → 已发奖励不追回，`referral_settled_at` 保持已写；
19. 推荐码生成命中唯一索引冲突 → 重试后拿到新码。

---

## 10. 验收标准

1. 迁移应用后 `accounts` 三列与唯一索引存在，旧数据不受影响；
2. 新账号注册时填有效码，首充后双方余额各增加首充的 10%（封顶 $3）；
3. 重复投递同一 webhook，余额不变；
4. 关闭 `REFERRAL_ENABLED` 后，新注册即使填码也不绑定、不发放；
5. `npm run typecheck` 通过，整树测试通过；
6. 契约版本 `2.104.0` 已同步：命令表、命令说明、错误表（如有新增）、变更记录。

---

## 11. 实施顺序与工作量

| 阶段 | 内容 |
|---|---|
| P1 | 迁移；`wallet.ts` 的 `refType` 联合类型加 `referral`；`billing_report.ts` 映射 |
| P2 | 注册绑定（`auth_email.ts`）+ 惰性生成推荐码（wallet 接口） |
| P3 | `settleReferral` + webhook 接线 + 配置 |
| P4 | Host 透传 + 登录页/账户页 UI + 文案 |
| P5 | 测试与契约同步 |

预估：后端约 150 行、客户端约 80 行、测试 13 例；不含评审约 1–1.5 天。

---

## 12. 上线与回滚

- 上线前 `REFERRAL_ENABLED=false`，先合并、先跑全量测试；
- 打开开关前用小号实测一单，核对账本两条与余额；
- 需要停用：把 `REFERRAL_ENABLED` 改回 `false` 即停（已发的奖励不回滚）；
- 数据回滚：三列为附加，不删除代码时不影响现有逻辑。

---

## 13. 评审意见处理（2026-12-01）

首轮评审结论为「改完再评审」，本版已处理：

| # | 意见 | 处理 |
|---|---|---|
| 1 | 【阻断】契约版本写反：当前是 `2.103.0`，`2.82.0` 是旧条目 | 改为 **2.104.0**，并在 §7.1 标注禁止写法 |
| 2 | 推荐人可为匿名 device 账户，合并/清理后静默丢失，且可自荐 | §3.1 / §4 规定只有邮箱账户生成码；§5.2 沿 `merged_into` 解析终态 |
| 3 | 伪代码字段与边界表不一致 | §5.2 的 SELECT 补 `kind` / `status`，与 §5.4 对齐 |
| 4 | 月上限非原子 | 明确为**软限制**并接受并发多结算一次（§8） |
| 5 | 「首次充值」语义与设备合并冲突 | 改为「**绑定推荐码之后的**第一次付费充值」，历史充值不返（§5.1） |
| 6 | 推荐码用 base64url 却要求小写比对 | 改为 `[a-z0-9]` 短码，不转大小写 |
| 7 | `kind` 未定 | 固定 `"topup"`，账单分类看 `ref_type`（§5.2） |
| 8 | 测试缺项 | §9 增补第 14–19 条 |
| 9 | 惰性发码的索引冲突 | 冲突时重新生成，最多 3 次（§3.1 / §8） |

第二轮复核（同日）指出第 5 条的前提与代码不符，已再修正：

- §4 第 6 条删除「历史充值随合并保留」——合并只搬 devices / orders / servers，不搬 `topups`；
- §5.1 改为：匿名 device 账户**不能充值**（`topups.ts` 要求 `kind='email'`），故「绑定后第一笔」就是账户第一笔；
- §5.4 对应行改为「不可发生」；
- §5.2 补推荐人 `null` 短路：解不出终态时只跳过推荐人那笔，不把 webhook 打成 5xx；
- 测试 15 / 16 标注为防御性手工构造用例。

**结论：可进入实现。**

### 第三轮（全量评审：代码 dvid / 设计 Alice，2026-12-01）

代码层无阻断、无应改；设计层 5 条应改，处置如下：

| 项 | 决定 |
|---|---|
| 双邮箱自荐 = 首单 20% 折扣 | **接受**：仍为正毛利，靠全局预算与月上限封顶，不做支付工具去重 |
| 无退款/拒付处理 | 文档化缺口 + 运营人工记负账；自动回冲列入后续，不在本批 |
| 成本写成固定 $3 | 改为按毛利推导的成本表（§8） |
| 账单显示为「充值」 | 改为独立类别「推荐奖励」（阶段 5b） |
| 只有全局开关 | 增加日/月预算上限（阶段 5a） |

代码侧同时收掉：被推荐人写账失败不再抛 5xx、补 3 个未测分支、契约汇总格措辞。

### 第四轮（界面复核，2026-12-01）

登录弹层截图复核后发现四个问题，已改（§7.3.1 同步更新）：

| 问题 | 处置 |
|---|---|
| 两句说明连成一段：「发 6 位验证码」与「各得首充 10%」并排，读成一条 | 邮箱说明移回邮箱框正下方，邀请码说明跟着邀请码框，各自 6px、组间 10px |
| 展开后按钮文案不变，看不出是开关、也收不回去 | 展开态文案改为「收起邀请码」 |
| 品红下划线读成报错，还压过主按钮 | 可选入口改 `--ink-2`，hover `--ink`；与节点卡 2026-11-26 同一判断 |
| 展开后还要再点一次输入框 | 展开时焦点直接落到邀请码框 |

标签去掉「（可选）」：入口默认收起本身就说明可选。
