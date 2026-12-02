# 邀请码：充值面板内的可选字段

> 日期：2026-12-02（**第三版**；同日早先的「首充之前窗口」「首屏步骤 / 安静入口 + 绑定按钮」两版作废）
> 状态：**待实现**
> 关联：`docs/design/referral-rewards.md`（发奖规则与配置）、`src/components/AccountSurface.tsx`、`src/components/MyServerTopUp.tsx`

## 0. 结论先行

| # | 项 | 结论 |
|---|---|---|
| 1 | 入口 | 充值面板里一个**可选输入字段**，默认收起 |
| 2 | 动作 | **没有「绑定」按钮**；填了码，点档位或 Other 时随下单一起提交 |
| 3 | 状态 | 码只在内存里；关面板即丢；下单后存到 `topups.referral_code` |
| 4 | 结算 | 付款成功才写账户、才发奖（见 rewards §5） |
| 5 | 用过后 | `wallet.referral_used === true` → 整行不渲染 |
| 6 | 删除 | 首屏步骤、安静入口、绑定按钮、跳过按钮、绑定结果行、`sessionStorage` 标记 |

一句话：**一个可选字段，不做任何额外动作；填了没付等于没用，用掉一次就消失。**

---

## 1. 界面

```
[ $6 ] [ $10 ] [ $25 ]
[ $50 ] [ $100 ] [ Other ]

有好友的邀请码？（可选）        ← 默认收起；点开才出现输入框
   [ ref_xxxxxxxx ]
```

- 位置：档位与「其他」之下、金额提示行之上；不与「我的邀请码」同屏并列（后者在账户面板下方，标题已明确）。
- 收起时只是一行文字按钮；展开后是输入框 + 一行 12px 说明「付款后你得一周、好友得一天」。
- 输入不做格式校验，提交后由服务端判定；无效时**就地**显示「邀请码无效，可去掉后继续付款」，不弹 toast、不阻断。
- 限流（429）同样就地提示。
- 码不持久化：关面板或换账户即丢。
- `referral_used === true`（已经用过码）时整行不渲染；`referral_used` 缺省（旧 Host / 旧控制面）时按未使用处理，允许填写。

---

## 2. 提交流程

1. 用户在面板里填码（可选）；
2. 点档位或 Other → `my_server_topup { denomination, referralCode? }`；
3. 服务端校验（`referral-rewards.md` §4.2）：
   - 通过 → 创建 CHECKOUT，码写进 `topups.referral_code`；
   - 不通过 → `400 referral_code_invalid`，前端保留面板、就地提示，用户去掉码后再点即可；
4. 付款成功 → webhook 结算（`referral-rewards.md` §5）。

**没有中间状态**：不需要"绑定成功"的确认，也不需要处理"绑定但未付款"的残留。

---

## 3. 文案

| key | 中文 | English |
|---|---|---|
| `referral.code.toggle` | 有好友的邀请码？（可选） | Have a friend's invite code? (optional) |
| `referral.code.label` | 邀请码 | Invite code |
| `referral.code.placeholder` | `ref_xxxxxxxx` | `ref_xxxxxxxx` |
| `referral.code.hint` | 付款后你得 $0.30（最低档 1 天），好友得 $2.10（最低档 7 天） | After you pay, you get $0.30 (1 day on the cheapest plan) and your friend gets $2.10 (7 days). |
| `referral.code.invalid` | 邀请码无效，可去掉后继续付款 | That invite code isn't valid. You can remove it and continue. |
| `referral.code.tooMany` | 操作太频繁，稍后再试 | Too many attempts. Try again later. |

---

## 4. 测试要点

1. 未用过码 → 面板出现可选字段，默认收起；
2. 填码后点 $6 → `myServerTopup` 收到 `referralCode`；不填时字段为 `undefined`；
3. 无效码 → 就地提示、面板不关闭、去掉码后可再次提交成功；
4. `referral_used=true` → 整行不渲染；
5. 关面板再打开 → 上次输入的码不保留；
6. 换账户 → 字段恢复（按新账户的 `referral_used` 判断）。
