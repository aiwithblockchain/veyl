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

/** 只实现这个 worker 会发的那几条语句；遇到别的语句直接抛，避免测试悄悄走错分支。 */
class FakeDb {
  servers: Array<ServerRow & { account_id: string | null; destroyed_at: number | null }> = [];
  accounts: FakeAccount[] = [];
  audit: AuditRow[] = [];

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

describe("第一屏", () => {
  it("缺失值渲染成中性色，且数据库里的字符串全部转义", async () => {
    const db = new FakeDb();
    db.servers.push({
      ...server({ name: "<script>alert(1)</script>", id: "srv_<b>", state: "active" }),
      account_id: "acct_1",
      destroyed_at: null,
      agent_version: null,
      cert_not_after: null,
      last_seen_at: null,
    });

    const res = await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db, new FakeDb()));
    expect(res.status).toBe(200);
    const body = await res.text();

    // 面板要直连 https://<IP>:32100/mcp，CSP 必须放行该端口的跨源 https，
    // 否则 fetch 在 CORS 之前就被拦掉。
    expect(res.headers.get("content-security-policy")).toContain(
      "connect-src 'self' https://*:32100",
    );

    expect(body).toContain("&lt;script&gt;alert(1)&lt;/script&gt;");
    expect(body).not.toContain("<script>alert(1)</script>");
    expect(body).toContain("srv_&lt;b&gt;");
    expect(body).not.toContain("srv_<b>");

    // 缺失值：未签发 / — ，并且用 --text-missing 那一档，不借用状态色。
    expect(body).toContain(">未签发<");
    expect(body).toMatch(/class="num missing">—</);
    expect(body).toContain('class="mono missing">—<');
    expect(body).not.toMatch(/class="[^"]*(warntext|dangertext)[^"]*">未签发/);
  });

  it("证书到期列带剩余天数：729 天 / 临近 / 不足一天算已到期", async () => {
    const db = new FakeDb();
    const base = { account_id: "acct_1", destroyed_at: null };
    // 多给一小时余量，避免「刚好 N 天」被秒级取整吃掉一天。
    const at = (offsetMs: number) => Math.floor((Date.now() + offsetMs) / 1000);
    db.servers.push(
      { ...server({ id: "srv_far", name: "A-far", cert_not_after: at(729 * DAY + HOUR) }), ...base },
      { ...server({ id: "srv_soon", name: "B-soon", cert_not_after: at(3 * DAY + HOUR) }), ...base },
      { ...server({ id: "srv_zero", name: "C-zero", cert_not_after: at(12 * HOUR) }), ...base },
      { ...server({ id: "srv_expired", name: "D-expired", cert_not_after: at(-DAY) }), ...base },
    );

    const res = await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db, new FakeDb()));
    const body = await res.text();

    // 远期：日期 + 间隔号 + 剩余天数，文字保持 --text-3（dim）。
    expect(body).toMatch(/class="num text3">\d{4}-\d{2}-\d{2} · 剩余 729 天</);
    // 7 天内：天数与日期一起用 warn。
    expect(body).toMatch(/class="num text3 warntext">\d{4}-\d{2}-\d{2} · 剩余 3 天</);
    // 0 天与负数都显示「已到期」，用 danger。带 < 才是渲染出来的单元格——
    // 页面里还嵌着客户端脚本，「已到期」三个字在源码里也有一份。
    expect(body.match(/已到期</g)).toHaveLength(2);
    expect(body).toMatch(/class="num text3 dangertext">\d{4}-\d{2}-\d{2} · 已到期</);
  });

  it("证书进入 30 天续期窗口：只加文案提示，不计入待处理", async () => {
    const db = new FakeDb();
    const base = { account_id: "acct_1", destroyed_at: null };
    const at = (offsetMs: number) => Math.floor((Date.now() + offsetMs) / 1000);
    db.servers.push({
      ...server({ id: "srv_renew", name: "A-renew", cert_not_after: at(20 * DAY + HOUR) }),
      ...base,
    });

    const res = await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db, new FakeDb()));
    const body = await res.text();

    expect(body).toMatch(/class="num text3">\d{4}-\d{2}-\d{2} · 剩余 20 天 · 续期窗口</);
    // 纯展示：不染色、不计数，横幅仍说 0 台。
    expect(body).not.toMatch(/class="num text3 (warn|danger)text">[^<]*续期窗口/);
    expect(body).toContain("待处理 0 台");
  });

  it("云服务商已删除：状态列替代 active、只贡献 gone 一条、排在 active 之前", async () => {
    const db = new FakeDb();
    const base = { account_id: "acct_1", destroyed_at: null };
    db.servers.push(
      // state 仍是 active、30 小时没上报，但 provider_gone_at 非空：
      // 不该显示 active，也不该再算一条失联（否则一台机器进两栏）。
      {
        ...server({
          id: "srv_gone",
          name: "A-gone",
          state: "active",
          provider_gone_at: Date.now() - 2 * HOUR,
          last_seen_at: Date.now() - 30 * HOUR,
        }),
        ...base,
      },
      { ...server({ id: "srv_ok", name: "B-ok" }), ...base },
    );

    const res = await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db, new FakeDb()));
    const body = await res.text();

    expect(body).toContain('chip-danger">云服务商已删除<');
    // 只有那台健康节点还带 active chip。
    expect(body.match(/chip-ok">active</g)).toHaveLength(1);
    expect(body).toContain("待处理 1 台");
    expect(body).toContain("云服务商已删除 1");
    expect(body).not.toContain("失联 1");
    expect(body.indexOf("A-gone")).toBeLessThan(body.indexOf("B-ok"));
  });

  it("建机中的节点不进待处理：只有 active 缺版本才算", async () => {
    const db = new FakeDb();
    const base = { account_id: "acct_1", destroyed_at: null };
    db.servers.push(
      // 建机中：没版本、30 小时没上报，但既不该进横幅，也不该染 alert 色。
      {
        ...server({
          id: "srv_building",
          name: "A-building",
          state: "booting",
          agent_version: null,
          cert_not_after: null,
          last_seen_at: Date.now() - 30 * HOUR,
        }),
        ...base,
      },
      { ...server({ id: "srv_live", name: "B-live", state: "active", agent_version: null }), ...base },
    );

    const res = await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db, new FakeDb()));
    const body = await res.text();

    expect(body).toContain("A-building");
    expect(body).toContain('chip-neutral">booting');
    expect(body).toContain("待处理 1 台");
    expect(body).toContain("无版本 1");
    expect(body).not.toContain("失联 1");
    // 样式表里本来就有 .warntext，这里断言的是没有任何单元格用上它。
    expect(body).not.toMatch(/<td[^>]*class="[^"]*warntext/);

    // 有问题的 active 行排在建机中的行前面，即使名字排序相反。
    expect(body.indexOf("B-live")).toBeLessThan(body.indexOf("A-building"));
  });

  it("横幅常驻库内台数：按环境分开，并带对账按钮", async () => {
    const prod = new FakeDb();
    const dev = new FakeDb();
    const base = { account_id: "acct_1", destroyed_at: null };
    prod.servers.push({ ...server({ id: "srv_p1", name: "P1" }), ...base });
    dev.servers.push({ ...server({ id: "srv_d1", name: "D1" }), ...base });
    dev.servers.push({ ...server({ id: "srv_d2", name: "D2" }), ...base });

    const res = await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(prod, dev));
    const body = await res.text();

    expect(body).toContain("库内 prod 1 · dev 2");
    expect(body).toContain('data-total="3"');
    expect(body).toContain("核对云上");
  });

  it("未配置 DO token：两个云上路由都回 not_configured", async () => {
    const db = new FakeDb();
    for (const path of ["/cloud/count", "/cloud/diff"]) {
      const res = await worker.fetch(request(path, { jwt: await signAccessJwt() }), envWith(db));
      expect(res.status).toBe(503);
      expect(((await res.json()) as { code: string }).code).toBe("not_configured");
    }
  });

  it("需要处理的排最上面：failed > 证书 > 失联 > 无版本 > 正常", async () => {
    const db = new FakeDb();
    const base = { account_id: "acct_1", destroyed_at: null };
    const far = Math.floor((Date.now() + 100 * DAY) / 1000);
    const soon = Math.floor((Date.now() + 3 * DAY) / 1000);
    const recent = Date.now() - HOUR;

    db.servers.push(
      { ...server({ id: "srv_5", name: "E-healthy" }), ...base },
      { ...server({ id: "srv_4", name: "D-no-version", agent_version: null, cert_not_after: far }), ...base },
      { ...server({ id: "srv_3", name: "C-stale", last_seen_at: Date.now() - 30 * HOUR, cert_not_after: far }), ...base },
      { ...server({ id: "srv_2", name: "B-cert", cert_not_after: soon }), ...base },
      { ...server({ id: "srv_1", name: "A-failed", state: "error", cert_not_after: far }), ...base },
    );

    const res = await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db, new FakeDb()));
    const body = await res.text();

    const order = ["A-failed", "B-cert", "C-stale", "D-no-version", "E-healthy"].map((name) =>
      body.indexOf(name),
    );
    expect(order.every((index) => index >= 0)).toBe(true);
    expect(order).toEqual([...order].sort((a, b) => a - b));

    expect(body).toContain("待处理 4 台");
    expect(body).toContain("失败 1");
    expect(body).toContain("证书 1");
    expect(body).toContain("失联 1");
    expect(body).toContain("无版本 1");
    // 失败行是唯一整行变色的地方。
    expect(body).toContain('class="node-row is-failed"');
  });
});

describe("账号总览：账号卡按账号分组", () => {
  it("同一账号多台聚合成一张账号卡，显示邮箱/账号 ID/节点数/余额", async () => {
    const db = new FakeDb();
    db.accounts.push({ id: "acct_1", email: "buyer@example.com", kind: "email", balance_cents: 300 });
    db.servers.push(
      { ...server({ id: "srv_b", name: "B-two" }), destroyed_at: null },
      { ...server({ id: "srv_a", name: "A-one" }), destroyed_at: null },
    );

    const res = await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db));
    const body = await res.text();

    expect(body.match(/class="account-card"/g)).toHaveLength(1);
    expect(body).toContain('<h2 id="account-title-0">buyer@example.com</h2>');
    expect(body).toContain('<code class="mono id">acct_1</code>');
    expect(body).toContain('data-copy="acct_1"');
    expect(body).toContain('<span class="chip chip-ok">active</span>');
    expect(body).toContain("2 台节点");
    expect(body).toContain("$3.00");
    expect(body.indexOf("A-one")).toBeLessThan(body.indexOf("B-two"));
  });

  it("不同账号分开成卡，正常账号按邮箱稳定排序", async () => {
    const db = new FakeDb();
    db.accounts.push(
      { id: "acct_b", email: "b@example.com", kind: "email" },
      { id: "acct_a", email: "a@example.com", kind: "email" },
    );
    db.servers.push(
      { ...server({ id: "srv_b", name: "B", account_id: "acct_b" }), destroyed_at: null },
      { ...server({ id: "srv_a", name: "A", account_id: "acct_a" }), destroyed_at: null },
    );

    const res = await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db));
    const body = await res.text();

    expect(body.match(/class="account-card"/g)).toHaveLength(2);
    expect(body.match(/<span>1 台节点<\/span>/g)).toHaveLength(2);
    expect(body.indexOf("a@example.com")).toBeLessThan(body.indexOf("b@example.com"));
  });

  it("prod 与 dev 不混卡：同一账号各自成卡", async () => {
    const prod = new FakeDb();
    const dev = new FakeDb();
    prod.accounts.push({ id: "acct_1", email: "same@example.com", kind: "email" });
    dev.accounts.push({ id: "acct_1", email: "same@example.com", kind: "email" });
    prod.servers.push({ ...server({ id: "srv_p", name: "P-one" }), destroyed_at: null });
    dev.servers.push({ ...server({ id: "srv_d", name: "D-one" }), destroyed_at: null });

    const res = await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(prod, dev));
    const body = await res.text();

    expect(body.match(/class="account-card"/g)).toHaveLength(2);
    expect(body.match(/<h2 id="account-title-\d+">same@example\.com<\/h2>/g)).toHaveLength(2);
    expect(body.match(/<caption class="sr-only">same@example\.com 的节点<\/caption>/g)).toHaveLength(2);
    expect(body.match(/<span>1 台节点<\/span>/g)).toHaveLength(2);
    expect(body).toContain('data-account-key="prod:acct_1"');
    expect(body).toContain('data-account-key="dev:acct_1"');
    expect(body.indexOf("P-one")).toBeLessThan(body.indexOf("D-one"));
  });

  it("问题账号优先：有需要处理节点的账号排在健康账号前，按最高严重度降序", async () => {
    const db = new FakeDb();
    db.accounts.push(
      { id: "acct_ok", email: "aaa@example.com", kind: "email" },
      { id: "acct_bad", email: "zzz@example.com", kind: "email" },
      { id: "acct_cert", email: "mmm@example.com", kind: "email" },
    );
    const far = Math.floor((Date.now() + 100 * DAY) / 1000);
    const soon = Math.floor((Date.now() + 3 * DAY) / 1000);
    db.servers.push(
      { ...server({ id: "srv_ok", name: "A-ok", account_id: "acct_ok", cert_not_after: far }), destroyed_at: null },
      { ...server({ id: "srv_cert", name: "B-cert", account_id: "acct_cert", cert_not_after: soon }), destroyed_at: null },
      { ...server({ id: "srv_bad", name: "C-bad", account_id: "acct_bad", state: "error", cert_not_after: far }), destroyed_at: null },
    );

    const res = await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db));
    const body = await res.text();

    expect(body.indexOf("zzz@example.com")).toBeLessThan(body.indexOf("mmm@example.com"));
    expect(body.indexOf("mmm@example.com")).toBeLessThan(body.indexOf("aaa@example.com"));
    expect(body).toContain("1 台待处理（失败）");
    expect(body).toContain("1 台待处理（证书）");
  });

  it("无邮箱按 kind 回退：device 显示设备账户，账号行缺失显示未知账户并保留账号 ID", async () => {
    const db = new FakeDb();
    db.accounts.push({ id: "acct_dev", email: null, kind: "device" });
    db.servers.push(
      { ...server({ id: "srv_dev", name: "A-dev", account_id: "acct_dev" }), destroyed_at: null },
      { ...server({ id: "srv_ghost", name: "B-ghost", account_id: "acct_ghost" }), destroyed_at: null },
      { ...server({ id: "srv_none", name: "C-none", account_id: null }), destroyed_at: null },
    );

    const res = await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db));
    const body = await res.text();

    expect(body.match(/class="account-card"/g)).toHaveLength(3);
    expect(body).toMatch(/<h2 id="account-title-\d+">设备账户<\/h2>/);
    expect(body).toContain('<code class="mono id">acct_dev</code>');
    expect(body.match(/<h2 id="account-title-\d+">未知账户<\/h2>/g)).toHaveLength(2);
    expect(body).toContain('<code class="mono id">acct_ghost</code>');
    expect(body).toContain('<span class="mono missing">—</span>');
  });

  it("账号邮箱、账号 ID 与复制按钮属性都做 HTML 转义", async () => {
    const db = new FakeDb();
    db.accounts.push({ id: "acct_<b>", email: "<img src=x onerror=1>@example.com", kind: "email" });
    db.servers.push({ ...server({ id: "srv_x", name: "X", account_id: "acct_<b>" }), destroyed_at: null });

    const res = await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db));
    const body = await res.text();

    expect(body).toContain("&lt;img src=x onerror=1&gt;@example.com");
    expect(body).not.toContain("<img src=x onerror=1>");
    expect(body).toContain("acct_&lt;b&gt;");
    expect(body).not.toContain("acct_<b>");
    expect(body).toContain('data-copy="acct_&lt;b&gt;"');
    expect(body).toContain(
      '<caption class="sr-only">&lt;img src=x onerror=1&gt;@example.com 的节点</caption>',
    );
  });

  it("账号卡内桌面表 8 列，caption/aria 指向账号标题，健康按钮 data 属性保持不变", async () => {
    const db = new FakeDb();
    db.accounts.push({ id: "acct_1", email: "buyer@example.com", kind: "email" });
    db.servers.push({ ...server({ id: "srv_health", name: "H" }), destroyed_at: null });

    const res = await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db));
    const body = await res.text();

    expect(body).toContain('<section id="accounts"');
    expect(body).toContain('<table class="node-table">');
    expect(body.match(/<th scope="col">/g)).toHaveLength(8);
    expect(body).toContain('aria-labelledby="account-title-0"');
    expect(body).toContain('<h2 id="account-title-0">buyer@example.com</h2>');
    expect(body).toContain('<caption class="sr-only">buyer@example.com 的节点</caption>');
    expect(body).toContain(
      'data-health data-env="prod" data-server="srv_health" data-url="https://203.0.113.7:32100/mcp"',
    );
    expect(body).toContain('data-name="H" aria-expanded="false" aria-label="查看 H 的健康"');
    expect(body).toContain("查看健康");
    expect(body).not.toContain('<table id="servers">');
  });

  it("工具条：环境分段按钮带计数与 aria-pressed，仅看待处理默认关闭，账号卡带 data-attention", async () => {
    const prod = new FakeDb();
    const dev = new FakeDb();
    prod.accounts.push(
      { id: "acct_pending", email: "pending@example.com", kind: "email" },
      { id: "acct_ok", email: "ok@example.com", kind: "email" },
    );
    dev.accounts.push({ id: "acct_dev", email: "dev@example.com", kind: "email" });
    // active 缺版本算待处理；其余节点健康。
    prod.servers.push(
      {
        ...server({ id: "srv_attention", name: "Attention", account_id: "acct_pending", agent_version: null }),
        destroyed_at: null,
      },
      { ...server({ id: "srv_ok", name: "OK", account_id: "acct_ok" }), destroyed_at: null },
    );
    dev.servers.push({ ...server({ id: "srv_dev", name: "Dev", account_id: "acct_dev" }), destroyed_at: null });

    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(prod, dev))
    ).text();

    expect(body).toContain('<section class="account-toolbar" aria-label="账号总览筛选">');
    expect(body).toContain(
      '<button type="button" class="seg-btn" id="filter-all" data-filter-env="all" aria-pressed="true">全部<span class="seg-count num">3</span></button>',
    );
    expect(body).toContain(
      '<button type="button" class="seg-btn" id="filter-prod" data-filter-env="prod" aria-pressed="false">prod<span class="seg-count num">2</span></button>',
    );
    expect(body).toContain(
      '<button type="button" class="seg-btn" id="filter-dev" data-filter-env="dev" aria-pressed="false">dev<span class="seg-count num">1</span></button>',
    );
    expect(body).toContain('<label class="filter-attention"><input type="checkbox" id="filter-attention"> 仅看待处理</label>');
    expect(body).toContain('<span class="filter-count num" id="filter-count" aria-live="polite">显示 3 / 3 个账号</span>');
    expect(body).toContain("顶部统计为渲染时全量");
    expect(body).toContain('id="filter-empty" hidden>当前筛选下没有账号。<button');
    expect(body).toContain('id="filter-clear">清除筛选</button>');

    // 全局统计仍是全量，工具条位于横幅与账号列表之间。
    expect(body).toContain("待处理 1 台");
    expect(body).toContain('id="cloud-lib" data-total="3"');
    expect(body.indexOf('<section class="account-toolbar"')).toBeGreaterThan(
      body.indexOf('id="cloud-list"'),
    );
    expect(body.indexOf('<section class="account-toolbar"')).toBeLessThan(
      body.indexOf('<section id="accounts"'),
    );

    expect(body.match(/data-attention="1"/g)).toHaveLength(1);
    expect(body.match(/data-attention="0"/g)).toHaveLength(2);
  });
});

describe("账号总览：余额、状态、档位地区与地址", () => {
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

  it("账号状态：disabled 用中性 chip，已合并显示「已合并」并标明并入账号", async () => {
    const db = new FakeDb();
    db.accounts.push(
      { id: "acct_dis", email: "dis@example.com", kind: "email", status: "disabled" },
      {
        id: "acct_merged",
        email: "old@example.com",
        kind: "device",
        status: "disabled",
        merged_into: "acct_target",
      },
    );
    db.servers.push(
      { ...server({ id: "srv_dis", name: "DIS", account_id: "acct_dis" }), destroyed_at: null },
      { ...server({ id: "srv_merged", name: "OLD", account_id: "acct_merged" }), destroyed_at: null },
    );

    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db))
    ).text();

    expect(body).toContain('class="chip chip-neutral">disabled</span>');
    expect(body).toContain('title="并入 acct_target">已合并</span>');
  });

  it("档位与地区映射：三档可读名、未命中回退原始 slug、地区中文名 (slug)", async () => {
    expect(formatPlan("s-1vcpu-512mb-10gb")).toEqual({ text: "1 核 · 512 MB", known: true, missing: false });
    expect(formatPlan("s-1vcpu-1gb")).toEqual({ text: "1 核 · 1 GB", known: true, missing: false });
    expect(formatPlan("s-1vcpu-2gb")).toEqual({ text: "1 核 · 2 GB", known: true, missing: false });
    expect(formatPlan("s-2vcpu-4gb")).toEqual({ text: "s-2vcpu-4gb", known: false, missing: false });
    expect(formatPlan(null)).toEqual({ text: "—", known: false, missing: true });
    expect(formatRegion("sgp1")).toEqual({ text: "新加坡 1 (sgp1)", known: true, missing: false });
    expect(formatRegion("xyz9")).toEqual({ text: "xyz9", known: false, missing: false });
    expect(formatRegion("")).toEqual({ text: "—", known: false, missing: true });

    const db = new FakeDb();
    db.accounts.push({ id: "acct_1", email: "buyer@example.com", kind: "email" });
    db.servers.push(
      {
        ...server({
          id: "srv_known",
          name: "Known",
          plan: "s-1vcpu-1gb",
          region: "sgp1",
        }),
        destroyed_at: null,
      },
      {
        ...server({
          id: "srv_unknown",
          name: "Unknown",
          plan: "s-2vcpu-4gb",
          region: "xyz9",
        }),
        destroyed_at: null,
      },
    );

    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db))
    ).text();

    expect(body).toContain('<span class="plan" title="s-1vcpu-1gb">1 核 · 1 GB</span>');
    expect(body).toContain('<span class="region">新加坡 1 (sgp1)</span>');
    expect(body).toContain('<span class="mono plan-raw">s-2vcpu-4gb</span>');
    expect(body).toContain('<span class="mono">xyz9</span>');
  });

  it("节点服务地址用 node_port，IPv6-only 回退方括号格式，健康端点仍要 IPv4", async () => {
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

    const db = new FakeDb();
    db.accounts.push({ id: "acct_1", email: "buyer@example.com", kind: "email" });
    db.servers.push(
      {
        ...server({
          id: "srv_v4",
          name: "V4",
          ip: "  203.0.113.7  ",
          ipv6: "2001:db8::1",
          node_port: 8443,
          control_port: 32100,
        }),
        destroyed_at: null,
      },
      {
        ...server({
          id: "srv_v6",
          name: "V6",
          ip: null,
          ipv6: "2001:db8::2",
          node_port: 9443,
          control_port: 32100,
        }),
        destroyed_at: null,
      },
    );

    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db))
    ).text();

    expect(body).toContain(
      '<td data-label="节点服务地址" class="mono dim cell-address"><div class="addr-main"><span>203.0.113.7:8443</span><div class="addr-secondary mono">[2001:db8::1]:8443</div></div></td>',
    );
    expect(body).toContain(
      '<td data-label="节点服务地址" class="mono dim cell-address"><div class="addr-main"><span>[2001:db8::2]:9443</span></div></td>',
    );
    expect(body).toContain('data-url="https://203.0.113.7:32100/mcp"');
    expect(body).toContain('disabled title="没有 IP 或控制端口，连不上节点"');

    // 窄屏卡片的地址单元格只有一个直接包裹元素，IPv6 次级行必须在包裹内。
    const cells = [...body.matchAll(/<td data-label="节点服务地址"[^>]*>([\s\S]*?)<\/td>/g)].map(
      (match) => match[1],
    );
    expect(cells).toHaveLength(2);
    for (const cell of cells) {
      expect(cell.startsWith('<div class="addr-main">')).toBe(true);
      expect(cell.endsWith("</div>")).toBe(true);
    }
    expect(cells[0]).toContain(
      '<div class="addr-main"><span>203.0.113.7:8443</span><div class="addr-secondary mono">[2001:db8::1]:8443</div></div>',
    );
  });

  it("无在管节点账号区默认收起，只列 active 且未合并的无节点账号", async () => {
    const db = new FakeDb();
    db.accounts.push(
      { id: "acct_live", email: "live@example.com", kind: "email", balance_cents: 100 },
      { id: "acct_idle", email: "idle@example.com", kind: "email", balance_cents: 12345 },
      { id: "acct_merged", email: "merged@example.com", kind: "email", status: "active", merged_into: "acct_live" },
      { id: "acct_disabled", email: "disabled@example.com", kind: "email", status: "disabled" },
      { id: "acct_old", email: null, kind: "device", balance_cents: 5 },
    );
    db.servers.push(
      { ...server({ id: "srv_live", name: "Live", account_id: "acct_live" }), destroyed_at: null },
      { ...server({ id: "srv_destroyed", name: "Gone", account_id: "acct_old" }), destroyed_at: Date.now() },
    );

    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db))
    ).text();

    expect(body).toContain('<details class="idle-accounts">');
    expect(body).toContain("<summary>无在管节点账号 2 个</summary>");
    expect(body).not.toContain('<details class="idle-accounts" open');
    expect(body).toContain('<span class="idle-title">idle@example.com</span>');
    expect(body).toContain('<span class="idle-title">设备账户</span>');
    expect(body).toContain("余额 $123.45");
    expect(body).toContain("余额 $0.05");
    expect(body).not.toContain("merged@example.com");
    expect(body).not.toContain("disabled@example.com");
    expect(body.match(/class="idle-row"/g)).toHaveLength(2);
    // 有节点账号只在主列表，不再进入无节点区。
    expect(body).toContain("live@example.com");
    expect(body).not.toContain('<span class="idle-title">live@example.com</span>');
  });

  it("空态保留说明，不渲染假账号卡", async () => {
    const db = new FakeDb();
    const body = await (
      await worker.fetch(request("/", { jwt: await signAccessJwt() }), envWith(db))
    ).text();

    expect(body).toContain("还没有在管节点。");
    expect(body.match(/class="account-card"/g)).toBeNull();
    expect(body).toContain('全部<span class="seg-count num">0</span>');
    expect(body).toContain('<span class="filter-count num" id="filter-count" aria-live="polite">显示 0 / 0 个账号</span>');
    expect(body).toContain('id="filter-empty" hidden');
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
    expect(await page.text()).toContain("alpha");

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
