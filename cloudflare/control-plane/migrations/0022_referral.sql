-- 推荐奖励（referral-rewards.md §3）：只加三列，不新建表、不做状态机。
-- referral_settled_at 为 NULL 就是「还没结算首充奖励」，不额外存充值次数。
ALTER TABLE accounts ADD COLUMN referral_code TEXT DEFAULT NULL;
ALTER TABLE accounts ADD COLUMN referred_by TEXT DEFAULT NULL;
ALTER TABLE accounts ADD COLUMN referral_settled_at INTEGER DEFAULT NULL;

-- 推荐码惰性生成；只有真正生成过的账户参与唯一性判定，NULL 不冲突。
CREATE UNIQUE INDEX accounts_referral_code
  ON accounts(referral_code) WHERE referral_code IS NOT NULL;
