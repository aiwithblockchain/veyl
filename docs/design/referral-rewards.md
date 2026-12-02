# 推荐奖励：邀请码优惠券

> 日期：2026-12-02（**第三版**；同日早先的「绑定 + 首充」两版作废）
> 状态：**待实现**（本文只定设计与验收）
> 关联：`docs/design/referral-binding-window.md`（入口交互）、`docs/contracts/commands.md`、`cloudflare/control-plane/src/referral.ts`、`cloudflare/control-plane/src/topups.ts`、`cloudflare/control-plane/src/webhooks/stripe.ts`

## 0. 结论先行

| # | 项 | 结论 |
|---|---|---|
| 1 | 奖励形式 | **余额额度**；不引入券、不绑机型、不过期 |
| 2 | 心智 | 邀请码是**这一笔付款的优惠券**，不是一段关系；没有"绑定" |
| 3 | 触发 | **带码的那笔充值付款成功时**结算 |
| 4 | 金额 | 推荐人 **210 分（$2.10 = 最低档 7 天）**；充值人 **30 分（$0.30 = 最低档 1 天）**；固定值，与机型、充值额无关 |
| 5 | 次数 | **每个账号一生一次**；用掉即从界面消失 |
| 6 | 状态 | 下单时只把码存在 `topups` 行上；**付款成功才写 `accounts`** |
| 7 | 数据 | 复用 `accounts.referred_by` / `referral_settled_at`；`topups` 加一列 |
| 8 | 契约 | `2.112.0` |
| 9 | 不做 | 多级分销、券/权益模型、退款自动追回 |

一句话：**用户付款时顺手填一个码，付款成功后推荐人得一周、充值人得一天的额度；每个账号只能享受一次，填了没付等于没用。**

### 0.1 与第二版的差异（2026-12-02）

| 项 | 第二版 | 现在 |
|---|---|---|
| 心智 | 绑定关系 | 一次性优惠券 |
| 入口 | 首屏步骤 / 安静入口 + 「绑定」按钮 | 面板里一个可选字段，**没有按钮** |
| 奖励 | 双方各 30 分 | 推荐人 210 分、充值人 30 分 |
| 状态 | `referred_by` 预先写、`settled_at` 结算写 | 两者都在付款成功时一次写入 |
| 接口 | `POST /v1/referral/bind` | **删除**；码随 `POST /v1/topups` 提交 |
| 钱包字段 | `referral_bindable` / `referral_invite_step` | **删除**；改为 `referral_used` |

改版理由：只发一次的前提下，"绑定"没有后续价值，却要求用户多按一个按钮、系统多记一个状态；把码挂到付款上，少一层状态、少一个动作，且天然不可能重复领。

---

## 1. 目标与非目标

### 1.1 目标

- 一次获客成本固定：每个账号最多 240 分面值（推荐人 210 + 充值人 30）；
- 实现小：不新增表、不新增状态机，只加一列；
- 用户只做一个动作：付款。

### 1.2 非目标

- 多级分销；券/权益模型；退款自动追回（退款走运营冻结，§5.3）。

---

## 2. 现有基础

`wallet.ts` 的 `recordLedgerEntry` 是余额唯一原语：只追加、按 `(ref_type, ref_id)` 幂等、与余额同批原子写入。Stripe webhook 非 2xx 会被重投，天然支持"失败重跑、幂等补齐"。

---

## 3. 数据模型

### 3.1 新的迁移 `0023_topup_referral.sql`

```sql
ALTER TABLE topups ADD COLUMN referral_code TEXT;   -- 下单时携带的邀请码快照
```

- `accounts.referral_code`：每个邮箱账户自己的码（已在 0022，不变）；
- `accounts.referred_by`：谁从这个账号身上拿到了奖励（**结算时**写入）；
- `accounts.referral_settled_at`：这个账号用掉邀请码的时刻（**结算时**写入，同时作为"一生一次"的标记）。

不新增表、不新增其余列。

---

## 4. 使用邀请码（下单时附加）

### 4.1 接口

`POST /v1/topups` 请求体增加可选字段：

```json
{ "denomination": 600, "referral_code": "ref_ab12cd34" }
```

### 4.2 创建时的校验

| 条件 | 不满足时 |
|---|---|
| 开关打开 | 忽略该字段（不报错），按无码下单 |
| 码存在 | `400 INVALID_ARGUMENT`（`details.reason = "referral_code_invalid"`，不新增错误码） |
| 不是自己的码 | 同上 |
| 该账号还没用过码（`referral_settled_at IS NULL`） | 同上 |

校验通过后**只把码写进 `topups.referral_code`**，不写任何账户状态。用户放弃付款，码原样可用。

### 4.3 为什么不在创建时写账户

- 创建到付款之间可能放弃，提前写账户等于白白消耗一次机会；
- 付款成功是唯一可靠的"真的发生了"的信号；
- 少一次写、少一处并发。

---

## 5. 发奖（webhook 结算）

### 5.1 触发点

`webhooks/stripe.ts` 的 `creditTopup()`：账本入账成功或 `duplicate`、且该笔 `topups.status` 已置 `paid` 之后：

```
await settleReferral(env, topup)
```

### 5.2 逻辑

```
if (!REFERRAL_ENABLED) return
code = topup.referral_code; if (!code) return

referee = SELECT id, kind, status, referred_by, referral_settled_at
          FROM accounts WHERE id = topup.account_id
if (!referee || referee.kind != 'email' || referee.status != 'active') return
if (referee.referral_settled_at != null) return          // 已经用过

referrer = SELECT id FROM accounts WHERE referral_code = code
if (!referrer || referrer.id == referee.id) return

needed = REFERRER_REWARD_CENTS + REFEREE_REWARD_CENTS    // 210 + 30 = 240
if (daySpent + needed > 日预算 || monthSpent + needed > 月预算) {
  log('budget_exceeded'); return                          // 不认领、不标记，码仍可用
}

// 原子认领：只有一笔付款能把这个账号的码用掉
claimed = UPDATE accounts SET referred_by = ?, referral_settled_at = ?
          WHERE id = ? AND referred_by IS NULL AND referral_settled_at IS NULL
if (changes != 1) return

recordLedgerEntry(referee,  +REFEREE_REWARD_CENTS,  refType='referral', refId='referee:'  + referee.id)
recordLedgerEntry(referrer, +REFERRER_REWARD_CENTS, refType='referral', refId='referrer:' + referee.id)
```

- 两笔都幂等；推荐人那一笔写不进去（账户被删/停用）只记日志，不影响被推荐人；
- 推荐人沿 `merged_into` 解析到终态账户；解不出则跳过推荐人那笔；
- 认领与写账本之间崩溃：认领已写、奖励没发，重投时 `settled_at` 已有值 → 不再发。可接受（宁可少发不重发），记日志。

### 5.3 边界

| 情况 | 处理 |
|---|---|
| 码无效 / 自己的码 | 下单时 400，前端就地提示，去掉码可继续付款 |
| 带码下单但没付款 | `topups` 行过期，账户状态不变，码还能用 |
| 同一账号第二笔带码 | 下单时 `referral_code_invalid`（经查 `settled_at` 非空） |
| 两笔同时带码、同时付款 | 只有一笔认领成功；另一笔不发 |
| 预算超限 | 不认领、不标记；用户下次付款还能用 |
| 推荐人已合并 / 停用 | 按终态账户发；解不出只发充值人那份 |
| 付款后退款 / 拒付 | 不追回已发额度；运营冻结账号（§8） |
| device 账户 | 不能充值，不会走到这里 |

---

## 6. 配置

`cloudflare/control-plane/wrangler.jsonc`（dev 与生产各一份）：

| 变量 | 默认值 | 说明 |
|---|---|---|
| `REFERRAL_ENABLED` | `"false"` | 总开关 |
| `REFERRAL_REFERRER_REWARD_CENTS` | `"210"` | 推荐人奖励（分）：$2.10 = 最低档 7 天 |
| `REFERRAL_REFEREE_REWARD_CENTS` | `"30"` | 充值人奖励（分）：$0.30 = 最低档 1 天 |
| `REFERRAL_DAILY_BUDGET_CENTS` | `"10000"` | 全局每日发放上限（分），一笔券合计 240 |
| `REFERRAL_MONTHLY_BUDGET_CENTS` | `"100000"` | 全局每月发放上限（分） |

- **金额的真源只有这两个 CENTS 变量**：文档、配置、界面文案里的美元数字必须由它们换算（210 分 = $2.10，30 分 = $0.30），不得各自独立书写；守卫测试会把 wrangler 值与界面文案逐一对上。
- 任一变量非法 → 整体按关闭处理（fail closed）。

---

## 7. 契约与客户端

### 7.1 契约（`docs/contracts/commands.md` 升至 `2.112.0`）

| 位置 | 变化 |
|---|---|
| `my_server_topup` | 入参增加可选 `referralCode?: string`；控制面返回 400 `referral_code_invalid` 时透传 |
| `my_server_referral_bind` | **删除**（命令、§2 矩阵行、§7 小节） |
| `my_server_wallet` | **删除** `referral_bindable`、`referral_invite_step`；**新增** `referral_used?: boolean`（**用过邀请码、开关关闭、或 device 账户**都为 true——界面据此隐藏输入行）；`referral_code` 保留 |
| §16 | 2.112.0 |

### 7.2 Host

- `my_server_topup` 接受可选 `referralCode` 并放进请求体；
- 删除 `my_server_referral_bind` 命令与桥接；
- `MyServerWallet` 去掉两个旧字段、加 `referral_used`。

### 7.3 账单

账本结构不变：`ref_type='referral'` 仍是唯一类别，`bonus_cents` 口径不变。展示层把这一条**拆成两种角色**：

- `my_server_billing_ledger` 的每条明细增加可选 `role?: "referrer" | "referee"`，由控制面从 `ref_id` 前缀推导（`referrer:` / `referee:`）；
- 界面：`role=referrer` →「邀请好友所得」；`role=referee` →「被邀请奖励」；缺省（旧 Host）→「邀请奖励」；
- 摘要行不变，仍是一行「邀请奖励」合计——拆分只影响明细的类别文案。

---

## 8. 界面

### 8.1 充值面板

面板只有档位与「其他」，没有邀请码行：

```
[ $6 ] [ $10 ] [ $25 ]
[ $50 ] [ $100 ] [ Other ]
```

点档位或 Other 之后，若账号还能用码（`referral_used === false`），先弹一个**小对话框**：

```
有好友的邀请码吗？
付款成功后，你的余额会多 $0.30（够最低档用 1 天）。

邀请码
[ ref_xxxxxxxx ]
              [ 跳过，直接支付 ]   [ 使用邀请码并支付 ]
```

- 对话框只讲填码人自己得多少；码主的 $2.10 在 §8.2 的「我的邀请码」卡片里讲，两边不混；

- 两个按钮都是明确动作：跳过＝不带码下单，提交＝带码下单，选完直接进收银台；
- 无效码：对话框**不关闭**，就地显示错误，可改正后重试或直接跳过；
- 关对话框（Esc / 关闭）＝不下单；
- 「跳过」默认只影响这一次（下次点金额还问）；勾上「下次不再提醒」再跳过，才按账户记在本机，之后不再弹（重启也保留）——是否被打扰由用户自己决定；
- 只有 `referral_used === false` 才弹；`true`（用过、开关关闭）与**缺省**（旧 Host / 旧控制面，无法确认）都不弹——避免把码发给不认它的控制面、静默丢奖励；
- 对话框复用现有 `modal` 样式与焦点陷阱，不新增 CSS。

### 8.2 展示自己的邀请码

账户面板保留「我的邀请码 + 复制」，说明：「好友用你的码付款后，你得 $2.10（最低档 7 天），好友得 $0.30（最低档 1 天）」。

### 8.3 文案 key

| key | 中文 | English |
|---|---|---|
| `referral.dialog.title` | 有好友的邀请码吗？ | Have a friend's invite code? |
| `referral.dialog.hint` | 付款成功后，你的余额会多 $0.30（够最低档用 1 天）。 | After you pay, you get an extra $0.30 in balance (1 day on the cheapest plan). |
| `referral.dialog.skip` | 跳过，直接支付 | Skip and pay |
| `referral.dialog.submit` | 使用邀请码并支付 | Use code and pay |
| `referral.dialog.neverAsk` | 下次不再提醒 | Don't ask again |
| `referral.dialog.invalid` | 邀请码无效，请检查后重试。 | That invite code isn't valid. Check it and try again. |
| `referral.dialog.tooMany` | 操作太频繁，稍后再试。 | Too many attempts. Try again later. |
| `referral.code.label` | 邀请码 | Invite code |
| `referral.code.placeholder` | `ref_xxxxxxxx` | `ref_xxxxxxxx` |
| `referral.own.title` | 我的邀请码 | My invite code |
| `referral.own.hint` | 好友用你的码付款后，你得 $2.10（最低档 7 天），好友得 $0.30（最低档 1 天） | When a friend pays with your code, you get $2.10 (7 days on the cheapest plan) and they get $0.30 (1 day). |

---

## 9. 测试

控制面：

1. 带有效码充值 $6 → 双方账本 +210 / +30，`referred_by` 与 `settled_at` 写入；
2. 不带码 → 不发奖，账户无变化；
3. 带码下单但 webhook 未到 → 账户无变化，码仍可用；
4. 同一账号第二次带码 → 下单 400 `referral_code_invalid`；
5. 自己的码 → 400；不存在的码 → 400；
6. 两笔带码同时结算 → 只发一次；
7. 预算超限 → 不认领、不写 `settled_at`，下次仍可发；
8. 推荐人合并 / 停用 → 按终态发或只发充值人；
9. 开关关闭 → 忽略码、不发奖；
10. `wallet.referral_used`：用过 true、没用过 false、**device 恒 true**（没有码可用，界面不弹对话框）；
11. 配置守卫：wrangler 两处 210/30，与界面文案互相钉住（对话框只出现 `$0.30`，码主卡片 `$2.10` 在前）。

界面：

12. 带码提交时 `myServerTopup` 收到 code；不带码只走「跳过」；`referral_used !== false` 时点金额不弹框；
13. 无效码 → 对话框不关闭、就地提示，可改正或跳过；
14. 对话框只讲填码人自己的 $0.30，不出现码主的 $2.10；
15. 跳过默认不记忆（下次点金额还弹）；勾「下次不再提醒」后按账户持久化，同账户不再弹。

---

## 10. 验收

1. 新账号点金额弹出对话框；填 A 的码 → 付款 $6 → A +$2.10、本人 +$0.30；
2. 同一账号再充值：只点跳过还会弹，勾过「下次不再提醒」才不再弹；
3. 带码但放弃付款 → 码没被消耗，下次付款仍可领；
4. 关闭开关 → 不弹，带码也不发。

---

## 11. 实施批次

| 批次 | 内容 | 文件 |
|---|---|---|
| A | 控制面：下单带码、结算认领、配置、钱包字段、删 bind | `topups.ts`、`referral.ts`、`webhooks/stripe.ts`、`wrangler.jsonc`、`index.ts`、测试 |
| B | 契约 2.112.0 + Host：删 bind 命令、topup 带 code、钱包字段 | `commands.md`、`src-tauri/*`、`src/agent/*` |
| C | 界面：点金额后的小对话框、删内联字段/绑定按钮、文案 | `InvitePromptDialog.tsx`、`MyServerTopUp.tsx`、`AccountSurface.tsx`、`i18n/*`、测试 |

---

## 12. 上线与回滚

- 先合并、跑全量测试；开关关闭时行为与无推荐完全一致；
- 停用：`REFERRAL_ENABLED=false`（已发奖励不回滚）；
- 数据回滚：只多一列 `topups.referral_code`，不删代码不影响现有逻辑。

---

## 13. 变更记录

### 第三版（2026-12-02，优惠券模型）

- 去掉"绑定"：码随下单提交，付款成功才结算；
- 奖励改为推荐人 210 分（最低档 7 天）、充值人 30 分（最低档 1 天）；
- 删除 `POST /v1/referral/bind`、`referral_bindable`、`referral_invite_step`；
- 契约升 2.112.0。

### 第二版（2026-12-02，当日早先）

- 固定 $0.30 双方各一份；绑定窗口取消；入口在充值面板；后修正 300 分 → 30 分的单位错误。
