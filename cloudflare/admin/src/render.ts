// 第一屏的纯展示层：单位换算、待处理判定、排序、HTML。没有任何 I/O，
// 这样测试可以直接拿 now 固定时间断言排序与缺失值渲染。
//
// 视觉规范见 cloudflare/admin/ui-tokens.md，色值一律取自那里的 token，不新增颜色。

import { consoleClient } from "./client";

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

const CSS = `
:root{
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
  --radius-card:10px; --radius-inner:6px;
}
*,*::before,*::after{box-sizing:border-box}
html,body{margin:0;padding:0}
body{background:var(--bg);color:var(--text-1);font:400 14px/22px var(--font-sans);-webkit-font-smoothing:antialiased}
main{max-width:1240px;margin:0 auto;padding:32px}
h1{margin:0;font-size:18px;line-height:26px;font-weight:600}
.sr-only{position:absolute;width:1px;height:1px;padding:0;margin:-1px;overflow:hidden;clip:rect(0,0,0,0);white-space:nowrap;border:0}
.topbar{display:flex;align-items:baseline;justify-content:space-between;gap:16px;margin-bottom:16px}
.who{display:flex;align-items:center;gap:12px;margin:0;font-size:12px;line-height:16px;font-weight:500;color:var(--text-2)}
.who strong{color:var(--text-1);font-weight:500}
.who a{color:var(--text-2);text-decoration:none}
.who a:hover{text-decoration:underline}
.banner{min-height:40px;display:flex;align-items:center;flex-wrap:wrap;gap:4px 0;padding:6px 2px;font-size:14px;line-height:22px;
  color:var(--text-2);background:transparent;border-bottom:1px solid var(--border)}
.banner.warn{background:var(--state-warn-bg);color:var(--state-warn-text);border-bottom-color:var(--border-strong)}
.banner.danger{background:var(--surface-danger);color:var(--state-danger-text);border-bottom-color:var(--border-strong)}
.banner .sep{margin:0 8px;opacity:.55}
.banner .cloud{margin-left:auto;display:flex;align-items:center;gap:10px;font-size:12px;
  color:var(--text-2);white-space:nowrap}
.cloud-list{margin:12px 0}
.account-toolbar{display:flex;align-items:center;flex-wrap:wrap;gap:10px 16px;margin-top:16px;font-size:13px;line-height:20px}
.toolbar-title{font-weight:600}
.filter-env{display:inline-flex;align-items:center;border:1px solid var(--border-strong);border-radius:var(--radius-inner);overflow:hidden}
.seg-btn{height:30px;padding:0 12px;border:0;border-right:1px solid var(--border-strong);background:var(--surface);
  color:var(--text-2);font:500 13px/28px var(--font-sans);cursor:pointer}
.seg-btn:last-child{border-right:0}
.seg-btn[aria-pressed="true"]{background:var(--action-bg);color:#fff}
.seg-btn[aria-pressed="false"]:hover{background:var(--surface-sunken)}
.seg-btn:focus-visible{outline:2px solid var(--focus);outline-offset:-2px}
.seg-count{margin-left:4px;font-variant-numeric:tabular-nums}
.filter-attention{display:inline-flex;align-items:center;gap:6px;color:var(--text-2);cursor:pointer}
.filter-count{color:var(--text-2);font-size:12px;line-height:16px}
.filter-note{color:var(--text-2);font-size:12px;line-height:16px}
.empty.filter-empty{margin-top:16px}
#accounts{display:flex;flex-direction:column;gap:16px;margin-top:16px}
.account-card{background:var(--surface);border:1px solid var(--border);border-radius:var(--radius-card);overflow:hidden}
.account-head{display:flex;align-items:flex-start;justify-content:space-between;gap:16px;flex-wrap:wrap;
  padding:18px 24px;background:var(--surface-sunken);border-bottom:1px solid var(--border)}
.account-id{flex:1 1 320px;min-width:0}
.account-title-row{display:flex;align-items:center;gap:8px;flex-wrap:wrap}
.account-title-row h2{margin:0;font-size:15px;line-height:22px;font-weight:600;overflow-wrap:anywhere}
.account-meta{display:flex;align-items:center;gap:8px;flex-wrap:wrap;margin:6px 0 0;color:var(--text-2);
  font-size:12px;line-height:16px;font-weight:500}
.account-meta code{overflow-wrap:anywhere}
.account-balance{display:flex;flex-direction:column;align-items:flex-end;gap:2px;flex:0 0 auto;text-align:right}
.balance-label{color:var(--text-2);font-size:12px;line-height:16px;font-weight:500}
.balance-value{font-size:20px;line-height:28px;font-weight:600;font-variant-numeric:tabular-nums}
.balance-meta{color:var(--text-2);font-size:12px;line-height:16px;overflow-wrap:anywhere}
.node-table-wrap{width:100%}
.node-table{width:100%;border-collapse:collapse;font-size:13px;line-height:20px;table-layout:auto}
.node-table th{height:36px;padding:0 12px;text-align:left;font-size:12px;line-height:16px;font-weight:500;
  color:var(--text-2);background:var(--surface-sunken);border-bottom:1px solid var(--border-strong);white-space:nowrap}
.node-table td{height:44px;padding:10px 12px;border-bottom:1px solid var(--border);vertical-align:top;white-space:normal}
.node-table tbody tr:last-child td{border-bottom:0}
.node-table tr.is-failed td{background:var(--surface-danger)}
.node-name{color:var(--text-1);font-size:13px;line-height:20px;font-weight:500;overflow-wrap:anywhere}
.node-meta{display:flex;align-items:baseline;gap:6px;flex-wrap:wrap;margin-top:2px;color:var(--text-3);
  font-size:12px;line-height:18px;min-width:0}
.node-meta .mono{font-size:12px;line-height:18px;overflow-wrap:anywhere}
.node-meta .id{overflow-wrap:anywhere}
.node-meta .plan{color:var(--text-2);overflow-wrap:anywhere}
.node-meta .region{color:var(--text-2);overflow-wrap:anywhere}
.node-meta .failnote{margin-top:0}
.node-meta .sep{opacity:.55}
.cell-address{overflow-wrap:anywhere}
.addr-main{min-width:0}
.addr-secondary{margin-top:2px;color:var(--text-3);overflow-wrap:anywhere}
.cell-action{white-space:nowrap}
.name{color:var(--text-1);font-weight:500}
.mono{font-family:var(--font-mono);font-size:12px;line-height:18px}
.id{color:var(--text-3)}
.dim{color:var(--text-2)}
.text3{color:var(--text-3)}
.missing{color:var(--text-missing)}
.num{font-variant-numeric:tabular-nums}
.warntext{color:var(--state-warn-text)}
.dangertext{color:var(--state-danger-text)}
.failnote{font-family:var(--font-mono);font-size:12px;line-height:18px;color:var(--text-3);margin-top:2px}
.chip{display:inline-block;height:20px;line-height:18px;padding:0 6px;border-radius:4px;font-size:12px;font-weight:500;
  border:1px solid transparent;white-space:nowrap}
.chip-ok{background:var(--state-ok-bg);color:var(--state-ok-text)}
.chip-warn{background:var(--state-warn-bg);color:var(--state-warn-text)}
.chip-danger{background:var(--state-danger-bg);color:var(--state-danger-text)}
.chip-neutral{background:transparent;color:var(--text-2);border-color:var(--border)}
.chip-prod{background:rgba(20,22,28,.10);color:var(--text-1)}
.chip-dev{background:transparent;color:var(--text-2);border-color:var(--border)}
.btn{height:30px;padding:0 12px;border-radius:var(--radius-inner);background:var(--surface);border:1px solid var(--border-strong);
  color:var(--text-1);font:500 13px/28px var(--font-sans);cursor:pointer;transition:background-color 120ms;white-space:nowrap}
.btn:hover:not(:disabled){background:var(--surface-sunken)}
.btn:disabled{background:rgba(20,22,28,.06);color:var(--text-3);cursor:default}
.btn:focus-visible{outline:2px solid var(--focus);outline-offset:2px}
.btn-text{height:24px;padding:0 8px;border-radius:4px;font-size:12px;line-height:22px}
.btn-primary{background:var(--action-bg);border-color:var(--action-bg);color:#fff}
.btn-primary:hover:not(:disabled){background:var(--action-bg-hover);border-color:var(--action-bg-hover)}
.btn-primary:disabled{background:rgba(20,22,28,.06);border-color:rgba(20,22,28,.06);color:var(--text-3)}
.panel-head{display:flex;align-items:center;justify-content:space-between;gap:12px;margin-bottom:8px}
.kv{display:grid;grid-template-columns:minmax(96px,max-content) minmax(0,1fr);gap:2px 16px;font-size:12px;line-height:20px}
.kv .k{color:var(--text-2)}
.kv .v{color:var(--text-1);font-family:var(--font-mono);word-break:break-all}
.kv .v.missing{color:var(--text-missing)}
.kv .v.warntext{color:var(--state-warn-text)}
.kv .v.dangertext{color:var(--state-danger-text)}
.causes{margin:6px 0 0;padding-left:18px;color:var(--text-2);font-size:12px;line-height:20px}
.note{margin:12px 0 0;color:var(--text-2);font-size:13px;line-height:20px}
.empty{margin:0;padding:20px 24px;background:var(--surface);border:1px solid var(--border);border-radius:var(--radius-card)}
.ticket{background:var(--surface);border:1px solid var(--border-strong);border-radius:var(--radius-inner);padding:12px 14px}
.ticket h2,.ticket h3{margin:0;font-size:12px;line-height:16px;font-weight:500;color:var(--text-2)}
.ticket .label{margin:10px 0 6px;font-size:12px;line-height:16px;font-weight:500;color:var(--text-2)}
.ticket .row{display:flex;align-items:flex-start;gap:8px}
.ticket textarea{flex:1;display:block;font-family:var(--font-mono);font-size:12px;line-height:18px;word-break:break-all;
  resize:none;background:var(--surface-sunken);border:1px solid var(--border);padding:10px;min-height:76px;
  color:var(--text-1);user-select:text}
.ticket .err{color:var(--state-danger-text);background:var(--state-danger-bg);font-size:13px;line-height:20px;padding:6px 10px;border-radius:4px}
.health-row td{padding:10px 12px 12px;background:var(--surface)}
.health-panel{background:var(--surface);border:1px solid var(--border-strong);border-radius:var(--radius-inner);padding:12px 14px}
.health-panel .panel-head{display:flex;align-items:center;justify-content:space-between;gap:12px;margin-bottom:8px}
.health-panel h3{margin:0;font-size:12px;line-height:16px;font-weight:500;color:var(--text-2)}
.health-panel .panel-error h4{margin:0 0 6px;font-size:12px;line-height:16px;font-weight:600;color:var(--text-1)}
.health-panel .err{color:var(--state-danger-text);background:var(--state-danger-bg);font-size:13px;line-height:20px;padding:6px 10px;border-radius:4px;margin:0}
.health-panel .note{margin:6px 0 0}
[hidden]{display:none!important}
.idle-accounts{margin-top:16px;background:var(--surface);border:1px solid var(--border);border-radius:var(--radius-card)}
.idle-accounts summary{display:flex;align-items:center;min-height:44px;padding:10px 16px;cursor:pointer;
  color:var(--text-1);font-size:13px;line-height:20px;font-weight:500}
.idle-list{display:flex;flex-direction:column;padding:0 16px 8px}
.idle-row{display:flex;align-items:baseline;gap:6px 12px;flex-wrap:wrap;padding:10px 0;border-top:1px solid var(--border);
  font-size:13px;line-height:20px}
.idle-title{color:var(--text-1);font-weight:500;overflow-wrap:anywhere}
.idle-balance{color:var(--text-2);margin-left:auto;white-space:nowrap}
@media (max-width:1023px){
  main{padding:24px}
  .account-toolbar{gap:8px 12px}
  .account-head{padding:16px}
  .account-balance{align-items:flex-start;text-align:left;flex-basis:100%}
  .node-table,.node-table tbody,.node-table tr,.node-table td{display:block;width:100%}
  .node-table thead{display:none}
  .node-table tbody{display:flex;flex-direction:column}
  .node-table tr.node-row{padding:12px 16px;border-bottom:1px solid var(--border)}
  .node-table tr.node-row:last-child{border-bottom:0}
  .node-table tr.is-failed{background:var(--surface-danger)}
  .node-table tr.is-failed td{background:transparent}
  .node-table tr.node-row td{display:grid;grid-template-columns:88px minmax(0,1fr);gap:8px;align-items:start;
    height:auto;padding:3px 0;border:0;white-space:normal}
  .node-table tr.node-row td::before{content:attr(data-label);font-family:var(--font-sans);color:var(--text-2);font-size:12px;line-height:18px;font-weight:500}
  .node-table tr.node-row td.cell-node{display:block;padding:0 0 8px}
  .node-table tr.node-row td.cell-node::before{display:none}
  .node-table tr.node-row td.cell-action{display:block;padding-top:10px}
  .node-table tr.node-row td.cell-action::before{display:none}
  .node-table tr.node-row td.cell-action .btn{width:100%;height:44px;min-height:44px;line-height:42px}
  .node-table tr.health-row{padding:0 16px 12px;border-bottom:1px solid var(--border);background:var(--surface)}
  .node-table tr.health-row td{display:block;padding:0;border:0;background:transparent}
  .node-table tr:last-child td{border-bottom:0}
  .idle-row{align-items:flex-start}
  .idle-balance{margin-left:0}
}
@media (max-width:639px){
  main{padding:16px}
  .btn,.seg-btn{min-height:44px}
  .seg-btn{height:44px;line-height:42px}
  .btn-text{height:auto;min-height:44px;padding:0 12px}
  .filter-attention{min-height:44px}
  .account-head{padding:16px}
  .idle-row{padding:10px 0}
}
@media (prefers-reduced-motion:reduce){
  .btn{transition:none}
}
`;

export interface LibraryCounts {
  prod: number;
  dev: number;
}

function toolbarHtml(groups: AccountGroup[]): string {
  const all = groups.length;
  const prod = groups.filter((group) => group.env === "prod").length;
  const dev = groups.filter((group) => group.env === "dev").length;
  return `<section class="account-toolbar" aria-label="账号总览筛选">
  <span class="toolbar-title">账号总览</span>
  <div class="filter-env" role="group" aria-label="环境">
    <button type="button" class="seg-btn" id="filter-all" data-filter-env="all" aria-pressed="true">全部<span class="seg-count num">${all}</span></button>
    <button type="button" class="seg-btn" id="filter-prod" data-filter-env="prod" aria-pressed="false">prod<span class="seg-count num">${prod}</span></button>
    <button type="button" class="seg-btn" id="filter-dev" data-filter-env="dev" aria-pressed="false">dev<span class="seg-count num">${dev}</span></button>
  </div>
  <label class="filter-attention"><input type="checkbox" id="filter-attention"> 仅看待处理</label>
  <span class="filter-count num" id="filter-count" aria-live="polite">显示 ${all} / ${all} 个账号</span>
  <span class="filter-note">顶部统计为渲染时全量</span>
</section>
<p class="empty note filter-empty" id="filter-empty" hidden>当前筛选下没有账号。<button type="button" class="btn btn-text" id="filter-clear">清除筛选</button></p>`;
}

function bannerHtml(counts: Counts, library: LibraryCounts): string {
  const parts = [`待处理 ${counts.attention} 台`];
  if (counts.gone > 0) parts.push(`云服务商已删除 ${counts.gone}`);
  if (counts.failed > 0) parts.push(`失败 ${counts.failed}`);
  if (counts.cert > 0) parts.push(`证书 ${counts.cert}`);
  if (counts.stale > 0) parts.push(`失联 ${counts.stale}`);
  if (counts.noVersion > 0) parts.push(`无版本 ${counts.noVersion}`);
  const kind =
    counts.attention === 0 ? "" : counts.gone > 0 || counts.failed > 0 ? " danger" : " warn";
  // 右侧是云上对账：库内台数免费常驻，核对按钮点了才调 DO。
  const cloud =
    `<span class="cloud">` +
    `<span id="cloud-lib" data-total="${library.prod + library.dev}">库内 prod ${library.prod} · dev ${library.dev}</span>` +
    `<span id="cloud-status"></span>` +
    `<button type="button" class="btn" id="cloud-check">核对云上</button>` +
    `<button type="button" class="btn" id="cloud-diff" hidden>找差异</button>` +
    `</span>`;
  return `<section class="banner${kind}" aria-label="问题概览">${parts
    .map((part, index) => (index === 0 ? part : `<span class="sep">·</span>${part}`))
    .join("")}${cloud}</section>`;
}

function rowHtml(server: LabelledServer, now: number): string {
  const issues = issuesOf(server, now);
  const primary = primaryIssue(issues);
  const failed = issues.includes("failed");
  const cert = formatCertExpiry(server.cert_not_after, now);
  const seen = formatLastSeen(server.last_seen_at, now);
  const address = formatNodeAddress(server);
  const chip =
    server.provider_gone_at !== null
      ? { label: "云服务商已删除", kind: "danger" as ChipKind }
      : stateChip(server.state);
  const version = server.agent_version?.trim() ? server.agent_version.trim() : null;

  // 一行最多一个彩色元素；失败行整行变底，其余单元格一律中性。
  const certClass = !failed && primary === "cert" ? (cert.expired ? " dangertext" : " warntext") : "";
  const seenClass = !failed && primary === "stale" ? " warntext" : "";

  const envChip = server.env === "prod" ? "chip-prod" : "chip-dev";
  const failText =
    failed && (server.failure_code || server.failure_stage)
      ? `<span class="sep">·</span><span class="failnote">${escapeHtml(server.failure_code ?? "")}${
          server.failure_stage ? ` · ${escapeHtml(server.failure_stage)}` : ""
        }</span>`
      : "";

  const ip = server.ip?.trim() ?? "";
  const canTicket = Boolean(ip) && server.control_port !== null;
  const target = canTicket ? `https://${ip}:${server.control_port}/mcp` : "";
  const buttonDisabled = canTicket ? "" : ' disabled title="没有 IP 或控制端口，连不上节点"';
  const certCellClass = cert.missing ? "missing" : `text3${certClass}`;
  const seenCellClass = seen.missing ? "missing" : `dim${seenClass}`;
  const addressClass = address.missing ? "mono missing" : "mono dim";

  return `<tr class="node-row${failed ? " is-failed" : ""}">
  <td class="cell-node" data-label="节点"><div class="node-name">${escapeHtml(server.name)}</div><div class="node-meta"><span class="mono id">${escapeHtml(server.id)}</span><span class="sep">·</span>${planHtml(server.plan)}<span class="sep">·</span>${regionHtml(server.region)}${failText}</div></td>
  <td data-label="环境"><span class="chip ${envChip}">${server.env}</span></td>
  <td data-label="状态"><span class="chip chip-${chip.kind}">${escapeHtml(chip.label)}</span></td>
  <td data-label="agent 版本" class="mono ${version ? "dim" : "missing"}">${version ? escapeHtml(version) : "—"}</td>
  <td data-label="节点服务地址" class="${addressClass} cell-address"><div class="addr-main"><span${address.missing ? ' class="missing"' : ""}>${escapeHtml(address.text)}</span>${address.secondary ? `<div class="addr-secondary mono">${escapeHtml(address.secondary)}</div>` : ""}</div></td>
  <td data-label="证书到期 (UTC)" class="num ${certCellClass}">${escapeHtml(cert.text)}</td>
  <td data-label="最后上报" class="num ${seenCellClass}">${escapeHtml(seen.text)}</td>
  <td class="cell-action"><button type="button" class="btn" data-health data-env="${server.env}" data-server="${escapeHtml(
    server.id,
  )}" data-url="${escapeHtml(target)}" data-name="${escapeHtml(server.name)}" aria-expanded="false" aria-label="查看 ${escapeHtml(server.name)} 的健康"${buttonDisabled}>查看健康</button></td>
</tr>`;
}

function accountCardHtml(group: AccountGroup, now: number, index: number): string {
  const status = accountStatusInfo(group.accountStatus, group.accountMergedInto);
  const balance = formatBalance(group.accountBalanceCents);
  const envChip = group.env === "prod" ? "chip-prod" : "chip-dev";
  const titleId = `account-title-${index}`;
  const idHtml =
    group.accountId !== null
      ? `<code class="mono id">${escapeHtml(group.accountId)}</code>`
      : `<span class="mono missing">—</span>`;
  const copyButton =
    group.accountId !== null
      ? ` <button type="button" class="btn btn-text copy-btn" data-copy="${escapeHtml(group.accountId)}">复制</button>`
      : "";
  const statusHtml = status.missing
    ? `<span class="mono missing">—</span>`
    : `<span class="chip chip-${status.kind ?? "neutral"}"${status.title ? ` title="${escapeHtml(status.title)}"` : ""}>${escapeHtml(status.label)}</span>`;
  const attentionCount = group.servers.filter((server) => issuesOf(server, now).length > 0).length;
  const attention =
    attentionCount > 0 && group.topIssue !== null
      ? `<span class="attention ${group.maxRank >= RANK.failed ? "dangertext" : "warntext"}">· ${attentionCount} 台待处理（${escapeHtml(ISSUE_SHORT[group.topIssue])}）</span>`
      : "";
  const balanceTitle = balance.invalid
    ? ` title="余额数据异常（${escapeHtml(String(group.accountBalanceCents))}）"`
    : "";
  const nodeRows = group.servers.map((server) => rowHtml(server, now)).join("\n");

  return `<article class="account-card" data-env="${group.env}" data-account-key="${escapeHtml(group.key)}" data-attention="${group.needsAttention ? "1" : "0"}" aria-labelledby="${titleId}">
  <header class="account-head">
    <div class="account-id">
      <div class="account-title-row"><h2 id="${titleId}">${escapeHtml(group.title)}</h2><span class="chip ${envChip}">${group.env}</span>${statusHtml}</div>
      <p class="account-meta">账号 ID ${idHtml}${copyButton}</p>
    </div>
    <div class="account-balance">
      <span class="balance-label">余额</span>
      <strong class="balance-value num${balance.missing ? " missing" : ""}"${balanceTitle}>${escapeHtml(balance.text)}</strong>
      <span class="balance-meta"><span>${group.servers.length} 台节点</span>${attention ? ` ${attention}` : ""}</span>
    </div>
  </header>
  <div class="node-table-wrap">
    <table class="node-table">
      <caption class="sr-only">${escapeHtml(group.title)} 的节点</caption>
      <thead><tr><th scope="col">节点</th><th scope="col">环境</th><th scope="col">状态</th><th scope="col">agent 版本</th><th scope="col">节点服务地址</th><th scope="col">证书到期 (UTC)</th><th scope="col">最后上报</th><th scope="col">操作</th></tr></thead>
      <tbody>
${nodeRows}
      </tbody>
    </table>
  </div>
</article>`;
}

function idleAccountStatusHtml(account: LabelledIdleAccount): string {
  const status = accountStatusInfo(account.status, account.merged_into);
  if (status.missing) return `<span class="mono missing">—</span>`;
  return `<span class="chip chip-${status.kind ?? "neutral"}"${status.title ? ` title="${escapeHtml(status.title)}"` : ""}>${escapeHtml(status.label)}</span>`;
}

function idleAccountsHtml(accounts: LabelledIdleAccount[]): string {
  if (accounts.length === 0) return "";
  const sorted = [...accounts].sort((a, b) => {
    if (a.env !== b.env) return a.env === "prod" ? -1 : 1;
    const aTitle = accountDisplayTitle(a.email, a.kind);
    const bTitle = accountDisplayTitle(b.email, b.kind);
    if (aTitle !== bTitle) return aTitle < bTitle ? -1 : 1;
    if (a.id !== b.id) return a.id < b.id ? -1 : 1;
    return 0;
  });
  const rows = sorted
    .map((account) => {
      const balance = formatBalance(account.balance_cents);
      const envChip = account.env === "prod" ? "chip-prod" : "chip-dev";
      const balanceTitle = balance.invalid
        ? ` title="余额数据异常（${escapeHtml(String(account.balance_cents))}）"`
        : "";
      return `<div class="idle-row"><span class="idle-title">${escapeHtml(accountDisplayTitle(account.email, account.kind))}</span><span class="chip ${envChip}">${account.env}</span>${idleAccountStatusHtml(account)}<code class="mono id">${escapeHtml(account.id)}</code><span class="idle-balance num${balance.missing ? " missing" : ""}"${balanceTitle}>余额 ${escapeHtml(balance.text)}</span></div>`;
    })
    .join("\n");
  return `<details class="idle-accounts"><summary>无在管节点账号 ${sorted.length} 个</summary><div class="idle-list">${rows}</div></details>`;
}

export interface PageOptions {
  email: string;
  servers: LabelledServer[];
  idleAccounts: LabelledIdleAccount[];
  now: number;
  nonce: string;
  /** 读库失败或未绑定时的说明，按环境列一条。 */
  notes: string[];
  /** 库内未销毁的台数，按环境分开；页面常驻显示，不需要任何外部调用。 */
  library: LibraryCounts;
}

export function renderPage(options: PageOptions): string {
  const counts = countIssues(options.servers, options.now);
  const groups = groupServersByAccount(options.servers, options.now);
  const cards = groups.length
    ? groups
        .map((group, index) => accountCardHtml(group, options.now, index))
        .join("\n")
    : `<p class="empty note">还没有在管节点。</p>`;
  const idle = idleAccountsHtml(options.idleAccounts);
  const notes = options.notes.length
    ? `<p class="note">${options.notes.map((note) => escapeHtml(note)).join(" ")}</p>`
    : "";

  return `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Veyl 运维</title>
<style>${CSS}</style>
</head>
<body>
<main>
  <div class="topbar">
    <h1>Veyl 运维</h1>
    <p class="who"><span>已登录 <strong>${escapeHtml(options.email)}</strong></span><a href="/cdn-cgi/access/logout">退出</a></p>
  </div>
  ${bannerHtml(counts, options.library)}
  <div id="cloud-list" class="ticket cloud-list" hidden></div>
  ${toolbarHtml(groups)}
  <section id="accounts" aria-label="账号总览">
${cards}
  </section>
  ${idle}
  ${notes}
</main>
<script nonce="${options.nonce}">
(${consoleClient.toString()})(document, function (url, init) { return fetch(url, init); });
</script>
</body>
</html>`;
}
