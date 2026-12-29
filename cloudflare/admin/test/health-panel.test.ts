import { describe, expect, it } from "vitest";

import type { ClientDocument, FetchLike } from "../src/client";
import { renderPage } from "../src/render";

// 一个够用的假 DOM：客户端只用 createElement / appendChild / after / remove /
// getAttribute / textContent / addEventListener，所以这里只实现这些。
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
  private listeners: Array<(event: { target: FakeEl }) => void> = [];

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

  addEventListener(_type: string, listener: (event: { target: FakeEl }) => void): void {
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
    for (const listener of this.listeners) listener({ target: this });
  }

  /** 事件委托挂在 table 上：在它这里派发，target 是被点的那颗按钮。 */
  clickOn(target: FakeEl): void {
    for (const listener of this.listeners) listener({ target });
  }
}

function page() {
  const table = new FakeEl("table");
  table.setAttribute("id", "servers");
  const tbody = new FakeEl("tbody");
  table.appendChild(tbody);
  const row = new FakeEl("tr");
  tbody.appendChild(row);
  const cell = new FakeEl("td");
  row.appendChild(cell);
  const button = new FakeEl("button");
  button.setAttribute("data-health", "");
  button.setAttribute("data-env", "prod");
  button.setAttribute("data-server", "srv_alpha");
  button.setAttribute("data-url", "https://203.0.113.7:32100/mcp");
  cell.appendChild(button);

  const doc = {
    getElementById: (id: string) => (id === "servers" ? table : null),
    createElement: (tag: string) => new FakeEl(tag),
  } as unknown as ClientDocument;

  return { doc, table, button };
}

function response(body: unknown, status = 200): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    json: async () => body,
    text: async () => (typeof body === "string" ? body : JSON.stringify(body)),
  } as unknown as Response;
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
    library: { prod: 1, dev: 0 },
  });
  const open = html.indexOf("<script nonce=");
  return html.slice(html.indexOf(">", open) + 1, html.indexOf("</script>", open));
}

async function run(fakeFetch: FetchLike): Promise<{ text: string; table: FakeEl }> {
  const { doc, table, button } = page();
  const install = new Function("document", "fetch", clientScript()) as (
    doc: ClientDocument,
    fetchImpl: FetchLike,
  ) => void;
  install(doc, fakeFetch);
  table.clickOn(button);
  await flush();
  return { text: table.textContent, table };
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
    expect(text).not.toContain("节点健康");
  });

  it("签不到票时报「无法签票」，不显示 CORS 那些猜测", async () => {
    const { text } = await run(async () =>
      response({ error: "未配置", code: "signing_key_missing" }, 503),
    );

    expect(text).toContain("无法签票");
    expect(text).toContain("signing_key_missing");
    expect(text).not.toContain("根证书");
  });
});
