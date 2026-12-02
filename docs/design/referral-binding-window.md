# 邀请码入口与绑定：充值流程内、一次性

> 日期：2026-12-02（改版，取代同日早先的「首次付费充值之前」窗口方案）
> 状态：**待实现**
> 关联：`docs/design/referral-rewards.md`（发奖规则与配置）、`cloudflare/control-plane/src/referral.ts`、`src/components/AccountSurface.tsx`

## 0. 结论先行

| # | 项 | 结论 |
|---|---|---|
| 1 | 入口 | **只在充值面板**：点 `Top up` 后、付款前的第一行「有邀请码？」，可跳过 |
| 2 | 窗口 | **没有窗口**：任意时刻、每个账号一生一次 |
| 3 | 资格 | 开关打开、码存在、不是自己的码、还没绑过、邮箱账户 |
| 4 | 判定 | 一条原子 UPDATE，`changes` 决定 `bound` / `not_eligible` |
| 5 | 删除 | 登录弹层与账户面板的邀请码入口 |
| 6 | 取舍 | 绑定后放弃付款不特殊处理；下次付款照常结算 |

一句话：**把「什么时候能绑」这个问题删掉——入口放在了唯一相关的地方，奖品在付款时才发。**

---

## 1. 为什么取消窗口

旧方案要求「首次付费充值之前」绑定，目的是防止「已经决定付钱了再补一个折扣」。改版后奖励固定为 $0.30：

- 触发必须真付一笔款（最低 $6），收益恒为 $0.30，套利不可能正收益；
- 因此不需要用窗口去挡套利，窗口带来的四种资格状态、`referral_bindable` 的四条件判断、登录路径的静默绑定全部可以删掉；
- 入口落在充值流程里，用户在这里本来就是来付钱的，「晚绑」不再有激励问题。

---

## 2. 入口

点 `Top up` 打开充值面板，若 `wallet.referral_bindable === true`：

1. 面板第一行是「有邀请码？（可跳过）」+ 输入框 + 「绑定」按钮；
2. 提交后就地显示结果（`bound` / `invalid` / `not_eligible` / 限流），不阻断充值，用户可以继续选额度；
3. 绑定成功后本次会话收起输入区，只留成功一行；成功提示不能被随后的钱包刷新吃掉；
4. `referral_bindable === false`（已绑定 / 非邮箱 / 开关关闭）时整行不渲染。

登录弹层、账户面板都不再有邀请码入口。

---

## 3. 服务端

### 3.1 判定

```sql
UPDATE accounts SET referred_by = ?
 WHERE id = ? AND kind = 'email'
   AND referred_by IS NULL
   AND referral_settled_at IS NULL
```

绑定前先按码查推荐人：码不存在或等于自己 → `invalid`；开关关闭 → `disabled`。

### 3.2 接口

`POST /v1/referral/bind`，body `{ code }`，业务结果一律 200：`bound` / `invalid` / `not_eligible` / `disabled`。
限流 429 走控制面既有错误体（`RATE_LIMITED` / `bind_rate_limited`）：`referral-bind-ip:` 30 次/小时、`referral-bind-acct:` 10 次/小时。

`referral_bindable` 的语义收窄为「`referred_by IS NULL` 且是邮箱账户且开关打开」——不再查付费记录。

### 3.3 与结算的交错

绑定与结算都是单条语句：

- 绑定先落 → 结算读得到 `referred_by`，正常发奖；
- 结算先落（此时未绑定）→ 跳过并写 `referral_settled_at`，之后的绑定被 `referral_settled_at IS NULL` 拒绝（`not_eligible`）。

两条语句都要求 `referred_by IS NULL AND referral_settled_at IS NULL`，所以不会出现「绑成功却永远不会发奖」的死状态。

---

## 4. 已知取舍

| 取舍 | 说明 |
|---|---|
| 绑定后放弃付款 | 不特殊处理：账号已绑定，下次付款时结算一次 |
| 入口随布尔值出现/消失 | 由服务端算，客户端不推断 |
| 换账户 | 表单内容与结果在 `account_id` 变化时清空 |
| 登录路径删除 | 老客户端仍可能发送 `referral_code`，服务端忽略，不报错 |

---

## 5. 测试要点

1. 可绑定的账号打开充值面板 → 出现输入行；填有效码 → `bound`，收起并保留成功提示；
2. 已绑定账号 → 不出现输入行，接口直调返回 `not_eligible`；
3. 绑定后不付款 → 不结算；下次付款时结算且只结算一次；
4. 绑定与结算并发 → 两种交错各只有一种结果；
5. 绑定后入口消失但成功提示仍在（刷新不吃掉）；
6. 换账号后面板里没有上一账户的码或结果。
