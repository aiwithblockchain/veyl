import { afterEach, describe, expect, it, vi } from "vitest";

import { signAccessToken, sha256B64u } from "../src/lib/crypto";
import { firewallName } from "../src/providers/digitalocean";
import { destroyUnpaidServer, handleServers } from "../src/servers";
import { runBilling } from "../src/billing";
import { FakeD1 } from "./helpers/fakeD1";

const ACCOUNT = "acct_test0000000000000000";
const DEVICE = "dev_test00000000000000000";
const SERVER = "srv_test0000000000000000";
const PROVIDER_ID = "4242";

async function signingJwk(): Promise<string> {
  const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, [
    "sign",
    "verify",
  ])) as CryptoKeyPair;
  return JSON.stringify(await crypto.subtle.exportKey("jwk", pair.privateKey));
}

/** 存量 upfront 订单在 checkout 时写过一笔 charge；退款必须能查到它。 */
function seedCharge(db: FakeD1, cents: number) {
  db.rows("wallet_ledger").push({
    id: `led_charge_${cents}`,
    account_id: ACCOUNT,
    kind: "charge",
    amount_cents: -cents,
    balance_after_cents: 0,
    ref_type: "order",
    ref_id: "ord_test",
    note: null,
    created_at: Date.now() - 1000,
  });
}

function seedServer(db: FakeD1, state: string) {
  db.rows("servers").push({
    id: SERVER,
    account_id: ACCOUNT,
    order_id: "ord_test",
    provider: "digitalocean",
    provider_id: PROVIDER_ID,
    name: "我的服务器0001",
    region: "sgp1",
    plan: "s-1vcpu-1gb",
    hourly_usd: 0.00893,
    monthly_usd: 6,
    state,
    node_port: 20443,
    ip: "203.0.113.10",
    node_id: null,
    enrollment_hash: null,
    enrollment_expires_at: null,
    enrollment_used_at: null,
    firewall_id: null,
    created_at: Date.now(),
    updated_at: Date.now(),
    destroyed_at: null,
  });
}

async function envWith(db: FakeD1, jwk: string) {
  db.rows("accounts").push({ id: ACCOUNT, status: "active" });
  db.rows("devices").push({ id: DEVICE, account_id: ACCOUNT, revoked_at: null });
  const token = await signAccessToken(jwk, {
    sub: ACCOUNT,
    did: DEVICE,
    iat: Math.floor(Date.now() / 1000),
    exp: Math.floor(Date.now() / 1000) + 600,
    jti: "jti_destroy",
  });
  return {
    DB: db as unknown as D1Database,
    TOKEN_SIGNING_JWK: jwk,
    DO_API_TOKEN: "do-token",
    ENVIRONMENT: "test",
    token,
  };
}

function destroyRequest(token: string) {
  return new Request(`https://example.com/v1/servers/${SERVER}/destroy`, {
    method: "POST",
    headers: { authorization: `Bearer ${token}` },
  });
}

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("创建中禁止用户销毁（provisioning-lockout.md）", () => {
  it.each(["creating", "booting", "installing", "verifying"])(
    "%s：409 server_provisioning，状态/订单/账本/审计都不变",
    async (state) => {
      const db = new FakeD1();
      const env = await envWith(db, await signingJwk());
      seedServer(db, state);
      const beforeUpdatedAt = db.rows("servers")[0].updated_at;
      const fetchSpy = vi.fn(async () => new Response(null, { status: 204 }));
      vi.stubGlobal("fetch", fetchSpy);

      const res = await handleServers(destroyRequest(env.token), env as never);

      expect(res?.status).toBe(409);
      const body = (await res!.json()) as {
        code: string;
        retryable: boolean;
        details: { reason: string; state: string };
      };
      expect(body.code).toBe("PRECONDITION_FAILED");
      expect(body.retryable).toBe(false);
      expect(body.details).toEqual({ reason: "server_provisioning", state });
      // 一个 DO 请求都不该发出去：拒绝发生在写 destroying 之前。
      expect(fetchSpy).not.toHaveBeenCalled();
      const server = db.rows("servers")[0];
      expect(server.state).toBe(state);
      expect(server.destroyed_at ?? null).toBeNull();
      expect(server.updated_at).toBe(beforeUpdatedAt);
      expect(db.rows("audit_log")).toHaveLength(0);
      expect(db.rows("wallet_ledger")).toHaveLength(0);
    },
  );

  it("destroying：允许重试销毁（不是创建中）", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "destroying");
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(null, { status: 204 })),
    );

    const res = await handleServers(destroyRequest(env.token), env as never);

    expect(res?.status).toBe(204);
    expect(db.rows("servers")[0].state).toBe("destroyed");
  });

  it("healthy：照常销毁", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "healthy");
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(null, { status: 204 })),
    );

    const res = await handleServers(destroyRequest(env.token), env as never);

    expect(res?.status).toBe(204);
    expect(db.rows("servers")[0].state).toBe("destroyed");
  });

  it("失败态（error）的用户销毁同批关单，补建不会再把它建出来", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "error");
    // 建机没走完就失败：`provider_id` 还是空的，补建扫描正是靠这个条件命中的。
    db.rows("servers")[0].provider_id = null;
    seedCharge(db, 600);
    db.rows("orders").push({
      id: "ord_test",
      account_id: ACCOUNT,
      region: "sgp1",
      plan: "s-1vcpu-1gb",
      amount_cents: 600,
      charge_mode: "upfront",
      state: "paid",
      paid_via: "wallet",
      failure_code: "firewall_failed",
      failure_stage: "creating",
      created_at: Date.now() - 60 * 60 * 1000,
      paid_at: Date.now() - 60 * 60 * 1000,
    });
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(null, { status: 204 })),
    );

    const res = await handleServers(destroyRequest(env.token), env as never);

    expect(res?.status).toBe(204);
    expect(db.rows("servers")[0].state).toBe("destroyed");
    const order = db.rows("orders")[0];
    expect(order.state).toBe("failed");
    expect(order.failure_code).toBe("user_destroyed");
    // 原失败阶段保留，只补失败原因。
    expect(order.failure_stage).toBe("creating");

    // 再跑一轮计费：补建扫描不得把这条已经销毁的行重新建出来。
    const report = await runBilling(env as never);
    expect(report.rebuilt).toBe(0);
    expect(db.rows("audit_log").some((row) => row.action === "provision.created")).toBe(false);
    expect(db.rows("servers")).toHaveLength(1);
  });

  it("判断瞬间行被改成 destroyed：用户收到 204 而不是 409", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");
    db.beforeDestroyClaim = () => {
      Object.assign(db.rows("servers")[0], { state: "destroyed", destroyed_at: Date.now() });
    };

    const res = await handleServers(destroyRequest(env.token), env as never);

    expect(res?.status).toBe(204);
    expect(db.rows("servers")[0].state).toBe("destroyed");
  });

  it("判断瞬间行从 booting 变成 error：不误拒，照常销毁并关单", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "booting");
    db.rows("orders").push({
      id: "ord_test",
      account_id: ACCOUNT,
      state: "paid",
      charge_mode: "upfront",
      created_at: Date.now() - 60 * 60 * 1000,
    });
    db.beforeDestroyClaim = () => {
      db.rows("servers")[0].state = "error";
    };
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(null, { status: 204 })),
    );

    const res = await handleServers(destroyRequest(env.token), env as never);

    expect(res?.status).toBe(204);
    expect(db.rows("servers")[0].state).toBe("destroyed");
    expect(db.rows("orders")[0].state).toBe("failed");
  });
});

describe("DO 资源命名", () => {
  it("防火墙名把 base64url 里的下划线换成连字符", () => {
    expect(firewallName("veyl-a5_MhEgJWJ3")).toBe("veyl-a5-MhEgJWJ3");
    expect(firewallName("veyl-.-x-")).toBe("veyl-.-x");
    expect(firewallName("___")).toBe("veyl-firewall");
  });
});

describe("建机失败退款", () => {  it("enroll 超时自动销毁时，扣过的月费退回余额", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    const token = "enr_abandoned000000"; // secret-scan:allow 测试夹具
    seedServer(db, "booting");
    Object.assign(db.rows("servers")[0], {
      enrollment_hash: await sha256B64u(token),
      enrollment_expires_at: Date.now() - 1000,
    });
    db.rows("orders").push({
      id: "ord_test",
      account_id: ACCOUNT,
      region: "sgp1",
      plan: "s-1vcpu-1gb",
      amount_usd: 6,
      amount_cents: 600,
      hourly_usd: 0.00893,
      state: "provisioning",
      idempotency_key: "idem-refund-1",
      created_at: Date.now(),
      paid_via: "wallet",
    });
    seedCharge(db, 600);
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(null, { status: 204 })),
    );

    const res = await handleServers(
      new Request(`https://example.com/v1/enroll/${token}`, {
        method: "POST",
        body: JSON.stringify({ port: 20443, password: "x", active: true, version: "1" }),
      }),
      env as never,
    );

    expect(res?.status).toBe(410);
    expect(db.rows("servers")[0].state).toBe("destroyed");
    expect(db.rows("orders")[0].state).toBe("failed");
    const refund = db.rows("wallet_ledger").find((row) => row.ref_type === "server_refund");
    expect(refund?.amount_cents).toBe(600);
    expect(refund?.ref_id).toBe("srv_test0000000000000000");
    expect(db.rows("accounts")[0].balance_cents).toBe(600);
  });
});

describe("就绪后结算（2.39.0）", () => {
  const TOKEN = "enr_settle00000000000";
  const ENC_KEY = "A".repeat(43);
  const DAILY = 30;
  const DAY = 24 * 3600 * 1000;

  async function seedAtReady(
    db: FakeD1,
    options: { balance?: number; expiresInMs?: number; usedAt?: number | null; providerId?: string | null } = {},
  ) {
    seedServer(db, "verifying");
    Object.assign(db.rows("servers")[0], {
      provider_id: options.providerId === undefined ? null : options.providerId,
      firewall_id: null,
      daily_price_cents: 0,
      billing_anchor_at: 0,
      paid_until: null,
      billing_state: "pending",
      enrollment_hash: await sha256B64u(TOKEN),
      enrollment_expires_at: Date.now() + (options.expiresInMs ?? 60_000),
      enrollment_used_at: options.usedAt ?? null,
    });
    db.rows("accounts")[0].balance_cents = options.balance ?? 100;
    db.rows("orders").push({
      id: "ord_test",
      account_id: ACCOUNT,
      region: "sgp1",
      plan: "s-1vcpu-1gb",
      amount_usd: 0.3,
      amount_cents: DAILY,
      hourly_usd: 0.00893,
      state: "provisioning",
      idempotency_key: "idem-settle-1",
      created_at: Date.now() - 60_000,
      paid_at: null,
      paid_via: null,
      charge_mode: "at_ready",
    });
  }

  function enrollRequest(password = "secret-password") { // secret-scan:allow 测试夹具
    return new Request(`https://example.com/v1/enroll/${TOKEN}`, {
      method: "POST",
      body: JSON.stringify({ port: 20443, password, active: true, version: "1.14.0" }),
    });
  }

  it("就绪时扣第 0 天：订单 ready、服务器 active、计费三列与账本同批写入", async () => {
    const db = new FakeD1();
    const env = { ...(await envWith(db, await signingJwk())), CREDENTIAL_ENC_KEY: ENC_KEY };
    await seedAtReady(db);

    const res = await handleServers(enrollRequest(), env as never);

    expect(res?.status).toBe(200);
    const server = db.rows("servers")[0];
    expect(server.state).toBe("active");
    expect(server.billing_state).toBe("active");
    expect(Number(server.daily_price_cents)).toBe(DAILY);
    // 计费按 UTC 自然日（§4.0）：锚点取就绪当天的 00:00，首日付到次日 00:00。
    const dayStart = Math.floor(Number(server.ready_at) / DAY) * DAY;
    expect(Number(server.billing_anchor_at)).toBe(dayStart);
    expect(Number(server.paid_until)).toBe(dayStart + DAY);
    expect(db.rows("accounts")[0].balance_cents).toBe(100 - DAILY);

    const charge = db.rows("wallet_ledger").find(
      (row) => row.ref_type === "order" && row.kind === "charge",
    );
    expect(charge?.amount_cents).toBe(-DAILY);
    expect(charge?.ref_id).toBe("ord_test");

    const order = db.rows("orders")[0];
    expect(order.state).toBe("ready");
    expect(order.paid_via).toBe("wallet");
    expect(order.paid_at).toBeTruthy();
    expect(db.rows("audit_log").some((row) => row.action === "settle.ok")).toBe(true);

    const detail = await handleServers(
      new Request(`https://example.com/v1/servers/${SERVER}`, {
        headers: { authorization: `Bearer ${env.token}` },
      }),
      env as never,
    );
    const body = (await detail!.json()) as {
      paid_until: string | null;
      billing_state: string;
      charge_mode: string;
    };
    expect(body.billing_state).toBe("active");
    expect(body.paid_until).toBe(new Date(Number(server.paid_until)).toISOString());
    // 口径来自订单行（LEFT JOIN），服务器表本身不存。
    expect(body.charge_mode).toBe("at_ready");
  });

  it("建于 23:59：首日付到次日 00:00，跨过零点就扣第二天（旧口径会睡到第二天的 23:59）", async () => {
    const LATE = Date.UTC(2026, 11, 1, 23, 59);
    const DAY_START = Date.UTC(2026, 11, 1);
    vi.useFakeTimers();
    vi.setSystemTime(new Date(LATE));
    const db = new FakeD1();
    const env = { ...(await envWith(db, await signingJwk())), CREDENTIAL_ENC_KEY: ENC_KEY };
    await seedAtReady(db, { providerId: PROVIDER_ID });

    const res = await handleServers(enrollRequest(), env as never);
    expect(res?.status).toBe(200);
    const settled = db.rows("servers")[0];
    expect(Number(settled.ready_at)).toBe(LATE);
    expect(Number(settled.billing_anchor_at)).toBe(DAY_START);
    expect(Number(settled.paid_until)).toBe(DAY_START + DAY);

    // 次日 00:00：日边界即到期点，Cron 当轮就补第二天。
    vi.setSystemTime(new Date(DAY_START + DAY));
    const report = await runBilling(env as never);

    expect(report.renewed).toBe(1);
    expect(Number(db.rows("servers")[0].paid_until)).toBe(DAY_START + 2 * DAY);
    expect(db.rows("wallet_ledger").filter((row) => row.kind === "charge")).toHaveLength(2);
  });

  it("就绪时余额不足：销毁实例、服务器 error / settle_insufficient、订单 failed、不写 destroyed", async () => {
    const db = new FakeD1();
    const env = { ...(await envWith(db, await signingJwk())), CREDENTIAL_ENC_KEY: ENC_KEY };
    await seedAtReady(db, { balance: 29, providerId: PROVIDER_ID });
    const calls: Array<{ url: string; method?: string }> = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
        calls.push({ url: String(input), method: init?.method });
        // enroll 顺带补 v6 会先 GET 一次 droplet：给一个「没有地址」的正常响应。
        if (String(input).includes("/droplets/") && init?.method !== "DELETE") {
          return new Response(
            JSON.stringify({ droplet: { id: 4242, status: "active", networks: {} } }),
            { status: 200 },
          );
        }
        return new Response(null, { status: 204 });
      }),
    );

    const res = await handleServers(enrollRequest(), env as never);

    expect(res?.status).toBe(409);
    expect(((await res!.json()) as { reason: string }).reason).toBe("settle_insufficient");
    const server = db.rows("servers")[0];
    expect(server.state).toBe("error");
    expect(server.failure_code).toBe("settle_insufficient");
    expect(server.failure_stage).toBe("active");
    // 新模型：enroll 不建防火墙，firewall_id 恒为 NULL。
    expect(server.firewall_id ?? null).toBeNull();
    // 不写 destroyed：列表保留错误行，用户能看到原因。
    expect(server.destroyed_at).toBeNull();
    const order = db.rows("orders")[0];
    expect(order.state).toBe("failed");
    expect(order.failure_code).toBe("settle_insufficient");
    // 没扣过钱，也没有退款。
    expect(db.rows("wallet_ledger")).toHaveLength(0);
    expect(db.rows("accounts")[0].balance_cents).toBe(29);
    expect(db.rows("audit_log").some((row) => row.action === "settle_insufficient")).toBe(true);
    // 远端实例要删掉；共享防火墙不归单台机器管，不能删也不能重建。
    expect(calls.some((call) => call.method === "DELETE" && call.url.includes("/droplets/4242"))).toBe(true);
    expect(calls.some((call) => call.method === "DELETE" && call.url.includes("/firewalls"))).toBe(false);
    expect(calls.some((call) => call.method === "POST" && call.url.includes("/firewalls"))).toBe(false);
  });

  it("激活不再创建防火墙，也不把 firewall_id 写进库", async () => {
    const db = new FakeD1();
    const env = { ...(await envWith(db, await signingJwk())), CREDENTIAL_ENC_KEY: ENC_KEY };
    await seedAtReady(db);
    const calls: Array<{ url: string; method?: string }> = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
        calls.push({ url: String(input), method: init?.method });
        return new Response(null, { status: 204 });
      }),
    );

    const res = await handleServers(enrollRequest(), env as never);

    expect(res?.status).toBe(200);
    expect(db.rows("servers")[0].state).toBe("active");
    expect(db.rows("servers")[0].firewall_id ?? null).toBeNull();
    expect(calls.some((call) => call.url.includes("/firewalls"))).toBe(false);
  });

  it("并发结算：token 只消费一次，只产生一笔 charge", async () => {
    const db = new FakeD1();
    const env = { ...(await envWith(db, await signingJwk())), CREDENTIAL_ENC_KEY: ENC_KEY };
    await seedAtReady(db);

    const [first, second] = await Promise.all([
      handleServers(enrollRequest(), env as never),
      handleServers(enrollRequest(), env as never),
    ]);

    expect([first?.status, second?.status].sort()).toEqual([200, 409]);
    const charges = db.rows("wallet_ledger").filter(
      (row) => row.ref_type === "order" && row.kind === "charge",
    );
    expect(charges).toHaveLength(1);
    expect(db.rows("accounts")[0].balance_cents).toBe(100 - DAILY);
    expect(db.rows("audit_log").filter((row) => row.action === "settle.ok")).toHaveLength(1);
    expect(db.rows("servers")[0].state).toBe("active");
  });

  it("旧单兼容：upfront 订单激活时不再扣费", async () => {
    const db = new FakeD1();
    const env = { ...(await envWith(db, await signingJwk())), CREDENTIAL_ENC_KEY: ENC_KEY };
    seedServer(db, "booting");
    Object.assign(db.rows("servers")[0], {
      provider_id: null,
      enrollment_hash: await sha256B64u(TOKEN),
      enrollment_expires_at: Date.now() + 60_000,
    });
    db.rows("orders").push({
      id: "ord_test",
      account_id: ACCOUNT,
      region: "sgp1",
      plan: "s-1vcpu-1gb",
      amount_usd: 6,
      amount_cents: 600,
      hourly_usd: 0.00893,
      state: "provisioning",
      idempotency_key: "idem-upfront-1",
      created_at: Date.now() - 60_000,
      paid_via: "wallet",
      charge_mode: "upfront",
    });
    seedCharge(db, 600);

    const res = await handleServers(enrollRequest(), env as never);

    expect(res?.status).toBe(200);
    expect(db.rows("servers")[0].state).toBe("active");
    expect(db.rows("orders")[0].state).toBe("ready");
    // 只有 checkout 那一笔，激活不再扣。
    expect(db.rows("wallet_ledger")).toHaveLength(1);
    expect(Number(db.rows("accounts")[0].balance_cents ?? 0)).toBe(0);
  });

  it("没扣过钱的服务器销毁：不退款，写 refund_skipped_no_charge", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");
    db.rows("orders").push({
      id: "ord_test",
      account_id: ACCOUNT,
      amount_cents: 30,
      paid_via: "wallet",
      charge_mode: "at_ready",
      region: "sgp1",
      plan: "s-1vcpu-1gb",
      amount_usd: 0.3,
      hourly_usd: 0,
      state: "ready",
      idempotency_key: "idem-no-charge",
      created_at: Date.now(),
    });
    vi.stubGlobal("fetch", vi.fn(async () => new Response(null, { status: 204 })));

    const res = await handleServers(destroyRequest(env.token), env as never);

    expect(res?.status).toBe(204);
    expect(db.rows("wallet_ledger").filter((row) => row.ref_type === "server_refund")).toHaveLength(0);
    expect(Number(db.rows("accounts")[0].balance_cents ?? 0)).toBe(0);
    expect(db.rows("audit_log").some((row) => row.action === "refund_skipped_no_charge")).toBe(true);
  });
});

describe("enroll 激活守卫", () => {
  const TOKEN = "enr_activation000000";
  const ENC_KEY = "A".repeat(43);

  async function seedBootingForActivation(db: FakeD1) {
    seedServer(db, "booting");
    Object.assign(db.rows("servers")[0], {
      // 跳过防火墙与 DO 查询：这里只验证激活这一步。
      provider_id: null,
      enrollment_hash: await sha256B64u(TOKEN),
      enrollment_expires_at: Date.now() + 60_000,
    });
    db.rows("orders").push({
      id: "ord_test",
      account_id: ACCOUNT,
      region: "sgp1",
      plan: "s-1vcpu-1gb",
      amount_usd: 6,
      amount_cents: 600,
      hourly_usd: 0.00893,
      state: "provisioning",
      idempotency_key: "idem-activation-1",
      created_at: Date.now(),
      paid_via: "wallet",
    });
  }

  function enrollRequest() {
    return new Request(`https://example.com/v1/enroll/${TOKEN}`, {
      method: "POST",
      body: JSON.stringify({
        port: 20443,
        password: "secret-password", // secret-scan:allow 测试夹具
        active: true,
        version: "1.14.0",
      }),
    });
  }

  it("激活成功：机器 active、订单 ready、审计 enroll.ok", async () => {
    const db = new FakeD1();
    const env = { ...(await envWith(db, await signingJwk())), CREDENTIAL_ENC_KEY: ENC_KEY };
    await seedBootingForActivation(db);

    const res = await handleServers(enrollRequest(), env as never);

    expect(res?.status).toBe(200);
    const server = db.rows("servers")[0];
    expect(server.state).toBe("active");
    expect(server.node_id).toBeTruthy();
    // 激活成功那一刻写入 ready_at，同一批落库。
    expect(typeof server.ready_at).toBe("number");
    expect(Math.abs(Number(server.ready_at) - Date.now())).toBeLessThan(5_000);
    expect(db.rows("orders")[0].state).toBe("ready");
    expect(db.rows("audit_log").some((row) => row.action === "enroll.ok")).toBe(true);

    // 详情响应带 ISO 的 ready_at。
    const detail = await handleServers(
      new Request(`https://example.com/v1/servers/${SERVER}`, {
        headers: { authorization: `Bearer ${env.token}` },
      }),
      env as never,
    );
    expect(detail?.status).toBe(200);
    const body = (await detail!.json()) as { ready_at: string | null };
    expect(body.ready_at).toBe(new Date(Number(server.ready_at)).toISOString());
  });

  it("结算前的服务器详情：paid_until 为 null、billing_state=pending、没有宽限期", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "booting");
    Object.assign(db.rows("servers")[0], {
      billing_state: "pending",
      paid_until: null,
      daily_price_cents: 0,
      billing_anchor_at: 0,
    });

    const detail = await handleServers(
      new Request(`https://example.com/v1/servers/${SERVER}`, {
        headers: { authorization: `Bearer ${env.token}` },
      }),
      env as never,
    );

    expect(detail?.status).toBe(200);
    const body = (await detail!.json()) as {
      paid_until: string | null;
      billing_state: string;
      grace_ends_at: string | null;
    };
    // 界面据此显示「创建中，开通后开始计费」，不能渲染 1970。
    expect(body.paid_until).toBeNull();
    expect(body.billing_state).toBe("pending");
    expect(body.grace_ends_at).toBeNull();
  });

  it("未就绪 / 旧机器：ready_at 为 null，不拿 created_at 顶替", async () => {    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");

    const detail = await handleServers(
      new Request(`https://example.com/v1/servers/${SERVER}`, {
        headers: { authorization: `Bearer ${env.token}` },
      }),
      env as never,
    );

    expect(detail?.status).toBe(200);
    const body = (await detail!.json()) as { ready_at: string | null };
    expect(body.ready_at).toBeNull();
  });

  it("详情带 agent 上报的 sing-box 版本；没上报过是 null", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");
    const detail = () =>
      handleServers(
        new Request(`https://example.com/v1/servers/${SERVER}`, {
          headers: { authorization: `Bearer ${env.token}` },
        }),
        env as never,
      );

    const absent = await detail();
    expect(absent?.status).toBe(200);
    const absentBody = (await absent!.json()) as { singbox_version: string | null };
    // 没上报过就是 null，界面显示「未知」。
    expect(absentBody.singbox_version).toBeNull();

    Object.assign(db.rows("servers")[0], { singbox_version: "1.15.0" });
    const present = await detail();
    const presentBody = (await present!.json()) as { singbox_version: string | null };
    expect(presentBody.singbox_version).toBe("1.15.0");
  });

  it("激活丢失要收尾：凭据标记销毁、Droplet 删除、不会多退款", async () => {
    const db = new FakeD1();
    const env = { ...(await envWith(db, await signingJwk())), CREDENTIAL_ENC_KEY: ENC_KEY };
    await seedBootingForActivation(db);
    // 这次是真的有 droplet 的路径；共享防火墙不归单台机器管。
    Object.assign(db.rows("servers")[0], {
      provider_id: PROVIDER_ID,
      firewall_id: null,
    });
    // 并发销毁已经退过一次款：本次收尾不能再退。
    db.rows("accounts")[0].balance_cents = 600;
    db.rows("wallet_ledger").push({
      id: "led_prior_refund",
      account_id: ACCOUNT,
      kind: "adjustment",
      amount_cents: 600,
      balance_after_cents: 600,
      ref_type: "server_refund",
      ref_id: SERVER,
      note: "并发销毁已退",
      created_at: Date.now() - 1000,
    });

    const calls: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
        const href = String(input);
        if (href.includes("/firewalls?")) {
          return new Response(JSON.stringify({ firewalls: [] }), { status: 200 });
        }
        if (init?.method === "DELETE") {
          calls.push(href);
          // droplet 已被并发销毁删掉；不存在单机防火墙需要删。
          return new Response(null, { status: href.includes("/droplets/4242") ? 404 : 204 });
        }
        if (href.includes("/droplets/")) {
          // enroll 补 v6 的 GET：有机器、没有地址。
          return new Response(
            JSON.stringify({ droplet: { id: 4242, status: "active", networks: {} } }),
            { status: 200 },
          );
        }
        return new Response(JSON.stringify({}), { status: 200 });
      }),
    );

    db.beforeServerActivate = () => {
      db.beforeServerActivate = undefined;
      const server = db.rows("servers")[0];
      server.state = "destroyed";
      server.destroyed_at = Date.now();
      db.rows("orders")[0].state = "failed";
    };

    const res = await handleServers(enrollRequest(), env as never);

    expect(res?.status).toBe(410);
    // 本次插入的凭据要跟着销毁，不能留着一条指向已删机器的密文。
    expect(db.rows("credentials")).toHaveLength(1);
    expect(db.rows("credentials")[0].destroyed_at).not.toBeNull();
    // 机器仍是 destroyed，退款只有并发那次的一条。
    expect(db.rows("servers")[0].state).toBe("destroyed");
    expect(
      db.rows("wallet_ledger").filter(
        (row) => row.ref_type === "server_refund" && row.ref_id === SERVER,
      ),
    ).toHaveLength(1);
    expect(db.rows("accounts")[0].balance_cents).toBe(600);
    // 收尾只删 Droplet；共享防火墙留着给下一台机器。
    expect(calls.some((href) => href.includes("/droplets/4242"))).toBe(true);
    expect(calls.some((href) => href.includes("/firewalls"))).toBe(false);
    const lost = db.rows("audit_log").find((row) => row.action === "enroll.activation_lost");
    expect(lost).toBeTruthy();
    expect(String(lost?.detail)).toContain('"cleaned":true');
  });

  it("激活成功但订单没能置 ready：记 order_ready_lost，不静默半成功", async () => {
    const db = new FakeD1();
    const env = { ...(await envWith(db, await signingJwk())), CREDENTIAL_ENC_KEY: ENC_KEY };
    await seedBootingForActivation(db);
    // 订单不在 provisioning（例如并发路径已改过状态）：ready 那条会 0 行。
    db.rows("orders")[0].state = "paid";

    const res = await handleServers(enrollRequest(), env as never);

    expect(res?.status).toBe(200);
    expect(db.rows("servers")[0].state).toBe("active");
    const lost = db.rows("audit_log").find((row) => row.action === "enroll.order_ready_lost");
    expect(lost).toBeTruthy();
    expect(String(lost?.detail)).toContain("ord_test");
    expect(db.rows("orders")[0].state).toBe("paid");
  });

  it("消费 token 后机器被并发销毁：激活不生效，订单不 ready，记 activation_lost", async () => {
    const db = new FakeD1();
    const env = { ...(await envWith(db, await signingJwk())), CREDENTIAL_ENC_KEY: ENC_KEY };
    await seedBootingForActivation(db);

    // 模拟 sweep / refreshBooting 在「消费 token 之后、写 active 之前」完成销毁（含退款与关单）。
    db.beforeServerActivate = () => {
      db.beforeServerActivate = undefined;
      const server = db.rows("servers")[0];
      server.state = "destroyed";
      server.destroyed_at = Date.now();
      db.rows("orders")[0].state = "failed";
    };

    const res = await handleServers(enrollRequest(), env as never);

    expect(res?.status).toBe(410);
    expect(((await res!.json()) as { reason: string }).reason).toBe("server_destroyed");
    const server = db.rows("servers")[0];
    // 已销毁的机器不能被改回 active，也不该拿到 node_id。
    expect(server.state).toBe("destroyed");
    expect(server.destroyed_at).not.toBeNull();
    expect(server.node_id ?? null).toBeNull();
    expect(server.ready_at ?? null).toBeNull();
    expect(db.rows("orders")[0].state).toBe("failed");
    const lost = db.rows("audit_log").find((row) => row.action === "enroll.activation_lost");
    expect(lost).toBeTruthy();
    expect(db.rows("audit_log").some((row) => row.action === "enroll.ok")).toBe(false);
  });

  function stageRequest(body: Record<string, unknown>) {
    return new Request(`https://example.com/v1/enroll/${TOKEN}`, {
      method: "POST",
      body: JSON.stringify(body),
    });
  }

  it("三段上报推进：installing → verifying → active，token 只在最终消费", async () => {
    const db = new FakeD1();
    const env = { ...(await envWith(db, await signingJwk())), CREDENTIAL_ENC_KEY: ENC_KEY };
    await seedBootingForActivation(db);

    const installing = await handleServers(stageRequest({ stage: "installing" }), env as never);
    expect(installing?.status).toBe(200);
    expect(db.rows("servers")[0].state).toBe("installing");
    expect(db.rows("servers")[0].installing_at).toBeTruthy();
    expect(db.rows("servers")[0].enrollment_used_at).toBeNull();

    const verifying = await handleServers(stageRequest({ stage: "verifying" }), env as never);
    expect(verifying?.status).toBe(200);
    expect(db.rows("servers")[0].state).toBe("verifying");
    expect(db.rows("servers")[0].verifying_at).toBeTruthy();
    expect(db.rows("servers")[0].enrollment_used_at).toBeNull();

    const active = await handleServers(
      stageRequest({
        stage: "active",
        port: 20443,
        password: "secret-password", // secret-scan:allow 测试夹具
        active: true,
        version: "1.14.0",
      }),
      env as never,
    );
    expect(active?.status).toBe(200);
    const server = db.rows("servers")[0];
    expect(server.state).toBe("active");
    expect(server.enrollment_used_at).toBeTruthy();
    expect(server.ready_at).toBeTruthy();
    // 消费后 hash 仍在：晚到的进度能按 hash 找到行并忽略，而不是 404。
    expect(server.enrollment_hash).toBeTruthy();

    const late = await handleServers(stageRequest({ stage: "verifying" }), env as never);
    expect(late?.status).toBe(200);
    expect(((await late!.json()) as { ignored: boolean }).ignored).toBe(true);
    expect(db.rows("servers")[0].state).toBe("active");
  });

  it("乱序与回退被拒：只许前进，拒绝时回 200 ignored", async () => {
    const db = new FakeD1();
    const env = { ...(await envWith(db, await signingJwk())), CREDENTIAL_ENC_KEY: ENC_KEY };
    await seedBootingForActivation(db);

    // 跳过 installing 直接 verifying：忽略。
    const skipped = await handleServers(stageRequest({ stage: "verifying" }), env as never);
    expect(skipped?.status).toBe(200);
    expect(((await skipped!.json()) as { ignored: boolean }).ignored).toBe(true);
    expect(db.rows("servers")[0].state).toBe("booting");

    await handleServers(stageRequest({ stage: "installing" }), env as never);
    await handleServers(stageRequest({ stage: "verifying" }), env as never);
    expect(db.rows("servers")[0].state).toBe("verifying");

    // 回退到 installing：忽略，状态不变。
    const back = await handleServers(stageRequest({ stage: "installing" }), env as never);
    expect(back?.status).toBe(200);
    expect(((await back!.json()) as { ignored: boolean }).ignored).toBe(true);
    expect(db.rows("servers")[0].state).toBe("verifying");
  });

  it("两个进度回调同时到达：都 200，状态只前进", async () => {
    const db = new FakeD1();
    const env = { ...(await envWith(db, await signingJwk())), CREDENTIAL_ENC_KEY: ENC_KEY };
    await seedBootingForActivation(db);

    const [installing, verifying] = await Promise.all([
      handleServers(stageRequest({ stage: "installing" }), env as never),
      handleServers(stageRequest({ stage: "verifying" }), env as never),
    ]);

    expect(installing?.status).toBe(200);
    expect(verifying?.status).toBe(200);
    expect(["installing", "verifying"]).toContain(
      String(db.rows("servers")[0].state),
    );
    expect(db.rows("servers")[0].enrollment_used_at).toBeNull();
  });

  it("进度与 active 同时到达：active 成功，进度不会把状态改回去", async () => {
    const db = new FakeD1();
    const env = { ...(await envWith(db, await signingJwk())), CREDENTIAL_ENC_KEY: ENC_KEY };
    await seedBootingForActivation(db);

    const [progress, active] = await Promise.all([
      handleServers(stageRequest({ stage: "installing" }), env as never),
      handleServers(
        stageRequest({
          stage: "active",
          port: 20443,
          password: "secret-password", // secret-scan:allow 测试夹具
          active: true,
          version: "1.14.0",
        }),
        env as never,
      ),
    ]);

    expect(progress?.status).toBe(200);
    expect(active?.status).toBe(200);
    const server = db.rows("servers")[0];
    expect(server.state).toBe("active");
    expect(server.enrollment_used_at).toBeTruthy();
    expect(server.ready_at).toBeTruthy();
    // token 只被消费一次：激活审计只有一条，重放 active 必须 409。
    expect(
      db.rows("audit_log").filter((row) => row.action === "enroll.ok"),
    ).toHaveLength(1);
    const replay = await handleServers(
      stageRequest({
        stage: "active",
        port: 20443,
        password: "secret-password", // secret-scan:allow 测试夹具
        active: true,
        version: "1.14.0",
      }),
      env as never,
    );
    expect(replay?.status).toBe(409);
    expect(((await replay!.json()) as { reason: string }).reason).toBe("already_used");
  });

  it("失败阶段落库：failed_stage=verifying → 销毁、verify_failed、退款", async () => {
    const db = new FakeD1();
    const env = { ...(await envWith(db, await signingJwk())), CREDENTIAL_ENC_KEY: ENC_KEY };
    await seedBootingForActivation(db);
    seedCharge(db, 600);
    await handleServers(stageRequest({ stage: "installing" }), env as never);
    await handleServers(stageRequest({ stage: "verifying" }), env as never);

    const res = await handleServers(
      stageRequest({
        stage: "failed",
        failed_stage: "verifying",
        error: "sing-box check failed",
      }),
      env as never,
    );

    expect(res?.status).toBe(409);
    const body = (await res!.json()) as { reason: string; failed_stage: string };
    expect(body.reason).toBe("verify_failed");
    expect(body.failed_stage).toBe("verifying");
    const server = db.rows("servers")[0];
    expect(server.state).toBe("destroyed");
    expect(server.failure_code).toBe("verify_failed");
    expect(server.failure_stage).toBe("verifying");
    expect(db.rows("orders")[0].state).toBe("failed");
    expect(
      db.rows("wallet_ledger").filter((row) => row.ref_type === "server_refund"),
    ).toHaveLength(1);
    const audit = db.rows("audit_log").find((row) => row.action === "enroll.rejected");
    expect(String(audit?.detail)).toContain('"failed_stage":"verifying"');
  });
});

describe("服务器重命名", () => {
  function patchRequest(token: string, name: unknown, id = SERVER) {
    return new Request(`https://example.com/v1/servers/${id}`, {
      method: "PATCH",
      headers: { authorization: `Bearer ${token}` },
      body: JSON.stringify({ name }),
    });
  }

  it("改自己的服务器：成功并返回完整详情", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");

    const res = await handleServers(patchRequest(env.token, "  我的东京机  "), env as never);

    expect(res?.status).toBe(200);
    const body = (await res!.json()) as { server_id: string; name: string };
    expect(body.server_id).toBe(SERVER);
    // 服务端 trim 后落库。
    expect(body.name).toBe("我的东京机");
    expect(db.rows("servers")[0].name).toBe("我的东京机");
  });

  it("改别人的服务器：一律 404，不泄露是否存在", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");
    db.rows("servers")[0].account_id = "acct_someone_else";

    const res = await handleServers(patchRequest(env.token, "抢过来"), env as never);

    expect(res?.status).toBe(404);
    expect(db.rows("servers")[0].name).toBe("我的服务器0001");
  });

  it("空名 / 纯空格 / 25 个字符被拒，details 带长度约束", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");

    for (const bad of ["", "   ", "a".repeat(25)]) {
      const res = await handleServers(patchRequest(env.token, bad), env as never);
      expect(res?.status).toBe(400);
      const body = (await res!.json()) as {
        code: string;
        details: { reason: string; min_length: number; max_length: number };
      };
      expect(body.code).toBe("INVALID_ARGUMENT");
      expect(body.details).toEqual({
        reason: "invalid_name",
        min_length: 1,
        max_length: 24,
      });
    }
    expect(db.rows("servers")[0].name).toBe("我的服务器0001");
  });

  it("按 Unicode 码点计长：中文与 emoji 各算 1，24 个通过、25 个被拒", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");

    const ok = await handleServers(
      patchRequest(env.token, "机".repeat(12) + "😀".repeat(12)),
      env as never,
    );
    expect(ok?.status).toBe(200);
    expect(db.rows("servers")[0].name).toBe("机".repeat(12) + "😀".repeat(12));

    const tooLong = await handleServers(
      patchRequest(env.token, "机".repeat(12) + "😀".repeat(13)),
      env as never,
    );
    expect(tooLong?.status).toBe(400);
    expect(
      ((await tooLong!.json()) as { details: { reason: string } }).details.reason,
    ).toBe("invalid_name");
  });

  it("销毁中 / 已销毁的服务器不能改名：404", async () => {
    for (const state of ["destroying", "destroyed"]) {
      const db = new FakeD1();
      const env = await envWith(db, await signingJwk());
      seedServer(db, state);
      if (state === "destroyed") db.rows("servers")[0].destroyed_at = Date.now();

      const res = await handleServers(patchRequest(env.token, "新名字"), env as never);

      expect(res?.status, state).toBe(404);
      expect(db.rows("servers")[0].name).toBe("我的服务器0001");
    }
  });

  it("重复改成同一个名字幂等", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");

    const first = await handleServers(patchRequest(env.token, "名字"), env as never);
    const second = await handleServers(patchRequest(env.token, "名字"), env as never);

    expect(first?.status).toBe(200);
    expect(second?.status).toBe(200);
    expect(db.rows("servers")[0].name).toBe("名字");
    expect(db.rows("servers")).toHaveLength(1);
  });
});

describe("阶段超时清理（列表/详情入口）", () => {
  it("卡在 verifying 过期：详情入口销毁并记 verify_timeout", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "verifying");
    Object.assign(db.rows("servers")[0], {
      enrollment_expires_at: Date.now() - 1000,
    });
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(null, { status: 204 })),
    );

    const res = await handleServers(
      new Request(`https://example.com/v1/servers/${SERVER}`, {
        headers: { authorization: `Bearer ${env.token}` },
      }),
      env as never,
    );

    expect(res?.status).toBe(200);
    const body = (await res!.json()) as {
      state: string;
      failure: { stage: string; code: string } | null;
    };
    expect(body.state).toBe("destroyed");
    expect(body.failure?.stage).toBe("verifying");
    expect(body.failure?.code).toBe("verify_timeout");
  });

  it("补 IP 时把 booting 推进到 installing，安装过程不再藏在「等待开机」里", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "booting");
    Object.assign(db.rows("servers")[0], {
      ip: null,
      enrollment_expires_at: Date.now() + 600_000,
    });
    vi.stubGlobal(
      "fetch",
      vi.fn(
        async () =>
          new Response(
            JSON.stringify({
              droplet: {
                id: 4242,
                status: "active",
                networks: {
                  v4: [{ ip_address: "198.51.100.7", type: "public" }],
                  v6: [{ ip_address: "2604:a880::7", type: "public" }],
                },
              },
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          ),
      ),
    );

    const res = await handleServers(
      new Request(`https://example.com/v1/servers/${SERVER}`, {
        headers: { authorization: `Bearer ${env.token}` },
      }),
      env as never,
    );

    expect(res?.status).toBe(200);
    const body = (await res!.json()) as { state: string; ip: string | null };
    expect(body.state).toBe("installing");
    expect(body.ip).toBe("198.51.100.7");
    expect(db.rows("servers")[0].state).toBe("installing");
    expect(db.rows("servers")[0].installing_at).toBeTruthy();
    // 同一笔补查顺带把 v6 落库：重入网的 v6 绑定校验才有东西可比。
    expect(db.rows("servers")[0].ipv6).toBe("2604:a880::7");
  });

  it("已有 ip 的进度行只补 v6：状态与 installing_at 不变", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "installing");
    const installingAt = Date.now() - 30_000;
    Object.assign(db.rows("servers")[0], {
      ip: "198.51.100.7",
      ipv6: null,
      installing_at: installingAt,
      enrollment_expires_at: Date.now() + 600_000,
    });
    vi.stubGlobal(
      "fetch",
      vi.fn(
        async () =>
          new Response(
            JSON.stringify({
              droplet: {
                id: 4242,
                status: "active",
                networks: {
                  v4: [{ ip_address: "198.51.100.7", type: "public" }],
                  v6: [{ ip_address: "2604:a880::8", type: "public" }],
                },
              },
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          ),
      ),
    );

    const res = await handleServers(
      new Request(`https://example.com/v1/servers/${SERVER}`, {
        headers: { authorization: `Bearer ${env.token}` },
      }),
      env as never,
    );

    expect(res?.status).toBe(200);
    const row = db.rows("servers")[0];
    // 生产 SQL 文本未断言，COALESCE 语义由 fakeD1 模拟。
    expect(row.ipv6).toBe("2604:a880::8");
    expect(row.state).toBe("installing");
    expect(row.installing_at).toBe(installingAt);
  });
});

describe("用户销毁退款", () => {
  it("退还未开始的整天，与标记销毁同一批写入", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");
    const DAY = 24 * 3600 * 1000;
    const anchor = Date.now() - 5 * DAY;
    Object.assign(db.rows("servers")[0], {
      daily_price_cents: 20,
      billing_anchor_at: anchor,
      paid_until: anchor + 8 * DAY,
    });
    db.rows("accounts")[0].balance_cents = 100;
    seedCharge(db, 20);
    db.rows("orders").push({
      id: "ord_test",
      account_id: ACCOUNT,
      amount_cents: 20,
      paid_via: "wallet",
      region: "sgp1",
      plan: "s-1vcpu-1gb",
      amount_usd: 0.2,
      hourly_usd: 0,
      state: "ready",
      idempotency_key: "idem-refund-user",
      created_at: Date.now(),
    });
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(null, { status: 204 })),
    );

    const res = await handleServers(destroyRequest(env.token), env as never);

    expect(res?.status).toBe(204);
    // 已付 8 天、现在是第 5 天：当天不退，退第 6、7 两天 = 40 分。
    const refund = db.rows("wallet_ledger").find((row) => row.ref_type === "server_refund");
    expect(refund?.amount_cents).toBe(40);
    expect(refund?.ref_id).toBe(SERVER);
    expect(db.rows("accounts")[0].balance_cents).toBe(140);
    expect(db.rows("servers")[0].state).toBe("destroyed");
  });

  it("退款按最新 paid_until 计算：加载后又被扣一天", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");
    const DAY = 24 * 3600 * 1000;
    const anchor = Date.now() - 5 * DAY;
    Object.assign(db.rows("servers")[0], {
      daily_price_cents: 20,
      billing_anchor_at: anchor,
      paid_until: anchor + 8 * DAY,
    });
    db.rows("accounts")[0].balance_cents = 100;
    seedCharge(db, 20);
    db.rows("orders").push({
      id: "ord_test",
      account_id: ACCOUNT,
      amount_cents: 20,
      paid_via: "wallet",
      region: "sgp1",
      plan: "s-1vcpu-1gb",
      amount_usd: 0.2,
      hourly_usd: 0,
      state: "ready",
      idempotency_key: "idem-refund-reread",
      created_at: Date.now(),
    });
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => {
        // 处理开头加载的是 8 天；DO 删除这几秒里 Cron 又扣了一天。
        // 必须整行替换：FakeD1 的 first() 返回同一行对象，原地改会连
        // destroyInstance 手里的 row 一起改掉，用例就变成假绿。
        db.rows("servers")[0] = {
          ...db.rows("servers")[0],
          paid_until: anchor + 9 * DAY,
        };
        return new Response(null, { status: 204 });
      }),
    );

    const res = await handleServers(destroyRequest(env.token), env as never);

    expect(res?.status).toBe(204);
    const refund = db.rows("wallet_ledger").find((row) => row.ref_type === "server_refund");
    expect(refund?.amount_cents).toBe(60);
  });
});

describe("销毁服务器", () => {  it("DO 删除成功后回落本地状态", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(null, { status: 204 })),
    );

    const res = await handleServers(destroyRequest(env.token), env as never);

    expect(res?.status).toBe(204);
    const server = db.rows("servers")[0];
    expect(server.state).toBe("destroyed");
    expect(server.destroyed_at).not.toBeNull();
    const audit = db.rows("audit_log").find((row) => String(row.action) === "server.destroy");
    expect(audit?.server_id).toBe(SERVER);
  });

  it("DO 删除失败时状态还原，机器仍然可见可重试", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response("boom", { status: 500 })),
    );

    const res = await handleServers(destroyRequest(env.token), env as never);

    expect(res?.status).toBe(502);
    const body = (await res!.json()) as { code: string; retryable: boolean };
    expect(body.code).toBe("UPSTREAM_ERROR");
    expect(body.retryable).toBe(true);

    const server = db.rows("servers")[0];
    expect(server.state).toBe("active");
    expect(server.destroyed_at).toBeNull();
    expect(db.rows("audit_log").some((row) => String(row.action) === "server.destroy")).toBe(false);
  });

  it("机器已经不在了（DO 返回 404）按销毁成功处理", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response("not found", { status: 404 })),
    );

    const res = await handleServers(destroyRequest(env.token), env as never);

    expect(res?.status).toBe(204);
    expect(db.rows("servers")[0].state).toBe("destroyed");
  });

  it("防火墙删除失败：id 保留，下一次销毁补删成功", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");
    Object.assign(db.rows("servers")[0], { firewall_id: "fw_keep" });
    let firewallAttempts = 0;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request) => {
        const url = String(input);
        if (url.includes("/firewalls/fw_keep")) {
          firewallAttempts += 1;
          // 第一次删防火墙就失败：销毁本身仍要成功，但规则留着。
          return firewallAttempts === 1
            ? new Response("boom", { status: 500 })
            : new Response(null, { status: 204 });
        }
        return new Response(null, { status: 204 });
      }),
    );

    const first = await handleServers(destroyRequest(env.token), env as never);
    expect(first?.status).toBe(204);
    expect(db.rows("servers")[0].state).toBe("destroyed");
    expect(db.rows("servers")[0].firewall_id).toBe("fw_keep");

    // 已经 destroyed 的行再调一次销毁，只补删残留的防火墙。
    const second = await handleServers(destroyRequest(env.token), env as never);
    expect(second?.status).toBe(204);
    expect(firewallAttempts).toBe(2);
    expect(db.rows("servers")[0].firewall_id ?? null).toBeNull();
  });

  it("防火墙 id 没落库：按确定性名字找回并删除", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");
    const deleted: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
        const url = String(input);
        if (url.includes("/firewalls?per_page=200")) {
          return new Response(
            JSON.stringify({
              firewalls: [{ id: "fw_found", name: "veyl-test00000000", droplet_ids: [] }],
            }),
            { status: 200 },
          );
        }
        if (init?.method === "DELETE") deleted.push(url);
        return new Response(null, { status: 204 });
      }),
    );

    const res = await handleServers(destroyRequest(env.token), env as never);

    expect(res?.status).toBe(204);
    expect(deleted.some((url) => url.includes("/firewalls/fw_found"))).toBe(true);
    expect(db.rows("servers")[0].state).toBe("destroyed");
  });

  it("同名防火墙挂在别的机器上时不删", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");
    const deleted: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
        const url = String(input);
        if (url.includes("/firewalls?per_page=200")) {
          return new Response(
            JSON.stringify({
              firewalls: [
                { id: "fw_other", name: "veyl-test00000000", droplet_ids: [9999] },
              ],
            }),
            { status: 200 },
          );
        }
        if (init?.method === "DELETE") deleted.push(url);
        return new Response(null, { status: 204 });
      }),
    );

    const res = await handleServers(destroyRequest(env.token), env as never);

    expect(res?.status).toBe(204);
    expect(deleted.some((url) => url.includes("/firewalls/fw_other"))).toBe(false);
  });
});

describe("钱的去向（charged_cents / refunded_cents）", () => {
  function detailRequest(token: string) {
    return new Request(`https://example.com/v1/servers/${SERVER}`, {
      headers: { authorization: `Bearer ${token}` },
    });
  }

  function seedFailedServer(db: FakeD1) {
    seedServer(db, "error");
    Object.assign(db.rows("servers")[0], {
      failure_code: "upstream_422",
      daily_price_cents: 30,
      billing_anchor_at: Date.now(),
      paid_until: Date.now() + 24 * 3600 * 1000,
      billing_state: "active",
      transfer_gib: 1000,
    });
    db.rows("orders").push({ id: "ord_test", account_id: ACCOUNT, state: "failed" });
  }

  it("扣了又退：两个字段都如实上报", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedFailedServer(db);
    db.rows("wallet_ledger").push(
      { ref_type: "order", ref_id: "ord_test", kind: "charge", amount_cents: -30 },
      { ref_type: "server_refund", ref_id: SERVER, kind: "adjustment", amount_cents: 30 },
      // 同一订单上的人工调整不算「扣过的钱」。
      { ref_type: "order", ref_id: "ord_test", kind: "adjustment", amount_cents: -5 },
    );

    const res = await handleServers(detailRequest(env.token), env as never);
    const body = (await res!.json()) as { charged_cents: number; refunded_cents: number };
    expect(body.charged_cents).toBe(30);
    expect(body.refunded_cents).toBe(30);
  });

  it("没扣过费：两个都是 0", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedFailedServer(db);

    const res = await handleServers(detailRequest(env.token), env as never);
    const body = (await res!.json()) as { charged_cents: number; refunded_cents: number };
    expect(body.charged_cents).toBe(0);
    expect(body.refunded_cents).toBe(0);
  });

  it("扣了没退（修复前的失败记录）：refunded 必须是 0，列表也一样", async () => {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedFailedServer(db);
    db.rows("wallet_ledger").push({ ref_type: "order", ref_id: "ord_test", kind: "charge", amount_cents: -30 });

    const res = await handleServers(detailRequest(env.token), env as never);
    const body = (await res!.json()) as { charged_cents: number; refunded_cents: number };
    expect(body.charged_cents).toBe(30);
    expect(body.refunded_cents).toBe(0);

    const list = await handleServers(
      new Request("https://example.com/v1/servers", {
        headers: { authorization: `Bearer ${env.token}` },
      }),
      env as never,
    );
    const { servers } = (await list!.json()) as {
      servers: Array<{ charged_cents: number; refunded_cents: number; failure: unknown }>;
    };
    expect(servers[0].failure).not.toBeNull();
    expect(servers[0].charged_cents).toBe(30);
    expect(servers[0].refunded_cents).toBe(0);
  });
});

describe("余额不足停机（墓碑）", () => {
  function listRequest(token: string) {
    return new Request("https://example.com/v1/servers", {
      headers: { authorization: `Bearer ${token}` },
    });
  }

  function dismissRequest(token: string, id = SERVER) {
    return new Request(`https://example.com/v1/servers/${id}/dismiss`, {
      method: "POST",
      headers: { authorization: `Bearer ${token}` },
    });
  }

  async function seeded() {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");
    const DAY = 24 * 3600 * 1000;
    const anchor = Date.now() - 5 * DAY;
    Object.assign(db.rows("servers")[0], {
      daily_price_cents: 20,
      billing_anchor_at: anchor,
      // 现在正好到期：没有未开始的整天可退。
      paid_until: anchor + 5 * DAY,
    });
    db.rows("accounts")[0].balance_cents = 100;
    seedCharge(db, 20);
    db.rows("orders").push({
      id: "ord_test",
      account_id: ACCOUNT,
      amount_cents: 20,
      paid_via: "wallet",
      region: "sgp1",
      plan: "s-1vcpu-1gb",
      amount_usd: 0.2,
      hourly_usd: 0,
      state: "ready",
      idempotency_key: "idem-billing-unpaid",
      created_at: Date.now(),
    });
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(null, { status: 204 })),
    );
    return { db, env };
  }

  it("停机销毁退 0：当天已用掉，没有未开始的整天", async () => {
    const { db, env } = await seeded();

    const ok = await destroyUnpaidServer(env as never, SERVER, ACCOUNT);

    expect(ok).toBe(true);
    const server = db.rows("servers")[0];
    expect(server.state).toBe("destroyed");
    expect(server.failure_code).toBe("billing_unpaid");
    expect(
      db.rows("wallet_ledger").find((row) => row.ref_type === "server_refund"),
    ).toBeUndefined();
    expect(db.rows("accounts")[0].balance_cents).toBe(100);
  });

  it("墓碑出现在列表里；dismiss 后消失，重复调用幂等", async () => {
    const { db, env } = await seeded();
    expect(await destroyUnpaidServer(env as never, SERVER, ACCOUNT)).toBe(true);
    // 手动销毁的行不会出现在列表里，也不能 dismiss。
    const manual = { ...db.rows("servers")[0], id: "srv_manual000000000000", failure_code: null };
    db.rows("servers").push(manual);

    const before = await handleServers(listRequest(env.token), env as never);
    const listed = (await before!.json()) as { servers: Array<{ id: string; state: string; failure: { code?: string } | null }> };
    expect(listed.servers).toHaveLength(1);
    expect(listed.servers[0].state).toBe("destroyed");
    expect(listed.servers[0].failure?.code).toBe("billing_unpaid");

    expect((await handleServers(dismissRequest(env.token), env as never))?.status).toBe(204);
    const after = await handleServers(listRequest(env.token), env as never);
    const remaining = (await after!.json()) as { servers: unknown[] };
    expect(remaining.servers).toHaveLength(0);

    // 重复 dismiss 幂等。
    expect((await handleServers(dismissRequest(env.token), env as never))?.status).toBe(204);
    // 手动销毁 / 不存在的行：404。
    expect(
      (await handleServers(dismissRequest(env.token, "srv_manual000000000000"), env as never))?.status,
    ).toBe(404);
  });
});

describe("创建记录时间线（2.63.0）", () => {
  const BASE = 1_700_000_000_000;

  function audit(db: FakeD1, id: number, at: number, action: string, detail: unknown) {
    db.rows("audit_log").push({
      id,
      at,
      account_id: ACCOUNT,
      server_id: SERVER,
      action,
      detail: typeof detail === "string" ? detail : JSON.stringify(detail),
    });
  }

  async function timelineEnv() {
    const db = new FakeD1();
    const env = await envWith(db, await signingJwk());
    seedServer(db, "active");
    Object.assign(db.rows("servers")[0], {
      created_at: BASE,
      installing_at: BASE + 60_000,
      verifying_at: BASE + 120_000,
      ready_at: BASE + 180_000,
    });
    return { db, env };
  }

  async function eventsOf(env: { token: string }, serverId = SERVER) {
    return handleServers(
      new Request(`https://example.com/v1/servers/${serverId}/events`, {
        headers: { authorization: `Bearer ${env.token}` },
      }),
      env as never,
    );
  }

  it("正常机器：四个里程碑 + 机器已创建，已开通只出现一次且带版本", async () => {
    const { db, env } = await timelineEnv();
    audit(db, 1, BASE + 5_000, "provision.created", { provider_id: "4242", region: "sgp1" });
    audit(db, 2, BASE + 170_000, "settle.ok", { order_id: "ord_test", amount_cents: 30 });
    audit(db, 3, BASE + 175_000, "enroll.ok", { version: "1.14.4" });

    const body = (await (await eventsOf(env))!.json()) as {
      events: Array<{ code: string; version?: string; at: number }>;
      has_more: boolean;
    };
    expect(body.has_more).toBe(false);
    expect(body.events.map((event) => event.code)).toEqual([
      "activated",
      "verify.started",
      "install.started",
      "machine.created",
      "order.confirmed",
    ]);
    expect(body.events.filter((event) => event.code === "activated")).toHaveLength(1);
    expect(body.events[0]).toMatchObject({ at: BASE + 175_000, version: "1.14.4" });
  });

  it("失败机器：失败 / 销毁 / 退款都在，detail 原文与内部字段不出网", async () => {
    const { db, env } = await timelineEnv();
    Object.assign(db.rows("servers")[0], {
      state: "destroyed",
      installing_at: null,
      verifying_at: null,
      ready_at: null,
    });
    audit(db, 1, BASE + 5_000, "provision.created", {
      provider_id: "999",
      region: "sgp1",
      ip: "203.0.113.10",
      order_id: "ord_secret",
    });
    audit(db, 2, BASE + 10_000, "agent.report.failed", {
      failed_stage: "verifying",
      error: "secret-error",
      log_excerpt: "LOG-SECRET",
    });
    audit(db, 3, BASE + 20_000, "server.destroy", { reason: "billing_unpaid" });
    audit(db, 4, BASE + 30_000, "provision.refunded", {
      order_id: "ord_secret",
      amount_cents: 600,
      reason: "secret",
    });
    audit(db, 5, BASE + 1_800_000, "server.destroy", { reason: "mystery_reason" });

    const body = (await (await eventsOf(env))!.json()) as {
      events: Array<Record<string, unknown>>;
    };
    expect(body.events.map((event) => event.code)).toEqual([
      "destroyed",
      "refunded",
      "destroyed",
      "check.failed",
      "machine.created",
      "order.confirmed",
    ]);
    // 未知 reason 省略；白名单内的照常下发。
    expect(body.events[0].reason).toBeUndefined();
    expect(body.events[2].reason).toBe("billing_unpaid");
    expect(body.events[1].amount_cents).toBe(600);

    const text = JSON.stringify(body);
    for (const secret of [
      "secret-error",
      "LOG-SECRET",
      "ord_secret",
      "999",
      "203.0.113.10",
      "20443",
    ]) {
      expect(text).not.toContain(secret);
    }
  });

  it("相邻同 code 10 分钟内折叠，count 记次数且不带端口", async () => {
    const { db, env } = await timelineEnv();
    Object.assign(db.rows("servers")[0], {
      installing_at: null,
      verifying_at: null,
      ready_at: null,
    });
    audit(db, 1, BASE + 1_000, "server.rotated", { port: 20443 });
    audit(db, 2, BASE + 4_000, "server.rotated", { port: 20444 });
    audit(db, 3, BASE + 3_600_000, "server.rotated", { port: 20445 });

    const body = (await (await eventsOf(env))!.json()) as {
      events: Array<{ code: string; at: number; count?: number }>;
    };
    expect(body.events.map((event) => event.code)).toEqual([
      "port.changed",
      "port.changed",
      "order.confirmed",
    ]);
    expect(body.events[1]).toMatchObject({ at: BASE + 4_000, count: 2 });
    expect(body.events[0].count).toBeUndefined();
    const text = JSON.stringify(body);
    expect(text).not.toContain('"port"');
    expect(text).not.toContain("20443");
    expect(text).not.toContain("20445");
  });

  it("最多 50 条，截断时 has_more 为 true", async () => {
    const { db, env } = await timelineEnv();
    Object.assign(db.rows("servers")[0], {
      installing_at: null,
      verifying_at: null,
      ready_at: null,
    });
    for (let index = 0; index < 60; index += 1) {
      audit(db, index + 1, BASE + index * 11 * 60_000, "server.rotated", { port: 20000 + index });
    }

    const body = (await (await eventsOf(env))!.json()) as {
      events: Array<{ code: string }>;
      has_more: boolean;
    };
    expect(body.events).toHaveLength(50);
    expect(body.has_more).toBe(true);
    expect(body.events.every((event) => event.code === "port.changed")).toBe(true);
  });

  it("运维动作不占窗口：51 条 billing.failed 不会挤掉真实事件", async () => {
    const { db, env } = await timelineEnv();
    Object.assign(db.rows("servers")[0], {
      installing_at: null,
      verifying_at: null,
      ready_at: null,
    });
    audit(db, 1, BASE + 5_000, "provision.created", { region: "sgp1" });
    audit(db, 2, BASE + 10_000, "enroll.ok", { version: "1.14.4" });
    for (let index = 0; index < 51; index += 1) {
      audit(db, 100 + index, BASE + 20_000 + index * 1_000, "billing.failed", {
        error: "noise",
      });
    }

    const body = (await (await eventsOf(env))!.json()) as {
      events: Array<{ code: string }>;
      has_more: boolean;
    };
    expect(body.events.map((event) => event.code)).toEqual([
      "activated",
      "machine.created",
      "order.confirmed",
    ]);
    expect(body.has_more).toBe(false);
  });

  it("SQL 取满 51 行即可能截断：折叠后不足 50 条也标 has_more", async () => {
    const { db, env } = await timelineEnv();
    Object.assign(db.rows("servers")[0], {
      installing_at: null,
      verifying_at: null,
      ready_at: null,
    });
    // 60 条同类、全部落在 10 分钟窗口内：折叠成 1 条，但窗口确实被截断了。
    for (let index = 0; index < 60; index += 1) {
      audit(db, index + 1, BASE + index * 1_000, "server.rotated", { port: 21000 + index });
    }

    const body = (await (await eventsOf(env))!.json()) as {
      events: Array<{ code: string; count?: number }>;
      has_more: boolean;
    };
    expect(body.events.map((event) => event.code)).toEqual(["port.changed", "order.confirmed"]);
    expect(body.events[0].count).toBe(51);
    expect(body.has_more).toBe(true);
  });

  it("账户合并后审计行仍是旧 account_id：时间线不受影响", async () => {
    const { db, env } = await timelineEnv();
    audit(db, 1, BASE + 5_000, "provision.created", { region: "sgp1" });
    audit(db, 2, BASE + 175_000, "enroll.ok", { version: "1.14.4" });
    for (const row of db.rows("audit_log")) {
      row.account_id = "acct_merged_old000000000";
    }

    const body = (await (await eventsOf(env))!.json()) as {
      events: Array<{ code: string }>;
    };
    expect(body.events.map((event) => event.code)).toEqual([
      "activated",
      "verify.started",
      "install.started",
      "machine.created",
      "order.confirmed",
    ]);
  });

  it("别人的服务器与不存在的服务器一律 404", async () => {
    const { db, env } = await timelineEnv();
    db.rows("servers")[0].account_id = "acct_someone_else00000000";

    expect((await eventsOf(env))!.status).toBe(404);
    expect((await eventsOf(env, "srv_missing0000000000000"))!.status).toBe(404);
  });

  it("未登录返回 401（Host 映射成 auth_required）", async () => {
    const { env } = await timelineEnv();
    const res = await handleServers(
      new Request(`https://example.com/v1/servers/${SERVER}/events`),
      env as never,
    );
    expect(res!.status).toBe(401);
    const body = (await res!.json()) as { code: string };
    expect(body.code).toBe("UNAUTHENTICATED");
  });
});
