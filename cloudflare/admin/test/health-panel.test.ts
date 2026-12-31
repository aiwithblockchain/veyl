import { describe, expect, it, vi } from "vitest";

import type { ClientDocument, FetchLike } from "../src/client";
import { renderPage } from "../src/render";

interface FakeEvent {
  target: FakeEl;
  key?: string;
  shiftKey?: boolean;
  preventDefault?: () => void;
  stopPropagation?: () => void;
}

// 一个够用的假 DOM：客户端用到的 createElement / appendChild / after / remove /
// getAttribute / textContent / addEventListener / focus / checked 都在这里实现。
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

  /** 事件委托挂在 root 上：在它这里派发，target 是被点的那颗按钮。 */
  clickOn(target: FakeEl): void {
    this.dispatch("click", target);
  }

  keydownOn(target: FakeEl, key: string, shiftKey = false): { prevented: boolean; stopped: boolean } {
    let prevented = false;
    let stopped = false;
    this.dispatch("keydown", target, {
      key,
      shiftKey,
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

interface NodeSpec {
  id: string;
  name?: string;
  env?: string;
  url?: string;
  disabled?: boolean;
}

interface CardSpec {
  env: string;
  key: string;
  attention?: boolean;
  nodes: NodeSpec[];
}

interface PageOptions {
  cards?: CardSpec[];
  toolbar?: boolean;
  banner?: boolean;
}

function page(options: PageOptions = {}) {
  const cardSpecs: CardSpec[] = options.cards ?? [
    {
      env: "prod",
      key: "prod:acct_ops",
      attention: false,
      nodes: [{ id: "srv_alpha", name: "alpha" }],
    },
  ];
  const byId = new Map<string, FakeEl>();
  const body = new FakeEl("body");

  const main = new FakeEl("main");
  main.className = "main";
  main.setAttribute("id", "main");
  body.appendChild(main);
  byId.set("main", main);
  const root = main;

  const accounts = new FakeEl("section");
  accounts.className = "account-panel";
  accounts.setAttribute("id", "accounts");
  main.appendChild(accounts);
  byId.set("accounts", accounts);
  const accountList = new FakeEl("ul");
  accountList.className = "account-list";
  accountList.setAttribute("id", "account-list");
  accounts.appendChild(accountList);

  const cards: FakeEl[] = [];
  const rows: Record<string, FakeEl> = {};
  const buttons: Record<string, FakeEl> = {};
  const expandButtons: FakeEl[] = [];
  const details: Record<string, FakeEl> = {};
  const nodeLists: Record<string, FakeEl> = {};
  for (let index = 0; index < cardSpecs.length; index += 1) {
    const spec = cardSpecs[index];
    const card = new FakeEl("li");
    card.className = "account-row";
    card.setAttribute("data-env", spec.env);
    card.setAttribute("data-account-key", spec.key);
    card.setAttribute("data-attention", spec.attention ? "1" : "0");
    card.setAttribute("data-account-type", spec.nodes.length > 0 ? "node" : "idle");
    accountList.appendChild(card);
    cards.push(card);

    const summary = new FakeEl("div");
    summary.className = "account-summary";
    card.appendChild(summary);
    const expand = new FakeEl("button");
    expand.className = "btn expand-btn";
    expand.setAttribute("data-expand", "");
    expand.setAttribute("aria-expanded", "false");
    expand.setAttribute("aria-controls", `account-detail-${index}`);
    expand.textContent = `展开节点（${spec.nodes.length}）`;
    summary.appendChild(expand);
    expandButtons.push(expand);

    const detail = new FakeEl("div");
    detail.className = "account-detail";
    detail.setAttribute("id", `account-detail-${index}`);
    detail.setAttribute("hidden", "");
    card.appendChild(detail);
    details[spec.key] = detail;
    byId.set(`account-detail-${index}`, detail);

    const nodeList = new FakeEl("ol");
    nodeList.className = "node-list";
    detail.appendChild(nodeList);
    nodeLists[spec.key] = nodeList;
    for (const node of spec.nodes) {
      const row = new FakeEl("li");
      row.className = "node-item";
      row.setAttribute("data-node-key", `${spec.env}:${node.id}`);
      row.setAttribute("data-node-id", node.id);
      row.setAttribute("data-env", spec.env);
      nodeList.appendChild(row);
      const line = new FakeEl("div");
      line.className = "node-line1";
      row.appendChild(line);
      const nameSpan = new FakeEl("span");
      nameSpan.className = "node-name";
      nameSpan.textContent = node.name ?? node.id;
      line.appendChild(nameSpan);
      const button = new FakeEl("button");
      const name = node.name ?? node.id;
      button.setAttribute("data-health", "");
      button.setAttribute("data-env", node.env ?? spec.env);
      button.setAttribute("data-server", node.id);
      button.setAttribute("data-url", node.url ?? "https://203.0.113.7:32100/mcp");
      button.setAttribute("data-name", name);
      button.setAttribute("aria-expanded", "false");
      button.setAttribute("aria-label", `查看 ${name} 的健康`);
      button.textContent = "查看健康";
      if (node.disabled) {
        button.disabled = true;
        button.setAttribute("title", "没有 IP 或控制端口，连不上节点");
      }
      line.appendChild(button);
      rows[node.id] = row;
      buttons[node.id] = button;
    }
  }

  let filterAll: FakeEl | null = null;
  let filterProd: FakeEl | null = null;
  let filterDev: FakeEl | null = null;
  let attentionToggle: FakeEl | null = null;
  let filterCount: FakeEl | null = null;
  let filterEmpty: FakeEl | null = null;
  let filterClear: FakeEl | null = null;
  let filterSort: FakeEl | null = null;
  let searchClear: FakeEl | null = null;
  let emptySearchClear: FakeEl | null = null;
  if (options.toolbar !== false) {
    const makeFilter = (tag: string, id: string): FakeEl => {
      const el = new FakeEl(tag);
      el.setAttribute("id", id);
      byId.set(id, el);
      return el;
    };
    filterAll = makeFilter("button", "filter-all");
    filterAll.setAttribute("data-filter-env", "all");
    filterAll.setAttribute("aria-pressed", "true");
    filterProd = makeFilter("button", "filter-prod");
    filterProd.setAttribute("data-filter-env", "prod");
    filterProd.setAttribute("aria-pressed", "false");
    filterDev = makeFilter("button", "filter-dev");
    filterDev.setAttribute("data-filter-env", "dev");
    filterDev.setAttribute("aria-pressed", "false");
    attentionToggle = makeFilter("input", "filter-attention");
    attentionToggle.checked = false;
    filterCount = makeFilter("span", "filter-count");
    filterCount.textContent = `显示 ${cards.length} / ${cards.length} 个账号`;
    filterSort = makeFilter("select", "filter-sort");
    filterSort.value = "attention";
    searchClear = makeFilter("button", "filter-search-clear");
    searchClear.setAttribute("data-search-clear", "");
    searchClear.setAttribute("aria-label", "清除搜索");
    searchClear.textContent = "清除";
    searchClear.setAttribute("hidden", "");
    filterEmpty = makeFilter("p", "filter-empty");
    filterEmpty.setAttribute("hidden", "");
    filterEmpty.textContent = "当前筛选下没有账号。 ";
    emptySearchClear = new FakeEl("button");
    emptySearchClear.setAttribute("data-search-clear", "");
    emptySearchClear.setAttribute("aria-label", "清除搜索");
    emptySearchClear.textContent = "清除搜索";
    filterEmpty.appendChild(emptySearchClear);
    filterClear = makeFilter("button", "filter-clear");
    filterClear.textContent = "清除筛选";
    filterEmpty.appendChild(filterClear);
    for (const el of [
      filterAll,
      filterProd,
      filterDev,
      attentionToggle,
      filterCount,
      filterSort,
      searchClear,
      filterEmpty,
    ]) {
      main.appendChild(el);
    }
  }

  const copyStatus = new FakeEl("div");
  copyStatus.className = "sr-only";
  copyStatus.setAttribute("id", "copy-status");
  copyStatus.setAttribute("role", "status");
  copyStatus.setAttribute("aria-live", "polite");
  copyStatus.setAttribute("aria-atomic", "true");
  main.appendChild(copyStatus);
  byId.set("copy-status", copyStatus);

  let banner: FakeEl | null = null;
  let cloudLib: FakeEl | null = null;
  let cloudStatus: FakeEl | null = null;
  let cloudCheck: FakeEl | null = null;
  let cloudDiff: FakeEl | null = null;
  let cloudList: FakeEl | null = null;
  if (options.banner) {
    banner = new FakeEl("section");
    banner.className = "banner warn";
    banner.textContent = "待处理 1 台";
    cloudLib = new FakeEl("span");
    cloudLib.setAttribute("id", "cloud-lib");
    cloudLib.setAttribute("data-total", "3");
    cloudLib.textContent = "库内 prod 2 · dev 1";
    cloudStatus = new FakeEl("span");
    cloudStatus.setAttribute("id", "cloud-status");
    cloudCheck = new FakeEl("button");
    cloudCheck.setAttribute("id", "cloud-check");
    cloudDiff = new FakeEl("button");
    cloudDiff.setAttribute("id", "cloud-diff");
    cloudDiff.setAttribute("hidden", "");
    cloudList = new FakeEl("div");
    cloudList.setAttribute("id", "cloud-list");
    cloudList.setAttribute("hidden", "");
    for (const el of [cloudLib, cloudStatus, cloudCheck, cloudDiff, cloudList]) {
      const id = el.getAttribute("id");
      if (id) byId.set(id, el);
      main.appendChild(el);
    }
    main.appendChild(banner);
  }

  const sidebar = new FakeEl("aside");
  sidebar.className = "sidebar";
  sidebar.setAttribute("id", "sidebar");
  body.appendChild(sidebar);
  byId.set("sidebar", sidebar);
  const sidebarClose = new FakeEl("button");
  sidebarClose.className = "sidebar-close";
  sidebarClose.setAttribute("id", "sidebar-close");
  sidebarClose.textContent = "关闭";
  sidebar.appendChild(sidebarClose);
  byId.set("sidebar-close", sidebarClose);
  const nav = new FakeEl("nav");
  nav.setAttribute("aria-label", "主导航");
  sidebar.appendChild(nav);
  const navItems: FakeEl[] = [];
  const navLabels: Array<[string, string]> = [
    ["all", "全部账号"],
    ["paid", "已充值账号"],
    ["unpaid", "未充值账号"],
    ["cloud", "云上对账"],
  ];
  for (const [view, label] of navLabels) {
    const link = new FakeEl("a");
    link.className = "nav-item";
    link.setAttribute("href", view === "all" ? "/" : `/?view=${view}`);
    link.setAttribute("data-view", view);
    if (view === "all") link.setAttribute("aria-current", "page");
    link.textContent = label;
    nav.appendChild(link);
    navItems.push(link);
  }
  const logout = new FakeEl("a");
  logout.className = "logout-link";
  logout.setAttribute("href", "/cdn-cgi/access/logout");
  logout.textContent = "退出";
  sidebar.appendChild(logout);

  const navToggle = new FakeEl("button");
  navToggle.className = "menu-btn";
  navToggle.setAttribute("id", "nav-toggle");
  navToggle.setAttribute("aria-expanded", "false");
  navToggle.setAttribute("aria-controls", "sidebar");
  navToggle.setAttribute("aria-label", "打开导航");
  navToggle.textContent = "菜单";
  body.appendChild(navToggle);
  byId.set("nav-toggle", navToggle);
  const backdrop = new FakeEl("div");
  backdrop.className = "backdrop";
  backdrop.setAttribute("id", "backdrop");
  body.appendChild(backdrop);
  byId.set("backdrop", backdrop);

  const doc = {
    getElementById: (id: string) => byId.get(id) ?? null,
    createElement: (tag: string) => new FakeEl(tag),
    body,
  } as unknown as ClientDocument;

  const firstNodeId = cardSpecs[0]?.nodes[0]?.id ?? "";
  return {
    doc,
    root,
    main,
    body,
    accounts,
    accountList,
    cards,
    rows,
    buttons,
    expandButtons,
    details,
    nodeLists,
    button: buttons[firstNodeId] as FakeEl,
    filterAll,
    filterProd,
    filterDev,
    attentionToggle,
    filterCount,
    filterEmpty,
    filterClear,
    filterSort,
    searchClear,
    emptySearchClear,
    copyStatus,
    banner,
    cloudLib,
    cloudStatus,
    cloudCheck,
    cloudDiff,
    cloudList,
    sidebar,
    sidebarClose,
    navToggle,
    backdrop,
    navItems,
    logout,
  };
}

function response(body: unknown, status = 200): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    json: async () => body,
    text: async () => (typeof body === "string" ? body : JSON.stringify(body)),
  } as unknown as Response;
}

function nodeResponse(status: unknown): Response {
  return response({
    jsonrpc: "2.0",
    id: 1,
    result: { content: [{ type: "text", text: JSON.stringify(status) }] },
  });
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

function findAll(root: FakeEl, pred: (el: FakeEl) => boolean): FakeEl[] {
  const out: FakeEl[] = [];
  if (pred(root)) out.push(root);
  for (const child of root.children) out.push(...findAll(child, pred));
  return out;
}

function byClass(root: FakeEl, cls: string): FakeEl[] {
  return findAll(root, (el) => el.className.split(/\s+/).includes(cls));
}

function healthPanels(root: FakeEl): FakeEl[] {
  return byClass(root, "health-panel");
}

function closeButtonOf(root: FakeEl): FakeEl | undefined {
  return findAll(root, (el) => el.getAttribute("data-health-close") !== null)[0];
}

function installOn(
  pageObj: ReturnType<typeof page>,
  fakeFetch: FetchLike,
): void {
  const install = new Function("document", "fetch", clientScript()) as (
    doc: ClientDocument,
    fetchImpl: FetchLike,
  ) => void;
  install(pageObj.doc, fakeFetch);
}

function aborted(signal: unknown): boolean {
  return (signal as { aborted?: boolean } | null | undefined)?.aborted === true;
}

const TICKET = { jwt: "tkt_value" };

function installer(status: unknown) {
  const nodeBody = {
    jsonrpc: "2.0",
    id: 1,
    result: { content: [{ type: "text", text: JSON.stringify(status) }] },
  };
  const fakeFetch: FetchLike = async (url) => {
    if (url === "/ticket") return response(TICKET);
    return response(nodeBody);
  };
  return fakeFetch;
}

async function flush(): Promise<void> {
  for (let i = 0; i < 30; i += 1) await Promise.resolve();
}

/**
 * 页面里的脚本是 `${consoleClient.toString()}` 嵌进去的：它必须是自包含的，
 * 引用到模块里的任何标识符到了浏览器就是 undefined。所以测试直接从真正生成的
 * HTML 里把那段脚本抠出来跑，而不是直接调函数。
 */
function clientScript(): string {
  const html = renderPage({
    email: "ops@veyl.example",
    servers: [
      {
        id: "srv_alpha",
        name: "alpha",
        state: "active",
        agent_version: "0.1.7",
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

async function run(fakeFetch: FetchLike): Promise<{ text: string; table: FakeEl }> {
  const { doc, root, button } = page();
  const install = new Function("document", "fetch", clientScript()) as (
    doc: ClientDocument,
    fetchImpl: FetchLike,
  ) => void;
  install(doc, fakeFetch);
  root.clickOn(button);
  await flush();
  return { text: root.textContent, table: root };
}

function collectByClass(root: FakeEl, cls: string): FakeEl[] {
  const out: FakeEl[] = [];
  if (root.className.split(/\s+/).includes(cls)) out.push(root);
  for (const child of root.children) out.push(...collectByClass(child, cls));
  return out;
}

const STATUS = {
  version: "0.1.9",
  uptime_secs: 90_000,
  now: 1_795_000_000,
  metering_attached: true,
  metering: {
    counter_last: 1_234_567_890,
    last_read_at: 1_794_999_880,
    observed: true,
    consecutive_read_failures: 0,
    pending_bytes: 4096,
    rebuilds: 0,
    last_rebuild_at: 0,
  },
  cert_state: "current",
  cert: { not_after: 1_795_000_000 + 3 * 86_400 },
  health: {
    nft_read: {
      count: 2,
      last_at: 1_794_999_940,
      last_error: "nft 读计数失败：permission denied",
      last_ok_at: 1_794_999_880,
      total: 5,
      last_failure_at: 1_794_999_940,
    },
    report: {
      count: 0,
      last_ok_at: 1_794_999_982,
      total: 4,
      last_failure_at: 1_794_996_400,
    },
  },
};

describe("查看健康面板", () => {
  it("成功：版本、uptime、证书、计量与健康行全部说人话", async () => {
    const { text } = await run(installer(STATUS));

    expect(text).toContain("节点健康");
    expect(text).toContain("0.1.9");
    expect(text).toContain("1 天 1 小时"); // 90000 秒
    expect(text).toContain("正常（统一根签发）");
    expect(text).toContain("剩余 3 天");

    // 计量区：不出现 observed / pending_bytes 之类的字段名。
    expect(text).toContain("最后一次成功读取");
    expect(text).toContain("2 分钟前"); // last_read_at = now - 120
    expect(text).toContain("本次进程已读到");
    expect(text).toContain("累计读到的字节");
    expect(text).toContain("1.1 GiB（1,234,567,890 字节）");
    expect(text).toContain("待上报（含在途批次）");
    expect(text).toContain("4.0 KiB（4,096 字节）");
    // 重建次数为 0 时不占一行。
    expect(text).not.toContain("规则重建");

    // 健康行是句子：失败行带累计与最近失败时间、恢复行说明曾经失败过。
    expect(text).toContain("读网卡");
    expect(text).toContain(
      "连续失败 2 次 · 持续 1 分钟 · 累计 5 次 · 最近失败 1 分钟前 · 最近错误：nft 读计数失败：permission denied",
    );
    expect(text).toContain("上报控制面");
    expect(text).toContain("正常 · 18 秒前（累计失败 4 次，最近一次 1 小时前）");

    // 面板里不再有任何手动执行的命令或复制入口。
    expect(text).not.toContain("复制");
    // 票不进页面文本。
    expect(text).not.toContain("tkt_value");

    // 原始字段名一个都不许当标签出现。
    for (const raw of [
      "nft_read",
      "report",
      "observed",
      "pending_bytes",
      "consecutive_read_failures",
      "count ",
    ]) {
      expect(text).not.toContain(raw);
    }
  });

  it("健康行：没有成功记录时不假装正常，空错误不写「最近错误」", async () => {
    const { text } = await run(
      installer({
        ...STATUS,
        health: {
          nft_read: { count: 3, last_error: "", last_ok_at: 0 },
          report: { count: 0, last_ok_at: 0 },
        },
      }),
    );

    // 没有 last_ok_at 就没有可用基线，持续时长按「自启动起」说，不拿固定周期硬猜。
    expect(text).toContain("连续失败 3 次 · 自启动起");
    expect(text).not.toContain("最近错误");
    // 新字段缺失时退回旧外观：不出现累计/最近失败。
    expect(text).not.toContain("累计失败");
    expect(text).not.toContain("最近失败");
    expect(text).toContain("尚无成功记录");
    expect(text).not.toContain("正常 ·");
  });

  it("total / last_failure_at 缺失时退回旧外观", async () => {
    const { text } = await run(
      installer({
        ...STATUS,
        health: {
          nft_read: {
            count: 2,
            last_at: 1_794_999_940,
            last_error: "boom",
            last_ok_at: 1_794_999_880,
          },
          report: { count: 0, last_ok_at: 1_794_999_982 },
        },
      }),
    );

    expect(text).toContain("连续失败 2 次 · 持续 1 分钟 · 最近失败 1 分钟前 · 最近错误：boom");
    expect(text).toContain("正常 · 18 秒前");
    expect(text).not.toContain("累计失败");
  });

  it("observed=false：只降级计量数字，本次进程的 health 失败行照常告警", async () => {
    const { text, table } = await run(
      installer({
        ...STATUS,
        metering: {
          ...STATUS.metering,
          observed: false,
          quarantines: 1,
          last_quarantine_at: 1_794_827_200,
          quarantine_lost_bytes: 0,
        },
      }),
    );

    // 文案只修饰计量块；STATUS 里 health.nft_read.count 仍 > 0，是本次进程的失败。
    expect(text).toContain("已接入，本次进程还没读到（以下计量数字来自上次运行）");
    expect(text).not.toContain("本次进程已读到");

    const values = collectByClass(table, "v");

    // 计量块的每个值都降到 .missing，不再和本次读数混在一起。
    for (const expected of [
      "2 分钟前",
      "1.1 GiB（1,234,567,890 字节）",
      "4.0 KiB（4,096 字节）",
    ]) {
      const node = values.find((value) => value.textContent === expected);
      expect(node).toBeTruthy();
      expect(node?.className).toContain("missing");
    }

    // health 行不跟着降级：它是内存态、属于本次进程，仍是 warn。
    const health = values.find((value) => value.textContent.startsWith("连续失败 2 次"));
    expect(health).toBeTruthy();
    expect(health?.className).toContain("warntext");
    expect(health?.className).not.toContain("missing");

    // 隔离计数同样是本进程的事实，不跟随 stale 降级。
    const quarantine = values.find((value) => value.textContent.startsWith("1 次（最近"));
    expect(quarantine).toBeTruthy();
    expect(quarantine?.className).not.toContain("missing");
  });

  it("证书进入 30 天续期窗口：文案标出来并用 warn，不当作正常", async () => {
    const { table } = await run(
      installer({ ...STATUS, cert: { not_after: STATUS.now + 20 * 86_400 } }),
    );

    const text = table.textContent;
    expect(text).toContain("剩余 20 天 · 续期窗口");
    const value = collectByClass(table, "v").find((el) => el.textContent.includes("续期窗口"));
    expect(value).toBeTruthy();
    expect(value?.className).toContain("warntext");
    expect(value?.className).not.toContain("missing");
  });

  it("证书已到期：文案标「已到期」并用 danger", async () => {
    const { table } = await run(
      installer({ ...STATUS, cert: { not_after: STATUS.now - 86_400 } }),
    );

    const value = collectByClass(table, "v").find((el) => el.textContent.includes("已到期"));
    expect(value).toBeTruthy();
    expect(value?.className).toContain("dangertext");
  });

  it("续期失败：非 0 时显示连续次数与截断后的最近错误，为 0 时不占行", async () => {
    const longError = "E".repeat(200);
    const failing = await run(
      installer({
        ...STATUS,
        cert: {
          not_after: STATUS.now + 20 * 86_400,
          renewal_failures: 3,
          last_renewal_error: longError,
        },
      }),
    );

    expect(failing.text).toContain("连续失败 3 次");
    expect(failing.text).toContain("最近续期错误");
    expect(failing.text).toContain("E".repeat(120));
    expect(failing.text).not.toContain(longError);

    // 0 次 / 字段缺失：老 agent 每天不该多出两行「0 次」。
    // 用「续期」判定整段不出现——「连续失败」在健康行里本来就有，不能拿它当哨兵。
    for (const cert of [STATUS.cert, { ...STATUS.cert, renewal_failures: 0 }]) {
      const { text } = await run(installer({ ...STATUS, cert }));
      expect(text).not.toContain("续期");
    }
  });

  it("cert 块缺失时退回顶层字段：legacy / 损坏 / 未签发节点仍能看到失败原因", async () => {
    const { text } = await run(
      installer({
        ...STATUS,
        cert: null,
        cert_renewal_failures: 2,
        cert_last_renewal_error: "申请证书失败：acme 超时",
      }),
    );

    expect(text).toContain("连续失败 2 次");
    expect(text).toContain("申请证书失败：acme 超时");
  });

  it("证书剩余 3 天：标「即将过期」并用 danger", async () => {
    const { table } = await run(
      installer({ ...STATUS, cert: { not_after: STATUS.now + 3 * 86_400 } }),
    );

    const value = collectByClass(table, "v").find((el) => el.textContent.includes("即将过期"));
    expect(value).toBeTruthy();
    expect(value?.textContent).toContain("剩余 3 天");
    expect(value?.className).toContain("dangertext");
  });

  it("规则重建：非 0 时显示次数与最近时间", async () => {
    const { text } = await run(
      installer({
        ...STATUS,
        metering: {
          ...STATUS.metering,
          rebuilds: 3,
          last_rebuild_at: 1_794_999_880,
          last_rebuild_reason: "config_changed",
        },
      }),
    );

    expect(text).toContain("规则重建");
    expect(text).toContain("3 次（最近 2 分钟前）");
  });

  it("状态文件隔离：次数、最近时间与丢弃量；丢弃为 0 时省略", async () => {
    const { text } = await run(
      installer({
        ...STATUS,
        metering: {
          ...STATUS.metering,
          quarantines: 1,
          last_quarantine_at: 1_794_827_200, // now - 2 天
          quarantine_lost_bytes: 4 * 1024 * 1024,
        },
      }),
    );
    expect(text).toContain("状态文件隔离");
    expect(text).toContain("1 次（最近 2 天前，累计丢弃 4.0 MiB）");

    const zero = await run(
      installer({
        ...STATUS,
        metering: {
          ...STATUS.metering,
          quarantines: 1,
          last_quarantine_at: 1_794_827_200,
          quarantine_lost_bytes: 0,
        },
      }),
    );
    expect(zero.text).toContain("1 次（最近 2 天前）");
    expect(zero.text).not.toContain("累计丢弃");
  });

  it("quarantines 缺失或为 0：不出现隔离行", async () => {
    for (const metering of [STATUS.metering, { ...STATUS.metering, quarantines: 0 }]) {
      const { text } = await run(installer({ ...STATUS, metering }));
      expect(text).not.toContain("状态文件隔离");
    }
  });

  it("配置来源：控制面实时拉取", async () => {
    const { text } = await run(installer({ ...STATUS, desired_source: "live" }));

    expect(text).toContain("配置来源");
    expect(text).toContain("控制面实时");
  });

  it("配置来源：本地快照带年龄，不足一天按小时", async () => {
    const days = await run(
      installer({ ...STATUS, desired_source: "snapshot", desired_at: STATUS.now - 3 * 86_400 }),
    );
    expect(days.text).toContain("本地快照（3 天前）");

    const hours = await run(
      installer({ ...STATUS, desired_source: "snapshot", desired_at: STATUS.now - 5 * 3600 }),
    );
    expect(hours.text).toContain("本地快照（5 小时前）");
  });

  it("配置来源为无：用 warn 提示，不用 danger；字段缺失显示「—」不假装成「无」", async () => {
    const { text, table } = await run(installer({ ...STATUS, desired_source: "none" }));

    expect(text).toContain("无（未取到期望配置）");
    const value = collectByClass(table, "v").find((el) =>
      el.textContent.includes("未取到期望配置"),
    );
    expect(value?.className).toContain("warntext");
    expect(value?.className).not.toContain("dangertext");

    const legacy = await run(installer({ ...STATUS }));
    expect(legacy.text).toContain("配置来源");
    expect(legacy.text).not.toContain("未取到期望配置");
    expect(legacy.text).not.toContain("控制面实时");
    expect(legacy.text).not.toContain("本地快照");
  });

  it("新增 health 键用中文标签：状态文件读取 / 写入 / 上报被去重", async () => {
    const { text, table } = await run(
      installer({
        ...STATUS,
        desired_source: "live",
        health: {
          state_read: { count: 0, last_ok_at: 1_794_999_982 },
          state_write: { count: 0, last_ok_at: 1_794_999_982 },
          identity_read: { count: 0, last_ok_at: 1_794_999_982 },
          identity_write: { count: 0, last_ok_at: 1_794_999_982 },
          enroll: {
            count: 2,
            last_at: 1_794_999_940,
            last_error: "enroll: control-plane HTTP 429",
            // 成功早于失败：count>0 时不会再有更晚的成功（成功会清零）。
            last_ok_at: 1_794_999_900,
          },
          traffic_deduped: {
            count: 1,
            last_at: 1_794_999_940,
            last_error: "seq 1 已入账",
            last_ok_at: 0,
          },
          desired: { count: 1, last_at: 1_794_999_940, last_error: "期望配置校验失败" },
          rotate: { count: 2, last_at: 1_794_999_940, last_error: "轮换失败：端口占用" },
        },
      }),
    );

    expect(text).toContain("期望配置");
    expect(text).toContain("期望配置校验失败");
    expect(text).toContain("轮换");
    expect(text).toContain("连续失败 2 次 · 最近错误：轮换失败：端口占用");
    // 来源行与健康键曾同名导致同一面板两行「期望配置」；现在来源叫「配置来源」。
    // 按标签元素计数，不用子串——错误原文里也可能出现这四个字。
    const labels = collectByClass(table, "k").map((el) => el.textContent);
    expect(labels.filter((label) => label === "期望配置")).toHaveLength(1);
    expect(labels).toContain("配置来源");
    expect(text).toContain("状态文件读取");
    expect(text).toContain("状态文件写入");
    expect(text).toContain("身份文件读取");
    expect(text).toContain("身份文件写入");
    // 入网键有中文标签，不回落成原始 key（错误原文里会出现 "enroll:"，所以按标签行断言）。
    expect(labels).toContain("入网登记");
    expect(labels).not.toContain("enroll");
    expect(text).toContain("正常 · 18 秒前");
    expect(text).toContain("上报被去重");
    expect(text).toContain("连续失败 1 次 · 最近错误：seq 1 已入账");
    // 这些键都有中文名，不该再走「未知键显示原文」的兜底。
    expect(text).not.toContain("state_read");
    expect(text).not.toContain("state_write");
    expect(text).not.toContain("identity_read");
    expect(text).not.toContain("identity_write");
    expect(text).not.toContain("traffic_deduped");
    expect(text).not.toContain("desired");
    expect(text).not.toContain("rotate");
  });

  it("metering_error：计量块最上面一行 danger，原文原样显示", async () => {
    const reason = "读取失败：permission denied";
    const { text, table } = await run(installer({ ...STATUS, metering_error: reason }));

    // 方向由 agent 写进原文，页面只加「状态文件」这个标签。
    expect(text).toContain(reason);
    // 在计量块最上面：先于「计量：已接入」。
    expect(text.indexOf(reason)).toBeLessThan(text.indexOf("已接入"));

    const node = collectByClass(table, "v").find((value) => value.textContent === reason);
    expect(node).toBeTruthy();
    expect(node?.className).toContain("dangertext");

    // 读失败不是「尚未读取」：metering 为空时只留上面的原因行。
    const empty = await run(
      installer({ ...STATUS, metering: null, metering_error: reason }),
    );
    expect(empty.text).toContain(reason);
    expect(empty.text).not.toContain("尚未读取");
  });

  it("metering_error 为空或缺失：不出现状态文件行", async () => {
    for (const value of [null, "", undefined]) {
      const { text } = await run(installer({ ...STATUS, metering_error: value }));
      expect(text).not.toContain("状态文件");
    }
  });

  it("证书状态按人话显示，不再露出 current/legacy/stale/broken", async () => {
    const cases: Array<[string, string]> = [
      ["current", "正常（统一根签发）"],
      ["legacy", "旧的自签证书"],
      ["stale", "不是当前根签发（需要重签）"],
      ["broken", "证书或私钥损坏"],
    ];
    for (const [state, expected] of cases) {
      const { text } = await run(installer({ ...STATUS, cert_state: state }));
      expect(text).toContain(expected);
      expect(text).not.toContain(state);
    }
  });

  it("401：提示票被拒绝，而不是笼统的失败", async () => {
    const fakeFetch: FetchLike = async (url) =>
      url === "/ticket" ? response(TICKET) : response({ error: "unauthorized" }, 401);

    const { text } = await run(fakeFetch);

    expect(text).toContain("票被拒绝");
    expect(text).not.toContain("连不上节点");
  });

  it("网络错误：说明浏览器这一侧的常见原因，并提示可以重试", async () => {
    const fakeFetch: FetchLike = async (url) => {
      if (url === "/ticket") return response(TICKET);
      throw new Error("net down");
    };

    const { text } = await run(fakeFetch);

    expect(text).toContain("连不上节点");
    expect(text).toContain("根证书");
    // 命令行能通但页面失败时，根证书与「旧节点没有跨域」在 fetch 里是同一个 TypeError，文案不能二选一。
    expect(text).toContain("0.1.9");
    expect(text).toContain("跨域");
    expect(text).toContain("稍后重试");
    // 不给绕开浏览器的手动路径。
    expect(text).not.toContain("复制");
    expect(text).not.toContain("终端");
  });

  it("返回体异常：200 但不是 get_status 结构", async () => {
    const { text } = await run(async (url) =>
      url === "/ticket" ? response(TICKET) : response({ junk: true }),
    );

    expect(text).toContain("返回格式异常");
    expect(text).not.toContain("agent 版本");
    expect(text).not.toContain("uptime");
  });

  it("签不到票时报「无法签票」，不显示 CORS 那些猜测", async () => {
    const { text } = await run(async () =>
      response({ error: "未配置", code: "signing_key_missing" }, 503),
    );

    expect(text).toContain("无法签票");
    expect(text).toContain("signing_key_missing");
    expect(text).not.toContain("根证书");
  });

  it("账号 ID 复制按钮：写入剪贴板并临时显示已复制，不触发健康检查", async () => {
    const { doc, root } = page();
    const copy = new FakeEl("button");
    copy.setAttribute("data-copy", "acct_ops");
    copy.textContent = "复制";
    root.appendChild(copy);

    const writes: string[] = [];
    vi.stubGlobal("navigator", {
      clipboard: {
        writeText: async (value: string) => {
          writes.push(value);
        },
      },
    });
    let fetchCalls = 0;
    vi.useFakeTimers();
    try {
      const install = new Function("document", "fetch", clientScript()) as (
        doc: ClientDocument,
        fetchImpl: FetchLike,
      ) => void;
      install(doc, async () => {
        fetchCalls += 1;
        return response(TICKET);
      });

      root.clickOn(copy);
      await flush();

      expect(writes).toEqual(["acct_ops"]);
      expect(copy.textContent).toBe("已复制");
      expect(fetchCalls).toBe(0);

      // 连点会重置 1.5s 定时器：第二次点击后旧定时器不能提前把按钮恢复到「复制」。
      vi.advanceTimersByTime(1000);
      root.clickOn(copy);
      await flush();
      expect(writes).toEqual(["acct_ops", "acct_ops"]);
      expect(copy.textContent).toBe("已复制");
      vi.advanceTimersByTime(1000);
      expect(copy.textContent).toBe("已复制");
      vi.advanceTimersByTime(500);
      expect(copy.textContent).toBe("复制");
    } finally {
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  });
});

describe("健康手风琴：单开、收起、焦点与请求清理", () => {
  it("展开：按钮变收起健康并带 aria，面板紧跟节点行，加载态有 status/aria-busy，不自动抢焦点", async () => {
    const p = page();
    const ticketGate = deferred<Response>();
    const nodeGate = deferred<Response>();
    const calls: string[] = [];
    installOn(p, async (url) => {
      calls.push(url);
      if (url === "/ticket") return ticketGate.promise;
      return nodeGate.promise;
    });

    p.root.clickOn(p.button);

    expect(p.button.textContent).toBe("收起健康");
    expect(p.button.getAttribute("aria-expanded")).toBe("true");
    expect(p.button.getAttribute("aria-controls")).toBe("health-panel-prod-srv_alpha");
    expect(p.button.getAttribute("aria-label")).toBe("收起 alpha 的健康");
    expect(p.button.disabled).toBe(false);
    expect(p.button.focusCount).toBe(0);
    expect(calls).toEqual(["/ticket"]);

    const rows = byClass(p.root, "health-row");
    expect(rows).toHaveLength(1);
    expect(rows[0].tagName).toBe("LI");
    const nodeList = p.rows.srv_alpha.parentNode as FakeEl;
    expect(nodeList.className).toContain("node-list");
    expect(nodeList.children.indexOf(rows[0])).toBe(nodeList.children.indexOf(p.rows.srv_alpha) + 1);

    const panels = healthPanels(p.root);
    expect(panels).toHaveLength(1);
    const panel = panels[0];
    expect(panel.getAttribute("id")).toBe("health-panel-prod-srv_alpha");
    expect(panel.getAttribute("role")).toBe("region");
    expect(panel.getAttribute("aria-labelledby")).toBe("health-title-prod-srv_alpha");
    const title = findAll(panel, (el) => el.tagName === "H4")[0];
    expect(title.getAttribute("id")).toBe("health-title-prod-srv_alpha");
    expect(title.textContent).toBe("节点健康 · alpha");
    const close = closeButtonOf(panel);
    expect(close?.tagName).toBe("BUTTON");
    expect(close?.textContent).toBe("收起");
    expect(close?.getAttribute("aria-label")).toBe("收起 alpha 的健康信息");

    const loading = findAll(panel, (el) => el.getAttribute("role") === "status")[0];
    expect(loading?.textContent).toBe("正在签只读票…");
    expect(loading?.getAttribute("aria-live")).toBe("polite");
    expect(loading?.getAttribute("aria-busy")).toBe("true");

    ticketGate.resolve(response(TICKET));
    await flush();

    const nodeLoading = findAll(healthPanels(p.root)[0], (el) => el.getAttribute("role") === "status")[0];
    expect(nodeLoading?.textContent).toBe("正在读取节点健康…");
    expect(nodeLoading?.getAttribute("aria-busy")).toBe("true");
    expect(calls).toEqual(["/ticket", "https://203.0.113.7:32100/mcp"]);

    nodeGate.resolve(nodeResponse(STATUS));
    await flush();

    const openPanel = healthPanels(p.root)[0];
    expect(openPanel.textContent).toContain("0.1.9");
    expect(openPanel.textContent).toContain("节点健康 · alpha");
    expect(findAll(openPanel, (el) => el.getAttribute("role") === "status")).toHaveLength(0);
    expect(byClass(openPanel, "kv")).toHaveLength(1);
    // 成功渲染不会自动移动焦点。
    expect(p.button.focusCount).toBe(0);
  });

  it("收起：面板按钮关闭并还焦点；再次点同一触发按钮收起；关闭后 DOM 不保留旧数据", async () => {
    const p = page();
    installOn(p, async (url) => (url === "/ticket" ? response(TICKET) : nodeResponse(STATUS)));

    p.root.clickOn(p.button);
    await flush();
    expect(healthPanels(p.root)).toHaveLength(1);

    const close = closeButtonOf(p.root)!;
    p.root.clickOn(close);

    expect(healthPanels(p.root)).toHaveLength(0);
    expect(byClass(p.root, "health-row")).toHaveLength(0);
    expect(p.root.textContent).not.toContain("0.1.9");
    expect(p.root.textContent).not.toContain("正在读取节点健康");
    expect(p.button.textContent).toBe("查看健康");
    expect(p.button.getAttribute("aria-expanded")).toBe("false");
    expect(p.button.getAttribute("aria-controls")).toBeNull();
    expect(p.button.getAttribute("aria-label")).toBe("查看 alpha 的健康");
    expect(p.button.focusCount).toBe(1);

    // 重新展开后再点同一个触发按钮收起；点击本身不额外移动焦点。
    p.root.clickOn(p.button);
    await flush();
    expect(healthPanels(p.root)).toHaveLength(1);
    p.root.clickOn(p.button);
    expect(healthPanels(p.root)).toHaveLength(0);
    expect(p.button.textContent).toBe("查看健康");
    expect(p.button.getAttribute("aria-expanded")).toBe("false");
    expect(p.button.focusCount).toBe(1);
  });

  it("Esc：焦点在触发按钮或面板内时收起并还焦点；面板外或非 Esc 不处理", async () => {
    const p = page({
      cards: [
        {
          env: "prod",
          key: "prod:acct_ops",
          nodes: [
            { id: "srv_alpha", name: "Alpha" },
            { id: "srv_beta", name: "Beta", url: "https://203.0.113.8:32100/mcp" },
          ],
        },
      ],
    });
    installOn(p, async (url) => (url === "/ticket" ? response(TICKET) : nodeResponse(STATUS)));

    p.root.clickOn(p.buttons.srv_alpha);
    await flush();

    let flags = p.root.keydownOn(p.buttons.srv_alpha, "Escape");
    expect(flags).toEqual({ prevented: true, stopped: true });
    expect(healthPanels(p.root)).toHaveLength(0);
    expect(p.buttons.srv_alpha.textContent).toBe("查看健康");
    expect(p.buttons.srv_alpha.focusCount).toBe(1);

    p.root.clickOn(p.buttons.srv_alpha);
    await flush();
    const heading = findAll(healthPanels(p.root)[0], (el) => el.tagName === "H4")[0];
    flags = p.root.keydownOn(heading, "Escape");
    expect(flags).toEqual({ prevented: true, stopped: true });
    expect(healthPanels(p.root)).toHaveLength(0);
    expect(p.buttons.srv_alpha.focusCount).toBe(2);

    // 面板开着时，Esc 在别的节点按钮上不抢着关闭。
    p.root.clickOn(p.buttons.srv_alpha);
    await flush();
    flags = p.root.keydownOn(p.buttons.srv_beta, "Escape");
    expect(flags).toEqual({ prevented: false, stopped: false });
    expect(healthPanels(p.root)).toHaveLength(1);
    expect(p.buttons.srv_alpha.focusCount).toBe(2);

    const openHeading = findAll(healthPanels(p.root)[0], (el) => el.tagName === "H4")[0];
    p.root.keydownOn(openHeading, "Enter");
    expect(healthPanels(p.root)).toHaveLength(1);
  });

  it("全局单开：打开 B 自动收起 A；切换时 abort A 的请求，A 迟到响应不落到 B", async () => {
    const p = page({
      cards: [
        {
          env: "prod",
          key: "prod:acct_ops",
          nodes: [
            { id: "srv_alpha", name: "Alpha", url: "https://203.0.113.7:32100/mcp" },
            { id: "srv_beta", name: "Beta", url: "https://203.0.113.8:32100/mcp" },
          ],
        },
      ],
    });
    const alphaNode = deferred<Response>();
    const betaNode = deferred<Response>();
    let alphaSignal: unknown;
    let betaSignal: unknown;
    installOn(p, async (url, init) => {
      if (url === "/ticket") {
        const body = JSON.parse(String(init.body)) as { server_id: string };
        return response({ jwt: body.server_id === "srv_alpha" ? "jwt-alpha" : "jwt-beta" });
      }
      if (url === "https://203.0.113.7:32100/mcp") {
        alphaSignal = init.signal;
        return alphaNode.promise;
      }
      if (url === "https://203.0.113.8:32100/mcp") {
        betaSignal = init.signal;
        return betaNode.promise;
      }
      throw new Error(`unexpected ${url}`);
    });

    p.root.clickOn(p.buttons.srv_alpha);
    await flush();
    expect(healthPanels(p.root)[0].getAttribute("id")).toBe("health-panel-prod-srv_alpha");
    expect(aborted(alphaSignal)).toBe(false);

    p.root.clickOn(p.buttons.srv_beta);

    expect(aborted(alphaSignal)).toBe(true);
    expect(p.buttons.srv_alpha.textContent).toBe("查看健康");
    expect(p.buttons.srv_alpha.getAttribute("aria-expanded")).toBe("false");
    expect(p.buttons.srv_alpha.getAttribute("aria-controls")).toBeNull();
    expect(p.buttons.srv_beta.textContent).toBe("收起健康");
    expect(healthPanels(p.root)).toHaveLength(1);
    expect(healthPanels(p.root)[0].getAttribute("id")).toBe("health-panel-prod-srv_beta");

    await flush();
    const panelB = healthPanels(p.root)[0];
    expect(panelB.getAttribute("id")).toBe("health-panel-prod-srv_beta");
    expect(panelB.textContent).toContain("节点健康 · Beta");
    expect(panelB.textContent).toContain("正在读取节点健康…");
    expect(aborted(betaSignal)).toBe(false);

    alphaNode.resolve(nodeResponse({ ...STATUS, version: "0.1.9-A-LATE" }));
    await flush();
    expect(healthPanels(p.root)).toHaveLength(1);
    expect(healthPanels(p.root)[0].getAttribute("id")).toBe("health-panel-prod-srv_beta");
    expect(p.root.textContent).not.toContain("A-LATE");
    expect(healthPanels(p.root)[0].textContent).toContain("正在读取节点健康…");

    betaNode.resolve(nodeResponse({ ...STATUS, version: "0.1.9-B-OK" }));
    await flush();
    expect(p.root.textContent).toContain("B-OK");
    expect(p.root.textContent).not.toContain("A-LATE");
    expect(healthPanels(p.root)).toHaveLength(1);
    expect(byClass(p.root, "health-row")).toHaveLength(1);
  });

  it("签票加载中可以收起：按钮不禁用，收起后 abort 且迟到响应不再发节点请求", async () => {
    const p = page();
    const ticketGate = deferred<Response>();
    const calls: string[] = [];
    let ticketSignal: unknown;
    installOn(p, async (url, init) => {
      calls.push(url);
      if (url === "/ticket") {
        ticketSignal = init.signal;
        return ticketGate.promise;
      }
      return nodeResponse(STATUS);
    });

    p.root.clickOn(p.button);
    expect(p.button.disabled).toBe(false);
    expect(p.root.textContent).toContain("正在签只读票…");

    p.root.clickOn(closeButtonOf(p.root)!);

    expect(healthPanels(p.root)).toHaveLength(0);
    expect(p.button.textContent).toBe("查看健康");
    expect(p.button.getAttribute("aria-expanded")).toBe("false");
    expect(p.button.focusCount).toBe(1);
    expect(aborted(ticketSignal)).toBe(true);

    ticketGate.resolve(response(TICKET));
    await flush();
    expect(calls).toEqual(["/ticket"]);
    expect(healthPanels(p.root)).toHaveLength(0);
    expect(p.root.textContent).not.toContain("无法签票");
  });

  it("读取节点时收起：abort 进行中的请求并清掉 7 秒超时定时器", async () => {
    const p = page();
    const nodeGate = deferred<Response>();
    let nodeSignal: unknown;
    let nodeCalls = 0;
    installOn(p, async (url, init) => {
      if (url === "/ticket") return response(TICKET);
      nodeCalls += 1;
      nodeSignal = init.signal;
      return nodeGate.promise;
    });

    vi.useFakeTimers();
    try {
      p.root.clickOn(p.button);
      await flush();
      expect(nodeCalls).toBe(1);
      expect(aborted(nodeSignal)).toBe(false);
      expect(vi.getTimerCount()).toBe(1);

      p.root.clickOn(p.button);

      expect(aborted(nodeSignal)).toBe(true);
      expect(vi.getTimerCount()).toBe(0);
      expect(healthPanels(p.root)).toHaveLength(0);

      vi.advanceTimersByTime(10_000);
      nodeGate.resolve(nodeResponse(STATUS));
      await flush();
      expect(healthPanels(p.root)).toHaveLength(0);
      expect(p.root.textContent).not.toContain("7 秒");
    } finally {
      vi.useRealTimers();
    }
  });

  it("页面卸载：abort 进行中的请求、清 timer，且不产生额外请求", async () => {
    const pageListeners: Record<string, Array<() => void>> = {};
    vi.stubGlobal("addEventListener", (type: string, listener: () => void) => {
      if (!pageListeners[type]) pageListeners[type] = [];
      pageListeners[type].push(listener);
    });
    vi.useFakeTimers();
    try {
      const p = page();
      const nodeGate = deferred<Response>();
      const calls: string[] = [];
      let nodeSignal: unknown;
      installOn(p, async (url, init) => {
        calls.push(url);
        if (url === "/ticket") return response(TICKET);
        nodeSignal = init.signal;
        return nodeGate.promise;
      });

      p.root.clickOn(p.button);
      await flush();
      expect(calls).toEqual(["/ticket", "https://203.0.113.7:32100/mcp"]);
      expect(vi.getTimerCount()).toBe(1);
      expect(pageListeners.pagehide).toHaveLength(1);

      for (const listener of pageListeners.pagehide ?? []) listener();

      expect(aborted(nodeSignal)).toBe(true);
      expect(vi.getTimerCount()).toBe(0);
      expect(healthPanels(p.root)).toHaveLength(0);
      expect(p.button.textContent).toBe("查看健康");
      expect(p.button.getAttribute("aria-expanded")).toBe("false");

      nodeGate.resolve(nodeResponse(STATUS));
      await flush();
      expect(healthPanels(p.root)).toHaveLength(0);
      expect(calls).toEqual(["/ticket", "https://203.0.113.7:32100/mcp"]);
    } finally {
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  });

  it("无 IP 或控制端口的禁用按钮不发起签票、不建面板", async () => {
    const p = page({
      cards: [
        {
          env: "prod",
          key: "prod:acct_ops",
          nodes: [{ id: "srv_alpha", name: "alpha", disabled: true }],
        },
      ],
    });
    let calls = 0;
    installOn(p, async () => {
      calls += 1;
      return response(TICKET);
    });

    p.root.clickOn(p.button);
    await flush();

    expect(calls).toBe(0);
    expect(healthPanels(p.root)).toHaveLength(0);
    expect(p.button.disabled).toBe(true);
    expect(p.button.getAttribute("title")).toBe("没有 IP 或控制端口，连不上节点");
    expect(p.button.textContent).toBe("查看健康");
  });

  it("请求链路：/ticket 带 env 与 server_id，节点请求带 Bearer 票；票不进 DOM 文本与属性", async () => {
    const p = page();
    const calls: Array<{ url: string; init: RequestInit }> = [];
    installOn(p, async (url, init) => {
      calls.push({ url, init });
      if (url === "/ticket") return response(TICKET);
      return nodeResponse(STATUS);
    });

    p.root.clickOn(p.button);
    await flush();

    expect(calls).toHaveLength(2);
    expect(calls[0].url).toBe("/ticket");
    expect(calls[0].init.method).toBe("POST");
    expect(calls[0].init.headers).toMatchObject({ "content-type": "application/json" });
    expect(JSON.parse(String(calls[0].init.body))).toEqual({
      env: "prod",
      server_id: "srv_alpha",
    });
    expect(calls[1].url).toBe("https://203.0.113.7:32100/mcp");
    expect(calls[1].init.method).toBe("POST");
    expect((calls[1].init.headers as Record<string, string>).authorization).toBe("Bearer tkt_value");
    expect(String(calls[1].init.body)).toContain("get_status");

    expect(p.root.textContent).not.toContain("tkt_value");
    const attributes = findAll(p.root, () => true)
      .flatMap((el) => Object.values(el.attributes))
      .join(" ");
    expect(attributes).not.toContain("tkt_value");
    expect(healthPanels(p.root)[0].textContent).toContain("节点健康 · alpha");
  });

  it("错误态用 role=alert，不留 loading 的 role=status", async () => {
    const p = page();
    installOn(p, async (url) =>
      url === "/ticket"
        ? response({ error: "未配置", code: "signing_key_missing" }, 503)
        : nodeResponse(STATUS),
    );

    p.root.clickOn(p.button);
    await flush();

    const panel = healthPanels(p.root)[0];
    const alerts = findAll(panel, (el) => el.getAttribute("role") === "alert");
    expect(alerts).toHaveLength(1);
    expect(alerts[0].textContent).toContain("无法签票");
    expect(alerts[0].textContent).toContain("signing_key_missing");
    expect(findAll(panel, (el) => el.getAttribute("role") === "status")).toHaveLength(0);
    expect(p.button.textContent).toBe("收起健康");
  });
});

describe("B4a 筛选/排序/清除：整页导航与旧筛选无副作用", () => {
  function withLocation<T>(search: string, fn: (urls: string[]) => Promise<T> | T): Promise<T> {
    const urls: string[] = [];
    vi.stubGlobal("location", {
      search,
      assign: (url: string) => {
        urls.push(url);
      },
    });
    return Promise.resolve()
      .then(() => fn(urls))
      .finally(() => {
        vi.unstubAllGlobals();
      });
  }

  function filterPage(): ReturnType<typeof page> {
    return page({
      cards: [
        {
          env: "prod",
          key: "prod:acct_a",
          attention: true,
          nodes: [{ id: "srv_a", name: "A" }],
        },
        {
          env: "prod",
          key: "prod:acct_b",
          attention: false,
          nodes: [{ id: "srv_b", name: "B" }],
        },
        {
          env: "dev",
          key: "dev:acct_c",
          attention: false,
          nodes: [{ id: "srv_c", name: "C" }],
        },
      ],
    });
  }

  it("环境分段点击：整页导航保留 view/attention/q/sort 并重置 page=1，不隐藏旧卡片/不改计数", async () => {
    const p = filterPage();
    const legacy = new FakeEl("article");
    legacy.className = "account-card";
    legacy.setAttribute("data-env", "prod");
    legacy.setAttribute("data-attention", "0");
    p.root.appendChild(legacy);
    const countBefore = p.filterCount!.textContent;
    let fetchCalls = 0;

    await withLocation(
      "?view=paid&env=prod&attention=1&q=alice&sort=title&page=2",
      async (urls) => {
        installOn(p, async () => {
          fetchCalls += 1;
          return response(TICKET);
        });

        p.filterDev!.click();
        expect(urls).toEqual(["/?view=paid&env=dev&attention=1&q=alice&sort=title"]);

        p.filterAll!.click();
        expect(urls[1]).toBe("/?view=paid&attention=1&q=alice&sort=title");

        p.filterProd!.click();
        expect(urls[2]).toBe("/?view=paid&env=prod&attention=1&q=alice&sort=title");

        // 旧 .account-card 筛选逻辑已移除：不隐藏卡片、不改计数、不请求 Worker。
        for (const card of p.cards) expect(card.getAttribute("hidden")).toBeNull();
        expect(legacy.getAttribute("hidden")).toBeNull();
        expect(p.filterCount!.textContent).toBe(countBefore);
        expect(fetchCalls).toBe(0);
      },
    );
  });

  it("仅看待处理 change：URL 增加/移除 attention=1 并重置 page，不隐藏旧卡片", async () => {
    const p = filterPage();
    const countBefore = p.filterCount!.textContent;
    await withLocation(
      "?view=unpaid&env=dev&q=alice&sort=title&page=3",
      async (urls) => {
        installOn(p, async () => response(TICKET));

        p.attentionToggle!.checked = true;
        p.attentionToggle!.dispatch("change");
        expect(urls[0]).toBe("/?view=unpaid&env=dev&attention=1&q=alice&sort=title");

        p.attentionToggle!.checked = false;
        p.attentionToggle!.dispatch("change");
        expect(urls[1]).toBe("/?view=unpaid&env=dev&q=alice&sort=title");

        for (const card of p.cards) expect(card.getAttribute("hidden")).toBeNull();
        expect(p.filterCount!.textContent).toBe(countBefore);
      },
    );
  });

  it("排序 change 与清除搜索：只改 sort/q，保留其它参数并重置 page", async () => {
    const p = filterPage();
    await withLocation(
      "?view=paid&env=prod&attention=1&q=alice&sort=attention&page=2",
      async (urls) => {
        installOn(p, async () => response(TICKET));

        p.filterSort!.value = "title";
        p.filterSort!.dispatch("change");
        expect(urls[0]).toBe("/?view=paid&env=prod&attention=1&q=alice&sort=title");

        // 整页导航在真实浏览器会刷新 location；测试桩里手动同步当前 URL。
        vi.stubGlobal("location", {
          search: "?view=paid&env=prod&attention=1&q=alice&sort=title",
          assign: (url: string) => {
            urls.push(url);
          },
        });
        p.root.clickOn(p.searchClear!);
        expect(urls[1]).toBe("/?view=paid&env=prod&attention=1&sort=title");

        p.root.clickOn(p.emptySearchClear!);
        expect(urls[2]).toBe("/?view=paid&env=prod&attention=1&sort=title");

        p.filterSort!.value = "attention";
        p.filterSort!.dispatch("change");
        expect(urls[3]).toBe("/?view=paid&env=prod&attention=1");
      },
    );
  });

  it("清除筛选重置 env/attention/q 保留 view/sort；cloud 视图只保留 view=cloud", async () => {
    const p = filterPage();
    await withLocation(
      "?view=paid&env=prod&attention=1&q=alice&sort=title&page=2",
      async (urls) => {
        installOn(p, async () => response(TICKET));
        p.root.clickOn(p.filterClear!);
        expect(urls).toEqual(["/?view=paid&sort=title"]);
      },
    );

    const cloudPage = filterPage();
    await withLocation(
      "?view=cloud&env=prod&attention=1&q=alice&sort=title&page=2",
      async (urls) => {
        let fetchCalls = 0;
        installOn(cloudPage, async () => {
          fetchCalls += 1;
          return response(TICKET);
        });
        cloudPage.filterProd!.click();
        expect(urls).toEqual([]);
        expect(fetchCalls).toBe(0);
      },
    );
  });
});

describe("B4a 账号手风琴、复制播报与抽屉", () => {
  it("账号手风琴单开：切换收起上一个，收起恢复原展开文案，不抢焦点、不请求 Worker", async () => {
    const p = page({
      cards: [
        { env: "prod", key: "prod:acct_a", nodes: [{ id: "srv_a", name: "A" }] },
        { env: "dev", key: "dev:acct_b", nodes: [{ id: "srv_b", name: "B" }] },
      ],
    });
    let fetchCalls = 0;
    installOn(p, async () => {
      fetchCalls += 1;
      return response(TICKET);
    });
    const [a, b] = p.expandButtons;
    expect(p.details["prod:acct_a"].getAttribute("hidden")).not.toBeNull();
    expect(p.details["dev:acct_b"].getAttribute("hidden")).not.toBeNull();

    p.root.clickOn(a);
    expect(p.details["prod:acct_a"].getAttribute("hidden")).toBeNull();
    expect(a.getAttribute("aria-expanded")).toBe("true");
    expect(a.textContent).toBe("收起");
    expect(a.getAttribute("data-expand-label")).toBe("展开节点（1）");
    expect(a.focusCount).toBe(0);

    p.root.clickOn(b);
    expect(p.details["prod:acct_a"].getAttribute("hidden")).not.toBeNull();
    expect(a.getAttribute("aria-expanded")).toBe("false");
    expect(a.textContent).toBe("展开节点（1）");
    expect(p.details["dev:acct_b"].getAttribute("hidden")).toBeNull();
    expect(b.textContent).toBe("收起");

    p.root.clickOn(b);
    expect(p.details["dev:acct_b"].getAttribute("hidden")).not.toBeNull();
    expect(b.getAttribute("aria-expanded")).toBe("false");
    expect(b.textContent).toBe("展开节点（1）");
    expect(a.focusCount).toBe(0);
    expect(b.focusCount).toBe(0);
    expect(fetchCalls).toBe(0);
  });

  it("收起或切换展开账号时关闭该账号健康面板、abort 请求，迟到票不触发节点请求", async () => {
    const p = page({
      cards: [
        { env: "prod", key: "prod:acct_a", nodes: [{ id: "srv_a", name: "A" }] },
        { env: "dev", key: "dev:acct_b", nodes: [{ id: "srv_b", name: "B" }] },
      ],
    });
    const gates = [deferred<Response>(), deferred<Response>()];
    const signals: unknown[] = [];
    const calls: string[] = [];
    let ticketCall = 0;
    installOn(p, async (url, init) => {
      calls.push(url);
      if (url === "/ticket") {
        const index = ticketCall;
        ticketCall += 1;
        signals[index] = init.signal;
        return gates[index].promise;
      }
      return nodeResponse(STATUS);
    });
    const [a, b] = p.expandButtons;

    p.root.clickOn(a);
    p.root.clickOn(p.buttons.srv_a);
    expect(healthPanels(p.root)).toHaveLength(1);
    expect(aborted(signals[0])).toBe(false);

    // 收起账号 A：面板移除、按钮恢复、请求 abort。
    p.root.clickOn(a);
    expect(p.details["prod:acct_a"].getAttribute("hidden")).not.toBeNull();
    expect(healthPanels(p.root)).toHaveLength(0);
    expect(aborted(signals[0])).toBe(true);
    expect(p.buttons.srv_a.textContent).toBe("查看健康");
    expect(p.buttons.srv_a.getAttribute("aria-expanded")).toBe("false");
    expect(p.buttons.srv_a.getAttribute("aria-controls")).toBeNull();
    gates[0].resolve(response(TICKET));
    await flush();
    expect(calls).toEqual(["/ticket"]);
    expect(healthPanels(p.root)).toHaveLength(0);

    // 再展开 A 并打开健康，然后切到账号 B：A 的面板关闭并 abort。
    p.root.clickOn(a);
    p.root.clickOn(p.buttons.srv_a);
    expect(healthPanels(p.root)).toHaveLength(1);
    expect(calls).toEqual(["/ticket", "/ticket"]);
    expect(aborted(signals[1])).toBe(false);

    p.root.clickOn(b);
    expect(p.details["prod:acct_a"].getAttribute("hidden")).not.toBeNull();
    expect(p.details["dev:acct_b"].getAttribute("hidden")).toBeNull();
    expect(healthPanels(p.root)).toHaveLength(0);
    expect(aborted(signals[1])).toBe(true);
    expect(p.buttons.srv_a.textContent).toBe("查看健康");
    expect(p.buttons.srv_a.getAttribute("aria-expanded")).toBe("false");
    gates[1].resolve(response(TICKET));
    await flush();
    expect(calls).toEqual(["/ticket", "/ticket"]);
    expect(healthPanels(p.root)).toHaveLength(0);
  });

  it("复制账号 ID：live region 播报成功/失败，1.5s 恢复按钮文字且不触发健康检查", async () => {
    const p = page();
    const copy = new FakeEl("button");
    copy.setAttribute("data-copy", "acct_ops");
    copy.textContent = "复制";
    p.root.appendChild(copy);
    let fetchCalls = 0;
    vi.useFakeTimers();
    try {
      vi.stubGlobal("navigator", {
        clipboard: {
          writeText: async () => {},
        },
      });
      installOn(p, async () => {
        fetchCalls += 1;
        return response(TICKET);
      });

      p.root.clickOn(copy);
      await flush();
      expect(copy.textContent).toBe("已复制");
      expect(p.copyStatus!.textContent).toBe("已复制账号 ID");
      expect(fetchCalls).toBe(0);
      vi.advanceTimersByTime(1500);
      expect(copy.textContent).toBe("复制");

      vi.stubGlobal("navigator", {
        clipboard: {
          writeText: async () => {
            throw new Error("denied");
          },
        },
      });
      p.root.clickOn(copy);
      await flush();
      expect(copy.textContent).toBe("复制失败");
      expect(p.copyStatus!.textContent).toBe("复制账号 ID 失败");
      expect(fetchCalls).toBe(0);
      vi.advanceTimersByTime(1500);
      expect(copy.textContent).toBe("复制");
    } finally {
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  });

  it("抽屉：焦点进入、Tab 循环、Esc/遮罩/关闭按钮关闭并还焦点，滚动锁与主内容 aria-hidden", async () => {
    const p = page();
    installOn(p, async () => response(TICKET));

    p.navToggle!.click();
    expect(p.sidebar!.className).toContain("open");
    expect(p.backdrop!.className).toContain("open");
    expect(p.navToggle!.getAttribute("aria-expanded")).toBe("true");
    expect(p.navToggle!.getAttribute("aria-label")).toBe("关闭导航");
    expect(p.body.style.overflow).toBe("hidden");
    expect(p.main.getAttribute("aria-hidden")).toBe("true");
    expect(p.sidebarClose!.focusCount).toBe(1);

    // Tab 在最后一个可聚焦元素上回绕到第一个；Shift+Tab 从第一个回绕到最后一个。
    let flags = p.sidebar!.keydownOn(p.logout, "Tab");
    expect(flags.prevented).toBe(true);
    expect(p.sidebarClose!.focusCount).toBe(2);
    flags = p.sidebar!.keydownOn(p.sidebarClose!, "Tab", true);
    expect(flags.prevented).toBe(true);
    expect(p.logout.focusCount).toBe(1);

    // Esc 关闭并还焦点给菜单按钮。
    flags = p.sidebar!.keydownOn(p.sidebarClose!, "Escape");
    expect(flags.prevented).toBe(true);
    expect(flags.stopped).toBe(true);
    expect(p.sidebar!.className).not.toContain("open");
    expect(p.backdrop!.className).not.toContain("open");
    expect(p.navToggle!.getAttribute("aria-expanded")).toBe("false");
    expect(p.navToggle!.getAttribute("aria-label")).toBe("打开导航");
    expect(p.body.style.overflow).toBe("");
    expect(p.main.getAttribute("aria-hidden")).toBeNull();
    expect(p.navToggle!.focusCount).toBe(1);

    // 遮罩点击关闭并还焦点。
    p.navToggle!.click();
    expect(p.sidebarClose!.focusCount).toBe(3);
    p.backdrop!.click();
    expect(p.sidebar!.className).not.toContain("open");
    expect(p.navToggle!.focusCount).toBe(2);

    // 抽屉关闭按钮关闭并还焦点。
    p.navToggle!.click();
    p.sidebarClose!.click();
    expect(p.sidebar!.className).not.toContain("open");
    expect(p.navToggle!.focusCount).toBe(3);
  });

  it("≥1280 不启动抽屉与焦点陷阱（菜单按钮由 CSS 隐藏）", async () => {
    const p = page();
    vi.stubGlobal("innerWidth", 1280);
    try {
      installOn(p, async () => response(TICKET));
      p.navToggle!.click();
      expect(p.sidebar!.className).not.toContain("open");
      expect(p.backdrop!.className).not.toContain("open");
      expect(p.navToggle!.getAttribute("aria-expanded")).toBe("false");
      expect(p.sidebarClose!.focusCount).toBe(0);
      expect(p.body.style.overflow).toBe("");
      expect(p.main.getAttribute("aria-hidden")).toBeNull();
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
