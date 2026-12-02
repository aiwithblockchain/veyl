// 推荐奖励（referral-rewards.md 第三版，优惠券模型）：只发余额，不建券、不绑机型、不过期。
// 邀请码在创建充值单时随手带上，付款成功才认领；幂等靠账本原语 + 账户上的原子认领。

import {
  recordLedgerEntry,
  type LedgerInput,
  type LedgerResult,
  type WalletEnv,
} from "./wallet";

export interface ReferralEnv extends WalletEnv {
  /** 总开关，默认关闭；上线时置 "true"。 */
  REFERRAL_ENABLED?: string;
  /** 推荐人奖励（分）。默认 210（$2.10 = 最低档 7 天）。 */
  REFERRAL_REFERRER_REWARD_CENTS?: string;
  /** 充值人奖励（分）。默认 30（$0.30 = 最低档 1 天）。 */
  REFERRAL_REFEREE_REWARD_CENTS?: string;
  /** 全站每天最多发出多少推荐额度（分，一笔券两笔之和）。默认 10000（$100）。 */
  REFERRAL_DAILY_BUDGET_CENTS?: string;
  /** 全站每月最多发出多少推荐额度（分）。默认 100000（$1000）。 */
  REFERRAL_MONTHLY_BUDGET_CENTS?: string;
}

export interface ReferralConfig {
  enabled: boolean;
  referrerRewardCents: number;
  refereeRewardCents: number;
  dailyBudgetCents: number;
  monthlyBudgetCents: number;
}

const DEFAULT_REFERRER_REWARD_CENTS = 210;
const DEFAULT_REFEREE_REWARD_CENTS = 30;
const DEFAULT_DAILY_BUDGET_CENTS = 10_000;
const DEFAULT_MONTHLY_BUDGET_CENTS = 100_000;
const CODE_ALPHABET = "abcdefghijkmnpqrstuvwxyz23456789";
const CODE_LENGTH = 8;
const CODE_ATTEMPTS = 3;

function readInt(raw: string | undefined, min: number): number | null {
  const text = raw?.trim();
  if (!text || !/^\d+$/.test(text)) return null;
  const value = Number(text);
  return Number.isSafeInteger(value) && value >= min ? value : null;
}

/** 数值缺省时用约定值；写了但非法则 fail closed（返回 null）。 */
function readBudget(raw: string | undefined, fallback: number): number | null {
  if (raw == null || raw.trim() === "") return fallback;
  return readInt(raw, 1);
}

/** 开关不是 "true" 一律关闭；打开但数值配置非法时也关闭，不拿默认值兜底。 */
export function readReferralConfig(env: ReferralEnv): ReferralConfig {
  const disabled: ReferralConfig = {
    enabled: false,
    referrerRewardCents: DEFAULT_REFERRER_REWARD_CENTS,
    refereeRewardCents: DEFAULT_REFEREE_REWARD_CENTS,
    dailyBudgetCents: DEFAULT_DAILY_BUDGET_CENTS,
    monthlyBudgetCents: DEFAULT_MONTHLY_BUDGET_CENTS,
  };
  if (env.REFERRAL_ENABLED?.trim().toLowerCase() !== "true") return disabled;
  const referrerRewardCents = readBudget(
    env.REFERRAL_REFERRER_REWARD_CENTS,
    DEFAULT_REFERRER_REWARD_CENTS,
  );
  const refereeRewardCents = readBudget(
    env.REFERRAL_REFEREE_REWARD_CENTS,
    DEFAULT_REFEREE_REWARD_CENTS,
  );
  const dailyBudgetCents = readBudget(env.REFERRAL_DAILY_BUDGET_CENTS, DEFAULT_DAILY_BUDGET_CENTS);
  const monthlyBudgetCents = readBudget(env.REFERRAL_MONTHLY_BUDGET_CENTS, DEFAULT_MONTHLY_BUDGET_CENTS);
  if (
    referrerRewardCents === null ||
    refereeRewardCents === null ||
    dailyBudgetCents === null ||
    monthlyBudgetCents === null
  ) {
    console.error(
      "[referral] REFERRAL_*_REWARD_CENTS / REFERRAL_*_BUDGET_CENTS 非法，按关闭处理",
    );
    return disabled;
  }
  // 一笔券的两笔奖励超过任一预算时，每次结算都会被预算拦下、码永远用不掉。
  const perCoupon = referrerRewardCents + refereeRewardCents;
  if (perCoupon > Math.min(dailyBudgetCents, monthlyBudgetCents)) {
    console.error(
      `[referral] reward_too_large referrer=${referrerRewardCents} referee=${refereeRewardCents} ` +
        `day=${dailyBudgetCents} month=${monthlyBudgetCents}：每次结算都会超预算并被跳过`,
    );
  }
  return { enabled: true, referrerRewardCents, refereeRewardCents, dailyBudgetCents, monthlyBudgetCents };
}

/** `ref_` + 8 位小写字母数字，去掉 0/o/1/l；不用 base64url（混合大小写、含 `-`/`_`）。 */
export function generateReferralCode(): string {
  const bytes = new Uint8Array(CODE_LENGTH);
  crypto.getRandomValues(bytes);
  let code = "ref_";
  for (const byte of bytes) code += CODE_ALPHABET[byte % CODE_ALPHABET.length];
  return code;
}

/** 只去首尾空格，不转大小写：码只有一种写法，输入大写视为无效。 */
export function normaliseReferralCode(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  const code = raw.trim();
  return code.length > 0 && code.length <= 64 ? code : null;
}

/**
 * 惰性生成推荐码：只有邮箱账户有码；开关关闭时不生成、不返回，
 * 否则用户看得到却用不了。唯一索引冲突时重新生成，最多 3 次；
 * 并发下别人已经写入就读取它的值，不重复生成。
 *
 * 推荐码是钱包接口的可选附加字段：任何 D1 异常都吞掉返回 null，
 * 不影响余额与档位的主路径。
 */
export async function ensureReferralCode(
  env: ReferralEnv,
  accountId: string,
  generate: () => string = generateReferralCode,
): Promise<string | null> {
  const db = env.DB;
  if (!db) return null;
  if (!readReferralConfig(env).enabled) return null;
  try {
    const row = await db
      .prepare("SELECT kind, referral_code FROM accounts WHERE id = ?")
      .bind(accountId)
      .first<{ kind: string; referral_code: string | null }>();
    if (!row || row.kind !== "email") return null;
    if (row.referral_code) return row.referral_code;

    for (let attempt = 0; attempt < CODE_ATTEMPTS; attempt++) {
      const code = generate();
      try {
        const result = await db
          .prepare(
            "UPDATE accounts SET referral_code = ? WHERE id = ? AND referral_code IS NULL",
          )
          .bind(code, accountId)
          .run();
        if (Number(result.meta?.changes ?? 0) === 0) break;
      } catch (error) {
        // 只有唯一索引冲突才换码重试；真实的 D1 故障交给外层吞掉。
        const message = error instanceof Error ? error.message : String(error);
        if (!/unique constraint/i.test(message)) throw error;
        console.warn(`[referral] code_conflict attempt=${attempt + 1}`);
        continue;
      }
      const written = await db
        .prepare("SELECT referral_code FROM accounts WHERE id = ?")
        .bind(accountId)
        .first<{ referral_code: string | null }>();
      if (written?.referral_code) return written.referral_code;
    }

    const current = await db
      .prepare("SELECT referral_code FROM accounts WHERE id = ?")
      .bind(accountId)
      .first<{ referral_code: string | null }>();
    if (!current?.referral_code) console.error(`[referral] code_generate_failed account=${accountId}`);
    return current?.referral_code ?? null;
  } catch (error) {
    console.error(
      `[referral] code_unavailable account=${accountId}: ${(error as Error).message}`,
    );
    return null;
  }
}

/** 这个账号是否已经用过邀请码（referral-rewards.md §7.1）：钱包用它隐藏输入行。 */
export async function referralUsed(env: ReferralEnv, accountId: string): Promise<boolean> {
  // 开关关闭等价于「没有可用的码」：直接按已用处理，界面不显示输入行。
  if (!readReferralConfig(env).enabled) return true;
  const db = env.DB;
  if (!db) return false;
  const row = await db
    .prepare("SELECT kind, referral_settled_at FROM accounts WHERE id = ?")
    .bind(accountId)
    .first<{ kind: string; referral_settled_at: number | null }>();
  return row?.kind === "email" && row.referral_settled_at != null;
}

interface ReferralAccountRow {
  id: string;
  kind: string;
  status: string;
  merged_into: string | null;
}

/** 沿 `merged_into` 解析到终态账户；断链或成环都返回 null。 */
async function resolveTerminalAccount(
  db: D1Database,
  accountId: string,
): Promise<ReferralAccountRow | null> {
  let current = accountId;
  const seen = new Set<string>();
  for (let depth = 0; depth < 10; depth++) {
    if (seen.has(current)) return null;
    seen.add(current);
    const row = await db
      .prepare("SELECT id, kind, status, merged_into FROM accounts WHERE id = ?")
      .bind(current)
      .first<ReferralAccountRow>();
    if (!row) return null;
    if (!row.merged_into) return row;
    current = row.merged_into;
  }
  return null;
}

function monthStartUtc(now: number): number {
  const date = new Date(now);
  return Date.UTC(date.getUTCFullYear(), date.getUTCMonth(), 1);
}

function dayStartUtc(now: number): number {
  const date = new Date(now);
  return Date.UTC(date.getUTCFullYear(), date.getUTCMonth(), date.getUTCDate());
}

/** 全站已发出的推荐额度（分）：只算正向的 referral 入账，两笔都计。 */
async function sumReferralSpend(db: D1Database, since: number): Promise<number> {
  const row = await db
    .prepare(
      "SELECT COALESCE(SUM(amount_cents), 0) AS total FROM wallet_ledger " +
        "WHERE ref_type = 'referral' AND amount_cents > 0 AND created_at >= ?",
    )
    .bind(since)
    .first<{ total: number }>();
  return Number(row?.total ?? 0);
}

/** 结算只需要 topup 行上的这两个字段，便于从 webhook 整行传入。 */
export interface ReferralTopup {
  account_id: string;
  referral_code: string | null;
}

type LedgerWriter = (env: WalletEnv, input: LedgerInput) => Promise<LedgerResult>;

/**
 * 充值入账时结算邀请奖励（referral-rewards.md §5.2）：优惠券模型。
 *
 * 先做预算检查（超限不认领、不标记，码下次还能用），再**原子认领**
 * （`UPDATE ... WHERE referred_by IS NULL AND referral_settled_at IS NULL`，
 * `changes != 1` 说明并发另一笔已经用掉码，直接返回），最后写两笔账本。
 * 认领后崩溃会少发但不会重发，这是设计接受的取舍（§5.2）。
 */
export async function settleReferral(
  env: ReferralEnv,
  topup: ReferralTopup,
  now = Date.now(),
  writeLedger: LedgerWriter = recordLedgerEntry,
): Promise<void> {
  const db = env.DB;
  if (!db) return;
  const config = readReferralConfig(env);
  if (!config.enabled) return;
  const code = topup.referral_code;
  if (!code) return;

  const referee = await db
    .prepare("SELECT id, kind, status, referral_settled_at FROM accounts WHERE id = ?")
    .bind(topup.account_id)
    .first<{ id: string; kind: string; status: string; referral_settled_at: number | null }>();
  if (!referee || referee.kind !== "email" || referee.status !== "active") return;
  if (referee.referral_settled_at != null) return;

  const referrer = await db
    .prepare("SELECT id FROM accounts WHERE referral_code = ?")
    .bind(code)
    .first<{ id: string }>();
  if (!referrer || referrer.id === referee.id) return;

  const needed = config.referrerRewardCents + config.refereeRewardCents;
  const [daySpent, monthSpent] = await Promise.all([
    sumReferralSpend(db, dayStartUtc(now)),
    sumReferralSpend(db, monthStartUtc(now)),
  ]);
  if (
    daySpent + needed > config.dailyBudgetCents ||
    monthSpent + needed > config.monthlyBudgetCents
  ) {
    // 不认领、不标记：用户下次付款还能用这张券。
    console.warn(
      `[referral] budget_exceeded referee=${referee.id} day=${daySpent} month=${monthSpent} need=${needed}`,
    );
    return;
  }

  const claimed = await db
    .prepare(
      "UPDATE accounts SET referred_by = ?, referral_settled_at = ? " +
        "WHERE id = ? AND kind = 'email' AND status = 'active' " +
        "AND referred_by IS NULL AND referral_settled_at IS NULL",
    )
    .bind(referrer.id, now, referee.id)
    .run();
  if (Number(claimed.meta?.changes ?? 0) !== 1) return;

  const refereeWrite = await writeLedger(env, {
    accountId: referee.id,
    kind: "topup",
    amountCents: config.refereeRewardCents,
    refType: "referral",
    refId: `referee:${referee.id}`,
    note: "邀请奖励",
  });
  if (!refereeWrite.ok) {
    // 认领已写、奖励没发：宁可少发不重发（§5.2），记日志即可。
    if (refereeWrite.reason !== "duplicate") {
      console.warn(`[referral] referee_skipped referee=${referee.id} reason=${refereeWrite.reason}`);
    }
    return;
  }

  const terminal = await resolveTerminalAccount(db, referrer.id);
  const canPayReferrer =
    terminal !== null &&
    terminal.kind === "email" &&
    terminal.status === "active" &&
    terminal.id !== referee.id;
  if (!canPayReferrer) {
    console.log(`[referral] referrer_skipped referee=${referee.id} referrer=${referrer.id}`);
    return;
  }

  const referrerWrite = await writeLedger(env, {
    accountId: terminal.id,
    kind: "topup",
    amountCents: config.referrerRewardCents,
    refType: "referral",
    refId: `referrer:${referee.id}`,
    note: "邀请奖励（好友充值）",
  });
  if (!referrerWrite.ok && referrerWrite.reason !== "duplicate") {
    console.warn(`[referral] referrer_skipped referrer=${terminal.id} reason=${referrerWrite.reason}`);
  }
}
