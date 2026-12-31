import { afterEach, describe, expect, it, vi } from "vitest";

import type { ClientDocument, FetchLike } from "../src/client";
import { renderPage } from "../src/render";
import { buildViewCounts, type AdminViewModel } from "../src/views";

interface FakeEvent {
  target: FakeEl;
  key?: string;
  button?: number;
  shiftKey?: boolean;
  metaKey?: boolean;
  ctrlKey?: boolean;
  altKey?: boolean;
  defaultPrevented?: boolean;
  preventDefault?: () => void;
  stopPropagation?: () => void;
}

const VOID_TAGS = new Set([
  "area",
  "base",
  "br",
  "col",
  "embed",
  "hr",
  "img",
  "input",
  "link",
  "meta",
  "param",
  "source",
  "track",
  "wbr",
]);

function decodeEntities(text: string): string {
  return text
    .replace(/&#x([0-9a-fA-F]+);/g, (_, hex: string) => String.fromCodePoint(parseInt(hex, 16)))
    .replace(/&#(\d+);/g, (_, dec: string) => String.fromCodePoint(Number(dec)))
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
    .replace(/&amp;/g, "&");
}

function escapeText(text: string): string {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

function escapeAttr(text: string): string {
  return escapeText(text).replace(/"/g, "&quot;").replace(/'/g, "&#39;");
}

function parseAttrs(source: string, el: FakeEl): void {
  const re = /([^\s=/>]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?/g;
  let match: RegExpExecArray | null;
  while ((match = re.exec(source))) {
    const name = match[1].toLowerCase();
    const raw = match[2] ?? match[3] ?? match[4] ?? "";
    el.setAttribute(name, decodeEntities(raw));
  }
}

function findTagEnd(html: string, start: number): number {
  let quote = "";
  for (let i = start; i < html.length; i += 1) {
    const ch = html[i];
    if (quote) {
      if (ch === quote) quote = "";
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === ">") {
      return i;
    }
  }
  return html.length - 1;
}

function parseFragment(html: string): FakeEl[] {
  const container = new FakeEl("fragment");
  const stack: FakeEl[] = [container];
  let i = 0;
  const addText = (raw: string): void => {
    const decoded = decodeEntities(raw);
    if (!decoded.trim()) return;
    stack[stack.length - 1].appendText(decoded);
  };
  while (i < html.length) {
    const lt = html.indexOf("<", i);
    if (lt === -1) {
      addText(html.slice(i));
      break;
    }
    if (lt > i) addText(html.slice(i, lt));
    if (html.startsWith("<!--", lt)) {
      const end = html.indexOf("-->", lt + 4);
      i = end === -1 ? html.length : end + 3;
      continue;
    }
    if (html.startsWith("<!", lt)) {
      const end = html.indexOf(">", lt + 2);
      i = end === -1 ? html.length : end + 1;
      continue;
    }
    const gt = findTagEnd(html, lt + 1);
    const raw = html.slice(lt + 1, gt).trim();
    i = gt + 1;
    if (raw.startsWith("/")) {
      const name = raw.slice(1).trim().toUpperCase();
      for (let j = stack.length - 1; j >= 1; j -= 1) {
        if (stack[j].tagName === name) {
          stack.length = j;
          break;
        }
      }
      continue;
    }
    const selfClose = raw.endsWith("/");
    const tagMatch = /^([a-zA-Z0-9:-]+)/.exec(raw);
    if (!tagMatch) continue;
    const tag = tagMatch[1];
    const el = new FakeEl(tag);
    const attrSource = raw.slice(tagMatch[0].length, selfClose ? raw.length - 1 : raw.length);
    parseAttrs(attrSource, el);
    stack[stack.length - 1].appendChild(el);
    const upper = tag.toUpperCase();
    if (upper === "SCRIPT" || upper === "STYLE") {
      const close = html.toLowerCase().indexOf(`</${tag.toLowerCase()}>`, i);
      if (close === -1) {
        i = html.length;
      } else {
        if (upper === "STYLE") el.appendText(html.slice(i, close));
        i = close + tag.length + 3;
      }
      continue;
    }
    if (!selfClose && !VOID_TAGS.has(upper.toLowerCase())) stack.push(el);
  }
  return container.children.slice();
}

class FakeEl {
  tagName: string;
  attributes: Record<string, string> = {};
  children: FakeEl[] = [];
  parentNode: FakeEl | null = null;
  className = "";
  disabled = false;
  checked = false;
  value = "";
  type = "";
  title = "";
  style = { overflow: "" };
  focusCount = 0;
  selectionStart: number | null = null;
  selectionEnd: number | null = null;
  private text = "";
  private listeners: Record<string, Array<(event: FakeEvent) => void>> = {};

  constructor(tag: string) {
    this.tagName = tag.toUpperCase();
  }

  appendText(value: string): void {
    this.text += value;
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

  get innerHTML(): string {
    let out = this.text ? escapeText(this.text) : "";
    for (const child of this.children) out += child.outerHTML;
    return out;
  }

  set innerHTML(value: string) {
    const nodes = parseFragment(value);
    this.text = "";
    this.children = [];
    for (const node of nodes) {
      node.parentNode = this;
      this.children.push(node);
    }
  }

  get outerHTML(): string {
    const tag = this.tagName.toLowerCase();
    const attrs: Record<string, string> = { ...this.attributes };
    if (this.className && !("class" in attrs)) attrs.class = this.className;
    const attrText = Object.entries(attrs)
      .map(([name, value]) => ` ${name}="${escapeAttr(value)}"`)
      .join("");
    if (VOID_TAGS.has(tag)) return `<${tag}${attrText}>`;
    return `<${tag}${attrText}>${this.innerHTML}</${tag}>`;
  }

  appendChild(child: FakeEl): FakeEl {
    child.parentNode = this;
    this.children.push(child);
    return child;
  }

  setAttribute(name: string, value: string): void {
    this.attributes[name] = String(value);
    if (name === "class") this.className = String(value);
    if (name === "value") this.value = String(value);
    if (name === "checked") this.checked = true;
    if (name === "disabled") this.disabled = true;
  }

  getAttribute(name: string): string | null {
    return name in this.attributes ? this.attributes[name] : null;
  }

  removeAttribute(name: string): void {
    delete this.attributes[name];
    if (name === "class") this.className = "";
    if (name === "checked") this.checked = false;
    if (name === "disabled") this.disabled = false;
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

  click(extra: Partial<FakeEvent> = {}): void {
    this.dispatch("click", this, extra);
  }

  clickOn(target: FakeEl, extra: Partial<FakeEvent> = {}): void {
    this.dispatch("click", target, extra);
  }

  keydownOn(
    target: FakeEl,
    key: string,
    extra: Partial<FakeEvent> = {},
  ): { prevented: boolean; stopped: boolean } {
    let prevented = false;
    let stopped = false;
    this.dispatch("keydown", target, {
      key,
      ...extra,
      preventDefault: () => {
        prevented = true;
      },
      stopPropagation: () => {
        stopped = true;
      },
    });
    return { prevented, stopped };
  }
}

class FakeDocument {
  body = new FakeEl("body");

  getElementById(id: string): FakeEl | null {
    return findById(this.body, id);
  }

  createElement(tag: string): FakeEl {
    return new FakeEl(tag);
  }
}

class FakeDOMParser {
  parseFromString(html: string, _type: string): { body: FakeEl; documentElement: FakeEl } {
    const body = new FakeEl("body");
    for (const node of parseFragment(html)) body.appendChild(node);
    return { body, documentElement: body };
  }
}

function childrenOf(node: FakeEl): FakeEl[] {
  return node.children;
}

function findAll(root: FakeEl | null, pred: (el: FakeEl) => boolean): FakeEl[] {
  const out: FakeEl[] = [];
  if (!root) return out;
  if (pred(root)) out.push(root);
  for (const child of childrenOf(root)) {
    for (const found of findAll(child, pred)) out.push(found);
  }
  return out;
}

function findById(root: FakeEl | null, id: string): FakeEl | null {
  return findAll(root, (el) => el.getAttribute("id") === id)[0] ?? null;
}

function byAttr(root: FakeEl | null, attr: string, value?: string): FakeEl[] {
  return findAll(root, (el) => {
    const actual = el.getAttribute(attr);
    return actual !== null && (value === undefined || actual === value);
  });
}

function hasClass(el: FakeEl, cls: string): boolean {
  return ` ${el.className} `.includes(` ${cls} `);
}

function response(html: string, status = 200): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    text: async () => html,
    json: async () => JSON.parse(html),
  } as unknown as Response;
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

async function flush(): Promise<void> {
  for (let i = 0; i < 40; i += 1) await Promise.resolve();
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
    library: { prod: 1, dev: 0 },
  });
  const open = html.indexOf("<script nonce=");
  return html.slice(html.indexOf(">", open) + 1, html.indexOf("</script>", open));
}

interface PageSpec {
  view?: string;
  env?: string;
  attention?: boolean;
  q?: string;
  sort?: string;
  page?: number;
  totalPages?: number;
  total?: number;
  totalAll?: number;
  title?: string;
  desc?: string;
  accountsHtml?: string;
  empty?: boolean;
  emptyMessage?: string;
  filterCountText?: string;
  navCounts?: { all?: string; paid?: string; unpaid?: string };
  envCounts?: { all?: number; prod?: number; dev?: number };
  envActive?: string;
  cloudHidden?: boolean;
  accountsHidden?: boolean;
  partial?: boolean;
  cloudLibraryTotal?: string | null;
  cloudLibText?: string;
  cloudNoteText?: string;
}

function queryOf(spec: PageSpec): {
  view: string;
  env: string;
  attention: boolean;
  q: string;
  sort: string;
  page: number;
} {
  const view = spec.view === "paid" || spec.view === "unpaid" || spec.view === "cloud" ? spec.view : "all";
  if (view === "cloud") {
    return { view, env: "all", attention: false, q: "", sort: "attention", page: 1 };
  }
  return {
    view,
    env: spec.env === "prod" || spec.env === "dev" ? spec.env : "all",
    attention: spec.attention === true,
    q: (spec.q ?? "").trim().slice(0, 100),
    sort: spec.sort === "title" ? "title" : "attention",
    page: typeof spec.page === "number" && spec.page >= 1 ? spec.page : 1,
  };
}

function canonicalUrl(spec: PageSpec): string {
  const q = queryOf(spec);
  if (q.view === "cloud") return "/?view=cloud";
  const params = new URLSearchParams();
  if (q.view !== "all") params.set("view", q.view);
  if (q.env !== "all") params.set("env", q.env);
  if (q.attention) params.set("attention", "1");
  if (q.q !== "") params.set("q", q.q);
  if (q.sort !== "attention") params.set("sort", q.sort);
  if (q.page > 1) params.set("page", String(q.page));
  const qs = params.toString();
  return qs ? `/?${qs}` : "/";
}

function defaultAccountsHtml(spec: PageSpec): string {
  const q = queryOf(spec);
  return `<li class="account-row" data-account-key="prod:acct_default" data-account-type="node">
    <div class="account-summary">
      <h3 class="account-title" id="account-title-0">alice@example.com</h3>
      <p class="summary-text">结果 q=${escapeText(q.q)} page=${q.page}</p>
      <button type="button" class="btn expand-btn" data-expand aria-expanded="false" aria-controls="account-detail-0">展开节点（1）</button>
    </div>
    <div id="account-detail-0" class="account-detail" hidden>
      <ol class="node-list">
        <li class="node-item" data-node-key="prod:srv_a" data-node-id="srv_a" data-env="prod">
          <div class="node-line1">
            <span class="node-name">alpha</span>
            <button type="button" class="btn btn-text" data-health data-env="prod" data-server="srv_a" data-url="https://203.0.113.7:32100/mcp" data-name="alpha" aria-expanded="false" aria-label="查看 alpha 的健康">查看健康</button>
          </div>
        </li>
      </ol>
    </div>
  </li>`;
}

function paginationHtml(spec: PageSpec, position: "top" | "bottom"): string {
  const q = queryOf(spec);
  const total = spec.total ?? 25;
  const totalPages = spec.totalPages ?? 2;
  const hidden = total === 0 ? " hidden" : "";
  const page = q.page;
  const start = total === 0 ? 0 : (page - 1) * 20 + 1;
  const end = total === 0 ? 0 : Math.min(total, page * 20);
  const link = (target: number, label: string, disabled: boolean): string =>
    disabled
      ? `<button type="button" class="page-btn" disabled aria-label="${label}">${label}</button>`
      : `<a class="page-btn" href="${escapeAttr(canonicalUrl({ ...spec, page: target }))}" aria-label="${label}">${label}</a>`;
  const atFirst = page <= 1;
  const atLast = page >= totalPages;
  const totalText = spec.partial ? "—" : String(total);
  const totalPagesText = spec.partial ? "—" : String(totalPages);
  return `<nav class="pagination${position === "bottom" ? " pagination-bottom" : ""}" aria-label="分页（${position === "top" ? "顶部" : "底部"}）" data-pagination${hidden}>
    <span class="page-summary num" data-page-summary>第 ${start}–${end} 个，共 ${totalText} 个</span>
    <div class="page-controls">${link(1, "首页", atFirst)}${link(Math.max(1, page - 1), "上一页", atFirst)}<span class="page-current num" aria-current="page">第 ${page} / ${totalPagesText} 页</span>${link(Math.min(totalPages, page + 1), "下一页", atLast)}${link(totalPages, "末页", atLast)}</div>
  </nav>`;
}

function pageHtml(spec: PageSpec = {}): string {
  const q = queryOf(spec);
  const view = q.view;
  const env = q.env;
  const attention = q.attention;
  const sort = q.sort;
  const page = q.page;
  const total = spec.total ?? 25;
  const totalPages = spec.totalPages ?? 2;
  const empty = spec.empty === true;
  const totalAll = spec.totalAll ?? total;
  const title = spec.title ?? "全部账号";
  const desc = spec.desc ?? "全部在管账号";
  const accountsHtml = spec.accountsHtml ?? defaultAccountsHtml(spec);
  const navCounts = spec.navCounts ?? { all: String(total), paid: "3", unpaid: "22" };
  const envCounts = spec.envCounts ?? { all: total, prod: total, dev: 0 };
  const envActive = spec.envActive ?? env;
  const accountsHidden = spec.accountsHidden ?? view === "cloud";
  const cloudHidden = spec.cloudHidden ?? view !== "cloud";
  const message = spec.emptyMessage ?? (q.q ? `没有匹配「${q.q}」的账号。` : "当前筛选下没有账号。");
  const searchClearHidden = q.q === "" ? " hidden" : "";
  const cloudTotalAttr =
    spec.cloudLibraryTotal === null
      ? ""
      : ` data-total="${escapeAttr(spec.cloudLibraryTotal ?? "3")}"`;
  const cloudLibText = spec.cloudLibText ?? "库内 prod 2 · dev 1";
  const cloudNoteText =
    spec.cloudNoteText ?? "库内台数是页面渲染时的快照；核对只读 DigitalOcean，不修改任何机器。";
  return `<aside class="sidebar" id="sidebar">
    <button type="button" class="sidebar-close" id="sidebar-close">关闭</button>
    <nav aria-label="主导航">
      <a class="nav-item" href="/" data-view="all"${view === "all" ? ' aria-current="page"' : ""}>全部账号<span class="nav-count num" data-nav-count="all">${escapeText(navCounts.all ?? "")}</span></a>
      <a class="nav-item" href="?view=paid" data-view="paid"${view === "paid" ? ' aria-current="page"' : ""}>已充值账号<span class="nav-count num" data-nav-count="paid">${escapeText(navCounts.paid ?? "")}</span></a>
      <a class="nav-item" href="?view=unpaid" data-view="unpaid"${view === "unpaid" ? ' aria-current="page"' : ""}>未充值账号<span class="nav-count num" data-nav-count="unpaid">${escapeText(navCounts.unpaid ?? "")}</span></a>
      <a class="nav-item" href="?view=cloud" data-view="cloud"${view === "cloud" ? ' aria-current="page"' : ""}>云上对账</a>
    </nav>
    <a class="logout-link" href="/cdn-cgi/access/logout">退出</a>
  </aside>
  <div class="backdrop" id="backdrop"></div>
  <button type="button" class="menu-btn" id="nav-toggle" aria-expanded="false" aria-controls="sidebar" aria-label="打开导航">菜单</button>
  <main id="main" class="main" tabindex="-1" data-view="${view}" data-env="${env}" data-attention-filter="${attention ? "1" : "0"}">
    <section class="banner" aria-label="问题概览">待处理 0 台<span class="cloud"><span class="banner-lib num">库内 prod 2 · dev 1</span><a class="banner-link" href="?view=cloud" data-view="cloud">云上对账 →</a></span></section>
    <section data-view-panel="accounts" aria-labelledby="accounts-title"${accountsHidden ? " hidden" : ""}>
      <header class="page-head">
        <h1 id="accounts-title" tabindex="-1">${escapeText(title)}</h1>
        <p class="page-desc" id="accounts-desc">${escapeText(desc)}</p>
        <div class="toolbar" data-toolbar>
          <form class="toolbar-form" method="get" action="/" id="filter-search-form">
            <input class="search-input" id="filter-search" type="search" name="q" maxlength="100" aria-label="搜索账号、节点或 IP" value="${escapeAttr(q.q)}">
            <button type="button" class="search-clear" id="filter-search-clear" data-search-clear aria-label="清除搜索"${searchClearHidden}>清除</button>
            <noscript><button type="submit" class="btn">搜索</button></noscript>
          </form>
          <form class="toolbar-form" method="get" action="/">
            <select class="sort-select" id="filter-sort" name="sort" aria-label="排序">
              <option value="attention"${sort === "attention" ? " selected" : ""}>待处理优先（默认）</option>
              <option value="title"${sort === "title" ? " selected" : ""}>账号名 A–Z</option>
            </select>
          </form>
          <div class="filter-env" role="group" aria-label="环境">
            <button type="button" class="seg-btn" id="filter-all" data-filter-env="all" aria-pressed="${envActive === "all" ? "true" : "false"}">全部<span class="seg-count num">${envCounts.all ?? 0}</span></button>
            <button type="button" class="seg-btn" id="filter-prod" data-filter-env="prod" aria-pressed="${envActive === "prod" ? "true" : "false"}">prod<span class="seg-count num">${envCounts.prod ?? 0}</span></button>
            <button type="button" class="seg-btn" id="filter-dev" data-filter-env="dev" aria-pressed="${envActive === "dev" ? "true" : "false"}">dev<span class="seg-count num">${envCounts.dev ?? 0}</span></button>
          </div>
          <label class="filter-attention"><input type="checkbox" id="filter-attention"${attention ? " checked" : ""}> 仅看待处理</label>
          <span class="filter-count num" id="filter-count" role="status" aria-live="polite" aria-atomic="true">${escapeText(spec.filterCountText ?? `显示 ${total} / ${totalAll} 个账号`)}</span>
        </div>
      </header>
      <div class="empty" id="filter-empty" role="status"${empty ? "" : " hidden"}><span>${escapeText(message)}</span> <button type="button" class="btn btn-text" data-search-clear aria-label="清除搜索">清除搜索</button> <button type="button" class="btn btn-text" id="filter-clear">清除筛选</button></div>
      ${paginationHtml(spec, "top")}
      <section class="account-panel" id="accounts" aria-labelledby="account-list-title">
        <h2 class="sr-only" id="account-list-title">账号列表</h2>
        <ul class="account-list" id="account-list" data-result-q="${escapeAttr(q.q)}" data-result-page="${page}">${accountsHtml}</ul>
      </section>
      ${paginationHtml(spec, "bottom")}
    </section>
    <section data-view-panel="cloud" aria-labelledby="view-title-cloud"${cloudHidden ? " hidden" : ""}>
      <header class="page-head"><h1 id="view-title-cloud">云上对账</h1></header>
      <div class="cloud-panel">
        <span class="cloud-lib num" id="cloud-lib"${cloudTotalAttr}>${escapeText(cloudLibText)}</span>
        <button type="button" class="btn" id="cloud-check">核对云上</button>
        <button type="button" class="btn" id="cloud-diff" hidden>找差异</button>
        <span class="cloud-status" id="cloud-status" role="status" aria-live="polite" aria-atomic="true"></span>
        <div id="cloud-list" class="cloud-list" hidden></div>
        <p class="cloud-note">${escapeText(cloudNoteText)}</p>
      </div>
    </section>
    <div class="sr-only" id="copy-status" role="status" aria-live="polite" aria-atomic="true"></div>
  </main>`;
}

function pageFromUrl(url: string, overrides: Partial<PageSpec> = {}): string {
  const index = url.indexOf("?");
  const params = new URLSearchParams(index >= 0 ? url.slice(index) : "");
  const view = params.get("view") ?? "all";
  const q = params.get("q") ?? "";
  const page = Number(params.get("page") ?? "1");
  return pageHtml({
    view,
    env: params.get("env") ?? "all",
    attention: params.get("attention") === "1",
    q,
    sort: params.get("sort") === "title" ? "title" : "attention",
    page,
    totalPages: 2,
    total: 25,
    title: q ? `搜索 ${q}` : "全部账号",
    desc: q ? `搜索描述 ${q}` : "全部描述",
    filterCountText: q ? "显示 2 / 25 个账号" : "显示 25 / 25 个账号",
    navCounts: { all: q ? "9" : "25", paid: "3", unpaid: "22" },
    accountsHtml: `<li class="account-row" data-account-key="prod:acct_${q || "all"}_${page}"><div class="account-summary"><h3 class="account-title">${q || "all"} page ${page}</h3></div></li>`,
    ...overrides,
  });
}

interface Mounted {
  doc: FakeDocument;
  root: FakeEl;
  location: { pathname: string; search: string; href: string; assign: (url: string) => void };
  historyCalls: Array<{ type: "push" | "replace"; url: string }>;
  assignCalls: string[];
  scrollCalls: Array<[number, number]>;
  fetchCalls: Array<{ url: string; init: RequestInit }>;
  popstateListeners: Array<() => void>;
  dispatchPopstate: (search: string) => void;
}

function mount(initial: PageSpec, handler: FetchLike): Mounted {
  const doc = new FakeDocument();
  for (const node of parseFragment(pageHtml(initial))) doc.body.appendChild(node);
  const initialUrl = canonicalUrl(initial);
  const index = initialUrl.indexOf("?");
  const location = {
    pathname: index >= 0 ? initialUrl.slice(0, index) : initialUrl,
    search: index >= 0 ? initialUrl.slice(index) : "",
    href: initialUrl,
    assign: (url: string) => {
      assignCalls.push(url);
    },
  };
  const historyCalls: Array<{ type: "push" | "replace"; url: string }> = [];
  const assignCalls: string[] = [];
  const scrollCalls: Array<[number, number]> = [];
  const fetchCalls: Array<{ url: string; init: RequestInit }> = [];
  const popstateListeners: Array<() => void> = [];
  const applyUrl = (url: string): void => {
    const qIndex = url.indexOf("?");
    location.pathname = qIndex >= 0 ? url.slice(0, qIndex) : url;
    location.search = qIndex >= 0 ? url.slice(qIndex) : "";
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
  const dispatchPopstate = (search: string): void => {
    location.pathname = "/";
    location.search = search;
    location.href = `/${search}`;
    for (const listener of popstateListeners) listener();
  };
  vi.stubGlobal("location", location);
  vi.stubGlobal("history", history);
  vi.stubGlobal("DOMParser", FakeDOMParser);
  vi.stubGlobal("innerWidth", 1280);
  vi.stubGlobal("scrollTo", (x: number, y: number) => {
    scrollCalls.push([x, y]);
  });
  vi.stubGlobal("addEventListener", (type: string, listener: () => void) => {
    if (type === "popstate") popstateListeners.push(listener);
  });
  const fakeFetch: FetchLike = (url, init) => {
    fetchCalls.push({ url, init });
    return handler(url, init);
  };
  const install = new Function("document", "fetch", clientScript()) as (
    document: ClientDocument,
    fetchImpl: FetchLike,
  ) => void;
  install(doc as unknown as ClientDocument, fakeFetch);
  return {
    doc,
    root: doc.getElementById("main")!,
    location,
    historyCalls,
    assignCalls,
    scrollCalls,
    fetchCalls,
    popstateListeners,
    dispatchPopstate,
  };
}

function aborted(signal: unknown): boolean {
  return (signal as { aborted?: boolean } | null | undefined)?.aborted === true;
}

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("B4b 搜索交互与局部刷新", () => {
  it("输入 250ms debounce、Enter 立即、clear 清空并回焦；搜索框 DOM/焦点/光标保持", async () => {
    vi.useFakeTimers();
    const m = mount({ total: 25, totalPages: 2 }, async (url) =>
      response(pageFromUrl(url)),
    );
    const input = m.doc.getElementById("filter-search")!;
    const clear = m.doc.getElementById("filter-search-clear")!;
    const accounts = m.doc.getElementById("accounts")!;

    input.value = "ali";
    input.selectionStart = 1;
    input.selectionEnd = 3;
    input.dispatch("input");
    expect(m.fetchCalls).toHaveLength(0);
    expect(m.historyCalls).toHaveLength(0);
    vi.advanceTimersByTime(249);
    expect(m.fetchCalls).toHaveLength(0);
    vi.advanceTimersByTime(1);
    await flush();

    expect(m.fetchCalls[0].url).toBe("/?q=ali");
    expect(m.fetchCalls[0].init.method).toBe("GET");
    expect(m.historyCalls[0]).toEqual({ type: "replace", url: "/?q=ali" });
    expect(m.assignCalls).toEqual([]);
    expect(m.doc.getElementById("filter-search")).toBe(input);
    expect(input.value).toBe("ali");
    expect(input.focusCount).toBe(0);
    expect(input.selectionStart).toBe(1);
    expect(input.selectionEnd).toBe(3);
    expect(m.doc.getElementById("accounts")).toBe(accounts);
    expect(m.doc.getElementById("account-list")!.getAttribute("data-result-q")).toBe("ali");
    expect(m.doc.getElementById("accounts-title")!.textContent).toBe("搜索 ali");
    expect(m.doc.getElementById("accounts-desc")!.textContent).toBe("搜索描述 ali");
    expect(m.doc.getElementById("filter-count")!.textContent).toBe("显示 2 / 25 个账号");
    expect(m.doc.getElementById("filter-search-clear")!.getAttribute("hidden")).toBeNull();
    const navCount = byAttr(m.doc.getElementById("sidebar"), "data-nav-count", "all")[0];
    expect(navCount.textContent).toBe("9");

    // Enter 立即触发并取消 pending debounce。
    input.value = "bob";
    input.dispatch("input");
    const flags = input.keydownOn(input, "Enter");
    expect(flags.prevented).toBe(true);
    await flush();
    expect(m.fetchCalls).toHaveLength(2);
    expect(m.fetchCalls[1].url).toBe("/?q=bob");
    expect(m.historyCalls[1]).toEqual({ type: "replace", url: "/?q=bob" });
    vi.advanceTimersByTime(300);
    await flush();
    expect(m.fetchCalls).toHaveLength(2);

    // clear：立即清空 q、replaceState、回焦搜索框。
    m.root.clickOn(clear);
    await flush();
    expect(input.value).toBe("");
    expect(input.focusCount).toBe(1);
    expect(m.historyCalls[2]).toEqual({ type: "replace", url: "/" });
    expect(m.fetchCalls[2].url).toBe("/");
    expect(m.assignCalls).toEqual([]);
  });

  it("表单 submit 也走搜索并阻止整页提交", async () => {
    const m = mount({ total: 25, totalPages: 2 }, async (url) =>
      response(pageFromUrl(url)),
    );
    const input = m.doc.getElementById("filter-search")!;
    const form = m.doc.getElementById("filter-search-form")!;
    input.value = "carol";
    let prevented = false;
    form.dispatch("submit", form, {
      preventDefault: () => {
        prevented = true;
      },
    });
    await flush();
    expect(prevented).toBe(true);
    expect(m.fetchCalls[0].url).toBe("/?q=carol");
    expect(m.historyCalls[0]).toEqual({ type: "replace", url: "/?q=carol" });
  });
});

describe("B4b 排序/环境/attention/view/分页与 History", () => {
  it("排序/环境 pushState、attention replaceState；view 切换保留参数，cloud 清空且保留云上 DOM", async () => {
    const initial: PageSpec = {
      view: "paid",
      env: "prod",
      attention: true,
      q: "alice",
      sort: "attention",
      page: 2,
      total: 25,
      totalPages: 2,
    };
    const m = mount(initial, async (url) => response(pageFromUrl(url)));
    const cloudStatus = m.doc.getElementById("cloud-status")!;
    const cloudList = m.doc.getElementById("cloud-list")!;
    cloudStatus.textContent = "云上 3 台 · 库内 3 台";
    const orphan = new FakeEl("div");
    orphan.textContent = "srv_orphan";
    cloudList.appendChild(orphan);
    cloudList.removeAttribute("hidden");

    const sort = m.doc.getElementById("filter-sort")!;
    sort.value = "title";
    sort.dispatch("change");
    await flush();
    expect(m.historyCalls[0]).toEqual({
      type: "push",
      url: "/?view=paid&env=prod&attention=1&q=alice&sort=title",
    });
    expect(m.fetchCalls[0].url).toBe("/?view=paid&env=prod&attention=1&q=alice&sort=title");
    expect(m.assignCalls).toEqual([]);

    const dev = m.doc.getElementById("filter-dev")!;
    dev.click();
    await flush();
    expect(m.historyCalls[1]).toEqual({
      type: "push",
      url: "/?view=paid&env=dev&attention=1&q=alice&sort=title",
    });
    expect(m.doc.getElementById("filter-dev")!.getAttribute("aria-pressed")).toBe("true");
    expect(m.doc.getElementById("filter-prod")!.getAttribute("aria-pressed")).toBe("false");

    const attention = m.doc.getElementById("filter-attention")!;
    attention.checked = false;
    attention.dispatch("change");
    await flush();
    expect(m.historyCalls[2]).toEqual({
      type: "replace",
      url: "/?view=paid&env=dev&q=alice&sort=title",
    });

    // 侧栏普通左键点击 view：pushState，保留 env/q/sort。
    const sidebar = m.doc.getElementById("sidebar")!;
    const unpaid = byAttr(sidebar, "data-view", "unpaid")[0];
    sidebar.clickOn(unpaid);
    await flush();
    expect(m.historyCalls[3]).toEqual({
      type: "push",
      url: "/?view=unpaid&env=dev&q=alice&sort=title",
    });
    expect(m.doc.getElementById("accounts-title")!.textContent).toBe("搜索 alice");

    // 云上链接（横幅）：cloud 清空所有账号参数、本地切换不发 fetch，并保留云上面板 DOM。
    const bannerCloud = byAttr(m.root, "data-view", "cloud")[0];
    m.root.clickOn(bannerCloud);
    await flush();
    expect(m.historyCalls[4]).toEqual({ type: "push", url: "/?view=cloud" });
    expect(m.fetchCalls).toHaveLength(4);
    expect(m.root.getAttribute("data-view")).toBe("cloud");
    expect(m.doc.getElementById("filter-search")!.value).toBe("");
    expect(byAttr(m.root, "data-view-panel", "accounts")[0].getAttribute("hidden")).not.toBeNull();
    expect(byAttr(m.root, "data-view-panel", "cloud")[0].getAttribute("hidden")).toBeNull();
    expect(byAttr(sidebar, "data-view", "cloud")[0].getAttribute("aria-current")).toBe("page");
    expect(m.doc.getElementById("cloud-status")).toBe(cloudStatus);
    expect(cloudStatus.textContent).toBe("云上 3 台 · 库内 3 台");
    expect(m.doc.getElementById("cloud-list")).toBe(cloudList);
    expect(cloudList.children).toEqual([orphan]);

    // 从 cloud 回账号视图：回到默认参数，重新 fetch。
    const all = byAttr(sidebar, "data-view", "all")[0];
    sidebar.clickOn(all);
    await flush();
    expect(m.historyCalls[5]).toEqual({ type: "push", url: "/" });
    expect(m.fetchCalls[4].url).toBe("/");
    expect(byAttr(m.root, "data-view-panel", "accounts")[0].getAttribute("hidden")).toBeNull();
    expect(byAttr(m.root, "data-view-panel", "cloud")[0].getAttribute("hidden")).not.toBeNull();
    expect(m.doc.getElementById("cloud-status")).toBe(cloudStatus);
    expect(cloudStatus.textContent).toBe("云上 3 台 · 库内 3 台");
    expect(cloudList.children).toEqual([orphan]);
    expect(m.root.focusCount).toBe(0);
  });

  it("切 cloud 本地切换取消 pending 请求与搜索 timer，迟到响应不覆盖，不 fetch", async () => {
    vi.useFakeTimers();
    const gate = deferred<Response>();
    const signals: unknown[] = [];
    const m = mount({ total: 25, totalPages: 2 }, async (_url, init) => {
      signals.push(init.signal);
      return gate.promise;
    });
    const cloudStatus = m.doc.getElementById("cloud-status")!;
    cloudStatus.textContent = "云上 7 台 · 库内 7 台";
    const cloudList = m.doc.getElementById("cloud-list")!;
    cloudList.textContent = "srv_orphan";

    const sort = m.doc.getElementById("filter-sort")!;
    sort.value = "title";
    sort.dispatch("change");
    await flush();
    expect(m.fetchCalls).toHaveLength(1);
    expect(aborted(signals[0])).toBe(false);

    const input = m.doc.getElementById("filter-search")!;
    input.value = "ali";
    input.dispatch("input");
    const bannerCloud = byAttr(m.root, "data-view", "cloud")[0];
    m.root.clickOn(bannerCloud);

    expect(aborted(signals[0])).toBe(true);
    expect(m.fetchCalls).toHaveLength(1);
    expect(m.historyCalls).toEqual([
      { type: "push", url: "/?sort=title" },
      { type: "push", url: "/?view=cloud" },
    ]);
    expect(input.value).toBe("");
    expect(m.root.getAttribute("data-view")).toBe("cloud");
    expect(byAttr(m.root, "data-view-panel", "accounts")[0].getAttribute("hidden")).not.toBeNull();
    expect(byAttr(m.root, "data-view-panel", "cloud")[0].getAttribute("hidden")).toBeNull();
    expect(m.doc.getElementById("cloud-status")).toBe(cloudStatus);
    expect(cloudStatus.textContent).toBe("云上 7 台 · 库内 7 台");
    expect(m.doc.getElementById("cloud-list")).toBe(cloudList);
    expect(cloudList.textContent).toBe("srv_orphan");

    vi.advanceTimersByTime(300);
    await flush();
    expect(m.fetchCalls).toHaveLength(1);

    gate.resolve(
      response(
        pageFromUrl("/?sort=title", {
          accountsHtml:
            '<li class="account-row" data-account-key="prod:late_cloud"><div class="account-summary"><h3 class="account-title">late cloud</h3></div></li>',
        }),
      ),
    );
    await flush();
    expect(m.root.textContent).not.toContain("late cloud");
    expect(m.root.getAttribute("data-view")).toBe("cloud");
    expect(byAttr(m.root, "data-view-panel", "cloud")[0].getAttribute("hidden")).toBeNull();
  });

  it("局部刷新同步云上库内台数与说明，保留核对结果，再次核对读取最新 data-total", async () => {
    const m = mount({ total: 25, totalPages: 2 }, async (url) => {
      if (url === "/cloud/count") return response(JSON.stringify({ total: 5 }));
      return response(
        pageFromUrl(url, {
          cloudLibraryTotal: null,
          cloudLibText: "库内 prod — · dev —",
          cloudNoteText:
            "库内台数是页面渲染时的快照；核对只读 DigitalOcean，不修改任何机器。 部分环境读取失败，库内台数不完整，无法作为核对基准。",
        }),
      );
    });
    const cloudLib = m.doc.getElementById("cloud-lib")!;
    const cloudStatus = m.doc.getElementById("cloud-status")!;
    const cloudDiff = m.doc.getElementById("cloud-diff")!;
    const cloudList = m.doc.getElementById("cloud-list")!;
    const orphan = new FakeEl("div");
    orphan.textContent = "srv_orphan";
    cloudList.appendChild(orphan);
    cloudList.removeAttribute("hidden");
    expect(cloudLib.getAttribute("data-total")).toBe("3");

    m.doc.getElementById("cloud-check")!.click();
    await flush();
    expect(cloudStatus.textContent).toBe("云上 5 台 · 库内 3 台");
    expect(cloudStatus.className).toBe("cloud-status warntext");
    expect(cloudDiff.getAttribute("hidden")).toBeNull();

    const sort = m.doc.getElementById("filter-sort")!;
    sort.value = "title";
    sort.dispatch("change");
    await flush();
    expect(m.doc.getElementById("cloud-lib")).toBe(cloudLib);
    expect(cloudLib.textContent).toBe("库内 prod — · dev —");
    expect(cloudLib.getAttribute("data-total")).toBeNull();
    expect(findAll(m.root, (el) => hasClass(el, "cloud-note"))[0].textContent).toContain(
      "部分环境读取失败，库内台数不完整，无法作为核对基准。",
    );
    expect(m.doc.getElementById("cloud-status")).toBe(cloudStatus);
    expect(cloudStatus.textContent).toBe("云上 5 台 · 库内 3 台");
    expect(m.doc.getElementById("cloud-list")).toBe(cloudList);
    expect(cloudList.children).toEqual([orphan]);
    expect(cloudDiff.getAttribute("hidden")).toBeNull();

    m.doc.getElementById("cloud-check")!.click();
    await flush();
    expect(cloudStatus.textContent).toBe("云上 5 台 · 库内未知");
    expect(cloudStatus.className).toBe("cloud-status warntext");
    expect(cloudStatus.textContent).not.toContain("库内 0 台");
  });

  it("云上库内台数从未知刷新为已知后，核对按最新 data-total 比较", async () => {
    const m = mount(
      {
        total: 25,
        totalPages: 2,
        cloudLibraryTotal: null,
        cloudLibText: "库内 prod — · dev —",
        cloudNoteText: "部分环境读取失败，库内台数不完整，无法作为核对基准。",
      },
      async (url) => {
        if (url === "/cloud/count") return response(JSON.stringify({ total: 7 }));
        return response(
          pageFromUrl(url, {
            cloudLibraryTotal: "7",
            cloudLibText: "库内 prod 4 · dev 3",
            cloudNoteText: "库内台数是页面渲染时的快照；核对只读 DigitalOcean，不修改任何机器。",
          }),
        );
      },
    );
    const cloudLib = m.doc.getElementById("cloud-lib")!;
    const cloudStatus = m.doc.getElementById("cloud-status")!;
    expect(cloudLib.getAttribute("data-total")).toBeNull();
    m.doc.getElementById("cloud-check")!.click();
    await flush();
    expect(cloudStatus.textContent).toBe("云上 7 台 · 库内未知");
    expect(cloudStatus.className).toBe("cloud-status warntext");

    const sort = m.doc.getElementById("filter-sort")!;
    sort.value = "title";
    sort.dispatch("change");
    await flush();
    expect(m.doc.getElementById("cloud-lib")).toBe(cloudLib);
    expect(cloudLib.getAttribute("data-total")).toBe("7");
    expect(cloudLib.textContent).toBe("库内 prod 4 · dev 3");
    expect(findAll(m.root, (el) => hasClass(el, "cloud-note"))[0].textContent).toBe(
      "库内台数是页面渲染时的快照；核对只读 DigitalOcean，不修改任何机器。",
    );
    expect(cloudStatus.textContent).toBe("云上 7 台 · 库内未知");

    m.doc.getElementById("cloud-check")!.click();
    await flush();
    expect(cloudStatus.textContent).toBe("云上 7 台 · 库内 7 台");
    expect(cloudStatus.className).toBe("cloud-status dim");
  });

  it("带修饰键的 view 链接不拦截，不 fetch、不 pushState", async () => {
    const m = mount({}, async (url) => response(pageFromUrl(url)));
    const sidebar = m.doc.getElementById("sidebar")!;
    const paid = byAttr(sidebar, "data-view", "paid")[0];
    let prevented = false;
    sidebar.clickOn(paid, {
      ctrlKey: true,
      preventDefault: () => {
        prevented = true;
      },
    });
    await flush();
    expect(prevented).toBe(false);
    expect(m.fetchCalls).toHaveLength(0);
    expect(m.historyCalls).toHaveLength(0);
    expect(m.assignCalls).toHaveLength(0);
  });

  it("分页 pushState 保留参数并滚动顶部；空态替换后的 filter-clear 仍由委托生效并回焦", async () => {
    const initial: PageSpec = {
      view: "paid",
      env: "prod",
      q: "alice",
      sort: "title",
      page: 1,
      total: 25,
      totalPages: 2,
    };
    const m = mount(initial, async (url) => {
      if (url.includes("page=2")) {
        return response(pageFromUrl(url));
      }
      if (url === "/?view=paid&sort=title") {
        return response(
          pageFromUrl(url, {
            empty: true,
            emptyMessage: "当前筛选下没有账号。",
            total: 0,
            totalPages: 1,
            accountsHtml: "",
          }),
        );
      }
      return response(pageFromUrl(url));
    });
    const input = m.doc.getElementById("filter-search")!;
    const title = m.doc.getElementById("accounts-title")!;
    expect(title.focusCount).toBe(0);
    const topPagination = byAttr(m.root, "data-pagination")[0];
    const next = byAttr(topPagination, "aria-label", "下一页")[0];
    expect(next.tagName).toBe("A");
    m.root.clickOn(next);
    await flush();
    expect(title.focusCount).toBe(1);
    expect(m.historyCalls[0]).toEqual({
      type: "push",
      url: "/?view=paid&env=prod&q=alice&sort=title&page=2",
    });
    expect(m.fetchCalls[0].url).toBe("/?view=paid&env=prod&q=alice&sort=title&page=2");
    expect(m.scrollCalls).toEqual([[0, 0]]);
    expect(m.doc.getElementById("filter-search")).toBe(input);
    expect(input.value).toBe("alice");
    expect(m.doc.getElementById("account-list")!.getAttribute("data-result-page")).toBe("2");
    const paginations = byAttr(m.root, "data-pagination");
    expect(paginations).toHaveLength(2);
    expect(findAll(paginations[0], (el) => hasClass(el, "page-current"))[0].textContent).toBe(
      "第 2 / 2 页",
    );
    expect(paginations[0].textContent).toContain("第 21–25 个，共 25 个");

    // 让响应进入空态并替换 #filter-empty 内部按钮，再点新按钮：事件委托仍生效。
    const clear = m.doc.getElementById("filter-clear")!;
    m.root.clickOn(clear);
    await flush();
    expect(m.historyCalls[1]).toEqual({ type: "replace", url: "/?view=paid&sort=title" });
    expect(m.fetchCalls[1].url).toBe("/?view=paid&sort=title");
    expect(input.value).toBe("");
    expect(m.doc.getElementById("filter-empty")!.getAttribute("hidden")).toBeNull();
    const newClear = m.doc.getElementById("filter-clear")!;
    expect(newClear).not.toBe(clear);
    expect(m.doc.getElementById("filter-all")!.focusCount).toBe(1);
    m.root.clickOn(newClear);
    await flush();
    expect(m.historyCalls[2]).toEqual({ type: "replace", url: "/?view=paid&sort=title" });
    expect(m.fetchCalls[2].url).toBe("/?view=paid&sort=title");
  });

  it("部分失败分页局部刷新：第 2 / — 页仍识别为第 2 页并回填规范 URL", async () => {
    const m = mount({ total: 25, totalPages: 2 }, async (url) =>
      response(pageFromUrl(url, { partial: true })),
    );
    const topPagination = byAttr(m.root, "data-pagination")[0];
    const next = byAttr(topPagination, "aria-label", "下一页")[0];
    m.root.clickOn(next);
    await flush();
    expect(m.fetchCalls[0].url).toBe("/?page=2");
    expect(m.historyCalls).toEqual([{ type: "push", url: "/?page=2" }]);
    const paginations = byAttr(m.root, "data-pagination");
    expect(findAll(paginations[0], (el) => hasClass(el, "page-current"))[0].textContent).toBe(
      "第 2 / — 页",
    );
    expect(paginations[0].textContent).toContain("第 21–25 个，共 — 个");
  });
});

describe("B4b popstate 还原与规范化回填", () => {
  it("popstate 同步搜索框/排序/环境/attention/视图，收起展开并关闭健康面板 abort", async () => {
    const ticketGate = deferred<Response>();
    let ticketSignal: unknown;
    const m = mount({ total: 25, totalPages: 2 }, async (url, init) => {
      if (url === "/ticket") {
        ticketSignal = init.signal;
        return ticketGate.promise;
      }
      if (url.includes("/mcp")) {
        return response("{}", 200);
      }
      return response(pageFromUrl(url));
    });
    const expand = byAttr(m.root, "data-expand")[0];
    m.root.clickOn(expand);
    expect(m.doc.getElementById("account-detail-0")!.getAttribute("hidden")).toBeNull();
    const health = byAttr(m.root, "data-health")[0];
    m.root.clickOn(health);
    expect(findAll(m.root, (el) => hasClass(el, "health-panel"))).toHaveLength(1);
    expect(aborted(ticketSignal)).toBe(false);

    m.dispatchPopstate("?view=paid&env=prod&attention=1&q=alice&sort=title&page=2");
    await flush();

    expect(m.fetchCalls.filter((call) => call.url !== "/ticket")[0].url).toBe(
      "/?view=paid&env=prod&attention=1&q=alice&sort=title&page=2",
    );
    expect(m.historyCalls).toEqual([]);
    expect(m.doc.getElementById("filter-search")!.value).toBe("alice");
    expect(m.doc.getElementById("filter-sort")!.value).toBe("title");
    expect(m.doc.getElementById("filter-attention")!.checked).toBe(true);
    expect(m.doc.getElementById("filter-prod")!.getAttribute("aria-pressed")).toBe("true");
    expect(
      byAttr(m.doc.getElementById("sidebar"), "data-view", "paid")[0].getAttribute("aria-current"),
    ).toBe("page");
    expect(m.doc.getElementById("account-list")!.getAttribute("data-result-q")).toBe("alice");
    expect(aborted(ticketSignal)).toBe(true);
    expect(findAll(m.root, (el) => hasClass(el, "health-panel"))).toHaveLength(0);
    expect(m.doc.getElementById("account-detail-0")).toBeNull();
    expect(health.textContent).toBe("查看健康");
    expect(health.getAttribute("aria-expanded")).toBe("false");
  });

  it("popstate 到 cloud 本地切换，不 fetch 且保留云上 DOM", async () => {
    const m = mount({ total: 25, totalPages: 2 }, async (url) =>
      response(pageFromUrl(url)),
    );
    const cloudStatus = m.doc.getElementById("cloud-status")!;
    const cloudList = m.doc.getElementById("cloud-list")!;
    cloudStatus.textContent = "云上 3 台 · 库内 3 台";
    cloudList.textContent = "srv_orphan";
    cloudList.removeAttribute("hidden");
    const input = m.doc.getElementById("filter-search")!;
    input.value = "alice";

    m.dispatchPopstate("?view=cloud");
    await flush();

    expect(m.fetchCalls).toHaveLength(0);
    expect(m.historyCalls).toEqual([]);
    expect(m.root.getAttribute("data-view")).toBe("cloud");
    expect(input.value).toBe("");
    expect(
      byAttr(m.doc.getElementById("sidebar"), "data-view", "cloud")[0].getAttribute("aria-current"),
    ).toBe("page");
    expect(byAttr(m.root, "data-view-panel", "accounts")[0].getAttribute("hidden")).not.toBeNull();
    expect(byAttr(m.root, "data-view-panel", "cloud")[0].getAttribute("hidden")).toBeNull();
    expect(m.doc.getElementById("cloud-status")).toBe(cloudStatus);
    expect(cloudStatus.textContent).toBe("云上 3 台 · 库内 3 台");
    expect(m.doc.getElementById("cloud-list")).toBe(cloudList);
    expect(cloudList.textContent).toBe("srv_orphan");
  });

  it("翻页局部刷新失败回退整页导航且不聚焦标题", async () => {
    const m = mount({ total: 25, totalPages: 2 }, async () => {
      throw new Error("network down");
    });
    const title = m.doc.getElementById("accounts-title")!;
    const topPagination = byAttr(m.root, "data-pagination")[0];
    const next = byAttr(topPagination, "aria-label", "下一页")[0];
    m.root.clickOn(next);
    await flush();
    expect(m.assignCalls).toEqual(["/?page=2"]);
    expect(title.focusCount).toBe(0);
    expect(m.scrollCalls).toEqual([]);
  });

  it("非法/超界 page 由 SSR 夹取后 replaceState 回填规范 URL", async () => {
    const m = mount({ total: 25, totalPages: 2 }, async (url) => {
      if (url === "/?page=99") {
        return response(
          pageFromUrl("/?page=2", {
            page: 2,
            total: 25,
            totalPages: 2,
          }),
        );
      }
      return response(pageFromUrl(url));
    });
    m.dispatchPopstate("?env=bogus&page=99&sort=zzz");
    await flush();
    expect(m.fetchCalls[0].url).toBe("/?page=99");
    expect(m.historyCalls).toEqual([{ type: "replace", url: "/?page=2" }]);
    expect(m.location.search).toBe("?page=2");
    expect(m.doc.getElementById("account-list")!.getAttribute("data-result-page")).toBe("2");
  });
});

describe("B4b 失败回退、迟到响应与清理", () => {
  it("网络失败、非 2xx、解析失败都回退整页 location.assign 且不改 DOM", async () => {
    let mode: "reject" | "500" | "bad" = "reject";
    const m = mount({ total: 25, totalPages: 2 }, async () => {
      if (mode === "reject") throw new Error("network down");
      if (mode === "500") return response("server error", 500);
      return response("<html><body><div>not the admin page</div></body></html>", 200);
    });
    const accounts = m.doc.getElementById("accounts")!;
    const before = accounts.innerHTML;

    const sort = m.doc.getElementById("filter-sort")!;
    sort.value = "title";
    sort.dispatch("change");
    await flush();
    expect(m.assignCalls[0]).toBe("/?sort=title");
    expect(accounts.innerHTML).toBe(before);

    mode = "500";
    m.doc.getElementById("filter-prod")!.click();
    await flush();
    expect(m.assignCalls[1]).toBe("/?env=prod&sort=title");
    expect(accounts.innerHTML).toBe(before);

    mode = "bad";
    const attention = m.doc.getElementById("filter-attention")!;
    attention.checked = true;
    attention.dispatch("change");
    await flush();
    expect(m.assignCalls[2]).toBe("/?env=prod&attention=1&sort=title");
    expect(accounts.innerHTML).toBe(before);
  });

  it("新导航取消旧请求并 abort 健康请求；迟到响应不覆盖新结果，展开项收起", async () => {
    const htmlGates = [deferred<Response>(), deferred<Response>()];
    const ticketGate = deferred<Response>();
    const signals: unknown[] = [];
    let htmlIndex = 0;
    let ticketSignal: unknown;
    let mcpCalls = 0;
    const m = mount({ total: 25, totalPages: 2 }, async (url, init) => {
      if (url === "/ticket") {
        ticketSignal = init.signal;
        return ticketGate.promise;
      }
      if (url.includes("/mcp")) {
        mcpCalls += 1;
        return response("{}", 200);
      }
      const index = htmlIndex;
      htmlIndex += 1;
      signals[index] = init.signal;
      return htmlGates[index].promise;
    });
    m.root.clickOn(byAttr(m.root, "data-expand")[0]);
    m.root.clickOn(byAttr(m.root, "data-health")[0]);
    expect(findAll(m.root, (el) => hasClass(el, "health-panel"))).toHaveLength(1);
    expect(m.doc.getElementById("account-detail-0")!.getAttribute("hidden")).toBeNull();

    const sort = m.doc.getElementById("filter-sort")!;
    sort.value = "title";
    sort.dispatch("change");
    await flush();
    expect(m.fetchCalls.filter((call) => call.url.startsWith("/?")).length).toBe(1);
    expect(aborted(signals[0])).toBe(false);

    // 第二次导航：取消第一次 HTML 请求并 abort 健康请求。
    const dev = m.doc.getElementById("filter-dev")!;
    dev.click();
    await flush();
    expect(aborted(signals[0])).toBe(true);
    expect(aborted(ticketSignal)).toBe(true);
    expect(findAll(m.root, (el) => hasClass(el, "health-panel"))).toHaveLength(0);
    expect(m.doc.getElementById("account-detail-0")!.getAttribute("hidden")).not.toBeNull();
    expect(m.doc.getElementById("filter-search")).toBeTruthy();

    // 迟到的 A 响应不能覆盖页面。
    htmlGates[0].resolve(
      response(
        pageFromUrl("/?sort=title", {
          accountsHtml:
            '<li class="account-row" data-account-key="prod:late_A"><div class="account-summary"><h3 class="account-title">late A</h3></div></li>',
        }),
      ),
    );
    await flush();
    expect(m.root.textContent).not.toContain("late A");

    htmlGates[1].resolve(response(pageFromUrl("/?env=dev&sort=title")));
    await flush();
    expect(m.doc.getElementById("account-list")!.getAttribute("data-result-page")).toBe("1");
    expect(m.root.textContent).not.toContain("late A");
    expect(m.doc.getElementById("filter-dev")!.getAttribute("aria-pressed")).toBe("true");

    ticketGate.resolve(response("{}", 200));
    await flush();
    expect(mcpCalls).toBe(0);
  });
});

describe("B4b 抽屉内导航", () => {
  it("抽屉内点击导航先关闭抽屉，再局部 fetch 并 pushState，焦点回 main", async () => {
    const m = mount({ total: 25, totalPages: 2 }, async (url) =>
      response(pageFromUrl(url)),
    );
    vi.stubGlobal("innerWidth", 375);
    const toggle = m.doc.getElementById("nav-toggle")!;
    const sidebar = m.doc.getElementById("sidebar")!;
    toggle.click();
    expect(sidebar.className).toContain("open");
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    const paid = byAttr(sidebar, "data-view", "paid")[0];
    sidebar.clickOn(paid);
    await flush();
    expect(sidebar.className).not.toContain("open");
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(m.root.focusCount).toBe(1);
    expect(m.historyCalls[0]).toEqual({ type: "push", url: "/?view=paid" });
    expect(m.fetchCalls[0].url).toBe("/?view=paid");
    expect(m.assignCalls).toEqual([]);
  });

  it("抽屉内点击云上链接：关闭抽屉、不 fetch、焦点回 main", async () => {
    const m = mount({ total: 25, totalPages: 2 }, async (url) =>
      response(pageFromUrl(url)),
    );
    vi.stubGlobal("innerWidth", 375);
    const toggle = m.doc.getElementById("nav-toggle")!;
    const sidebar = m.doc.getElementById("sidebar")!;
    toggle.click();
    const cloud = byAttr(sidebar, "data-view", "cloud")[0];
    sidebar.clickOn(cloud);
    await flush();
    expect(sidebar.className).not.toContain("open");
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(m.root.focusCount).toBe(1);
    expect(m.historyCalls).toEqual([{ type: "push", url: "/?view=cloud" }]);
    expect(m.fetchCalls).toEqual([]);
    expect(m.assignCalls).toEqual([]);
    expect(m.doc.getElementById("filter-search")!.value).toBe("");
    expect(byAttr(m.root, "data-view-panel", "accounts")[0].getAttribute("hidden")).not.toBeNull();
    expect(byAttr(m.root, "data-view-panel", "cloud")[0].getAttribute("hidden")).toBeNull();
  });
});

describe("B4b 无 JS 回退", () => {
  it("SSR 仍输出真实 GET 表单、侧栏/分页 href 与 noscript 提交", () => {
    const counts = buildViewCounts([{ env: "prod", funding: "paid" }]);
    const vm = {
      view: "paid",
      env: "prod",
      attention: true,
      q: "alice",
      sort: "title",
      counts,
      envCounts: { all: 1, prod: 1, dev: 0 },
      accounts: [],
      pageInfo: { page: 1, pageSize: 20, total: 25, totalPages: 2, start: 1, end: 20 },
      excludedServerCount: 0,
      excludedByEnv: { prod: 0, dev: 0 },
    } as unknown as AdminViewModel;
    const html = renderPage({
      email: "ops@example.com",
      servers: [],
      idleAccounts: [],
      now: Date.now(),
      nonce: "test-nonce",
      notes: [],
      library: { prod: 0, dev: 0 },
      view: "paid",
      env: "prod",
      attention: true,
      viewModel: vm,
    });
    expect(html).toContain('<form class="toolbar-form" method="get" action="/">');
    expect(html).toContain('id="filter-search" type="search" name="q"');
    expect(html).toContain('href="?view=paid"');
    expect(html).toContain(
      'href="/?view=paid&amp;env=prod&amp;attention=1&amp;q=alice&amp;sort=title&amp;page=2"',
    );
    expect(html).toContain('<noscript><button type="submit" class="btn">搜索</button></noscript>');
    expect(html).toContain("data-pagination");
  });
});
