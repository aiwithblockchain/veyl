// admin.dessage.org 的访问门禁：身份完全交给 Cloudflare Access，Worker 只验 Access 下发的 JWT。
// 不认 Cf-Access-Authenticated-User-Email 这类可被客户端伪造的头。
//
// 第一屏是体检表，不是仪表盘：同时读 prod 与 dev 的 servers，服务端直出 HTML。
// 唯一会改状态的动作是「签只读票」——它只签一张读票并写一条审计，不碰节点。

import type { D1Database } from "@cloudflare/workers-types";

import {
  groupServersByAccount,
  issuesOf,
  renderPage,
  type EnvName,
  type IdleAccount,
  type LabelledIdleAccount,
  type LabelledServer,
  type ServerRow,
} from "./render";
import {
  buildAdminViewModel,
  fundingFromFlag,
  highestIssue,
  parseViewQuery,
  PAID_SQL,
  type AdminViewModel,
  type DeviceRow,
  type Funding,
  type IdleAccountInput,
  type NodeAccountInput,
  type ViewQuery,
} from "./views";
import { countDroplets, diffDroplets, listDroplets, type KnownServer } from "./cloud";
import { signOpsTicket } from "./ticket";

export interface Env {
  ACCESS_TEAM_DOMAIN?: string;
  ACCESS_AUD?: string;
  /** 控制面的库（运维看板直接读）。一个 worker 同时绑生产与 dev。见 agent/docs/agent-health.md §5.6。 */
  DB_PROD?: D1Database;
  DB_DEV?: D1Database;
  /** 运维票的 Ed25519 私钥（JWK），只在运维 worker 里，与业务签名密钥互不持有。 */
  OPS_TOKEN_SIGNING_JWK?: string;
  /** DigitalOcean 只读 token（droplet:read），DO 账号专供 Veyl。未配置时对账功能不可用。 */
  DO_API_TOKEN?: string;
}

const CERTS_TTL_MS = 5 * 60_000;
/** 未知 kid 的强制重拉冷却：防止伪造 kid 把 5 分钟缓存反复打掉。 */
const FORCED_FETCH_COOLDOWN_MS = 30_000;
/** 时钟容差：exp 上等于接受刚过期 30 秒内的令牌，nbf 上等于允许提前 30 秒生效，用来抵消边缘与 isolate 的时钟差。 */
const CLOCK_SKEW_MS = 30_000;
const encoder = new TextEncoder();
const decoder = new TextDecoder();

/** 只取账号总览需要的列；少了任何一列渲染就少一格。账号列来自同库 accounts 的 LEFT JOIN。 */
const SERVER_COLUMNS =
  "s.id, s.name, s.state, s.agent_version, s.ip, s.ipv6, s.node_port, s.control_port, " +
  "s.cert_not_after, s.last_seen_at, s.provider_gone_at, s.failure_code, s.failure_stage, " +
  "s.plan, s.region, " +
  "s.account_id AS account_id, a.email AS account_email, a.kind AS account_kind, " +
  "a.status AS account_status, a.balance_cents AS account_balance_cents, " +
  "a.merged_into AS account_merged_into, " +
  `${PAID_SQL} AS account_paid`;

interface AccessClaims {
  aud?: unknown;
  email?: unknown;
  exp?: unknown;
  iss?: unknown;
  nbf?: unknown;
}

/** workers-types 的 JsonWebKey 不含 kid，这里只取验签需要的字段。 */
interface AccessJwk {
  kid?: unknown;
  kty?: unknown;
  n?: unknown;
  e?: unknown;
}

/** isolate 内缓存 JWKS；不落 D1/KV，isolate 重启自然重拉。 */
let certsCache: AccessJwk[] | null = null;
let certsFetchedAt = 0;
let lastForcedFetchAt = 0;

function fromB64u(text: string): Uint8Array | null {
  if (!/^[A-Za-z0-9_-]+$/.test(text)) return null;
  const padded = text.replace(/-/g, "+").replace(/_/g, "/");
  const pad = padded.length % 4 === 0 ? "" : "=".repeat(4 - (padded.length % 4));
  try {
    const binary = atob(padded + pad);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);
    return bytes;
  } catch {
    return null;
  }
}

function decodeJson<T>(part: string): T | null {
  const bytes = fromB64u(part);
  if (!bytes) return null;
  try {
    return JSON.parse(decoder.decode(bytes)) as T;
  } catch {
    return null;
  }
}

function normalizeDomain(value: string): string {
  return value.trim().replace(/\/+$/, "");
}

async function loadKeys(teamDomain: string, force: boolean): Promise<AccessJwk[]> {
  const now = Date.now();
  if (!force && certsCache && now - certsFetchedAt < CERTS_TTL_MS) return certsCache;

  try {
    const response = await fetch(`${teamDomain}/cdn-cgi/access/certs`);
    if (!response.ok) return certsCache ?? [];
    const body = (await response.json()) as { keys?: unknown };
    const keys = Array.isArray(body.keys) ? (body.keys as AccessJwk[]) : [];
    certsCache = keys;
    certsFetchedAt = now;
    return keys;
  } catch {
    // 拉取失败时退回上一次的缓存：轮换窗口内旧公钥通常仍然有效。
    return certsCache ?? [];
  }
}

async function verifyAccessJwt(token: string, env: Env): Promise<string | null> {
  const teamDomain = normalizeDomain(env.ACCESS_TEAM_DOMAIN ?? "");
  const audience = (env.ACCESS_AUD ?? "").trim();
  if (!teamDomain || !audience) return null;

  const parts = token.split(".");
  if (parts.length !== 3) return null;
  const [headerPart, payloadPart, signaturePart] = parts;

  const header = decodeJson<{ alg?: unknown; kid?: unknown }>(headerPart);
  if (!header || header.alg !== "RS256" || typeof header.kid !== "string") return null;

  const signature = fromB64u(signaturePart);
  if (!signature) return null;

  let keys = await loadKeys(teamDomain, false);
  let jwk = keys.find((key) => key.kid === header.kid);
  if (!jwk) {
    // 密钥轮换：缓存里没有这个 kid 时强制重拉一次，但 30 秒内只重拉一次。
    if (Date.now() - lastForcedFetchAt < FORCED_FETCH_COOLDOWN_MS) return null;
    lastForcedFetchAt = Date.now();
    keys = await loadKeys(teamDomain, true);
    jwk = keys.find((key) => key.kid === header.kid);
  }
  if (!jwk || jwk.kty !== "RSA" || typeof jwk.n !== "string" || typeof jwk.e !== "string") {
    return null;
  }

  try {
    const key = await crypto.subtle.importKey(
      "jwk",
      { kty: "RSA", n: jwk.n, e: jwk.e },
      { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" },
      false,
      ["verify"],
    );
    const valid = await crypto.subtle.verify(
      "RSASSA-PKCS1-v1_5",
      key,
      signature,
      encoder.encode(`${headerPart}.${payloadPart}`),
    );
    if (!valid) return null;
  } catch {
    return null;
  }

  const claims = decodeJson<AccessClaims>(payloadPart);
  if (!claims) return null;

  const audiences = Array.isArray(claims.aud) ? claims.aud : [claims.aud];
  if (!audiences.includes(audience)) return null;
  if (typeof claims.exp !== "number" || claims.exp * 1000 + CLOCK_SKEW_MS <= Date.now()) return null;
  // nbf 可以不存在；存在时才要求它不在未来。
  if (typeof claims.nbf === "number" && claims.nbf * 1000 > Date.now() + CLOCK_SKEW_MS) return null;
  if (typeof claims.iss !== "string" || normalizeDomain(claims.iss) !== teamDomain) return null;
  if (typeof claims.email !== "string" || claims.email.trim() === "") return null;

  return claims.email;
}

function baseHeaders(): Record<string, string> {
  return {
    "cache-control": "no-store",
    "x-content-type-options": "nosniff",
    "x-frame-options": "DENY",
    "referrer-policy": "no-referrer",
    "content-security-policy":
      "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'",
  };
}

/** 页面脚本只有一段内联，用 nonce 放行；fetch 还要能打到节点（https://<IP>:32100/mcp）。
 *  节点只监听 control_port=32100，防火墙也只开这个口，所以把跨源范围收窄到该端口。 */
function htmlHeaders(nonce: string): Record<string, string> {
  return {
    ...baseHeaders(),
    "content-type": "text/html; charset=utf-8",
    "content-security-policy":
      "default-src 'none'; style-src 'unsafe-inline'; " +
      `script-src 'nonce-${nonce}'; connect-src 'self' https://*:32100; ` +
      "frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
  };
}

function jsonHeaders(): Record<string, string> {
  return {
    ...baseHeaders(),
    "content-type": "application/json; charset=utf-8",
    "content-security-policy": "default-src 'none'; frame-ancestors 'none'; base-uri 'none'",
  };
}

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: jsonHeaders() });
}

function nonce(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export interface LoadedData {
  rows: LabelledServer[];
  idleAccounts: LabelledIdleAccount[];
  idleFunding: Map<string, Funding>;
  /** 仅当前页无节点账号的设备明细（key: env:id）。 */
  idleDevices: Map<string, DeviceRow[]>;
  /** 当前页设备明细查询失败的环境：该环境当前页无节点账号设备数未知，不能显示为 0 台。 */
  idleDevicesFailed: Set<EnvName>;
  /** 每环境一条轻量活动聚合结果（key: env:id），用于全局排序。 */
  idleActivity: Map<string, number | null>;
  /** 任一基础读取（未绑定数据库 / servers / 无节点账号）失败的环境：其数据整体不可用，不参与列表与计数。 */
  unavailableEnvs: EnvName[];
  notes: string[];
}

interface LoadResult<T> {
  rows: T[];
  failed: boolean;
}

async function loadServers(
  db: D1Database | undefined,
  envName: EnvName,
  notes: string[],
): Promise<LoadResult<LabelledServer>> {
  if (!db) {
    notes.push(`${envName} 未绑定数据库`);
    return { rows: [], failed: true };
  }
  try {
    const result = await db
      .prepare(
        `SELECT ${SERVER_COLUMNS} FROM servers s LEFT JOIN accounts a ON a.id = s.account_id WHERE s.destroyed_at IS NULL`,
      )
      .all<ServerRow & { account_paid?: unknown }>();
    const rows = Array.isArray(result.results) ? result.results : [];
    return {
      rows: rows.map((row) => ({
        ...row,
        env: envName,
        account_funding: fundingFromFlag(row.account_paid),
      })),
      failed: false,
    };
  } catch (error) {
    notes.push(`${envName} 读库失败：${errorText(error)}`);
    return { rows: [], failed: true };
  }
}

async function loadIdleAccounts(
  db: D1Database | undefined,
  envName: EnvName,
  notes: string[],
): Promise<LoadResult<LabelledIdleAccount>> {
  if (!db) return { rows: [], failed: true };
  try {
    const result = await db
      .prepare(
        "SELECT a.id, a.kind, a.email, a.status, a.merged_into, a.balance_cents FROM accounts a " +
          "WHERE a.status = 'active' AND a.merged_into IS NULL " +
          "AND NOT EXISTS (SELECT 1 FROM servers s WHERE s.account_id = a.id AND s.destroyed_at IS NULL)",
      )
      .all<IdleAccount>();
    const rows = Array.isArray(result.results) ? result.results : [];
    return { rows: rows.map((row) => ({ ...row, env: envName })), failed: false };
  } catch (error) {
    notes.push(`${envName} 读无节点账号失败：${errorText(error)}`);
    return { rows: [], failed: true };
  }
}

function errorText(error: unknown): string {
  // 只取 message，不要把整个 D1 异常对象带进页面。
  return error instanceof Error ? error.message : String(error);
}

/** 日志里只放类型，不放正文——正文可能夹带配置值。 */
function errorName(error: unknown): string {
  return error instanceof Error ? error.name : typeof error;
}

const IN_CHUNK = 50;

function chunkItems<T>(items: T[], size: number): T[][] {
  const out: T[][] = [];
  for (let index = 0; index < items.length; index += size) {
    out.push(items.slice(index, index + size));
  }
  return out;
}

/** 无节点账号的已充值标记：每环境一条无参数查询，返回全部 active 未合并账号后在 Worker 里按需取 key；
 *  不按账号 ID 分块/不拼 IN 列表，1000 账号规模下每环境仍固定 1 条。失败时独立记 note 并全部标 unknown，
 *  绝不把读库失败误判成未充值。 */
async function loadIdleFunding(
  db: D1Database | undefined,
  envName: EnvName,
  accountIds: string[],
  notes: string[],
): Promise<Map<string, Funding>> {
  const out = new Map<string, Funding>();
  if (!db || accountIds.length === 0) return out;
  const wanted = new Set(accountIds);
  try {
    const sql =
      "SELECT a.id AS account_id, " +
      `${PAID_SQL} AS paid FROM accounts a ` +
      "WHERE a.status = 'active' AND a.merged_into IS NULL";
    const result = await db.prepare(sql).all<{ account_id: string; paid: unknown }>();
    const rows = Array.isArray(result.results) ? result.results : [];
    for (const row of rows) {
      if (!wanted.has(row.account_id)) continue;
      out.set(`${envName}:${row.account_id}`, fundingFromFlag(row.paid));
    }
  } catch (error) {
    out.clear();
    notes.push(`${envName} 读取无节点账号充值标记失败：${errorText(error)}`);
  }
  return out;
}

/** 每环境一条轻量活动聚合：只返回 account_id + 最近活动时间，用于全局排序。
 *  语义同 deviceActivity：max(last_seen_at, refresh MAX(used_at), refresh MAX(created_at))，
 *  全部缺失时退回 devices.created_at；不取设备明细/id/敏感列，不读 mobile_tokens。 */
const IDLE_ACTIVITY_SQL =
  "SELECT t.account_id AS account_id, MAX(t.activity_at) AS last_activity_at FROM (" +
  "SELECT d.account_id AS account_id, COALESCE(NULLIF(MAX(" +
  "CASE WHEN d.last_seen_at > 0 THEN d.last_seen_at ELSE 0 END, " +
  "COALESCE(CASE WHEN MAX(r.used_at) > 0 THEN MAX(r.used_at) END, 0), " +
  "COALESCE(CASE WHEN MAX(r.created_at) > 0 THEN MAX(r.created_at) END, 0)), 0), " +
  "CASE WHEN d.created_at > 0 THEN d.created_at END) AS activity_at " +
  "FROM devices d LEFT JOIN refresh_tokens r ON r.device_id = d.id " +
  "GROUP BY d.id, d.account_id, d.last_seen_at, d.created_at) t GROUP BY t.account_id";

async function loadIdleActivity(
  db: D1Database | undefined,
  envName: EnvName,
  accountIds: string[],
  notes: string[],
): Promise<Map<string, number | null>> {
  const out = new Map<string, number | null>();
  if (!db || accountIds.length === 0) return out;
  const wanted = new Set(accountIds);
  try {
    const result = await db
      .prepare(IDLE_ACTIVITY_SQL)
      .all<{ account_id: string; last_activity_at: number | null }>();
    const rows = Array.isArray(result.results) ? result.results : [];
    for (const row of rows) {
      if (!wanted.has(row.account_id)) continue;
      const value = row.last_activity_at;
      const at =
        typeof value === "number" && Number.isFinite(value) && value > 0 ? value : null;
      out.set(`${envName}:${row.account_id}`, at);
    }
  } catch (error) {
    notes.push(`${envName} 读取无节点账号活动失败：${errorText(error)}`);
  }
  return out;
}

/** 无节点账号的设备与最近 refresh 活动：每环境一次 LEFT JOIN 聚合查询（分块），不 N+1；
 *  不查询/不返回 secret_hash、refresh hash、设备 ID；不读 mobile_tokens。 */
async function loadIdleDevices(
  db: D1Database | undefined,
  envName: EnvName,
  accountIds: string[],
  notes: string[],
): Promise<{ devices: Map<string, DeviceRow[]>; failed: boolean }> {
  const out = new Map<string, DeviceRow[]>();
  if (!db || accountIds.length === 0) return { devices: out, failed: false };
  const ids = [...new Set(accountIds)];
  try {
    for (const part of chunkItems(ids, IN_CHUNK)) {
      const placeholders = part.map(() => "?").join(", ");
      const sql =
        "SELECT d.account_id AS account_id, d.platform AS platform, d.app_version AS app_version, " +
        "d.created_at AS created_at, d.last_seen_at AS last_seen_at, d.revoked_at AS revoked_at, " +
        "MAX(r.used_at) AS last_refresh_used_at, MAX(r.created_at) AS last_refresh_created_at " +
        "FROM devices d LEFT JOIN refresh_tokens r ON r.device_id = d.id " +
        `WHERE d.account_id IN (${placeholders}) ` +
        "GROUP BY d.id, d.account_id, d.platform, d.app_version, d.created_at, d.last_seen_at, d.revoked_at " +
        "ORDER BY d.last_seen_at DESC, d.id";
      const result = await db.prepare(sql).bind(...part).all<DeviceRow>();
      const rows = Array.isArray(result.results) ? result.results : [];
      for (const row of rows) {
        const key = `${envName}:${row.account_id}`;
        const list = out.get(key) ?? [];
        list.push({
          account_id: row.account_id,
          platform: row.platform,
          app_version: row.app_version,
          created_at: row.created_at,
          last_seen_at: row.last_seen_at,
          revoked_at: row.revoked_at,
          last_refresh_used_at: row.last_refresh_used_at,
          last_refresh_created_at: row.last_refresh_created_at,
        });
        out.set(key, list);
      }
    }
  } catch (error) {
    out.clear();
    notes.push(`${envName} 读取无节点账号设备活动失败：${errorText(error)}`);
    return { devices: out, failed: true };
  }
  return { devices: out, failed: false };
}

export async function loadAll(
  env: Env,
  query: ViewQuery = parseViewQuery(""),
  now: number = Date.now(),
): Promise<LoadedData> {
  const notes: string[] = [];
  const serverNotes = { prod: [] as string[], dev: [] as string[] };
  const idleNotes = { prod: [] as string[], dev: [] as string[] };
  const [prodServers, devServers, prodIdle, devIdle] = await Promise.all([
    loadServers(env.DB_PROD, "prod", serverNotes.prod),
    loadServers(env.DB_DEV, "dev", serverNotes.dev),
    loadIdleAccounts(env.DB_PROD, "prod", idleNotes.prod),
    loadIdleAccounts(env.DB_DEV, "dev", idleNotes.dev),
  ]);
  notes.push(
    ...serverNotes.prod,
    ...serverNotes.dev,
    ...idleNotes.prod,
    ...idleNotes.dev,
  );
  const unavailableEnvs: EnvName[] = [];
  if (prodServers.failed || prodIdle.failed) unavailableEnvs.push("prod");
  if (devServers.failed || devIdle.failed) unavailableEnvs.push("dev");
  const unavailable = new Set<EnvName>(unavailableEnvs);
  // 任一基础读取失败的环境整体丢弃：半成功数据不能冒充完整列表/计数。
  const prod = unavailable.has("prod") ? [] : prodServers.rows;
  const dev = unavailable.has("dev") ? [] : devServers.rows;
  const prodIdleRows = unavailable.has("prod") ? [] : prodIdle.rows;
  const devIdleRows = unavailable.has("dev") ? [] : devIdle.rows;
  const prodIds = prodIdleRows.map((account) => account.id);
  const devIds = devIdleRows.map((account) => account.id);
  // funding 与活动聚合并发，notes 按固定顺序合并，保证失败提示稳定。
  const fundingNotes = { prod: [] as string[], dev: [] as string[] };
  const activityNotes = { prod: [] as string[], dev: [] as string[] };
  const [prodFunding, devFunding, prodActivity, devActivity] = await Promise.all([
    loadIdleFunding(env.DB_PROD, "prod", prodIds, fundingNotes.prod),
    loadIdleFunding(env.DB_DEV, "dev", devIds, fundingNotes.dev),
    loadIdleActivity(env.DB_PROD, "prod", prodIds, activityNotes.prod),
    loadIdleActivity(env.DB_DEV, "dev", devIds, activityNotes.dev),
  ]);
  notes.push(
    ...fundingNotes.prod,
    ...fundingNotes.dev,
    ...activityNotes.prod,
    ...activityNotes.dev,
  );
  const base: LoadedData = {
    rows: [...prod, ...dev],
    idleAccounts: [...prodIdleRows, ...devIdleRows],
    idleFunding: new Map([...prodFunding, ...devFunding]),
    idleDevices: new Map(),
    idleDevicesFailed: new Set(),
    idleActivity: new Map([...prodActivity, ...devActivity]),
    unavailableEnvs,
    notes,
  };
  // 先按全量活动聚合完成过滤/全局排序/分页，再只查当前页无节点账号的设备明细。
  const pageModel = buildViewModelFromLoaded(base, query, now);
  const pageIdleIds: Record<EnvName, string[]> = { prod: [], dev: [] };
  for (const account of pageModel.accounts) {
    if (account.type === "idle") pageIdleIds[account.env].push(account.accountId);
  }
  const deviceNotes = { prod: [] as string[], dev: [] as string[] };
  const [prodDevices, devDevices] = await Promise.all([
    loadIdleDevices(env.DB_PROD, "prod", pageIdleIds.prod, deviceNotes.prod),
    loadIdleDevices(env.DB_DEV, "dev", pageIdleIds.dev, deviceNotes.dev),
  ]);
  notes.push(...deviceNotes.prod, ...deviceNotes.dev);
  const idleDevicesFailed = new Set<EnvName>();
  if (prodDevices.failed) idleDevicesFailed.add("prod");
  if (devDevices.failed) idleDevicesFailed.add("dev");
  return {
    ...base,
    idleDevices: new Map([...prodDevices.devices, ...devDevices.devices]),
    idleDevicesFailed,
  };
}

/** 把查询结果组装成 v2 视图模型：主列表只含 active 且未合并账号；充值标记来自 SQL；设备活动来自聚合。 */
export function buildViewModelFromLoaded(
  data: LoadedData,
  query: ViewQuery,
  now: number,
): AdminViewModel {
  const unavailable = new Set<EnvName>(data.unavailableEnvs);
  const rows = data.rows.filter((row) => !unavailable.has(row.env));
  const idleRows = data.idleAccounts.filter((account) => !unavailable.has(account.env));
  const groups = groupServersByAccount(rows, now);
  const nodeAccounts: NodeAccountInput[] = groups.map((group) => {
    const first = group.servers[0];
    return {
      env: group.env,
      key: group.key,
      accountId: group.accountId,
      title: group.title,
      email: first?.account_email ?? null,
      kind: first?.account_kind ?? null,
      accountStatus: group.accountStatus,
      mergedInto: group.accountMergedInto,
      funding: first?.account_funding ?? "unknown",
      balanceCents: group.accountBalanceCents,
      servers: group.servers.map((server) => ({
        id: server.id,
        name: server.name,
        ip: server.ip,
        ipv6: server.ipv6,
        nodePort: server.node_port,
        region: server.region,
        topIssue: highestIssue(issuesOf(server, now)),
      })),
    };
  });
  const idleAccounts: IdleAccountInput[] = idleRows.map((account) => {
    const key = `${account.env}:${account.id}`;
    return {
      env: account.env,
      id: account.id,
      kind: account.kind,
      email: account.email,
      status: account.status,
      mergedInto: account.merged_into,
      balanceCents: account.balance_cents,
      funding: data.idleFunding.get(key) ?? "unknown",
      devices: data.idleDevices.get(key) ?? [],
      devicesUnknown: data.idleDevicesFailed.has(account.env),
      lastActivityAt: data.idleActivity.has(key) ? (data.idleActivity.get(key) ?? null) : null,
    };
  });
  return buildAdminViewModel({
    view: query.view,
    env: query.env,
    attention: query.attention,
    q: query.q,
    sort: query.sort,
    page: query.page,
    nodeAccounts,
    idleAccounts,
    now,
  });
}

interface TicketRow {
  id: string;
  account_id: string;
  ip: string | null;
  control_port: number | null;
}

async function issueTicket(request: Request, env: Env, actor: string): Promise<Response> {
  let body: unknown;
  try {
    body = await request.json();
  } catch {
    return json({ error: "请求体不是 JSON", code: "bad_request" }, 400);
  }
  const payload = body as { env?: unknown; server_id?: unknown };
  const envName = payload.env === "prod" || payload.env === "dev" ? payload.env : null;
  if (!envName) return json({ error: "env 必须是 prod 或 dev", code: "bad_env" }, 400);
  if (typeof payload.server_id !== "string" || payload.server_id.trim() === "") {
    return json({ error: "缺少 server_id", code: "bad_server_id" }, 400);
  }
  // 只按参数绑定，不拼 SQL。
  const serverId = payload.server_id.trim();

  const db = envName === "prod" ? env.DB_PROD : env.DB_DEV;
  if (!db) return json({ error: `${envName} 未绑定数据库`, code: "db_unavailable" }, 503);

  let row: TicketRow | null;
  try {
    row = await db
      .prepare(
        "SELECT id, account_id, ip, control_port FROM servers WHERE id = ? AND destroyed_at IS NULL",
      )
      .bind(serverId)
      .first<TicketRow>();
  } catch (error) {
    console.warn(`[admin] ops_ticket_read_failed name=${errorName(error)}`);
    return json({ error: "读取节点失败", code: "read_failed" }, 500);
  }
  if (!row) return json({ error: "节点不存在或已销毁", code: "not_found" }, 404);

  if (!env.OPS_TOKEN_SIGNING_JWK) {
    return json({ error: "未配置运维签名密钥", code: "signing_key_missing" }, 503);
  }

  let ticket;
  try {
    ticket = await signOpsTicket(
      env.OPS_TOKEN_SIGNING_JWK,
      row.id,
      Math.floor(Date.now() / 1000),
    );
  } catch (error) {
    // 解析/导入密钥抛出的错误可能把 JWK 片段带在 message 里：对外只回稳定 code，
    // 日志只记错误类型，绝不记错误正文。
    console.warn(`[admin] ops_ticket_sign_failed name=${errorName(error)}`);
    return json({ error: "签票失败", code: "sign_failed" }, 500);
  }

  // 审计记 env、jti 与操作者邮箱（已经过 Access 验签，不是请求头里的自称）；
  // JWT 本身绝不落库、绝不进日志。
  try {
    await db
      .prepare(
        "INSERT INTO audit_log (at, account_id, server_id, action, detail) VALUES (?, ?, ?, ?, ?)",
      )
      .bind(
        Date.now(),
        row.account_id,
        row.id,
        "ops.ticket.issued",
        JSON.stringify({ env: envName, jti: ticket.jti, actor }),
      )
      .run();
  } catch (error) {
    console.warn(`[admin] ops_ticket_audit_failed name=${errorName(error)}`);
    return json({ error: "审计写入失败，票未下发", code: "audit_failed" }, 500);
  }

  return json({ jwt: ticket.jwt, exp: ticket.exp });
}

const KNOWN_COLUMNS = "id, account_id, provider_id";

interface KnownRow {
  id: string;
  account_id: string;
  provider_id: string | null;
}

/** 读不到库时返回 null：拿空集比对会把每台云上机器都当成孤儿。 */
async function loadKnown(db: D1Database | undefined, envName: EnvName): Promise<KnownServer[] | null> {
  if (!db) return null;
  try {
    const result = await db
      .prepare(`SELECT ${KNOWN_COLUMNS} FROM servers WHERE destroyed_at IS NULL`)
      .all<KnownRow>();
    const rows = Array.isArray(result.results) ? result.results : [];
    return rows.map((row) => ({
      id: row.id,
      account_id: row.account_id,
      env: envName,
      provider_id: row.provider_id,
    }));
  } catch {
    return null;
  }
}

function cloudFailure(code: string): Response {
  const message =
    code === "timeout"
      ? "连接云上接口超时"
      : code === "bad_response"
        ? "云上接口返回格式异常"
        : "云上接口返回错误";
  return json({ error: message, code }, 502);
}

async function cloudCount(env: Env): Promise<Response> {
  if (!env.DO_API_TOKEN) {
    return json({ error: "未配置 DO 只读密钥", code: "not_configured" }, 503);
  }
  const counted = await countDroplets(env.DO_API_TOKEN);
  if (!counted.ok) return cloudFailure(counted.code);
  return json({ total: counted.value.total });
}

async function cloudDiff(env: Env): Promise<Response> {
  if (!env.DO_API_TOKEN) {
    return json({ error: "未配置 DO 只读密钥", code: "not_configured" }, 503);
  }
  const [listed, prod, dev] = await Promise.all([
    listDroplets(env.DO_API_TOKEN),
    loadKnown(env.DB_PROD, "prod"),
    loadKnown(env.DB_DEV, "dev"),
  ]);
  if (!listed.ok) return cloudFailure(listed.code);
  if (prod === null || dev === null) {
    return json({ error: "读取库内节点失败，无法对账", code: "db_unavailable" }, 503);
  }
  return json({
    orphans: diffDroplets(listed.value.droplets, [...prod, ...dev]),
    truncated: listed.value.truncated,
  });
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    if (!env.ACCESS_TEAM_DOMAIN || !env.ACCESS_AUD) {
      return new Response("服务未配置", { status: 503, headers: baseHeaders() });
    }

    const token = request.headers.get("cf-access-jwt-assertion") ?? "";
    const email = token ? await verifyAccessJwt(token, env) : null;
    // Access 在边缘就拦下了未登录请求，能走到这里还验不过的只可能是绕过或伪造。
    if (!email) return new Response("Unauthorized", { status: 401, headers: baseHeaders() });

    const url = new URL(request.url);
    const { pathname } = url;
    const method = request.method.toUpperCase();

    if (pathname === "/" && method === "GET") {
      const query = parseViewQuery(url.search);
      const now = Date.now();
      const data = await loadAll(env, query, now);
      const viewModel = buildViewModelFromLoaded(data, query, now);
      const unavailableEnvs = data.unavailableEnvs;
      const pageNonce = nonce();
      const html = renderPage({
        email,
        servers: data.rows,
        idleAccounts: data.idleAccounts,
        now,
        nonce: pageNonce,
        notes: data.notes,
        library: {
          prod: unavailableEnvs.includes("prod")
            ? null
            : data.rows.filter((row) => row.env === "prod").length,
          dev: unavailableEnvs.includes("dev")
            ? null
            : data.rows.filter((row) => row.env === "dev").length,
        },
        unavailableEnvs,
        view: query.view,
        env: query.env,
        attention: query.attention,
        viewModel,
      });
      return new Response(html, { status: 200, headers: htmlHeaders(pageNonce) });
    }

    if (pathname === "/ticket" && method === "POST") {
      return issueTicket(request, env, email);
    }

    if (pathname === "/cloud/count" && method === "GET") {
      return cloudCount(env);
    }

    if (pathname === "/cloud/diff" && method === "GET") {
      return cloudDiff(env);
    }

    return new Response("Not Found", { status: 404, headers: baseHeaders() });
  },
};
