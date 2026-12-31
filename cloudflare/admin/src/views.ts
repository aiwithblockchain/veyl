// v2 admin 视图模型的纯函数与类型（B1）。不依赖 DOM/D1，便于直接单测。
// 页面渲染仍由 render.ts 的 v1 结构负责；B2/B3 再切换到这里的视图模型。

export type ViewId = "all" | "paid" | "unpaid" | "cloud";
export type EnvFilter = "all" | "prod" | "dev";
export type EnvName = "prod" | "dev";
export type Funding = "paid" | "unpaid" | "unknown";
export type AccountSort = "attention" | "title";
export type Issue = "gone" | "failed" | "cert" | "stale" | "no_version";

export const PAGE_SIZE = 20;
export const SEARCH_MAX_LENGTH = 100;

export const ISSUE_RANK: Record<Issue, number> = {
  gone: 4,
  failed: 3,
  cert: 2,
  stale: 1,
  no_version: 0,
};

/** 复制控制面 cloudflare/control-plane/src/index.ts 的 REGION_NAMES_ZH，供搜索与后续渲染复用。 */
export const REGION_NAMES_ZH: Record<string, string> = {
  nyc1: "纽约 1",
  nyc2: "纽约 2",
  nyc3: "纽约 3",
  sgp1: "新加坡 1",
  lon1: "伦敦 1",
  ams3: "阿姆斯特丹 3",
  fra1: "法兰克福 1",
  tor1: "多伦多 1",
  sfo2: "旧金山 2",
  sfo3: "旧金山 3",
  blr1: "班加罗尔 1",
  syd1: "悉尼 1",
  atl1: "亚特兰大 1",
  ric1: "里士满 1",
  mkc1: "堪萨斯城 1",
  mem1: "孟菲斯 1",
};

export function highestIssue(issues: readonly Issue[]): Issue | null {
  let best: Issue | null = null;
  for (const issue of issues) {
    if (best === null || ISSUE_RANK[issue] > ISSUE_RANK[best]) best = issue;
  }
  return best;
}

export interface ViewQuery {
  view: ViewId;
  env: EnvFilter;
  attention: boolean;
  q: string;
  sort: AccountSort;
  page: number;
}

export function normalizeSearchQuery(raw: unknown): string {
  if (typeof raw !== "string") return "";
  return raw.trim().slice(0, SEARCH_MAX_LENGTH);
}

export function normalizeSort(raw: unknown): AccountSort {
  return raw === "title" ? "title" : "attention";
}

export function normalizePage(raw: unknown): number {
  if (typeof raw === "number") {
    return Number.isSafeInteger(raw) && raw >= 1 ? raw : 1;
  }
  if (typeof raw !== "string") return 1;
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) return 1;
  const value = Number(trimmed);
  return Number.isSafeInteger(value) && value >= 1 ? value : 1;
}

export function parseViewQuery(input: string | URLSearchParams): ViewQuery {
  const search = typeof input === "string" ? (input.startsWith("?") ? input.slice(1) : input) : input;
  const params = typeof search === "string" ? new URLSearchParams(search) : search;
  const rawView = params.get("view");
  const view: ViewId = rawView === "paid" || rawView === "unpaid" || rawView === "cloud" ? rawView : "all";
  const rawEnv = params.get("env");
  const env: EnvFilter = rawEnv === "prod" || rawEnv === "dev" ? rawEnv : "all";
  const attention = params.get("attention") === "1";
  const q = normalizeSearchQuery(params.get("q"));
  const sort = normalizeSort(params.get("sort"));
  const page = normalizePage(params.get("page"));
  if (view === "cloud") {
    return { view, env: "all", attention: false, q: "", sort: "attention", page: 1 };
  }
  return { view, env, attention, q, sort, page };
}

/** 规范化查询参数：非法值回退默认，超界 page 夹到 totalPages（若提供）。 */
export function normalizeViewQuery(query: Partial<ViewQuery>, totalPages?: number): ViewQuery {
  const view: ViewId =
    query.view === "paid" || query.view === "unpaid" || query.view === "cloud" ? query.view : "all";
  if (view === "cloud") {
    return { view, env: "all", attention: false, q: "", sort: "attention", page: 1 };
  }
  const env: EnvFilter = query.env === "prod" || query.env === "dev" ? query.env : "all";
  const q = normalizeSearchQuery(query.q);
  const sort = normalizeSort(query.sort);
  let page = normalizePage(query.page);
  if (typeof totalPages === "number" && Number.isSafeInteger(totalPages) && totalPages >= 1) {
    page = Math.min(page, totalPages);
  }
  return { view, env, attention: query.attention === true, q, sort, page };
}

/** 规范查询串：默认值省略；cloud 只保留 view=cloud；无参数返回空串。 */
export function buildViewSearch(query: Partial<ViewQuery>, totalPages?: number): string {
  const normalized = normalizeViewQuery(query, totalPages);
  const params = new URLSearchParams();
  if (normalized.view !== "all") params.set("view", normalized.view);
  if (normalized.view !== "cloud") {
    if (normalized.env !== "all") params.set("env", normalized.env);
    if (normalized.attention) params.set("attention", "1");
    if (normalized.q !== "") params.set("q", normalized.q);
    if (normalized.sort !== "attention") params.set("sort", normalized.sort);
    if (normalized.page !== 1) params.set("page", String(normalized.page));
  }
  const search = params.toString();
  return search ? `?${search}` : "";
}

export function buildViewUrl(query: Partial<ViewQuery>, totalPages?: number): string {
  return `/${buildViewSearch(query, totalPages)}`;
}

/** 已充值判定（Cora 2026-12-31 确认）：topups.status='paid' 为主，wallet_ledger 真实支付兜底。
 *  不看 balance_cents；referral 奖励的 kind 也是 topup，但 ref_type='referral'，不在此列。 */
export const PAID_SQL =
  "(EXISTS (SELECT 1 FROM topups t WHERE t.account_id = a.id AND t.status = 'paid') OR " +
  "EXISTS (SELECT 1 FROM wallet_ledger w WHERE w.account_id = a.id AND w.kind = 'topup' " +
  "AND w.amount_cents > 0 AND w.ref_type IN ('stripe_payment', 'dodo_payment')))";

export function fundingFromFlag(value: unknown): Funding {
  if (value === 1 || value === true || value === "1") return "paid";
  if (value === 0 || value === false || value === "0") return "unpaid";
  return "unknown";
}

/** 主列表账号统一口径：active 且未合并（缺失账号行 → accountStatus=null → 不进主列表）。 */
export function isMainListAccount(
  accountStatus: string | null | undefined,
  mergedInto: string | null | undefined,
): boolean {
  const merged = typeof mergedInto === "string" ? mergedInto.trim() : "";
  return accountStatus === "active" && merged === "";
}

export function displayTitle(
  email: string | null | undefined,
  kind: string | null | undefined,
): string {
  const trimmed = typeof email === "string" ? email.trim() : "";
  if (trimmed) return trimmed;
  return kind === "device" ? "设备账户" : "未知账户";
}

function validMs(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value) && value > 0;
}

function maxValid(...values: Array<number | null | undefined>): number | null {
  let best: number | null = null;
  for (const value of values) {
    if (validMs(value) && (best === null || value > best)) best = value;
  }
  return best;
}

export interface DeviceRow {
  account_id: string;
  platform: string | null;
  app_version: string | null;
  created_at: number | null;
  last_seen_at: number | null;
  revoked_at: number | null;
  last_refresh_used_at: number | null;
  last_refresh_created_at: number | null;
}

/** 设备级活动 = max(last_seen_at, refresh MAX(used_at), refresh MAX(created_at))；
 *  refresh_tokens 约 30 天裁剪，全部缺失时退回 devices.created_at；都没有返回 null（不返回 0）。 */
export function deviceActivity(device: DeviceRow): number | null {
  const primary = maxValid(
    device.last_seen_at,
    device.last_refresh_used_at,
    device.last_refresh_created_at,
  );
  return primary ?? maxValid(device.created_at);
}

export function accountLastActivity(devices: DeviceRow[]): number | null {
  let best: number | null = null;
  for (const device of devices) {
    const at = deviceActivity(device);
    if (at !== null && (best === null || at > best)) best = at;
  }
  return best;
}

export function accountLastRefresh(devices: DeviceRow[]): number | null {
  let best: number | null = null;
  for (const device of devices) {
    const at = maxValid(device.last_refresh_used_at, device.last_refresh_created_at);
    if (at !== null && (best === null || at > best)) best = at;
  }
  return best;
}

function pad2(value: number): string {
  return value < 10 ? `0${value}` : String(value);
}

export function formatUtcDate(ms: number | null | undefined): string {
  if (!validMs(ms)) return "—";
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "—";
  return `${date.getUTCFullYear()}-${pad2(date.getUTCMonth() + 1)}-${pad2(date.getUTCDate())}`;
}

export function formatUtcDateTime(ms: number | null | undefined): string {
  if (!validMs(ms)) return "—";
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "—";
  return `${formatUtcDate(ms)} ${pad2(date.getUTCHours())}:${pad2(date.getUTCMinutes())} UTC`;
}

export function formatRelativeMs(
  ms: number | null | undefined,
  now: number,
): { text: string; missing: boolean } {
  if (!validMs(ms)) return { text: "—", missing: true };
  const diff = now - ms;
  if (!Number.isFinite(diff) || diff < 60_000) return { text: "刚刚", missing: false };
  const minutes = Math.floor(diff / 60_000);
  if (minutes < 60) return { text: `${minutes} 分钟前`, missing: false };
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return { text: `${hours} 小时前`, missing: false };
  return { text: `${Math.floor(hours / 24)} 天前`, missing: false };
}

const PLATFORM_LABELS: Record<string, string> = {
  macos: "macOS",
  windows: "Windows",
  ios: "iOS",
  android: "Android",
  linux: "Linux",
};

export function formatPlatform(platform: string | null | undefined): {
  text: string;
  known: boolean;
  missing: boolean;
} {
  const raw = typeof platform === "string" ? platform.trim() : "";
  if (!raw) return { text: "—", known: false, missing: true };
  const label = PLATFORM_LABELS[raw.toLowerCase()];
  return label
    ? { text: label, known: true, missing: false }
    : { text: raw, known: false, missing: false };
}

export function formatAppVersion(version: string | null | undefined): {
  text: string;
  missing: boolean;
  unknown: boolean;
} {
  const raw = typeof version === "string" ? version.trim() : "";
  if (!raw) return { text: "—", missing: true, unknown: false };
  if (raw.toLowerCase() === "unknown") return { text: "unknown", missing: false, unknown: true };
  return { text: raw, missing: false, unknown: false };
}

export interface DeviceStatus {
  revoked: boolean;
  text: "已撤销" | "未撤销";
  dateText: string | null;
}

export function formatDeviceStatus(revokedAt: number | null | undefined): DeviceStatus {
  if (revokedAt === null || revokedAt === undefined) {
    return { revoked: false, text: "未撤销", dateText: null };
  }
  return {
    revoked: true,
    text: "已撤销",
    dateText: validMs(revokedAt) ? formatUtcDate(revokedAt) : null,
  };
}

export interface DeviceView {
  platform: string;
  platformKnown: boolean;
  platformMissing: boolean;
  appVersion: string;
  appVersionMissing: boolean;
  appVersionUnknown: boolean;
  createdAt: number | null;
  createdUtc: string;
  lastSeenAt: number | null;
  lastSeenText: string;
  lastSeenUtc: string;
  lastRefreshAt: number | null;
  lastRefreshText: string;
  lastRefreshUtc: string;
  activityAt: number | null;
  revoked: boolean;
  revokedAt: number | null;
  revokedText: string;
  revokedUtc: string | null;
}

export function buildDeviceView(device: DeviceRow, now: number): DeviceView {
  const platform = formatPlatform(device.platform);
  const version = formatAppVersion(device.app_version);
  const status = formatDeviceStatus(device.revoked_at);
  const createdAt = validMs(device.created_at) ? device.created_at : null;
  const lastSeenAt = validMs(device.last_seen_at) ? device.last_seen_at : null;
  const lastRefreshAt = maxValid(device.last_refresh_used_at, device.last_refresh_created_at);
  const activityAt = deviceActivity(device);
  return {
    platform: platform.text,
    platformKnown: platform.known,
    platformMissing: platform.missing,
    appVersion: version.text,
    appVersionMissing: version.missing,
    appVersionUnknown: version.unknown,
    createdAt,
    createdUtc: formatUtcDate(createdAt),
    lastSeenAt,
    lastSeenText: formatRelativeMs(lastSeenAt, now).text,
    lastSeenUtc: formatUtcDateTime(lastSeenAt),
    lastRefreshAt,
    lastRefreshText: formatRelativeMs(lastRefreshAt, now).text,
    lastRefreshUtc: formatUtcDateTime(lastRefreshAt),
    activityAt,
    revoked: status.revoked,
    revokedAt: validMs(device.revoked_at) ? device.revoked_at : null,
    revokedText: status.text,
    revokedUtc: status.dateText,
  };
}

export function buildDeviceViews(devices: DeviceRow[], now: number): DeviceView[] {
  return devices
    .map((device, index) => ({ view: buildDeviceView(device, now), index }))
    .sort((a, b) => {
      if (a.view.activityAt !== b.view.activityAt) {
        if (a.view.activityAt === null) return 1;
        if (b.view.activityAt === null) return -1;
        return b.view.activityAt - a.view.activityAt;
      }
      if (a.view.createdAt !== b.view.createdAt) {
        if (a.view.createdAt === null) return 1;
        if (b.view.createdAt === null) return -1;
        return b.view.createdAt - a.view.createdAt;
      }
      return a.index - b.index;
    })
    .map((entry) => entry.view);
}

export interface IdleAccountInput {
  env: EnvName;
  id: string;
  kind: string;
  email: string | null;
  status: string | null;
  mergedInto: string | null;
  balanceCents: number | null;
  funding: Funding;
  devices: DeviceRow[];
  /** true 表示设备查询失败，设备数与活动未知，不能显示成 0 台。 */
  devicesUnknown?: boolean;
  /** 全局排序用的活动时间（轻量聚合查询）；未提供时退回 devices 计算。 */
  lastActivityAt?: number | null;
}

export interface IdleAccountView {
  type: "idle";
  env: EnvName;
  key: string;
  accountId: string;
  title: string;
  kind: string;
  email: string | null;
  status: string | null;
  mergedInto: string | null;
  balanceCents: number | null;
  funding: Funding;
  /** 设备读取失败时为 null（未知），不是 0 台。 */
  deviceCount: number | null;
  devicesUnknown: boolean;
  devices: DeviceView[];
  lastActivityAt: number | null;
  lastActivityText: string;
  lastActivityUtc: string;
  lastRefreshAt: number | null;
  lastRefreshText: string;
  lastRefreshUtc: string;
}

export function buildIdleAccountView(input: IdleAccountInput, now: number): IdleAccountView {
  const devicesUnknown = input.devicesUnknown === true;
  const devices = devicesUnknown ? [] : input.devices;
  const lastActivityAt = accountLastActivity(devices);
  const lastRefreshAt = accountLastRefresh(devices);
  return {
    type: "idle",
    env: input.env,
    key: `${input.env}:${input.id}`,
    accountId: input.id,
    title: displayTitle(input.email, input.kind),
    kind: input.kind,
    email: input.email,
    status: input.status,
    mergedInto: input.mergedInto,
    balanceCents: input.balanceCents,
    funding: input.funding,
    deviceCount: devicesUnknown ? null : devices.length,
    devicesUnknown,
    devices: buildDeviceViews(devices, now),
    lastActivityAt,
    lastActivityText: formatRelativeMs(lastActivityAt, now).text,
    lastActivityUtc: formatUtcDateTime(lastActivityAt),
    lastRefreshAt,
    lastRefreshText: formatRelativeMs(lastRefreshAt, now).text,
    lastRefreshUtc: formatUtcDateTime(lastRefreshAt),
  };
}

function compareStrings(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

/** 标题比较：大小写不敏感 A–Z → 原始标题。 */
function compareTitle(a: string, b: string): number {
  const al = a.toLowerCase();
  const bl = b.toLowerCase();
  if (al !== bl) return al < bl ? -1 : 1;
  return compareStrings(a, b);
}

function compareEnv(a: EnvName, b: EnvName): number {
  if (a === b) return 0;
  return a === "prod" ? -1 : 1;
}

function compareAccountBase(
  a: { title: string; accountId: string | null; env: EnvName; key: string },
  b: { title: string; accountId: string | null; env: EnvName; key: string },
): number {
  const title = compareTitle(a.title, b.title);
  if (title !== 0) return title;
  const id = compareStrings(a.accountId ?? "", b.accountId ?? "");
  if (id !== 0) return id;
  const env = compareEnv(a.env, b.env);
  if (env !== 0) return env;
  return compareStrings(a.key, b.key);
}

/** 无节点账号排序：最后 App 活动降序（无活动排后）→ 标题 → 账号 ID → prod 先于 dev → key。 */
export function compareIdleAccounts(a: IdleAccountInput, b: IdleAccountInput): number {
  const aAt = a.devicesUnknown ? null : accountLastActivity(a.devices);
  const bAt = b.devicesUnknown ? null : accountLastActivity(b.devices);
  if (aAt !== bAt) {
    if (aAt === null) return 1;
    if (bAt === null) return -1;
    return bAt - aAt;
  }
  const aTitle = displayTitle(a.email, a.kind);
  const bTitle = displayTitle(b.email, b.kind);
  const title = compareTitle(aTitle, bTitle);
  if (title !== 0) return title;
  if (a.id !== b.id) return compareStrings(a.id, b.id);
  if (a.env !== b.env) return compareEnv(a.env, b.env);
  return compareStrings(`${a.env}:${a.id}`, `${b.env}:${b.id}`);
}

export function sortIdleAccounts(accounts: IdleAccountInput[]): IdleAccountInput[] {
  return [...accounts].sort(compareIdleAccounts);
}

export interface FundingCounts {
  all: number;
  paid: number;
  unpaid: number;
  unknown: number;
}

export interface ViewCounts extends FundingCounts {
  byEnv: {
    all: FundingCounts;
    prod: FundingCounts;
    dev: FundingCounts;
  };
}

export function buildViewCounts(
  accounts: Array<{ env: EnvName; funding: Funding }>,
): ViewCounts {
  const empty = (): FundingCounts => ({ all: 0, paid: 0, unpaid: 0, unknown: 0 });
  const byEnv = { all: empty(), prod: empty(), dev: empty() };
  for (const account of accounts) {
    for (const bucket of [byEnv.all, byEnv[account.env]]) {
      bucket.all += 1;
      bucket[account.funding] += 1;
    }
  }
  return {
    all: byEnv.all.all,
    paid: byEnv.all.paid,
    unpaid: byEnv.all.unpaid,
    unknown: byEnv.all.unknown,
    byEnv,
  };
}

export interface NodeServerInput {
  id: string;
  name: string;
  ip: string | null;
  ipv6: string | null;
  nodePort: number | null;
  region: string | null;
  /** 该节点最高严重度问题；null 表示正常。 */
  topIssue: Issue | null;
}

export interface NodeAccountInput {
  env: EnvName;
  key: string;
  accountId: string | null;
  title: string;
  email: string | null;
  kind: string | null;
  accountStatus: string | null;
  mergedInto: string | null;
  funding: Funding;
  balanceCents: number | null;
  servers: NodeServerInput[];
}

export interface NodeAccountView {
  type: "node";
  env: EnvName;
  key: string;
  accountId: string | null;
  title: string;
  email: string | null;
  kind: string | null;
  funding: Funding;
  balanceCents: number | null;
  serverCount: number;
  /** 有问题的 server 数（任何 issue 都计 1 台）。 */
  attentionCount: number;
  topIssue: Issue | null;
  needsAttention: boolean;
  maxRank: number;
}

export type AccountListItem = NodeAccountView | IdleAccountView;

export interface PageInfo {
  page: number;
  pageSize: number;
  total: number;
  totalPages: number;
  /** 1-based inclusive；无结果时为 0。 */
  start: number;
  /** 1-based inclusive；无结果时为 0。 */
  end: number;
}

export interface EnvCounts {
  all: number;
  prod: number;
  dev: number;
}

export interface AdminViewModel {
  view: ViewId;
  env: EnvFilter;
  attention: boolean;
  q: string;
  sort: AccountSort;
  counts: ViewCounts;
  /** 当前 view + q 下按环境计数（忽略 env 与 attention）。 */
  envCounts: EnvCounts;
  /** 当前页统一账号列表（有节点 + 无节点）。 */
  accounts: AccountListItem[];
  pageInfo: PageInfo;
  excludedServerCount: number;
  excludedByEnv: { prod: number; dev: number };
}

function addSearchText(list: string[], value: string | null | undefined): void {
  if (typeof value !== "string") return;
  const trimmed = value.trim();
  if (trimmed) list.push(trimmed.toLowerCase());
}

function nodeSearchTexts(input: NodeAccountInput): string[] {
  const texts: string[] = [];
  addSearchText(texts, input.title);
  addSearchText(texts, input.email);
  addSearchText(texts, input.accountId);
  for (const server of input.servers) {
    addSearchText(texts, server.name);
    addSearchText(texts, server.id);
    addSearchText(texts, server.ip);
    addSearchText(texts, server.ipv6);
    const port = server.nodePort;
    if (typeof port === "number" && Number.isFinite(port)) {
      const ip = typeof server.ip === "string" ? server.ip.trim() : "";
      const ipv6 = typeof server.ipv6 === "string" ? server.ipv6.trim() : "";
      if (ip) addSearchText(texts, `${ip}:${port}`);
      if (ipv6) addSearchText(texts, `[${ipv6}]:${port}`);
    }
    addSearchText(texts, server.region);
    const region = typeof server.region === "string" ? server.region.trim() : "";
    if (region && REGION_NAMES_ZH[region]) addSearchText(texts, REGION_NAMES_ZH[region]);
  }
  return texts;
}

function idleSearchTexts(input: IdleAccountInput): string[] {
  const texts: string[] = [];
  addSearchText(texts, displayTitle(input.email, input.kind));
  addSearchText(texts, input.email);
  addSearchText(texts, input.id);
  return texts;
}

function matchesSearch(texts: string[], qLower: string): boolean {
  if (!qLower) return true;
  return texts.some((text) => text.includes(qLower));
}

interface NodeRecord {
  type: "node";
  env: EnvName;
  key: string;
  accountId: string | null;
  title: string;
  funding: Funding;
  searchTexts: string[];
  view: NodeAccountView;
  needsAttention: boolean;
  maxRank: number;
}

interface IdleRecord {
  type: "idle";
  env: EnvName;
  key: string;
  accountId: string | null;
  title: string;
  funding: Funding;
  searchTexts: string[];
  input: IdleAccountInput;
  sortActivity: number | null;
}

type AccountRecord = NodeRecord | IdleRecord;

function attentionBucket(record: AccountRecord): number {
  if (record.type === "node") return record.needsAttention ? 0 : 1;
  return 2;
}

function compareAttention(a: AccountRecord, b: AccountRecord): number {
  const bucket = attentionBucket(a) - attentionBucket(b);
  if (bucket !== 0) return bucket;
  if (a.type === "node" && b.type === "node") {
    if (a.needsAttention && b.needsAttention && a.maxRank !== b.maxRank) {
      return b.maxRank - a.maxRank;
    }
    return compareAccountBase(a, b);
  }
  if (a.type === "idle" && b.type === "idle") {
    if (a.sortActivity !== b.sortActivity) {
      if (a.sortActivity === null) return 1;
      if (b.sortActivity === null) return -1;
      return b.sortActivity - a.sortActivity;
    }
    return compareAccountBase(a, b);
  }
  return 0;
}

function idleSortActivity(idle: IdleAccountInput): number | null {
  if (idle.lastActivityAt !== undefined) {
    return validMs(idle.lastActivityAt) ? idle.lastActivityAt : null;
  }
  if (idle.devicesUnknown) return null;
  return accountLastActivity(idle.devices);
}

export function buildAdminViewModel(params: {
  view: ViewId;
  env: EnvFilter;
  attention: boolean;
  q?: string;
  sort?: AccountSort;
  page?: number;
  nodeAccounts: NodeAccountInput[];
  idleAccounts: IdleAccountInput[];
  now: number;
}): AdminViewModel {
  const q = normalizeSearchQuery(params.q ?? "");
  const qLower = q.toLowerCase();
  const sort = normalizeSort(params.sort);
  const requestedPage = normalizePage(params.page);
  const now = params.now;

  const records: AccountRecord[] = [];
  let excludedServerCount = 0;
  const excludedByEnv = { prod: 0, dev: 0 };

  for (const account of params.nodeAccounts) {
    if (!isMainListAccount(account.accountStatus, account.mergedInto)) {
      const count = account.servers.length;
      excludedServerCount += count;
      excludedByEnv[account.env] += count;
      continue;
    }
    let topIssue: Issue | null = null;
    let attentionCount = 0;
    for (const server of account.servers) {
      if (server.topIssue === null) continue;
      attentionCount += 1;
      if (topIssue === null || ISSUE_RANK[server.topIssue] > ISSUE_RANK[topIssue]) {
        topIssue = server.topIssue;
      }
    }
    const maxRank = topIssue === null ? -1 : ISSUE_RANK[topIssue];
    const needsAttention = attentionCount > 0;
    const view: NodeAccountView = {
      type: "node",
      env: account.env,
      key: account.key,
      accountId: account.accountId,
      title: account.title,
      email: account.email,
      kind: account.kind,
      funding: account.funding,
      balanceCents: account.balanceCents,
      serverCount: account.servers.length,
      attentionCount,
      topIssue,
      needsAttention,
      maxRank,
    };
    records.push({
      type: "node",
      env: account.env,
      key: account.key,
      accountId: account.accountId,
      title: account.title,
      funding: account.funding,
      searchTexts: nodeSearchTexts(account),
      view,
      needsAttention,
      maxRank,
    });
  }

  for (const idle of params.idleAccounts) {
    if (!isMainListAccount(idle.status, idle.mergedInto)) continue;
    const title = displayTitle(idle.email, idle.kind);
    records.push({
      type: "idle",
      env: idle.env,
      key: `${idle.env}:${idle.id}`,
      accountId: idle.id,
      title,
      funding: idle.funding,
      searchTexts: idleSearchTexts(idle),
      input: idle,
      sortActivity: idleSortActivity(idle),
    });
  }

  const counts = buildViewCounts(
    records.map((record) => ({ env: record.env, funding: record.funding })),
  );

  const viewMatched = records.filter((record) => {
    if (params.view === "all") return true;
    if (params.view === "paid") return record.funding === "paid";
    if (params.view === "unpaid") return record.funding === "unpaid";
    return false;
  });

  const envCounts: EnvCounts = { all: 0, prod: 0, dev: 0 };
  for (const record of viewMatched) {
    if (!matchesSearch(record.searchTexts, qLower)) continue;
    envCounts.all += 1;
    envCounts[record.env] += 1;
  }

  const matched = viewMatched.filter((record) => {
    if (params.env !== "all" && record.env !== params.env) return false;
    if (params.attention && !(record.type === "node" && record.needsAttention)) return false;
    return matchesSearch(record.searchTexts, qLower);
  });

  matched.sort(sort === "title" ? compareAccountBase : compareAttention);

  const total = matched.length;
  const totalPages = total === 0 ? 1 : Math.ceil(total / PAGE_SIZE);
  const page = total === 0 ? 1 : Math.min(Math.max(1, requestedPage), totalPages);
  const start = total === 0 ? 0 : (page - 1) * PAGE_SIZE + 1;
  const end = total === 0 ? 0 : Math.min(total, page * PAGE_SIZE);
  const pageRecords = matched.slice((page - 1) * PAGE_SIZE, page * PAGE_SIZE);
  const accounts: AccountListItem[] = pageRecords.map((record) =>
    record.type === "node" ? record.view : buildIdleAccountView(record.input, now),
  );

  return {
    view: params.view,
    env: params.env,
    attention: params.attention,
    q,
    sort,
    counts,
    envCounts,
    accounts,
    pageInfo: { page, pageSize: PAGE_SIZE, total, totalPages, start, end },
    excludedServerCount,
    excludedByEnv,
  };
}
