# 账户与支付 · 设计

> 依据：`src/agent/bridge.ts`（Account / Wallet / Topup / BillingLedger 类型）、`src/components/AccountSurface.tsx`、
> `BillingLedgerTable.tsx`、`MyServerTopUp.tsx`、`MyServerLogin.tsx`、`InvitePromptDialog.tsx`、`src/myservers/useMyServers.ts`；
> 控制面：`cloudflare/control-plane/src/auth_email.ts`、`auth.ts`、`topups.ts`、`payments/stripe.ts`、
> `webhooks/stripe.ts`、`wallet.ts`、`traffic.ts`、`traffic_cycle.ts`、`traffic_pool.ts`、`referral.ts`、`billing.ts`；
> 契约：`commands.md 2.118.0`（§7.18、7.36、7.39）、`events.md 2.32.0`（§4.22、4.23、4.27、4.32）。

金额一律 USD 分；所有「X 分（$Y）」满足 X = Y × 100。

## 1. 数据模型

- `accounts`：`id`、`kind`（`email` / `device`）、`status`（`active` / `blocked`）、`referral_code`、`referred_by`、`referral_settled_at`。
- `devices`：`device_id`（`dev_…`）、`secret_hash`、绑定的 `account_id`、平台与版本；不存明文 secret。
- `refresh_tokens`：哈希、设备、过期、轮换与重放族；access 过期自动刷新。
- `wallet_ledger`：`kind`（`topup` / `charge` / `adjustment` / `snapshot`）、`amount_cents`（正入账、负扣费）、
  `ref_type` / `ref_id`、备注、时间；**只追加**。
- `topups`：账户、金额、状态（`pending` / `paid` / `failed`）、创建 / 支付时间、邀请码。
- `payments` / `webhook_events` / `unmatched_payments`：支付记录、事件去重、无法匹配的支付。
- `BillingLedger`：余额、币种、窗口天数、是否截断、合计（充值 / 奖励 / 扣费）、条目。
- `TrafficPool`：本周期账号已用与已释放额度。

## 2. 登录与设备

- 验证码：6 位，`sha256(code + ":" + email)` 落库；TTL 300 秒；60 秒冷却；单码最多 3 次尝试。
- 限流：按 IP 每小时发送 10 次、验证 20 次；超限返回 `RATE_LIMITED`。
- 登录成功：设备与账户绑定；签发 access + refresh；refresh 轮换，旧 token 在 60 秒宽限内可赎回，
  超出或更早的 token 重放会让整族失效。
- 一台设备同一时刻只绑定一个账户；换邮箱需先退出当前账户（`accountConflict`）。
- 设备被停用（`device_revoked`）或账户被封禁（`account_blocked`）不自动恢复：
  前者需退出并重新注册设备，后者需换账户。
- 设备身份丢失（本地不可解密）：报 `auth_required` / `device_identity_lost`，用户显式「重新注册设备」；
  旧账户下的服务器仍在云端并继续计费，本地记录只读。
- 会话 30 天；到期或 refresh 失效后重新登录。
- 登录态结束（登出 / refresh 失效）会清理本地 `owned` 节点（`my_servers_forget_owned`），
  免费节点、本地配置与自定义节点保留。

## 3. 充值

- 金额校验：整数分、必须是整美元（`cents % 100 === 0`）、在 600–50000 分（$6–$500）内。
- 快捷档：600 / 1000 / 2500 / 5000 / 10000 分（$6 / $10 / $25 / $50 / $100）；档位不是支付白名单。
- 手续费口径：美国 LLC、USD 计价、美国境内卡 **2.9% + $0.35**（Stripe 处理费 2.9% + $0.30，加上 Radar Standard 按笔 $0.05；Radar 以独立 `Stripe fee` 行在 1–2 天后入账）；需要换汇时另加约 1%。按 2.9% + $0.35 计算：

  | 充值金额 | 手续费 | 占比 |
  |---|---|---|
  | $6.00（600 分） | $0.52（52 分） | 8.7% |
  | $10.00（1000 分） | $0.64（64 分） | 6.4% |
  | $25.00（2500 分） | $1.08（108 分） | 4.3% |
  | $50.00（5000 分） | $1.80（180 分） | 3.6% |
  | $100.00（10000 分） | $3.25（325 分） | 3.3% |
  | $500.00（50000 分） | $14.85（1485 分） | 2.97% |
  | 自定义示例 $36.00（3600 分） | $1.39（139 分） | 3.9% |

  本表只列支付手续费，不含 DigitalOcean 日成本、推荐奖励、流量超支与退款/拒付；实际毛利取决于用户把余额花在哪种机器上。Radar 按笔 $0.05 低于月付套餐门槛（$10/月含 200 笔），每月成功交易超过 200 笔后再评估月付。
- 创建 `topups` 行（`pending`）→ Stripe Checkout（`price_data`，不预建 Product/Price）→ 返回 `checkout_url`。
- 客户端只负责打开浏览器与等待；**客户端轮询不触发入账**。
- Webhook：
  - `checkout.session.completed` 且 `payment_status = paid` → 入账；
  - `checkout.session.async_payment_succeeded` → 入账（异步支付方式先 completed(unpaid) 时不入账）；
  - `async_payment_failed` / `checkout.session.expired` → 充值单标 `failed`，不入账。
- 入账：同一 `(ref_type, ref_id)` 只成功一次；webhook 事件按 `id` 去重；重复事件不重复加钱。
- 无法匹配的支付进 `unmatched_payments`，不影响余额；由运维处理。
- 邀请码随充值单携带；付款成功后尝试结算邀请奖励。
- 收银台创建失败（未配置、上游失败、无回跳地址）返回稳定原因；**失败不扣钱**。
- 收款主体由控制面配置 `STRIPE_ACTIVE_ACCOUNT` 选择（当前 `personal`）；切换是部署配置，界面没有入口。

## 4. 钱包与账本

- 余额 = 账本合计；先写账本、再改余额，两条在同一 D1 batch 事务里。
- 幂等：同一 `(ref_type, ref_id)` 只记一次；重复写入返回 duplicate，不再改余额。
- `ref_type` 覆盖：`stripe_payment`、`order`、`server_day`、`server_traffic`、`server_refund`、`referral`、`snapshot`、`manual`。
- 账单查询：默认 30 天、可传 1–30；`at` 是 epoch 毫秒；最多返回 1000 条，`totals` 仍全量。
- 账单类别映射：`topup` / `machine_day` / `traffic` / `refund` / `referral` / `other`；
  `machine_day` 已包含建机第 0 天由 `order` 写下的那笔。
- 邀请奖励行带 `role = referrer | referee`，分别显示「邀请好友所得」「被邀请奖励」。

## 5. 扣费与退款

- 服务器按天扣费：`paid_until` 每次 +1 天，落在 UTC 00:00；扣费窗口在到期前 1 小时。
- 建机：确认下单不扣费；机器 `active`（enroll 激活）后结算第 0 天；`charge_mode = at_ready`。
- 新路径扣不动：当场停机销毁，不写 `past_due` / `expired`；存量 `upfront` 行仍可能有这两种状态。
- 旧行宽限 7 天；充值后补扣，最多补 30 天；超过仍过期。
- 退款：用户主动销毁退「未开始的整天」；装机失败、enroll 超时等非用户原因退全部已付天数；
  同一台只退一次；退款写 `server_refund` 账本并进「退款」类别。
- 充值款不退：Stripe 商品说明为不可退款。

## 6. 流量额度与超支

- 单台额度快照 `transfer_gib`；0 = 未知，不释放额度、不据此扣费。
- 额度按天释放：`min(月额度, 日额度 × (本周期存活天数 + 1))`，单台每周期最多 28 天，
  且不超过已付天数；`+1` 是建机预付的那一天。
- 周期 = UTC 自然月，1 日 00:00 清零；额度按整天向下取整。
- 账号池：`accountTotals` 汇总同账号所有机器的已释放额度与已用字节；销毁机器不收回当月已释放额度。
- 超支：`应付 = floor(账号超出字节 / GiB × 2)` 分（$0.02/GiB），本次扣 `max(0, 应付 − 已扣)`。
- 余额不足：扣到 0 后走停机销毁，原因 `traffic_overage`；额度未知的存量机器不触发停机。
- 云服务商侧已删除：额度在失联时刻冻结，不再释放、不再扣费。

## 7. 订阅

- 订阅是节点来源，不是软件订阅；实体与刷新在 `../nodes/design.md`「订阅」。
- 1a 契约已并入 `docs/contracts/`：命令 `subscription_*`、数据模型与事件以契约为准。
- 账户模块不维护订阅列表，也不出现软件订阅购买入口。

## 8. 邀请

- 推荐码：邮箱账户 8 位；`referral_used` 为真（用过或开关关闭）时界面隐藏输入行。
- 模型：邀请码随充值单携带，付款成功才结算；不是登录绑定，也不是下单绑定。
- 结算条件：充值人是邮箱且 active、未结算过；推荐人存在且不是自己；预算未超。
- 奖励：推荐人 210 分（$2.10）、充值人 30 分（$0.30），直接进余额，写 `referral` 账本。
- 预算：每天 10000 分（$100）、每月 100000 分（$1000）；超预算不认领、不标记，码下次还能用。
- 认领是原子的；认领后崩溃可能少发，但不会重发。
- `REFERRAL_ENABLED` 为总开关；关闭时钱包的 `referral_used` 视为真，界面不提示。

## 9. 事件与刷新

- 钱包刷新：打开账户、窗口重新获得焦点、页面重新可见时触发；30 秒内成功过直接复用；
  5 秒内反复开合不重复请求；手动刷新和失败重试立即发。
- 充值到账没有独立事件：界面用余额变化判断「已到账」，未变化就继续等待或手动刷新。
- `my-server-account-cleared`（`events.md` §4.27）：登录态结束，界面清本地登录态与托管节点。
- `my-server-changed` / `my-server-order-changed`（§4.22 / §4.23）与订阅事件（§4.32）只触发重读，不改余额。
- 账单默认折叠，首次展开才请求；失败可重试。

## 10. 关键不变量

1. 所有金额以 USD 分为单位；显示时除以 100，不做四舍五入以外的金额运算。
2. 只有 Stripe webhook 能把充值单推进到 paid 并入账；浏览器返回与客户端轮询不入账。
3. 账本只追加；余额是账本结果；同一业务 `(ref_type, ref_id)` 只记一次。
4. 先写账本再改余额，两条同一事务。
5. 确认下单不扣费；机器激活后才扣第 0 天。
6. 新扣费路径没有宽限期；旧 `past_due` / `expired` 只服务存量数据。
7. 流量额度按天释放、账号池合并、销毁不收回当月已释放额度。
8. 每台设备同一时刻只绑定一个邮箱账户；设备数不设上限。
