// 推荐奖励（referral-rewards.md）：只发余额，不建券、不绑机型、不过期。
// 幂等靠现有账本原语：同一 (ref_type='referral', ref_id) 只会成功记一次。

import { authenticate, bumpRateLimit, isResponse, type MaybeAuthEnv } from "./auth";
import { apiError, json } from "./lib/http";
import {
  recordLedgerEntry,
  type LedgerInput,
  type LedgerResult,
  type WalletEnv,
} from "./wallet";

export interface ReferralEnv extends WalletEnv {
  /** 总开关，默认关闭；上线时置 "true"。 */
  REFERRAL_ENABLED?: string;
  /** 双方各自的固定奖励（分）。默认 300（$0.30）。 */
  REFERRAL_REWARD_CENTS?: string;
  /** 全站每天最多发出多少推荐额度（分，两笔之和）。默认 10000（$100）。 */
  REFERRAL_DAILY_BUDGET_CENTS?: string;
  /** 全站每月最多发出多少推荐额度（分，两笔之和）。默认 100000（$1000）。 */
  REFERRAL_MONTHLY_BUDGET_CENTS?: string;
}

export interface ReferralConfig {
  enabled: boolean;
  rewardCents: number;
  dailyBudgetCents: number;
  monthlyBudgetCents: number;
}

const DEFAULT_REWARD_CENTS = 300;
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
    rewardCents: DEFAULT_REWARD_CENTS,
    dailyBudgetCents: DEFAULT_DAILY_BUDGET_CENTS,
    monthlyBudgetCents: DEFAULT_MONTHLY_BUDGET_CENTS,
  };
  if (env.REFERRAL_ENABLED?.trim().toLowerCase() !== "true") return disabled;
  const rewardCents = readBudget(env.REFERRAL_REWARD_CENTS, DEFAULT_REWARD_CENTS);
  const dailyBudgetCents = readBudget(env.REFERRAL_DAILY_BUDGET_CENTS, DEFAULT_DAILY_BUDGET_CENTS);
  const monthlyBudgetCents = readBudget(env.REFERRAL_MONTHLY_BUDGET_CENTS, DEFAULT_MONTHLY_BUDGET_CENTS);
  if (rewardCents === null || dailyBudgetCents === null || monthlyBudgetCents === null) {
    console.error(
      "[referral] REFERRAL_REWARD_CENTS / REFERRAL_*_BUDGET_CENTS 非法，按关闭处理",
    );
    return disabled;
  }
  // 两笔奖励超过任一预算时，每次结算都会被预算拦下并写 settled_at：用户永远拿不到奖。
  if (rewardCents * 2 > Math.min(dailyBudgetCents, monthlyBudgetCents)) {
    console.error(
      `[referral] reward_too_large reward=${rewardCents} day=${dailyBudgetCents} month=${monthlyBudgetCents}：` +
        "每次结算都会超预算并被跳过",
    );
  }
  return { enabled: true, rewardCents, dailyBudgetCents, monthlyBudgetCents };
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

async function markSettled(db: D1Database, accountId: string, now: number): Promise<void> {
  await db
    .prepare("UPDATE accounts SET referral_settled_at = ? WHERE id = ? AND referral_settled_at IS NULL")
    .bind(now, accountId)
    .run();
}

type LedgerWriter = (env: WalletEnv, input: LedgerInput) => Promise<LedgerResult>;

/**
 * 被推荐人绑定后的第一笔付费充值入账时结算（referral-rewards.md §5.2）。
 *
 * 先记账、后写 `referral_settled_at`：中途失败只会导致重跑，不会「标记已发但没发钱」。
 * 已知失败（`missing_account` / `unavailable` 等）只记日志、跳过并发完 `settled_at`；
 * D1 真抛异常仍会上抛成 5xx，让 Stripe 重投。
 */
export async function settleReferral(
  env: ReferralEnv,
  accountId: string,
  now = Date.now(),
  writeLedger: LedgerWriter = recordLedgerEntry,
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

  const reward = config.rewardCents;

  // 全局预算按「本次两笔之和」计；超限只跳过本次、不写 settled_at——
  // 奖励已是固定 300 分，下次付款重试不会补发更大一笔。
  const needed = reward * 2;
  const [daySpent, monthSpent] = await Promise.all([
    sumReferralSpend(db, dayStartUtc(now)),
    sumReferralSpend(db, monthStartUtc(now)),
  ]);
  if (
    daySpent + needed > config.dailyBudgetCents ||
    monthSpent + needed > config.monthlyBudgetCents
  ) {
    console.warn(
      `[referral] budget_exceeded referee=${referee.id} day=${daySpent} month=${monthSpent} need=${needed}`,
    );
    return;
  }

  const referrer = await resolveTerminalAccount(db, referee.referred_by);
  const canPayReferrer =
    referrer !== null &&
    referrer.kind === "email" &&
    referrer.status === "active" &&
    referrer.id !== referee.id;

  const refereeWrite = await writeLedger(env, {
    accountId: referee.id,
    kind: "topup",
    amountCents: reward,
    refType: "referral",
    refId: `referee:${referee.id}`,
    note: "邀请奖励",
  });
  let paidReward = reward;
  if (!refereeWrite.ok) {
    if (refereeWrite.reason !== "duplicate") {
      // 被推荐人写不进去（账户被删 / D1 不可用）：跳过整次结算，照常收尾。
      console.warn(`[referral] referee_skipped referee=${referee.id} reason=${refereeWrite.reason}`);
      await markSettled(db, referee.id, now);
      return;
    }
    // 并发结算：另一笔已经写了被推荐人那份，两笔可能按不同 reward 算。
    // 以账本里的实际金额为准，推荐人必须和被推荐人拿一样多。
    const existing = await db
      .prepare("SELECT amount_cents FROM wallet_ledger WHERE ref_type = 'referral' AND ref_id = ?")
      .bind(`referee:${referee.id}`)
      .first<{ amount_cents: number }>();
    paidReward = Number(existing?.amount_cents ?? reward);
  }

  if (referrer && canPayReferrer) {
    const referrerWrite = await writeLedger(env, {
      accountId: referrer.id,
      kind: "topup",
      amountCents: paidReward,
      refType: "referral",
      refId: `referrer:${referee.id}`,
      note: "邀请奖励（好友首充）",
    });
    if (!referrerWrite.ok && referrerWrite.reason !== "duplicate") {
      // 推荐人在解析与写入之间被清理：跳过这一笔，照常写 settled_at。
      console.warn(`[referral] referrer_skipped referrer=${referrer.id} reason=${referrerWrite.reason}`);
    }
  } else {
    console.log(`[referral] referrer_skipped referee=${referee.id} referrer=${referee.referred_by}`);
  }

  await markSettled(db, referee.id, now);
}

export type ReferralBindStatus = "bound" | "invalid" | "not_eligible" | "disabled";

/**
 * 绑定推荐码（referral-rewards.md §4.2）：一生一次，不再看有没有付过费。
 *
 * 资格判断与写入是**同一条 UPDATE 的条件**：并发两次绑定只有一次成功，
 * 以 `changes` 判定：1 = bound，0 = not_eligible。
 *
 * 返回四态给 `/v1/referral/bind`；调用方一律不因失败阻断其它流程。
 */
export async function bindReferral(
  env: ReferralEnv,
  accountId: string,
  rawCode: unknown,
): Promise<ReferralBindStatus> {
  const db = env.DB;
  // 没有 DB 时这里什么都做不了；路由层已先返回 503。
  if (!db) return "not_eligible";
  if (!readReferralConfig(env).enabled) return "disabled";
  const code = normaliseReferralCode(rawCode);
  if (!code) return "invalid";
  const referrer = await db
    .prepare("SELECT id FROM accounts WHERE referral_code = ?")
    .bind(code)
    .first<{ id: string }>();
  if (!referrer || referrer.id === accountId) return "invalid";
  const result = await db
    .prepare(
      "UPDATE accounts SET referred_by = ? " +
        "WHERE id = ? " +
        "AND kind = 'email' " +
        "AND referred_by IS NULL " +
        "AND referral_settled_at IS NULL",
    )
    .bind(referrer.id, accountId)
    .run();
  return Number(result.meta?.changes ?? 0) === 1 ? "bound" : "not_eligible";
}

export interface ReferralWalletState {
  bindable: boolean;
  inviteStep: boolean;
}

/**
 * 钱包里的两个推荐状态（referral-rewards.md §7.1 / §7.3.1），一条查询算完：
 * `bindable` 语义是「还没绑定过任何码」，与绑定写库同一组条件；
 * `inviteStep` 额外要求「从没付过款」——只有首次充值才把邀请码做成步骤，
 * 付过款但还没绑的用户在金额页只看到安静入口。device 账户两者恒 false。
 */
export async function referralWalletState(
  env: ReferralEnv,
  accountId: string,
): Promise<ReferralWalletState> {
  const db = env.DB;
  if (!db || !readReferralConfig(env).enabled) return { bindable: false, inviteStep: false };
  const row = await db
    .prepare(
      "SELECT a.kind, a.referred_by, a.referral_settled_at, " +
        "EXISTS(SELECT 1 FROM topups t WHERE t.account_id = a.id AND t.status = 'paid') AS has_paid " +
        "FROM accounts a WHERE a.id = ?",
    )
    .bind(accountId)
    .first<{
      kind: string;
      referred_by: string | null;
      referral_settled_at: number | null;
      has_paid: number;
    }>();
  if (!row || row.kind !== "email") return { bindable: false, inviteStep: false };
  const bindable = row.referred_by === null && row.referral_settled_at === null;
  return { bindable, inviteStep: bindable && Number(row.has_paid) === 0 };
}

export interface ReferralRouteEnv extends ReferralEnv, MaybeAuthEnv {}

/** `POST /v1/referral/bind`（referral-rewards.md §4.3）：充值流程内绑定推荐码。 */
export async function handleReferralBind(
  request: Request,
  env: ReferralRouteEnv,
): Promise<Response | null> {
  const url = new URL(request.url);
  if (url.pathname !== "/v1/referral/bind") return null;
  if (request.method !== "POST") {
    return apiError("PRECONDITION_FAILED", "方法不允许", { status: 405 });
  }
  const db = env.DB;
  if (!db) return apiError("INTERNAL", "服务还没准备好", { retryable: true, status: 503 });

  const identity = await authenticate(request, env);
  if (isResponse(identity)) return identity;

  // 先过限流再查码：码空间 32^8，猜码不可行，限流只为防脚本刷日志。
  const ip = request.headers.get("CF-Connecting-IP") ?? "unknown";
  const limited = () =>
    apiError("RATE_LIMITED", "操作太频繁，稍后再试", {
      status: 429,
      retryable: true,
      reason: "bind_rate_limited",
      details: { retry_after_seconds: 3600 },
    });
  if (!(await bumpRateLimit(db, `referral-bind-ip:${ip}`, 30, 3_600_000))) return limited();
  if (!(await bumpRateLimit(db, `referral-bind-acct:${identity.accountId}`, 10, 3_600_000))) {
    return limited();
  }

  let code: unknown;
  try {
    const body = (await request.json()) as unknown;
    code = body && typeof body === "object" ? (body as { code?: unknown }).code : undefined;
  } catch {
    code = undefined;
  }
  // 业务结果一律 200：这些是「这次绑定成不成」，不是请求失败。
  return json({ status: await bindReferral(env, identity.accountId, code) });
}
