// 推荐奖励（referral-rewards.md 第三版 §9）：真实 SQL 迁移，验证邀请码优惠券模型。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { signAccessToken } from "../src/lib/crypto";
import {
  readReferralConfig,
  referralUsed,
  settleReferral,
  type ReferralEnv,
} from "../src/referral";
import { handleTopups } from "../src/topups";
import { handleStripeWebhook } from "../src/webhooks/stripe";
import { openMigratedDb, sqliteAvailable, type SqliteD1 } from "./helpers/sqliteD1";

const NOW = Date.parse("2026-12-01T12:00:00Z");
const WEBHOOK_SECRET = "whsec_referral_test";
const REF_CODE = "ref_abc234de";

// token 的 iat/exp 与邮件码有效期都基于固定 NOW 签，而 authenticate 读真实时钟；
// 不钉住系统时钟的话，过了 NOW 当天整份用例都会 401（同 billing_report.test.ts 的写法）。
beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(NOW);
});

afterEach(() => {
  vi.useRealTimers();
});

type Env = ReferralEnv & Record<string, unknown>;

function referralEnv(db: SqliteD1, overrides: Partial<Env> = {}): Env {
  return {
    DB: db as unknown as D1Database,
    REFERRAL_ENABLED: "true",
    ...overrides,
  };
}

interface SeedAccount {
  kind?: "email" | "device";
  email?: string | null;
  status?: string;
  mergedInto?: string | null;
  referredBy?: string | null;
  settledAt?: number | null;
  code?: string | null;
  balanceCents?: number;
}

function addAccount(db: SqliteD1, id: string, seed: SeedAccount = {}): void {
  db.run(
    "INSERT INTO accounts (id, kind, email, status, merged_into, balance_cents, created_at, " +
      "referral_code, referred_by, referral_settled_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    id,
    seed.kind ?? "email",
    seed.email ?? `${id}@example.com`,
    seed.status ?? "active",
    seed.mergedInto ?? null,
    seed.balanceCents ?? 0,
    NOW,
    seed.code ?? null,
    seed.referredBy ?? null,
    seed.settledAt ?? null,
  );
}

function accountRow(db: SqliteD1, id: string) {
  return db.rows<{
    referral_code: string | null;
    referred_by: string | null;
    referral_settled_at: number | null;
    balance_cents: number;
  }>(
    "SELECT referral_code, referred_by, referral_settled_at, balance_cents FROM accounts WHERE id = ?",
    id,
  )[0];
}

function referralRows(db: SqliteD1, accountId: string) {
  return db.rows<{ amount_cents: number; ref_id: string; kind: string }>(
    "SELECT amount_cents, ref_id, kind FROM wallet_ledger WHERE account_id = ? AND ref_type = 'referral'",
    accountId,
  );
}

async function signingJwk(): Promise<string> {
  const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, [
    "sign",
    "verify",
  ])) as CryptoKeyPair;
  return JSON.stringify(await crypto.subtle.exportKey("jwk", pair.privateKey));
}

async function authedEnv(db: SqliteD1, accountId: string, kind: "email" | "device") {
  const deviceId = `dev_${accountId.replace(/[^a-z0-9]/gi, "0")}0000`;
  db.run(
    "INSERT INTO devices (id, account_id, secret_hash, platform, app_version, refresh_family, created_at, last_seen_at, revoked_at) " +
      "VALUES (?, ?, 'x', 'macos', '1.0.0', 'rf', 0, 0, NULL)",
    deviceId,
    accountId,
  );
  const jwk = await signingJwk();
  const token = await signAccessToken(jwk, {
    sub: accountId,
    did: deviceId,
    iat: Math.floor(NOW / 1000),
    exp: Math.floor(NOW / 1000) + 600,
    jti: `jti_${accountId}`,
  });
  return {
    DB: db as unknown as D1Database,
    TOKEN_SIGNING_JWK: jwk,
    ENVIRONMENT: "test",
    TOPUP_DENOMINATIONS_CENTS: "[600,1000]",
    MIN_TOPUP_CENTS: "600",
    MAX_TOPUP_CENTS: "30000",
    token,
    kind,
  };
}

async function walletBody(env: { DB: unknown; token: string } & Record<string, unknown>) {
  const request = new Request("https://example.com/v1/wallet", {
    headers: { authorization: `Bearer ${env.token}` },
  });
  const response = await handleTopups(request, env as never);
  expect(response?.status).toBe(200);
  return (await response!.json()) as {
    balance_cents: number;
    referral_code?: string;
    referral_used?: boolean;
  };
}

async function postTopup(
  env: { token: string } & Record<string, unknown>,
  body: Record<string, unknown>,
) {
  const request = new Request("https://example.com/v1/topups", {
    method: "POST",
    headers: {
      authorization: `Bearer ${env.token}`,
      "content-type": "application/json",
    },
    body: JSON.stringify(body),
  });
  const response = await handleTopups(request, env as never);
  return { status: response!.status, body: (await response!.json()) as Record<string, unknown> };
}

function addTopup(
  db: SqliteD1,
  id: string,
  accountId: string,
  cents: number,
  referralCode: string | null = null,
): void {
  db.run(
    "INSERT INTO topups (id, account_id, denomination_cents, product_id, checkout_session_id, checkout_url, status, created_at, paid_at, referral_code) " +
      "VALUES (?, ?, ?, NULL, ?, 'https://checkout.test/cs_referral', 'pending', ?, NULL, ?)",
    id,
    accountId,
    cents,
    `cs_${id}`,
    NOW,
    referralCode,
  );
}

async function signStripe(body: string, timestamp: string): Promise<string> {
  const key = await crypto.subtle.importKey(
    "raw",
    new TextEncoder().encode(WEBHOOK_SECRET),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const mac = await crypto.subtle.sign("HMAC", key, new TextEncoder().encode(`${timestamp}.${body}`));
  return [...new Uint8Array(mac)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

async function topupWebhookRequest(topupId: string, cents: number, eventId: string) {
  const payload = {
    id: eventId,
    object: "event",
    livemode: false,
    type: "checkout.session.completed",
    data: {
      object: {
        id: "cs_referral",
        object: "checkout.session",
        payment_status: "paid",
        payment_intent: "pi_referral",
        client_reference_id: topupId,
        customer_email: "referee@example.com",
        metadata: { topup_id: topupId },
        amount_total: cents,
        currency: "usd",
      },
    },
  };
  const body = JSON.stringify(payload);
  const timestamp = String(Math.floor(Date.now() / 1000));
  const v1 = await signStripe(body, timestamp);
  return new Request("https://example.com/v1/webhooks/stripe", {
    method: "POST",
    headers: { "stripe-signature": `t=${timestamp},v1=${v1}`, "content-type": "application/json" },
    body,
  });
}

describe.skipIf(!sqliteAvailable())("推荐奖励（优惠券模型）", () => {
  it("配置：默认 210 / 30；非法数值 fail closed", () => {
    expect(readReferralConfig({ REFERRAL_ENABLED: "false" }).enabled).toBe(false);
    expect(readReferralConfig({ REFERRAL_ENABLED: "true" })).toEqual({
      enabled: true,
      referrerRewardCents: 210,
      refereeRewardCents: 30,
      dailyBudgetCents: 10_000,
      monthlyBudgetCents: 100_000,
    });
    expect(
      readReferralConfig({ REFERRAL_ENABLED: "true", REFERRAL_REFERRER_REWARD_CENTS: "500" })
        .referrerRewardCents,
    ).toBe(500);
    expect(
      readReferralConfig({ REFERRAL_ENABLED: "true", REFERRAL_REFEREE_REWARD_CENTS: "x" }).enabled,
    ).toBe(false);
  });

  it("配置：一笔券两笔之和超过预算时报错，但仍保持启用", () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      const config = readReferralConfig({
        REFERRAL_ENABLED: "true",
        REFERRAL_REFERRER_REWARD_CENTS: "210",
        REFERRAL_REFEREE_REWARD_CENTS: "30",
        REFERRAL_DAILY_BUDGET_CENTS: "200",
        REFERRAL_MONTHLY_BUDGET_CENTS: "100000",
      });
      expect(config.enabled).toBe(true);
      expect(config.referrerRewardCents).toBe(210);
      expect(
        error.mock.calls.some(([msg]) => String(msg).includes("reward_too_large")),
      ).toBe(true);
    } finally {
      error.mockRestore();
    }
  });

  it("1. 带有效码充值 $6：webhook 入账后双方 +210 / +30，认领写库", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref", { code: REF_CODE });
    addAccount(db, "acct_new");
    addTopup(db, "top_1", "acct_new", 600, REF_CODE);
    const env = referralEnv(db, { STRIPE_WEBHOOK_SECRET: WEBHOOK_SECRET, ENVIRONMENT: "test" });

    const response = await handleStripeWebhook(await topupWebhookRequest("top_1", 600, "evt_1"), env);
    expect(response?.status).toBe(200);

    expect(referralRows(db, "acct_new")).toEqual([
      expect.objectContaining({ amount_cents: 30, ref_id: "referee:acct_new", kind: "topup" }),
    ]);
    expect(referralRows(db, "acct_ref")).toEqual([
      expect.objectContaining({ amount_cents: 210, ref_id: "referrer:acct_new" }),
    ]);
    expect(accountRow(db, "acct_new").referred_by).toBe("acct_ref");
    expect(accountRow(db, "acct_new").referral_settled_at).toBe(NOW);
    expect(accountRow(db, "acct_new").balance_cents).toBe(600 + 30);
    db.close();
  });

  it("2. 不带码：不发奖，账户无变化", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref", { code: REF_CODE });
    addAccount(db, "acct_new");
    addTopup(db, "top_1", "acct_new", 600);
    const env = referralEnv(db, { STRIPE_WEBHOOK_SECRET: WEBHOOK_SECRET, ENVIRONMENT: "test" });

    const response = await handleStripeWebhook(await topupWebhookRequest("top_1", 600, "evt_1"), env);
    expect(response?.status).toBe(200);

    expect(referralRows(db, "acct_new")).toHaveLength(0);
    expect(referralRows(db, "acct_ref")).toHaveLength(0);
    expect(accountRow(db, "acct_new").referred_by).toBeNull();
    expect(accountRow(db, "acct_new").referral_settled_at).toBeNull();
    expect(accountRow(db, "acct_new").balance_cents).toBe(600);
    db.close();
  });

  it("3. 带码下单但未付款：账户无变化，码仍可用", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref", { code: REF_CODE });
    addAccount(db, "acct_new");
    addTopup(db, "top_1", "acct_new", 600, REF_CODE);
    // webhook 未到：不结算。
    expect(accountRow(db, "acct_new").referral_settled_at).toBeNull();
    expect(accountRow(db, "acct_new").referred_by).toBeNull();

    // 之后付款，同一张券正常结算。
    await settleReferral(referralEnv(db), { account_id: "acct_new", referral_code: REF_CODE }, NOW);
    expect(referralRows(db, "acct_new")).toHaveLength(1);
    expect(referralRows(db, "acct_ref")).toHaveLength(1);
    db.close();
  });

  it("4. 已用过码的账号再次带码下单：400 referral_code_invalid", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref", { code: REF_CODE });
    addAccount(db, "acct_new", { referredBy: "acct_ref", settledAt: NOW });
    const env = { ...referralEnv(db), ...(await authedEnv(db, "acct_new", "email")) };
    const result = await postTopup(env, { denomination_cents: 600, referral_code: REF_CODE });
    expect(result.status).toBe(400);
    expect(result.body.code).toBe("INVALID_ARGUMENT");
    expect((result.body.details as { reason?: string }).reason).toBe("referral_code_invalid");
    db.close();
  });

  it("5. 自己的码 / 不存在的码：400", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_self", { code: "ref_selffeed" });
    const env = { ...referralEnv(db), ...(await authedEnv(db, "acct_self", "email")) };

    for (const code of ["ref_selffeed", "ref_nosuch00"]) {
      const result = await postTopup(env, { denomination_cents: 600, referral_code: code });
      expect(result.status, code).toBe(400);
      expect(result.body.code, code).toBe("INVALID_ARGUMENT");
    }
    db.close();
  });

  it("6. 两笔带码同时结算：只认领一次、只发一次", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref", { code: REF_CODE });
    addAccount(db, "acct_new");
    addTopup(db, "top_1", "acct_new", 600, REF_CODE);
    addTopup(db, "top_2", "acct_new", 600, REF_CODE);
    const env = referralEnv(db);

    await Promise.all([
      settleReferral(env, { account_id: "acct_new", referral_code: REF_CODE }, NOW),
      settleReferral(env, { account_id: "acct_new", referral_code: REF_CODE }, NOW),
    ]);

    expect(referralRows(db, "acct_new")).toHaveLength(1);
    expect(referralRows(db, "acct_ref")).toHaveLength(1);
    expect(accountRow(db, "acct_new").referral_settled_at).toBe(NOW);
    db.close();
  });

  it("7. 预算超限：不认领、不写 settled_at，预算恢复后下次仍能发", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref", { code: REF_CODE });
    addAccount(db, "acct_new");
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      // 日预算 100 小于一张券的 240：本次被拦。
      await settleReferral(
        referralEnv(db, { REFERRAL_DAILY_BUDGET_CENTS: "100" }),
        { account_id: "acct_new", referral_code: REF_CODE },
        NOW,
      );
      expect(referralRows(db, "acct_new")).toHaveLength(0);
      expect(referralRows(db, "acct_ref")).toHaveLength(0);
      expect(accountRow(db, "acct_new").referred_by).toBeNull();
      expect(accountRow(db, "acct_new").referral_settled_at).toBeNull();
      expect(
        warn.mock.calls.some(([msg]) => String(msg).includes("[referral] budget_exceeded")),
      ).toBe(true);
    } finally {
      warn.mockRestore();
    }

    // 预算恢复后的下一次付款：正常发放，只发一次。
    await settleReferral(referralEnv(db), { account_id: "acct_new", referral_code: REF_CODE }, NOW + 1000);
    expect(referralRows(db, "acct_new")).toEqual([
      expect.objectContaining({ amount_cents: 30 }),
    ]);
    expect(referralRows(db, "acct_ref")).toEqual([
      expect.objectContaining({ amount_cents: 210 }),
    ]);
    await settleReferral(referralEnv(db), { account_id: "acct_new", referral_code: REF_CODE }, NOW + 2000);
    expect(referralRows(db, "acct_new")).toHaveLength(1);
    expect(referralRows(db, "acct_ref")).toHaveLength(1);
    db.close();
  });

  it("8. 推荐人合并到终态：奖励记到终态；推荐人停用：只发充值人", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_old", {
      code: REF_CODE,
      mergedInto: "acct_terminal",
      status: "disabled",
    });
    addAccount(db, "acct_terminal");
    addAccount(db, "acct_new");
    await settleReferral(referralEnv(db), { account_id: "acct_new", referral_code: REF_CODE }, NOW);
    expect(referralRows(db, "acct_terminal")).toEqual([
      expect.objectContaining({ amount_cents: 210, ref_id: "referrer:acct_new" }),
    ]);
    expect(referralRows(db, "acct_old")).toHaveLength(0);
    expect(referralRows(db, "acct_new")).toHaveLength(1);
    db.close();

    const db2 = await openMigratedDb();
    addAccount(db2, "acct_ref", { code: REF_CODE, status: "disabled" });
    addAccount(db2, "acct_new2");
    await settleReferral(referralEnv(db2), { account_id: "acct_new2", referral_code: REF_CODE }, NOW);
    expect(referralRows(db2, "acct_new2")).toHaveLength(1);
    expect(referralRows(db2, "acct_ref")).toHaveLength(0);
    expect(accountRow(db2, "acct_new2").referral_settled_at).toBe(NOW);
    db2.close();
  });

  it("9. 开关关闭：忽略码、不发奖；referral_used 按已用处理", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref", { code: REF_CODE });
    addAccount(db, "acct_new");
    const env = referralEnv(db, { REFERRAL_ENABLED: "false" });
    await settleReferral(env, { account_id: "acct_new", referral_code: REF_CODE }, NOW);
    expect(referralRows(db, "acct_new")).toHaveLength(0);
    expect(accountRow(db, "acct_new").referral_settled_at).toBeNull();
    // 开关关着 = 没有可用码，界面不该显示输入行。
    expect(await referralUsed(env, "acct_new")).toBe(true);
    db.close();
  });

  it("9b. 开关关闭：/v1/wallet 的 referral_used 也是 true（界面隐藏输入行）", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_new");
    const env = {
      ...referralEnv(db, { REFERRAL_ENABLED: "false" }),
      ...(await authedEnv(db, "acct_new", "email")),
    };
    expect((await walletBody(env)).referral_used).toBe(true);
    db.close();
  });

  it("10. wallet.referral_used：用过 true、没用过 false、device true（不能充值）", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_used", { code: REF_CODE, referredBy: "acct_ref", settledAt: NOW });
    addAccount(db, "acct_fresh");
    addAccount(db, "acct_ref", { code: "ref_other000" });
    addAccount(db, "acct_dev", { kind: "device", email: null });

    const usedBody = await walletBody(await envFor(db, "acct_used"));
    const freshBody = await walletBody(await envFor(db, "acct_fresh"));
    const deviceBody = await walletBody(await envFor(db, "acct_dev", "device"));

    expect(usedBody.referral_used).toBe(true);
    expect(freshBody.referral_used).toBe(false);
    // device 不能充值，也按「已用」处理，界面不显示输入行。
    expect(deviceBody.referral_used).toBe(true);
    expect(await referralUsed(referralEnv(db), "acct_used")).toBe(true);
    db.close();
  });

  async function envFor(db: SqliteD1, accountId: string, kind: "email" | "device" = "email") {
    return { ...referralEnv(db), ...(await authedEnv(db, accountId, kind)) };
  }
});
