import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { D1Database } from "@cloudflare/workers-types";

import type { Env } from "../src/index";
import { buildViewModelFromLoaded, loadAll } from "../src/index";
import type { ServerRow } from "../src/render";
import {
  ISSUE_RANK,
  PAGE_SIZE,
  PAID_SQL,
  REGION_NAMES_ZH,
  accountLastActivity,
  accountLastRefresh,
  buildAdminViewModel,
  buildDeviceView,
  buildDeviceViews,
  buildIdleAccountView,
  buildViewCounts,
  buildViewSearch,
  buildViewUrl,
  deviceActivity,
  displayTitle,
  formatAppVersion,
  formatDeviceStatus,
  formatPlatform,
  formatRelativeMs,
  formatUtcDate,
  formatUtcDateTime,
  fundingFromFlag,
  highestIssue,
  isMainListAccount,
  normalizePage,
  normalizeSearchQuery,
  normalizeSort,
  normalizeViewQuery,
  parseViewQuery,
  sortIdleAccounts,
  type AccountListItem,
  type DeviceRow,
  type IdleAccountInput,
  type NodeAccountInput,
  type NodeServerInput,
} from "../src/views";

const MINUTE = 60_000;
const HOUR = 3_600_000;
const DAY = 86_400_000;
const NOW = Date.UTC(2026, 11, 31, 12, 0, 0);

function device(overrides: Partial<DeviceRow> = {}): DeviceRow {
  return {
    account_id: "acct_1",
    platform: "macos",
    app_version: "2.1.0",
    created_at: NOW - 30 * DAY,
    last_seen_at: NOW - 2 * HOUR,
    revoked_at: null,
    last_refresh_used_at: NOW - 2 * HOUR,
    last_refresh_created_at: NOW - 2 * HOUR,
    ...overrides,
  };
}

function idle(overrides: Partial<IdleAccountInput> = {}): IdleAccountInput {
  return {
    env: "prod",
    id: "acct_idle",
    kind: "email",
    email: "idle@example.com",
    status: "active",
    mergedInto: null,
    balanceCents: 0,
    funding: "unpaid",
    devices: [],
    ...overrides,
  };
}

function nodeServer(overrides: Partial<NodeServerInput> = {}): NodeServerInput {
  return {
    id: "srv_1",
    name: "alpha",
    ip: "203.0.113.7",
    ipv6: null,
    nodePort: 8443,
    region: "sgp1",
    topIssue: null,
    ...overrides,
  };
}

function nodeAccount(overrides: Partial<NodeAccountInput> = {}): NodeAccountInput {
  return {
    env: "prod",
    key: "prod:acct_1",
    accountId: "acct_1",
    title: "alice@example.com",
    email: "alice@example.com",
    kind: "email",
    accountStatus: "active",
    mergedInto: null,
    funding: "paid",
    balanceCents: 0,
    servers: [nodeServer()],
    ...overrides,
  };
}

function accountKeys(accounts: AccountListItem[]): string[] {
  return accounts.map((account) => account.key);
}

describe("parseViewQuery", () => {
  it("缺省回退 all/all/attention 关、q 空、sort attention、page 1", () => {
    const defaults = { view: "all", env: "all", attention: false, q: "", sort: "attention", page: 1 };
    expect(parseViewQuery("")).toEqual(defaults);
    expect(parseViewQuery("?")).toEqual(defaults);
    expect(parseViewQuery(new URLSearchParams())).toEqual(defaults);
  });

  it("白名单取值原样解析，带不带问号都行", () => {
    expect(parseViewQuery("?view=paid&env=prod&attention=1")).toEqual({
      view: "paid",
      env: "prod",
      attention: true,
      q: "",
      sort: "attention",
      page: 1,
    });
    expect(parseViewQuery("view=unpaid&env=dev")).toEqual({
      view: "unpaid",
      env: "dev",
      attention: false,
      q: "",
      sort: "attention",
      page: 1,
    });
    expect(parseViewQuery(new URLSearchParams("view=paid&attention=1"))).toEqual({
      view: "paid",
      env: "all",
      attention: true,
      q: "",
      sort: "attention",
      page: 1,
    });
  });

  it("非法值回退默认；attention 只认 1", () => {
    expect(parseViewQuery("?view=bogus&env=staging&attention=true")).toEqual({
      view: "all",
      env: "all",
      attention: false,
      q: "",
      sort: "attention",
      page: 1,
    });
    expect(parseViewQuery("?view=paid&env=dev&attention=0")).toEqual({
      view: "paid",
      env: "dev",
      attention: false,
      q: "",
      sort: "attention",
      page: 1,
    });
  });

  it("cloud 视图清掉 env、attention、q、sort、page", () => {
    expect(parseViewQuery("?view=cloud&env=dev&attention=1&q=alice&sort=title&page=3")).toEqual({
      view: "cloud",
      env: "all",
      attention: false,
      q: "",
      sort: "attention",
      page: 1,
    });
  });

  it("q 做 trim 并截到 100 字符；空串视为无搜索", () => {
    expect(parseViewQuery("?q=%20%20Alice%20%20").q).toBe("Alice");
    expect(parseViewQuery("?q=").q).toBe("");
    expect(parseViewQuery("?q=%20%20%20").q).toBe("");
    const long = "a".repeat(120);
    const parsed = parseViewQuery(`?q=${long}`);
    expect(parsed.q).toHaveLength(100);
    expect(parsed.q).toBe("a".repeat(100));
    expect(normalizeSearchQuery(`  ${long}  `)).toHaveLength(100);
    expect(normalizeSearchQuery(null)).toBe("");
  });

  it("sort 只认 title，其他回退 attention", () => {
    expect(parseViewQuery("?sort=title").sort).toBe("title");
    expect(parseViewQuery("?sort=attention").sort).toBe("attention");
    expect(parseViewQuery("?sort=recent").sort).toBe("attention");
    expect(parseViewQuery("?sort=").sort).toBe("attention");
    expect(normalizeSort("bogus")).toBe("attention");
  });

  it("page 只认正整数，非法/缺失回退 1", () => {
    expect(parseViewQuery("?page=3").page).toBe(3);
    expect(parseViewQuery("?page=02").page).toBe(2);
    expect(parseViewQuery("?page=%204%20").page).toBe(4);
    expect(parseViewQuery("?page=0").page).toBe(1);
    expect(parseViewQuery("?page=-2").page).toBe(1);
    expect(parseViewQuery("?page=1.5").page).toBe(1);
    expect(parseViewQuery("?page=abc").page).toBe(1);
    expect(parseViewQuery("?page=").page).toBe(1);
    expect(parseViewQuery("").page).toBe(1);
    expect(normalizePage(0)).toBe(1);
    expect(normalizePage(Number.NaN)).toBe(1);
    expect(normalizePage(5)).toBe(5);
  });

  it("规范化与 URL 构造：默认值省略、非法夹取、cloud 只留 view", () => {
    const defaults = parseViewQuery("");
    expect(buildViewSearch(defaults)).toBe("");
    expect(buildViewUrl(defaults)).toBe("/");
    const full = parseViewQuery("?view=paid&env=prod&q=alice&sort=title&page=2");
    expect(buildViewSearch(full)).toBe("?view=paid&env=prod&q=alice&sort=title&page=2");
    expect(buildViewUrl(full)).toBe("/?view=paid&env=prod&q=alice&sort=title&page=2");
    expect(buildViewUrl(parseViewQuery("?view=unpaid&attention=1"))).toBe("/?view=unpaid&attention=1");
    expect(buildViewUrl(parseViewQuery("?view=cloud&env=dev&attention=1&q=a&sort=title&page=9"))).toBe(
      "/?view=cloud",
    );
    // 超界 page 用 totalPages 夹取，夹到 1 后省略 page
    expect(buildViewUrl(parseViewQuery("?page=99"), 2)).toBe("/?page=2");
    expect(buildViewUrl(parseViewQuery("?page=99"), 1)).toBe("/");
    // 非法 sort/page 规范后省略或回退
    expect(buildViewUrl(parseViewQuery("?sort=bogus&page=abc&env=dev"))).toBe("/?env=dev");
    // 规范化后重新解析应得到同一份查询
    const normalized = normalizeViewQuery(parseViewQuery("?view=paid&env=bad&sort=bad&page=0"));
    expect(normalized).toEqual({
      view: "paid",
      env: "all",
      attention: false,
      q: "",
      sort: "attention",
      page: 1,
    });
    expect(parseViewQuery(buildViewSearch(full))).toEqual(full);
    // q 特殊字符编码后可还原
    const special = { ...defaults, q: "a b&c=d" };
    expect(parseViewQuery(buildViewSearch(special)).q).toBe("a b&c=d");
  });
});

describe("已充值口径与主列表范围", () => {
  it("PAID_SQL 同时包含 topups 与 wallet_ledger 兜底，不看余额、不含 referral", () => {
    const sql = PAID_SQL.toLowerCase();
    expect(sql).toContain("from topups t");
    expect(sql).toContain("t.status = 'paid'");
    expect(sql).toContain("from wallet_ledger w");
    expect(sql).toContain("w.kind = 'topup'");
    expect(sql).toContain("w.amount_cents > 0");
    expect(sql).toContain("ref_type in ('stripe_payment', 'dodo_payment')");
    expect(sql).toContain(" or ");
    expect(sql).not.toContain("balance_cents");
    expect(sql).not.toContain("referral");
  });

  it("fundingFromFlag 映射 SQL 标记；缺失/未知保持 unknown", () => {
    expect(fundingFromFlag(1)).toBe("paid");
    expect(fundingFromFlag(true)).toBe("paid");
    expect(fundingFromFlag(0)).toBe("unpaid");
    expect(fundingFromFlag(false)).toBe("unpaid");
    expect(fundingFromFlag(null)).toBe("unknown");
    expect(fundingFromFlag(undefined)).toBe("unknown");
    expect(fundingFromFlag("paid")).toBe("unknown");
  });

  it("主列表只认 active 且未合并；缺失账号行（status=null）不进主列表", () => {
    expect(isMainListAccount("active", null)).toBe(true);
    expect(isMainListAccount("active", "  ")).toBe(true);
    expect(isMainListAccount("active", "acct_old")).toBe(false);
    expect(isMainListAccount("disabled", null)).toBe(false);
    expect(isMainListAccount(null, null)).toBe(false);
    expect(isMainListAccount(undefined, null)).toBe(false);
  });
});

describe("最后 App 活动与设备字段", () => {
  it("设备活动取 last_seen_at 与两个 refresh MAX 的最大值", () => {
    expect(
      deviceActivity(
        device({
          last_seen_at: 1_000,
          last_refresh_used_at: 3_000,
          last_refresh_created_at: 2_000,
          created_at: 500,
        }),
      ),
    ).toBe(3_000);
    expect(
      deviceActivity(
        device({
          last_seen_at: 5_000,
          last_refresh_used_at: 3_000,
          last_refresh_created_at: 2_000,
          created_at: 500,
        }),
      ),
    ).toBe(5_000);
  });

  it("refresh 被裁剪（两个 MAX 为 null）时用 last_seen_at / created_at 兜底，不返回 0", () => {
    expect(
      deviceActivity(
        device({
          last_seen_at: 4_000,
          last_refresh_used_at: null,
          last_refresh_created_at: null,
        }),
      ),
    ).toBe(4_000);
    expect(
      deviceActivity(
        device({
          last_seen_at: null,
          last_refresh_used_at: null,
          last_refresh_created_at: null,
          created_at: 2_500,
        }),
      ),
    ).toBe(2_500);
    expect(
      deviceActivity(
        device({
          last_seen_at: null,
          last_refresh_used_at: null,
          last_refresh_created_at: null,
          created_at: null,
        }),
      ),
    ).toBeNull();
    expect(
      deviceActivity(
        device({
          last_seen_at: 0,
          last_refresh_used_at: 0,
          last_refresh_created_at: 0,
          created_at: 0,
        }),
      ),
    ).toBeNull();
  });

  it("账号活动取所有设备最大；无设备为 null；最近刷新不拿 last_seen_at 冒充", () => {
    const devices = [
      device({ account_id: "acct_1", last_seen_at: 1_000, last_refresh_used_at: null, last_refresh_created_at: null }),
      device({ account_id: "acct_1", last_seen_at: 2_000, last_refresh_used_at: 5_000, last_refresh_created_at: 3_000 }),
    ];
    expect(accountLastActivity(devices)).toBe(5_000);
    expect(accountLastRefresh(devices)).toBe(5_000);
    expect(accountLastActivity([])).toBeNull();
    expect(accountLastRefresh([])).toBeNull();
    expect(
      accountLastRefresh([
        device({ last_seen_at: 9_000, last_refresh_used_at: null, last_refresh_created_at: null }),
      ]),
    ).toBeNull();
  });

  it("UTC 毫秒格式化：YYYY-MM-DD / YYYY-MM-DD HH:mm UTC；空值 —", () => {
    expect(formatUtcDate(NOW)).toBe("2026-12-31");
    expect(formatUtcDateTime(NOW)).toBe("2026-12-31 12:00 UTC");
    expect(formatUtcDate(Date.UTC(2026, 0, 5, 3, 4))).toBe("2026-01-05");
    expect(formatUtcDateTime(Date.UTC(2026, 0, 5, 3, 4))).toBe("2026-01-05 03:04 UTC");
    expect(formatUtcDate(null)).toBe("—");
    expect(formatUtcDate(undefined)).toBe("—");
    expect(formatUtcDate(Number.NaN)).toBe("—");
    expect(formatUtcDate(0)).toBe("—");
    expect(formatUtcDateTime(null)).toBe("—");
  });

  it("相对时间与现有 admin 口径一致", () => {
    expect(formatRelativeMs(NOW - 30_000, NOW)).toEqual({ text: "刚刚", missing: false });
    expect(formatRelativeMs(NOW - 5 * MINUTE, NOW)).toEqual({ text: "5 分钟前", missing: false });
    expect(formatRelativeMs(NOW - 3 * HOUR, NOW)).toEqual({ text: "3 小时前", missing: false });
    expect(formatRelativeMs(NOW - 2 * DAY, NOW)).toEqual({ text: "2 天前", missing: false });
    expect(formatRelativeMs(NOW + 10_000, NOW)).toEqual({ text: "刚刚", missing: false });
    expect(formatRelativeMs(null, NOW)).toEqual({ text: "—", missing: true });
    expect(formatRelativeMs(0, NOW)).toEqual({ text: "—", missing: true });
  });

  it("平台映射：macos/windows 为主，未知原样，空值缺失", () => {
    expect(formatPlatform("macos")).toEqual({ text: "macOS", known: true, missing: false });
    expect(formatPlatform("windows")).toEqual({ text: "Windows", known: true, missing: false });
    expect(formatPlatform("iOS")).toEqual({ text: "iOS", known: true, missing: false });
    expect(formatPlatform("plan9")).toEqual({ text: "plan9", known: false, missing: false });
    expect(formatPlatform("")).toEqual({ text: "—", known: false, missing: true });
    expect(formatPlatform(null)).toEqual({ text: "—", known: false, missing: true });
  });

  it("App 版本保留 unknown 字面值，空值缺失", () => {
    expect(formatAppVersion("2.1.0")).toEqual({ text: "2.1.0", missing: false, unknown: false });
    expect(formatAppVersion("unknown")).toEqual({ text: "unknown", missing: false, unknown: true });
    expect(formatAppVersion("UNKNOWN")).toEqual({ text: "unknown", missing: false, unknown: true });
    expect(formatAppVersion("")).toEqual({ text: "—", missing: true, unknown: false });
    expect(formatAppVersion(null)).toEqual({ text: "—", missing: true, unknown: false });
  });

  it("撤销状态：有 revoked_at 即已撤销并带 UTC 日期；空为未撤销", () => {
    expect(formatDeviceStatus(null)).toEqual({ revoked: false, text: "未撤销", dateText: null });
    expect(formatDeviceStatus(Date.UTC(2026, 10, 20, 8, 0))).toEqual({
      revoked: true,
      text: "已撤销",
      dateText: "2026-11-20",
    });
    expect(formatDeviceStatus(0)).toEqual({ revoked: true, text: "已撤销", dateText: null });
  });

  it("设备视图不含设备 ID/哈希字段；按最后活动倒序，无活动排后", () => {
    const views = buildDeviceViews(
      [
        device({ platform: "windows", last_seen_at: NOW - 5 * DAY, last_refresh_used_at: null, last_refresh_created_at: null }),
        device({ platform: "macos", last_seen_at: NOW - 2 * HOUR, last_refresh_used_at: NOW - 2 * HOUR }),
        device({ platform: "linux", last_seen_at: null, last_refresh_used_at: null, last_refresh_created_at: null, created_at: null }),
      ],
      NOW,
    );
    expect(views.map((entry) => entry.platform)).toEqual(["macOS", "Windows", "Linux"]);
    expect(views[2].activityAt).toBeNull();
    expect(views[2].lastSeenText).toBe("—");
    expect(views[2].lastRefreshText).toBe("—");
    expect(views[2].createdUtc).toBe("—");
    for (const view of views) {
      expect(Object.keys(view)).not.toContain("id");
      expect(Object.keys(view)).not.toContain("deviceId");
      expect(Object.keys(view)).not.toContain("secretHash");
    }
    const single = buildDeviceView(
      device({ platform: "macos", app_version: "unknown", revoked_at: Date.UTC(2026, 10, 20) }),
      NOW,
    );
    expect(single.platform).toBe("macOS");
    expect(single.appVersion).toBe("unknown");
    expect(single.appVersionUnknown).toBe(true);
    expect(single.revoked).toBe(true);
    expect(single.revokedText).toBe("已撤销");
    expect(single.revokedUtc).toBe("2026-11-20");
  });
});

describe("无节点账号视图与排序", () => {
  it("无设备：活动与刷新为 —，设备数 0；标题回退设备账户", () => {
    const view = buildIdleAccountView(
      idle({ id: "acct_dev", kind: "device", email: null, devices: [] }),
      NOW,
    );
    expect(view.key).toBe("prod:acct_dev");
    expect(view.title).toBe("设备账户");
    expect(view.deviceCount).toBe(0);
    expect(view.devicesUnknown).toBe(false);
    expect(view.devices).toEqual([]);
    expect(view.lastActivityAt).toBeNull();
    expect(view.lastActivityText).toBe("—");
    expect(view.lastActivityUtc).toBe("—");
    expect(view.lastRefreshAt).toBeNull();
    expect(view.lastRefreshText).toBe("—");
    expect(view.lastRefreshUtc).toBe("—");
  });

  it("设备查询失败：devicesUnknown=true、deviceCount=null，不显示 0 台", () => {
    const view = buildIdleAccountView(
      idle({ id: "acct_fail", devices: [], devicesUnknown: true }),
      NOW,
    );
    expect(view.devicesUnknown).toBe(true);
    expect(view.deviceCount).toBeNull();
    expect(view.devices).toEqual([]);
    expect(view.lastActivityAt).toBeNull();
    expect(view.lastActivityText).toBe("—");
    expect(view.lastActivityUtc).toBe("—");
    expect(view.lastRefreshAt).toBeNull();
    expect(view.lastRefreshText).toBe("—");
  });

  it("有设备：活动取最大、最近刷新独立计算，标题优先邮箱", () => {
    const view = buildIdleAccountView(
      idle({
        id: "acct_1",
        devices: [
          device({ last_seen_at: NOW - 2 * HOUR, last_refresh_used_at: NOW - 3 * HOUR, last_refresh_created_at: NOW - 4 * HOUR }),
          device({ platform: "windows", last_seen_at: NOW - 5 * HOUR, last_refresh_used_at: null, last_refresh_created_at: null }),
        ],
      }),
      NOW,
    );
    expect(view.title).toBe("idle@example.com");
    expect(view.deviceCount).toBe(2);
    expect(view.devicesUnknown).toBe(false);
    expect(view.lastActivityAt).toBe(NOW - 2 * HOUR);
    expect(view.lastActivityText).toBe("2 小时前");
    expect(view.lastActivityUtc).toBe("2026-12-31 10:00 UTC");
    expect(view.lastRefreshAt).toBe(NOW - 3 * HOUR);
    expect(view.lastRefreshText).toBe("3 小时前");
    expect(view.devices.map((entry) => entry.platform)).toEqual(["macOS", "Windows"]);
  });

  it("排序：活动降序 → 标题 → 账号 ID → prod 先于 dev → key", () => {
    const accounts: IdleAccountInput[] = [
      idle({ id: "acct_none", email: "none@example.com", devices: [] }),
      idle({ id: "acct_b", email: "b@example.com", env: "dev", devices: [device({ last_seen_at: NOW - 2 * HOUR })] }),
      idle({ id: "acct_a", email: "b@example.com", env: "prod", devices: [device({ last_seen_at: NOW - 2 * HOUR })] }),
      idle({ id: "acct_z", email: "a@example.com", devices: [device({ last_seen_at: NOW - 2 * HOUR })] }),
      idle({ id: "acct_recent", email: "z@example.com", devices: [device({ last_seen_at: NOW - 1 * HOUR })] }),
      idle({ id: "acct_same", email: "same@example.com", env: "dev", devices: [device({ last_seen_at: NOW - 3 * HOUR })] }),
      idle({ id: "acct_same", email: "same@example.com", env: "prod", devices: [device({ last_seen_at: NOW - 3 * HOUR })] }),
      idle({ id: "acct_2", email: "tie@example.com", devices: [device({ last_seen_at: NOW - 4 * HOUR })] }),
      idle({ id: "acct_1", email: "tie@example.com", devices: [device({ last_seen_at: NOW - 4 * HOUR })] }),
    ];
    const sorted = sortIdleAccounts(accounts);
    expect(
      sorted.map((account) => `${account.env}:${account.id}:${account.email}`),
    ).toEqual([
      "prod:acct_recent:z@example.com",
      "prod:acct_z:a@example.com",
      "prod:acct_a:b@example.com",
      "dev:acct_b:b@example.com",
      "prod:acct_same:same@example.com",
      "dev:acct_same:same@example.com",
      "prod:acct_1:tie@example.com",
      "prod:acct_2:tie@example.com",
      "prod:acct_none:none@example.com",
    ]);
    expect(displayTitle(null, "device")).toBe("设备账户");
    expect(displayTitle(null, "email")).toBe("未知账户");
  });
});

describe("视图计数与模型", () => {
  it("buildViewCounts 按 funding 与环境分开计数，unknown 不并入 unpaid", () => {
    const counts = buildViewCounts([
      { env: "prod", funding: "paid" },
      { env: "prod", funding: "unpaid" },
      { env: "dev", funding: "paid" },
      { env: "dev", funding: "unknown" },
    ]);
    expect(counts).toEqual({
      all: 4,
      paid: 2,
      unpaid: 1,
      unknown: 1,
      byEnv: {
        all: { all: 4, paid: 2, unpaid: 1, unknown: 1 },
        prod: { all: 2, paid: 1, unpaid: 1, unknown: 0 },
        dev: { all: 2, paid: 1, unpaid: 0, unknown: 1 },
      },
    });
  });

  it("主列表过滤 disabled/已合并/缺失账号，排除的服务器计数保留；prod/dev 同 ID 不混", () => {
    const model = buildAdminViewModel({
      view: "all",
      env: "all",
      attention: false,
      now: NOW,
      nodeAccounts: [
        nodeAccount({ env: "prod", key: "prod:acct_p", accountId: "acct_p", title: "alice@example.com", funding: "paid" }),
        nodeAccount({ env: "prod", key: "prod:acct_u", accountId: "acct_u", title: "bob@example.com", funding: "unpaid" }),
        nodeAccount({
          env: "prod",
          key: "prod:acct_dis",
          accountId: "acct_dis",
          accountStatus: "disabled",
          servers: [nodeServer({ id: "s1" }), nodeServer({ id: "s2" })],
        }),
        nodeAccount({
          env: "prod",
          key: "prod:acct_merge",
          accountId: "acct_merge",
          accountStatus: "disabled",
          mergedInto: "acct_p",
          servers: [nodeServer({ id: "s3" })],
        }),
        nodeAccount({
          env: "dev",
          key: "dev:",
          accountId: null,
          accountStatus: null,
          title: "未知账户",
          email: null,
          kind: null,
          servers: [nodeServer({ id: "s4" }), nodeServer({ id: "s5" }), nodeServer({ id: "s6" })],
        }),
        nodeAccount({ env: "dev", key: "dev:acct_d", accountId: "acct_d", title: "carol@example.com", funding: "paid" }),
      ],
      idleAccounts: [
        idle({ env: "prod", id: "acct_same", email: "same@example.com", funding: "paid", devices: [] }),
        idle({ env: "dev", id: "acct_same", email: "same@example.com", funding: "unpaid", devices: [] }),
        idle({ env: "prod", id: "acct_merged", status: "disabled", mergedInto: "acct_p", funding: "paid" }),
      ],
    });
    // 统一列表默认排序：有节点（标题）→ 无节点（活动降序 → 标题）
    expect(accountKeys(model.accounts)).toEqual([
      "prod:acct_p",
      "prod:acct_u",
      "dev:acct_d",
      "prod:acct_same",
      "dev:acct_same",
    ]);
    expect(model.accounts.map((account) => account.type)).toEqual([
      "node",
      "node",
      "node",
      "idle",
      "idle",
    ]);
    expect(model.excludedServerCount).toBe(6);
    expect(model.excludedByEnv).toEqual({ prod: 3, dev: 3 });
    expect(model.counts).toEqual({
      all: 5,
      paid: 3,
      unpaid: 2,
      unknown: 0,
      byEnv: {
        all: { all: 5, paid: 3, unpaid: 2, unknown: 0 },
        prod: { all: 3, paid: 2, unpaid: 1, unknown: 0 },
        dev: { all: 2, paid: 1, unpaid: 1, unknown: 0 },
      },
    });
    expect(model.envCounts).toEqual({ all: 5, prod: 3, dev: 2 });
    expect(model.view).toBe("all");
    expect(model.env).toBe("all");
    expect(model.attention).toBe(false);
    expect(model.q).toBe("");
    expect(model.sort).toBe("attention");
    expect(model.pageInfo).toEqual({
      page: 1,
      pageSize: PAGE_SIZE,
      total: 5,
      totalPages: 1,
      start: 1,
      end: 5,
    });
  });

  it("view/env/attention 过滤账号，但侧栏 counts 与 envCounts 口径各自独立", () => {
    const nodeAccounts = [
      nodeAccount({
        env: "prod",
        key: "prod:acct_p",
        accountId: "acct_p",
        title: "alice@example.com",
        funding: "paid",
        servers: [nodeServer({ id: "s1", topIssue: "cert" })],
      }),
      nodeAccount({
        env: "prod",
        key: "prod:acct_u",
        accountId: "acct_u",
        title: "bob@example.com",
        funding: "unpaid",
      }),
      nodeAccount({
        env: "dev",
        key: "dev:acct_unk",
        accountId: "acct_unk",
        title: "unknown@example.com",
        funding: "unknown",
        servers: [nodeServer({ id: "s2", topIssue: "gone" })],
      }),
    ];
    const idleAccounts = [
      idle({ env: "prod", id: "acct_i_paid", email: "idle-paid@example.com", funding: "paid" }),
      idle({ env: "dev", id: "acct_i_unpaid", email: "idle-unpaid@example.com", funding: "unpaid" }),
      idle({ env: "dev", id: "acct_i_unknown", email: "idle-unknown@example.com", funding: "unknown" }),
    ];
    const base = {
      view: "paid" as const,
      env: "prod" as const,
      attention: true,
      nodeAccounts,
      idleAccounts,
      now: NOW,
    };
    const paidProd = buildAdminViewModel(base);
    // view=paid + env=prod + attention：只留 prod 且待处理且已充值的有节点账号
    expect(accountKeys(paidProd.accounts)).toEqual(["prod:acct_p"]);
    // 侧栏 counts 全量（不受 view/env/attention/q 影响），unknown 不并入 unpaid
    expect(paidProd.counts).toEqual({
      all: 6,
      paid: 2,
      unpaid: 2,
      unknown: 2,
      byEnv: {
        all: { all: 6, paid: 2, unpaid: 2, unknown: 2 },
        prod: { all: 3, paid: 2, unpaid: 1, unknown: 0 },
        dev: { all: 3, paid: 0, unpaid: 1, unknown: 2 },
      },
    });
    // envCounts：view=paid + q 为空，忽略 env 与 attention；prod 2 / dev 0
    expect(paidProd.envCounts).toEqual({ all: 2, prod: 2, dev: 0 });

    const unpaidProd = buildAdminViewModel({ ...base, view: "unpaid", attention: false });
    // unknown 不冒充 unpaid
    expect(accountKeys(unpaidProd.accounts)).toEqual(["prod:acct_u"]);
    expect(unpaidProd.envCounts).toEqual({ all: 2, prod: 1, dev: 1 });

    const paidSearch = buildAdminViewModel({ ...base, env: "all", attention: false, q: "idle-paid" });
    expect(accountKeys(paidSearch.accounts)).toEqual(["prod:acct_i_paid"]);
    expect(paidSearch.envCounts).toEqual({ all: 1, prod: 1, dev: 0 });

    const cloud = buildAdminViewModel({ ...base, view: "cloud", env: "all", attention: false });
    expect(cloud.accounts).toEqual([]);
    expect(cloud.pageInfo).toEqual({
      page: 1,
      pageSize: PAGE_SIZE,
      total: 0,
      totalPages: 1,
      start: 0,
      end: 0,
    });
    expect(cloud.envCounts).toEqual({ all: 0, prod: 0, dev: 0 });
    expect(cloud.counts.all).toBe(6);
  });
});

// ---------- loadAll / worker 集成（自建 FakeDb 认识 B1 新查询） ----------

interface FakeAccount {
  id: string;
  kind: string;
  email: string | null;
  status?: string;
  merged_into?: string | null;
  balance_cents?: number | null;
}

interface FakeServer extends ServerRow {
  destroyed_at: number | null;
}

interface FakeDeviceSeed {
  account_id: string;
  platform: string;
  app_version: string;
  created_at: number;
  last_seen_at: number | null;
  revoked_at: number | null;
  used_at: number | null;
  refresh_created_at: number | null;
}

class ViewsFakeDb {
  servers: FakeServer[] = [];
  accounts: FakeAccount[] = [];
  devices: FakeDeviceSeed[] = [];
  paid = new Set<string>();
  failFunding = false;
  failDevices = false;
  failAccounts = false;
  failServers = false;
  queries: string[] = [];

  prepare(sql: string) {
    const norm = sql.replace(/\s+/g, " ").trim().toLowerCase();
    this.queries.push(sql);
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
                balance_cents: account.balance_cents ?? 0,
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
        if (
          norm.startsWith("select t.account_id as account_id") &&
          norm.includes("max(t.activity_at)")
        ) {
          const byAccount = new Map<string, number | null>();
          for (const entry of db.devices) {
            const values = [entry.last_seen_at, entry.used_at, entry.refresh_created_at].filter(
              (value): value is number =>
                typeof value === "number" && Number.isFinite(value) && value > 0,
            );
            const at: number | null =
              values.length > 0
                ? Math.max(...values)
                : typeof entry.created_at === "number" && entry.created_at > 0
                  ? entry.created_at
                  : null;
            const prev = byAccount.get(entry.account_id);
            if (prev === undefined) byAccount.set(entry.account_id, at);
            else if (at !== null && (prev === null || at > prev)) byAccount.set(entry.account_id, at);
          }
          return {
            results: [...byAccount.entries()].map(([account_id, last_activity_at]) => ({
              account_id,
              last_activity_at,
            })),
          };
        }
        if (norm.startsWith("select d.account_id") && norm.includes("left join refresh_tokens r")) {
          if (db.failDevices) throw new Error("devices read failed");
          const ids = statement.args as string[];
          return {
            results: db.devices
              .filter((entry) => ids.includes(entry.account_id))
              .map((entry) => ({
                account_id: entry.account_id,
                platform: entry.platform,
                app_version: entry.app_version,
                created_at: entry.created_at,
                last_seen_at: entry.last_seen_at,
                revoked_at: entry.revoked_at,
                last_refresh_used_at: entry.used_at,
                last_refresh_created_at: entry.refresh_created_at,
              })),
          };
        }
        throw new Error(`unexpected all(): ${norm}`);
      },
      async first() {
        throw new Error(`unexpected first(): ${norm}`);
      },
      async run() {
        throw new Error(`unexpected run(): ${norm}`);
      },
    };
    return statement;
  }
}

function serverRow(overrides: Partial<FakeServer> = {}): FakeServer {
  return {
    id: "srv_1",
    name: "alpha",
    state: "active",
    agent_version: "0.1.9",
    ip: "203.0.113.7",
    ipv6: null,
    node_port: 8443,
    control_port: 32100,
    cert_not_after: Math.floor((NOW + 60 * DAY) / 1000),
    last_seen_at: NOW - HOUR,
    provider_gone_at: null,
    failure_code: null,
    failure_stage: null,
    plan: "s-1vcpu-1gb",
    region: "sgp1",
    account_id: "acct_p",
    account_email: null,
    account_kind: null,
    account_status: "active",
    account_balance_cents: 0,
    account_merged_into: null,
    destroyed_at: null,
    ...overrides,
  };
}

function envWith(prod: ViewsFakeDb, dev: ViewsFakeDb = new ViewsFakeDb()): Env {
  return {
    ACCESS_TEAM_DOMAIN: TEAM_DOMAIN,
    ACCESS_AUD: AUD,
    DB_PROD: prod as unknown as D1Database,
    DB_DEV: dev as unknown as D1Database,
  };
}

describe("loadAll：批量查询、口径与读库失败", () => {
  it("每环境一次 funding + 一次 devices 聚合，不 N+1，不查敏感字段/设备 ID/mobile_tokens", async () => {
    const prod = new ViewsFakeDb();
    prod.accounts.push(
      { id: "acct_p", email: "p@example.com", kind: "email" },
      { id: "acct_u", email: "u@example.com", kind: "email" },
      { id: "acct_i1", email: "i1@example.com", kind: "email" },
      { id: "acct_i2", email: "i2@example.com", kind: "email" },
      { id: "acct_dis", email: "dis@example.com", kind: "email", status: "disabled" },
      { id: "acct_merge", email: "old@example.com", kind: "device", status: "disabled", merged_into: "acct_p" },
    );
    prod.servers.push(
      serverRow({ id: "srv_p", account_id: "acct_p", destroyed_at: null }),
      serverRow({ id: "srv_u", account_id: "acct_u", destroyed_at: null }),
      serverRow({ id: "srv_dis", account_id: "acct_dis", destroyed_at: null }),
      serverRow({ id: "srv_merge", account_id: "acct_merge", destroyed_at: null }),
    );
    prod.paid.add("acct_p");
    prod.paid.add("acct_i1");
    prod.devices.push(
      {
        account_id: "acct_i1",
        platform: "macos",
        app_version: "2.1.0",
        created_at: NOW - 30 * DAY,
        last_seen_at: NOW - 2 * HOUR,
        revoked_at: null,
        used_at: NOW - 30 * MINUTE,
        refresh_created_at: NOW - 3 * HOUR,
      },
      {
        account_id: "acct_i1",
        platform: "windows",
        app_version: "unknown",
        created_at: NOW - 10 * DAY,
        last_seen_at: null,
        revoked_at: null,
        used_at: null,
        refresh_created_at: null,
      },
    );

    const dev = new ViewsFakeDb();
    dev.accounts.push(
      { id: "acct_d", email: "d@example.com", kind: "email" },
      { id: "acct_i1", email: "i1-dev@example.com", kind: "email" },
      { id: "acct_i3", email: "i3@example.com", kind: "email" },
    );
    dev.servers.push(serverRow({ id: "srv_d", account_id: "acct_d", destroyed_at: null }));
    dev.paid.add("acct_d");
    dev.paid.add("acct_i3");
    dev.devices.push({
      account_id: "acct_i1",
      platform: "windows",
      app_version: "2.0.3",
      created_at: NOW - 20 * DAY,
      last_seen_at: NOW - 2 * HOUR,
      revoked_at: null,
      used_at: NOW - 2 * HOUR,
      refresh_created_at: NOW - 2 * HOUR,
    });

    const data = await loadAll(envWith(prod, dev));
    expect(data.unavailableEnvs).toEqual([]);
    expect(data.notes).toEqual([]);
    // 2 servers + 2 idle accounts + 2 funding + 2 活动聚合 + 2 当前页设备 = 10（不按账号 N+1）
    expect(prod.queries.length + dev.queries.length).toBe(10);
    expect(prod.queries.length + dev.queries.length).toBeGreaterThanOrEqual(6);
    expect(prod.queries.length + dev.queries.length).toBeLessThanOrEqual(10);
    const allQueries = [...prod.queries, ...dev.queries];
    const serverQueries = allQueries.filter((sql) =>
      sql.toLowerCase().startsWith("select s.id, s.name, s.state"),
    );
    expect(serverQueries).toHaveLength(2);
    for (const sql of serverQueries) expect(sql).toContain(PAID_SQL);
    const fundingQueries = allQueries.filter((sql) =>
      sql.toLowerCase().startsWith("select a.id as account_id"),
    );
    expect(fundingQueries).toHaveLength(2);
    for (const sql of fundingQueries) {
      expect(sql).toContain(PAID_SQL);
      const lower = sql.toLowerCase();
      expect(lower).not.toContain("balance_cents");
      expect(lower).not.toContain("referral");
      // 每环境一条无参数查询，不按账号 ID 分块、不拼 IN 列表（PAID_SQL 内的 ref_type IN 不算）
      expect(lower).not.toContain("a.id in (");
      expect(lower).not.toContain("?");
      expect(lower).not.toContain("where a.id in");
    }
    const activityQueries = allQueries.filter((sql) =>
      sql.toLowerCase().startsWith("select t.account_id as account_id"),
    );
    expect(activityQueries).toHaveLength(2);
    for (const sql of activityQueries) {
      const lower = sql.toLowerCase();
      expect(lower).toContain("max(t.activity_at)");
      expect(lower).toContain("left join refresh_tokens r");
      expect(lower).toContain("max(r.used_at)");
      expect(lower).toContain("max(r.created_at)");
      expect(lower).toContain("d.created_at");
      // 只返回 account_id + 最近活动时间，不取设备明细/id/敏感列
      expect(lower).not.toContain("secret_hash");
      expect(lower).not.toContain("mobile_tokens");
      expect(lower).not.toContain("hash");
      expect(lower).not.toContain("select d.id");
      expect(lower).not.toContain("d.id as");
      expect(lower).not.toContain("platform");
      expect(lower).not.toContain("app_version");
      expect(lower).not.toContain("revoked_at");
    }
    const deviceQueries = allQueries.filter((sql) =>
      sql.toLowerCase().startsWith("select d.account_id") &&
      sql.toLowerCase().includes("left join refresh_tokens r"),
    );
    expect(deviceQueries).toHaveLength(2);
    for (const sql of deviceQueries) {
      const lower = sql.toLowerCase();
      expect(lower).toContain("max(r.used_at)");
      expect(lower).toContain("max(r.created_at)");
      expect(lower).not.toContain("secret_hash");
      expect(lower).not.toContain("mobile_tokens");
      expect(lower).not.toContain("hash");
      expect(lower).not.toContain("select d.id");
      expect(lower).not.toContain("d.id as");
    }

    const paidRow = data.rows.find((row) => row.id === "srv_p");
    const unpaidRow = data.rows.find((row) => row.id === "srv_u");
    expect(paidRow?.account_funding).toBe("paid");
    expect(unpaidRow?.account_funding).toBe("unpaid");
    expect(data.idleFunding.get("prod:acct_i1")).toBe("paid");
    expect(data.idleFunding.get("prod:acct_i2")).toBe("unpaid");
    expect(data.idleFunding.get("dev:acct_i1")).toBe("unpaid");
    expect(data.idleFunding.get("dev:acct_i3")).toBe("paid");
    const prodDevices = data.idleDevices.get("prod:acct_i1") ?? [];
    expect(prodDevices).toHaveLength(2);
    for (const row of prodDevices) {
      expect(Object.keys(row)).not.toContain("id");
      expect(Object.keys(row)).not.toContain("secret_hash");
    }

    const model = buildViewModelFromLoaded(data, parseViewQuery("?view=paid&env=prod"), NOW);
    // 统一列表：prod 已充值 → 有节点 acct_p + 无节点 acct_i1
    expect(accountKeys(model.accounts)).toEqual(["prod:acct_p", "prod:acct_i1"]);
    expect(model.accounts.map((account) => account.type)).toEqual(["node", "idle"]);
    expect(model.excludedServerCount).toBe(2);
    expect(model.excludedByEnv).toEqual({ prod: 2, dev: 0 });
    expect(model.counts).toEqual({
      all: 7,
      paid: 4,
      unpaid: 3,
      unknown: 0,
      byEnv: {
        all: { all: 7, paid: 4, unpaid: 3, unknown: 0 },
        prod: { all: 4, paid: 2, unpaid: 2, unknown: 0 },
        dev: { all: 3, paid: 2, unpaid: 1, unknown: 0 },
      },
    });
    expect(model.envCounts).toEqual({ all: 4, prod: 2, dev: 2 });

    const allModel = buildViewModelFromLoaded(data, parseViewQuery(""), NOW);
    const prodIdle = allModel.accounts.find((account) => account.key === "prod:acct_i1");
    const devIdle = allModel.accounts.find((account) => account.key === "dev:acct_i1");
    expect(prodIdle?.type).toBe("idle");
    expect(devIdle?.type).toBe("idle");
    if (prodIdle?.type === "idle" && devIdle?.type === "idle") {
      expect(prodIdle.funding).toBe("paid");
      expect(devIdle.funding).toBe("unpaid");
      expect(prodIdle.lastActivityAt).toBe(NOW - 30 * MINUTE);
      expect(prodIdle.lastRefreshAt).toBe(NOW - 30 * MINUTE);
      expect(prodIdle.devices[1].appVersion).toBe("unknown");
    }
    const prodNoDevice = allModel.accounts.find((account) => account.key === "prod:acct_i2");
    expect(prodNoDevice?.type).toBe("idle");
    if (prodNoDevice?.type === "idle") {
      expect(prodNoDevice.lastActivityText).toBe("—");
      expect(prodNoDevice.devicesUnknown).toBe(false);
      expect(prodNoDevice.deviceCount).toBe(0);
    }
  });

  it("funding/devices 查询失败各自独立记 notes，不误判未充值、不伤已有服务器数据", async () => {
    const prod = new ViewsFakeDb();
    prod.accounts.push(
      { id: "acct_p", email: "p@example.com", kind: "email" },
      { id: "acct_i1", email: "i1@example.com", kind: "email" },
    );
    prod.servers.push(serverRow({ id: "srv_p", account_id: "acct_p", destroyed_at: null }));
    prod.paid.add("acct_p");
    prod.failFunding = true;
    prod.failDevices = true;

    const data = await loadAll(envWith(prod));
    expect(data.unavailableEnvs).toEqual([]);
    expect(data.rows.map((row) => row.id)).toEqual(["srv_p"]);
    expect(data.rows[0].account_funding).toBe("paid");
    expect(data.idleAccounts.map((account) => account.id)).toEqual(["acct_i1"]);
    expect(data.idleDevicesFailed.has("prod")).toBe(true);
    expect(data.notes).toHaveLength(2);
    expect(data.notes[0]).toContain("prod 读取无节点账号充值标记失败");
    expect(data.notes[1]).toContain("prod 读取无节点账号设备活动失败");
    expect(data.notes.join(" ")).not.toContain("$0.00");

    const model = buildViewModelFromLoaded(data, parseViewQuery(""), NOW);
    const idleView = model.accounts.find((account) => account.key === "prod:acct_i1");
    expect(idleView?.type).toBe("idle");
    if (idleView?.type === "idle") {
      expect(idleView.funding).toBe("unknown");
      expect(idleView.devices).toEqual([]);
      expect(idleView.devicesUnknown).toBe(true);
      expect(idleView.deviceCount).toBeNull();
      expect(idleView.lastActivityAt).toBeNull();
    }
    expect(model.counts.paid).toBe(1);
    expect(model.counts.unpaid).toBe(0);
    expect(model.counts.unknown).toBe(1);
    expect(model.envCounts).toEqual({ all: 2, prod: 2, dev: 0 });
  });
});

// ---------- B1.5 搜索 / 排序 / 分页与查询约束 ----------

describe("B1.5 搜索、排序、分页", () => {
  function searchFixture() {
    const nodeAccounts = [
      nodeAccount({
        env: "prod",
        key: "prod:acct_1",
        accountId: "acct_1",
        title: "alice@example.com",
        email: "alice@example.com",
        balanceCents: 12345,
        funding: "paid",
        servers: [
          nodeServer({
            id: "srv_tokyo",
            name: "Tokyo Alpha",
            ip: "203.0.113.7",
            ipv6: "2001:db8::1",
            nodePort: 8443,
            region: "sgp1",
          }),
        ],
      }),
      nodeAccount({
        env: "dev",
        key: "dev:acct_2",
        accountId: "acct_2",
        title: "bob@example.com",
        email: "bob@example.com",
        balanceCents: 500,
        funding: "unpaid",
        servers: [
          nodeServer({
            id: "srv_paris",
            name: "Paris Beta",
            ip: null,
            ipv6: "2001:db8::2",
            nodePort: 9443,
            region: "fra1",
            topIssue: "cert",
          }),
        ],
      }),
    ];
    const idleAccounts = [
      idle({
        env: "prod",
        id: "acct_dev",
        kind: "device",
        email: null,
        balanceCents: 777,
        funding: "unpaid",
        devices: [device({ account_id: "acct_dev", platform: "macos", app_version: "2.1.0" })],
      }),
      idle({
        env: "dev",
        id: "acct_carol",
        kind: "email",
        email: "carol@example.com",
        balanceCents: 0,
        funding: "paid",
        devices: [],
      }),
    ];
    return { nodeAccounts, idleAccounts };
  }

  function keysForSearch(q: string, overrides: { env?: "all" | "prod" | "dev" } = {}): string[] {
    const fixture = searchFixture();
    return accountKeys(
      buildAdminViewModel({
        view: "all",
        env: overrides.env ?? "all",
        attention: false,
        q,
        ...fixture,
        now: NOW,
      }).accounts,
    );
  }

  it("搜索匹配：邮箱/无邮箱回退标题、账号 ID、节点名/ID/IP/IPv6/格式化地址/地区中英文，大小写不敏感", () => {
    expect(keysForSearch("ALICE")).toEqual(["prod:acct_1"]);
    expect(keysForSearch("  Alice  ")).toEqual(["prod:acct_1"]);
    expect(keysForSearch("设备账户")).toEqual(["prod:acct_dev"]);
    expect(keysForSearch("acct_2")).toEqual(["dev:acct_2"]);
    expect(keysForSearch("tokyo")).toEqual(["prod:acct_1"]);
    expect(keysForSearch("SRV_PARIS")).toEqual(["dev:acct_2"]);
    expect(keysForSearch("203.0.113.7")).toEqual(["prod:acct_1"]);
    expect(keysForSearch("2001:db8::1")).toEqual(["prod:acct_1"]);
    expect(keysForSearch("2001:db8::2")).toEqual(["dev:acct_2"]);
    expect(keysForSearch("203.0.113.7:8443")).toEqual(["prod:acct_1"]);
    expect(keysForSearch("[2001:db8::2]:9443")).toEqual(["dev:acct_2"]);
    expect(keysForSearch("新加坡")).toEqual(["prod:acct_1"]);
    expect(keysForSearch("SGP1")).toEqual(["prod:acct_1"]);
    expect(keysForSearch("法兰克福")).toEqual(["dev:acct_2"]);
    expect(keysForSearch("fra1")).toEqual(["dev:acct_2"]);
    expect(REGION_NAMES_ZH.sgp1).toBe("新加坡 1");
    expect(keysForSearch("carol@example.com", { env: "prod" })).toEqual([]);
    expect(keysForSearch("alice@example.com", { env: "dev" })).toEqual([]);
  });

  it("搜索不匹配余额、充值状态、节点状态/版本、平台/App 版本、设备 ID、任何哈希", () => {
    for (const q of [
      "12345",
      "777",
      "$123.45",
      "paid",
      "unpaid",
      "unknown",
      "active",
      "cert",
      "no_version",
      "0.1.9",
      "2.1.0",
      "macos",
      "revoked",
      "secret",
      "hash",
      "token",
      "device_secret",
    ]) {
      expect(keysForSearch(q)).toEqual([]);
    }
  });

  it("attention 排序：待处理节点（严重度降序）→ 其他有节点（标题）→ 无节点（活动降序、无活动排后）", () => {
    const nodeAccounts = [
      nodeAccount({
        key: "prod:n_gone",
        accountId: "n_gone",
        title: "zeta@example.com",
        servers: [nodeServer({ id: "s1", topIssue: "gone" })],
      }),
      nodeAccount({
        key: "prod:n_gone_2",
        accountId: "n_gone_2",
        title: "aaa@example.com",
        servers: [nodeServer({ id: "s1b", topIssue: "gone" })],
      }),
      nodeAccount({
        key: "prod:n_failed",
        accountId: "n_failed",
        title: "alpha@example.com",
        servers: [nodeServer({ id: "s2", topIssue: "failed" })],
      }),
      nodeAccount({
        key: "prod:n_cert",
        accountId: "n_cert",
        title: "beta@example.com",
        servers: [
          nodeServer({ id: "s3", topIssue: "cert" }),
          nodeServer({ id: "s3b", topIssue: "stale" }),
        ],
      }),
      nodeAccount({
        key: "prod:n_stale",
        accountId: "n_stale",
        title: "gamma@example.com",
        servers: [nodeServer({ id: "s4", topIssue: "stale" })],
      }),
      nodeAccount({
        key: "prod:n_noversion",
        accountId: "n_noversion",
        title: "delta@example.com",
        servers: [nodeServer({ id: "s5", topIssue: "no_version" })],
      }),
      nodeAccount({ key: "prod:n_healthy_b", accountId: "h_b", title: "b@example.com" }),
      nodeAccount({ key: "prod:n_healthy_a", accountId: "h_a", title: "a@example.com" }),
      nodeAccount({
        key: "dev:n_healthy_a_dev",
        env: "dev",
        accountId: "h_a",
        title: "a@example.com",
      }),
    ];
    const idleAccounts = [
      idle({
        env: "prod",
        id: "i_recent",
        email: "z@example.com",
        devices: [device({ account_id: "i_recent", last_seen_at: NOW - HOUR })],
      }),
      idle({
        env: "prod",
        id: "i_old",
        email: "a@example.com",
        devices: [device({ account_id: "i_old", last_seen_at: NOW - 2 * DAY })],
      }),
      idle({ env: "dev", id: "i_none", email: "m@example.com", devices: [] }),
    ];
    const model = buildAdminViewModel({
      view: "all",
      env: "all",
      attention: false,
      sort: "attention",
      nodeAccounts,
      idleAccounts,
      now: NOW,
    });
    expect(accountKeys(model.accounts)).toEqual([
      "prod:n_gone_2",
      "prod:n_gone",
      "prod:n_failed",
      "prod:n_cert",
      "prod:n_stale",
      "prod:n_noversion",
      "prod:n_healthy_a",
      "dev:n_healthy_a_dev",
      "prod:n_healthy_b",
      "prod:i_recent",
      "prod:i_old",
      "dev:i_none",
    ]);
    const cert = model.accounts.find((account) => account.key === "prod:n_cert");
    expect(cert?.type).toBe("node");
    if (cert?.type === "node") {
      expect(cert.attentionCount).toBe(2);
      expect(cert.topIssue).toBe("cert");
      expect(cert.maxRank).toBe(ISSUE_RANK.cert);
      expect(cert.needsAttention).toBe(true);
      expect(cert.serverCount).toBe(2);
    }
    const healthy = model.accounts.find((account) => account.key === "prod:n_healthy_a");
    if (healthy?.type === "node") {
      expect(healthy.attentionCount).toBe(0);
      expect(healthy.topIssue).toBeNull();
      expect(healthy.maxRank).toBe(-1);
      expect(healthy.needsAttention).toBe(false);
    }
    expect(ISSUE_RANK.gone).toBeGreaterThan(ISSUE_RANK.failed);
    expect(ISSUE_RANK.failed).toBeGreaterThan(ISSUE_RANK.cert);
    expect(ISSUE_RANK.cert).toBeGreaterThan(ISSUE_RANK.stale);
    expect(ISSUE_RANK.stale).toBeGreaterThan(ISSUE_RANK.no_version);
    expect(highestIssue(["stale", "gone", "cert"])).toBe("gone");
    expect(highestIssue([])).toBeNull();
  });

  it("title 排序：大小写不敏感 A–Z → 原始标题 → 账号 ID → prod 先于 dev → key；同页混合 node+idle", () => {
    const nodeAccounts = [
      nodeAccount({ key: "prod:acct_b", accountId: "acct_b", title: "Bravo@example.com" }),
      nodeAccount({ key: "prod:acct_a", accountId: "acct_a", title: "alpha@example.com" }),
      nodeAccount({
        env: "dev",
        key: "dev:acct_a",
        accountId: "acct_a",
        title: "alpha@example.com",
      }),
    ];
    const idleAccounts = [
      idle({ env: "prod", id: "acct_c", email: "Alpha@example.com", devices: [] }),
    ];
    const model = buildAdminViewModel({
      view: "all",
      env: "all",
      attention: false,
      sort: "title",
      nodeAccounts,
      idleAccounts,
      now: NOW,
    });
    expect(accountKeys(model.accounts)).toEqual([
      "prod:acct_c",
      "prod:acct_a",
      "dev:acct_a",
      "prod:acct_b",
    ]);
    expect(model.accounts.map((account) => account.type)).toEqual([
      "idle",
      "node",
      "node",
      "node",
    ]);
    expect(model.pageInfo).toEqual({
      page: 1,
      pageSize: 20,
      total: 4,
      totalPages: 1,
      start: 1,
      end: 4,
    });
  });

  it("全局排序后再分页：25 个无节点账号按活动降序跨页，超界页夹到末页", () => {
    const idleAccounts: IdleAccountInput[] = [];
    for (let i = 25; i >= 1; i -= 1) {
      const id = `acct_${String(i).padStart(2, "0")}`;
      const at = NOW - i * HOUR;
      idleAccounts.push(
        idle({
          env: "prod",
          id,
          email: `${id}@example.com`,
          devices: [device({ account_id: id, last_seen_at: at, last_refresh_used_at: at })],
          lastActivityAt: at,
        }),
      );
    }
    const base = {
      view: "all" as const,
      env: "all" as const,
      attention: false,
      sort: "attention" as const,
      nodeAccounts: [],
      idleAccounts,
      now: NOW,
    };
    const page1 = buildAdminViewModel({ ...base, page: 1 });
    expect(page1.pageInfo).toEqual({
      page: 1,
      pageSize: 20,
      total: 25,
      totalPages: 2,
      start: 1,
      end: 20,
    });
    expect(accountKeys(page1.accounts)).toEqual(
      Array.from({ length: 20 }, (_, index) => `prod:acct_${String(index + 1).padStart(2, "0")}`),
    );
    const page2 = buildAdminViewModel({ ...base, page: 2 });
    expect(page2.pageInfo).toEqual({
      page: 2,
      pageSize: 20,
      total: 25,
      totalPages: 2,
      start: 21,
      end: 25,
    });
    expect(accountKeys(page2.accounts)).toEqual([
      "prod:acct_21",
      "prod:acct_22",
      "prod:acct_23",
      "prod:acct_24",
      "prod:acct_25",
    ]);
    const clamped = buildAdminViewModel({ ...base, page: 99 });
    expect(clamped.pageInfo).toEqual(page2.pageInfo);
    expect(accountKeys(clamped.accounts)).toEqual(accountKeys(page2.accounts));
    const invalid = buildAdminViewModel({ ...base, page: 0 });
    expect(invalid.pageInfo).toEqual(page1.pageInfo);
    const bad = buildAdminViewModel({ ...base, page: Number.NaN });
    expect(bad.pageInfo.page).toBe(1);
  });

  it("无结果：page=1、totalPages=1、start=end=0、分页列表为空", () => {
    const fixture = searchFixture();
    const noMatch = buildAdminViewModel({
      view: "all",
      env: "all",
      attention: false,
      q: "no-such-account",
      page: 7,
      ...fixture,
      now: NOW,
    });
    expect(noMatch.accounts).toEqual([]);
    expect(noMatch.pageInfo).toEqual({
      page: 1,
      pageSize: PAGE_SIZE,
      total: 0,
      totalPages: 1,
      start: 0,
      end: 0,
    });
    const empty = buildAdminViewModel({
      view: "all",
      env: "all",
      attention: false,
      page: 5,
      nodeAccounts: [],
      idleAccounts: [],
      now: NOW,
    });
    expect(empty.accounts).toEqual([]);
    expect(empty.pageInfo).toEqual({
      page: 1,
      pageSize: 20,
      total: 0,
      totalPages: 1,
      start: 0,
      end: 0,
    });
  });

  it("模型账号不含敏感字段/设备 ID/哈希", () => {
    const fixture = searchFixture();
    const model = buildAdminViewModel({
      view: "all",
      env: "all",
      attention: false,
      ...fixture,
      now: NOW,
    });
    const forbidden = ["secret", "hash", "deviceid", "device_id", "token", "password"];
    const checkKeys = (value: object, path: string) => {
      for (const key of Object.keys(value)) {
        const lower = key.toLowerCase();
        for (const word of forbidden) {
          expect(lower.includes(word), `${path}.${key}`).toBe(false);
        }
      }
    };
    for (const account of model.accounts) {
      checkKeys(account, account.key);
      if (account.type === "idle") {
        for (const view of account.devices) checkKeys(view, `${account.key}.device`);
      }
    }
  });
});

describe("B1.5 查询约束：活动聚合、当前页设备、读库失败与隔离", () => {
  function seedIdle(db: ViewsFakeDb, count: number, prefix: string) {
    for (let i = 1; i <= count; i += 1) {
      const id = `${prefix}_${String(i).padStart(2, "0")}`;
      db.accounts.push({ id, email: `${id}@example.com`, kind: "email" });
      db.devices.push({
        account_id: id,
        platform: "macos",
        app_version: "2.1.0",
        created_at: NOW - 30 * DAY,
        last_seen_at: NOW - i * HOUR,
        revoked_at: null,
        used_at: NOW - i * HOUR,
        refresh_created_at: NOW - i * HOUR,
      });
    }
  }

  it("活动聚合只取 account_id+活动；设备明细只查当前页、不 N+1；总查询 6–10 条", async () => {
    const prod = new ViewsFakeDb();
    seedIdle(prod, 25, "acct");
    const dev = new ViewsFakeDb();
    const query = parseViewQuery("?page=2");
    const data = await loadAll(envWith(prod, dev), query, NOW);

    expect(data.notes).toEqual([]);
    // prod：servers + idle accounts + funding + 活动聚合 + 当前页设备 = 5；dev 空库：servers + idle accounts = 2
    expect(prod.queries.length).toBe(5);
    expect(dev.queries.length).toBe(2);
    const total = prod.queries.length + dev.queries.length;
    expect(total).toBeGreaterThanOrEqual(6);
    expect(total).toBeLessThanOrEqual(10);

    const activityQueries = prod.queries.filter((sql) =>
      sql.toLowerCase().startsWith("select t.account_id as account_id"),
    );
    expect(activityQueries).toHaveLength(1);
    const deviceQueries = prod.queries.filter((sql) =>
      sql.toLowerCase().startsWith("select d.account_id"),
    );
    expect(deviceQueries).toHaveLength(1);
    expect(prod.queries.filter((sql) => sql.toLowerCase().startsWith("select d.account_id"))).toHaveLength(1);

    const model = buildViewModelFromLoaded(data, query, NOW);
    expect(model.pageInfo).toEqual({
      page: 2,
      pageSize: 20,
      total: 25,
      totalPages: 2,
      start: 21,
      end: 25,
    });
    expect(accountKeys(model.accounts)).toEqual([
      "prod:acct_21",
      "prod:acct_22",
      "prod:acct_23",
      "prod:acct_24",
      "prod:acct_25",
    ]);
    // 只返回当前页 5 个无节点账号的设备明细，不查历史页
    expect(data.idleDevices.size).toBe(5);
    for (let i = 21; i <= 25; i += 1) {
      expect(data.idleDevices.has(`prod:acct_${i}`)).toBe(true);
    }
    expect(data.idleDevices.has("prod:acct_01")).toBe(false);
    for (const account of model.accounts) {
      expect(account.type).toBe("idle");
      if (account.type === "idle") {
        expect(account.deviceCount).toBe(1);
        expect(account.devicesUnknown).toBe(false);
        expect(account.lastActivityAt).toBe(NOW - Number(account.accountId.slice(-2)) * HOUR);
      }
    }
  });

  it("当前页没有无节点账号时跳过设备明细查询", async () => {
    const prod = new ViewsFakeDb();
    prod.accounts.push({ id: "acct_1", email: "alice@example.com", kind: "email" });
    prod.accounts.push({ id: "acct_i", email: "idle@example.com", kind: "email" });
    prod.servers.push(
      serverRow({
        id: "srv_1",
        account_id: "acct_1",
        account_email: "alice@example.com",
        account_kind: "email",
      }),
    );
    prod.paid.add("acct_1");
    const dev = new ViewsFakeDb();
    const query = parseViewQuery("?q=alice");
    const data = await loadAll(envWith(prod, dev), query, NOW);
    const deviceQueries = [...prod.queries, ...dev.queries].filter((sql) =>
      sql.toLowerCase().startsWith("select d.account_id"),
    );
    expect(deviceQueries).toHaveLength(0);
    expect(data.idleDevices.size).toBe(0);
    const model = buildViewModelFromLoaded(data, query, NOW);
    expect(accountKeys(model.accounts)).toEqual(["prod:acct_1"]);
    expect(model.accounts[0].type).toBe("node");
  });

  it("当前页设备明细失败只影响对应环境的当前页账号，另一环境仍正常", async () => {
    const prod = new ViewsFakeDb();
    prod.accounts.push(
      { id: "p_idle_1", email: "p1@example.com", kind: "email" },
      { id: "p_idle_2", email: "p2@example.com", kind: "email" },
    );
    prod.devices.push({
      account_id: "p_idle_1",
      platform: "macos",
      app_version: "2.1.0",
      created_at: NOW - 30 * DAY,
      last_seen_at: NOW - HOUR,
      revoked_at: null,
      used_at: NOW - HOUR,
      refresh_created_at: NOW - HOUR,
    });
    prod.failDevices = true;

    const dev = new ViewsFakeDb();
    dev.accounts.push({ id: "d_idle_1", email: "d1@example.com", kind: "email" });
    dev.devices.push({
      account_id: "d_idle_1",
      platform: "windows",
      app_version: "2.0.3",
      created_at: NOW - 20 * DAY,
      last_seen_at: NOW - 2 * HOUR,
      revoked_at: null,
      used_at: NOW - 2 * HOUR,
      refresh_created_at: NOW - 2 * HOUR,
    });

    const data = await loadAll(envWith(prod, dev), parseViewQuery(""), NOW);
    expect(data.idleDevicesFailed.has("prod")).toBe(true);
    expect(data.idleDevicesFailed.has("dev")).toBe(false);
    expect(data.idleDevices.has("prod:p_idle_1")).toBe(false);
    expect(data.idleDevices.get("dev:d_idle_1")).toHaveLength(1);
    expect(data.notes.some((note) => note.includes("prod 读取无节点账号设备活动失败"))).toBe(true);
    expect(data.notes.some((note) => note.includes("dev 读取无节点账号设备活动失败"))).toBe(false);

    const model = buildViewModelFromLoaded(data, parseViewQuery(""), NOW);
    const prodAccounts = model.accounts.filter((account) => account.env === "prod");
    expect(prodAccounts).toHaveLength(2);
    for (const account of prodAccounts) {
      expect(account.type).toBe("idle");
      if (account.type === "idle") {
        expect(account.devicesUnknown).toBe(true);
        expect(account.deviceCount).toBeNull();
        expect(account.devices).toEqual([]);
        expect(account.lastActivityAt).toBeNull();
        expect(account.lastActivityText).toBe("—");
      }
    }
    const devAccount = model.accounts.find((account) => account.key === "dev:d_idle_1");
    expect(devAccount?.type).toBe("idle");
    if (devAccount?.type === "idle") {
      expect(devAccount.devicesUnknown).toBe(false);
      expect(devAccount.deviceCount).toBe(1);
      expect(devAccount.lastActivityAt).toBe(NOW - 2 * HOUR);
    }
  });

  it("无节点账号读取失败：整环境 unavailable，丢弃半成功 servers 数据并记 notes", async () => {
    const prod = new ViewsFakeDb();
    prod.accounts.push({ id: "acct_i", email: "idle@example.com", kind: "email" });
    prod.accounts.push({ id: "acct_p", email: "p@example.com", kind: "email" });
    prod.servers.push(
      serverRow({
        id: "srv_p",
        account_id: "acct_p",
        account_email: "p@example.com",
        account_kind: "email",
      }),
    );
    prod.paid.add("acct_p");
    prod.failAccounts = true;

    const data = await loadAll(envWith(prod), parseViewQuery(""), NOW);
    expect(data.unavailableEnvs).toEqual(["prod"]);
    expect(data.rows).toEqual([]);
    expect(data.idleAccounts).toEqual([]);
    expect(data.notes.some((note) => note.includes("prod 读无节点账号失败"))).toBe(true);
    expect(data.notes.join(" ")).not.toContain("$0.00");

    const model = buildViewModelFromLoaded(data, parseViewQuery(""), NOW);
    expect(accountKeys(model.accounts)).toEqual([]);
    expect(model.counts).toEqual({
      all: 0,
      paid: 0,
      unpaid: 0,
      unknown: 0,
      byEnv: {
        all: { all: 0, paid: 0, unpaid: 0, unknown: 0 },
        prod: { all: 0, paid: 0, unpaid: 0, unknown: 0 },
        dev: { all: 0, paid: 0, unpaid: 0, unknown: 0 },
      },
    });
    expect(model.envCounts).toEqual({ all: 0, prod: 0, dev: 0 });
  });

  it("servers 读取失败：环境 unavailable，半成功无节点账号也丢弃，成功环境保留", async () => {
    const prod = new ViewsFakeDb();
    prod.accounts.push(
      { id: "acct_p", email: "p@example.com", kind: "email" },
      { id: "acct_p_idle", email: "p-idle@example.com", kind: "email" },
    );
    prod.servers.push(serverRow({ id: "srv_p", account_id: "acct_p", destroyed_at: null }));
    prod.failServers = true;

    const dev = new ViewsFakeDb();
    dev.accounts.push({ id: "acct_d", email: "d@example.com", kind: "email" });
    dev.servers.push(serverRow({ id: "srv_d", account_id: "acct_d", destroyed_at: null }));
    dev.paid.add("acct_d");

    const data = await loadAll(envWith(prod, dev), parseViewQuery(""), NOW);
    expect(data.unavailableEnvs).toEqual(["prod"]);
    expect(data.rows.map((row) => row.id)).toEqual(["srv_d"]);
    expect(data.idleAccounts).toEqual([]);
    expect(data.notes).toEqual(["prod 读库失败：servers read failed"]);

    const model = buildViewModelFromLoaded(data, parseViewQuery(""), NOW);
    expect(accountKeys(model.accounts)).toEqual(["dev:acct_d"]);
    expect(model.counts.all).toBe(1);
    expect(model.counts.paid).toBe(1);
    expect(model.envCounts).toEqual({ all: 1, prod: 0, dev: 1 });
  });

  it("DB 未绑定：环境 unavailable，记未绑定数据库 note，成功环境保留", async () => {
    const dev = new ViewsFakeDb();
    dev.accounts.push({ id: "acct_d", email: "d@example.com", kind: "email" });
    dev.servers.push(serverRow({ id: "srv_d", account_id: "acct_d", destroyed_at: null }));
    const env: Env = {
      ACCESS_TEAM_DOMAIN: TEAM_DOMAIN,
      ACCESS_AUD: AUD,
      DB_DEV: dev as unknown as D1Database,
    };

    const data = await loadAll(env, parseViewQuery(""), NOW);
    expect(data.unavailableEnvs).toEqual(["prod"]);
    expect(data.notes).toContain("prod 未绑定数据库");
    expect(data.rows.map((row) => row.id)).toEqual(["srv_d"]);
    expect(data.idleAccounts).toEqual([]);
    const model = buildViewModelFromLoaded(data, parseViewQuery(""), NOW);
    expect(accountKeys(model.accounts)).toEqual(["dev:acct_d"]);

    const none = await loadAll(
      { ACCESS_TEAM_DOMAIN: TEAM_DOMAIN, ACCESS_AUD: AUD },
      parseViewQuery(""),
      NOW,
    );
    expect(none.unavailableEnvs).toEqual(["prod", "dev"]);
    expect(none.notes).toEqual(["prod 未绑定数据库", "dev 未绑定数据库"]);
    expect(none.rows).toEqual([]);
    expect(none.idleAccounts).toEqual([]);
    const emptyModel = buildViewModelFromLoaded(none, parseViewQuery(""), NOW);
    expect(accountKeys(emptyModel.accounts)).toEqual([]);
    expect(emptyModel.counts.all).toBe(0);
  });

  it("1000 账号规模：funding 每环境 1 条且无 IN 分块，总查询 ≤10，分页与排序/计数正确", async () => {
    const prod = new ViewsFakeDb();
    const dev = new ViewsFakeDb();
    for (let i = 1; i <= 600; i += 1) {
      const id = `p_${String(i).padStart(4, "0")}`;
      const at = NOW - i * MINUTE;
      prod.accounts.push({ id, email: `${id}@example.com`, kind: "email" });
      prod.devices.push({
        account_id: id,
        platform: "macos",
        app_version: "2.1.0",
        created_at: NOW - 30 * DAY,
        last_seen_at: at,
        revoked_at: null,
        used_at: at,
        refresh_created_at: at,
      });
      if (i % 2 === 0) prod.paid.add(id);
    }
    for (let j = 1; j <= 400; j += 1) {
      const id = `d_${String(j).padStart(4, "0")}`;
      const at = NOW - (600 + j) * MINUTE;
      dev.accounts.push({ id, email: `${id}@example.com`, kind: "email" });
      dev.devices.push({
        account_id: id,
        platform: "windows",
        app_version: "2.0.3",
        created_at: NOW - 20 * DAY,
        last_seen_at: at,
        revoked_at: null,
        used_at: at,
        refresh_created_at: at,
      });
      if (j % 4 === 0) dev.paid.add(id);
    }

    const page1Query = parseViewQuery("");
    const data1 = await loadAll(envWith(prod, dev), page1Query, NOW);
    expect(data1.notes).toEqual([]);
    const allQueries = [...prod.queries, ...dev.queries];
    expect(allQueries.length).toBeLessThanOrEqual(10);
    // 每环境：servers 1 + idle accounts 1 + funding 1 + activity 1 + 当前页 devices 1（dev 当前页无 idle → 4）
    expect(prod.queries.length).toBe(5);
    expect(dev.queries.length).toBe(4);
    const fundingQueries = allQueries.filter((sql) =>
      sql.toLowerCase().startsWith("select a.id as account_id"),
    );
    expect(fundingQueries).toHaveLength(2);
    for (const sql of fundingQueries) {
      const lower = sql.toLowerCase();
      // 无绑定参数、不按账号 ID 分块（PAID_SQL 内的 ref_type IN 不算）
      expect(lower).not.toContain("a.id in (");
      expect(lower).not.toContain("where a.id in");
      expect(lower).not.toContain("?");
    }
    const deviceQueries1 = prod.queries.filter((sql) =>
      sql.toLowerCase().startsWith("select d.account_id"),
    );
    expect(deviceQueries1).toHaveLength(1);

    const model1 = buildViewModelFromLoaded(data1, page1Query, NOW);
    expect(model1.pageInfo).toEqual({
      page: 1,
      pageSize: 20,
      total: 1000,
      totalPages: 50,
      start: 1,
      end: 20,
    });
    expect(model1.accounts).toHaveLength(20);
    expect(accountKeys(model1.accounts)).toEqual(
      Array.from({ length: 20 }, (_, index) => `prod:p_${String(index + 1).padStart(4, "0")}`),
    );
    expect(model1.counts).toEqual({
      all: 1000,
      paid: 400,
      unpaid: 600,
      unknown: 0,
      byEnv: {
        all: { all: 1000, paid: 400, unpaid: 600, unknown: 0 },
        prod: { all: 600, paid: 300, unpaid: 300, unknown: 0 },
        dev: { all: 400, paid: 100, unpaid: 300, unknown: 0 },
      },
    });
    expect(model1.envCounts).toEqual({ all: 1000, prod: 600, dev: 400 });
    for (const account of model1.accounts) {
      expect(account.type).toBe("idle");
      if (account.type === "idle") {
        expect(account.deviceCount).toBe(1);
        expect(account.devicesUnknown).toBe(false);
      }
    }

    const page2Query = parseViewQuery("?page=2");
    prod.queries = [];
    dev.queries = [];
    const data2 = await loadAll(envWith(prod, dev), page2Query, NOW);
    expect(prod.queries.length + dev.queries.length).toBeLessThanOrEqual(10);
    expect(
      [...prod.queries, ...dev.queries].filter((sql) =>
        sql.toLowerCase().startsWith("select a.id as account_id"),
      ),
    ).toHaveLength(2);
    expect(prod.queries.filter((sql) => sql.toLowerCase().startsWith("select d.account_id"))).toHaveLength(1);
    const model2 = buildViewModelFromLoaded(data2, page2Query, NOW);
    expect(model2.pageInfo).toEqual({
      page: 2,
      pageSize: 20,
      total: 1000,
      totalPages: 50,
      start: 21,
      end: 40,
    });
    expect(model2.accounts).toHaveLength(20);
    expect(accountKeys(model2.accounts)).toEqual(
      Array.from({ length: 20 }, (_, index) => `prod:p_${String(index + 21).padStart(4, "0")}`),
    );
    for (const account of model2.accounts) {
      expect(account.type).toBe("idle");
      if (account.type === "idle") expect(account.deviceCount).toBe(1);
    }
    // 超界页夹到末页（共 50 页）
    const lastPage = buildAdminViewModel({
      view: "all",
      env: "all",
      attention: false,
      page: 999,
      nodeAccounts: [],
      idleAccounts: Array.from({ length: 1000 }, (_, index) => {
        const isProd = index < 600;
        const n = isProd ? index + 1 : index - 600 + 1;
        const id = isProd
          ? `p_${String(n).padStart(4, "0")}`
          : `d_${String(n).padStart(4, "0")}`;
        return idle({
          env: isProd ? "prod" : "dev",
          id,
          email: `${id}@example.com`,
          lastActivityAt: NOW - (isProd ? n : 600 + n) * MINUTE,
        });
      }),
      now: NOW,
    });
    expect(lastPage.pageInfo.page).toBe(50);
    expect(lastPage.pageInfo.start).toBe(981);
    expect(lastPage.pageInfo.end).toBe(1000);
    expect(lastPage.accounts).toHaveLength(20);
  });

  it("prod/dev 同 ID 账号隔离：搜索、环境计数与列表不混", async () => {
    const prod = new ViewsFakeDb();
    seedIdle(prod, 1, "acct");
    prod.accounts[0].id = "acct_shared";
    prod.accounts[0].email = "prod-shared@example.com";
    prod.devices[0].account_id = "acct_shared";
    prod.paid.add("acct_shared");

    const dev = new ViewsFakeDb();
    seedIdle(dev, 1, "acct");
    dev.accounts[0].id = "acct_shared";
    dev.accounts[0].email = "dev-shared@example.com";
    dev.devices[0].account_id = "acct_shared";
    dev.devices[0].last_seen_at = NOW - 2 * HOUR;
    dev.devices[0].used_at = NOW - 2 * HOUR;
    dev.devices[0].refresh_created_at = NOW - 2 * HOUR;

    const data = await loadAll(envWith(prod, dev), parseViewQuery(""), NOW);
    const all = buildViewModelFromLoaded(data, parseViewQuery(""), NOW);
    expect(accountKeys(all.accounts)).toEqual(["prod:acct_shared", "dev:acct_shared"]);
    expect(all.counts.paid).toBe(1);
    expect(all.counts.unpaid).toBe(1);
    expect(all.envCounts).toEqual({ all: 2, prod: 1, dev: 1 });

    const prodSearch = buildViewModelFromLoaded(data, parseViewQuery("?q=prod-shared"), NOW);
    expect(accountKeys(prodSearch.accounts)).toEqual(["prod:acct_shared"]);
    expect(prodSearch.envCounts).toEqual({ all: 1, prod: 1, dev: 0 });
    const devSearch = buildViewModelFromLoaded(data, parseViewQuery("?q=dev-shared"), NOW);
    expect(accountKeys(devSearch.accounts)).toEqual(["dev:acct_shared"]);
    expect(devSearch.envCounts).toEqual({ all: 1, prod: 0, dev: 1 });
    const devOnly = buildViewModelFromLoaded(data, parseViewQuery("?env=dev"), NOW);
    expect(accountKeys(devOnly.accounts)).toEqual(["dev:acct_shared"]);
    expect(devOnly.counts.all).toBe(2);
  });
});

// ---------- worker SSR 参数透传（最小 Access 签名） ----------

const TEAM_DOMAIN = "https://veyl-test.cloudflareaccess.com";
const CERTS_URL = `${TEAM_DOMAIN}/cdn-cgi/access/certs`;
const AUD = "test-aud-tag";
const EMAIL = "admin@example.com";
const KID = "test-kid";

let accessPrivateKey: CryptoKey;
let accessPublicJwk: Record<string, unknown>;
let worker: { fetch(request: Request, env: Env): Promise<Response> };

function b64uBytes(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function b64uJson(value: unknown): string {
  return b64uBytes(new TextEncoder().encode(JSON.stringify(value)));
}

async function signAccessJwt(): Promise<string> {
  const now = Math.floor(Date.now() / 1000);
  const header = b64uJson({ alg: "RS256", typ: "JWT", kid: KID });
  const payload = b64uJson({
    aud: [AUD],
    email: EMAIL,
    iat: now,
    exp: now + 300,
    iss: TEAM_DOMAIN,
  });
  const signature = new Uint8Array(
    await crypto.subtle.sign(
      "RSASSA-PKCS1-v1_5",
      accessPrivateKey,
      new TextEncoder().encode(`${header}.${payload}`),
    ),
  );
  return `${header}.${payload}.${b64uBytes(signature)}`;
}

function request(path: string, jwt: string): Request {
  return new Request(`https://admin.test${path}`, {
    headers: { "cf-access-jwt-assertion": jwt },
  });
}

describe("worker SSR：查询参数白名单透传", () => {
  beforeEach(async () => {
    const pair = (await crypto.subtle.generateKey(
      {
        name: "RSASSA-PKCS1-v1_5",
        modulusLength: 2048,
        publicExponent: new Uint8Array([1, 0, 1]),
        hash: "SHA-256",
      },
      true,
      ["sign", "verify"],
    )) as CryptoKeyPair;
    accessPrivateKey = pair.privateKey;
    accessPublicJwk = {
      ...((await crypto.subtle.exportKey("jwk", pair.publicKey)) as unknown as Record<string, unknown>),
      kid: KID,
      alg: "RS256",
      use: "sig",
    };
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: RequestInfo | URL) => {
        if (String(input) === CERTS_URL) {
          return new Response(JSON.stringify({ keys: [accessPublicJwk] }), { status: 200 });
        }
        return new Response("not found", { status: 404 });
      }),
    );
    vi.resetModules();
    worker = (await import("../src/index")).default;
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("合法参数传到页面根节点", async () => {
    const jwt = await signAccessJwt();
    const res = await worker.fetch(request("/?view=paid&env=dev&attention=1", jwt), envWith(new ViewsFakeDb()));
    expect(res.status).toBe(200);
    const body = await res.text();
    expect(body).toContain('<main id="main" class="main" tabindex="-1" data-view="paid" data-env="dev" data-attention-filter="1">');
  });

  it("非法参数回退默认；cloud 清掉 env/attention", async () => {
    const jwt = await signAccessJwt();
    const invalid = await (
      await worker.fetch(request("/?view=bogus&env=staging&attention=yes", jwt), envWith(new ViewsFakeDb()))
    ).text();
    expect(invalid).toContain('<main id="main" class="main" tabindex="-1" data-view="all" data-env="all" data-attention-filter="0">');

    const cloud = await (
      await worker.fetch(request("/?view=cloud&env=dev&attention=1", jwt), envWith(new ViewsFakeDb()))
    ).text();
    expect(cloud).toContain('<main id="main" class="main" tabindex="-1" data-view="cloud" data-env="all" data-attention-filter="0">');
  });
});
