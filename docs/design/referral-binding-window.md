# 推荐码绑定窗口：从「新建账户」放宽到「首次付费充值前」

> 日期：2026-12-02
> 状态：**待评审**（评审通过后再排实现）
> 关联：`docs/design/referral-rewards.md`（发奖规则与数据模型）、`cloudflare/control-plane/src/referral.ts`、`cloudflare/control-plane/src/auth_email.ts`、`docs/contracts/commands.md`

## 0. 结论先行

| # | 项 | 结论 |
|---|---|---|
| 1 | 问题 | 绑定只在**新建邮箱账户**时发生；老用户补填一律静默忽略，用户拿不到任何反馈 |
| 2 | 改法 | 绑定窗口改为「**首次付费充值之前**」：`referred_by IS NULL` 且从未有过 `paid` 充值且未结算 |
| 3 | 前端不变的部分 | **仍不在客户端判断账号新旧**——账号存在性不能暴露给客户端，这是枚举预言机 |
| 4 | 新增反馈 | 新增 UI 专用命令 `my_server_referral_bind`，返回 `bound / invalid / not_eligible / disabled` |
| 5 | 新增入口 | 账户面板在「还能绑」时显示一行「有邀请码？」，由 `wallet.referral_bindable` 驱动 |
| 6 | 发奖规则 | **完全不动**：首次付费充值到账时双方各 10%，单边 $3，账本幂等 |
| 7 | 不做 | 不改绑、不解绑、不追发历史奖励、不做多级 |

一句话：**发奖逻辑保持原样，只把「什么时候允许绑」放宽到首充之前，并把结果告诉用户。**

---

## 1. 现状与问题

`auth_email.ts:288` 的闸门：

```ts
if (createdAccount) {
  await bindReferral(env, emailAccountId, body.referral_code);
}
```

`bindReferral` 内部虽然只写 `referred_by IS NULL` 的行，但调用点只看「这次验证是不是创建了账户」，所以：

1. 用户第一次登录时没填码（很常见——朋友的码往往是第二天才发过来），之后**永远没有机会绑定**；
2. 填了码的老用户看到的是「登录成功、页面没变化」，既没有奖励也没有提示，体验上是「填了但被吞了」；
3. 唯一入口在登录弹层，账户面板里没有任何补录入口。

`referral-rewards.md` §4 把这条写成了明确决策（「账户已存在一律忽略」），当时的理由是「不许补绑，避免历史充值产生争议」。但发奖本来就等首充才触发，绑定发生在首充之前并不产生任何回溯问题。

---

## 2. 新规则

**允许绑定**，当且仅当以下全部成立：

| 条件 | 检查 |
|---|---|
| 开关打开 | `REFERRAL_ENABLED` |
| 还没绑过别人 | `accounts.referred_by IS NULL` |
| 还没结算过 | `accounts.referral_settled_at IS NULL` |
| 从没有付费充值 | `NOT EXISTS (SELECT 1 FROM topups WHERE account_id = ? AND status = 'paid')` |
| 不是自己的码 | `referrer.id != account_id` |
| 码存在 | `accounts.referral_code = ?` |

**发奖规则不变**：绑定之后的第一次付费充值入账时结算，双方各 10%、单边封顶 $3、账本幂等、月上限与全局预算不变。`referral_settled_at` 仍然在结算时写入。

### 2.1 为什么是「首充之前」而不是「随时」

- 首充之后再绑，等于「已经决定付钱了再补一个折扣」，激励价值接近于零，还容易被当成套利口子；
- 「首充之前」与现有的发奖触发点天然对齐：绑定必然发生在结算之前，不需要给账本加回溯逻辑；
- `topups.status` 只有 `pending / paid / failed`，判据唯一且现成。

### 2.2 边界

- **并发（评审要求改）**：资格判断与写入必须是**同一条 UPDATE 的条件**，不能「先 SELECT 再 UPDATE」。否则两次语句之间首充可能被标记 `paid` 并完成结算（结算读到 `referred_by IS NULL` 直接跳过），随后绑定写成功——结果是「已绑定但没发奖」，且 `referral_settled_at` 也没写，下一笔充值会以第二笔为基数发奖。写库必须是一条原子语句：

  ```sql
  UPDATE accounts
     SET referred_by = ?
   WHERE id = ?
     AND referred_by IS NULL
     AND referral_settled_at IS NULL
     AND NOT EXISTS (SELECT 1 FROM topups WHERE account_id = ? AND status = 'paid')
  ```

  以 `changes` 判断结果：1 = `bound`，0 = `not_eligible`。两种交错都只有一种解释——首充先落则条件不成立、不绑定；绑定先落则结算读得到 `referred_by`、正常发奖。
- **pending 充值不阻止绑定**：判据只看 `status='paid'`。用户先建收银台、再绑码、再支付，奖励会发在这一笔上。这是明确接受的口径（绑定发生在付款之前，符合「绑定后的首笔付费充值」），不收紧。
- **`kind` 限制**：绑定只接受邮箱账户；匿名 device 账户直接 `not_eligible`，与钱包不生成推荐码的规则一致。
- **推荐人不可用**：绑定只校验码存在且不是自己；推荐人是否被停用 / 已合并，留给结算时的 `resolveTerminalAccount` 处理（解不出就只发被推荐人那份，webhook 仍 2xx），绑定阶段不额外拦截。
- **合并账户**：沿用现有 `merged_into` 解析（`resolveTerminalAccount`），绑定写在使用中的账户上。

---

## 3. 接口与契约

### 3.1 控制面新增 `POST /v1/referral/bind`

- 需要登录（邮箱账户）；body `{ code }`；
- **业务结果一律 200**：`{ status: "bound" | "invalid" | "not_eligible" | "disabled" }`——这些是「这次绑定成不成」，不是请求失败；
- **限流是另一回事，按控制面既有错误体返回**：`429`，`code = "RATE_LIMITED"`、`reason = "bind_rate_limited"`、`details.retry_after_seconds`，并登记进接口错误表（评审要求：此前「不做错误码」与 429 矛盾，这里钉死）；
- **限流机制**：复用 `rate_limits` 表与 `bumpRateLimit`（`auth.ts:63`），key 自起前缀——`referral-bind-ip:<ip>` 30 次/小时、`referral-bind-acct:<account_id>` 10 次/小时，与邮箱验证码那两把 key（`email-send:` / `email-verify:`）互不干扰。只防脚本刷日志——码空间 32⁸，暴力不可行。

`verify` 路径复用同一条判定（把 `if (createdAccount)` 换成 `if (referral_code)` + 资格检查），行为与新接口一致。

### 3.2 契约（2.109.0）

| 位置 | 变更 |
|---|---|
| §2 矩阵 | 新增第 135 行 `my_server_referral_bind` `{ code }` → `{ status }`（仅 UI） |
| §7 命令说明 | 新增一节；`my_server_login_verify` 的说明改为「新建账户**或首充之前**均可绑定」 |
| `MyServerWallet` | 新增 `referral_bindable?: boolean`（缺省 = 旧控制面，界面不显示入口） |
| §16 记录 | 2.109.0 |

`MyServerWallet.referral_bindable` 的语义：**控制面算好的可绑定状态**（含开关、绑定、结算、首充四项检查）。前端不自行推断。

---

## 4. 界面

### 4.1 登录弹层（不变）

邀请码输入框照旧，只在邮箱步骤出现；用户填了码就走同一条判定。

**已知取舍**：登录路径对绑定结果保持静默。新账户、首充前的账户会在登录时绑定成功；已首充的账户填码则什么都不会发生，界面上也没有提示（面板入口此时也不显示）。这一版接受这个静默——补反馈需要 `my_server_login_verify` 返回绑定结果，属于契约变更，留到以后；主路径靠账户面板的补绑入口。

### 4.2 账户面板（新增一行）

- 位置：邀请码块**下方**、流量块之上，沿用 hairline 分隔；
- 只在 `wallet.referral_bindable === true` 时渲染，标题一行「有邀请码？」，点开是输入框 + 「绑定」按钮；
- 提交结果就地显示一行小字：
  - `bound`：「已绑定，首次充值后你和好友各得 10%」
  - `invalid`：「邀请码无效」
  - `not_eligible`：「这个账号已经不能再绑定邀请码」
  - `disabled`：开关在**调用时**被关闭会真的返回这一支（不是不可达），界面按通用失败提示，不特别区分
- `bound` 与 `not_eligible` 之后都刷新钱包：前者 `referral_bindable` 变 false 入口消失，后者说明账号实际已不能绑，入口也该收走；
- **成功提示不能被这次刷新吃掉**：入口与输入框受 `referral_bindable` 约束，结果行只受 `bindResult` 约束——刷新把它变成 false 时，入口消失、确认文案保留，直到关闭面板或换账户；
- **换账户 / 登出**：表单内容与上一次的结果清空，不带给下一个账户（`account_id` 变化时重置）。

### 4.3 文案 key

| key | 中文 | English |
|---|---|---|
| `referral.bind.toggle` | 有邀请码？ | Have an invite code? |
| `referral.bind.submit` | 绑定 | Bind |
| `referral.bind.bound` | 已绑定，首次充值后你和好友各得 10% | Linked. After your first top-up, you and your friend each get 10%. |
| `referral.bind.invalid` | 邀请码无效 | That invite code isn't valid. |
| `referral.bind.notEligible` | 这个账号已经不能再绑定邀请码 | This account can no longer be linked to an invite code. |
| `referral.bind.tooMany` | 操作太频繁，稍后再试 | Too many attempts. Try again later. |
| `referral.bind.failed` | 绑定没成功，稍后再试 | Couldn't link the invite code. Try again later. |

`tooMany` 对应限流 429（`bind_rate_limited`），`failed` 是其余错误的兜底；输入框沿用 `referral.loginLabel`（「邀请码」）作为无障碍标签。

---

## 5. 测试

控制面：

1. 老账户、无 paid 充值、有效码 → `bound`，`referred_by` 写入；
2. 老账户、已有 paid 充值 → `not_eligible`，**不写库**；
3. **老账户通过登录路径带码**（`my_server_login_verify` 的 `referral_code`，非首次创建）→ 与接口路径同一判定，`bound`；**反向用例**：同一路径但账户已有 paid 充值 → 登录成功、不绑定、无报错（这是 `if (referral_code)` 闸门最容易回归的地方）；
4. 新建账户登录时带码 → `bound`（现行为保持）；
5. 码不存在 → `invalid`；自荐 → `invalid`；
6. `REFERRAL_ENABLED=false` → `disabled`，不写库；
7. 同一账户并发绑定两次 → 第二次 `not_eligible`（单条 UPDATE 的 `changes = 0`）；
8. **并发交错**：把账户的充值置为 `paid` 后再调用绑定 → `not_eligible`，且 `referral_settled_at` 不被改写；
9. **device 账户**调用绑定 → `not_eligible`；
10. **IP 限流**：同一 IP 第 31 次 → `429` + `reason=bind_rate_limited`；账户维度第 11 次同样拒绝；
11. 绑定后首充 → 双方各 10%，与现有结算用例一致；
12. `wallet.referral_bindable` 在四种状态下分别为 true/false/false/false；**device 账户也下发该字段，恒为 false**（`topups.ts:201` 的 wallet 对所有 kind 返回）。

客户端：

13. `referral_bindable=true` → 面板出现入口；false → 不渲染；
14. 提交三种业务结果各自显示对应文案；429 显示「操作太频繁，稍后再试」；
15. 绑定成功后入口消失、钱包余额不变（奖励在首充时才到账）。

---

## 6. 验收

1. 老账户（从未充值）登录后，账户面板出现「有邀请码？」；填有效码 → 「已绑定」，入口消失；
2. 该账户首充 $6 → 双方各 +$0.60，账单出现两条「邀请奖励」；
3. 已充过值的账户 → 面板没有入口；用接口直接调用 → `not_eligible`，库不变；
4. 登录时填错码 → 登录照常成功，无奖励，无阻断；
5. `REFERRAL_ENABLED=false` 时整块不出现，登录行为与现在一致。

---

## 7. 明确不做

- 改绑 / 解绑（绑定后不可更换）；
- 对「绑定前已经充过值」的账户补发奖励；
- 推荐码过期、渠道专属码、多级分销；
- 客户端判断账号新旧（账号枚举风险）。

---

## 8. 改动清单（实现时按这个顺序切批次）

| 层 | 文件 | 改什么 |
|---|---|---|
| 控制面 | `src/referral.ts` | 绑定判定改为单条条件 UPDATE；新增可绑定状态计算 |
| 控制面 | `src/auth_email.ts` | 登录路径的闸门从 `if (createdAccount)` 改为「带码即尝试」 |
| 控制面 | `src/topups.ts` | `wallet` 响应加 `referral_bindable` |
| 控制面 | `src/index.ts`（路由） | 新增 `POST /v1/referral/bind` |
| 控制面 | 限流 | 复用邮箱验证码的 IP 限流表 + 账户维度计数 |
| 契约 | `docs/contracts/commands.md` | 第 135 行、§7 说明、`MyServerWallet`、§16、版本 2.109.0 |
| Host | 控制面 client、`agent/commands.rs`、`tools/services.rs` | 新命令 `my_server_referral_bind`，透传 status |
| Host | `src/agent/{bridge,tauriBridge,mockAgent}.ts` | 类型与桥接、mock |
| 界面 | `src/components/AccountSurface.tsx`、`src/i18n/{zh,en}.ts` | 「有邀请码？」一行与结果文案 |

验收第 3 条（已充值账户调接口看 `not_eligible`）不要求手工取 token：用 App 内的绑定入口即可——入口本身不会出现；若要直调，用已登录设备已有的访问令牌，不要另外造账号。
