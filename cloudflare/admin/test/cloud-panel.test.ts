import { describe, expect, it } from "vitest";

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
  type = "";
  colSpan = 1;
  title = "";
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

function page() {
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
  lib.setAttribute("data-total", "3");
  lib.textContent = "库内 prod 2 · dev 1";
  const status = make("span", "cloud-status");
  const check = make("button", "cloud-check");
  const diff = make("button", "cloud-diff");
  diff.setAttribute("hidden", "");
  const list = make("div", "cloud-list");
  list.setAttribute("hidden", "");

  const doc = {
    getElementById: (id: string) => byId.get(id) ?? null,
    createElement: (tag: string) => new FakeEl(tag),
  } as unknown as ClientDocument;

  return {
    doc,
    accounts,
    card,
    table,
    lib,
    status,
    check,
    diff,
    list,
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

function response(body: unknown, status = 200): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    json: async () => body,
    text: async () => (typeof body === "string" ? body : JSON.stringify(body)),
  } as unknown as Response;
}

function install(fakeFetch: FetchLike) {
  const dom = page();
  const run = new Function("document", "fetch", clientScript()) as (
    doc: ClientDocument,
    fetchImpl: FetchLike,
  ) => void;
  run(dom.doc, fakeFetch);
  return dom;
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
    expect(dom.status.className).toBe("dim");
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
    expect(dom.status.className).toBe("warntext");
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

  it("工具条筛选只隐藏账号卡，不改变库内台数与云上核对", async () => {
    const dom = install(async (url) =>
      url === "/cloud/count" ? response({ total: 3 }) : response({ orphans: [] }),
    );

    dom.filterProd.click();
    expect(dom.card.getAttribute("hidden")).toBeNull();
    dom.attentionToggle.checked = true;
    dom.attentionToggle.dispatch("change");
    expect(dom.card.getAttribute("hidden")).not.toBeNull();
    expect(dom.filterCount.textContent).toBe("显示 0 / 1 个账号");
    expect(dom.filterEmpty.getAttribute("hidden")).toBeNull();

    // 顶部库内台数与云上接口都不受筛选影响。
    expect(dom.lib.getAttribute("data-total")).toBe("3");
    expect(dom.lib.textContent).toBe("库内 prod 2 · dev 1");
    dom.check.click();
    await flush();
    expect(dom.status.textContent).toBe("云上 3 台 · 库内 3 台");
  });
});
