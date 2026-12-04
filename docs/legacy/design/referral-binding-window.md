# 邀请码：点金额后的小对话框

> 日期：2026-12-02（**第四版**；同日早先的窗口方案、首屏步骤、内联字段三版作废）
> 状态：**待实现**
> 关联：`docs/design/referral-rewards.md`（发奖规则与配置）、`src/components/InvitePromptDialog.tsx`、`src/components/MyServerTopUp.tsx`

## 0. 结论先行

| # | 项 | 结论 |
|---|---|---|
| 1 | 入口 | 点档位或 Other 之后弹一个小对话框，两个明确动作：跳过 / 使用邀请码并支付 |
| 2 | 时机 | 在"用户已经决定买多少"之后，下一步就是收银台，不存在"不知道该点什么" |
| 3 | 状态 | 码只在对话框内存里；不落任何持久状态；关掉对话框＝不下单 |
| 4 | 弹的条件 | 只有 `wallet.referral_used === false` 才弹；`true`（用过/开关关闭）与缺省（旧 Host）都不弹 |
| 5 | 跳过 | 默认只跳过这一次；勾上「下次不再提醒」才按账户记在本机（重启 App 也保留） |
| 6 | 结算 | 付款成功才写账户、才发奖（见 rewards §5） |

一句话：**用户点完金额才问一句，回答跳不跳过都直接进付款；问完这一次（本次会话）就不再烦。**

---

## 1. 界面

```
[ $6 ] [ $10 ] [ $25 ]        ← 面板本身只有档位，没有邀请码行
[ $50 ] [ $100 ] [ Other ]

点任意档位/Other 后：

┌ 有好友的邀请码吗？ ─────────────┐
│ 付款成功后，你的余额会多 $0.30    │
│ （够最低档用 1 天）。             │
│                                   │
│ 邀请码                            │
│ [ ref_xxxxxxxx                  ] │
│ ☐ 下次不再提醒                    │
│      [ 跳过，直接支付 ] [ 使用邀请码并支付 ] │
└───────────────────────────────────┘
```

- 只讲填码人自己得多少：对话框里不出现码主的 $2.10（在「我的邀请码」那张卡片里讲）；
- 「跳过」默认只影响这一次（下次点金额还会问）；勾上「下次不再提醒」再跳过，才按账户记在本机，之后不再问；
- 复用现有 `modal-backdrop--top` / `modal--confirm` 与焦点陷阱，**不新增 CSS**；
- 打开时焦点落在输入框；Esc / 关闭 = 取消，不下单；
- 主按钮在输入为空时禁用；提交时 trim；付款进行中两个按钮都禁用；
- 无效码（400 `INVALID_ARGUMENT` + `referral_code_invalid`）：对话框**不关闭**，就地显示错误，可改正后重试或直接跳过；限流同理；
- 「跳过」默认只影响这一次；勾上「下次不再提醒」再跳过，才记 `localStorage`（按 `account_id`），之后点金额不再弹，重启也保留。

---

## 2. 提交流程

1. 点档位或 Other；
2. 若 `referral_used === false` 且本会话未跳过 → 打开对话框；
   - 跳过 → `my_server_topup { denomination }`；
   - 提交 → `my_server_topup { denomination, referralCode }`；
3. 服务端校验（rewards §4.2）：通过则建 CHECKOUT 并把码写进 `topups.referral_code`；不通过则 400，对话框保持；
4. 付款成功 → webhook 结算（rewards §5）。

**没有中间状态**：不产生"已绑定但未付款"的残留。

---

## 3. 文案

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

---

## 4. 测试要点

1. `referral_used === false` 时点金额才弹；`true`/缺省时点金额直接下单；
2. 跳过（未勾不再提醒）→ 不带码下单，下次点金额还会弹；勾上再跳过 → 本机记住，不再弹；
3. 提交 → 带 trim 后的码下单；
4. 无效码 → 对话框保留并显示错误，可改正或跳过；
5. Esc/关闭 → 不下单；
6. 打开时焦点在输入框；空码主按钮禁用；付款中两按钮禁用。
