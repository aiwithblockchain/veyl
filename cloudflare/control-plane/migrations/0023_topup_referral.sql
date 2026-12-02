-- 邀请码优惠券模型（referral-rewards.md 第三版 §3.1）：下单时携带的邀请码快照。
ALTER TABLE topups ADD COLUMN referral_code TEXT;
