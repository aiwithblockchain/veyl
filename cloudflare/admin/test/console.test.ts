import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { D1Database } from "@cloudflare/workers-types";

import type { Env } from "../src/index";
import {
  formatBalance,
  formatNodeAddress,
  formatPlan,
  formatRegion,
  type ServerRow,
} from "../src/render";
import { formatUtcDate, formatUtcDateTime } from "../src/views";

const TEAM_DOMAIN = "https://veyl-test.cloudflareaccess.com";
const CERTS_URL = `${TEAM_DOMAIN}/cdn-cgi/access/certs`;
const AUD = "test-aud-tag";
const EMAIL = "admin@example.com";
const KID = "test-kid";

const HOUR = 3_600_000;
const DAY = 86_400_000;

const encoder = new TextEncoder();
const decoder = new TextDecoder();

let accessPrivateKey: CryptoKey;
let accessPublicJwk: Record<string, unknown>;
let opsPrivateJwk: string;
let opsPublicKey: CryptoKey;
let worker: { fetch(request: Request, env: Env): Promise<Response> };

function b64uBytes(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function b64uJson(value: unknown): string {
  return b64uBytes(encoder.encode(JSON.stringify(value)));
}

function decodePart<T>(part: string): T {
  const padded = part.replace(/-/g, "+").replace(/_/g, "/");
  const pad = padded.length % 4 === 0 ? "" : "=".repeat(4 - (padded.length % 4));
  return JSON.parse(decoder.decode(Uint8Array.from(atob(padded + pad), (c) => c.charCodeAt(0)))) as T;
}

async function signAccessJwt(overrides: Record<string, unknown> = {}): Promise<string> {
  const now = Math.floor(Date.now() / 1000);
  const header = b64uJson({ alg: "RS256", typ: "JWT", kid: KID });
  const payload = b64uJson({
    aud: [AUD],
    email: EMAIL,
    iat: now,
    exp: now + 300,
    iss: TEAM_DOMAIN,
    ...overrides,
  });
  const signature = new Uint8Array(
    await crypto.subtle.sign(
      "RSASSA-PKCS1-v1_5",
      accessPrivateKey,
      encoder.encode(`${header}.${payload}`),
    ),
  );
  return `${header}.${payload}.${b64uBytes(signature)}`;
}

interface AuditRow {
  at: number;
  account_id: string | null;
  server_id: string;
  action: string;
  detail: Record<string, unknown>;
}

interface FakeAccount {
  id: string;
  email: string | null;
  kind: string;
  status?: string;
  merged_into?: string | null;
  balance_cents?: number | null;
}

interface FakeDevice {
  id: string;
  account_id: string;
  platform: string | null;
  app_version: string | null;
  created_at: number | null;
  last_seen_at: number | null;
  revoked_at: number | null;
  last_refresh_used_at: number | null;
  last_refresh_created_at: number | null;
  secret_hash: string;
}

/** 只实现这个 worker 会发的那几条语句；遇到别的语句直接抛，避免测试悄悄走错分支。 */
class FakeDb {
  servers: Array<ServerRow & { account_id: string | null; destroyed_at: number | null }> = [];
  accounts: FakeAccount[] = [];
  devices: FakeDevice[] = [];
  audit: AuditRow[] = [];
  paid = new Set<string>();
  failFunding = false;
  failServers = false;
  failAccounts = false;
  failDevices = false;

  prepare(sql: string) {
    const norm = sql.replace(/\s+/g, " ").trim().toLowerCase();
    const db = this;
    const statement = {
      args: [] as unknown[],
      bind(...args: unknown[]) {
        statement.args = args;
        return statement;
      },
      async all() {
        if (
          norm.startsWith("select s.id, s.name, s.state") &&
          norm.includes("left join accounts a on a.id = s.account_id")
        ) {
          if (db.failServers) throw new Error("servers read failed");
          return {
            results: db.servers
              .filter((row) => row.destroyed_at === null)
              .map((row) => {
                const account = db.accounts.find((entry) => entry.id === row.account_id);
                return {
                  ...row,
                  account_email: account ? account.email : null,
                  account_kind: account ? account.kind : null,
                  account_status: account ? (account.status ?? "active") : null,
                  account_balance_cents: account
                    ? account.balance_cents === undefined
                      ? 0
                      : account.balance_cents
                    : null,
                  account_merged_into: account ? (account.merged_into ?? null) : null,
                  account_paid: account && db.paid.has(account.id) ? 1 : 0,
                };
              }),
          };
        }
        if (
          norm.startsWith(
            "select a.id, a.kind, a.email, a.status, a.merged_into, a.balance_cents from accounts a",
          ) &&
          norm.includes("not exists")
        ) {
          if (db.failAccounts) throw new Error("accounts read failed");
          return {
            results: db.accounts
              .filter((account) => (account.status ?? "active") === "active")
              .filter((account) => !account.merged_into)
              .filter(
                (account) =>
                  !db.servers.some(
                    (row) => row.account_id === account.id && row.destroyed_at === null,
                  ),
              )
              .map((account) => ({
                id: account.id,
                kind: account.kind,
                email: account.email,
                status: account.status ?? "active",
                merged_into: account.merged_into ?? null,
                balance_cents:
                  account.balance_cents === undefined ? 0 : account.balance_cents,
              })),
          };
        }
        if (
          norm.startsWith("select a.id as account_id") &&
          norm.includes("from topups t") &&
          norm.includes("from wallet_ledger w")
        ) {
          if (db.failFunding) throw new Error("funding read failed");
          return {
            results: db.accounts
              .filter((account) => (account.status ?? "active") === "active")
              .filter((account) => !account.merged_into)
              .map((account) => ({
                account_id: account.id,
                paid: db.paid.has(account.id) ? 1 : 0,
              })),
          };
        }
        if (norm.startsWith("select t.account_id as account_id")) {
          const byAccount = new Map<string, number | null>();
          for (const device of db.devices) {
            const candidates = [
              device.last_seen_at,
              device.last_refresh_used_at,
              device.last_refresh_created_at,
              device.created_at,
            ].filter((value): value is number => typeof value === "number" && value > 0);
            const at = candidates.length > 0 ? Math.max(...candidates) : null;
            const prev = byAccount.get(device.account_id);
            if (at !== null && (prev === undefined || prev === null || at > prev)) {
              byAccount.set(device.account_id, at);
            } else if (!byAccount.has(device.account_id)) {
              byAccount.set(device.account_id, null);
            }
          }
          return {
            results: [...byAccount.entries()].map(([account_id, last_activity_at]) => ({
              account_id,
              last_activity_at,
            })),
          };
        }
        if (norm.startsWith("select d.account_id")) {
          if (db.failDevices) throw new Error("devices read failed");
          const wanted = new Set(statement.args.map(String));
          return {
            results: db.devices
              .filter((device) => wanted.has(device.account_id))
              .map((device) => ({
                account_id: device.account_id,
                platform: device.platform,
                app_version: device.app_version,
                created_at: device.created_at,
                last_seen_at: device.last_seen_at,
                revoked_at: device.revoked_at,
                last_refresh_used_at: device.last_refresh_used_at,
                last_refresh_created_at: device.last_refresh_created_at,
              })),
          };
        }
        throw new Error(`unexpected all(): ${norm}`);
      },
      async first() {
        if (norm.startsWith("select id, account_id, ip, control_port")) {
          const id = statement.args[0];
          const row = db.servers.find((entry) => entry.id === id && entry.destroyed_at === null);
          if (!row) return null;
          return {
            id: row.id,
            account_id: row.account_id,
            ip: row.ip,
            control_port: row.control_port,
          };
        }
        throw new Error(`unexpected first(): ${norm}`);
      },
      async run() {
        if (norm.startsWith("insert into audit_log")) {
          const [at, accountId, serverId, action, detail] = statement.args as [
            number,
            string,
            string,
            string,
            string,
          ];
          db.audit.push({
            at,
            account_id: accountId,
            server_id: serverId,
            action,
            detail: JSON.parse(detail) as Record<string, unknown>,
          });
          return { meta: { changes: 1 } };
        }
        throw new Error(`unexpected run(): ${norm}`);
      },
    };
    return statement;
  }
}

function server(overrides: Partial<ServerRow> = {}): ServerRow {
  return {
    id: "srv_alpha",
    name: "alpha",
    state: "active",
    agent_version: "0.1.7",
    ip: "203.0.113.7",
    ipv6: null,
    node_port: 8443,
    control_port: 32100,
    cert_not_after: Math.floor((Date.now() + 100 * DAY) / 1000),
    last_seen_at: Date.now() - HOUR,
    provider_gone_at: null,
    failure_code: null,
    failure_stage: null,
    plan: "s-1vcpu-512mb-10gb",
    region: "sgp1",
    account_id: "acct_1",
    account_email: null,
    account_kind: null,
    account_status: "active",
    account_balance_cents: 0,
    account_merged_into: null,
    ...overrides,
  };
}

function envWith(prod: FakeDb, dev: FakeDb = new FakeDb()): Env {
  return {
    ACCESS_TEAM_DOMAIN: TEAM_DOMAIN,
    ACCESS_AUD: AUD,
    DB_PROD: prod as unknown as D1Database,
    DB_DEV: dev as unknown as D1Database,
    OPS_TOKEN_SIGNING_JWK: opsPrivateJwk,
  };
}

function request(
  path: string,
  init: { method?: string; body?: unknown; jwt?: string; headers?: Record<string, string> } = {},
): Request {
  const headers: Record<string, string> = { ...init.headers };
  if (init.jwt !== undefined) headers["cf-access-jwt-assertion"] = init.jwt;
  if (init.body !== undefined) headers["content-type"] = "application/json";
  return new Request(`https://admin.test${path}`, {
    method: init.method ?? "GET",
    headers,
    body: init.body === undefined ? undefined : JSON.stringify(init.body),
  });
}

beforeEach(async () => {
  const accessPair = (await crypto.subtle.generateKey(
    {
      name: "RSASSA-PKCS1-v1_5",
      modulusLength: 2048,
      publicExponent: new Uint8Array([1, 0, 1]),
      hash: "SHA-256",
    },
    true,
    ["sign", "verify"],
  )) as CryptoKeyPair;
  accessPrivateKey = accessPair.privateKey;
  accessPublicJwk = {
    ...((await crypto.subtle.exportKey("jwk", accessPair.publicKey)) as unknown as Record<string, unknown>),
    kid: KID,
    alg: "RS256",
    use: "sig",
  };

  const opsPair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, [
    "sign",
    "verify",
  ])) as CryptoKeyPair;
  opsPrivateJwk = JSON.stringify(await crypto.subtle.exportKey("jwk", opsPair.privateKey));
  opsPublicKey = opsPair.publicKey;

  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL) => {
      if (String(input) === CERTS_URL) {
        return new Response(JSON.stringify({ keys: [accessPublicJwk] }), { status: 200 });
      }
      return new Response("not found", { status: 404 });
    }),
  );

  // JWKS 缓存与强制重拉冷却都在模块作用域，每个用例重新加载模块避免互相污染。
  vi.resetModules();
  worker = (await import("../src/index")).default;
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("第一屏：横幅与全局统计", () => {
  it("缺失值渲染成中性色，账号邮箱/ID/复制属性全部转义，CSP 仍放行节点端口", async () => {
    const db = new FakeDb();
    db.accounts.push({
      id: "acct_<b>",
      email: "<img src=x onerror=1>@example.com",
      kind: "email",
      balance_cents: null,
    });
    db.servers.push({
      ...server({
        id: "srv_x",
        name: "<script>alert(1)</script>",
        account_id: "acct_<b>",
        agent_version: null,
        cert_not_after: null,
        last_seen_at: null,
      }),
      destroyed_at: null,
    });

    const res = await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db));
    expect(res.status).toBe(200);
    const body = await res.text();

    const csp = res.headers.get("content-security-policy") ?? "";
    expect(csp).toContain("default-src 'none'");
    expect(csp).toContain("style-src 'unsafe-inline'");
    expect(csp).toMatch(/script-src 'nonce-[^']+'/);
    expect(csp).toContain("connect-src 'self' https://*:32100");
    expect(csp).toContain("frame-ancestors 'none'");
    expect(csp).toContain("base-uri 'none'");
    expect(csp).toContain("form-action 'self'");
    expect(csp).not.toContain("form-action 'none'");
    // 无 JS 同源 GET 表单可提交（CSP 放行 self），保留 noscript 提交按钮。
    expect(body.match(/<form class="toolbar-form" method="get" action="\/">/g)).toHaveLength(2);
    expect(body).toContain('<noscript><button type="submit" class="btn">搜索</button></noscript>');
    expect(body).toContain('<noscript><button type="submit" class="btn">应用</button></noscript>');
    expect(body).toContain("&lt;img src=x onerror=1&gt;@example.com");
    expect(body).not.toContain("<img src=x onerror=1>");
    expect(body).toContain("acct_&lt;b&gt;");
    expect(body).not.toContain("acct_<b>");
    expect(body).toContain('data-copy="acct_&lt;b&gt;"');
    expect(body).toContain('aria-label="复制账号 ID acct_&lt;b&gt;"');
    // 余额缺失用中性色 —，不伪装成 $0.00
    expect(body).toMatch(/class="balance-value num missing">—</);
    expect(body).not.toContain("$0.00");
    // 节点名在 B3 展开详情才输出，本批不泄露原始脚本
    expect(body).not.toContain("<script>alert(1)</script>");
  });

  it("待处理原因映射到摘要行与横幅：证书临期/已到期只计待处理，续期窗口不计", async () => {
    const db = new FakeDb();
    const at = (offsetMs: number) => Math.floor((Date.now() + offsetMs) / 1000);
    const accounts = ["far", "soon", "zero", "expired"];
    for (const name of accounts) {
      db.accounts.push({ id: `acct_${name}`, email: `${name}@example.com`, kind: "email" });
    }
    db.servers.push(
      { ...server({ id: "srv_far", account_id: "acct_far", cert_not_after: at(729 * DAY + HOUR) }), destroyed_at: null },
      { ...server({ id: "srv_soon", account_id: "acct_soon", cert_not_after: at(3 * DAY + HOUR) }), destroyed_at: null },
      { ...server({ id: "srv_zero", account_id: "acct_zero", cert_not_after: at(12 * HOUR) }), destroyed_at: null },
      { ...server({ id: "srv_expired", account_id: "acct_expired", cert_not_after: at(-DAY) }), destroyed_at: null },
    );

    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db, new FakeDb()))
    ).text();

    expect(body).toContain("待处理 3 台");
    expect(body).toContain("证书 3");
    expect(body.match(/1 台待处理（证书）/g)).toHaveLength(3);
    expect(body).toContain("1 台节点 · 正常");
    expect(body).toContain('class="attention warntext">1 台待处理（证书）</span>');

    const renew = new FakeDb();
    renew.accounts.push({ id: "acct_renew", email: "renew@example.com", kind: "email" });
    renew.servers.push({
      ...server({ id: "srv_renew", account_id: "acct_renew", cert_not_after: at(20 * DAY + HOUR) }),
      destroyed_at: null,
    });
    const renewBody = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(renew))
    ).text();
    expect(renewBody).toContain("待处理 0 台");
    expect(renewBody).toContain("1 台节点 · 正常");
    expect(renewBody).not.toContain("待处理（证书）");
  });

  it("云服务商已删除：只贡献 gone 一条、用 danger 文字、排在健康账号前", async () => {
    const db = new FakeDb();
    db.accounts.push(
      { id: "acct_gone", email: "gone@example.com", kind: "email" },
      { id: "acct_ok", email: "ok@example.com", kind: "email" },
    );
    db.servers.push(
      {
        ...server({
          id: "srv_gone",
          account_id: "acct_gone",
          state: "active",
          provider_gone_at: Date.now() - 2 * HOUR,
          last_seen_at: Date.now() - 30 * HOUR,
        }),
        destroyed_at: null,
      },
      { ...server({ id: "srv_ok", account_id: "acct_ok" }), destroyed_at: null },
    );

    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db, new FakeDb()))
    ).text();

    expect(body).toContain("待处理 1 台");
    expect(body).toContain("云服务商已删除 1");
    expect(body).not.toContain("失联 1");
    expect(body).toContain('class="attention dangertext">1 台待处理（已删除）</span>');
    expect(body.indexOf("gone@example.com")).toBeLessThan(body.indexOf("ok@example.com"));
  });

  it("建机中的节点不进待处理：只有 active 缺版本才算，待处理账号排前面", async () => {
    const db = new FakeDb();
    db.accounts.push(
      { id: "acct_building", email: "a-building@example.com", kind: "email" },
      { id: "acct_live", email: "z-live@example.com", kind: "email" },
    );
    db.servers.push(
      {
        ...server({
          id: "srv_building",
          account_id: "acct_building",
          state: "booting",
          agent_version: null,
          cert_not_after: null,
          last_seen_at: Date.now() - 30 * HOUR,
        }),
        destroyed_at: null,
      },
      { ...server({ id: "srv_live", account_id: "acct_live", state: "active", agent_version: null }), destroyed_at: null },
    );

    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db, new FakeDb()))
    ).text();

    expect(body).toContain("待处理 1 台");
    expect(body).toContain("无版本 1");
    expect(body).not.toContain("失联 1");
    expect(body).toContain("1 台节点 · 正常");
    expect(body).toContain('class="attention warntext">1 台待处理（无版本）</span>');
    expect(body.indexOf("z-live@example.com")).toBeLessThan(body.indexOf("a-building@example.com"));
  });

  it("横幅常驻库内台数与云上对账链接；核对按钮移入 cloud 面板且 ID 唯一", async () => {
    const prod = new FakeDb();
    const dev = new FakeDb();
    prod.servers.push({ ...server({ id: "srv_p1", name: "P1", account_id: "acct_1" }), destroyed_at: null });
    dev.servers.push({ ...server({ id: "srv_d1", name: "D1", account_id: "acct_1" }), destroyed_at: null });
    dev.servers.push({ ...server({ id: "srv_d2", name: "D2", account_id: "acct_1" }), destroyed_at: null });

    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(prod, dev))
    ).text();

    expect(body).toContain("库内 prod 1 · dev 2");
    expect(body).toContain('<a class="banner-link" href="?view=cloud" data-view="cloud">云上对账 →</a>');
    expect(body.match(/id="cloud-lib"/g)).toHaveLength(1);
    expect(body).toContain('<span class="cloud-lib num" id="cloud-lib" data-total="3">库内 prod 1 · dev 2</span>');
    expect(body.match(/id="cloud-check"/g)).toHaveLength(1);
    expect(body.match(/id="cloud-diff"/g)).toHaveLength(1);
    expect(body.match(/id="cloud-status"/g)).toHaveLength(1);
    expect(body.match(/id="cloud-list"/g)).toHaveLength(1);
    const bannerStart = body.indexOf('class="banner');
    const bannerEnd = body.indexOf("</section>", bannerStart);
    const banner = body.slice(bannerStart, bannerEnd);
    expect(banner).not.toContain("cloud-check");
    expect(banner).not.toContain("cloud-diff");
    expect(banner).not.toContain("cloud-status");
    expect(banner).not.toContain("cloud-list");
    expect(banner).toContain("云上对账 →");
  });

  it("未配置 DO token：两个云上路由都回 not_configured", async () => {
    const db = new FakeDb();
    for (const path of ["/cloud/count", "/cloud/diff"]) {
      const res = await worker.fetch(request(path, { jwt: await signAccessJwt() }), envWith(db));
      expect(res.status).toBe(503);
      expect(((await res.json()) as { code: string }).code).toBe("not_configured");
    }
  });

  it("账号默认按待处理严重度排序：失败 > 证书 > 失联 > 无版本 > 正常", async () => {
    const db = new FakeDb();
    const far = Math.floor((Date.now() + 100 * DAY) / 1000);
    const soon = Math.floor((Date.now() + 3 * DAY) / 1000);
    const emails: Record<string, string> = {
      failed: "e-failed@example.com",
      cert: "b-cert@example.com",
      stale: "c-stale@example.com",
      nover: "d-nover@example.com",
      ok: "aaa@example.com",
    };
    for (const [key, email] of Object.entries(emails)) {
      db.accounts.push({ id: `acct_${key}`, email, kind: "email" });
    }
    db.servers.push(
      { ...server({ id: "srv_ok", account_id: "acct_ok", cert_not_after: far }), destroyed_at: null },
      { ...server({ id: "srv_nover", account_id: "acct_nover", agent_version: null, cert_not_after: far }), destroyed_at: null },
      { ...server({ id: "srv_stale", account_id: "acct_stale", last_seen_at: Date.now() - 30 * HOUR, cert_not_after: far }), destroyed_at: null },
      { ...server({ id: "srv_cert", account_id: "acct_cert", cert_not_after: soon }), destroyed_at: null },
      { ...server({ id: "srv_failed", account_id: "acct_failed", state: "error", cert_not_after: far }), destroyed_at: null },
    );

    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db, new FakeDb()))
    ).text();

    const order = ["e-failed", "b-cert", "c-stale", "d-nover", "aaa"].map((key) =>
      body.indexOf(`${key}@example.com`),
    );
    expect(order.every((index) => index >= 0)).toBe(true);
    expect(order).toEqual([...order].sort((a, b) => a - b));
    expect(body).toContain("待处理 4 台");
    expect(body).toContain("失败 1");
    expect(body).toContain("证书 1");
    expect(body).toContain("失联 1");
    expect(body).toContain("无版本 1");
  });
});

describe("B2 页面壳、侧栏与工具条", () => {
  it("侧栏数据驱动分组、当前视图 aria-current 与计数；unknown 不并入未充值", async () => {
    const db = new FakeDb();
    db.accounts.push(
      { id: "acct_paid", email: "paid@example.com", kind: "email" },
      { id: "acct_unpaid", email: "unpaid@example.com", kind: "email" },
    );
    db.paid.add("acct_paid");
    db.servers.push({ ...server({ id: "srv_paid", account_id: "acct_paid" }), destroyed_at: null });

    const body = await (
      await worker.fetch(request("/?view=paid", { jwt: await signAccessJwt() }), envWith(db, new FakeDb()))
    ).text();

    expect(body).toContain('<nav aria-label="主导航">');
    expect(body).toContain('<p class="nav-label" id="nav-accounts-label">账号</p>');
    expect(body).toContain('<p class="nav-label" id="nav-ops-label">运维</p>');
    expect(body).toContain('<a class="nav-item" href="?view=all" data-view="all">全部账号<span class="nav-count num" data-nav-count="all">2</span></a>');
    expect(body).toContain('<a class="nav-item" href="?view=paid" data-view="paid" aria-current="page">已充值账号<span class="nav-count num" data-nav-count="paid">1</span></a>');
    expect(body).toContain('<a class="nav-item" href="?view=unpaid" data-view="unpaid">未充值账号<span class="nav-count num" data-nav-count="unpaid">1</span></a>');
    expect(body).toContain('<a class="nav-item" href="?view=cloud" data-view="cloud">云上对账</a>');
    expect(body).toContain('<strong class="who-email" title="admin@example.com">admin@example.com</strong>');
    expect(body).toContain('<a class="logout-link" href="/cdn-cgi/access/logout">退出</a>');

    const unknownDb = new FakeDb();
    unknownDb.accounts.push(
      { id: "acct_paid", email: "paid@example.com", kind: "email" },
      { id: "acct_idle", email: "idle@example.com", kind: "email" },
    );
    unknownDb.paid.add("acct_paid");
    unknownDb.servers.push({ ...server({ id: "srv_paid", account_id: "acct_paid" }), destroyed_at: null });
    unknownDb.failFunding = true;
    const unknownBody = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(unknownDb, new FakeDb()))
    ).text();
    expect(unknownBody).toContain('data-nav-count="all">2</span>');
    expect(unknownBody).toContain('data-nav-count="paid">1</span>');
    // unknown 明确显示，不把 0 个未充值伪装成 1
    expect(unknownBody).toContain('data-nav-count="unpaid">0（未知 1）</span>');
    expect(unknownBody).toContain('id="filter-count" role="status" aria-live="polite" aria-atomic="true">显示 2 / 2 个账号</span>');
  });

  it("工具条：搜索表单/排序/环境分段/仅看待处理/live region 与隐藏字段", async () => {
    const prod = new FakeDb();
    const dev = new FakeDb();
    prod.accounts.push(
      { id: "acct_alice", email: "alice@example.com", kind: "email" },
      { id: "acct_bob", email: "bob@example.com", kind: "email" },
    );
    dev.accounts.push({ id: "acct_alice_dev", email: "alice-dev@example.com", kind: "email" });
    prod.paid.add("acct_alice");
    dev.paid.add("acct_alice_dev");
    prod.servers.push(
      { ...server({ id: "srv_alice", account_id: "acct_alice", agent_version: null }), destroyed_at: null },
      { ...server({ id: "srv_bob", account_id: "acct_bob" }), destroyed_at: null },
    );
    dev.servers.push({ ...server({ id: "srv_alice_dev", account_id: "acct_alice_dev" }), destroyed_at: null });

    const body = await (
      await worker.fetch(
        request("/?view=paid&env=prod&attention=1&q=alice&sort=title", { jwt: await signAccessJwt() }),
        envWith(prod, dev),
      )
    ).text();

    expect(body).toContain('<h1 id="accounts-title" tabindex="-1">已充值账号</h1>');
    expect(body).toContain('<p class="page-desc" id="accounts-desc">已充值账号，共 2 个</p>');
    expect(body).toContain('<form class="toolbar-form" method="get" action="/">');
    expect(body).toContain('<label class="field-label" for="filter-search">搜索</label>');
    expect(body).toContain('id="filter-search" type="search" name="q" maxlength="100" placeholder="邮箱 / 账号 ID / 节点名 / IP" aria-label="搜索账号、节点或 IP" autocomplete="off" value="alice"');
    expect(body).toContain('id="filter-search-clear" data-search-clear aria-label="清除搜索">清除</button>');
    expect(body).not.toContain('id="filter-search-clear" data-search-clear aria-label="清除搜索" hidden');
    expect(body).toContain('<input type="hidden" name="view" value="paid">');
    expect(body).toContain('<input type="hidden" name="env" value="prod">');
    expect(body).toContain('<input type="hidden" name="attention" value="1">');
    expect(body).toContain('<input type="hidden" name="sort" value="title">');
    expect(body).toContain('<label class="field-label" for="filter-sort">排序</label>');
    expect(body).toContain('<select class="sort-select" id="filter-sort" name="sort" aria-label="排序">');
    expect(body).toContain('<option value="title" selected>账号名 A–Z</option>');
    expect(body).toContain('<input type="hidden" name="q" value="alice">');
    // envCounts 按 view+q 忽略 env/attention：paid + alice → prod 1 / dev 1
    expect(body).toContain('<button type="button" class="seg-btn" id="filter-all" data-filter-env="all" aria-pressed="false">全部<span class="seg-count num">2</span></button>');
    expect(body).toContain('<button type="button" class="seg-btn" id="filter-prod" data-filter-env="prod" aria-pressed="true">prod<span class="seg-count num">1</span></button>');
    expect(body).toContain('<button type="button" class="seg-btn" id="filter-dev" data-filter-env="dev" aria-pressed="false">dev<span class="seg-count num">1</span></button>');
    expect(body).toContain('<label class="filter-attention"><input type="checkbox" id="filter-attention" checked> 仅看待处理</label>');
    // X = 当前 view+env+attention+q 匹配数（1），Y = 当前 view 全量（2）
    expect(body).toContain('id="filter-count" role="status" aria-live="polite" aria-atomic="true">显示 1 / 2 个账号</span>');
    expect(body).toContain("顶部统计为渲染时全量");

    const plain = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(prod, dev))
    ).text();
    expect(plain).toContain('id="filter-search-clear" data-search-clear aria-label="清除搜索" hidden>清除</button>');
    expect(plain).toContain('<option value="attention" selected>待处理优先（默认）</option>');
    expect(plain).toContain('<label class="filter-attention"><input type="checkbox" id="filter-attention"> 仅看待处理</label>');
    expect(plain).toContain('id="filter-count" role="status" aria-live="polite" aria-atomic="true">显示 3 / 3 个账号</span>');
  });

  it("App Shell：skip link 首元素、main#main、appbar/drawer/backdrop、无外链无阴影渐变", async () => {
    const db = new FakeDb();
    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db, new FakeDb()))
    ).text();

    expect(body).toContain('<body>\n<a class="skip-link" href="#main">跳到主要内容</a>');
    expect(body).toContain('<main id="main" class="main" tabindex="-1"');
    expect(body).toContain('<aside class="sidebar" id="sidebar" aria-label="侧栏">');
    expect(body).toContain('<button type="button" class="sidebar-close" id="sidebar-close">关闭</button>');
    expect(body).toContain('<div class="backdrop" id="backdrop"></div>');
    expect(body).toContain('<button type="button" class="menu-btn" id="nav-toggle" aria-expanded="false" aria-controls="sidebar" aria-label="打开导航">菜单</button>');
    expect(body).toContain('<span class="appbar-email" title="admin@example.com">admin@example.com</span>');

    // v3 token
    for (const token of [
      "--space-1:4px",
      "--space-8:32px",
      "--sidebar-w:232px",
      "--content-max:1120px",
      "--topbar-h:52px",
      "--radius-card:8px",
      "--radius-inner:6px",
    ]) {
      expect(body).toContain(token);
    }
    // 无阴影、渐变、毛玻璃、品牌粉、外链资源、图标库
    expect(body).not.toContain("box-shadow");
    expect(body).not.toContain("linear-gradient");
    expect(body).not.toContain("radial-gradient");
    expect(body).not.toContain("backdrop-filter");
    expect(body.toLowerCase()).not.toContain("#f6537b");
    expect(body).not.toContain("<link ");
    expect(body).not.toContain("<img ");
    expect(body).not.toContain("@import");
    expect(body).not.toContain("url(");
    expect(body).not.toContain("<svg");
    expect(body).not.toContain("fonts.googleapis");
    expect(body).not.toContain("https://");
  });
});

describe("B2 单一账号列表面板、分页与空态", () => {
  it("单一面板：只一次视觉列头、无旧卡片/表格、列表用 ul/li，默认折叠带 aria 占位", async () => {
    const db = new FakeDb();
    db.accounts.push({ id: "acct_1", email: "buyer@example.com", kind: "email", balance_cents: 300 });
    db.paid.add("acct_1");
    db.servers.push(
      { ...server({ id: "srv_b", name: "B-two", account_id: "acct_1" }), destroyed_at: null },
      { ...server({ id: "srv_a", name: "A-one", account_id: "acct_1" }), destroyed_at: null },
    );

    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db))
    ).text();

    expect(body.match(/class="list-head"/g)).toHaveLength(1);
    expect(body).toContain('<div class="list-head" aria-hidden="true">');
    expect(body).toContain('<h2 class="sr-only" id="account-list-title">账号列表</h2>');
    expect(body).toContain('<section class="account-panel" id="accounts" aria-labelledby="account-list-title">');
    expect(body).toContain('<ul class="account-list" id="account-list">');
    expect(body.match(/<li class="account-row"/g)).toHaveLength(1);
    expect(body).not.toContain("account-card");
    expect(body).not.toContain("node-table");
    expect(body).not.toContain("<table");

    expect(body).toContain('data-account-key="prod:acct_1"');
    expect(body).toContain('data-account-id="acct_1"');
    expect(body).toContain('data-env="prod"');
    expect(body).toContain('data-funding="paid"');
    expect(body).toContain('data-account-type="node"');
    expect(body).toContain('data-attention="0"');
    expect(body).toContain('<h3 class="account-title" id="account-title-0">buyer@example.com</h3>');
    expect(body).toContain('<code class="mono id">acct_1</code>');
    expect(body).toContain('data-copy="acct_1"');
    expect(body).toContain('aria-label="复制账号 ID acct_1"');
    expect(body).toContain('<span class="env-tag env-prod">prod</span>');
    expect(body).toContain("2 台节点 · 正常");
    expect(body).toContain("$3.00");
    expect(body).toContain('<button type="button" class="btn expand-btn" data-expand aria-expanded="false" aria-controls="account-detail-0">展开节点（2）</button>');
    expect(body).toContain('<div id="account-detail-0" class="account-detail" hidden><ol class="node-list">');
    expect(body).toContain('data-node-key="prod:srv_a"');
    expect(body).toContain('data-node-key="prod:srv_b"');
    expect(body.indexOf('data-node-key="prod:srv_a"')).toBeLessThan(body.indexOf('data-node-key="prod:srv_b"'));
    // 不再显示 active 绿色 chip；展开详情里的 active 是中性 state-tag
    expect(body).not.toContain("chip-ok");
    expect(body).toContain('<span class="state-tag">active</span>');
  });

  it("统一列表同页混合有节点与无节点账号；无节点摘要显示设备数与最后活动", async () => {
    const db = new FakeDb();
    db.accounts.push(
      { id: "acct_node", email: "a-node@example.com", kind: "email", balance_cents: 100 },
      { id: "acct_idle", email: "b-idle@example.com", kind: "email", balance_cents: 12345 },
      { id: "acct_device", email: null, kind: "device", balance_cents: 5 },
    );
    db.paid.add("acct_node");
    db.servers.push({ ...server({ id: "srv_node", account_id: "acct_node" }), destroyed_at: null });

    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db))
    ).text();

    expect(body.match(/<li class="account-row"/g)).toHaveLength(3);
    expect(body).toContain('data-account-type="node"');
    expect(body.match(/data-account-type="idle"/g)).toHaveLength(2);
    expect(body).toContain("1 台节点 · 正常");
    expect(body.match(/无在管节点 · 0 台设备 · 最后 App 活动 —/g)).toHaveLength(2);
    expect(body).toContain('>b-idle@example.com</h3>');
    expect(body).toContain('>设备账户</h3>');
    expect(body).toContain("$123.45");
    expect(body).toContain("$0.05");
    expect(body).toContain("展开设备（0）");
    // 没有独立的无节点折叠区
    expect(body).not.toContain("idle-accounts");
  });

  it("当前页无节点账号设备读取失败：显示「设备读取失败」，不显示 0 台", async () => {
    const db = new FakeDb();
    db.accounts.push({ id: "acct_idle", email: "idle@example.com", kind: "email" });
    db.failDevices = true;
    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db))
    ).text();
    expect(body).toContain("无在管节点 · 设备读取失败 · 最后 App 活动 —");
    expect(body).not.toContain("0 台设备");
    expect(body).toContain("展开设备（—）");
    expect(body).toContain('role="alert"');
    expect(body).toContain("prod 读取无节点账号设备活动失败");
  });

  it("已禁用/已合并/缺失账号不进主列表，notes 只提示排除台数不泄露 ID", async () => {
    const db = new FakeDb();
    db.accounts.push(
      { id: "acct_dis", email: "dis@example.com", kind: "email", status: "disabled" },
      { id: "acct_merged", email: "old@example.com", kind: "device", status: "disabled", merged_into: "acct_target" },
      { id: "acct_live", email: "live@example.com", kind: "email" },
    );
    db.servers.push(
      { ...server({ id: "srv_dis", account_id: "acct_dis" }), destroyed_at: null },
      { ...server({ id: "srv_merged", account_id: "acct_merged" }), destroyed_at: null },
      { ...server({ id: "srv_ghost", account_id: "acct_ghost" }), destroyed_at: null },
      { ...server({ id: "srv_live", account_id: "acct_live" }), destroyed_at: null },
    );

    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db))
    ).text();

    expect(body.match(/<li class="account-row"/g)).toHaveLength(1);
    expect(body).toContain("live@example.com");
    expect(body).not.toContain("dis@example.com");
    expect(body).not.toContain("old@example.com");
    expect(body).not.toContain("acct_ghost");
    expect(body).toContain("另有 3 台节点属于已禁用、已合并或缺失账号，未在账号列表展示");
  });

  it("SSR 只输出当前页：25 个账号分页 20/5，上下分页条同步、链接保留筛选、边界禁用", async () => {
    const db = new FakeDb();
    for (let i = 1; i <= 25; i += 1) {
      const id = `acct_${String(i).padStart(2, "0")}`;
      db.accounts.push({ id, email: `${id}@example.com`, kind: "email" });
    }

    const page1 = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db))
    ).text();
    expect(page1.match(/<li class="account-row"/g)).toHaveLength(20);
    expect(page1).toContain("acct_01@example.com");
    expect(page1).toContain("acct_20@example.com");
    expect(page1).not.toContain("acct_21@example.com");
    expect(page1).not.toContain("acct_25@example.com");
    expect(page1.match(/data-pagination/g)).toHaveLength(2);
    expect(page1.match(/第 1–20 个，共 25 个/g)).toHaveLength(2);
    expect(page1.match(/第 1 \/ 2 页/g)).toHaveLength(2);
    expect(page1).toContain('<button type="button" class="page-btn" disabled aria-label="首页">首页</button>');
    expect(page1).toContain('<button type="button" class="page-btn" disabled aria-label="上一页">上一页</button>');
    expect(page1).toContain('<a class="page-btn" href="/?page=2" aria-label="下一页">下一页</a>');
    expect(page1).toContain('<a class="page-btn" href="/?page=2" aria-label="末页">末页</a>');
    expect(page1).toContain('aria-current="page">第 1 / 2 页</span>');
    // 不渲染页码列表
    expect(page1.match(/class="page-btn"/g)).toHaveLength(8);

    const page2 = await (
      await worker.fetch(request("/?page=2", { jwt: await signAccessJwt() }), envWith(db))
    ).text();
    expect(page2.match(/<li class="account-row"/g)).toHaveLength(5);
    expect(page2).toContain("acct_21@example.com");
    expect(page2).toContain("acct_25@example.com");
    expect(page2).not.toContain("acct_01@example.com");
    expect(page2.match(/第 21–25 个，共 25 个/g)).toHaveLength(2);
    expect(page2.match(/第 2 \/ 2 页/g)).toHaveLength(2);
    expect(page2).toContain('<a class="page-btn" href="/" aria-label="首页">首页</a>');
    expect(page2).toContain('<a class="page-btn" href="/" aria-label="上一页">上一页</a>');
    expect(page2).toContain('<button type="button" class="page-btn" disabled aria-label="下一页">下一页</button>');
    expect(page2).toContain('<button type="button" class="page-btn" disabled aria-label="末页">末页</button>');

    // 超界页夹到末页
    const clamped = await (
      await worker.fetch(request("/?page=99", { jwt: await signAccessJwt() }), envWith(db))
    ).text();
    expect(clamped.match(/<li class="account-row"/g)).toHaveLength(5);
    expect(clamped).toContain("第 2 / 2 页");
    expect(clamped).toContain("acct_21@example.com");

    // 翻页链接保留 view/env/q/sort
    const filtered = await (
      await worker.fetch(
        request("/?env=prod&q=acct&sort=title", { jwt: await signAccessJwt() }),
        envWith(db),
      )
    ).text();
    expect(filtered).toContain('href="/?env=prod&amp;q=acct&amp;sort=title&amp;page=2"');
    expect(filtered).toContain("第 1–20 个，共 25 个");
  });

  it("无结果空态：显示原因与清除动作、不显示分页条", async () => {
    const db = new FakeDb();
    const empty = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db))
    ).text();
    expect(empty).toContain('<div class="empty" id="filter-empty" role="status"><span>当前筛选下没有账号。</span>');
    expect(empty).toContain('id="filter-clear">清除筛选</button>');
    expect(empty.match(/<li class="account-row"/g)).toBeNull();
    expect(empty).toContain('id="filter-count" role="status" aria-live="polite" aria-atomic="true">显示 0 / 0 个账号</span>');
    expect(empty.match(/data-pagination hidden/g)).toHaveLength(2);

    db.accounts.push({ id: "acct_1", email: "alice@example.com", kind: "email" });
    const noMatch = await (
      await worker.fetch(request("/?q=zzz", { jwt: await signAccessJwt() }), envWith(db))
    ).text();
    expect(noMatch).toContain('<span>没有匹配「zzz」的账号。</span>');
    expect(noMatch).toContain('data-search-clear aria-label="清除搜索">清除搜索</button>');
    expect(noMatch).toContain('id="filter-clear">清除筛选</button>');
    expect(noMatch).toContain('id="filter-search"');
    expect(noMatch).toContain('value="zzz"');
    expect(noMatch).toContain('id="filter-search-clear" data-search-clear aria-label="清除搜索">清除</button>');
    expect(noMatch.match(/data-pagination hidden/g)).toHaveLength(2);
    // 搜索词在空态里也转义
    const xss = await (
      await worker.fetch(
        request("/?q=%3Cscript%3Ealert(1)%3C%2Fscript%3E", { jwt: await signAccessJwt() }),
        envWith(db),
      )
    ).text();
    expect(xss).not.toContain("<script>alert(1)</script>");
    expect(xss).toContain("&lt;script&gt;alert(1)&lt;/script&gt;");
  });

  it("cloud 视图：显示 cloud 面板并隐藏账号工具条/列表/分页；非 cloud 反之", async () => {
    const db = new FakeDb();
    db.accounts.push({ id: "acct_1", email: "alice@example.com", kind: "email" });
    const accountsView = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db))
    ).text();
    expect(accountsView).toContain('<section data-view-panel="accounts" aria-labelledby="accounts-title">');
    expect(accountsView).toContain('<section data-view-panel="cloud" aria-labelledby="view-title-cloud" hidden>');
    expect(accountsView).toContain('<h1 id="accounts-title" tabindex="-1">全部账号</h1>');

    const cloudView = await (
      await worker.fetch(request("/?view=cloud", { jwt: await signAccessJwt() }), envWith(db))
    ).text();
    expect(cloudView).toContain('<section data-view-panel="accounts" aria-labelledby="accounts-title" hidden>');
    expect(cloudView).toContain('<section data-view-panel="cloud" aria-labelledby="view-title-cloud">');
    expect(cloudView).toContain('<h1 id="view-title-cloud">云上对账</h1>');
    expect(cloudView).toContain('<p class="page-desc">比对 DigitalOcean 云上机器与库内 prod / dev 记录</p>');
    expect(cloudView).toContain('<span class="banner-lib num">库内 prod 0 · dev 0</span>');
    expect(cloudView).toContain('<a class="banner-link" href="?view=cloud" data-view="cloud">云上对账 →</a>');
    expect(cloudView).toContain('<a class="nav-item" href="?view=cloud" data-view="cloud" aria-current="page">云上对账</a>');
    expect(cloudView).toContain('id="cloud-lib"');
    expect(cloudView).toContain('id="cloud-check">核对云上</button>');
    expect(cloudView).toContain('id="cloud-diff" hidden>找差异</button>');
    expect(cloudView).toContain('id="cloud-status" role="status" aria-live="polite" aria-atomic="true"');
    expect(cloudView).toContain('id="cloud-list" class="cloud-list" hidden');
    expect(cloudView.match(/id="cloud-check"/g)).toHaveLength(1);
    expect(cloudView.match(/id="cloud-status"/g)).toHaveLength(1);
    // cloud 视图清空账号筛选参数；账号工具条/列表/分页仍在隐藏的账号面板内。
    expect(cloudView).not.toContain('<h1 id="accounts-title" tabindex="-1">云上对账</h1>');
    const accountsStart = cloudView.indexOf('<section data-view-panel="accounts"');
    const cloudStart = cloudView.indexOf('<section data-view-panel="cloud"');
    const accountsSection = cloudView.slice(accountsStart, cloudStart);
    expect(accountsSection).toContain('id="filter-search"');
    expect(accountsSection).toContain('id="accounts"');
    expect(accountsSection.match(/data-pagination/g)).toHaveLength(2);
    expect(cloudView).toContain('<main id="main" class="main" tabindex="-1" data-view="cloud" data-env="all" data-attention-filter="0">');
  });

  it("余额换算：0/5/300/12345 分，null 显示缺失而不是 $0.00", async () => {
    expect(formatBalance(0)).toEqual({ text: "$0.00", missing: false, invalid: false });
    expect(formatBalance(5)).toEqual({ text: "$0.05", missing: false, invalid: false });
    expect(formatBalance(300)).toEqual({ text: "$3.00", missing: false, invalid: false });
    expect(formatBalance(12345)).toEqual({ text: "$123.45", missing: false, invalid: false });
    expect(formatBalance(null)).toEqual({ text: "—", missing: true, invalid: false });
    expect(formatBalance(-1)).toEqual({ text: "—", missing: true, invalid: true });
    expect(formatBalance(12.5)).toEqual({ text: "—", missing: true, invalid: true });

    const db = new FakeDb();
    db.accounts.push({ id: "acct_1", email: "buyer@example.com", kind: "email", balance_cents: null });
    db.servers.push({ ...server({ id: "srv_1", name: "N", account_id: "acct_1" }), destroyed_at: null });
    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db))
    ).text();
    expect(body).toMatch(/class="balance-value num missing">—</);
    expect(body).not.toContain("$0.00");
  });

  it("档位与地区映射：三档可读名、未命中回退原始 slug、地区中文名 (slug)", () => {
    expect(formatPlan("s-1vcpu-512mb-10gb")).toEqual({ text: "1 核 · 512 MB", known: true, missing: false });
    expect(formatPlan("s-1vcpu-1gb")).toEqual({ text: "1 核 · 1 GB", known: true, missing: false });
    expect(formatPlan("s-1vcpu-2gb")).toEqual({ text: "1 核 · 2 GB", known: true, missing: false });
    expect(formatPlan("s-2vcpu-4gb")).toEqual({ text: "s-2vcpu-4gb", known: false, missing: false });
    expect(formatPlan(null)).toEqual({ text: "—", known: false, missing: true });
    expect(formatRegion("sgp1")).toEqual({ text: "新加坡 1 (sgp1)", known: true, missing: false });
    expect(formatRegion("xyz9")).toEqual({ text: "xyz9", known: false, missing: false });
    expect(formatRegion("")).toEqual({ text: "—", known: false, missing: true });
  });

  it("节点服务地址用 node_port，IPv6-only 回退方括号格式", () => {
    const base = server();
    expect(formatNodeAddress({ ...base, ip: "203.0.113.7", ipv6: null, node_port: 8443 })).toEqual({
      text: "203.0.113.7:8443",
      missing: false,
      secondary: null,
    });
    expect(
      formatNodeAddress({ ...base, ip: "203.0.113.7", ipv6: "2001:db8::1", node_port: 8443 }),
    ).toEqual({
      text: "203.0.113.7:8443",
      missing: false,
      secondary: "[2001:db8::1]:8443",
    });
    expect(formatNodeAddress({ ...base, ip: null, ipv6: "2001:db8::1", node_port: 8443 })).toEqual({
      text: "[2001:db8::1]:8443",
      missing: false,
      secondary: null,
    });
    expect(formatNodeAddress({ ...base, ip: null, ipv6: null, node_port: 8443 })).toEqual({
      text: "—",
      missing: true,
      secondary: null,
    });
  });

  it("服务端读取失败时 notes 用 role=alert，显示未知态，不伪装成空数据或 $0.00", async () => {
    const db = new FakeDb();
    db.failServers = true;
    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db, new FakeDb()))
    ).text();
    expect(body).toContain('<p class="notes" role="alert">prod 读库失败：servers read failed');
    expect(body).toContain('<div class="empty" id="filter-empty" role="status"><span>读取失败，无法判断是否有账号。</span>');
    expect(body).not.toContain("当前筛选下没有账号。");
    expect(body).not.toContain("$0.00");
    expect(body).toContain('id="filter-count" role="status" aria-live="polite" aria-atomic="true">部分环境读取失败</span>');
    expect(body).toContain('<p class="page-desc" id="accounts-desc">部分环境读取失败，当前仅展示可用环境账号</p>');
    expect(body).toContain('<span class="banner-lib num">库内 prod — · dev 0</span>');
    expect(body).toContain('data-nav-count="all">—</span>');
    expect(body).toContain('data-nav-count="paid">—</span>');
    expect(body).toContain('data-nav-count="unpaid">—</span>');
    expect(body).toContain('<button type="button" class="seg-btn" id="filter-all" data-filter-env="all" aria-pressed="true">全部<span class="seg-count num">—</span></button>');
    expect(body).toContain('<button type="button" class="seg-btn" id="filter-prod" data-filter-env="prod" aria-pressed="false">prod<span class="seg-count num">—</span></button>');
    expect(body).toContain('<button type="button" class="seg-btn" id="filter-dev" data-filter-env="dev" aria-pressed="false">dev<span class="seg-count num">0</span></button>');
    expect(body).toContain('<span class="cloud-lib num" id="cloud-lib">库内 prod — · dev 0</span>');
    expect(body).not.toContain('id="cloud-lib" data-total');
    expect(body).toContain("部分环境读取失败，库内台数不完整，无法作为核对基准。");
    expect(body.match(/data-pagination hidden/g)).toHaveLength(2);
    expect(body).not.toContain("共 0 个");
  });

  it("部分环境读取失败但成功环境有账号：正常显示成功环境，计数/横幅/库内台数显示 —", async () => {
    const prod = new FakeDb();
    prod.accounts.push({ id: "acct_prod", email: "prod@example.com", kind: "email" });
    prod.servers.push({ ...server({ id: "srv_prod", account_id: "acct_prod" }), destroyed_at: null });
    prod.failServers = true;

    const dev = new FakeDb();
    dev.accounts.push({ id: "acct_dev", email: "dev@example.com", kind: "email" });
    dev.paid.add("acct_dev");
    dev.servers.push({ ...server({ id: "srv_dev", account_id: "acct_dev" }), destroyed_at: null });

    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(prod, dev))
    ).text();

    expect(body).toContain('<p class="notes" role="alert">prod 读库失败：servers read failed');
    expect(body).toContain("dev@example.com");
    expect(body).not.toContain("prod@example.com");
    expect(body).toContain('data-nav-count="all">—</span>');
    expect(body).toContain('data-nav-count="paid">—</span>');
    expect(body).toContain('data-nav-count="unpaid">—</span>');
    expect(body).toContain('<button type="button" class="seg-btn" id="filter-all" data-filter-env="all" aria-pressed="true">全部<span class="seg-count num">—</span></button>');
    expect(body).toContain('<button type="button" class="seg-btn" id="filter-prod" data-filter-env="prod" aria-pressed="false">prod<span class="seg-count num">—</span></button>');
    expect(body).toContain('<button type="button" class="seg-btn" id="filter-dev" data-filter-env="dev" aria-pressed="false">dev<span class="seg-count num">1</span></button>');
    expect(body).toContain('id="filter-count" role="status" aria-live="polite" aria-atomic="true">部分环境读取失败</span>');
    expect(body).toContain('<p class="page-desc" id="accounts-desc">部分环境读取失败，当前仅展示可用环境账号</p>');
    expect(body).toContain('<section class="banner warn" aria-label="问题概览">待处理 — 台<span class="sep">·</span>部分环境读取失败');
    expect(body).toContain('<span class="banner-lib num">库内 prod — · dev 1</span>');
    expect(body).toContain('<span class="cloud-lib num" id="cloud-lib">库内 prod — · dev 1</span>');
    expect(body).not.toContain('id="cloud-lib" data-total');
    expect(body).toContain('<div class="empty" id="filter-empty" role="status" hidden><span>读取失败，无法判断是否有账号。</span>');
    expect(body).not.toContain("当前筛选下没有账号。");
    expect(body).toContain('<span class="page-summary num" data-page-summary>第 1–1 个，共 — 个</span>');
    expect(body).toContain('<span class="page-current num" aria-current="page">第 1 / — 页</span>');
    expect(body).not.toContain("第 1–1 个，共 1 个");
    expect(body).not.toContain("第 1 / 1 页");
  });

  it("无节点账号读取失败与 DB 未绑定：环境整体 unavailable，不显示半成功数据", async () => {
    const prod = new FakeDb();
    prod.accounts.push({ id: "acct_prod", email: "prod@example.com", kind: "email" });
    prod.servers.push({ ...server({ id: "srv_prod", account_id: "acct_prod" }), destroyed_at: null });
    prod.failAccounts = true;
    const idleFailed = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(prod, new FakeDb()))
    ).text();
    expect(idleFailed).toContain('<p class="notes" role="alert">prod 读无节点账号失败：accounts read failed');
    expect(idleFailed).not.toContain("prod@example.com");
    expect(idleFailed).toContain('<div class="empty" id="filter-empty" role="status"><span>读取失败，无法判断是否有账号。</span>');
    expect(idleFailed).not.toContain("当前筛选下没有账号。");
    expect(idleFailed).toContain('<span class="banner-lib num">库内 prod — · dev 0</span>');
    expect(idleFailed).toContain('data-nav-count="all">—</span>');

    const dev = new FakeDb();
    dev.accounts.push({ id: "acct_dev", email: "dev@example.com", kind: "email" });
    dev.servers.push({ ...server({ id: "srv_dev", account_id: "acct_dev" }), destroyed_at: null });
    const env = envWith(new FakeDb(), dev);
    delete env.DB_PROD;
    const unbound = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), env)
    ).text();
    expect(unbound).toContain('<p class="notes" role="alert">prod 未绑定数据库');
    expect(unbound).toContain("dev@example.com");
    expect(unbound).toContain('id="filter-count" role="status" aria-live="polite" aria-atomic="true">部分环境读取失败</span>');
    expect(unbound).toContain('<span class="cloud-lib num" id="cloud-lib">库内 prod — · dev 1</span>');
    expect(unbound).not.toContain('id="cloud-lib" data-total');
  });

  it("两个环境都读取失败：不输出假的查询入口/分页，空态明确读取失败", async () => {
    const prod = new FakeDb();
    prod.failServers = true;
    const dev = new FakeDb();
    dev.failServers = true;
    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(prod, dev))
    ).text();
    expect(body).toContain('<p class="notes" role="alert">prod 读库失败：servers read failed dev 读库失败：servers read failed</p>');
    expect(body).toContain('<div class="empty" id="filter-empty" role="status"><span>读取失败，无法判断是否有账号。</span></div>');
    expect(body).not.toContain("当前筛选下没有账号。");
    expect(body).not.toContain('id="filter-search"');
    expect(body).not.toContain('class="toolbar-form"');
    expect(body).not.toContain("data-pagination");
    expect(body).toContain('<section class="banner warn" aria-label="问题概览">待处理 — 台<span class="sep">·</span>部分环境读取失败');
    expect(body).toContain('<span class="banner-lib num">库内 prod — · dev —</span>');
    expect(body).toContain('<span class="cloud-lib num" id="cloud-lib">库内 prod — · dev —</span>');
    expect(body).not.toContain('id="cloud-lib" data-total');
    expect(body).toContain('data-nav-count="all">—</span>');
    expect(body).toContain('data-nav-count="paid">—</span>');
    expect(body).toContain('data-nav-count="unpaid">—</span>');
  });

  it("无邮箱按 kind 回退：device 显示设备账户，未知 kind 显示未知账户", async () => {
    const db = new FakeDb();
    db.accounts.push(
      { id: "acct_dev", email: null, kind: "device" },
      { id: "acct_unknown", email: null, kind: "other" },
    );
    db.servers.push(
      { ...server({ id: "srv_dev", account_id: "acct_dev" }), destroyed_at: null },
      { ...server({ id: "srv_unknown", account_id: "acct_unknown" }), destroyed_at: null },
    );
    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db))
    ).text();
    expect(body).toContain('>设备账户</h3>');
    expect(body).toContain('>未知账户</h3>');
    expect(body).toContain('<code class="mono id">acct_dev</code>');
    expect(body).toContain('<code class="mono id">acct_unknown</code>');
  });
});

describe("B3 展开详情、节点/设备列表与健康入口结构", () => {
  it("节点详情默认 hidden；两行紧凑列表、排序、失败行、IPv6 与缺失回退、健康按钮属性", async () => {
    const db = new FakeDb();
    db.accounts.push({ id: "acct_1", email: "alice@example.com", kind: "email", balance_cents: 12345 });
    const far = Math.floor((Date.now() + 100 * DAY) / 1000);
    const soon = Math.floor((Date.now() + 3 * DAY + HOUR) / 1000);
    db.servers.push(
      {
        ...server({
          id: "srv_fail",
          name: "paris-1",
          account_id: "acct_1",
          state: "error",
          ip: "203.0.113.8",
          ipv6: null,
          node_port: 8443,
          control_port: 32101,
          plan: "s-1vcpu-1gb",
          region: "fra1",
          agent_version: "0.1.8",
          cert_not_after: far,
          last_seen_at: Date.now() - HOUR,
          failure_code: "boot_timeout",
          failure_stage: "wait_agent",
        }),
        destroyed_at: null,
      },
      {
        ...server({
          id: "srv_cert",
          name: "cert-warn",
          account_id: "acct_1",
          cert_not_after: soon,
        }),
        destroyed_at: null,
      },
      {
        ...server({
          id: "srv_ok",
          name: "tokyo-1",
          account_id: "acct_1",
          ipv6: "2001:db8::1",
          plan: "s-1vcpu-512mb-10gb",
          region: "sgp1",
          agent_version: "0.1.9",
          cert_not_after: far,
          last_seen_at: Date.now() - 12 * 60_000,
        }),
        destroyed_at: null,
      },
      {
        ...server({
          id: "srv_nohealth",
          name: "no-health",
          account_id: "acct_1",
          state: "booting",
          ip: null,
          ipv6: null,
          node_port: null,
          control_port: null,
          agent_version: null,
          cert_not_after: null,
          last_seen_at: null,
          plan: null,
          region: null,
        }),
        destroyed_at: null,
      },
      {
        ...server({
          id: "srv_v6",
          name: "v6-only",
          account_id: "acct_1",
          state: "booting",
          ip: null,
          ipv6: "2001:db8::2",
          node_port: 8443,
          control_port: null,
          plan: "s-1vcpu-2gb",
          region: "nyc1",
          agent_version: null,
          cert_not_after: null,
          last_seen_at: null,
        }),
        destroyed_at: null,
      },
    );

    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db))
    ).text();

    expect(body).toContain('<div id="account-detail-0" class="account-detail" hidden><ol class="node-list">');
    expect(body).toContain('<li class="node-item is-failed" data-node-key="prod:srv_fail" data-node-id="srv_fail" data-env="prod">');
    expect(body).toContain('<li class="node-item" data-node-key="prod:srv_ok" data-node-id="srv_ok" data-env="prod">');
    expect(body).not.toContain('class="node-table"');
    expect(body).not.toContain("<table");

    // 待处理节点优先：失败 > 证书 > 正常；正常节点按名称排序。
    const failAt = body.indexOf('data-node-key="prod:srv_fail"');
    const certAt = body.indexOf('data-node-key="prod:srv_cert"');
    const noHealthAt = body.indexOf('data-node-key="prod:srv_nohealth"');
    const okAt = body.indexOf('data-node-key="prod:srv_ok"');
    const v6At = body.indexOf('data-node-key="prod:srv_v6"');
    expect(failAt).toBeGreaterThan(-1);
    expect(failAt).toBeLessThan(certAt);
    expect(certAt).toBeLessThan(noHealthAt);
    expect(noHealthAt).toBeLessThan(okAt);
    expect(okAt).toBeLessThan(v6At);

    // 失败行：淡 danger 底 class、danger 状态 chip、失败原因与 failure_code/stage。
    expect(body).toContain('<span class="state-tag state-tag-danger">error</span>');
    expect(body).toContain('class="node-issue attention dangertext">失败</span>');
    expect(body).toContain('class="failnote">boot_timeout · wait_agent</span>');
    expect(body).toContain('<span class="plan" title="s-1vcpu-1gb">1 核 · 1 GB</span>');
    expect(body).toContain('<span class="region">法兰克福 1 (fra1)</span>');
    expect(body).toContain('agent <span class="text3">0.1.8</span>');
    expect(body).toContain('最后上报 <span class="text3">1 小时前</span>');

    // 证书临期：原因与元信息都是 warn 文案，不使用绿色 chip。
    expect(body).toContain('class="node-issue attention warntext">证书 3 天后到期</span>');
    expect(body).toContain('证书 <span class="warntext">');
    expect(body).toContain("剩余 3 天");

    // 健康节点：中性 state-tag；两行元信息；IPv6 结构保留。
    expect(body).toContain('<span class="node-name">tokyo-1</span><span class="state-tag">active</span>');
    expect(body).toContain('<span class="plan" title="s-1vcpu-512mb-10gb">1 核 · 512 MB</span>');
    expect(body).toContain('<span class="region">新加坡 1 (sgp1)</span>');
    expect(body).toContain(
      '<span class="node-address"><span class="addr-main"><span class="mono dim">203.0.113.7:8443</span></span><span class="addr-secondary mono">[2001:db8::1]:8443</span></span>',
    );
    expect(body).toContain('agent <span class="text3">0.1.9</span>');
    expect(body).toContain(
      '<button type="button" class="btn btn-text" data-health data-env="prod" data-server="srv_ok" data-url="https://203.0.113.7:32100/mcp" data-name="tokyo-1" aria-expanded="false" aria-label="查看 tokyo-1 的健康">查看健康</button>',
    );

    // 缺 IP/控制端口：按钮禁用并带 title；缺失字段回退 —，不显示 undefined/null。
    expect(body).toContain(
      'data-server="srv_nohealth" data-url="" data-name="no-health" aria-expanded="false" aria-label="查看 no-health 的健康" disabled title="没有 IP 或控制端口，连不上节点">查看健康</button>',
    );
    expect(body).toContain(
      'data-server="srv_v6" data-url="" data-name="v6-only" aria-expanded="false" aria-label="查看 v6-only 的健康" disabled title="没有 IP 或控制端口，连不上节点">查看健康</button>',
    );
    expect(body).toContain('<span class="mono dim">[2001:db8::2]:8443</span>');
    const noHealthEnd = body.indexOf("</li>", noHealthAt);
    const noHealth = body.slice(noHealthAt, noHealthEnd);
    expect(noHealth).toContain('<span class="missing">—</span>');
    expect(noHealth).toContain('agent <span class="missing">—</span>');
    expect(noHealth).toContain('证书 <span class="missing">未签发</span>');
    expect(noHealth).toContain('最后上报 <span class="missing">—</span>');
    expect(noHealth).not.toContain("undefined");
    expect(noHealth).not.toContain("null");

    // 金额保持两位小数；SSR 只输出按钮，不自动请求 /mcp。
    expect(body).toContain("$123.45");
    expect(body).not.toContain('role="region"');
    const called = vi.mocked(fetch).mock.calls.map(([input]) => String(input));
    expect(called.some((url) => url.includes("/mcp") || url.includes("203.0.113.7"))).toBe(false);
  });

  it("无节点详情：活动摘要相对+UTC、前 2 台 + details、状态/版本/撤销日期，且无设备 ID/哈希", async () => {
    const base = Date.now() - 2 * HOUR;
    const device = (overrides: Partial<FakeDevice> & { id: string; account_id: string }): FakeDevice => ({
      platform: "macos",
      app_version: "2.1.0",
      created_at: base - 30 * DAY,
      last_seen_at: base,
      revoked_at: null,
      last_refresh_used_at: base,
      last_refresh_created_at: base,
      secret_hash: "sha256-secret",
      ...overrides,
    });
    const db = new FakeDb();
    db.accounts.push(
      { id: "acct_idle", email: "idle@example.com", kind: "email", balance_cents: 0 },
      { id: "acct_two", email: "two@example.com", kind: "email", balance_cents: 0 },
    );
    db.devices.push(
      device({ id: "dev_a", account_id: "acct_idle" }),
      device({
        id: "dev_b",
        account_id: "acct_idle",
        platform: "windows",
        app_version: "unknown",
        created_at: base - 20 * DAY,
        last_seen_at: base - 6 * DAY,
        revoked_at: base - 2 * DAY,
        last_refresh_used_at: null,
        last_refresh_created_at: null,
      }),
      device({
        id: "dev_c",
        account_id: "acct_idle",
        platform: "ios",
        app_version: null,
        created_at: base - 10 * DAY,
        last_seen_at: base - DAY,
        last_refresh_used_at: base - DAY,
        last_refresh_created_at: base - DAY,
      }),
      device({ id: "dev_t1", account_id: "acct_two" }),
      device({
        id: "dev_t2",
        account_id: "acct_two",
        platform: "android",
        last_seen_at: base - 5 * HOUR,
        last_refresh_used_at: base - 5 * HOUR,
        last_refresh_created_at: base - 5 * HOUR,
      }),
    );

    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db))
    ).text();

    const idleStart = body.indexOf('data-account-key="prod:acct_idle"');
    const nextRow = body.indexOf('<li class="account-row"', idleStart + 1);
    const idleRow = body.slice(idleStart, nextRow === -1 ? undefined : nextRow);
    expect(idleRow).toContain(
      '<div id="account-detail-0" class="account-detail" hidden><h4 class="detail-title">设备信息</h4><div class="activity-summary">',
    );
    expect(idleRow).toContain('<span class="activity-k">最后 App 活动</span>');
    expect(idleRow).toContain('<span class="activity-v">2 小时前</span>');
    expect(idleRow).toContain(`<span class="activity-sub">${formatUtcDateTime(base)}</span>`);
    expect(idleRow).toContain('<span class="activity-k">设备数</span><span class="activity-v num">3 台</span>');
    expect(idleRow).toContain('<span class="activity-k">最近刷新</span>');
    expect(idleRow).toContain('<span class="activity-v">2 小时前</span>');

    // 前 2 台按活动时间倒序：macOS 2.1.0、iOS —；第 3 台 Windows 收进 details。
    const detailsAt = idleRow.indexOf('<details class="device-more">');
    expect(detailsAt).toBeGreaterThan(-1);
    const beforeDetails = idleRow.slice(0, detailsAt);
    expect(beforeDetails.match(/class="device-item"/g)).toHaveLength(2);
    expect(beforeDetails).toContain('<span class="device-platform">macOS</span><span class="mono dim">2.1.0</span><span class="state-tag">未撤销</span>');
    expect(beforeDetails).toContain('<span class="device-platform">iOS</span><span class="mono missing">—</span><span class="state-tag">未撤销</span>');
    expect(beforeDetails).not.toContain("Windows");
    expect(idleRow).toContain('<details class="device-more"><summary>还有 1 台设备</summary><ul class="device-list">');
    expect(idleRow).toContain(
      `<span class="device-platform">Windows</span><span class="mono text3" title="App 上报版本为 unknown">unknown</span><span class="state-tag">已撤销 · ${formatUtcDate(base - 2 * DAY)}</span>`,
    );
    expect(idleRow).toContain(`<span>创建 ${formatUtcDate(base - 30 * DAY)}</span>`);
    expect(idleRow).toContain(`<span title="${formatUtcDateTime(base)}">最后活动 2 小时前</span>`);
    expect(idleRow).toContain(`<span title="${formatUtcDateTime(base)}">最近刷新 2 小时前</span>`);

    // 不输出设备 ID、secret_hash 或其它敏感列。
    for (const secret of ["dev_a", "dev_b", "dev_c", "sha256-secret"]) {
      expect(body).not.toContain(secret);
    }
    // 2 台设备不渲染 details。
    const twoStart = body.indexOf('data-account-key="prod:acct_two"');
    const twoRow = body.slice(twoStart);
    expect(twoRow.match(/class="device-item"/g)).toHaveLength(2);
    expect(twoRow).not.toContain('class="device-more"');
    expect(body.match(/<details class="device-more">/g)).toHaveLength(1);
  });

  it("无设备显示「暂无设备记录」；设备读取失败显示「设备读取失败」，不伪装 0 台", async () => {
    const emptyDb = new FakeDb();
    emptyDb.accounts.push({ id: "acct_idle", email: "idle@example.com", kind: "email" });
    const emptyBody = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(emptyDb))
    ).text();
    expect(emptyBody).toContain('<span class="activity-k">设备数</span><span class="activity-v num">0 台</span>');
    expect(emptyBody).toContain('<p class="device-empty">暂无设备记录</p>');
    expect(emptyBody).not.toContain('class="device-more"');

    const failedDb = new FakeDb();
    failedDb.accounts.push({ id: "acct_idle", email: "idle@example.com", kind: "email" });
    failedDb.failDevices = true;
    const failedBody = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(failedDb))
    ).text();
    expect(failedBody).toContain("无在管节点 · 设备读取失败 · 最后 App 活动 —");
    expect(failedBody).toContain('<span class="activity-k">设备数</span><span class="activity-v missing">—</span>');
    expect(failedBody).toContain('<p class="device-empty">设备读取失败</p>');
    expect(failedBody).not.toContain("暂无设备记录");
    expect(failedBody).not.toContain(">0 台<");
    expect(failedBody).toContain('role="alert"');
  });

  it("详情转义与响应式/无横向滚动 CSS：窄屏换行、44px 触控、失败行淡 danger 底", async () => {
    const db = new FakeDb();
    db.accounts.push({ id: "acct_x", email: "x@example.com", kind: "email" });
    db.servers.push({
      ...server({ id: "srv_x", name: "<b>bad</b>", account_id: "acct_x" }),
      destroyed_at: null,
    });
    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db))
    ).text();
    expect(body).toContain("&lt;b&gt;bad&lt;/b&gt;");
    expect(body).not.toContain("<b>bad</b>");

    expect(body).toContain("[hidden]{display:none!important}");
    expect(body).toContain(
      ".sidebar{position:sticky;top:0;height:100vh;overflow-y:auto;background:var(--surface);border-right:1px solid var(--border);display:flex;flex-direction:column;padding:16px 8px 12px}",
    );
    expect(body).toContain(
      ".sidebar{position:fixed;top:0;left:0;bottom:0;z-index:50;width:280px;max-width:calc(100vw - 48px);height:100vh;transform:translateX(-100%);visibility:hidden;transition:transform 160ms ease, visibility 0s linear 160ms;border-right:1px solid var(--border-strong)}",
    );
    expect(body).toContain(
      ".sidebar.open{transform:none;visibility:visible;transition:transform 160ms ease, visibility 0s linear 0s}",
    );
    expect(body).toContain(".btn,.sidebar,.sidebar.open{transition:none}");
    expect(body).toContain(".account-detail[hidden]{display:none}");
    expect(body).toContain(
      ".node-line2,.device-line2{margin-top:2px;color:var(--text-3);font-size:12px;line-height:18px;overflow-wrap:anywhere;display:flex;flex-wrap:wrap;align-items:baseline;gap:2px 6px}",
    );
    expect(body).toContain(".node-line2 > *,.device-line2 > *{min-width:0;overflow-wrap:anywhere}");
    expect(body).toContain(".node-line1 .btn{margin-left:auto;flex:none}");
    expect(body).toContain(".addr-secondary{color:var(--text-3);overflow-wrap:anywhere}");
    expect(body).toContain(".node-item.is-failed{background:var(--surface-danger);margin:0 -16px;padding-left:16px;padding-right:16px}");
    expect(body).toContain(".device-list > .device-item:first-child{border-top:0}");
    expect(body).toContain(".detail-title{margin:10px 0 0;font-size:12px;line-height:16px;font-weight:600;color:var(--text-2)}");

    expect(body).toContain("@media (max-width:1023px)");
    expect(body).toContain(".account-detail{padding:0 14px 12px}");
    expect(body).toContain(".node-item.is-failed{margin:0 -14px;padding-left:14px;padding-right:14px}");
    expect(body).toContain("@media (max-width:767px)");
    expect(body).toContain(".device-more summary{min-height:44px}");
    expect(body).toContain(".activity-summary{grid-template-columns:1fr;gap:8px}");
    expect(body).toContain("*,*::before,*::after{box-sizing:border-box}");
    expect(body).not.toContain("box-shadow");
    expect(body).not.toContain("linear-gradient");
    expect(body.toLowerCase()).not.toContain("#f6537b");
  });
});

describe("POST /ticket", () => {
  it("签出 EdDSA 票，claims 正确、有效期一小时，并把 env 与 jti 记进审计", async () => {
    const db = new FakeDb();
    db.servers.push({ ...server({ id: "srv_alpha" }), account_id: "acct_1", destroyed_at: null });

    const before = Math.floor(Date.now() / 1000);
    const res = await worker.fetch(
      request("/ticket", { method: "POST", body: { env: "prod", server_id: "srv_alpha" }, jwt: await signAccessJwt() }),
      envWith(db),
    );
    expect(res.status).toBe(200);
    const body = (await res.json()) as { jwt: string; exp: number };

    const [headerPart, payloadPart, signaturePart] = body.jwt.split(".");
    expect(decodePart<{ alg: string }>(headerPart)).toMatchObject({ alg: "EdDSA", typ: "JWT" });

    const claims = decodePart<{ server_id: string; jti: string; exp: number }>(payloadPart);
    expect(claims.server_id).toBe("srv_alpha");
    expect(typeof claims.jti).toBe("string");
    expect(claims.jti.length).toBeGreaterThan(8);
    expect(claims.exp).toBeGreaterThanOrEqual(before + 3600);
    expect(claims.exp).toBeLessThanOrEqual(before + 3600 + 5);
    expect(Object.keys(claims).sort()).toEqual(["exp", "jti", "server_id"]);

    const signature = Uint8Array.from(atob(signaturePart.replace(/-/g, "+").replace(/_/g, "/")), (c) =>
      c.charCodeAt(0),
    );
    const valid = await crypto.subtle.verify(
      { name: "Ed25519" },
      opsPublicKey,
      signature,
      encoder.encode(`${headerPart}.${payloadPart}`),
    );
    expect(valid).toBe(true);

    // 审计记 env、jti 与操作者；JWT 绝不落库。
    expect(db.audit).toHaveLength(1);
    expect(db.audit[0]).toMatchObject({
      account_id: "acct_1",
      server_id: "srv_alpha",
      action: "ops.ticket.issued",
      detail: { env: "prod", jti: claims.jti, actor: EMAIL },
    });
    expect(JSON.stringify(db.audit)).not.toContain(body.jwt);
  });

  it("审计的操作者是验过的 Access 邮箱，且不含票的任何一段", async () => {
    const db = new FakeDb();
    db.servers.push({ ...server({ id: "srv_alpha" }), account_id: "acct_1", destroyed_at: null });
    const jwt = await signAccessJwt({ email: "oncall@example.com" });

    const res = await worker.fetch(
      request("/ticket", { method: "POST", body: { env: "prod", server_id: "srv_alpha" }, jwt }),
      envWith(db),
    );
    expect(res.status).toBe(200);
    const body = (await res.json()) as { jwt: string };

    // actor 来自验签后的 claims，不是请求头里的自称。
    expect(db.audit).toHaveLength(1);
    expect(db.audit[0].detail).toMatchObject({ actor: "oncall@example.com" });

    // 头、载荷、签名三段都不进审计。
    const stored = JSON.stringify(db.audit);
    for (const part of body.jwt.split(".")) expect(stored).not.toContain(part);
  });

  it("伪造的 Actor 头无效：审计里的 actor 只认验签后的邮箱", async () => {
    const db = new FakeDb();
    db.servers.push({ ...server({ id: "srv_alpha" }), account_id: "acct_1", destroyed_at: null });

    const res = await worker.fetch(
      request("/ticket", {
        method: "POST",
        body: { env: "prod", server_id: "srv_alpha" },
        jwt: await signAccessJwt(),
        // 客户端可以随便带这类自称头；它们不是身份来源。
        headers: {
          "x-actor": "someone@evil.example",
          "x-authenticated-user-email": "someone@evil.example",
        },
      }),
      envWith(db),
    );
    expect(res.status).toBe(200);

    expect(db.audit).toHaveLength(1);
    expect(db.audit[0].detail).toMatchObject({ actor: EMAIL });
    expect(JSON.stringify(db.audit)).not.toContain("evil.example");
  });

  it("已销毁的节点拒绝签票，也不写审计", async () => {
    const db = new FakeDb();
    db.servers.push({ ...server({ id: "srv_gone" }), account_id: "acct_1", destroyed_at: Date.now() });

    const res = await worker.fetch(
      request("/ticket", { method: "POST", body: { env: "prod", server_id: "srv_gone" }, jwt: await signAccessJwt() }),
      envWith(db),
    );

    expect(res.status).toBe(404);
    expect(db.audit).toHaveLength(0);
  });

  it("没配运维签名密钥：页面照常渲染，签票回 503 且不回显任何密钥材料", async () => {
    const db = new FakeDb();
    db.servers.push({ ...server({ id: "srv_alpha" }), account_id: "acct_1", destroyed_at: null });
    const env = envWith(db);
    delete env.OPS_TOKEN_SIGNING_JWK;

    const page = await worker.fetch(request("/", { jwt: await signAccessJwt() }), env);
    expect(page.status).toBe(200);
    expect(await page.text()).toContain("全部账号");

    const res = await worker.fetch(
      request("/ticket", { method: "POST", body: { env: "prod", server_id: "srv_alpha" }, jwt: await signAccessJwt() }),
      env,
    );
    expect(res.status).toBe(503);
    const body = await res.text();
    expect(body).toContain("signing_key_missing");

    const secret = (JSON.parse(opsPrivateJwk) as JsonWebKey).d!;
    expect(body).not.toContain(secret);
    expect(body).not.toContain('"d"');
    expect(db.audit).toHaveLength(0);
  });

  it("签名密钥配坏：对外只回固定 code，响应与日志都不带密钥正文", async () => {
    const db = new FakeDb();
    db.servers.push({ ...server({ id: "srv_alpha" }), account_id: "acct_1", destroyed_at: null });
    const canary = "SECRET-LEAK-CANARY";
    // 故意缺右花括号：JSON.parse 抛的 SyntaxError 在部分 V8 版本里会把输入片段带进 message，
    // 这里放的 canary 就是用来证明那段正文不会被回显。
    const env = {
      ...envWith(db),
      OPS_TOKEN_SIGNING_JWK: `{"kty":"OKP","crv":"Ed25519","d":"${canary}",`,
    };
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      const res = await worker.fetch(
        request("/ticket", { method: "POST", body: { env: "prod", server_id: "srv_alpha" }, jwt: await signAccessJwt() }),
        env,
      );

      expect(res.status).toBe(500);
      const body = await res.text();
      // 响应体必须是固定的两个字段——多一个字符的错误正文都算回显。
      expect(JSON.parse(body)).toEqual({ error: "签票失败", code: "sign_failed" });
      expect(body).not.toContain(canary);
      expect(db.audit).toHaveLength(0);

      const logged = warn.mock.calls.map(([line]) => String(line)).join("\n");
      expect(logged).not.toContain(canary);
      expect(logged).toContain("ops_ticket_sign_failed");
    } finally {
      warn.mockRestore();
    }
  });

  it("env 不是 prod/dev 时拒绝，不读库", async () => {
    const db = new FakeDb();
    const res = await worker.fetch(
      request("/ticket", { method: "POST", body: { env: "staging", server_id: "srv_alpha" }, jwt: await signAccessJwt() }),
      envWith(db),
    );

    expect(res.status).toBe(400);
    expect(db.audit).toHaveLength(0);
  });

  it("没有 Access JWT 时 401，签票接口同样受门禁保护", async () => {
    const db = new FakeDb();
    const res = await worker.fetch(
      request("/ticket", { method: "POST", body: { env: "prod", server_id: "srv_alpha" } }),
      envWith(db),
    );

    expect(res.status).toBe(401);
  });
});
