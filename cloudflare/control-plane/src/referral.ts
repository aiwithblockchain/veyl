// 推荐奖励（referral-rewards.md）：只发余额，不建券、不绑机型、不过期。
// 幂等靠现有账本原语：同一 (ref_type='referral', ref_id) 只会成功记一次。

import { recordLedgerEntry, type WalletEnv } from "./wallet";

export interface ReferralEnv extends WalletEnv {
  /** 总开关，默认关闭；上线时置 "true"。 */
  REFERRAL_ENABLED?: string;
  /** 首充金额的百分比，双边各一份。 */
  REFERRAL_PERCENT?: string;
  /** 单边封顶（分）。 */
  REFERRAL_MAX_CENTS?: string;
  /** 每个推荐人每月最多结算次数（软限制）。 */
  REFERRAL_MONTHLY_CAP?: string;
}

export interface ReferralConfig {
  enabled: boolean;
  percent: number;
  maxCents: number;
  monthlyCap: number;
}

const DEFAULT_PERCENT = 10;
const DEFAULT_MAX_CENTS = 300;
const DEFAULT_MONTHLY_CAP = 10;
const CODE_ALPHABET = "abcdefghijkmnpqrstuvwxyz23456789";
const CODE_LENGTH = 8;
const CODE_ATTEMPTS = 3;

function readInt(raw: string | undefined, min: number): number | null {
  const text = raw?.trim();
  if (!text || !/^\d+$/.test(text)) return null;
  const value = Number(text);
  return Number.isSafeInteger(value) && value >= min ? value : null;
}

/** 开关不是 "true" 一律关闭；打开但数值配置非法时也关闭，不拿默认值兜底。 */
export function readReferralConfig(env: ReferralEnv): ReferralConfig {
  const disabled: ReferralConfig = {
    enabled: false,
    percent: DEFAULT_PERCENT,
    maxCents: DEFAULT_MAX_CENTS,
    monthlyCap: DEFAULT_MONTHLY_CAP,
  };
  if (env.REFERRAL_ENABLED?.trim().toLowerCase() !== "true") return disabled;
  const percent = readInt(env.REFERRAL_PERCENT, 1);
  const maxCents = readInt(env.REFERRAL_MAX_CENTS, 1);
  const monthlyCap = readInt(env.REFERRAL_MONTHLY_CAP, 1);
  if (percent === null || maxCents === null || monthlyCap === null) {
    console.error("[referral] REFERRAL_PERCENT / REFERRAL_MAX_CENTS / REFERRAL_MONTHLY_CAP 非法，按关闭处理");
    return disabled;
  }
  return { enabled: true, percent, maxCents, monthlyCap };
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
 * 否则用户看得到却绑了不生效。唯一索引冲突时重新生成，最多 3 次；
 * 并发下别人已经写入就读取它的值，不重复生成。
 */
export async function ensureReferralCode(
  env: ReferralEnv,
  accountId: string,
  generate: () => string = generateReferralCode,
): Promise<string | null> {
  const db = env.DB;
  if (!db) return null;
  if (!readReferralConfig(env).enabled) return null;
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
    } catch {
      // 唯一索引冲突：换一个码重试。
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

/** 推荐人本月已结算次数：按推荐人那份账本的 ref_id 前缀计数。 */
async function countSettledThisMonth(
  db: D1Database,
  referrerId: string,
  now: number,
): Promise<number> {
  const row = await db
    .prepare(
      "SELECT COUNT(*) AS n FROM wallet_ledger " +
        "WHERE account_id = ? AND ref_type = 'referral' AND ref_id LIKE 'referrer:%' " +
        "AND created_at >= ?",
    )
    .bind(referrerId, monthStartUtc(now))
    .first<{ n: number }>();
  return Number(row?.n ?? 0);
}

/**
 * 被推荐人首充入账后结算（referral-rewards.md §5.2）。
 *
 * 先记账、后写 `referral_settled_at`：中途失败只会让 Stripe 重投，不会「标记已发但没发钱」。
 * 推荐人解析不出来 / 已停用 / 月上限已满时只跳过推荐人那笔，绝不把 webhook 打成 5xx。
 */
export async function settleReferral(
  env: ReferralEnv,
  accountId: string,
  topupCents: number,
  now = Date.now(),
): Promise<void> {
  const db = env.DB;
  if (!db) return;
  const config = readReferralConfig(env);
  if (!config.enabled) return;

  const referee = await db
    .prepare(
      "SELECT id, kind, status, referred_by, referral_settled_at FROM accounts WHERE id = ?",
    )
    .bind(accountId)
    .first<{
      id: string;
      kind: string;
      status: string;
      referred_by: string | null;
      referral_settled_at: number | null;
    }>();
  if (!referee || !referee.referred_by || referee.referral_settled_at != null) return;
  if (referee.kind !== "email" || referee.status !== "active") return;
  if (referee.referred_by === referee.id) return;

  const reward = Math.min(
    Math.floor((Math.max(0, topupCents) * config.percent) / 100),
    config.maxCents,
  );
  if (reward < 1) return;

  const referrer = await resolveTerminalAccount(db, referee.referred_by);
  const canPayReferrer =
    referrer !== null &&
    referrer.kind === "email" &&
    referrer.status === "active" &&
    referrer.id !== referee.id &&
    (await countSettledThisMonth(db, referrer.id, now)) < config.monthlyCap;

  const refereeWrite = await recordLedgerEntry(env, {
    accountId: referee.id,
    kind: "topup",
    amountCents: reward,
    refType: "referral",
    refId: `referee:${referee.id}`,
  });
  if (!refereeWrite.ok && refereeWrite.reason !== "duplicate") {
    throw new Error(`referral_referee_failed reason=${refereeWrite.reason}`);
  }

  if (referrer && canPayReferrer) {
    const referrerWrite = await recordLedgerEntry(env, {
      accountId: referrer.id,
      kind: "topup",
      amountCents: reward,
      refType: "referral",
      refId: `referrer:${referee.id}`,
    });
    if (!referrerWrite.ok && referrerWrite.reason !== "duplicate") {
      // 推荐人在解析与写入之间被清理：跳过这一笔，照常写 settled_at。
      console.warn(`[referral] referrer_skipped referrer=${referrer.id} reason=${referrerWrite.reason}`);
    }
  } else {
    console.log(`[referral] referrer_skipped referee=${referee.id} referrer=${referee.referred_by}`);
  }

  await db
    .prepare("UPDATE accounts SET referral_settled_at = ? WHERE id = ? AND referral_settled_at IS NULL")
    .bind(now, referee.id)
    .run();
}

/** 注册绑定（referral-rewards.md §4.2）：只在新邮箱账户上写一次；无效码静默忽略。 */
export async function bindReferral(
  env: ReferralEnv,
  accountId: string,
  rawCode: unknown,
): Promise<void> {
  const db = env.DB;
  if (!db) return;
  if (!readReferralConfig(env).enabled) return;
  const code = normaliseReferralCode(rawCode);
  if (!code) return;
  const referrer = await db
    .prepare("SELECT id FROM accounts WHERE referral_code = ?")
    .bind(code)
    .first<{ id: string }>();
  if (!referrer || referrer.id === accountId) return;
  await db
    .prepare("UPDATE accounts SET referred_by = ? WHERE id = ? AND referred_by IS NULL")
    .bind(referrer.id, accountId)
    .run();
}
