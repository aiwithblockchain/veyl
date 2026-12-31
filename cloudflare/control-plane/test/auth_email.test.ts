// 邮箱验证码登录（login-and-payment.md §2）：发码、冷却、失败上限、合并、登出。
import { afterEach, describe, expect, it, vi } from "vitest";

import { handleEmailAuth } from "../src/auth_email";
import { FakeD1 } from "./helpers/fakeD1";
import { assertSqlMatchesSchema } from "./helpers/schemaGuard";

const EMAIL = "buyer@example.com";
const DEVICE = "dev_signin000000000000";
const DEVICE_HASH = "a".repeat(43);

async function signingJwk(): Promise<string> {
  const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, [
    "sign",
    "verify",
  ])) as CryptoKeyPair;
  return JSON.stringify(await crypto.subtle.exportKey("jwk", pair.privateKey));
}

interface SentEmail {
  from: { email: string; name: string };
  to: string;
  subject: string;
  html: string;
  text: string;
}

let lastEmail: SentEmail | null = null;

const DEVICE_PROFILE_UPDATE_SQL =
  "update devices set last_seen_at = ?, app_version = coalesce(?, app_version), platform = coalesce(?, platform) where id = ?";

/** FakeD1 只覆盖旧的设备更新形态；这里按同一 SQL 语义补上平台/版本的可选更新。 */
function patchDeviceProfileUpdates(db: FakeD1): void {
  const prepare = db.prepare.bind(db);
  db.prepare = ((sql: string) => {
    const normalised = sql.replace(/\s+/g, " ").trim().toLowerCase();
    if (normalised !== DEVICE_PROFILE_UPDATE_SQL) return prepare(sql);
    let args: unknown[] = [];
    const statement = {
      bind(...bound: unknown[]) {
        args = bound;
        return statement;
      },
      async run() {
        assertSqlMatchesSchema(normalised, args);
        const device = db.rows("devices").find((row) => row.id === args[3]);
        if (!device) return { success: true, meta: { changes: 0 } };
        device.last_seen_at = args[0];
        if (args[1] != null) device.app_version = args[1];
        if (args[2] != null) device.platform = args[2];
        return { success: true, meta: { changes: 1 } };
      },
      async first() {
        return null;
      },
      async all() {
        return { results: [] };
      },
    };
    return statement as unknown as ReturnType<FakeD1["prepare"]>;
  }) as FakeD1["prepare"];
}

async function makeEnv(db: FakeD1, ip = "203.0.113.1") {
  patchDeviceProfileUpdates(db);
  return {
    DB: db as unknown as D1Database,
    TOKEN_SIGNING_JWK: await signingJwk(),
    EMAIL: {
      send: vi.fn(async (message: SentEmail) => {
        lastEmail = message;
        return { messageId: "email_1" };
      }),
    },
    EMAIL_FROM: "no-reply@example.com",
    RESEND_API_KEY: undefined as string | undefined,
    RESEND_FROM_EMAIL: undefined as string | undefined,
    ENVIRONMENT: "dev",
    // 打开推荐开关：验证登录路径确实不再读它（关着会让相关断言空转）。
    REFERRAL_ENABLED: "true",
    ip,
  };
}

type TestEnv = Awaited<ReturnType<typeof makeEnv>>;

/** 清空上一条记录；验证码从 HTML 正文里取出来（真实环境里这当然不该被读到）。 */
function stubEmail(): { code: () => string } {
  lastEmail = null;
  return { code: () => /(\d{6})/.exec(lastEmail?.html ?? "")?.[1] ?? "" };
}

function startRequest(env: TestEnv, email = EMAIL) {
  return new Request("https://example.com/v1/auth/email/start", {
    method: "POST",
    headers: { "CF-Connecting-IP": env.ip },
    body: JSON.stringify({ email }),
  });
}

function verifyRequest(env: TestEnv, code: string, overrides: Record<string, unknown> = {}) {
  return new Request("https://example.com/v1/auth/email/verify", {
    method: "POST",
    headers: { "CF-Connecting-IP": env.ip },
    body: JSON.stringify({
      email: EMAIL,
      code,
      device_id: DEVICE,
      secret_hash: DEVICE_HASH,
      platform: "macos",
      ...overrides,
    }),
  });
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("发验证码", () => {
  it("发成功后 60 秒内重发被冷却挡住", async () => {
    const db = new FakeD1();
    const env = await makeEnv(db);
    stubEmail();

    const first = await handleEmailAuth(startRequest(env), env as never);
    expect(first?.status).toBe(200);
    expect(((await first!.json()) as { sent: boolean }).sent).toBe(true);

    const second = await handleEmailAuth(startRequest(env), env as never);
    expect(second?.status).toBe(429);
    const body = (await second!.json()) as { details: { reason: string; retry_after_seconds: number } };
    expect(body.details.reason).toBe("email_cooldown");
    expect(body.details.retry_after_seconds).toBeGreaterThan(0);
  });

  it("邮箱格式不对直接拒绝", async () => {
    const db = new FakeD1();
    const env = await makeEnv(db);
    stubEmail();
    const res = await handleEmailAuth(startRequest(env, "not-an-email"), env as never);
    expect(res?.status).toBe(409);
    const body = (await res!.json()) as { details: { reason: string } };
    expect(body.details.reason).toBe("email_invalid");
  });
});

describe("校验验证码", () => {
  it("登录成功会把设备并入邮箱账户并回 email 令牌", async () => {
    const db = new FakeD1();
    const env = await makeEnv(db);
    const mail = stubEmail();

    // 设备先以匿名身份存在，服务器挂在这个匿名账户下。
    db.rows("accounts").push({ id: "acct_anon", kind: "device", email: null, status: "active", merged_into: null, created_at: 0 });
    db.rows("devices").push({
      id: DEVICE,
      account_id: "acct_anon",
      secret_hash: DEVICE_HASH,
      platform: "macos",
      app_version: "1.0.0",
      refresh_family: "rf",
      created_at: 0,
      last_seen_at: 0,
      revoked_at: null,
    });
    db.rows("orders").push({ id: "ord_old", account_id: "acct_anon" });

    await handleEmailAuth(startRequest(env), env as never);
    const res = await handleEmailAuth(
      verifyRequest(env, mail.code(), { platform: "windows", app_version: "1.2.3" }),
      env as never,
    );
    expect(res?.status).toBe(200);
    const tokens = (await res!.json()) as {
      account_id: string;
      account_kind: string;
      email: string;
      device_id: string;
    };
    expect(tokens.account_kind).toBe("email");
    expect(tokens.email).toBe(EMAIL);
    expect(tokens.device_id).toBe(DEVICE);

    const emailAccount = db.rows("accounts").find((row) => row.kind === "email")!;
    expect(tokens.account_id).toBe(emailAccount.id);
    // 设备与订单都搬到了邮箱账户下，旧匿名账户作废；同时更新活跃时间与版本/平台。
    expect(db.rows("devices")[0].account_id).toBe(emailAccount.id);
    expect(db.rows("devices")[0].platform).toBe("windows");
    expect(db.rows("devices")[0].app_version).toBe("1.2.3");
    expect(Number(db.rows("devices")[0].last_seen_at)).toBeGreaterThan(0);
    expect(db.rows("orders")[0].account_id).toBe(emailAccount.id);
    expect(db.rows("accounts").find((row) => row.id === "acct_anon")!.merged_into).toBe(emailAccount.id);
  });

  it("已有设备再次登录：更新 last_seen_at、platform 与 app_version", async () => {
    const db = new FakeD1();
    const env = await makeEnv(db);
    const mail = stubEmail();
    db.rows("accounts").push({
      id: "acct_email",
      kind: "email",
      email: EMAIL,
      status: "active",
      merged_into: null,
      created_at: 0,
    });
    db.rows("devices").push({
      id: DEVICE,
      account_id: "acct_email",
      secret_hash: DEVICE_HASH,
      platform: "macos",
      app_version: "1.0.0",
      refresh_family: "rf",
      created_at: 0,
      last_seen_at: 1000,
      revoked_at: null,
    });

    await handleEmailAuth(startRequest(env), env as never);
    const before = Date.now();
    const res = await handleEmailAuth(
      verifyRequest(env, mail.code(), { platform: "windows", app_version: " 1.2.3 " }),
      env as never,
    );
    expect(res?.status).toBe(200);
    const device = db.rows("devices")[0];
    expect(device.platform).toBe("windows");
    expect(device.app_version).toBe("1.2.3");
    expect(Number(device.last_seen_at)).toBeGreaterThan(1000);
    expect(Number(device.last_seen_at)).toBeGreaterThanOrEqual(before);
  });

  it("已有设备不带或带非法版本/平台：保留原值并更新 last_seen_at", async () => {
    const db = new FakeD1();
    const env = await makeEnv(db);
    const mail = stubEmail();
    db.rows("accounts").push({
      id: "acct_email",
      kind: "email",
      email: EMAIL,
      status: "active",
      merged_into: null,
      created_at: 0,
    });
    db.rows("devices").push({
      id: DEVICE,
      account_id: "acct_email",
      secret_hash: DEVICE_HASH,
      platform: "windows",
      app_version: "1.0.0",
      refresh_family: "rf",
      created_at: 0,
      last_seen_at: 1000,
      revoked_at: null,
    });

    await handleEmailAuth(startRequest(env), env as never);
    const before = Date.now();
    const first = await handleEmailAuth(
      verifyRequest(env, mail.code(), { platform: undefined, app_version: undefined }),
      env as never,
    );
    expect(first?.status).toBe(200);
    const device = db.rows("devices")[0];
    expect(device.app_version).toBe("1.0.0");
    expect(device.platform).toBe("windows");
    expect(Number(device.last_seen_at)).toBeGreaterThan(1000);
    expect(Number(device.last_seen_at)).toBeGreaterThanOrEqual(before);

    db.rows("email_codes").forEach((row) => {
      row.created_at = Number(row.created_at) - 120_000;
    });
    await handleEmailAuth(startRequest(env), env as never);
    const second = await handleEmailAuth(
      verifyRequest(env, mail.code(), { platform: "linux", app_version: "   " }),
      env as never,
    );
    expect(second?.status).toBe(200);
    expect(device.app_version).toBe("1.0.0");
    expect(device.platform).toBe("windows");
  });

  it("新设备登录：写入请求带的 platform 与 app_version", async () => {
    const db = new FakeD1();
    const env = await makeEnv(db);
    const mail = stubEmail();

    await handleEmailAuth(startRequest(env), env as never);
    const before = Date.now();
    const res = await handleEmailAuth(
      verifyRequest(env, mail.code(), { platform: "windows", app_version: "2.0.0" }),
      env as never,
    );
    expect(res?.status).toBe(200);
    expect(db.rows("devices")).toHaveLength(1);
    const device = db.rows("devices")[0];
    expect(device.platform).toBe("windows");
    expect(device.app_version).toBe("2.0.0");
    expect(Number(device.last_seen_at)).toBeGreaterThanOrEqual(before);
  });

  it("新设备不带 platform/app_version：兜底 macos/unknown", async () => {
    const db = new FakeD1();
    const env = await makeEnv(db);
    const mail = stubEmail();

    await handleEmailAuth(startRequest(env), env as never);
    const res = await handleEmailAuth(
      verifyRequest(env, mail.code(), { platform: undefined, app_version: undefined }),
      env as never,
    );
    expect(res?.status).toBe(200);
    const device = db.rows("devices")[0];
    expect(device.platform).toBe("macos");
    expect(device.app_version).toBe("unknown");
    expect(Number(device.last_seen_at)).toBeGreaterThan(0);
  });

  it("设备校验失败不消费验证码：换对凭据后同一个码还能用", async () => {
    const db = new FakeD1();
    const env = await makeEnv(db);
    const mail = stubEmail();
    db.rows("accounts").push({
      id: "acct_anon",
      kind: "device",
      email: null,
      status: "active",
      merged_into: null,
      created_at: 0,
    });
    db.rows("devices").push({
      id: DEVICE,
      account_id: "acct_anon",
      secret_hash: DEVICE_HASH,
      platform: "macos",
      app_version: "1.0.0",
      refresh_family: "rf",
      created_at: 0,
      last_seen_at: 0,
      revoked_at: null,
    });

    await handleEmailAuth(startRequest(env), env as never);
    const code = mail.code();

    // 凭据不对：不消费码、不计数，用户还能用同一个码重试。
    const mismatch = await handleEmailAuth(
      verifyRequest(env, code, { secret_hash: "b".repeat(43) }),
      env as never,
    );
    expect(mismatch?.status).toBe(409);
    expect(((await mismatch!.json()) as { details: { reason: string } }).details.reason).toBe(
      "device_mismatch",
    );
    expect(db.rows("email_codes")).toHaveLength(1);
    expect(db.rows("email_codes")[0].attempts).toBe(0);

    // 设备被停用同理：码还在。
    db.rows("devices")[0].revoked_at = Date.now();
    const revoked = await handleEmailAuth(verifyRequest(env, code), env as never);
    expect(revoked?.status).toBe(403);
    expect(db.rows("email_codes")).toHaveLength(1);

    db.rows("devices")[0].revoked_at = null;
    const ok = await handleEmailAuth(verifyRequest(env, code), env as never);
    expect(ok?.status).toBe(200);
  });

  it("验证码错误返回剩余次数，错满三次作废", async () => {
    const db = new FakeD1();
    const env = await makeEnv(db);
    const mail = stubEmail();
    await handleEmailAuth(startRequest(env), env as never);
    const code = mail.code();
    const wrong = code === "000000" ? "111111" : "000000";

    const first = await handleEmailAuth(verifyRequest(env, wrong), env as never);
    expect(first?.status).toBe(409);
    expect(((await first!.json()) as { details: { attempts_remaining: number } }).details.attempts_remaining).toBe(2);

    await handleEmailAuth(verifyRequest(env, wrong), env as never);
    await handleEmailAuth(verifyRequest(env, wrong), env as never);

    // 第 4 次即使输对也不能再登录。
    const after = await handleEmailAuth(verifyRequest(env, code), env as never);
    expect(after?.status).toBe(409);
    const body = (await after!.json()) as { details: { reason: string } };
    expect(body.details.reason).toBe("too_many_attempts");
  });

  it("同一个验证码连续校验两次：第二次必须失败，且不再签发令牌", async () => {
    const db = new FakeD1();
    const env = await makeEnv(db);
    const mail = stubEmail();
    db.rows("accounts").push({
      id: "acct_anon",
      kind: "device",
      email: null,
      status: "active",
      merged_into: null,
      created_at: 0,
    });
    db.rows("devices").push({
      id: DEVICE,
      account_id: "acct_anon",
      secret_hash: DEVICE_HASH,
      platform: "macos",
      app_version: "1.0.0",
      refresh_family: "rf",
      created_at: 0,
      last_seen_at: 0,
      revoked_at: null,
    });

    await handleEmailAuth(startRequest(env), env as never);
    const code = mail.code();
    const first = await handleEmailAuth(verifyRequest(env, code), env as never);
    expect(first?.status).toBe(200);
    const tokensAfterFirst = db.rows("refresh_tokens").length;

    // 消费验证码是一条带守卫的 DELETE：第二次拿不到行，不能签发第二套令牌。
    // 语义是「已经用过」，不是「过期」。
    const second = await handleEmailAuth(verifyRequest(env, code), env as never);
    expect(second?.status).toBe(409);
    const body = (await second!.json()) as { details: { reason: string } };
    expect(body.details.reason).toBe("code_used");
    expect(db.rows("refresh_tokens")).toHaveLength(tokensAfterFirst);
  });

  it("同一邮箱第二次登录复用同一个账户，不会建出第二个", async () => {
    const db = new FakeD1();
    const env = await makeEnv(db);
    const mail = stubEmail();

    await handleEmailAuth(startRequest(env), env as never);
    const first = (await (await handleEmailAuth(verifyRequest(env, mail.code()), env as never))!.json()) as {
      account_id: string;
    };

    // 绕过 60 秒冷却，再走一次完整登录。
    db.rows("email_codes").forEach((row) => {
      row.created_at = Number(row.created_at) - 120_000;
    });
    await handleEmailAuth(startRequest(env), env as never);
    const second = (await (await handleEmailAuth(verifyRequest(env, mail.code()), env as never))!.json()) as {
      account_id: string;
    };

    expect(second.account_id).toBe(first.account_id);
    expect(db.rows("accounts").filter((row) => row.kind === "email")).toHaveLength(1);
  });

  it("设备已登录另一个邮箱时拒绝隐式换绑", async () => {
    const db = new FakeD1();
    const env = await makeEnv(db);
    const mail = stubEmail();

    db.rows("accounts").push({
      id: "acct_other",
      kind: "email",
      email: "someone@example.com",
      status: "active",
      merged_into: null,
      created_at: 0,
    });
    db.rows("devices").push({
      id: DEVICE,
      account_id: "acct_other",
      secret_hash: DEVICE_HASH,
      platform: "macos",
      app_version: "1.0.0",
      refresh_family: "rf",
      created_at: 0,
      last_seen_at: 0,
      revoked_at: null,
    });

    await handleEmailAuth(startRequest(env), env as never);
    const res = await handleEmailAuth(verifyRequest(env, mail.code()), env as never);
    expect(res?.status).toBe(409);
    const body = (await res!.json()) as { details: { reason: string } };
    expect(body.details.reason).toBe("account_conflict");
  });

  it("新邮箱账户登录时带 referral_code：成功但不写 referred_by", async () => {
    const db = new FakeD1();
    const env = await makeEnv(db);
    const mail = stubEmail();
    db.rows("accounts").push({
      id: "acct_referrer",
      kind: "email",
      email: "referrer@example.com",
      status: "active",
      merged_into: null,
      created_at: 0,
      referral_code: "ref_abc234de",
    });

    await handleEmailAuth(startRequest(env), env as never);
    const res = await handleEmailAuth(
      verifyRequest(env, mail.code(), { referral_code: "ref_abc234de" }),
      env as never,
    );
    expect(res?.status).toBe(200);
    const account = db.rows("accounts").find((row) => row.email === EMAIL)!;
    expect(account.referred_by ?? null).toBeNull();
  });

  it("老邮箱账户登录时带 referral_code：成功且不写 referred_by", async () => {
    const db = new FakeD1();
    const env = await makeEnv(db);
    const mail = stubEmail();
    db.rows("accounts").push({
      id: "acct_referrer",
      kind: "email",
      email: "referrer@example.com",
      status: "active",
      merged_into: null,
      created_at: 0,
      referral_code: "ref_abc234de",
    });
    db.rows("accounts").push({
      id: "acct_old",
      kind: "email",
      email: EMAIL,
      status: "active",
      merged_into: null,
      created_at: 0,
    });

    await handleEmailAuth(startRequest(env), env as never);
    const res = await handleEmailAuth(
      verifyRequest(env, mail.code(), { referral_code: "ref_abc234de" }),
      env as never,
    );
    expect(res?.status).toBe(200);
    const tokens = (await res!.json()) as { account_id: string };
    expect(tokens.account_id).toBe("acct_old");
    expect(
      db.rows("accounts").find((row) => row.id === "acct_old")!.referred_by ?? null,
    ).toBeNull();
  });
});

describe("发信失败与兜底", () => {
  function failingEmail(code: string) {
    return vi.fn(async (_message: SentEmail): Promise<{ messageId: string }> => {
      throw Object.assign(new Error(`send failed: ${code}`), { code });
    });
  }

  it("额度耗尽且配置了 Resend：兜底发送，仍对调用方返回 sent", async () => {
    const db = new FakeD1();
    const env = await makeEnv(db);
    env.EMAIL.send = failingEmail("E_DAILY_LIMIT_EXCEEDED") as unknown as typeof env.EMAIL.send;
    env.RESEND_API_KEY = "re_test";
    env.RESEND_FROM_EMAIL = "Veyl <no-reply@example.com>";
    const fetchMock = vi.fn(async () => new Response(JSON.stringify({ id: "email_1" }), { status: 200 }));
    vi.stubGlobal("fetch", fetchMock);

    const res = await handleEmailAuth(startRequest(env), env as never);
    expect(res?.status).toBe(200);
    expect(((await res!.json()) as { sent: boolean }).sent).toBe(true);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it("收件人被抑制：不换 Resend 重发，仍静默返回 sent", async () => {
    const db = new FakeD1();
    const env = await makeEnv(db);
    env.EMAIL.send = failingEmail("E_RECIPIENT_SUPPRESSED") as unknown as typeof env.EMAIL.send;
    env.RESEND_API_KEY = "re_test";
    env.RESEND_FROM_EMAIL = "Veyl <no-reply@example.com>";
    const fetchMock = vi.fn(async () => new Response(JSON.stringify({ id: "email_1" }), { status: 200 }));
    vi.stubGlobal("fetch", fetchMock);

    const res = await handleEmailAuth(startRequest(env), env as never);
    expect(res?.status).toBe(200);
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("未配置 binding：不向调用方抛错，仍返回 sent", async () => {
    const db = new FakeD1();
    const env = await makeEnv(db);
    const bare = { ...env, EMAIL: undefined, EMAIL_FROM: undefined } as unknown as TestEnv;
    const fetchMock = vi.fn(async () => new Response(JSON.stringify({}), { status: 200 }));
    vi.stubGlobal("fetch", fetchMock);

    const res = await handleEmailAuth(startRequest(bare), bare as never);
    expect(res?.status).toBe(200);
    expect(((await res!.json()) as { sent: boolean }).sent).toBe(true);
    expect(fetchMock).not.toHaveBeenCalled();
  });
});
