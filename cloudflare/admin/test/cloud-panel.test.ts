import { describe, expect, it } from "vitest";

import type { ClientDocument, FetchLike } from "../src/client";
import { renderPage } from "../src/render";

// 只实现客户端真正用到的那几个成员；云上对账的三条状态都靠它断言。
class FakeEl {
  tagName: string;
  attributes: Record<string, string> = {};
  children: FakeEl[] = [];
  parentNode: FakeEl | null = null;
  className = "";
  disabled = false;
  type = "";
  colSpan = 1;
  title = "";
  private text = "";
  private listeners: Array<() => void> = [];

  constructor(tag: string) {
    this.tagName = tag.toUpperCase();
  }

  get textContent(): string {
    if (this.children.length) return this.children.map((child) => child.textContent).join("");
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

  addEventListener(_type: string, listener: () => void): void {
    this.listeners.push(listener);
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

  click(): void {
    for (const listener of this.listeners) listener();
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

  const table = make("table", "servers");
  const tbody = new FakeEl("tbody");
  table.appendChild(tbody);
  const row = new FakeEl("tr");
  tbody.appendChild(row);
  const cell = new FakeEl("td");
  row.appendChild(cell);
  const health = make("button", "health");
  health.setAttribute("data-health", "");
  health.setAttribute("data-env", "prod");
  health.setAttribute("data-server", "srv_alpha");
  health.setAttribute("data-url", "https://203.0.113.7:32100/mcp");
  cell.appendChild(health);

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

  return { doc, table, lib, status, check, diff, list };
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
        control_port: 32100,
        cert_not_after: null,
        last_seen_at: null,
        provider_gone_at: null,
        failure_code: null,
        failure_stage: null,
        account_id: "acct_ops",
        account_email: "ops@veyl.example",
        account_kind: "email",
        env: "prod",
      },
    ],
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
});
