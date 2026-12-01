// 推荐奖励（referral-rewards.md §9）：直接跑真实 SQL 迁移，验证幂等键、封顶与终态解析。
import { describe, expect, it, vi } from "vitest";

import { handleEmailAuth } from "../src/auth_email";
import { buildLedgerReport } from "../src/billing_report";
import { sha256B64u, signAccessToken } from "../src/lib/crypto";
import {
  bindReferral,
  ensureReferralCode,
  readReferralConfig,
  settleReferral,
  type ReferralEnv,
} from "../src/referral";
import { handleTopups } from "../src/topups";
import { recordLedgerEntry, type LedgerInput, type LedgerResult } from "../src/wallet";
import { handleStripeWebhook } from "../src/webhooks/stripe";
import { openMigratedDb, sqliteAvailable, type SqliteD1 } from "./helpers/sqliteD1";

const NOW = Date.parse("2026-12-01T12:00:00Z");
const WEBHOOK_SECRET = "whsec_referral_test";

type Env = ReferralEnv & Record<string, unknown>;

function referralEnv(db: SqliteD1, overrides: Partial<Env> = {}): Env {
  return {
    DB: db as unknown as D1Database,
    REFERRAL_ENABLED: "true",
    REFERRAL_PERCENT: "10",
    REFERRAL_MAX_CENTS: "300",
    REFERRAL_MONTHLY_CAP: "10",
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
  }>("SELECT referral_code, referred_by, referral_settled_at, balance_cents FROM accounts WHERE id = ?", id)[0];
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
  };
}

function seedEmailCode(db: SqliteD1, email: string, code: string): Promise<void> {
  return sha256B64u(`${code}:${email}`).then((hash) => {
    db.run(
      "INSERT INTO email_codes (email, code_hash, expires_at, attempts, created_at, last_ip) VALUES (?, ?, ?, 0, ?, 'ip')",
      email,
      hash,
      NOW + 300_000,
      NOW - 1000,
    );
  });
}

function verifyRequest(email: string, code: string, extra: Record<string, unknown> = {}) {
  return new Request("https://example.com/v1/auth/email/verify", {
    method: "POST",
    headers: { "CF-Connecting-IP": "203.0.113.9" },
    body: JSON.stringify({
      email,
      code,
      device_id: "dev_login000000000000",
      secret_hash: "a".repeat(43),
      ...extra,
    }),
  });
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

function addTopup(db: SqliteD1, id: string, accountId: string, cents: number): void {
  db.run(
    "INSERT INTO topups (id, account_id, denomination_cents, product_id, checkout_session_id, checkout_url, status, created_at, paid_at) " +
      "VALUES (?, ?, ?, NULL, 'cs_referral', 'https://checkout.test/cs_referral', 'pending', ?, NULL)",
    id,
    accountId,
    cents,
    NOW,
  );
}

describe.skipIf(!sqliteAvailable())("推荐奖励", () => {
  it("配置：只有 REFERRAL_ENABLED=true 且数值合法才启用", () => {
    expect(readReferralConfig({ REFERRAL_ENABLED: "false" }).enabled).toBe(false);
    expect(readReferralConfig({ REFERRAL_ENABLED: "true", REFERRAL_PERCENT: "10", REFERRAL_MAX_CENTS: "300", REFERRAL_MONTHLY_CAP: "10" })).toEqual({
      enabled: true,
      percent: 10,
      maxCents: 300,
      monthlyCap: 10,
      dailyBudgetCents: 10_000,
      monthlyBudgetCents: 100_000,
    });
    expect(
      readReferralConfig({ REFERRAL_ENABLED: "true", REFERRAL_PERCENT: "x", REFERRAL_MAX_CENTS: "300", REFERRAL_MONTHLY_CAP: "10" }).enabled,
    ).toBe(false);
  });

  it("1. 首次充值 $6：双方各 +60 分，settled_at 写入", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref");
    addAccount(db, "acct_new", { referredBy: "acct_ref" });
    await settleReferral(referralEnv(db), "acct_new", 600, NOW);
    expect(referralRows(db, "acct_new")).toEqual([
      expect.objectContaining({ amount_cents: 60, ref_id: "referee:acct_new", kind: "topup" }),
    ]);
    expect(referralRows(db, "acct_ref")).toEqual([
      expect.objectContaining({ amount_cents: 60, ref_id: "referrer:acct_new" }),
    ]);
    expect(accountRow(db, "acct_new").referral_settled_at).toBe(NOW);
    db.close();
  });

  it("2/18. 第二次充值不再发；再次结算也不追回", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref");
    addAccount(db, "acct_new", { referredBy: "acct_ref" });
    await settleReferral(referralEnv(db), "acct_new", 600, NOW);
    await settleReferral(referralEnv(db), "acct_new", 1000, NOW + 1000);
    expect(referralRows(db, "acct_new")).toHaveLength(1);
    expect(referralRows(db, "acct_ref")).toHaveLength(1);
    expect(accountRow(db, "acct_ref").balance_cents).toBe(60);
    db.close();
  });

  it("3. 同一充值被两个事件重投：referral 靠账本幂等不重发", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref");
    addAccount(db, "acct_new", { referredBy: "acct_ref", email: "referee@example.com" });
    addTopup(db, "top_1", "acct_new", 600);
    const env = referralEnv(db, { STRIPE_WEBHOOK_SECRET: WEBHOOK_SECRET, ENVIRONMENT: "test" });

    const first = await handleStripeWebhook(await topupWebhookRequest("top_1", 600, "evt_1"), env);
    expect(first?.status).toBe(200);
    const settledAt = accountRow(db, "acct_new").referral_settled_at;
    expect(settledAt).toBeTruthy();
    // 换一个事件 id、同一个 session / topup：事件表去重不拦，creditTopup 会真正重跑。
    const second = await handleStripeWebhook(await topupWebhookRequest("top_1", 600, "evt_2"), env);
    expect(second?.status).toBe(200);

    expect(referralRows(db, "acct_new")).toHaveLength(1);
    expect(referralRows(db, "acct_ref")).toHaveLength(1);
    expect(accountRow(db, "acct_new").balance_cents).toBe(600 + 60);
    expect(accountRow(db, "acct_new").referral_settled_at).toBe(settledAt);
    db.close();
  });

  it("4. 推荐人不存在：被推荐人照常得奖、settled_at 仍写入", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_new", { referredBy: "acct_missing" });
    await expect(settleReferral(referralEnv(db), "acct_new", 600, NOW)).resolves.toBeUndefined();
    expect(referralRows(db, "acct_new")).toHaveLength(1);
    expect(accountRow(db, "acct_new").referral_settled_at).toBe(NOW);
    db.close();
  });

  it("5. 自荐：绑定忽略，结算也不发", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_self", { code: "ref_selffeed" });
    await bindReferral(referralEnv(db), "acct_self", "ref_selffeed");
    expect(accountRow(db, "acct_self").referred_by).toBeNull();

    db.run("UPDATE accounts SET referred_by = id WHERE id = 'acct_self'");
    await settleReferral(referralEnv(db), "acct_self", 600, NOW);
    expect(referralRows(db, "acct_self")).toHaveLength(0);
    db.close();
  });

  it("绑定：新邮箱账户带有效码 → referred_by 写入", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref", { code: "ref_abc234de" });
    const email = "invitee@example.com";
    await seedEmailCode(db, email, "123456");
    const env = {
      ...referralEnv(db),
      TOKEN_SIGNING_JWK: await signingJwk(),
      RESEND_API_KEY: "re_test",
      RESEND_FROM_EMAIL: "Veyl <no-reply@dessage.xyz>",
      ENVIRONMENT: "dev",
    };
    const response = await handleEmailAuth(
      verifyRequest(email, "123456", { referral_code: "ref_abc234de" }),
      env as never,
    );
    expect(response?.status).toBe(200);
    expect(
      db.rows<{ referred_by: string | null }>("SELECT referred_by FROM accounts WHERE email = ?", email)[0]
        .referred_by,
    ).toBe("acct_ref");
    db.close();
  });

  it("绑定：老邮箱账户再带码 → 忽略，不补绑", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref", { code: "ref_abc234de" });
    addAccount(db, "acct_old", { email: "old@example.com" });
    await seedEmailCode(db, "old@example.com", "123456");
    const env = {
      ...referralEnv(db),
      TOKEN_SIGNING_JWK: await signingJwk(),
      RESEND_API_KEY: "re_test",
      RESEND_FROM_EMAIL: "Veyl <no-reply@dessage.xyz>",
      ENVIRONMENT: "dev",
    };
    const response = await handleEmailAuth(
      verifyRequest("old@example.com", "123456", { referral_code: "ref_abc234de" }),
      env as never,
    );
    expect(response?.status).toBe(200);
    expect(accountRow(db, "acct_old").referred_by).toBeNull();
    db.close();
  });

  it("6/11/17. 码不存在、不传码、大写码都不影响登录且不绑定", async () => {
    for (const [email, extra] of [
      ["nobody@example.com", { referral_code: "ref_missing1" }],
      ["nocode@example.com", {}],
      ["upper@example.com", { referral_code: "REF_ABC234DE" }],
    ] as const) {
      const db = await openMigratedDb();
      addAccount(db, "acct_referrer", { code: "ref_abc234de" });
      await seedEmailCode(db, email, "123456");
      const env = {
        ...referralEnv(db),
        TOKEN_SIGNING_JWK: await signingJwk(),
        RESEND_API_KEY: "re_test",
        RESEND_FROM_EMAIL: "Veyl <no-reply@dessage.xyz>",
        ENVIRONMENT: "dev",
      };
      const response = await handleEmailAuth(verifyRequest(email, "123456", extra), env as never);
      expect(response?.status, email).toBe(200);
      const account = db.rows<{ referred_by: string | null }>(
        "SELECT referred_by FROM accounts WHERE email = ?",
        email,
      )[0];
      expect(account.referred_by, email).toBeNull();
      db.close();
    }
  });

  it("7. REFERRAL_ENABLED=false：绑定与发奖都不发生", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref", { code: "ref_abc234de" });
    addAccount(db, "acct_new");
    const env = referralEnv(db, { REFERRAL_ENABLED: "false" });
    await bindReferral(env, "acct_new", "ref_abc234de");
    expect(accountRow(db, "acct_new").referred_by).toBeNull();
    db.run("UPDATE accounts SET referred_by = 'acct_ref' WHERE id = 'acct_new'");
    await settleReferral(env, "acct_new", 600, NOW);
    expect(referralRows(db, "acct_new")).toHaveLength(0);
    expect(accountRow(db, "acct_new").referral_settled_at).toBeNull();
    db.close();
  });

  it("8. 首充 $100：单边封顶 300 分", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref");
    addAccount(db, "acct_new", { referredBy: "acct_ref" });
    await settleReferral(referralEnv(db), "acct_new", 10_000, NOW);
    expect(referralRows(db, "acct_new")[0].amount_cents).toBe(300);
    expect(referralRows(db, "acct_ref")[0].amount_cents).toBe(300);
    db.close();
  });

  it("9. 推荐人当月已结算 10 次：只发被推荐人那份", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref");
    addAccount(db, "acct_new", { referredBy: "acct_ref" });
    for (let i = 0; i < 10; i++) {
      db.run(
        "INSERT INTO wallet_ledger (id, account_id, kind, amount_cents, balance_after_cents, ref_type, ref_id, note, created_at) " +
          "VALUES (?, 'acct_ref', 'topup', 60, 60, 'referral', ?, NULL, ?)",
        `led_old_${i}`,
        `referrer:old_${i}`,
        NOW - 1000,
      );
    }
    await settleReferral(referralEnv(db), "acct_new", 600, NOW);
    expect(referralRows(db, "acct_new")).toHaveLength(1);
    expect(referralRows(db, "acct_ref")).toHaveLength(10);
    expect(accountRow(db, "acct_new").referral_settled_at).toBe(NOW);
    db.close();
  });

  it("被推荐人不是邮箱 / 已停用：不结算、不标记", async () => {
    for (const seed of [
      { kind: "device" as const, status: "active" },
      { kind: "email" as const, status: "disabled" },
    ]) {
      const db = await openMigratedDb();
      addAccount(db, "acct_ref");
      addAccount(db, "acct_new", { ...seed, referredBy: "acct_ref" });
      await settleReferral(referralEnv(db), "acct_new", 600, NOW);
      expect(referralRows(db, "acct_new"), String(seed.status)).toHaveLength(0);
      expect(referralRows(db, "acct_ref"), String(seed.status)).toHaveLength(0);
      expect(accountRow(db, "acct_new").referral_settled_at).toBeNull();
      db.close();
    }
  });

  it("reward < 1（首充金额太小）：不发、不标记", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref");
    addAccount(db, "acct_new", { referredBy: "acct_ref" });
    await settleReferral(referralEnv(db), "acct_new", 5, NOW);
    expect(referralRows(db, "acct_new")).toHaveLength(0);
    expect(accountRow(db, "acct_new").referral_settled_at).toBeNull();
    db.close();
  });

  it("被推荐人那笔写入失败（missing_account）：不抛错、照常收尾", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref");
    addAccount(db, "acct_new", { referredBy: "acct_ref" });
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      const writer = async (): Promise<LedgerResult> => ({ ok: false, reason: "missing_account" });
      await expect(
        settleReferral(referralEnv(db), "acct_new", 600, NOW, writer),
      ).resolves.toBeUndefined();
      expect(referralRows(db, "acct_new")).toHaveLength(0);
      expect(referralRows(db, "acct_ref")).toHaveLength(0);
      expect(accountRow(db, "acct_new").referral_settled_at).toBe(NOW);
      expect(warn.mock.calls.some(([msg]) => String(msg).includes("referee_skipped"))).toBe(true);
    } finally {
      warn.mockRestore();
      db.close();
    }
  });

  it("瞬时故障：writer 抛错 → settleReferral reject，settled_at 保持 NULL", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref");
    addAccount(db, "acct_new", { referredBy: "acct_ref" });
    const writer = async (): Promise<LedgerResult> => {
      throw new Error("d1 transient");
    };
    await expect(
      settleReferral(referralEnv(db), "acct_new", 600, NOW, writer),
    ).rejects.toThrow("d1 transient");
    expect(referralRows(db, "acct_new")).toHaveLength(0);
    expect(accountRow(db, "acct_new").referral_settled_at).toBeNull();
    db.close();
  });

  it("推荐人那笔写入失败：只 warn、settled_at 照写", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref");
    addAccount(db, "acct_new", { referredBy: "acct_ref" });
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      let calls = 0;
      const writer = async (
        walletEnv: { DB?: D1Database },
        input: LedgerInput,
      ): Promise<LedgerResult> => {
        calls += 1;
        if (calls === 2) return { ok: false, reason: "missing_account" };
        return recordLedgerEntry(walletEnv, input);
      };
      await settleReferral(referralEnv(db), "acct_new", 600, NOW, writer);
      expect(referralRows(db, "acct_new")).toHaveLength(1);
      expect(referralRows(db, "acct_ref")).toHaveLength(0);
      expect(accountRow(db, "acct_new").referral_settled_at).toBe(NOW);
      expect(warn.mock.calls.some(([msg]) => String(msg).includes("referrer_skipped"))).toBe(true);
    } finally {
      warn.mockRestore();
      db.close();
    }
  });

  it("预算超限（日 / 月）：双方都不发、settled_at 照写并记日志", async () => {
    for (const overrides of [
      { REFERRAL_DAILY_BUDGET_CENTS: "100" },
      { REFERRAL_MONTHLY_BUDGET_CENTS: "100" },
    ]) {
      const db = await openMigratedDb();
      addAccount(db, "acct_ref");
      addAccount(db, "acct_new", { referredBy: "acct_ref" });
      const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
      try {
        await settleReferral(referralEnv(db, overrides), "acct_new", 600, NOW);
        expect(referralRows(db, "acct_new"), JSON.stringify(overrides)).toHaveLength(0);
        expect(referralRows(db, "acct_ref"), JSON.stringify(overrides)).toHaveLength(0);
        expect(accountRow(db, "acct_new").referral_settled_at).toBe(NOW);
        expect(
          warn.mock.calls.some(([msg]) => String(msg).includes("[referral] budget_exceeded")),
        ).toBe(true);
      } finally {
        warn.mockRestore();
        db.close();
      }
    }
  });

  it("推荐人已停用：只发被推荐人那份", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref", { status: "disabled" });
    addAccount(db, "acct_new", { referredBy: "acct_ref" });
    await settleReferral(referralEnv(db), "acct_new", 600, NOW);
    expect(referralRows(db, "acct_new")).toHaveLength(1);
    expect(referralRows(db, "acct_ref")).toHaveLength(0);
    expect(accountRow(db, "acct_new").referral_settled_at).toBe(NOW);
    db.close();
  });

  it("预算累计：第一笔成功占用后，第二笔被 2×reward 预留拦下", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref");
    addAccount(db, "acct_new_a", { referredBy: "acct_ref" });
    addAccount(db, "acct_new_b", { referredBy: "acct_ref" });
    const env = referralEnv(db, { REFERRAL_DAILY_BUDGET_CENTS: "150" });

    await settleReferral(env, "acct_new_a", 600, NOW);
    expect(referralRows(db, "acct_new_a")).toHaveLength(1);
    expect(referralRows(db, "acct_ref")).toHaveLength(1);

    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      await settleReferral(env, "acct_new_b", 600, NOW);
      expect(referralRows(db, "acct_new_b")).toHaveLength(0);
      expect(referralRows(db, "acct_ref")).toHaveLength(1);
      expect(accountRow(db, "acct_new_b").referral_settled_at).toBe(NOW);
      expect(
        warn.mock.calls.some(([msg]) => String(msg).includes("[referral] budget_exceeded")),
      ).toBe(true);
    } finally {
      warn.mockRestore();
      db.close();
    }
  });

  it("并发错额：被推荐人已是 duplicate 时，推荐人按账本实际金额写", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_ref");
    addAccount(db, "acct_new", { referredBy: "acct_ref" });
    // 另一个并发结算已按 $6 首充给被推荐人记了 60。
    await recordLedgerEntry(
      { DB: db as unknown as D1Database },
      {
        accountId: "acct_new",
        kind: "topup",
        amountCents: 60,
        refType: "referral",
        refId: "referee:acct_new",
      },
    );

    let calls = 0;
    const writer = async (
      walletEnv: { DB?: D1Database },
      input: LedgerInput,
    ): Promise<LedgerResult> => {
      calls += 1;
      // 本次按 $100 首充算出 300，但被推荐人那笔已经是别人的 60。
      if (calls === 1) return { ok: false, reason: "duplicate" };
      return recordLedgerEntry(walletEnv, input);
    };
    await settleReferral(referralEnv(db), "acct_new", 10_000, NOW, writer);

    expect(referralRows(db, "acct_new")).toEqual([
      expect.objectContaining({ amount_cents: 60, ref_id: "referee:acct_new" }),
    ]);
    expect(referralRows(db, "acct_ref")).toEqual([
      expect.objectContaining({ amount_cents: 60, ref_id: "referrer:acct_new" }),
    ]);
    expect(accountRow(db, "acct_new").referral_settled_at).toBe(NOW);
    db.close();
  });

  it("10/12. 邮箱账户读 wallet：惰性生成且唯一，重复读不变", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_mail", { email: "mail@example.com" });
    const env = { ...referralEnv(db), ...(await authedEnv(db, "acct_mail", "email")) };
    const first = await walletBody(env);
    expect(first.referral_code).toMatch(/^ref_[a-z2-9]{8}$/);
    const second = await walletBody(env);
    expect(second.referral_code).toBe(first.referral_code);
    db.close();
  });

  it("REFERRAL_ENABLED=false：读 wallet 不生成、不返回推荐码", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_mail", { email: "mail@example.com" });
    const env = await authedEnv(db, "acct_mail", "email");
    const body = await walletBody({ ...env, REFERRAL_ENABLED: "false" });
    expect("referral_code" in body).toBe(false);
    expect(accountRow(db, "acct_mail").referral_code).toBeNull();
    db.close();
  });

  it("14. 匿名 device 账户读 wallet：不生成、不返回", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_dev", { kind: "device", email: null });
    const env = await authedEnv(db, "acct_dev", "device");
    const body = await walletBody(env);
    expect("referral_code" in body).toBe(false);
    expect(accountRow(db, "acct_dev").referral_code).toBeNull();
    db.close();
  });

  it("13. 账单里 referral 行独立成「推荐奖励」并计入 bonus_cents", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_mail", { email: "mail@example.com", balanceCents: 660 });
    db.run(
      "INSERT INTO wallet_ledger (id, account_id, kind, amount_cents, balance_after_cents, ref_type, ref_id, note, created_at) " +
        "VALUES ('led_topup', 'acct_mail', 'topup', 600, 600, 'stripe_payment', 'top_x', NULL, ?)",
      NOW - 2000,
    );
    db.run(
      "INSERT INTO wallet_ledger (id, account_id, kind, amount_cents, balance_after_cents, ref_type, ref_id, note, created_at) " +
        "VALUES ('led_ref', 'acct_mail', 'topup', 60, 660, 'referral', 'referee:acct_mail', NULL, ?)",
      NOW - 1000,
    );
    const report = await buildLedgerReport(db as unknown as D1Database, "acct_mail", 30, NOW);
    expect(report.entries.map((entry) => entry.kind)).toEqual(["referral", "topup"]);
    expect(report.totals).toEqual({ topup_cents: 600, bonus_cents: 60, charge_cents: 0 });
    db.close();
  });

  it("15. 基数只取本次入账金额：device 账户的旧充值不参与计算", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_dev", { kind: "device", email: null });
    db.run(
      "INSERT INTO topups (id, account_id, denomination_cents, product_id, status, created_at) VALUES ('top_old', 'acct_dev', 10000, NULL, 'paid', 0)",
    );
    addAccount(db, "acct_ref");
    addAccount(db, "acct_new", { referredBy: "acct_ref" });
    db.run("UPDATE accounts SET merged_into = 'acct_new', status = 'disabled' WHERE id = 'acct_dev'");
    await settleReferral(referralEnv(db), "acct_new", 600, NOW);
    expect(referralRows(db, "acct_new")[0].amount_cents).toBe(60);
    db.close();
  });

  it("16. 推荐人被并入终态账户：奖励记到终态，ref_id 仍以被推荐人命名", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_old", { mergedInto: "acct_terminal", status: "disabled" });
    addAccount(db, "acct_terminal");
    addAccount(db, "acct_new", { referredBy: "acct_old" });
    await settleReferral(referralEnv(db), "acct_new", 600, NOW);
    expect(referralRows(db, "acct_terminal")).toEqual([
      expect.objectContaining({ amount_cents: 60, ref_id: "referrer:acct_new" }),
    ]);
    expect(referralRows(db, "acct_old")).toHaveLength(0);
    db.close();
  });

  it("16b. 终态解不出（断链）：只发被推荐人那份且不抛错", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_broken", { mergedInto: "acct_ghost", status: "disabled" });
    addAccount(db, "acct_new", { referredBy: "acct_broken" });
    await expect(settleReferral(referralEnv(db), "acct_new", 600, NOW)).resolves.toBeUndefined();
    expect(referralRows(db, "acct_new")).toHaveLength(1);
    expect(accountRow(db, "acct_new").referral_settled_at).toBe(NOW);
    db.close();
  });

  it("19. 发码命中唯一索引冲突：重新生成后拿到新码", async () => {
    const db = await openMigratedDb();
    addAccount(db, "acct_mail");
    addAccount(db, "acct_other", { code: "ref_aaaaaaaa" });
    const attempts = ["ref_aaaaaaaa", "ref_bbbbbbbb"];
    let index = 0;
    const code = await ensureReferralCode(referralEnv(db), "acct_mail", () => attempts[index++] ?? "ref_cccccccc");
    expect(code).toBe("ref_bbbbbbbb");
    expect(accountRow(db, "acct_mail").referral_code).toBe("ref_bbbbbbbb");
    db.close();
  });
});
