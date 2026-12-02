# 推荐奖励：双向固定额度

> 日期：2026-12-02（改版；初版 2026-12-01）
> 状态：**待实现**（本文只定设计与验收，不改代码）
> 关联：`docs/design/payment-tiers.md`（充值档位）、`docs/design/login-and-payment.md`（登录与余额）、`docs/design/referral-binding-window.md`（入口与绑定）、`docs/contracts/commands.md`、`cloudflare/control-plane/src/referral.ts`、`cloudflare/control-plane/src/webhooks/stripe.ts`

## 0. 结论先行

| # | 项 | 结论 |
|---|---|---|
| 1 | 奖励形式 | **余额额度**，不是「节点使用权」。不引入券、不绑定机型、不过期 |
| 2 | 触发条件 | 被推荐人**绑定推荐码之后的第一笔付费充值**入账成功时，且该账号从未结算过推荐奖励 |
| 3 | 奖励金额 | **固定 30 分（$0.30）**，双方各一份，不随充值金额变化 |
| 4 | 绑定入口 | **只在充值流程内**（点 `Top up` 之后、付款之前）；每个账号一生一次 |
| 5 | 数据模型 | `accounts` 表三列（`referral_code` / `referred_by` / `referral_settled_at`），已在迁移 0022 |
| 6 | 正确性 | 账本幂等键 `(ref_type='referral', ref_id)` + Stripe webhook 重试；先记账后标记 |
| 7 | 上限 | **没有单推荐人月上限**；只保留全局日/月预算当熔断器 |
| 8 | 开关 | `REFERRAL_ENABLED`，关闭时绑定与发奖都不执行 |
| 9 | 不做 | 多级分销、券/权益模型、退款自动追回（改为运营规则：退款即冻结账号） |

一句话：**邀请码只在充值流程里填一次；被邀请人付款成功后，双方各得 $0.30 余额。金额固定，所以不需要比例、封顶、月上限，也不需要防套利的绑定窗口。**

### 0.1 与初版的差异（2026-12-02）

| 项 | 初版（2026-12-01） | 现在 |
|---|---|---|
| 金额 | 首充的 10%，单边封顶 $3，随金额变化 | 固定 $0.30 |
| 入口 | 登录弹层 + 账户面板补绑 | 只在充值流程内 |
| 绑定窗口 | 首次付费充值之前 | 任意时刻，一生一次 |
| 月上限 | 每推荐人每月 10 次 | 取消 |
| 防套利 | 靠窗口 + 月上限 | 靠「必须先真付款」+「每人一次」 |

改版理由：奖励金额固定之后，绑定窗口和月上限都失去意义——刷号必须先付最低 $6，收益恒为 $0.30，数学上不可能正收益；固定金额也让成本可预测（获客成本 = $0.60/人，与充值额无关）。

---

## 1. 目标与非目标

### 1.1 目标

- 给早期渠道推广一个可追踪、可结算的激励；
- 成本固定、可预测：每个被邀请的付费用户最多 $0.60（双方各一份）；
- 实现尽量小：不新增表、不新增状态机、不把复杂逻辑放进支付路径。

### 1.2 非目标

- **多级分销**：传销结构，风险远大于收益；
- **退款/拒付自动追回**：不写负账本、不自动回滚；退款由运营人工处理，同时冻结账号（§8）；
- **券 / 权益模型**：只发余额；
- **渠道专属码、活动码**：只有「个人推荐码」一种。

---

## 2. 现有基础（不改的部分）

`wallet.ts` 的 `recordLedgerEntry` 是所有余额变动的唯一原语，已具备三条性质：只追加、幂等（同一 `(ref_type, ref_id)` 只成功记一次）、原子（账本行与余额更新同一个 D1 batch）。

Stripe webhook（`webhooks/stripe.ts` 的 `creditTopup`）在非 2xx 时会被重投，因此「中途失败 → 重跑 → 幂等补齐」是现成能力。

---

## 3. 数据模型

沿用迁移 `0022_referral.sql`，不改表结构：

```sql
ALTER TABLE accounts ADD COLUMN referral_code TEXT;
ALTER TABLE accounts ADD COLUMN referred_by TEXT;
ALTER TABLE accounts ADD COLUMN referral_settled_at INTEGER;
```

### 3.1 推荐码生成

- `ref_` + 8 位小写字母数字（去掉 `0/o/1/l`），唯一索引，冲突最多重试 3 次；
- **只有 `kind='email'` 的账户有码**，惰性生成（读钱包接口时）；
- 开关关闭时不生成、不返回，否则用户看得到却绑了不生效。

---

## 4. 绑定

### 4.1 入口

**只在充值流程内**：点 `Top up` 之后、打开结账页之前，若账号还没绑过，第一行问「有邀请码？」。可跳过；填了就地校验，成功/无效立刻反馈，然后继续选额度、付款。界面细节见 §7.3。

登录弹层与账户面板**都不再有邀请码入口**。

### 4.2 规则

允许绑定，当且仅当以下全部成立：

| 条件 | 检查 |
|---|---|
| 开关打开 | `REFERRAL_ENABLED` |
| 还没绑过别人 | `accounts.referred_by IS NULL` |
| 不是自己的码 | `referrer.id != account_id` |
| 码存在 | `accounts.referral_code = ?` |
| 是邮箱账户 | `accounts.kind = 'email'` |

**不再检查「有没有付费充值」**：入口只存在于充值流程，用户在这里本来就是来付钱的；奖励触发在付款成功之后，晚绑不影响任何已发生的交易。

写入是**一条原子 UPDATE**：

```sql
UPDATE accounts SET referred_by = ?
 WHERE id = ? AND kind = 'email'
   AND referred_by IS NULL
   AND referral_settled_at IS NULL
```

以 `changes` 判断结果：1 = `bound`，0 = `not_eligible`。并发两次绑定只有一次成功；结算先落（此时未绑定、`settled_at` 已写）则绑定被拒——避免「绑成功却永远不会发奖」的死状态。

### 4.3 接口

`POST /v1/referral/bind`（已有）：

- 需要登录（邮箱账户），body `{ code }`；
- **业务结果一律 200**：`{ status: "bound" | "invalid" | "not_eligible" | "disabled" }`；
- **限流按控制面既有错误体**：429、`code=RATE_LIMITED`、`reason=bind_rate_limited`。key 前缀 `referral-bind-ip:`（30 次/小时）与 `referral-bind-acct:`（10 次/小时），与邮箱验证码的 key 互不干扰。

`my_server_login_verify` **不再处理 `referral_code`**：字段可以继续接收但忽略，避免旧客户端报错；新客户端不再发送。

---

## 5. 发奖

### 5.1 触发点

`webhooks/stripe.ts` 的 `creditTopup()` 中，在账本入账成功或 `duplicate`、且 `topups.status` 已置 `paid` 之后：

```
await settleReferral(env, topup.account_id)
```

**触发条件是「绑定之后的第一笔付费充值」**，与这是账户第几笔充值无关：充值流程里填码后放弃付款的用户，下次付款时照样触发。

`duplicate` 也要调用——重投时正好由幂等补齐。

### 5.2 `settleReferral` 逻辑

```
if (!REFERRAL_ENABLED) return
row = SELECT id, kind, status, referred_by, referral_settled_at FROM accounts WHERE id = ?
if (!row || !row.referred_by || row.referral_settled_at != null) return
if (row.kind != 'email' || row.status != 'active') return
if (row.referred_by == row.id) return

reward = REFERRAL_REWARD_CENTS              // 默认 30
needed = reward * 2

if (daySpent + needed > 日预算 || monthSpent + needed > 月预算) {
  log('budget_exceeded'); return          // 不写 settled_at：固定金额，下次付款重试
}

referrer = resolveTerminalAccount(referred_by)   // 沿 merged_into 走到底，可能为 null
canPayReferrer = referrer != null && referrer.status == 'active' && referrer.kind == 'email'
                 && referrer.id != row.id

recordLedgerEntry(referee, +reward, kind='topup', refType='referral', refId='referee:' + refereeId)
if (canPayReferrer) recordLedgerEntry(referrer.id, +reward, ..., refId='referrer:' + refereeId)

markSettled()
```

- 被推荐人那份先写；两笔都幂等；
- **预算超限不写 `settled_at`**（2026-12-02 改）：奖励已固定，预算恢复后补发也不会「更大的」；跳过本次、下次付款重试，避免用户看到「各得 $0.30」却永久拿不到；
- 推荐人解析失败或不可用：**只跳过推荐人那笔**，绝不继续解引用，照常写 `referral_settled_at` 并让 webhook 返回 2xx；
- 并发结算：另一笔已写被推荐人那份时，以账本里的实际金额为准，推荐人拿同样多（现有实现保留）；
- 已知失败（`missing_account` / `unavailable` 等）只记日志、跳过并照常收尾；只有 D1 真抛异常才上抛 5xx 让 Stripe 重投。

**删掉的部分**：百分比与封顶计算、`REFERRAL_PERCENT` / `REFERRAL_MAX_CENTS` / `REFERRAL_MONTHLY_CAP`、`countSettledThisMonth()` 及其查询。

### 5.3 为什么这样写就安全

- **先记账、后写 `referral_settled_at`**：中途崩溃只会导致重跑，不会「标记已发但没发钱」；
- **`ref_id` 稳定**（`referee:<id>` / `referrer:<id>`）：重投返回 `duplicate`，不重复入账；
- **并发**：账本唯一索引只让一笔成功，另一笔拿 `duplicate`，两边都继续；
- **不新增状态机**：`referral_settled_at` 是否为空就是状态。

### 5.4 边界

| 情况 | 处理 |
|---|---|
| 推荐人账户不存在 | 记日志，跳过推荐人那笔，照常写 `settled_at` |
| 推荐人已停用 / 被清理 | 同上；先沿 `merged_into` 解析到终态 |
| 推荐人是匿名 device 账户 | 不应发生（device 不生成码）；历史脏数据按「跳过推荐人那笔」处理 |
| 被推荐人是匿名账户 | 直接返回：只有邮箱账户参与结算 |
| 绑定后没有付款 | 不结算；下次付款时照常触发 |
| 绑定后首次付款金额很小 | 照发 $0.30（固定金额，不设门槛；最低充值 $6 已保证单笔不是 0） |
| 付款被退款 / 拒付 | 不追回已发额度；运营把该账号冻结（§8） |
| 同一账号重复绑定 | `referred_by IS NULL` 挡住，返回 `not_eligible` |

---

## 6. 配置

`cloudflare/control-plane/wrangler.jsonc`（dev 与生产各一份）：

| 变量 | 默认值 | 说明 |
|---|---|---|
| `REFERRAL_ENABLED` | `"false"` | 总开关；上线时置 `"true"` |
| `REFERRAL_REWARD_CENTS` | `"30"` | 双方各自的固定奖励（分，30 = $0.30） |
| `REFERRAL_DAILY_BUDGET_CENTS` | `"10000"` | 全局每日发放上限（分），两笔合计 |
| `REFERRAL_MONTHLY_BUDGET_CENTS` | `"100000"` | 全局每月发放上限（分），两笔合计 |

删除：`REFERRAL_PERCENT`、`REFERRAL_MAX_CENTS`、`REFERRAL_MONTHLY_CAP`。

**金额的真源只有 `REFERRAL_REWARD_CENTS`（单位：分）**：文档、配置、界面文案里的美元数字都必须由它换算（30 分 = $0.30），不得各自独立书写；控制面测试有一道守卫，会把 wrangler 两个环境的值与界面文案里的 `$0.30` 逐一对上。

- 预算按 `2 × reward` 预留：推荐人那笔没发时也用两份判断——宁可少发，不越过上限；
- 任一变量写了非法值 → **整体按关闭处理**（fail closed）；缺省用默认值；
- 开关关闭时 `/v1/wallet` 不返回 `referral_code`。

---

## 7. 契约与客户端

### 7.1 契约（`docs/contracts/commands.md` 升至 `2.111.0`）

| 位置 | 变化 |
|---|---|
| `my_server_login_verify` | **移除** `referral_code` 入参（服务端忽略旧客户端传来的该字段） |
| `my_server_wallet` | `referral_bindable?: boolean` 语义改为「还没绑定过任何码」；**新增 `referral_invite_step?: boolean`**（可绑定且从未付费充值，用于首次充值的邀请码步骤；缺省 = 旧 Host，只显示安静入口）；`referral_code` 不变 |
| `my_server_referral_bind` | 保留；`not_eligible` 的含义收窄为「已绑定过 / 非邮箱账户」 |
| §16 | 2.111.0 |

### 7.2 Host（`src-tauri`）

- `login_verify` 不再构造 `referral_code`；
- `MyServerWallet` 增加 `referral_invite_step?: boolean` 并原样透传；
- `my_server_referral_bind` 与 `referral_bindable` 不变，只是字段语义变化。

### 7.3 界面

#### 7.3.1 充值流程里的邀请码（两档：首次充值做步骤，其余做安静入口）

**A. 首次充值（`wallet.referral_invite_step === true`）**

点 `Top up` 后，面板第一屏就是邀请码步骤，金额档位在它之后：

```
有好友的邀请码吗？
填写后，你和好友在付款后各得 $0.30。

[ ref_xxxxxxxx ]  [ 绑定 ]

没有邀请码，直接充值 →
```

- 标题 15px、说明 12px muted；「绑定」是主按钮，「没有邀请码，直接充值」是文字按钮，键盘可达；
- 进入步骤时焦点落在输入框；跳过或绑定成功后进入金额页；
- 错误（`invalid` / 限流）就近显示在输入框下方，`role="alert"`，不弹 toast；
- 这是面板内的第一屏，**不再叠一层 modal**。

**B. 已付过款但还没绑（`referral_invite_step === false` 且 `referral_bindable === true`）**

金额页上方一条安静的文字入口「有好友的邀请码？」，点开就地展开输入框与「绑定」，不阻断选额度。入口仍可用（随时可绑），但不每次充值都拦一步。

**C. 已绑定 / 不可绑定**：金额页不出现任何邀请码入口。

**结果与状态**：`bound` →「已绑定邀请码，双方各得 $0.30（付款时到账）」，停在本会话；`invalid` →「邀请码无效」；`not_eligible` →「这个账号已经绑定过邀请码」；429 →「操作太频繁，稍后再试」。结果行不受钱包刷新影响（`referral_bindable` 变 false 后仍在）；换账户 / 登出清空。

#### 7.3.2 展示自己的邀请码

标题「我的邀请码」，**只在金额页渲染**（邀请码步骤里不显示），说明：「好友在充值流程里填你的码，付款后你们各得 $0.30」。

#### 7.3.3 删除

- `MyServerLogin.tsx` 的邀请码入口（按钮、输入框、自动聚焦、`aria-controls` 一并删）；
- `AccountSurface.tsx` 的「有邀请码？」补绑行（入口改为 §7.3.1）；
- 相关文案 key 清理：`referral.login*` 删除；`referral.bind.*` 保留并改文案。

#### 7.3.4 文案 key

| key | 中文 | English |
|---|---|---|
| `referral.invite.title` | 有好友的邀请码吗？ | Have a friend's invite code? |
| `referral.invite.hint` | 填写后，你和好友在付款后各得 $0.30。 | Enter it and you both get $0.30 after you pay. |
| `referral.invite.skip` | 没有邀请码，直接充值 | Continue without a code |
| `referral.bind.toggle` | 有好友的邀请码？ | Have a friend's invite code? |
| `referral.bind.label` | 邀请码 | Invite code |
| `referral.bind.placeholder` | `ref_xxxxxxxx` | `ref_xxxxxxxx` |
| `referral.bind.submit` | 绑定 | Bind |
| `referral.bind.bound` | 已绑定邀请码，双方各得 $0.30（付款时到账） | Invite code linked — you each get $0.30 (credited when you pay). |
| `referral.bind.invalid` | 邀请码无效 | That invite code isn't valid. |
| `referral.bind.notEligible` | 这个账号已经绑定过邀请码 | This account already has an invite code linked. |
| `referral.bind.tooMany` | 操作太频繁，稍后再试 | Too many attempts. Try again later. |
| `referral.bind.failed` | 绑定没成功，稍后再试 | Couldn't link the invite code. Try again later. |
| `referral.own.title` | 我的邀请码 | My invite code |
| `referral.own.hint` | 好友在充值流程里填你的码，付款后你们各得 $0.30 | When a friend enters your code at top-up, you each get $0.30 after they pay. |

---

## 8. 风控

| 风险 | 措施 |
|---|---|
| 自己推荐自己 | `referrer.id != account_id`，绑定时判一次 |
| 一账号多次被推荐 | `referred_by` 只写一次 |
| 刷小号薅奖励 | 奖励只在**真实付费充值**后发放；刷一个号成本 ≥$6、收益 $0.30，不可能正收益 |
| 退款套利 | 不自动追回；**运营规则：申请退款即冻结该账号**（`accounts.status`），冻结后不能再充值或建机 |
| 码被猜中 | 码空间 32⁸，且限流（IP 30/h、账户 10/h）只为防刷日志 |
| 开关失效 | `REFERRAL_ENABLED` 默认关闭；关闭时绑定与发奖都短路 |
| 用匿名 device 账户当推荐人 | 推荐码只对邮箱账户生成 |
| 预算被刷爆 | 全局日/月预算（默认 $100 / $1000），超限只跳过本次、不写 `settled_at`，下次付款重试 |

**单笔账**（最低档 $6 首充、毛利约 50%）：

| 项 | 金额 |
|---|---|
| 用户实付 | $6.00 |
| Stripe 手续费 | −$0.47 |
| 发出的奖励（两边各 $0.30） | −$0.60 面值，实际成本约 −$0.30 |
| 上游成本（$6 可用服务价值 × 50%） | −$3.00 |
| 毛利 | **≈ $2.23（37%）** |

固定金额让成本与充值额脱钩：充 $500 也只发 $0.60，毛利结构不会倒挂。

---

## 9. 测试用例

控制面：

1. 绑定后首次充值 $6 → 双方各 +30 分，`referral_settled_at` 写入；
2. 同一账号第二次充值 → 不再发；
3. 同一 webhook 重投两次 → 只入账一次；
4. 推荐人不存在 / 已合并 → 按终态解析，解不出只发被推荐人那份且 webhook 2xx；
5. 自荐 → `invalid`；
6. 码不存在 → `invalid`；
7. `REFERRAL_ENABLED=false` → 绑定 `disabled`、发奖不执行；
8. 充值 $500 → 仍是 30 分（不随金额）；
9. 已绑定的账号再次绑定 → `not_eligible`；
10. 绑定后未付款 → 不结算；下次付款时结算一次且只一次；
11. 预算超限 → 跳过本次、不写 `settled_at`、记日志；预算恢复后的下一次付款成功发放且只发一次；
12. 匿名 device 账户调用绑定 → `not_eligible`；
13. IP 第 31 次 / 账户第 11 次 → 429 `bind_rate_limited`；
14. 绑定与结算并发 → 两种交错都只有一种结果（绑定先落则发奖，结算先落则不绑定）；
15. `wallet.referral_bindable`：未绑定 true、已绑定 false、已结算 false、非邮箱 false。

客户端：

16. 充值面板在可绑定时出现「有邀请码？」，绑定成功后收起并保留成功提示；
17. 不可绑定时不渲染该行；
18. 登录弹层与账户面板都不再有邀请码入口。

---

## 10. 验收标准

1. 新账号登录后，充值面板出现邀请码入口；填有效码 → 「已绑定」；再付款 → 双方余额各 +$0.30；
2. 已绑定账号的充值面板不再出现入口；接口直调返回 `not_eligible`；
3. 已付款但未绑定的账号，仍可在下次充值时绑定并触发奖励；
4. 关闭 `REFERRAL_ENABLED` 时整块不出现，绑定与发奖都不执行；
5. 整树测试通过，契约版本 `2.110.0` 已同步。

---

## 11. 实施顺序

| 批次 | 内容 | 文件 |
|---|---|---|
| A | 控制面：固定金额、去掉月上限与付费条件、配置清理、登录不再绑定 | `referral.ts`、`auth_email.ts`、`topups.ts`、`wrangler.jsonc`、`test/referral*.ts` |
| B | 契约与 Host：2.110.0、`login_verify` 去掉 `referral_code` | `docs/contracts/commands.md`、`src-tauri/src/control_plane/auth.rs` |
| C | 界面：删两处入口、充值面板加一步、文案 | `MyServerLogin.tsx`、`AccountSurface.tsx`、`i18n/{zh,en}.ts`、`app.css` |

---

## 12. 上线与回滚

- 先合并代码、跑全量测试；打开开关前用测试账号走一遍「绑定 → 付款 → 双方到账」；
- 停用：`REFERRAL_ENABLED=false`（已发奖励不回滚）；
- 数据回滚：三列为附加，不删代码时不影响现有逻辑。

---

## 13. 变更记录

### 第五轮（2026-12-02，规则改版）

- 奖励从「首充 10%、单边 $3」改为**固定 $0.30、双方各一份**；
- 取消单推荐人月上限，保留全局预算；
- 绑定窗口取消：改为「任意时刻、一生一次、只在充值流程内」；
- 删除登录弹层与账户面板的邀请码入口；
- 退款改为运营规则：退款即冻结账号。
