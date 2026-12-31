// 第一屏的纯展示层：单位换算、待处理判定、排序、HTML。没有任何 I/O，
// 这样测试可以直接拿 now 固定时间断言排序与缺失值渲染。
//
// 视觉规范见 cloudflare/admin/ui-tokens.md，色值一律取自那里的 token，不新增颜色。

import { consoleClient } from "./client";
import {
  buildViewSearch,
  ISSUE_RANK,
  PAGE_SIZE,
  type AccountListItem,
  type AdminViewModel,
  type DeviceView,
  type EnvFilter,
  type Funding,
  type IdleAccountView,
  type NodeAccountView,
  type ViewId,
} from "./views";

/** 控制面 servers 表的字段。单位以 cloudflare/control-plane/src/servers.ts 为准：
 *  cert_not_after 是 unix 秒（certs.ts:224），last_seen_at 是毫秒（servers.ts:1713 Date.now()）。 */
export interface ServerRow {
  id: string;
  name: string;
  state: string;
  agent_version: string | null;
  ip: string | null;
  ipv6: string | null;
  node_port: number | null;
  control_port: number | null;
  cert_not_after: number | null;
  last_seen_at: number | null;
  /** 非空 = DigitalOcean 那边已经查无此机（billing 巡检 404 后写的标记），毫秒。 */
  provider_gone_at: number | null;
  failure_code: string | null;
  failure_stage: string | null;
  plan: string | null;
  region: string | null;
  /** 所属账号（同库 accounts 的 LEFT JOIN）；账号行缺失时 email/kind/status 为 null。 */
  account_id: string | null;
  account_email: string | null;
  account_kind: string | null;
  account_status: string | null;
  account_balance_cents: number | null;
  account_merged_into: string | null;
  /** v2 视图模型的充值标记（B1 由 index 填充；v1 渲染暂不使用）。 */
  account_funding?: Funding;
}

export type EnvName = "prod" | "dev";

export interface LabelledServer extends ServerRow {
  env: EnvName;
}

export interface IdleAccount {
  id: string;
  kind: string;
  email: string | null;
  status: string | null;
  merged_into: string | null;
  balance_cents: number | null;
}

export interface LabelledIdleAccount extends IdleAccount {
  env: EnvName;
}

/** 待处理的五类，按严重程度从高到低。 */
export type Issue = "gone" | "failed" | "cert" | "stale" | "no_version";

const RANK: Record<Issue, number> = { gone: 4, failed: 3, cert: 2, stale: 1, no_version: 0 };

const ISSUE_SHORT: Record<Issue, string> = {
  gone: "已删除",
  failed: "失败",
  cert: "证书",
  stale: "失联",
  no_version: "无版本",
};

export const CERT_WARN_MS = 7 * 86_400_000;
/** agent 的续期窗口是 30 天。进入窗口还没续上，只是提示，不是待处理项。 */
export const CERT_RENEW_MS = 30 * 86_400_000;
export const STALE_MS = 24 * 3_600_000;

/** 当前三档套餐的可读名称；admin 不依赖控制面源码，未命中时原样显示 slug。 */
const PLAN_LABELS: Record<string, string> = {
  "s-1vcpu-512mb-10gb": "1 核 · 512 MB",
  "s-1vcpu-1gb": "1 核 · 1 GB",
  "s-1vcpu-2gb": "1 核 · 2 GB",
};

/** 复制控制面 cloudflare/control-plane/src/index.ts 的 REGION_NAMES_ZH。 */
const REGION_NAMES_ZH: Record<string, string> = {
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

/** servers.state 的「失败」是 `error`；`failed` 是 orders 的状态，这里一并认，避免以后改口径漏判。 */
export function isFailed(state: string): boolean {
  return state === "error" || state === "failed";
}

export function issuesOf(server: LabelledServer, now: number): Issue[] {
  // DO 后台已删除：这是最强的信号，一台机器只算这一条——否则它还会同时算失联，
  // 横幅就成了「一台机器两条」，看不出实际有几台要处理。
  if (server.provider_gone_at !== null) return ["gone"];

  const issues: Issue[] = [];
  if (isFailed(server.state)) issues.push("failed");
  if (server.cert_not_after !== null && server.cert_not_after * 1000 <= now + CERT_WARN_MS) {
    issues.push("cert");
  }
  // 建机中的节点本来就还没有版本、也还没上报过，把它们算进「待处理」只会淹没真问题。
  // 证书与失败态不看 state，照常判。
  if (server.state === "active") {
    if (server.last_seen_at !== null && now - server.last_seen_at > STALE_MS) {
      issues.push("stale");
    }
    if (!server.agent_version || server.agent_version.trim() === "") {
      issues.push("no_version");
    }
  }
  return issues;
}

function primaryIssue(issues: Issue[]): Issue | null {
  let best: Issue | null = null;
  for (const issue of issues) {
    if (best === null || RANK[issue] > RANK[best]) best = issue;
  }
  return best;
}

/**
 * 需要处理的排最上面；同组按「最严重的那个问题」降序，再 prod 先于 dev，
 * 最后按名称、再按 id，保证同一次查询的输出稳定（测试依赖这个顺序）。
 */
export function sortServers(rows: LabelledServer[], now: number): LabelledServer[] {
  const keyed = rows.map((row) => {
    const issues = issuesOf(row, now);
    return { row, issues, rank: primaryIssue(issues) === null ? -1 : RANK[primaryIssue(issues)!] };
  });
  keyed.sort((a, b) => {
    const aNeed = a.issues.length > 0 ? 1 : 0;
    const bNeed = b.issues.length > 0 ? 1 : 0;
    if (aNeed !== bNeed) return bNeed - aNeed;
    if (a.rank !== b.rank) return b.rank - a.rank;
    if (a.row.env !== b.row.env) return a.row.env === "prod" ? -1 : 1;
    if (a.row.name !== b.row.name) return a.row.name < b.row.name ? -1 : 1;
    if (a.row.id !== b.row.id) return a.row.id < b.row.id ? -1 : 1;
    return 0;
  });
  return keyed.map((entry) => entry.row);
}

export interface AccountGroup {
  key: string;
  env: EnvName;
  accountId: string | null;
  /** 邮箱优先；无邮箱时按 kind 回退「设备账户」/「未知账户」。 */
  title: string;
  servers: LabelledServer[];
  needsAttention: boolean;
  /** 组内最高严重度（无问题为 -1）。 */
  maxRank: number;
  topIssue: Issue | null;
  accountStatus: string | null;
  accountBalanceCents: number | null;
  accountMergedInto: string | null;
}

function accountDisplayTitle(
  email: string | null | undefined,
  kind: string | null | undefined,
): string {
  const trimmed = email?.trim();
  if (trimmed) return trimmed;
  return kind === "device" ? "设备账户" : "未知账户";
}

function accountTitle(row: LabelledServer): string {
  return accountDisplayTitle(row.account_email, row.account_kind);
}

/**
 * 按「环境 + 账号」分组：prod 与 dev 各自读自己的库，同名账号也不混组。
 * 有需要处理节点的组排前面，再按组内最高严重度降序，其余按邮箱/账号 ID 稳定排序。
 * 组内沿用 sortServers 的顺序。
 */
export function groupServersByAccount(
  rows: LabelledServer[],
  now: number,
): AccountGroup[] {
  const byKey = new Map<string, AccountGroup>();
  for (const row of rows) {
    const accountId = row.account_id?.trim() ? row.account_id.trim() : null;
    const key = `${row.env}:${accountId ?? ""}`;
    let group = byKey.get(key);
    if (!group) {
      group = {
        key,
        env: row.env,
        accountId,
        title: accountTitle(row),
        servers: [],
        needsAttention: false,
        maxRank: -1,
        topIssue: null,
        accountStatus: row.account_status,
        accountBalanceCents: row.account_balance_cents,
        accountMergedInto: row.account_merged_into,
      };
      byKey.set(key, group);
    }
    group.servers.push(row);
  }

  const groups = [...byKey.values()];
  for (const group of groups) {
    group.servers = sortServers(group.servers, now);
    for (const server of group.servers) {
      const issues = issuesOf(server, now);
      if (issues.length > 0) group.needsAttention = true;
      const primary = primaryIssue(issues);
      if (primary !== null) {
        group.maxRank = Math.max(group.maxRank, RANK[primary]);
        if (group.topIssue === null || RANK[primary] > RANK[group.topIssue]) {
          group.topIssue = primary;
        }
      }
    }
  }

  groups.sort((a, b) => {
    if (a.needsAttention !== b.needsAttention) return a.needsAttention ? -1 : 1;
    if (a.maxRank !== b.maxRank) return b.maxRank - a.maxRank;
    if (a.title !== b.title) return a.title < b.title ? -1 : 1;
    const aId = a.accountId ?? "";
    const bId = b.accountId ?? "";
    if (aId !== bId) return aId < bId ? -1 : 1;
    if (a.env !== b.env) return a.env === "prod" ? -1 : 1;
    if (a.key !== b.key) return a.key < b.key ? -1 : 1;
    return 0;
  });
  return groups;
}

export interface Counts {
  attention: number;
  gone: number;
  failed: number;
  cert: number;
  stale: number;
  noVersion: number;
}

export function countIssues(rows: LabelledServer[], now: number): Counts {
  const counts: Counts = {
    attention: 0,
    gone: 0,
    failed: 0,
    cert: 0,
    stale: 0,
    noVersion: 0,
  };
  for (const row of rows) {
    const issues = issuesOf(row, now);
    if (issues.length > 0) counts.attention += 1;
    if (issues.includes("gone")) counts.gone += 1;
    if (issues.includes("failed")) counts.failed += 1;
    if (issues.includes("cert")) counts.cert += 1;
    if (issues.includes("stale")) counts.stale += 1;
    if (issues.includes("no_version")) counts.noVersion += 1;
  }
  return counts;
}

export function escapeHtml(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function pad2(value: number): string {
  return value < 10 ? `0${value}` : String(value);
}

const DAY_MS = 86_400_000;

export interface CertExpiry {
  text: string;
  missing: boolean;
  /** 剩余整天数；未签发时为 null。 */
  days: number | null;
  /** 剩余不足一天（含已过期）——展示成「已到期」，颜色按 danger。 */
  expired: boolean;
}

/**
 * 证书到期只显示日期（UTC）+ 剩余整天数。整个页面不加时区后缀，列头写 UTC。
 * 剩余天数向下取整，所以「还剩 12 小时」是 0 天，按已到期处理。
 */
export function formatCertExpiry(seconds: number | null, now: number): CertExpiry {
  if (seconds === null) return { text: "未签发", missing: true, days: null, expired: false };
  const date = new Date(seconds * 1000);
  if (Number.isNaN(date.getTime())) {
    return { text: "未签发", missing: true, days: null, expired: false };
  }
  const stamp = `${date.getUTCFullYear()}-${pad2(date.getUTCMonth() + 1)}-${pad2(date.getUTCDate())}`;
  const msLeft = seconds * 1000 - now;
  const days = Math.floor(msLeft / DAY_MS);
  if (days <= 0) return { text: `${stamp} · 已到期`, missing: false, days, expired: true };
  // 续期窗口内的提示只改文案：不计入待处理、不改变 Issue 排序，也不额外上色。
  if (msLeft > CERT_WARN_MS && msLeft <= CERT_RENEW_MS) {
    return { text: `${stamp} · 剩余 ${days} 天 · 续期窗口`, missing: false, days, expired: false };
  }
  return { text: `${stamp} · 剩余 ${days} 天`, missing: false, days, expired: false };
}

export function formatLastSeen(ms: number | null, now: number): { text: string; missing: boolean } {
  if (ms === null) return { text: "—", missing: true };
  const diff = now - ms;
  if (diff < 0) return { text: "刚刚", missing: false };
  if (diff < 60_000) return { text: "刚刚", missing: false };
  const minutes = Math.floor(diff / 60_000);
  if (minutes < 60) return { text: `${minutes} 分钟前`, missing: false };
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return { text: `${hours} 小时前`, missing: false };
  return { text: `${Math.floor(hours / 24)} 天前`, missing: false };
}

export type ChipKind = "ok" | "warn" | "danger" | "neutral";

/**
 * 状态 chip 按 ui-tokens §4，只有「正常」和「失败」两档上色。
 * 建机中的状态（creating/booting/…）是过程不是异常，给中性 chip——
 * 用 warn 会让每一台新机器都像告警，淹没真正要处理的行。
 */
export function stateChip(state: string): { label: string; kind: ChipKind } {
  if (state === "active") return { label: state, kind: "ok" };
  if (isFailed(state)) return { label: state, kind: "danger" };
  return { label: state, kind: "neutral" };
}

export function formatPlan(plan: string | null | undefined): {
  text: string;
  known: boolean;
  missing: boolean;
} {
  const raw = typeof plan === "string" ? plan.trim() : "";
  if (!raw) return { text: "—", known: false, missing: true };
  const label = PLAN_LABELS[raw];
  return label
    ? { text: label, known: true, missing: false }
    : { text: raw, known: false, missing: false };
}

export function formatRegion(region: string | null | undefined): {
  text: string;
  known: boolean;
  missing: boolean;
} {
  const raw = typeof region === "string" ? region.trim() : "";
  if (!raw) return { text: "—", known: false, missing: true };
  const zh = REGION_NAMES_ZH[raw];
  return zh
    ? { text: `${zh} (${raw})`, known: true, missing: false }
    : { text: raw, known: false, missing: false };
}

/** 账号余额是整数 USD 分；负数/非整数按数据异常显示，不在前端偷偷修正。 */
export function formatBalance(cents: number | null | undefined): {
  text: string;
  missing: boolean;
  invalid: boolean;
} {
  if (cents === null || cents === undefined) return { text: "—", missing: true, invalid: false };
  if (!Number.isSafeInteger(cents) || cents < 0) {
    return { text: "—", missing: true, invalid: true };
  }
  const dollars = Math.floor(cents / 100);
  const remainder = String(cents % 100).padStart(2, "0");
  return { text: `$${dollars}.${remainder}`, missing: false, invalid: false };
}

/** 节点服务地址用用户节点端口 node_port，不是 agent 健康端口 control_port。 */
export function formatNodeAddress(server: ServerRow): {
  text: string;
  missing: boolean;
  secondary: string | null;
} {
  const port = server.node_port;
  const ip = server.ip?.trim() ?? "";
  const ipv6 = server.ipv6?.trim() ?? "";
  if (typeof port !== "number" || !Number.isFinite(port)) {
    return { text: "—", missing: true, secondary: null };
  }
  if (ip) {
    return {
      text: `${ip}:${port}`,
      missing: false,
      secondary: ipv6 ? `[${ipv6}]:${port}` : null,
    };
  }
  if (ipv6) return { text: `[${ipv6}]:${port}`, missing: false, secondary: null };
  return { text: "—", missing: true, secondary: null };
}

interface AccountStatusInfo {
  label: string;
  kind: ChipKind | null;
  missing: boolean;
  title?: string;
}

function accountStatusInfo(
  status: string | null | undefined,
  mergedInto: string | null | undefined,
): AccountStatusInfo {
  const merged = mergedInto?.trim();
  if (merged) return { label: "已合并", kind: "neutral", missing: false, title: `并入 ${merged}` };
  const raw = typeof status === "string" ? status.trim() : "";
  if (!raw) return { label: "—", kind: null, missing: true };
  if (raw === "active") return { label: raw, kind: "ok", missing: false };
  if (raw === "disabled") return { label: raw, kind: "neutral", missing: false };
  return { label: raw, kind: "neutral", missing: false };
}

function planHtml(plan: string | null): string {
  const formatted = formatPlan(plan);
  if (formatted.missing) return `<span class="missing">—</span>`;
  if (formatted.known) {
    return `<span class="plan" title="${escapeHtml((plan ?? "").trim())}">${escapeHtml(formatted.text)}</span>`;
  }
  return `<span class="mono plan-raw">${escapeHtml(formatted.text)}</span>`;
}

function regionHtml(region: string | null): string {
  const formatted = formatRegion(region);
  if (formatted.missing) return `<span class="missing">—</span>`;
  if (formatted.known) return `<span class="region">${escapeHtml(formatted.text)}</span>`;
  return `<span class="mono">${escapeHtml(formatted.text)}</span>`;
}

const CSS = `:root{
  --bg:#FAFAF8; --surface:#FFFFFF; --surface-sunken:#F4F4F1; --surface-danger:#F4ECEA;
  --border:rgba(20,22,28,.10); --border-strong:rgba(20,22,28,.18);
  --text-1:#14161C; --text-2:#5B5850; --text-3:#6E6A62; --text-missing:#6E6A62;
  --action-bg:#14161C; --action-bg-hover:#2A2D36;
  --focus:#E03A66;
  --state-ok-bg:#E6EEE9; --state-ok-text:#14613D;
  --state-warn-bg:#F2EEE4; --state-warn-text:#7A5100;
  --state-danger-bg:#F4ECEA; --state-danger-text:#8F2F26;
  --font-sans:Inter,-apple-system,BlinkMacSystemFont,"Segoe UI","PingFang SC","Microsoft YaHei",sans-serif;
  --font-mono:"SF Mono",ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;
  --space-1:4px; --space-2:8px; --space-3:12px; --space-4:16px; --space-5:20px; --space-6:24px; --space-7:28px; --space-8:32px;
  --sidebar-w:232px; --topbar-h:52px; --content-max:1120px;
  --radius-card:8px; --radius-inner:6px;
}
*,*::before,*::after{box-sizing:border-box}
html{scroll-padding-top:60px}
html,body{margin:0;padding:0}
body{background:var(--bg);color:var(--text-1);font:400 14px/22px var(--font-sans);-webkit-font-smoothing:antialiased}
[hidden]{display:none!important}
.sr-only{position:absolute;width:1px;height:1px;padding:0;margin:-1px;overflow:hidden;clip:rect(0,0,0,0);white-space:nowrap;border:0}
.skip-link{position:absolute;left:12px;top:-60px;z-index:100;background:var(--action-bg);color:#fff;padding:8px 12px;border-radius:var(--radius-inner);font-size:13px;line-height:20px;text-decoration:none}
.skip-link:focus{top:8px}

/* ---------- shell ---------- */
.app-shell{display:grid;grid-template-columns:var(--sidebar-w) minmax(0,1fr);min-height:100vh}
.sidebar{position:sticky;top:0;height:100vh;overflow-y:auto;background:var(--surface);border-right:1px solid var(--border);display:flex;flex-direction:column;padding:16px 8px 12px}
.brand{display:flex;align-items:flex-start;justify-content:space-between;gap:8px;padding:4px 12px 12px}
.brand-name{font-size:16px;line-height:24px;font-weight:600}
.brand-sub{font-size:12px;line-height:16px;color:var(--text-3);margin-top:2px}
.sidebar-close{display:none;height:36px;padding:0 10px;border:1px solid var(--border-strong);border-radius:var(--radius-inner);background:var(--surface);color:var(--text-1);font:500 13px/34px var(--font-sans);cursor:pointer}
.sidebar-close:hover{background:var(--surface-sunken)}
.sidebar-close:focus-visible{outline:2px solid var(--focus);outline-offset:2px}
.nav-group{margin-top:12px}
.nav-label{margin:0 12px 4px;font-size:12px;line-height:16px;font-weight:600;color:var(--text-2)}
.nav-list{list-style:none;margin:0;padding:0;display:flex;flex-direction:column;gap:2px}
.nav-item{display:flex;align-items:center;justify-content:space-between;gap:8px;min-height:36px;padding:6px 12px;border-radius:var(--radius-inner);text-decoration:none;font-size:14px;line-height:20px;font-weight:500;color:var(--text-1)}
.nav-item:hover{background:var(--surface-sunken)}
.nav-item[aria-current="page"]{background:var(--action-bg);color:#fff;font-weight:600}
.nav-item:focus-visible{outline:2px solid var(--focus);outline-offset:-2px}
.nav-count{font-size:12px;font-variant-numeric:tabular-nums;color:var(--text-3)}
.nav-item[aria-current="page"] .nav-count{color:rgba(255,255,255,.82)}
.sidebar-foot{margin-top:auto;padding:12px 12px 0;border-top:1px solid var(--border);font-size:12px;line-height:16px;color:var(--text-2)}
.who-email{display:block;margin-top:2px;color:var(--text-1);font-weight:500;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.logout-link{display:inline-flex;align-items:center;min-height:28px;margin-top:4px;color:var(--text-2);font-size:12px;text-decoration:underline;text-underline-offset:2px}
.logout-link:hover{color:var(--text-1)}
.logout-link:focus-visible{outline:2px solid var(--focus);outline-offset:2px;border-radius:2px}
.appbar{display:none;position:sticky;top:0;z-index:30;height:var(--topbar-h);align-items:center;gap:10px;padding:0 12px;background:var(--surface);border-bottom:1px solid var(--border)}
.menu-btn{height:36px;padding:0 10px;border:1px solid var(--border-strong);border-radius:var(--radius-inner);background:var(--surface);color:var(--text-1);font:500 13px/34px var(--font-sans);cursor:pointer;white-space:nowrap}
.menu-btn:hover{background:var(--surface-sunken)}
.menu-btn:focus-visible{outline:2px solid var(--focus);outline-offset:2px}
.appbar-brand{font-size:14px;line-height:20px;font-weight:600;white-space:nowrap}
.appbar-who{margin-left:auto;display:flex;align-items:center;gap:10px;min-width:0;font-size:12px;line-height:16px;color:var(--text-2)}
.appbar-email{max-width:180px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:var(--text-1);font-weight:500}
.backdrop{position:fixed;inset:0;z-index:40;background:rgba(20,22,28,.40);display:none}
.backdrop.open{display:block}
.workspace{min-width:0}
.main{max-width:var(--content-max);margin:0 auto;padding:24px 32px 48px}
.main:focus{outline:none}

/* ---------- banner ---------- */
.banner{display:flex;align-items:center;flex-wrap:wrap;gap:4px 0;min-height:40px;padding:6px 12px;margin:0 0 20px;font-size:13px;line-height:20px;color:var(--text-2);background:transparent;border-bottom:1px solid var(--border)}
.banner.warn{background:var(--state-warn-bg);color:var(--state-warn-text);border-bottom-color:var(--border-strong)}
.banner.danger{background:var(--surface-danger);color:var(--state-danger-text);border-bottom-color:var(--border-strong)}
.banner .sep{margin:0 8px;opacity:.55}
.banner .cloud{margin-left:auto;display:flex;align-items:center;gap:12px;flex-wrap:wrap;font-size:12px;line-height:16px;color:var(--text-2);white-space:nowrap}
.banner.warn .cloud,.banner.danger .cloud{color:inherit}
.banner-link{color:inherit;font-weight:500;text-decoration:underline;text-underline-offset:2px;display:inline-flex;align-items:center;min-height:28px}
.banner-link:focus-visible{outline:2px solid var(--focus);outline-offset:2px;border-radius:2px}

/* ---------- page head + toolbar ---------- */
.page-head{margin:0 0 20px}
.page-head h1{margin:0;font-size:22px;line-height:30px;font-weight:600}
.page-desc{margin:4px 0 0;font-size:13px;line-height:20px;color:var(--text-2)}
.toolbar{display:flex;flex-direction:column;gap:8px 12px;margin-top:14px;font-size:13px;line-height:20px}
.toolbar-row{display:flex;align-items:center;flex-wrap:wrap;gap:8px 12px}
.toolbar-row-main{gap:8px 16px}
.field-label{font-size:12px;line-height:16px;font-weight:500;color:var(--text-2);white-space:nowrap}
.search-wrap{display:flex;align-items:center;gap:6px;flex:1 1 320px;min-width:0}
.search-input{height:30px;flex:1 1 200px;min-width:0;max-width:360px;padding:0 8px;border:1px solid var(--border-strong);border-radius:var(--radius-inner);background:var(--surface);color:var(--text-1);font:400 13px/28px var(--font-sans)}
.search-input::placeholder{color:var(--text-3)}
.search-input:focus-visible{outline:2px solid var(--focus);outline-offset:2px}
.search-clear{height:30px;padding:0 10px;border:1px solid var(--border-strong);border-radius:var(--radius-inner);background:var(--surface);color:var(--text-2);font:500 12px/28px var(--font-sans);cursor:pointer;white-space:nowrap}
.search-clear:hover{background:var(--surface-sunken)}
.search-clear:focus-visible{outline:2px solid var(--focus);outline-offset:2px}
.sort-wrap{display:flex;align-items:center;gap:6px}
.sort-select{height:30px;padding:0 8px;border:1px solid var(--border-strong);border-radius:var(--radius-inner);background:var(--surface);color:var(--text-1);font:500 13px/28px var(--font-sans);cursor:pointer}
.sort-select:focus-visible{outline:2px solid var(--focus);outline-offset:2px}
.filter-env{display:inline-flex;border:1px solid var(--border-strong);border-radius:var(--radius-inner);overflow:hidden;background:var(--surface)}
.seg-btn{height:30px;padding:0 12px;border:0;border-right:1px solid var(--border-strong);background:var(--surface);color:var(--text-2);font:500 13px/28px var(--font-sans);cursor:pointer}
.seg-btn:last-child{border-right:0}
.seg-btn[aria-pressed="true"]{background:var(--action-bg);color:#fff}
.seg-btn:hover:not([aria-pressed="true"]){background:var(--surface-sunken)}
.seg-btn:focus-visible{outline:2px solid var(--focus);outline-offset:-2px}
.seg-count{margin-left:4px;font-variant-numeric:tabular-nums}
.filter-attention{display:inline-flex;align-items:center;gap:6px;color:var(--text-2);cursor:pointer;min-height:30px}
.filter-attention input{width:16px;height:16px;margin:0;accent-color:var(--action-bg)}
.filter-attention input:focus-visible{outline:2px solid var(--focus);outline-offset:2px}
.filter-count{margin-left:auto;font-size:12px;line-height:16px;color:var(--text-2);font-variant-numeric:tabular-nums}
.filter-note{font-size:12px;line-height:16px;color:var(--text-2)}

/* ---------- single account list panel ---------- */
.account-panel{background:var(--surface);border:1px solid var(--border);border-radius:var(--radius-card);overflow:hidden}
.list-head{display:grid;grid-template-columns:minmax(0,1.35fr) 56px minmax(0,1.45fr) 112px auto;gap:12px;align-items:center;height:34px;padding:0 16px;background:var(--surface-sunken);border-bottom:1px solid var(--border-strong);font-size:12px;line-height:16px;font-weight:500;color:var(--text-2)}
.list-head .head-right{text-align:right}
.account-list{list-style:none;margin:0;padding:0}
.account-row + .account-row{border-top:1px solid var(--border)}
.account-summary{display:grid;grid-template-columns:minmax(0,1.35fr) 56px minmax(0,1.45fr) 112px auto;gap:12px;align-items:center;min-height:64px;padding:12px 16px}
.col-account{min-width:0}
.account-title{margin:0;font-size:15px;line-height:22px;font-weight:600;overflow-wrap:anywhere}
.account-meta{display:flex;align-items:center;gap:6px;flex-wrap:wrap;margin:2px 0 0;font-size:12px;line-height:16px;font-weight:500;color:var(--text-2);min-width:0}
.account-meta code{overflow-wrap:anywhere}
.col-env{min-width:0}
.env-tag{display:inline-block;height:20px;line-height:18px;padding:0 6px;border-radius:4px;font-size:12px;font-weight:500;white-space:nowrap;border:1px solid transparent}
.env-prod{background:rgba(20,22,28,.10);color:var(--text-1)}
.env-dev{background:transparent;color:var(--text-2);border-color:var(--border)}
.col-summary{min-width:0}
.summary-text{margin:0;font-size:13px;line-height:20px;color:var(--text-2);overflow-wrap:anywhere}
.summary-text .attention{font-weight:500}
.col-balance{display:flex;flex-direction:column;align-items:flex-end;gap:1px;text-align:right}
.balance-label{font-size:12px;line-height:16px;font-weight:500;color:var(--text-2)}
.balance-value{font-size:17px;line-height:24px;font-weight:600;font-variant-numeric:tabular-nums}
.col-action{display:flex;justify-content:flex-end}
.expand-btn{min-width:112px}
.account-detail{border-top:1px solid var(--border);padding:0 16px 12px;background:var(--surface)}
.node-list,.device-list{list-style:none;margin:0;padding:0}
.node-item{padding:10px 0}
.node-item + .node-item{border-top:1px solid var(--border)}
.node-item.is-failed{background:var(--surface-danger);margin:0 -16px;padding-left:16px;padding-right:16px}
.node-line1,.device-line1{display:flex;align-items:center;gap:8px;flex-wrap:wrap;font-size:13px;line-height:20px}
.node-name,.device-platform{color:var(--text-1);font-weight:500;overflow-wrap:anywhere}
.node-line2,.device-line2{margin-top:2px;color:var(--text-3);font-size:12px;line-height:18px;overflow-wrap:anywhere;display:flex;flex-wrap:wrap;align-items:baseline;gap:2px 6px}
.node-line2 > *,.device-line2 > *{min-width:0;overflow-wrap:anywhere}
.node-line2 .sep,.device-line2 .sep{color:var(--text-3);opacity:.6}
.node-line1 .btn{margin-left:auto;flex:none}
.node-issue{font-size:12px;line-height:18px;font-weight:500;overflow-wrap:anywhere}
.node-address{display:inline-flex;flex-wrap:wrap;gap:0 6px;min-width:0}
.addr-secondary{color:var(--text-3);overflow-wrap:anywhere}
.node-line2 .failnote{margin-top:0}
.account-detail[hidden]{display:none}
.account-detail .mono{overflow-wrap:anywhere}
.detail-title{margin:10px 0 0;font-size:12px;line-height:16px;font-weight:600;color:var(--text-2)}
.detail-title + .activity-summary{border-top:0;padding-top:6px}
.device-more .device-list{padding:0}
.state-tag{display:inline-block;height:20px;line-height:18px;padding:0 6px;border-radius:4px;font-size:12px;font-weight:500;white-space:nowrap;border:1px solid var(--border);color:var(--text-2);background:transparent}
.state-tag-danger{background:var(--state-danger-bg);color:var(--state-danger-text);border-color:transparent}
.state-tag-warn{background:var(--state-warn-bg);color:var(--state-warn-text);border-color:transparent}
.activity-summary{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:8px 16px;padding:10px 0;border-top:1px solid var(--border)}
.activity-item{min-width:0}
.activity-k{display:block;font-size:12px;line-height:16px;font-weight:500;color:var(--text-2)}
.activity-v{display:block;margin-top:1px;font-size:13px;line-height:20px;font-weight:500;color:var(--text-1);font-variant-numeric:tabular-nums;overflow-wrap:anywhere}
.activity-sub{display:block;margin-top:1px;font-size:12px;line-height:16px;color:var(--text-3);font-variant-numeric:tabular-nums}
.device-item{padding:8px 0;border-top:1px solid var(--border)}
.device-list > .device-item:first-child{border-top:0}
.device-more{margin-top:4px;border-top:1px solid var(--border);padding-top:4px}
.device-more summary{display:flex;align-items:center;min-height:36px;padding:0 2px;font-size:13px;line-height:20px;font-weight:500;color:var(--text-2);cursor:pointer}
.device-more summary:hover{color:var(--text-1)}
.device-more summary:focus-visible{outline:2px solid var(--focus);outline-offset:2px}
.device-empty{margin:0;padding:10px 0 2px;border-top:1px solid var(--border);font-size:13px;line-height:20px;color:var(--text-missing)}

/* ---------- primitives ---------- */
.mono{font-family:var(--font-mono);font-size:12px;line-height:18px}
.id{color:var(--text-3)}
.dim{color:var(--text-2)}
.text3{color:var(--text-3)}
.missing{color:var(--text-missing)}
.num{font-variant-numeric:tabular-nums}
.warntext{color:var(--state-warn-text)}
.dangertext{color:var(--state-danger-text)}
.chip{display:inline-block;height:20px;line-height:18px;padding:0 6px;border-radius:4px;font-size:12px;font-weight:500;border:1px solid transparent;white-space:nowrap}
.chip-danger{background:var(--state-danger-bg);color:var(--state-danger-text)}
.chip-neutral{background:transparent;color:var(--text-2);border-color:var(--border)}
.btn{height:30px;padding:0 12px;border-radius:var(--radius-inner);background:var(--surface);border:1px solid var(--border-strong);color:var(--text-1);font:500 13px/28px var(--font-sans);cursor:pointer;transition:background-color 120ms;white-space:nowrap}
.btn:hover:not(:disabled){background:var(--surface-sunken)}
.btn:active:not(:disabled){background:var(--surface-sunken)}
.btn:disabled{background:rgba(20,22,28,.06);color:var(--text-3);cursor:default}
.btn:focus-visible{outline:2px solid var(--focus);outline-offset:2px}
.btn-text{height:24px;padding:0 8px;border-radius:4px;font-size:12px;line-height:22px}
.btn-text:focus-visible{outline-offset:2px}

/* ---------- pagination ---------- */
.pagination{display:flex;align-items:center;justify-content:space-between;flex-wrap:wrap;gap:8px 12px;margin:12px 0 0;font-size:12px;line-height:16px;color:var(--text-2)}
.pagination-bottom{margin:12px 0 0}
.page-summary{font-variant-numeric:tabular-nums}
.page-controls{display:flex;align-items:center;flex-wrap:wrap;gap:6px}
.page-btn{height:30px;padding:0 10px;border:1px solid var(--border-strong);border-radius:var(--radius-inner);background:var(--surface);color:var(--text-1);font:500 12px/28px var(--font-sans);cursor:pointer;white-space:nowrap}
.page-btn:hover:not(:disabled){background:var(--surface-sunken)}
.page-btn:disabled{background:rgba(20,22,28,.06);color:var(--text-3);cursor:default}
.page-btn:focus-visible{outline:2px solid var(--focus);outline-offset:2px}
.page-current{font-variant-numeric:tabular-nums;color:var(--text-2);padding:0 4px;white-space:nowrap}

/* ---------- health ---------- */
.health-panel{margin-top:8px;background:var(--surface);border:1px solid var(--border-strong);border-radius:var(--radius-inner);padding:12px 14px}
.health-panel .panel-head{display:flex;align-items:center;justify-content:space-between;gap:12px;margin-bottom:8px}
.health-panel h4{margin:0;font-size:12px;line-height:16px;font-weight:600;color:var(--text-2)}
.kv{display:grid;grid-template-columns:minmax(96px,max-content) minmax(0,1fr);gap:2px 16px;font-size:12px;line-height:20px}
.kv .k{color:var(--text-2)}
.kv .v{color:var(--text-1);font-family:var(--font-mono);word-break:break-all}
.kv .v.missing{color:var(--text-missing)}
.kv .v.warntext{color:var(--state-warn-text)}
.kv .v.dangertext{color:var(--state-danger-text)}
.panel-status{margin:0;color:var(--text-2);font-size:13px;line-height:20px}

/* ---------- cloud ---------- */
.cloud-panel{background:var(--surface);border:1px solid var(--border);border-radius:var(--radius-card);padding:16px}
.cloud-head{display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap}
.cloud-lib{font-size:13px;line-height:20px;color:var(--text-2);font-variant-numeric:tabular-nums}
.cloud-actions{display:flex;align-items:center;gap:8px;flex-wrap:wrap}
.cloud-status{font-size:13px;line-height:20px;color:var(--text-2)}
.cloud-list{margin-top:12px;background:var(--surface);border:1px solid var(--border-strong);border-radius:var(--radius-inner);padding:10px 12px;display:flex;flex-direction:column;gap:6px}
.cloud-list .mono{overflow-wrap:anywhere}
.cloud-note{margin:12px 0 0;font-size:12px;line-height:16px;color:var(--text-2)}

/* ---------- empty / notes ---------- */
.empty{margin:12px 0 0;padding:16px 18px;background:var(--surface);border:1px solid var(--border);border-radius:var(--radius-card);font-size:13px;line-height:20px;color:var(--text-2)}
.empty .btn-text{margin-left:6px}
.notes{margin:20px 0 0;font-size:13px;line-height:20px;color:var(--text-2)}

/* ---------- responsive ---------- */
@media (max-width:1279px){
  .app-shell{display:block}
  .appbar{display:flex}
  .sidebar{position:fixed;top:0;left:0;bottom:0;z-index:50;width:280px;max-width:calc(100vw - 48px);height:100vh;transform:translateX(-100%);visibility:hidden;transition:transform 160ms ease, visibility 0s linear 160ms;border-right:1px solid var(--border-strong)}
  .sidebar.open{transform:none;visibility:visible;transition:transform 160ms ease, visibility 0s linear 0s}
  .sidebar-close{display:inline-flex;align-items:center}
  .nav-item{min-height:44px}
  .logout-link{min-height:44px}
}
@media (max-width:1023px){
  .main{padding:24px}
  .list-head{display:none}
  .account-summary{display:flex;flex-direction:column;align-items:flex-start;gap:4px;padding:12px 14px}
  .col-balance{flex-direction:row;align-items:baseline;gap:8px;text-align:left}
  .col-action{width:100%;margin-top:6px}
  .expand-btn{width:100%;height:44px;line-height:42px}
  .account-detail{padding:0 14px 12px}
  .node-item.is-failed{margin:0 -14px;padding-left:14px;padding-right:14px}
  .activity-summary{grid-template-columns:repeat(3,minmax(0,1fr))}
}
@media (max-width:767px){
  .main{padding:16px 16px 40px}
  .appbar-email{max-width:110px}
  .search-wrap{flex:1 1 100%;flex-wrap:wrap}
  .search-input{max-width:none;flex:1 1 180px}
  .sort-wrap{flex:1 1 100%}
  .sort-select{flex:1 1 auto}
  .filter-env{max-width:100%}
  .btn,.seg-btn,.search-input,.search-clear,.sort-select,.page-btn,.menu-btn{min-height:44px}
  .seg-btn{height:44px;line-height:42px}
  .search-input,.search-clear,.sort-select,.page-btn{height:44px;line-height:42px}
  .btn-text{height:auto;min-height:44px;padding:0 12px}
  .filter-attention{min-height:44px}
  .filter-count{margin-left:0}
  .device-more summary{min-height:44px}
  .activity-summary{grid-template-columns:1fr;gap:8px}
  .sidebar{width:min(320px,calc(100vw - 48px))}
  .banner{padding:8px 10px}
  .banner .cloud{margin-left:0;white-space:normal}
  .cloud-head{align-items:flex-start}
  .cloud-actions .btn{width:100%}
  .pagination{align-items:flex-start}
}
@media (prefers-reduced-motion:reduce){
  .btn,.sidebar,.sidebar.open{transition:none}
}
@media print{
  .sidebar,.appbar,.toolbar,.banner-link,.btn,.backdrop,.pagination{display:none!important}
  .app-shell{display:block}
  .main{max-width:none;padding:0}
}
/* ---------- compatibility primitives (health panel / cloud / text) ---------- */
.toolbar-form{display:contents}
a.page-btn{display:inline-flex;align-items:center;text-decoration:none}
.btn-primary{background:var(--action-bg);border-color:var(--action-bg);color:#fff}
.btn-primary:hover:not(:disabled){background:var(--action-bg-hover);border-color:var(--action-bg-hover)}
.failnote{font-family:var(--font-mono);font-size:12px;line-height:18px;color:var(--text-3);margin-top:2px}
.panel-error h4{margin:0 0 6px;font-size:12px;line-height:16px;font-weight:600;color:var(--text-1)}
.panel-error .err{color:var(--state-danger-text);background:var(--state-danger-bg);font-size:13px;line-height:20px;padding:6px 10px;border-radius:4px;margin:0}
.panel-error .note{margin:6px 0 0;color:var(--text-2);font-size:12px;line-height:20px}
.health-panel h3{margin:0;font-size:12px;line-height:16px;font-weight:600;color:var(--text-2)}
.health-row td{padding:10px 12px 12px;background:var(--surface)}
.ticket{background:var(--surface);border:1px solid var(--border-strong);border-radius:var(--radius-inner);padding:12px 14px}
.notes[role="alert"]{color:var(--state-danger-text)}
`;

export interface LibraryCounts {
  /** null 表示该环境读库失败/未绑定，台数未知，不能当成 0。 */
  prod: number | null;
  dev: number | null;
}

interface NavItem {
  view: ViewId;
  label: string;
}

interface NavGroup {
  id: string;
  label: string;
  items: NavItem[];
}

const NAV_GROUPS: NavGroup[] = [
  {
    id: "accounts",
    label: "账号",
    items: [
      { view: "all", label: "全部账号" },
      { view: "paid", label: "已充值账号" },
      { view: "unpaid", label: "未充值账号" },
    ],
  },
  {
    id: "ops",
    label: "运维",
    items: [{ view: "cloud", label: "云上对账" }],
  },
];

const VIEW_TITLES: Record<ViewId, string> = {
  all: "全部账号",
  paid: "已充值账号",
  unpaid: "未充值账号",
  cloud: "云上对账",
};

function emptyFundingCounts(): { all: number; paid: number; unpaid: number; unknown: number } {
  return { all: 0, paid: 0, unpaid: 0, unknown: 0 };
}

function emptyViewModel(options: PageOptions): AdminViewModel {
  const view = options.view ?? "all";
  const env = options.env ?? "all";
  const attention = options.attention === true;
  return {
    view,
    env,
    attention,
    q: "",
    sort: "attention",
    counts: {
      ...emptyFundingCounts(),
      byEnv: { all: emptyFundingCounts(), prod: emptyFundingCounts(), dev: emptyFundingCounts() },
    },
    envCounts: { all: 0, prod: 0, dev: 0 },
    accounts: [],
    pageInfo: {
      page: 1,
      pageSize: PAGE_SIZE,
      total: 0,
      totalPages: 1,
      start: 0,
      end: 0,
    },
    excludedServerCount: 0,
    excludedByEnv: { prod: 0, dev: 0 },
  };
}

function unavailableEnvSet(envs: EnvName[] | undefined): Set<EnvName> {
  const set = new Set<EnvName>();
  for (const env of envs ?? []) {
    if (env === "prod" || env === "dev") set.add(env);
  }
  return set;
}

function libraryCountFor(
  value: number | null,
  env: EnvName,
  unavailable: Set<EnvName>,
): number | null {
  return value === null || unavailable.has(env) ? null : value;
}

function countText(value: number | null): string {
  return value === null ? "—" : String(value);
}

function navCountText(view: ViewId, counts: AdminViewModel["counts"], partial: boolean): string {
  if (view === "cloud") return "";
  if (partial) return "—";
  if (view === "all") return String(counts.all);
  if (view === "paid") return String(counts.paid);
  if (view === "unpaid") {
    // unknown 不并入未充值：明确标出未知数量，不伪装成 0。
    return counts.unknown > 0 ? `${counts.unpaid}（未知 ${counts.unknown}）` : String(counts.unpaid);
  }
  return "";
}

function sidebarHtml(vm: AdminViewModel, email: string, partial: boolean): string {
  const groups = NAV_GROUPS.map((group) => {
    const items = group.items
      .map((item) => {
        const current = item.view === vm.view;
        const count =
          item.view === "cloud"
            ? ""
            : `<span class="nav-count num" data-nav-count="${item.view}">${escapeHtml(
                navCountText(item.view, vm.counts, partial),
              )}</span>`;
        return `<li><a class="nav-item" href="?view=${item.view}" data-view="${item.view}"${
          current ? ' aria-current="page"' : ""
        }>${escapeHtml(item.label)}${count}</a></li>`;
      })
      .join("\n          ");
    return `<div class="nav-group">
        <p class="nav-label" id="nav-${group.id}-label">${escapeHtml(group.label)}</p>
        <ul class="nav-list" aria-labelledby="nav-${group.id}-label">
          ${items}
        </ul>
      </div>`;
  }).join("\n      ");
  return `<aside class="sidebar" id="sidebar" aria-label="侧栏">
    <div class="brand">
      <div>
        <div class="brand-name">Veyl 运维</div>
        <div class="brand-sub">运营控制台</div>
      </div>
      <button type="button" class="sidebar-close" id="sidebar-close">关闭</button>
    </div>
    <nav aria-label="主导航">
      ${groups}
    </nav>
    <div class="sidebar-foot">
      <span>已登录</span>
      <strong class="who-email" title="${escapeHtml(email)}">${escapeHtml(email)}</strong>
      <a class="logout-link" href="/cdn-cgi/access/logout">退出</a>
    </div>
  </aside>`;
}

function appbarHtml(email: string): string {
  return `<header class="appbar">
      <button type="button" class="menu-btn" id="nav-toggle" aria-expanded="false" aria-controls="sidebar" aria-label="打开导航">菜单</button>
      <span class="appbar-brand">Veyl 运维</span>
      <div class="appbar-who">
        <span class="appbar-email" title="${escapeHtml(email)}">${escapeHtml(email)}</span>
        <a class="logout-link" href="/cdn-cgi/access/logout">退出</a>
      </div>
    </header>`;
}

function bannerHtml(
  counts: Counts,
  library: LibraryCounts,
  unavailable: Set<EnvName>,
): string {
  const partial = unavailable.size > 0;
  const prod = libraryCountFor(library.prod, "prod", unavailable);
  const dev = libraryCountFor(library.dev, "dev", unavailable);
  const parts = [partial ? "待处理 — 台" : `待处理 ${counts.attention} 台`];
  if (partial) parts.push("部分环境读取失败");
  if (counts.gone > 0) parts.push(`云服务商已删除 ${counts.gone}`);
  if (counts.failed > 0) parts.push(`失败 ${counts.failed}`);
  if (counts.cert > 0) parts.push(`证书 ${counts.cert}`);
  if (counts.stale > 0) parts.push(`失联 ${counts.stale}`);
  if (counts.noVersion > 0) parts.push(`无版本 ${counts.noVersion}`);
  const kind =
    counts.gone > 0 || counts.failed > 0
      ? " danger"
      : counts.attention > 0 || partial
        ? " warn"
        : "";
  const cloud =
    `<span class="cloud">` +
    `<span class="banner-lib num">库内 prod ${countText(prod)} · dev ${countText(dev)}</span>` +
    `<a class="banner-link" href="?view=cloud" data-view="cloud">云上对账 →</a>` +
    `</span>`;
  return `<section class="banner${kind}" aria-label="问题概览">${parts
    .map((part, index) => (index === 0 ? part : `<span class="sep">·</span>${part}`))
    .join("")}${cloud}</section>`;
}

function cloudPanelHtml(
  library: LibraryCounts,
  hidden: boolean,
  unavailable: Set<EnvName>,
): string {
  const partial = unavailable.size > 0;
  const prod = libraryCountFor(library.prod, "prod", unavailable);
  const dev = libraryCountFor(library.dev, "dev", unavailable);
  const totalKnown = !partial && prod !== null && dev !== null;
  const totalAttr = totalKnown ? ` data-total="${prod + dev}"` : "";
  const note = partial
    ? "库内台数是页面渲染时的快照；核对只读 DigitalOcean，不修改任何机器。 部分环境读取失败，库内台数不完整，无法作为核对基准。"
    : "库内台数是页面渲染时的快照；核对只读 DigitalOcean，不修改任何机器。";
  return `<section data-view-panel="cloud" aria-labelledby="view-title-cloud"${hidden ? " hidden" : ""}>
        <header class="page-head">
          <h1 id="view-title-cloud">云上对账</h1>
          <p class="page-desc">比对 DigitalOcean 云上机器与库内 prod / dev 记录</p>
        </header>
        <div class="cloud-panel">
          <div class="cloud-head">
            <span class="cloud-lib num" id="cloud-lib"${totalAttr}>库内 prod ${countText(prod)} · dev ${countText(dev)}</span>
            <div class="cloud-actions">
              <button type="button" class="btn" id="cloud-check">核对云上</button>
              <button type="button" class="btn" id="cloud-diff" hidden>找差异</button>
            </div>
          </div>
          <p class="cloud-status" id="cloud-status" role="status" aria-live="polite" aria-atomic="true"></p>
          <div id="cloud-list" class="cloud-list" hidden></div>
          <p class="cloud-note">${note}</p>
        </div>
      </section>`;
}

function hiddenField(name: string, value: string): string {
  return `<input type="hidden" name="${name}" value="${escapeHtml(value)}">`;
}

function toolbarHidden(vm: AdminViewModel, omit: "q" | "sort"): string {
  const fields: string[] = [];
  if (vm.view !== "all") fields.push(hiddenField("view", vm.view));
  if (vm.env !== "all") fields.push(hiddenField("env", vm.env));
  if (vm.attention) fields.push(hiddenField("attention", "1"));
  if (omit !== "sort" && vm.sort !== "attention") fields.push(hiddenField("sort", vm.sort));
  if (omit !== "q" && vm.q !== "") fields.push(hiddenField("q", vm.q));
  return fields.join("");
}

function viewTotalForCount(vm: AdminViewModel): number {
  if (vm.view === "paid") return vm.counts.paid;
  if (vm.view === "unpaid") return vm.counts.unpaid;
  return vm.counts.all;
}

function pageDescription(
  view: ViewId,
  counts: AdminViewModel["counts"],
  unavailable: Set<EnvName>,
): string {
  if (view === "cloud") return "比对 DigitalOcean 云上机器与库内 prod / dev 记录";
  if (unavailable.size > 0) {
    return unavailable.size === 2
      ? "部分环境读取失败，无法判断是否有账号"
      : "部分环境读取失败，当前仅展示可用环境账号";
  }
  if (view === "all") return `全部在管账号，共 ${counts.all} 个`;
  if (view === "paid") return `已充值账号，共 ${counts.paid} 个`;
  if (view === "unpaid") return `未充值账号，共 ${counts.unpaid} 个`;
  return "";
}

function toolbarHtml(vm: AdminViewModel, unavailable: Set<EnvName>): string {
  const env = vm.env;
  const pressed = (value: EnvFilter): string => (env === value ? "true" : "false");
  const partial = unavailable.size > 0;
  const allCount = partial ? "—" : String(vm.envCounts.all);
  const prodCount = unavailable.has("prod") ? "—" : String(vm.envCounts.prod);
  const devCount = unavailable.has("dev") ? "—" : String(vm.envCounts.dev);
  const filterCountText = partial
    ? "部分环境读取失败"
    : `显示 ${vm.pageInfo.total} / ${viewTotalForCount(vm)} 个账号`;
  const noteText = partial ? "仅统计可用环境" : "顶部统计为渲染时全量";
  return `<div class="toolbar" data-toolbar>
            <div class="toolbar-row toolbar-row-main">
              <form class="toolbar-form" method="get" action="/">
                <div class="search-wrap" role="search" aria-label="账号搜索">
                  <label class="field-label" for="filter-search">搜索</label>
                  <input class="search-input" id="filter-search" type="search" name="q" maxlength="100" placeholder="邮箱 / 账号 ID / 节点名 / IP" aria-label="搜索账号、节点或 IP" autocomplete="off" value="${escapeHtml(vm.q)}">
                  <button type="button" class="search-clear" id="filter-search-clear" data-search-clear aria-label="清除搜索"${vm.q ? "" : " hidden"}>清除</button>
                </div>
                ${toolbarHidden(vm, "q")}
                <noscript><button type="submit" class="btn">搜索</button></noscript>
              </form>
              <form class="toolbar-form" method="get" action="/">
                <div class="sort-wrap">
                  <label class="field-label" for="filter-sort">排序</label>
                  <select class="sort-select" id="filter-sort" name="sort" aria-label="排序">
                    <option value="attention"${vm.sort === "attention" ? " selected" : ""}>待处理优先（默认）</option>
                    <option value="title"${vm.sort === "title" ? " selected" : ""}>账号名 A–Z</option>
                  </select>
                </div>
                ${toolbarHidden(vm, "sort")}
                <noscript><button type="submit" class="btn">应用</button></noscript>
              </form>
            </div>
            <div class="toolbar-row toolbar-row-filters">
              <div class="filter-env" role="group" aria-label="环境">
                <button type="button" class="seg-btn" id="filter-all" data-filter-env="all" aria-pressed="${pressed("all")}">全部<span class="seg-count num">${allCount}</span></button>
                <button type="button" class="seg-btn" id="filter-prod" data-filter-env="prod" aria-pressed="${pressed("prod")}">prod<span class="seg-count num">${prodCount}</span></button>
                <button type="button" class="seg-btn" id="filter-dev" data-filter-env="dev" aria-pressed="${pressed("dev")}">dev<span class="seg-count num">${devCount}</span></button>
              </div>
              <label class="filter-attention"><input type="checkbox" id="filter-attention"${vm.attention ? " checked" : ""}> 仅看待处理</label>
              <span class="filter-count num" id="filter-count" role="status" aria-live="polite" aria-atomic="true">${filterCountText}</span>
              <span class="filter-note">${noteText}</span>
            </div>
          </div>`;
}

function emptyStateHtml(vm: AdminViewModel, unavailable: Set<EnvName>): string {
  const hasResults = vm.pageInfo.total > 0;
  const partial = unavailable.size > 0;
  const noAvailableEnv = unavailable.size === 2;
  const message = partial
    ? "读取失败，无法判断是否有账号。"
    : vm.q
      ? `没有匹配「${escapeHtml(vm.q)}」的账号。`
      : "当前筛选下没有账号。";
  if (noAvailableEnv) {
    return `<div class="empty" id="filter-empty" role="status"${hasResults ? " hidden" : ""}><span>${message}</span></div>`;
  }
  const clearSearch = vm.q
    ? `<button type="button" class="btn btn-text" data-search-clear aria-label="清除搜索">清除搜索</button> `
    : "";
  return `<div class="empty" id="filter-empty" role="status"${hasResults ? " hidden" : ""}><span>${message}</span> ${clearSearch}<button type="button" class="btn btn-text" id="filter-clear">清除筛选</button></div>`;
}

function pageHref(vm: AdminViewModel, page: number): string {
  const search = buildViewSearch(
    {
      view: vm.view,
      env: vm.env,
      attention: vm.attention,
      q: vm.q,
      sort: vm.sort,
      page,
    },
    vm.pageInfo.totalPages,
  );
  return `/${search}`;
}

function paginationHtml(
  vm: AdminViewModel,
  position: "top" | "bottom",
  partial: boolean,
): string {
  const info = vm.pageInfo;
  const hidden = info.total === 0 ? " hidden" : "";
  const page = info.page;
  const totalPages = info.totalPages;
  const totalText = partial ? "—" : String(info.total);
  const totalPagesText = partial ? "—" : String(totalPages);
  const atFirst = page <= 1;
  const atLast = page >= totalPages;
  const linkOrButton = (
    target: number,
    label: string,
    ariaLabel: string,
    disabled: boolean,
  ): string => {
    if (disabled) {
      return `<button type="button" class="page-btn" disabled aria-label="${ariaLabel}">${label}</button>`;
    }
    return `<a class="page-btn" href="${escapeHtml(pageHref(vm, target))}" aria-label="${ariaLabel}">${label}</a>`;
  };
  const controls =
    linkOrButton(1, "首页", "首页", atFirst) +
    linkOrButton(Math.max(1, page - 1), "上一页", "上一页", atFirst) +
    `<span class="page-current num" aria-current="page">第 ${page} / ${totalPagesText} 页</span>` +
    linkOrButton(Math.min(totalPages, page + 1), "下一页", "下一页", atLast) +
    linkOrButton(totalPages, "末页", "末页", atLast);
  const label = position === "top" ? "分页（顶部）" : "分页（底部）";
  const cls = position === "bottom" ? "pagination pagination-bottom" : "pagination";
  return `<nav class="${cls}" aria-label="${label}" data-pagination${hidden}>
          <span class="page-summary num" data-page-summary>第 ${info.start}–${info.end} 个，共 ${totalText} 个</span>
          <div class="page-controls">${controls}</div>
        </nav>`;
}

function summaryTextHtml(account: AccountListItem): string {
  if (account.type === "node") {
    if (account.attentionCount > 0 && account.topIssue !== null) {
      const severe =
        ISSUE_RANK[account.topIssue] >= ISSUE_RANK.failed ? "dangertext" : "warntext";
      return `${account.serverCount} 台节点 · <span class="attention ${severe}">${account.attentionCount} 台待处理（${escapeHtml(
        ISSUE_SHORT[account.topIssue],
      )}）</span>`;
    }
    return `${account.serverCount} 台节点 · 正常`;
  }
  const devices = account.devicesUnknown
    ? "设备读取失败"
    : `${account.deviceCount ?? 0} 台设备`;
  return `无在管节点 · ${devices} · 最后 App 活动 ${escapeHtml(account.lastActivityText)}`;
}

function expandLabel(account: AccountListItem): string {
  if (account.type === "node") return `展开节点（${account.serverCount}）`;
  return account.devicesUnknown ? "展开设备（—）" : `展开设备（${account.deviceCount ?? 0}）`;
}

function nodeIssueLabel(issue: Issue, server: LabelledServer, now: number): string {
  if (issue === "gone") return "云服务商已删除";
  if (issue === "failed") return "失败";
  if (issue === "cert") {
    const cert = formatCertExpiry(server.cert_not_after, now);
    if (cert.expired) return "证书已到期";
    if (cert.days !== null) return `证书 ${cert.days} 天后到期`;
    return "证书";
  }
  if (issue === "stale") return "失联";
  return "无版本";
}

function nodeStateTagHtml(server: LabelledServer): string {
  const chip =
    server.provider_gone_at !== null
      ? { label: "云服务商已删除", kind: "danger" as ChipKind }
      : stateChip(server.state);
  const cls =
    chip.kind === "danger"
      ? "state-tag state-tag-danger"
      : chip.kind === "warn"
        ? "state-tag state-tag-warn"
        : "state-tag";
  return `<span class="${cls}">${escapeHtml(chip.label)}</span>`;
}

function nodeAddressHtml(server: LabelledServer): string {
  const address = formatNodeAddress(server);
  if (address.missing) return `<span class="mono missing">—</span>`;
  const main = `<span class="mono dim">${escapeHtml(address.text)}</span>`;
  if (!address.secondary) return main;
  return `<span class="node-address"><span class="addr-main">${main}</span><span class="addr-secondary mono">${escapeHtml(
    address.secondary,
  )}</span></span>`;
}

function nodeItemHtml(server: LabelledServer, now: number): string {
  const issues = issuesOf(server, now);
  const primary = primaryIssue(issues);
  const failed = issues.includes("failed");
  const cert = formatCertExpiry(server.cert_not_after, now);
  const seen = formatLastSeen(server.last_seen_at, now);
  const version = server.agent_version?.trim() ? server.agent_version.trim() : null;

  const severe =
    issues.some((issue) => issue === "gone" || issue === "failed") ||
    (issues.includes("cert") && cert.expired);
  const reasonHtml =
    issues.length > 0
      ? `<span class="node-issue attention ${severe ? "dangertext" : "warntext"}">${escapeHtml(
          issues.map((issue) => nodeIssueLabel(issue, server, now)).join("、"),
        )}</span>`
      : "";

  const certClass = cert.missing
    ? "missing"
    : !failed && primary === "cert"
      ? cert.expired
        ? "dangertext"
        : "warntext"
      : "text3";
  const seenClass = seen.missing
    ? "missing"
    : !failed && primary === "stale"
      ? "warntext"
      : "text3";
  const versionHtml = version
    ? `<span class="text3">${escapeHtml(version)}</span>`
    : `<span class="missing">—</span>`;
  const failHtml =
    failed && (server.failure_code || server.failure_stage)
      ? `<span class="failnote">${escapeHtml(server.failure_code ?? "")}${
          server.failure_stage ? ` · ${escapeHtml(server.failure_stage)}` : ""
        }</span>`
      : "";
  const meta = [
    planHtml(server.plan),
    regionHtml(server.region),
    nodeAddressHtml(server),
    `<span>agent ${versionHtml}</span>`,
    `<span>证书 <span class="${certClass}">${escapeHtml(cert.text)}</span></span>`,
    `<span>最后上报 <span class="${seenClass}">${escapeHtml(seen.text)}</span></span>`,
  ];
  if (failHtml) meta.push(failHtml);

  const ip = server.ip?.trim() ?? "";
  const canTicket = Boolean(ip) && server.control_port !== null;
  const target = canTicket ? `https://${ip}:${server.control_port}/mcp` : "";
  const buttonDisabled = canTicket ? "" : ' disabled title="没有 IP 或控制端口，连不上节点"';
  const healthButton =
    `<button type="button" class="btn btn-text" data-health data-env="${server.env}" data-server="${escapeHtml(
      server.id,
    )}" data-url="${escapeHtml(target)}" data-name="${escapeHtml(
      server.name,
    )}" aria-expanded="false" aria-label="查看 ${escapeHtml(server.name)} 的健康"${buttonDisabled}>查看健康</button>`;

  return `<li class="node-item${failed ? " is-failed" : ""}" data-node-key="${escapeHtml(
    `${server.env}:${server.id}`,
  )}" data-node-id="${escapeHtml(server.id)}" data-env="${server.env}">
                <div class="node-line1"><span class="node-name">${escapeHtml(
                  server.name,
                )}</span>${nodeStateTagHtml(server)}${reasonHtml}${healthButton}</div>
                <div class="node-line2 mono">${meta.join(`<span class="sep">·</span>`)}</div>
              </li>`;
}

function nodeDetailHtml(
  account: NodeAccountView,
  allServers: LabelledServer[],
  now: number,
): string {
  const servers = sortServers(
    allServers.filter(
      (server) =>
        server.env === account.env &&
        `${server.env}:${server.account_id?.trim() ?? ""}` === account.key,
    ),
    now,
  );
  if (servers.length === 0) return `<p class="device-empty">暂无节点记录</p>`;
  return `<ol class="node-list">${servers.map((server) => nodeItemHtml(server, now)).join("")}</ol>`;
}

function activitySummaryHtml(account: IdleAccountView): string {
  if (account.devicesUnknown) {
    return `<div class="activity-summary">
                <div class="activity-item"><span class="activity-k">最后 App 活动</span><span class="activity-v missing">—</span></div>
                <div class="activity-item"><span class="activity-k">设备数</span><span class="activity-v missing">—</span></div>
                <div class="activity-item"><span class="activity-k">最近刷新</span><span class="activity-v missing">—</span></div>
              </div>`;
  }
  const count = account.deviceCount ?? account.devices.length;
  return `<div class="activity-summary">
                <div class="activity-item"><span class="activity-k">最后 App 活动</span><span class="activity-v${
                  account.lastActivityAt === null ? " missing" : ""
                }">${escapeHtml(account.lastActivityText)}</span><span class="activity-sub">${escapeHtml(
                  account.lastActivityUtc,
                )}</span></div>
                <div class="activity-item"><span class="activity-k">设备数</span><span class="activity-v num">${count} 台</span></div>
                <div class="activity-item"><span class="activity-k">最近刷新</span><span class="activity-v${
                  account.lastRefreshAt === null ? " missing" : ""
                }">${escapeHtml(account.lastRefreshText)}</span><span class="activity-sub">${escapeHtml(
                  account.lastRefreshUtc,
                )}</span></div>
              </div>`;
}

function deviceItemHtml(device: DeviceView): string {
  const platformClass = device.platformMissing ? "device-platform missing" : "device-platform";
  const versionClass = device.appVersionMissing
    ? "mono missing"
    : device.appVersionUnknown
      ? "mono text3"
      : "mono dim";
  const versionTitle = device.appVersionUnknown ? ' title="App 上报版本为 unknown"' : "";
  const statusClass = "state-tag";
  const statusText =
    device.revoked && device.revokedUtc
      ? `${device.revokedText} · ${device.revokedUtc}`
      : device.revokedText;
  const seenTitle = device.lastSeenAt !== null ? ` title="${escapeHtml(device.lastSeenUtc)}"` : "";
  const refreshTitle =
    device.lastRefreshAt !== null ? ` title="${escapeHtml(device.lastRefreshUtc)}"` : "";
  return `<li class="device-item">
                  <div class="device-line1"><span class="${platformClass}">${escapeHtml(
                    device.platform,
                  )}</span><span class="${versionClass}"${versionTitle}>${escapeHtml(
                    device.appVersion,
                  )}</span><span class="${statusClass}">${escapeHtml(statusText)}</span></div>
                  <div class="device-line2 mono"><span>创建 ${escapeHtml(
                    device.createdUtc,
                  )}</span><span class="sep">·</span><span${seenTitle}>最后活动 ${escapeHtml(
                    device.lastSeenText,
                  )}</span><span class="sep">·</span><span${refreshTitle}>最近刷新 ${escapeHtml(
                    device.lastRefreshText,
                  )}</span></div>
                </li>`;
}

function idleDetailHtml(account: IdleAccountView): string {
  const title = `<h4 class="detail-title">设备信息</h4>`;
  const summary = activitySummaryHtml(account);
  if (account.devicesUnknown) {
    return `${title}${summary}<p class="device-empty">设备读取失败</p>`;
  }
  if (account.devices.length === 0) {
    return `${title}${summary}<p class="device-empty">暂无设备记录</p>`;
  }
  const first = account.devices.slice(0, 2).map(deviceItemHtml).join("");
  const rest = account.devices.slice(2);
  const more =
    rest.length > 0
      ? `<details class="device-more"><summary>还有 ${rest.length} 台设备</summary><ul class="device-list">${rest
          .map(deviceItemHtml)
          .join("")}</ul></details>`
      : "";
  return `${title}${summary}<ul class="device-list">${first}</ul>${more}`;
}

function detailHtml(account: AccountListItem, servers: LabelledServer[], now: number): string {
  if (account.type === "node") return nodeDetailHtml(account, servers, now);
  return idleDetailHtml(account);
}

function accountRowHtml(
  account: AccountListItem,
  index: number,
  servers: LabelledServer[],
  now: number,
): string {
  const titleId = `account-title-${index}`;
  const detailId = `account-detail-${index}`;
  const balance = formatBalance(account.balanceCents);
  const balanceTitle = balance.invalid
    ? ` title="余额数据异常（${escapeHtml(String(account.balanceCents))}）"`
    : "";
  const accountIdHtml =
    account.accountId !== null
      ? `<code class="mono id">${escapeHtml(account.accountId)}</code>`
      : `<span class="mono missing">—</span>`;
  const copyButton =
    account.accountId !== null
      ? ` <button type="button" class="btn btn-text copy-btn" data-copy="${escapeHtml(
          account.accountId,
        )}" aria-label="复制账号 ID ${escapeHtml(account.accountId)}">复制</button>`
      : "";
  const attention = account.type === "node" && account.needsAttention ? "1" : "0";
  return `<li class="account-row" data-account-key="${escapeHtml(account.key)}" data-account-id="${escapeHtml(
    account.accountId ?? "",
  )}" data-env="${account.env}" data-funding="${account.funding}" data-account-type="${
    account.type
  }" data-attention="${attention}">
              <div class="account-summary">
                <div class="col-account">
                  <h3 class="account-title" id="${titleId}">${escapeHtml(account.title)}</h3>
                  <p class="account-meta">账号 ID ${accountIdHtml}${copyButton}</p>
                </div>
                <div class="col-env"><span class="env-tag env-${account.env}">${account.env}</span></div>
                <div class="col-summary"><p class="summary-text">${summaryTextHtml(account)}</p></div>
                <div class="col-balance"><span class="balance-label">余额</span><strong class="balance-value num${
                  balance.missing ? " missing" : ""
                }"${balanceTitle}>${escapeHtml(balance.text)}</strong></div>
                <div class="col-action"><button type="button" class="btn expand-btn" data-expand aria-expanded="false" aria-controls="${detailId}">${expandLabel(
                  account,
                )}</button></div>
              </div>
              <div id="${detailId}" class="account-detail" hidden>${detailHtml(
                account,
                servers,
                now,
              )}</div>
            </li>`;
}

function accountsPanelHtml(vm: AdminViewModel, servers: LabelledServer[], now: number): string {
  const rows = vm.accounts
    .map((account, index) => accountRowHtml(account, index, servers, now))
    .join("\n            ");
  return `<h2 class="sr-only" id="account-list-title">账号列表</h2>
        <section class="account-panel" id="accounts" aria-labelledby="account-list-title">
          <div class="list-head" aria-hidden="true">
            <span>账号</span><span>环境</span><span>摘要</span><span class="head-right">余额</span><span class="head-right">操作</span>
          </div>
          <ul class="account-list" id="account-list">
            ${rows}
          </ul>
        </section>`;
}

function notesHtml(options: PageOptions, vm: AdminViewModel): string {
  const errorNotes = options.notes.filter((note) => typeof note === "string" && note.trim() !== "");
  const parts: string[] = [];
  if (errorNotes.length > 0) {
    parts.push(`<p class="notes" role="alert">${errorNotes.map(escapeHtml).join(" ")}</p>`);
  }
  if (vm.excludedServerCount > 0) {
    parts.push(
      `<p class="notes">另有 ${vm.excludedServerCount} 台节点属于已禁用、已合并或缺失账号，未在账号列表展示</p>`,
    );
  }
  return parts.join("\n      ");
}

export interface PageOptions {
  email: string;
  servers: LabelledServer[];
  idleAccounts: LabelledIdleAccount[];
  now: number;
  nonce: string;
  /** 读库失败或未绑定时的说明，按环境列一条。 */
  notes: string[];
  /** 库内未销毁的台数，按环境分开；页面常驻显示，不需要任何外部调用。null 表示该环境读取失败未知。 */
  library: LibraryCounts;
  /** 基础读取失败的环境：其数据不参与列表/计数，SSR 显示未知态。 */
  unavailableEnvs?: EnvName[];
  /** v3 视图参数；SSR 直接按 URL 输出。 */
  view?: ViewId;
  env?: EnvFilter;
  attention?: boolean;
  /** v3 统一账号视图模型；缺失时回退空模型（仅脚本提取等测试场景）。 */
  viewModel?: AdminViewModel;
}

export function renderPage(options: PageOptions): string {
  const vm = options.viewModel ?? emptyViewModel(options);
  const view = vm.view;
  const env = vm.env;
  const attention = vm.attention;
  const counts = countIssues(options.servers, options.now);
  const unavailable = unavailableEnvSet(options.unavailableEnvs);
  const partial = unavailable.size > 0;
  const noAvailableEnv = unavailable.size === 2;
  const isCloud = view === "cloud";
  const accountsTitle = isCloud ? "全部账号" : VIEW_TITLES[view];
  const notes = notesHtml(options, vm);
  return `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Veyl 运维</title>
<style>${CSS}</style>
</head>
<body>
<a class="skip-link" href="#main">跳到主要内容</a>
<div class="app-shell">
  ${sidebarHtml(vm, options.email, partial)}

  <div class="backdrop" id="backdrop"></div>

  <div class="workspace">
    ${appbarHtml(options.email)}

    <main id="main" class="main" tabindex="-1" data-view="${escapeHtml(view)}" data-env="${escapeHtml(env)}" data-attention-filter="${attention ? "1" : "0"}">
      ${bannerHtml(counts, options.library, unavailable)}

      <section data-view-panel="accounts" aria-labelledby="accounts-title"${isCloud ? " hidden" : ""}>
        <header class="page-head">
          <h1 id="accounts-title" tabindex="-1">${escapeHtml(accountsTitle)}</h1>
          <p class="page-desc" id="accounts-desc">${escapeHtml(
            isCloud ? pageDescription("all", vm.counts, unavailable) : pageDescription(view, vm.counts, unavailable),
          )}</p>
          ${noAvailableEnv ? "" : toolbarHtml(vm, unavailable)}
        </header>

        ${emptyStateHtml(vm, unavailable)}

        ${noAvailableEnv ? "" : paginationHtml(vm, "top", partial)}

        ${accountsPanelHtml(vm, options.servers, options.now)}

        ${noAvailableEnv ? "" : paginationHtml(vm, "bottom", partial)}
      </section>

      ${cloudPanelHtml(options.library, !isCloud, unavailable)}

      ${notes}
      <div class="sr-only" id="copy-status" role="status" aria-live="polite" aria-atomic="true"></div>
    </main>
  </div>
</div>
<script nonce="${options.nonce}">
(${consoleClient.toString()})(document, function (url, init) { return fetch(url, init); });
</script>
</body>
</html>`;
}
