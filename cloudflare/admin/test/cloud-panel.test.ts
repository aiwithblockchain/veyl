import { describe, expect, it, vi } from "vitest";

import type { ClientDocument, FetchLike } from "../src/client";
import { renderPage } from "../src/render";

interface FakeEvent {
  target: FakeEl;
  key?: string;
  preventDefault?: () => void;
  stopPropagation?: () => void;
}

// 只实现客户端真正用到的那几个成员；云上对账的三条状态都靠它断言。
class FakeEl {
  tagName: string;
  attributes: Record<string, string> = {};
  children: FakeEl[] = [];
  parentNode: FakeEl | null = null;
  className = "";
  disabled = false;
  checked = false;
  value = "";
  innerHTML = "";
  type = "";
  colSpan = 1;
  title = "";
  style = { overflow: "" };
  focusCount = 0;
  private text = "";
  private listeners: Record<string, Array<(event: FakeEvent) => void>> = {};

  constructor(tag: string) {
    this.tagName = tag.toUpperCase();
  }

  get textContent(): string {
    if (this.children.length) {
      return this.text + this.children.map((child) => child.textContent).join("");
    }
    return this.text;
  }

  set textContent(value: string) {
    this.text = value;
    this.children = [];
  }

  appendChild(child: FakeEl): FakeEl {
    child.parentNode = this;
    this.children.push(child);
    return child;
  }

  setAttribute(name: string, value: string): void {
    this.attributes[name] = String(value);
  }

  getAttribute(name: string): string | null {
    return name in this.attributes ? this.attributes[name] : null;
  }

  removeAttribute(name: string): void {
    delete this.attributes[name];
  }

  addEventListener(type: string, listener: (event: FakeEvent) => void): void {
    if (!this.listeners[type]) this.listeners[type] = [];
    this.listeners[type].push(listener);
  }

  remove(): void {
    if (!this.parentNode) return;
    const index = this.parentNode.children.indexOf(this);
    if (index >= 0) this.parentNode.children.splice(index, 1);
    this.parentNode = null;
  }

  after(node: FakeEl): void {
    const parent = this.parentNode;
    if (!parent) return;
    const index = parent.children.indexOf(this);
    parent.children.splice(index + 1, 0, node);
    node.parentNode = parent;
  }

  focus(): void {
    this.focusCount += 1;
  }

  dispatch(type: string, target: FakeEl = this, extra: Partial<FakeEvent> = {}): void {
    for (const listener of this.listeners[type] ?? []) listener({ target, ...extra });
  }

  click(): void {
    this.dispatch("click", this);
  }
}

function page(options: { libraryTotal?: string | null } = {}) {
  const byId = new Map<string, FakeEl>();
  const make = (tag: string, id: string): FakeEl => {
    const element = new FakeEl(tag);
    element.setAttribute("id", id);
    byId.set(id, element);
    return element;
  };

  const accounts = make("section", "accounts");
  const card = new FakeEl("article");
  card.className = "account-card";
  card.setAttribute("data-env", "prod");
  card.setAttribute("data-account-key", "prod:acct_ops");
  card.setAttribute("data-attention", "0");
  accounts.appendChild(card);
  const table = new FakeEl("table");
  table.className = "node-table";
  card.appendChild(table);
  const tbody = new FakeEl("tbody");
  table.appendChild(tbody);
  const row = new FakeEl("tr");
  row.className = "node-row";
  tbody.appendChild(row);
  const cell = new FakeEl("td");
  row.appendChild(cell);
  const health = make("button", "health");
  health.setAttribute("data-health", "");
  health.setAttribute("data-env", "prod");
  health.setAttribute("data-server", "srv_alpha");
  health.setAttribute("data-url", "https://203.0.113.7:32100/mcp");
  health.setAttribute("data-name", "alpha");
  cell.appendChild(health);

  const filterAll = make("button", "filter-all");
  filterAll.setAttribute("data-filter-env", "all");
  filterAll.setAttribute("aria-pressed", "true");
  const filterProd = make("button", "filter-prod");
  filterProd.setAttribute("data-filter-env", "prod");
  filterProd.setAttribute("aria-pressed", "false");
  const filterDev = make("button", "filter-dev");
  filterDev.setAttribute("data-filter-env", "dev");
  filterDev.setAttribute("aria-pressed", "false");
  const attentionToggle = make("input", "filter-attention");
  attentionToggle.checked = false;
  const filterCount = make("span", "filter-count");
  filterCount.textContent = "显示 1 / 1 个账号";
  const filterEmpty = make("p", "filter-empty");
  filterEmpty.setAttribute("hidden", "");
  const filterClear = make("button", "filter-clear");
  filterClear.textContent = "清除筛选";
  filterEmpty.appendChild(filterClear);

  const lib = make("span", "cloud-lib");
  const libraryTotal = options.libraryTotal === undefined ? "3" : options.libraryTotal;
  if (libraryTotal !== null) lib.setAttribute("data-total", libraryTotal);
  lib.textContent = "库内 prod 2 · dev 1";
  const status = make("span", "cloud-status");
  status.className = "cloud-status";
  const check = make("button", "cloud-check");
  const diff = make("button", "cloud-diff");
  diff.setAttribute("hidden", "");
  const list = make("div", "cloud-list");
  list.className = "cloud-list";
  list.setAttribute("hidden", "");

  const main = make("main", "main");
  main.setAttribute("data-view", "cloud");
  main.setAttribute("data-env", "all");
  main.setAttribute("data-attention-filter", "0");

  const accountsPanel = new FakeEl("section");
  accountsPanel.setAttribute("data-view-panel", "accounts");
  accountsPanel.setAttribute("hidden", "");
  accountsPanel.appendChild(accounts);

  const title = make("h1", "accounts-title");
  title.textContent = "全部账号";
  const desc = make("p", "accounts-desc");
  desc.textContent = "全部在管账号，共 0 个";
  const searchClear = make("button", "filter-search-clear");
  searchClear.setAttribute("hidden", "");
  const sort = make("select", "filter-sort");
  const sortAttention = new FakeEl("option");
  sortAttention.setAttribute("value", "attention");
  sortAttention.setAttribute("selected", "");
  sortAttention.textContent = "待处理优先（默认）";
  const sortTitle = new FakeEl("option");
  sortTitle.setAttribute("value", "title");
  sortTitle.textContent = "账号名 A–Z";
  sort.appendChild(sortAttention);
  sort.appendChild(sortTitle);

  const topPagination = make("nav", "pagination-top");
  topPagination.setAttribute("data-pagination", "");
  topPagination.setAttribute("hidden", "");
  const bottomPagination = make("nav", "pagination-bottom");
  bottomPagination.setAttribute("data-pagination", "");
  bottomPagination.setAttribute("hidden", "");

  accountsPanel.appendChild(title);
  accountsPanel.appendChild(desc);
  accountsPanel.appendChild(searchClear);
  accountsPanel.appendChild(sort);
  accountsPanel.appendChild(filterAll);
  accountsPanel.appendChild(filterProd);
  accountsPanel.appendChild(filterDev);
  accountsPanel.appendChild(attentionToggle);
  accountsPanel.appendChild(filterCount);
  accountsPanel.appendChild(filterEmpty);
  accountsPanel.appendChild(topPagination);
  accountsPanel.appendChild(bottomPagination);

  const cloudPanel = new FakeEl("section");
  cloudPanel.setAttribute("data-view-panel", "cloud");
  cloudPanel.appendChild(lib);
  cloudPanel.appendChild(status);
  cloudPanel.appendChild(check);
  cloudPanel.appendChild(diff);
  cloudPanel.appendChild(list);

  const sidebar = make("aside", "sidebar");
  const navLink = (view: string, label: string, current: boolean, count?: string): FakeEl => {
    const link = new FakeEl("a");
    link.setAttribute("data-view", view);
    link.setAttribute("href", view === "all" ? "/" : `?view=${view}`);
    link.textContent = label;
    if (current) link.setAttribute("aria-current", "page");
    if (count !== undefined) {
      const countEl = new FakeEl("span");
      countEl.setAttribute("data-nav-count", view);
      countEl.textContent = count;
      link.appendChild(countEl);
    }
    return link;
  };
  const navAll = navLink("all", "全部账号", false, "0");
  const navPaid = navLink("paid", "已充值账号", false, "0");
  const navUnpaid = navLink("unpaid", "未充值账号", false, "0");
  const navCloud = navLink("cloud", "云上对账", true);
  sidebar.appendChild(navAll);
  sidebar.appendChild(navPaid);
  sidebar.appendChild(navUnpaid);
  sidebar.appendChild(navCloud);

  const bannerCloud = new FakeEl("a");
  bannerCloud.setAttribute("href", "?view=cloud");
  bannerCloud.setAttribute("data-view", "cloud");
  bannerCloud.textContent = "云上对账 →";

  main.appendChild(bannerCloud);
  main.appendChild(accountsPanel);
  main.appendChild(cloudPanel);
  main.appendChild(sidebar);

  const doc = {
    getElementById: (id: string) => byId.get(id) ?? null,
    createElement: (tag: string) => new FakeEl(tag),
  } as unknown as ClientDocument;

  return {
    doc,
    main,
    accounts,
    accountsPanel,
    cloudPanel,
    sidebar,
    navAll,
    navCloud,
    bannerCloud,
    card,
    table,
    lib,
    status,
    check,
    diff,
    list,
    filterAll,
    filterProd,
    filterDev,
    attentionToggle,
    filterCount,
    filterEmpty,
  };
}

function clientScript(): string {
  const html = renderPage({
    email: "ops@veyl.example",
    servers: [
      {
        id: "srv_alpha",
        name: "alpha",
        state: "active",
        agent_version: "0.1.9",
        ip: "203.0.113.7",
        ipv6: null,
        node_port: 8443,
        control_port: 32100,
        cert_not_after: null,
        last_seen_at: null,
        provider_gone_at: null,
        failure_code: null,
        failure_stage: null,
        plan: "s-1vcpu-1gb",
        region: "sgp1",
        account_id: "acct_ops",
        account_email: "ops@veyl.example",
        account_kind: "email",
        account_status: "active",
        account_balance_cents: 0,
        account_merged_into: null,
        env: "prod",
      },
    ],
    idleAccounts: [],
    now: Date.now(),
    nonce: "test-nonce",
    notes: [],
    library: { prod: 2, dev: 1 },
  });
  const open = html.indexOf("<script nonce=");
  return html.slice(html.indexOf(">", open) + 1, html.indexOf("</script>", open));
}

async function flush(): Promise<void> {
  for (let i = 0; i < 30; i += 1) await Promise.resolve();
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

function response(body: unknown, status = 200): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    json: async () => body,
    text: async () => (typeof body === "string" ? body : JSON.stringify(body)),
  } as unknown as Response;
}

function install(fakeFetch: FetchLike, pageOptions?: { libraryTotal?: string | null }) {
  const dom = page(pageOptions);
  const run = new Function("document", "fetch", clientScript()) as (
    doc: ClientDocument,
    fetchImpl: FetchLike,
  ) => void;
  run(dom.doc, fakeFetch);
  return dom;
}

function parsedTree(view: "all" | "cloud"): FakeEl {
  const node = (tag: string, attrs: Record<string, string> = {}, text = ""): FakeEl => {
    const el = new FakeEl(tag);
    for (const [name, value] of Object.entries(attrs)) el.setAttribute(name, value);
    if (text) el.textContent = text;
    return el;
  };
  const root = new FakeEl("body");
  const main = node("main", {
    id: "main",
    "data-view": view,
    "data-env": "all",
    "data-attention-filter": "0",
  });
  root.appendChild(main);

  const accountsPanel = node("section", {
    "data-view-panel": "accounts",
    ...(view === "cloud" ? { hidden: "" } : {}),
  });
  const accounts = node("section", { id: "accounts" });
  accounts.innerHTML = `new-accounts-${view}`;
  accountsPanel.appendChild(accounts);
  const empty = node("p", { id: "filter-empty", hidden: "" });
  accountsPanel.appendChild(empty);
  accountsPanel.appendChild(node("h1", { id: "accounts-title" }, "全部账号"));
  accountsPanel.appendChild(node("p", { id: "accounts-desc" }, "全部在管账号，共 0 个"));
  accountsPanel.appendChild(node("span", { id: "filter-count" }, "显示 0 / 0 个账号"));
  const searchClear = node("button", { id: "filter-search-clear", hidden: "" });
  accountsPanel.appendChild(searchClear);
  const attention = node("input", { id: "filter-attention" });
  accountsPanel.appendChild(attention);
  const sort = node("select", { id: "filter-sort" });
  const optionAttention = node("option", { value: "attention", selected: "" }, "待处理优先（默认）");
  const optionTitle = node("option", { value: "title" }, "账号名 A–Z");
  sort.appendChild(optionAttention);
  sort.appendChild(optionTitle);
  accountsPanel.appendChild(sort);
  for (const env of ["all", "prod", "dev"]) {
    const button = node("button", {
      id: `filter-${env}`,
      "data-filter-env": env,
      "aria-pressed": env === "all" ? "true" : "false",
    });
    button.appendChild(node("span", { class: "seg-count num" }, "0"));
    accountsPanel.appendChild(button);
  }
  for (let i = 0; i < 2; i += 1) {
    const nav = node("nav", { "data-pagination": "", ...(view === "cloud" ? { hidden: "" } : {}) });
    nav.innerHTML = `<span class="page-current num">第 1 / 1 页</span>`;
    accountsPanel.appendChild(nav);
  }

  const cloudPanel = node("section", {
    "data-view-panel": "cloud",
    ...(view === "cloud" ? {} : { hidden: "" }),
  });
  main.appendChild(accountsPanel);
  main.appendChild(cloudPanel);

  const sidebar = node("aside", { id: "sidebar" });
  for (const item of ["all", "paid", "unpaid", "cloud"]) {
    const link = node("a", {
      "data-view": item,
      href: item === "all" ? "/" : `?view=${item}`,
      ...(item === view ? { "aria-current": "page" } : {}),
    });
    if (item !== "cloud") {
      link.appendChild(node("span", { "data-nav-count": item }, "0"));
    }
    sidebar.appendChild(link);
  }
  root.appendChild(sidebar);
  return root;
}

class FakeDOMParser {
  parseFromString(html: string, _type: string): { body: FakeEl; documentElement: FakeEl } {
    const body = parsedTree(html === "cloud-page" ? "cloud" : "all");
    return { body, documentElement: body };
  }
}

describe("云上对账", () => {
  it("一致：显示两边台数，正常色，仍可下钻", async () => {
    const dom = install(async (url) => {
      if (url === "/cloud/count") return response({ total: 3 });
      return response({ orphans: [] });
    });

    dom.check.click();
    await flush();

    expect(dom.status.textContent).toBe("云上 3 台 · 库内 3 台");
    expect(dom.status.className).toBe("cloud-status dim");
    // 库内台数是渲染时的快照，数量相等也可能两边各有一台异常。
    expect(dom.diff.getAttribute("hidden")).toBeNull();
    expect(dom.check.disabled).toBe(false);
  });

  it("不一致：warn 色、出现「找差异」，差集渲染成一行", async () => {
    const dom = install(async (url) => {
      if (url === "/cloud/count") return response({ total: 5 });
      if (url === "/cloud/diff") {
        return response({
          orphans: [
            {
              provider_id: "77",
              server_id: "srv_abc",
              ip: "1.2.3.4",
              account_id: "acct_abc",
              env: "production",
              name: "veyl-x",
              created_at: "2026-11-27T10:00:00Z",
            },
          ],
        });
      }
      return response("not found", 404);
    });

    dom.check.click();
    await flush();

    expect(dom.status.textContent).toBe("云上 5 台 · 库内 3 台");
    expect(dom.status.className).toBe("cloud-status warntext");
    expect(dom.diff.getAttribute("hidden")).toBeNull();

    dom.diff.click();
    await flush();

    expect(dom.list.getAttribute("hidden")).toBeNull();
    expect(dom.list.textContent).toContain(
      "srv_abc · 1.2.3.4 · 账号 acct_abc · production · 创建于 2026-11-27",
    );
  });

  it("数量不等但差集为空：提示可能有机器正在销毁", async () => {
    const dom = install(async (url) =>
      url === "/cloud/count" ? response({ total: 4 }) : response({ orphans: [] }),
    );

    dom.check.click();
    await flush();
    dom.diff.click();
    await flush();

    expect(dom.status.textContent).toContain("未找到差异");
    expect(dom.list.getAttribute("hidden")).not.toBeNull();
  });

  it("翻页被截断：提示结果可能不全，不说「未找到差异」", async () => {
    const dom = install(async (url) =>
      url === "/cloud/count"
        ? response({ total: 4 })
        : response({ orphans: [], truncated: true }),
    );

    dom.check.click();
    await flush();
    dom.diff.click();
    await flush();

    expect(dom.status.textContent).toContain("结果可能不全");
    expect(dom.status.textContent).not.toContain("未找到差异");
  });

  it("未配置密钥：固定文案，核对按钮禁用", async () => {
    const dom = install(async () => response({ error: "未配置", code: "not_configured" }, 503));

    dom.check.click();
    await flush();

    expect(dom.status.textContent).toBe("未配置 DO 只读密钥");
    expect(dom.check.disabled).toBe(true);
    expect(dom.diff.getAttribute("hidden")).not.toBeNull();
  });

  it("工具条筛选触发整页导航，不改账号卡、库内台数与云上核对协议", async () => {
    const urls: string[] = [];
    vi.stubGlobal("location", {
      search: "?view=all&env=prod&attention=0&q=alice&sort=title&page=2",
      assign: (url: string) => {
        urls.push(url);
      },
    });
    try {
      const dom = install(async (url) =>
        url === "/cloud/count" ? response({ total: 3 }) : response({ orphans: [] }),
      );

      dom.filterProd.click();
      expect(urls[0]).toBe("/?env=prod&q=alice&sort=title");
      expect(dom.card.getAttribute("hidden")).toBeNull();
      expect(dom.filterCount.textContent).toBe("显示 1 / 1 个账号");
      expect(dom.filterEmpty.getAttribute("hidden")).not.toBeNull();

      dom.attentionToggle.checked = true;
      dom.attentionToggle.dispatch("change");
      expect(urls[1]).toBe("/?env=prod&attention=1&q=alice&sort=title");
      expect(dom.card.getAttribute("hidden")).toBeNull();
      expect(dom.filterCount.textContent).toBe("显示 1 / 1 个账号");
      expect(dom.filterEmpty.getAttribute("hidden")).not.toBeNull();

      // 顶部库内台数与云上接口都不受筛选影响。
      expect(dom.lib.getAttribute("data-total")).toBe("3");
      expect(dom.lib.textContent).toBe("库内 prod 2 · dev 1");
      dom.check.click();
      await flush();
      expect(dom.status.textContent).toBe("云上 3 台 · 库内 3 台");
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("cloud 视图 SSR：标题/说明/库内台数/按钮/状态 live region/孤儿列表与横幅链接", () => {
    const html = renderPage({
      email: "ops@veyl.example",
      servers: [],
      idleAccounts: [],
      now: Date.now(),
      nonce: "test-nonce",
      notes: [],
      library: { prod: 2, dev: 1 },
      view: "cloud",
    });

    expect(html).toContain('<section data-view-panel="accounts" aria-labelledby="accounts-title" hidden>');
    expect(html).toContain('<section data-view-panel="cloud" aria-labelledby="view-title-cloud">');
    expect(html).toContain('<h1 id="view-title-cloud">云上对账</h1>');
    expect(html).toContain('<p class="page-desc">比对 DigitalOcean 云上机器与库内 prod / dev 记录</p>');
    expect(html).toContain('<span class="cloud-lib num" id="cloud-lib" data-total="3">库内 prod 2 · dev 1</span>');
    expect(html).toContain('<button type="button" class="btn" id="cloud-check">核对云上</button>');
    expect(html).toContain('<button type="button" class="btn" id="cloud-diff" hidden>找差异</button>');
    expect(html).toContain('<p class="cloud-status" id="cloud-status" role="status" aria-live="polite" aria-atomic="true"></p>');
    expect(html).toContain('<div id="cloud-list" class="cloud-list" hidden></div>');
    expect(html).toContain("库内台数是页面渲染时的快照；核对只读 DigitalOcean，不修改任何机器。");

    const bannerStart = html.indexOf('class="banner');
    const banner = html.slice(bannerStart, html.indexOf("</section>", bannerStart));
    expect(banner).toContain("库内 prod 2 · dev 1");
    expect(banner).toContain('<a class="banner-link" href="?view=cloud" data-view="cloud">云上对账 →</a>');
    expect(banner).not.toContain("cloud-check");
    expect(banner).not.toContain("cloud-diff");
    expect(banner).not.toContain("cloud-status");
    expect(banner).not.toContain("cloud-list");

    const accountsStart = html.indexOf('<section data-view-panel="accounts"');
    const cloudStart = html.indexOf('<section data-view-panel="cloud"');
    const accountsSection = html.slice(accountsStart, cloudStart);
    expect(accountsSection).toContain('id="filter-search"');
    expect(accountsSection).toContain('id="accounts"');
    expect(accountsSection.match(/data-pagination/g)).toHaveLength(2);
    expect(html).toContain('<main id="main" class="main" tabindex="-1" data-view="cloud" data-env="all" data-attention-filter="0">');
  });

  it("库内多出：云上少于库内同样 warn，并允许找差异", async () => {
    const dom = install(async (url) =>
      url === "/cloud/count" ? response({ total: 2 }) : response({ orphans: [] }),
    );

    dom.check.click();
    await flush();

    expect(dom.status.textContent).toBe("云上 2 台 · 库内 3 台");
    expect(dom.status.className).toBe("cloud-status warntext");
    expect(dom.diff.getAttribute("hidden")).toBeNull();
    expect(dom.check.disabled).toBe(false);
  });

  it("库内台数未知（无 data-total）：核对成功显示库内未知，不显示库内 0 台，仍可找差异", async () => {
    const calls: string[] = [];
    const dom = install(
      async (url) => {
        calls.push(url);
        if (url === "/cloud/count") return response({ total: 5 });
        if (url === "/cloud/diff") return response({ orphans: [] });
        throw new Error(`unexpected ${url}`);
      },
      { libraryTotal: null },
    );

    expect(dom.lib.getAttribute("data-total")).toBeNull();
    dom.check.click();
    await flush();

    expect(dom.status.textContent).toBe("云上 5 台 · 库内未知");
    expect(dom.status.textContent).not.toContain("库内 0 台");
    expect(dom.status.className).toBe("cloud-status warntext");
    expect(dom.check.disabled).toBe(false);
    expect(dom.diff.getAttribute("hidden")).toBeNull();

    dom.diff.click();
    await flush();
    expect(calls).toEqual(["/cloud/count", "/cloud/diff"]);
    expect(dom.status.textContent).toBe("未找到差异，可能是有机器正在销毁，稍后重试");
  });

  it("truncated 且仍有孤儿：列表正常展示，同时提示结果可能不全", async () => {
    const dom = install(async (url) =>
      url === "/cloud/count"
        ? response({ total: 5 })
        : response({
            orphans: [
              {
                server_id: "srv_t",
                ip: "1.2.3.4",
                account_id: "acct_t",
                env: "prod",
                created_at: "2026-11-27T10:00:00Z",
              },
            ],
            truncated: true,
          }),
    );

    dom.check.click();
    await flush();
    dom.diff.click();
    await flush();

    expect(dom.status.textContent).toContain("结果可能不全");
    expect(dom.status.textContent).not.toContain("云上多出");
    expect(dom.status.className).toBe("cloud-status warntext");
    expect(dom.list.getAttribute("hidden")).toBeNull();
    expect(dom.list.textContent).toContain("srv_t · 1.2.3.4 · 账号 acct_t · prod · 创建于 2026-11-27");
    expect(dom.diff.disabled).toBe(false);
  });

  it("核对中禁用并防重复点击，完成后恢复；找差异同样禁用与恢复", async () => {
    const countGate = deferred<Response>();
    const diffGate = deferred<Response>();
    const calls: string[] = [];
    const dom = install(async (url) => {
      calls.push(url);
      return url === "/cloud/count" ? countGate.promise : diffGate.promise;
    });

    dom.check.click();
    expect(dom.check.disabled).toBe(true);
    expect(dom.status.textContent).toBe("核对中…");
    expect(dom.status.className).toBe("cloud-status dim");
    dom.check.click();
    expect(calls).toEqual(["/cloud/count"]);

    countGate.resolve(response({ total: 3 }));
    await flush();
    expect(dom.check.disabled).toBe(false);
    expect(dom.diff.getAttribute("hidden")).toBeNull();

    dom.diff.click();
    expect(dom.diff.disabled).toBe(true);
    expect(dom.status.textContent).toBe("正在拉取云上列表…");
    expect(dom.status.className).toBe("cloud-status dim");
    dom.diff.click();
    expect(calls).toEqual(["/cloud/count", "/cloud/diff"]);

    diffGate.resolve(response({ orphans: [] }));
    await flush();
    expect(dom.diff.disabled).toBe(false);
  });

  it("错误文案与颜色：超时、格式异常、HTTP 错误、网络异常、库内读取失败都恢复按钮", async () => {
    let mode = "timeout";
    const dom = install(async (url) => {
      if (url === "/cloud/count") {
        if (mode === "timeout") return response({ code: "timeout" }, 502);
        if (mode === "bad") return response({ code: "bad_response" }, 502);
        if (mode === "http") return response("upstream down", 500);
        if (mode === "network") throw new Error("network down");
        if (mode === "shape") return response({ total: "not-a-number" });
        return response({ total: 3 });
      }
      if (mode === "diff_timeout") return response({ code: "timeout" }, 502);
      if (mode === "diff_bad") return response({ code: "bad_response" }, 502);
      if (mode === "diff_http") return response("upstream down", 500);
      if (mode === "diff_network") throw new Error("network down");
      if (mode === "diff_db") return response({ code: "db_unavailable" }, 503);
      return response({ orphans: [] });
    });

    dom.check.click();
    await flush();
    expect(dom.status.textContent).toBe("连接云上接口超时，稍后重试");
    expect(dom.status.className).toBe("cloud-status dangertext");
    expect(dom.check.disabled).toBe(false);

    mode = "bad";
    dom.check.click();
    await flush();
    expect(dom.status.textContent).toBe("云上接口返回格式异常");
    expect(dom.status.className).toBe("cloud-status dangertext");
    expect(dom.check.disabled).toBe(false);

    mode = "http";
    dom.check.click();
    await flush();
    expect(dom.status.textContent).toBe("云上接口返回错误，稍后重试");
    expect(dom.status.className).toBe("cloud-status dangertext");
    expect(dom.check.disabled).toBe(false);

    mode = "network";
    dom.check.click();
    await flush();
    expect(dom.status.textContent).toBe("云上接口没有响应，稍后重试");
    expect(dom.status.className).toBe("cloud-status dangertext");
    expect(dom.check.disabled).toBe(false);

    mode = "shape";
    dom.check.click();
    await flush();
    expect(dom.status.textContent).toBe("云上接口返回错误，稍后重试");
    expect(dom.check.disabled).toBe(false);

    // 先成功一次让「找差异」出现，再逐个覆盖 diff 错误分支。
    mode = "ok";
    dom.check.click();
    await flush();
    expect(dom.diff.getAttribute("hidden")).toBeNull();

    for (const [nextMode, expected] of [
      ["diff_timeout", "连接云上接口超时，稍后重试"],
      ["diff_bad", "云上接口返回格式异常"],
      ["diff_http", "云上接口返回错误，稍后重试"],
      ["diff_network", "云上接口没有响应，稍后重试"],
      ["diff_db", "读取库内节点失败，稍后重试"],
    ] as const) {
      mode = nextMode;
      dom.diff.click();
      await flush();
      expect(dom.status.textContent).toBe(expected);
      expect(dom.status.className).toBe("cloud-status dangertext");
      expect(dom.diff.disabled).toBe(false);
    }
  });

  it("not_configured：核对与找差异都固定文案且保持禁用", async () => {
    const dom = install(async () => response({ code: "not_configured" }, 503));

    dom.check.click();
    await flush();
    expect(dom.status.textContent).toBe("未配置 DO 只读密钥");
    expect(dom.status.className).toBe("cloud-status dangertext");
    expect(dom.check.disabled).toBe(true);
    expect(dom.diff.getAttribute("hidden")).not.toBeNull();

    dom.diff.removeAttribute("hidden");
    dom.diff.click();
    await flush();
    expect(dom.status.textContent).toBe("未配置 DO 只读密钥");
    expect(dom.diff.disabled).toBe(true);
  });

  it("孤儿行只用 textContent 固定字段，不执行标签也不泄露额外字段", async () => {
    const dom = install(async (url) =>
      url === "/cloud/count"
        ? response({ total: 5 })
        : response({
            orphans: [
              {
                server_id: "",
                provider_id: "<img src=x onerror=alert(1)>",
                ip: "<script>alert(1)</script>",
                account_id: 'acct_"<b>',
                env: "<svg/onload=1>",
                created_at: "2026-11-27T10:00:00Z",
                token: "do_secret_token",
                secret: "leak",
              },
              { created_at: "short" },
            ],
          }),
    );

    dom.check.click();
    await flush();
    dom.diff.click();
    await flush();

    expect(dom.list.getAttribute("hidden")).toBeNull();
    expect(dom.list.children).toHaveLength(2);
    const first = dom.list.children[0];
    expect(first.tagName).toBe("DIV");
    expect(first.className).toBe("mono");
    expect(first.children).toHaveLength(0);
    expect(first.textContent).toBe(
      '<img src=x onerror=alert(1)> · <script>alert(1)</script> · 账号 acct_"<b> · <svg/onload=1> · 创建于 2026-11-27',
    );
    expect(dom.list.textContent).not.toContain("do_secret_token");
    expect(dom.list.textContent).not.toContain("leak");
    const second = dom.list.children[1];
    expect(second.tagName).toBe("DIV");
    expect(second.textContent).toBe("— · — · 账号 — · — · 创建于 —");
  });

  it("只在点击后请求 /cloud/count 与 /cloud/diff，不产生其它外部请求", async () => {
    const calls: string[] = [];
    const dom = install(async (url) => {
      calls.push(url);
      if (url === "/cloud/count") return response({ total: 3 });
      if (url === "/cloud/diff") return response({ orphans: [] });
      throw new Error(`unexpected ${url}`);
    });

    expect(calls).toEqual([]);
    dom.check.click();
    await flush();
    expect(calls).toEqual(["/cloud/count"]);
    dom.diff.click();
    await flush();
    expect(calls).toEqual(["/cloud/count", "/cloud/diff"]);
  });

  it("cloud → 账号视图 → cloud 保留已核对状态、按钮与孤儿列表 DOM", async () => {
    const dom = page();
    const status = dom.status;
    const list = dom.list;
    const check = dom.check;
    const diff = dom.diff;
    status.textContent = "云上 5 台 · 库内 3 台";
    status.className = "cloud-status warntext";
    diff.removeAttribute("hidden");
    const orphan = new FakeEl("div");
    orphan.className = "mono";
    orphan.textContent = "srv_abc · 1.2.3.4 · 账号 acct_abc · production · 创建于 2026-11-27";
    list.appendChild(orphan);
    list.removeAttribute("hidden");

    const assignCalls: string[] = [];
    const location = {
      pathname: "/",
      search: "?view=cloud",
      href: "/?view=cloud",
      assign: (url: string) => {
        assignCalls.push(url);
      },
    };
    const historyCalls: Array<{ type: "push" | "replace"; url: string }> = [];
    const applyUrl = (url: string): void => {
      const index = url.indexOf("?");
      location.pathname = index >= 0 ? url.slice(0, index) : url;
      location.search = index >= 0 ? url.slice(index) : "";
      location.href = url;
    };
    const history = {
      pushState: (_state: unknown, _title: string, url?: string) => {
        if (!url) return;
        historyCalls.push({ type: "push", url });
        applyUrl(url);
      },
      replaceState: (_state: unknown, _title: string, url?: string) => {
        if (!url) return;
        historyCalls.push({ type: "replace", url });
        applyUrl(url);
      },
    };
    const fetches: string[] = [];
    vi.stubGlobal("location", location);
    vi.stubGlobal("history", history);
    vi.stubGlobal("DOMParser", FakeDOMParser);
    try {
      const run = new Function("document", "fetch", clientScript()) as (
        doc: ClientDocument,
        fetchImpl: FetchLike,
      ) => void;
      run(dom.doc, async (url) => {
        fetches.push(url);
        if (url === "/") return response("accounts-page");
        if (url === "/?view=cloud") return response("cloud-page");
        throw new Error(`unexpected ${url}`);
      });

      // 侧栏切到账号视图：局部替换账号区，云上 DOM 只隐藏不替换。
      dom.sidebar.dispatch("click", dom.navAll);
      await flush();
      expect(fetches).toEqual(["/"]);
      expect(historyCalls).toEqual([{ type: "push", url: "/" }]);
      expect(dom.accountsPanel.getAttribute("hidden")).toBeNull();
      expect(dom.cloudPanel.getAttribute("hidden")).not.toBeNull();
      expect(dom.doc.getElementById("cloud-status")).toBe(status);
      expect(status.textContent).toBe("云上 5 台 · 库内 3 台");
      expect(status.className).toBe("cloud-status warntext");
      expect(dom.doc.getElementById("cloud-list")).toBe(list);
      expect(list.children).toEqual([orphan]);
      expect(list.getAttribute("hidden")).toBeNull();
      expect(dom.doc.getElementById("cloud-check")).toBe(check);
      expect(dom.doc.getElementById("cloud-diff")).toBe(diff);
      expect(diff.getAttribute("hidden")).toBeNull();

      // 横幅链接切回 cloud：本地切换不发 fetch，云上面板重新显示，已核对 DOM 原样保留。
      dom.main.dispatch("click", dom.bannerCloud);
      await flush();
      expect(fetches).toEqual(["/"]);
      expect(historyCalls).toEqual([
        { type: "push", url: "/" },
        { type: "push", url: "/?view=cloud" },
      ]);
      expect(dom.main.getAttribute("data-view")).toBe("cloud");
      expect(dom.accountsPanel.getAttribute("hidden")).not.toBeNull();
      expect(dom.cloudPanel.getAttribute("hidden")).toBeNull();
      expect(dom.doc.getElementById("cloud-status")).toBe(status);
      expect(status.textContent).toBe("云上 5 台 · 库内 3 台");
      expect(status.className).toBe("cloud-status warntext");
      expect(dom.doc.getElementById("cloud-list")).toBe(list);
      expect(list.children).toEqual([orphan]);
      expect(dom.doc.getElementById("cloud-check")).toBe(check);
      expect(dom.doc.getElementById("cloud-diff")).toBe(diff);
      expect(diff.getAttribute("hidden")).toBeNull();
      expect(assignCalls).toEqual([]);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
