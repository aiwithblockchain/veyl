// 第一屏的浏览器端逻辑：点「查看健康」→ 签一张只读票 → 浏览器直连节点调 get_status。
// 这段函数会被 toString() 原样嵌进页面（没有构建步骤），所以它必须是自包含的：
// 不引用模块里的任何其它标识符，只用形参与浏览器全局。
//
// 票只在内存里流转：签 → 放进这一条请求的 Authorization 头 → 丢弃。不写 localStorage、不进 URL。

export type FetchLike = (input: string, init: RequestInit) => Promise<Response>;

// 这段代码只在浏览器里跑，Worker 侧只负责把它的源码嵌进页面。
// tsconfig 没有加载 DOM lib，所以这里声明它真正用到的那几个成员。
export interface ClientElement {
  tagName: string;
  className: string;
  textContent: string;
  innerHTML: string;
  parentNode: ClientElement | null;
  children: ArrayLike<ClientElement>;
  disabled: boolean;
  checked: boolean;
  value: string;
  type: string;
  colSpan: number;
  title: string;
  style?: { overflow: string };
  appendChild(node: ClientElement): unknown;
  setAttribute(name: string, value: string): void;
  getAttribute(name: string): string | null;
  removeAttribute(name: string): void;
  addEventListener(type: string, listener: (event: ClientEvent) => void): void;
  focus(): void;
  after(node: ClientElement): void;
  remove(): void;
}

export interface ClientEvent {
  target: ClientElement | null;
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

export interface ClientDocument {
  getElementById(id: string): ClientElement | null;
  createElement(tag: string): ClientElement;
  body?: ClientElement | null;
}

export function consoleClient(doc: ClientDocument, fetchImpl: FetchLike): void {
  const mainRoot = doc.getElementById("main");
  const accountsRoot = doc.getElementById("accounts");
  const root = mainRoot || accountsRoot;

  const TIMEOUT_MS = 7000;
  const PAGINATION_ATTR = ["data", "pagination"].join("-");
  const BODY =
    '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_status","arguments":{}}}';

  type El = ClientElement & {
    _copyTimer?: ReturnType<typeof setTimeout>;
  };

  interface PanelState {
    seq: number;
    trigger: El;
    panel: El;
    row: El;
    body: El;
    timer: ReturnType<typeof setTimeout> | null;
    abort: AbortController | null;
  }

  let active: PanelState | null = null;
  let requestSeq = 0;
  let expandedButton: El | null = null;

  function make(tag: string, cls?: string): El {
    const node = doc.createElement(tag) as El;
    if (cls) node.className = cls;
    return node;
  }

  function hasClass(el: El, name: string): boolean {
    return (" " + (el.className || "") + " ").indexOf(" " + name + " ") >= 0;
  }

  function addClass(el: El, name: string): void {
    if (!hasClass(el, name)) el.className = el.className ? el.className + " " + name : name;
  }

  function removeClass(el: El, name: string): void {
    const parts = (el.className || "").split(/\s+/);
    const kept: string[] = [];
    for (const part of parts) {
      if (part && part !== name) kept.push(part);
    }
    el.className = kept.join(" ");
  }

  function pad(value: number): string {
    return value < 10 ? `0${value}` : String(value);
  }

  /** 从 target 往上找第一个满足条件的祖先（含自身），到账号列表根节点为止。 */
  function walk(node: ClientEvent["target"], hit: (el: El) => boolean): El | null {
    let current = (node as El | null) ?? null;
    while (current && current !== (root as El)) {
      if (typeof current.getAttribute === "function" && hit(current)) return current;
      current = (current.parentNode as El | null) ?? null;
    }
    return null;
  }

  function rel(unixNow: number, seconds: number | null): { text: string; missing: boolean } {
    if (!seconds) return { text: "—", missing: true };
    const diff = unixNow - seconds;
    if (diff < 0) return { text: "刚刚", missing: false };
    if (diff < 60) return { text: `${diff} 秒前`, missing: false };
    if (diff < 3600) return { text: `${Math.floor(diff / 60)} 分钟前`, missing: false };
    if (diff < 86400) return { text: `${Math.floor(diff / 3600)} 小时前`, missing: false };
    return { text: `${Math.floor(diff / 86400)} 天前`, missing: false };
  }

  /** 与表格里的证书列同一套规则：日期 + 剩余整天数，不足一天算已到期。 */
  function certLine(unixNow: number, seconds: number | null): PanelValue {
    if (!seconds) return { text: "未签发", missing: true };
    const date = new Date(seconds * 1000);
    const stamp = `${date.getUTCFullYear()}-${pad(date.getUTCMonth() + 1)}-${pad(date.getUTCDate())}`;
    const days = Math.floor((seconds - unixNow) / 86_400);
    if (days <= 0) return { text: `${stamp} · 已到期`, missing: false, tone: "danger" };
    // agent 的续期窗口是 30 天：只剩 30 天还没续上，说明自动续期可能已经坏了。
    if (days <= 7) {
      return { text: `${stamp} · 剩余 ${days} 天 · 即将过期`, missing: false, tone: "danger" };
    }
    if (days <= 30) {
      return { text: `${stamp} · 剩余 ${days} 天 · 续期窗口`, missing: false, tone: "warn" };
    }
    return { text: `${stamp} · 剩余 ${days} 天`, missing: false };
  }

  /** 错误原文可能很长，只在展示处截断，不改变原始语义。 */
  function truncate(text: string, max: number): string {
    return text.length > max ? `${text.slice(0, max)}…` : text;
  }

  function uptime(seconds: number): string {
    if (seconds < 60) return `${seconds} 秒`;
    if (seconds < 3600) return `${Math.floor(seconds / 60)} 分钟`;
    if (seconds < 86400) {
      return `${Math.floor(seconds / 3600)} 小时 ${Math.floor((seconds % 3600) / 60)} 分`;
    }
    return `${Math.floor(seconds / 86400)} 天 ${Math.floor((seconds % 86400) / 3600)} 小时`;
  }

  type Tone = "warn" | "danger";

  interface PanelValue {
    text: string;
    missing: boolean;
    tone?: Tone;
  }

  function kv(parent: El, label: string, value: PanelValue): void {
    const k = make("div", "k");
    k.textContent = label;
    const cls = value.missing ? "v missing" : value.tone ? `v ${value.tone}text` : "v";
    const v = make("div", cls);
    v.textContent = value.text;
    parent.appendChild(k);
    parent.appendChild(v);
  }

  /** 待上报是给人看一眼的量级，不是精确账单；原文放在括号里。 */
  function humanBytes(bytes: number): string {
    // 按 1024 换算，单位就得写 GiB/MiB/KiB：和客户端 `formatTrafficGib` 同口径，
    // 同一份字节数在运维页和用户界面不会出现两种单位。
    if (bytes >= 1_073_741_824) return `${(bytes / 1_073_741_824).toFixed(1)} GiB`;
    if (bytes >= 1_048_576) return `${(bytes / 1_048_576).toFixed(1)} MiB`;
    if (bytes >= 1_024) return `${(bytes / 1_024).toFixed(1)} KiB`;
    return `${bytes} B`;
  }

  function healthLabel(key: string): string {
    if (key === "desired") return "期望配置";
    if (key === "nft_read") return "读网卡";
    if (key === "report") return "上报控制面";
    if (key === "state_read") return "状态文件读取";
    if (key === "state_write") return "状态文件写入";
    if (key === "identity_read") return "身份文件读取";
    if (key === "identity_write") return "身份文件写入";
    if (key === "enroll") return "入网登记";
    if (key === "logging") return "日志文件";
    if (key === "singbox_apply") return "配置应用";
    if (key === "rotate") return "轮换";
    if (key === "jti_read") return "重放集读取";
    if (key === "jti_write") return "重放集写入";
    if (key === "traffic_deduped") return "上报被去重";
    if (key === "agent_auth") return "控制面认证";
    return key;
  }

  function certStateLabel(state: string): PanelValue {
    if (state === "current") return { text: "正常（统一根签发）", missing: false };
    if (state === "legacy") return { text: "旧的自签证书", missing: false };
    if (state === "stale") return { text: "不是当前根签发（需要重签）", missing: false, tone: "warn" };
    if (state === "broken") return { text: "证书或私钥损坏", missing: false, tone: "danger" };
    return { text: state, missing: false };
  }

  function fail(box: El, title: string, detail: string): void {
    box.textContent = "";
    const wrap = make("div", "panel-error");
    wrap.setAttribute("role", "alert");
    const heading = make("h4");
    heading.textContent = title;
    wrap.appendChild(heading);
    const line = make("p", "err");
    line.textContent = detail;
    wrap.appendChild(line);
    box.appendChild(wrap);
  }

  /**
   * 连不上时只说明浏览器这一侧能查的原因。访问节点必须持票，这条路径就是给浏览器用的，
   * 不再提供绕开浏览器的命令。
   */
  function failCauses(box: El, status: string): void {
    box.textContent = "";
    const wrap = make("div", "panel-error");
    wrap.setAttribute("role", "alert");
    const heading = make("h4");
    heading.textContent = "连不上节点";
    wrap.appendChild(heading);

    const line = make("p", "err");
    line.textContent = status;
    wrap.appendChild(line);

    const lead = make("p", "note");
    lead.textContent =
      "常见原因是浏览器还不信任这台节点的根证书，或节点版本低于 0.1.9（没有跨域）。也可能是节点暂时不可达，可以稍后重试。";
    wrap.appendChild(lead);
    box.appendChild(wrap);
  }

  interface StatusPayload {
    version?: unknown;
    uptime_secs?: unknown;
    now?: unknown;
    metering_attached?: unknown;
    metering?: unknown;
    metering_error?: unknown;
    cert_state?: unknown;
    cert?: unknown;
    // 顶层兜底：cert 块缺失（legacy / 损坏 / 未签发）时，续期失败信息在这里。
    cert_renewal_failures?: unknown;
    cert_last_renewal_error?: unknown;
    desired_source?: unknown;
    desired_at?: unknown;
    health?: unknown;
  }

  function renderStatus(box: El, payload: StatusPayload): void {
    box.textContent = "";
    const unixNow = typeof payload.now === "number" ? payload.now : Math.floor(Date.now() / 1000);
    const grid = make("div", "kv");

    const version = typeof payload.version === "string" ? payload.version : "";
    kv(grid, "agent 版本", version ? { text: version, missing: false } : { text: "—", missing: true });

    const up = typeof payload.uptime_secs === "number" ? payload.uptime_secs : null;
    kv(grid, "uptime", up === null ? { text: "—", missing: true } : { text: uptime(up), missing: false });

    const certState = typeof payload.cert_state === "string" ? payload.cert_state : "";
    kv(grid, "证书状态", certState ? certStateLabel(certState) : { text: "—", missing: true });

    const cert = (payload.cert ?? null) as {
      not_after?: unknown;
      renewal_failures?: unknown;
      last_renewal_error?: unknown;
    } | null;
    const notAfter = cert && typeof cert.not_after === "number" ? cert.not_after : null;
    kv(grid, "证书到期", certLine(unixNow, notAfter));

    // 续期悄悄坏掉时，到期日看起来是绿的直到最后一刻；失败次数是唯一能提前看见的信号。
    // 0 次（或字段缺失）不占行，避免老 agent 每天都多一行「0 次」。
    // renewal_failures 是自上次成功起的连续计数（进程重启归零），不是历史累计。
    const renewalFailures =
      cert && typeof cert.renewal_failures === "number"
        ? cert.renewal_failures
        : typeof payload.cert_renewal_failures === "number"
          ? payload.cert_renewal_failures
          : 0;
    if (renewalFailures > 0) {
      kv(grid, "续期", { text: `连续失败 ${renewalFailures} 次`, missing: false, tone: "danger" });
      const rawError =
        cert && typeof cert.last_renewal_error === "string"
          ? cert.last_renewal_error
          : typeof payload.cert_last_renewal_error === "string"
            ? payload.cert_last_renewal_error
            : "";
      const renewalError = rawError.trim();
      if (renewalError) {
        kv(grid, "最近续期错误", {
          text: truncate(renewalError, 120),
          missing: false,
          tone: "danger",
        });
      }
    }

    // 期望配置的来源：实时拉取是常态，本地快照说明控制面已经有一阵没连上，
    // 「无」则等于这台机器没有任何要执行的配置。它是状态不是失败，所以用 warn 不用 danger。
    // 标签用「配置来源」，与健康键 desired 的「期望配置」区分开，避免同名两行互相矛盾。
    const desiredSource = typeof payload.desired_source === "string" ? payload.desired_source : "";
    if (desiredSource === "live") {
      kv(grid, "配置来源", { text: "控制面实时", missing: false });
    } else if (desiredSource === "snapshot") {
      const desiredAt = typeof payload.desired_at === "number" ? payload.desired_at : null;
      const age = desiredAt === null ? null : rel(unixNow, desiredAt);
      kv(grid, "配置来源", {
        text: age ? `本地快照（${age.text}）` : "本地快照",
        missing: false,
      });
    } else if (desiredSource === "none") {
      kv(grid, "配置来源", { text: "无（未取到期望配置）", missing: false, tone: "warn" });
    } else {
      // 老 agent 没有这两个字段：按「未知」显示，不假装成「无」。
      kv(grid, "配置来源", { text: "—", missing: true });
    }

    // 最近一次读/写状态文件失败的原因，方向由 agent 在原文里写明（读取失败/写入失败）；
    // 恢复后 agent 会把它变回 null。
    const meteringError =
      typeof payload.metering_error === "string" ? payload.metering_error.trim() : "";
    if (meteringError) {
      kv(grid, "状态文件", {
        text: meteringError,
        missing: false,
        tone: "danger",
      });
    }

    if (!payload.metering_attached) {
      kv(grid, "计量", { text: "未接入", missing: true });
    } else if (!payload.metering || typeof payload.metering !== "object") {
      // 读失败与「尚未读取」是两回事：上一行已经写了原因，就不能再说成还没读。
      if (!meteringError) kv(grid, "计量", { text: "已接入，尚未读取", missing: true });
    } else {
      const m = payload.metering as {
        counter_last?: unknown;
        last_read_at?: unknown;
        observed?: unknown;
        consecutive_read_failures?: unknown;
        pending_bytes?: unknown;
        rebuilds?: unknown;
        last_rebuild_at?: unknown;
        quarantines?: unknown;
        last_quarantine_at?: unknown;
        quarantine_lost_bytes?: unknown;
      };
      // observed=false：这些数字是上次运行留在状态文件里的，整块降级，别混在本次读数里。
      // 措辞只限定「计量数字」——health 表是内存态，这一格说的不是它。
      const stale = m.observed === false;
      if (stale) {
        kv(grid, "计量", {
          text: "已接入，本次进程还没读到（以下计量数字来自上次运行）",
          missing: true,
        });
      } else {
        kv(grid, "计量", { text: "已接入", missing: false });
        if (typeof m.observed === "boolean") {
          kv(grid, "读取状态", { text: "本次进程已读到", missing: false });
        }
      }

      // 它记的是最后一次成功读取；读失败时不会前进，所以不能当成「失联时长」。
      const lastRead = rel(unixNow, typeof m.last_read_at === "number" ? m.last_read_at : 0);
      kv(grid, "最后一次成功读取", { text: lastRead.text, missing: stale || lastRead.missing });

      if (typeof m.counter_last === "number") {
        const counter = m.counter_last;
        kv(grid, "累计读到的字节", {
          text: `${humanBytes(counter)}（${counter.toLocaleString("en-US")} 字节）`,
          missing: stale,
        });
      }

      // 重建次数为 0 是常态，不占一行；发生时才显示次数与最近一次的时间。
      const rebuilds = typeof m.rebuilds === "number" ? m.rebuilds : 0;
      if (rebuilds > 0) {
        const rebuiltAt = typeof m.last_rebuild_at === "number" ? m.last_rebuild_at : 0;
        const when = rebuiltAt > 0 ? `（最近 ${rel(unixNow, rebuiltAt).text}）` : "";
        kv(grid, "规则重建", { text: `${rebuilds} 次${when}`, missing: stale });
      }

      // 隔离计数是本进程发生的事实，不走 stale 降级。
      const quarantines = typeof m.quarantines === "number" ? m.quarantines : 0;
      if (quarantines > 0) {
        const quarantinedAt =
          typeof m.last_quarantine_at === "number" ? m.last_quarantine_at : 0;
        const lost =
          typeof m.quarantine_lost_bytes === "number" ? m.quarantine_lost_bytes : 0;
        const facts: string[] = [];
        if (quarantinedAt > 0) facts.push(`最近 ${rel(unixNow, quarantinedAt).text}`);
        if (lost > 0) facts.push(`累计丢弃 ${humanBytes(lost)}`);
        const detail = facts.length > 0 ? `（${facts.join("，")}）` : "";
        kv(grid, "状态文件隔离", { text: `${quarantines} 次${detail}`, missing: false });
      }

      // 连续失败只在真的发生时占一行；0 次是常态。
      const failures =
        typeof m.consecutive_read_failures === "number" ? m.consecutive_read_failures : 0;
      if (failures > 0) {
        kv(grid, "读网卡失败", {
          text: `连续 ${failures} 次`,
          missing: stale,
          tone: stale ? undefined : "warn",
        });
      }

      if (typeof m.pending_bytes === "number") {
        const pending = m.pending_bytes;
        kv(grid, "待上报（含在途批次）", {
          text: `${humanBytes(pending)}（${pending.toLocaleString("en-US")} 字节）`,
          missing: stale,
        });
      }
    }

    const health = payload.health;
    if (health && typeof health === "object") {
      const entries = health as Record<
        string,
        {
          count?: unknown;
          last_at?: unknown;
          last_error?: unknown;
          last_ok_at?: unknown;
          total?: unknown;
          last_failure_at?: unknown;
        }
      >;
      for (const key of Object.keys(entries)) {
        const entry = entries[key] ?? {};
        const count = typeof entry.count === "number" ? entry.count : null;
        const okAt = typeof entry.last_ok_at === "number" ? entry.last_ok_at : 0;
        const lastAt = typeof entry.last_at === "number" ? entry.last_at : 0;
        const total = typeof entry.total === "number" ? entry.total : null;
        const lastFailureAt =
          typeof entry.last_failure_at === "number" ? entry.last_failure_at : 0;
        const lastError = typeof entry.last_error === "string" ? entry.last_error : "";
        let value: PanelValue;
        if (count === null) {
          value = { text: "—", missing: true };
        } else if (count > 0) {
          const parts = [`连续失败 ${count} 次`];
          if (key === "nft_read") {
            // 持续时长 = 最近一次失败 - 最后一次成功；读取周期可配，不能写死。
            if (okAt > 0 && lastAt > okAt) {
              parts.push(`持续 ${uptime(lastAt - okAt)}`);
            } else if (okAt === 0) {
              parts.push("自启动起");
            }
          }
          if (total !== null) parts.push(`累计 ${total} 次`);
          // 新字段缺失时沿用旧口径：nft_read 用 last_at 当最近失败时间。
          const failureAt = lastFailureAt > 0 ? lastFailureAt : key === "nft_read" ? lastAt : 0;
          if (failureAt > 0) parts.push(`最近失败 ${rel(unixNow, failureAt).text}`);
          if (lastError) parts.push(`最近错误：${lastError}`);
          value = { text: parts.join(" · "), missing: false, tone: "warn" };
        } else if (okAt > 0) {
          const at = rel(unixNow, okAt).text;
          // 曾经失败过、现在恢复：说清楚总数，别让人以为一直干净。
          if (total !== null && total > 0) {
            const recent =
              lastFailureAt > 0 ? `，最近一次 ${rel(unixNow, lastFailureAt).text}` : "";
            value = {
              text: `正常 · ${at}（累计失败 ${total} 次${recent}）`,
              missing: false,
            };
          } else {
            value = { text: `正常 · ${at}`, missing: false };
          }
        } else {
          value = { text: "尚无成功记录", missing: true };
        }
        kv(grid, healthLabel(key), value);
      }
    }

    box.appendChild(grid);
  }

  /** 从 MCP 的 tools/call 响应里取出 get_status 的那段 JSON 字符串。 */
  function parseStatus(text: string): StatusPayload {
    const outer = JSON.parse(text) as { result?: { content?: Array<{ text?: unknown }> } };
    const content = outer && outer.result && outer.result.content;
    const first = content && content[0];
    const inner = first && first.text;
    if (typeof inner !== "string") throw new Error("no text content");
    const payload = JSON.parse(inner) as StatusPayload;
    if (!payload || typeof payload !== "object") throw new Error("status is not an object");
    return payload;
  }

  function post(url: string, init: RequestInit): Promise<Response> {
    return fetchImpl(url, init);
  }

  function isCurrent(state: PanelState): boolean {
    return active === state && state.seq === requestSeq;
  }

  function clearTimer(state: PanelState): void {
    if (state.timer !== null) {
      clearTimeout(state.timer);
      state.timer = null;
    }
  }

  function isInside(node: ClientEvent["target"], container: El): boolean {
    let current = (node as El | null) ?? null;
    while (current) {
      if (current === container) return true;
      current = (current.parentNode as El | null) ?? null;
    }
    return false;
  }

  function closeActive(restoreFocus: boolean): void {
    const state = active;
    if (!state) return;
    active = null;
    requestSeq += 1;
    clearTimer(state);
    if (state.abort) {
      try {
        state.abort.abort();
      } catch {
        // 不支持或已中止：忽略，迟到响应仍按 seq 丢弃。
      }
      state.abort = null;
    }
    state.row.remove();

    const trigger = state.trigger;
    const name = trigger.getAttribute("data-name") ?? "";
    trigger.textContent = "查看健康";
    trigger.setAttribute("aria-expanded", "false");
    trigger.removeAttribute("aria-controls");
    trigger.setAttribute("aria-label", name ? `查看 ${name} 的健康` : "查看健康");
    if (restoreFocus && typeof trigger.focus === "function") trigger.focus();
  }

  function showLoading(state: PanelState, text: string): void {
    state.body.textContent = "";
    const status = make("div", "note panel-status");
    status.setAttribute("role", "status");
    status.setAttribute("aria-live", "polite");
    status.setAttribute("aria-busy", "true");
    status.textContent = text;
    state.body.appendChild(status);
  }

  function load(trigger: El, owner: El, env: string, id: string, target: string): void {
    closeActive(false);
    const seq = ++requestSeq;
    const name = trigger.getAttribute("data-name") ?? "";
    const panelId = `health-panel-${env}-${id}`;
    const titleId = `health-title-${env}-${id}`;

    const row = make("li", "health-item health-row");

    const panel = make("section", "health-panel");
    panel.setAttribute("id", panelId);
    panel.setAttribute("role", "region");
    panel.setAttribute("aria-labelledby", titleId);

    const head = make("div", "panel-head");
    const heading = make("h4");
    heading.setAttribute("id", titleId);
    heading.textContent = name ? `节点健康 · ${name}` : "节点健康";
    head.appendChild(heading);
    const closeButton = make("button", "btn btn-text");
    closeButton.setAttribute("type", "button");
    closeButton.setAttribute("data-health-close", "");
    closeButton.setAttribute("aria-label", name ? `收起 ${name} 的健康信息` : "收起健康信息");
    closeButton.textContent = "收起";
    head.appendChild(closeButton);
    panel.appendChild(head);
    const body = make("div", "panel-body");
    panel.appendChild(body);
    row.appendChild(panel);
    owner.after(row);

    trigger.textContent = "收起健康";
    trigger.setAttribute("aria-expanded", "true");
    trigger.setAttribute("aria-controls", panelId);
    trigger.setAttribute("aria-label", name ? `收起 ${name} 的健康` : "收起健康");

    const controller = typeof AbortController === "function" ? new AbortController() : null;
    const state: PanelState = {
      seq,
      trigger,
      panel,
      row,
      body,
      timer: null,
      abort: controller,
    };
    active = state;
    showLoading(state, "正在签只读票…");

    const ticketInit: RequestInit = {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ env, server_id: id }),
    };
    if (controller) ticketInit.signal = controller.signal;

    const ticket = post("/ticket", ticketInit)
      .then((response) =>
        response
          .json()
          .then(
            (payload: unknown) => ({ status: response.status, ok: response.ok, body: payload }),
            () => ({ status: response.status, ok: response.ok, body: null }),
          ),
      )
      .catch(() => null);

    ticket.then((issued) => {
      if (!isCurrent(state)) return;
      if (!issued) {
        fail(body, "无法签票", "签票请求没有完成，稍后重试。");
        return;
      }
      if (!issued.ok) {
        const code =
          issued.body && typeof (issued.body as { code?: unknown }).code === "string"
            ? (issued.body as { code: string }).code
            : `HTTP ${issued.status}`;
        fail(body, "无法签票", `签票接口返回 ${code}。`);
        return;
      }
      const jwt = (issued.body as { jwt?: unknown } | null)?.jwt;
      if (typeof jwt !== "string" || !jwt) {
        fail(body, "无法签票", "签票接口没有返回票。");
        return;
      }

      showLoading(state, "正在读取节点健康…");
      let timedOut = false;
      state.timer = setTimeout(() => {
        state.timer = null;
        if (!isCurrent(state)) return;
        timedOut = true;
        if (controller) controller.abort();
      }, TIMEOUT_MS);

      const init: RequestInit = {
        method: "POST",
        headers: {
          "content-type": "application/json",
          accept: "application/json, text/event-stream",
          authorization: `Bearer ${jwt}`,
        },
        body: BODY,
      };
      if (controller) init.signal = controller.signal;

      return post(target, init)
        .then(
          (response) => {
            clearTimer(state);
            return response
              .text()
              .then(
                (text) => ({ status: response.status, body: text }),
                () => null,
              );
          },
          () => {
            clearTimer(state);
            return null;
          },
        )
        .then((reply) => {
          if (!isCurrent(state)) return;
          if (!reply) {
            failCauses(
              body,
              timedOut
                ? `请求在 ${TIMEOUT_MS / 1000} 秒内没有完成。`
                : "浏览器没有拿到响应（连接被拒绝或证书不被信任）。",
            );
            return;
          }
          if (reply.status === 401) {
            fail(body, "票被拒绝", "节点不认这张票：多半是它还没有拿到运维公钥，或票已过期。");
            return;
          }
          if (reply.status !== 200) {
            fail(body, "节点返回异常", `节点返回 HTTP ${reply.status}，稍后重试。`);
            return;
          }
          let payload: StatusPayload;
          try {
            payload = parseStatus(reply.body);
          } catch {
            fail(body, "返回格式异常", "节点回了 200，但内容不是 get_status 的结构。");
            return;
          }
          renderStatus(body, payload);
        });
    });
  }

  function copyText(button: El): void {
    const text = button.getAttribute("data-copy") ?? "";
    if (!text) return;
    const copyStatus = doc.getElementById("copy-status");
    const nav = (
      globalThis as unknown as {
        navigator?: { clipboard?: { writeText?: (value: string) => Promise<void> } };
      }
    ).navigator;
    const finish = (ok: boolean): void => {
      button.textContent = ok ? "已复制" : "复制失败";
      if (copyStatus) copyStatus.textContent = ok ? "已复制账号 ID" : "复制账号 ID 失败";
      if (button._copyTimer !== undefined) clearTimeout(button._copyTimer);
      button._copyTimer = setTimeout(() => {
        button.textContent = "复制";
        button._copyTimer = undefined;
      }, 1500);
    };
    if (nav && nav.clipboard && typeof nav.clipboard.writeText === "function") {
      nav.clipboard.writeText(text).then(
        () => finish(true),
        () => finish(false),
      );
      return;
    }
    finish(false);
  }

  // ---- 账号手风琴：单开；切换/收起时一并关闭健康面板并中止请求 ----
  function collapseExpanded(): void {
    const button = expandedButton;
    if (!button) return;
    const detailId = button.getAttribute("aria-controls") ?? "";
    const detail = detailId ? doc.getElementById(detailId) : null;
    if (detail) detail.setAttribute("hidden", "");
    button.setAttribute("aria-expanded", "false");
    const original = button.getAttribute("data-expand-label");
    button.textContent = original !== null ? original : "展开";
    expandedButton = null;
  }

  function toggleExpand(button: El): void {
    const detailId = button.getAttribute("aria-controls") ?? "";
    const detail = detailId ? doc.getElementById(detailId) : null;
    if (!detail) return;
    if (button === expandedButton) {
      closeActive(false);
      collapseExpanded();
      return;
    }
    closeActive(false);
    if (expandedButton) collapseExpanded();
    if (button.getAttribute("data-expand-label") === null) {
      button.setAttribute("data-expand-label", button.textContent);
    }
    detail.removeAttribute("hidden");
    button.setAttribute("aria-expanded", "true");
    button.textContent = "收起";
    expandedButton = button;
  }

  // ---- B4b 视图状态、同源局部刷新与 History ----
  interface QueryState {
    view: string;
    env: string;
    attention: boolean;
    q: string;
    sort: string;
    page: number;
  }

  interface LocationLike {
    pathname?: string;
    search?: string;
    href?: string;
    assign?: (url: string) => void;
  }

  interface HistoryLike {
    pushState?: (state: unknown, title: string, url?: string) => void;
    replaceState?: (state: unknown, title: string, url?: string) => void;
  }

  interface ParsedDocumentLike {
    body?: El | null;
    documentElement?: El | null;
  }

  const searchInput = doc.getElementById("filter-search") as El | null;
  const attentionToggle = doc.getElementById("filter-attention") as El | null;
  const sortSelect = doc.getElementById("filter-sort") as El | null;
  const searchClear = doc.getElementById("filter-search-clear") as El | null;
  const filterAll = doc.getElementById("filter-all") as El | null;
  const pageRoot = mainRoot || accountsRoot || doc.body || null;

  function readLocation(): LocationLike | null {
    const loc = (globalThis as unknown as { location?: LocationLike }).location;
    return loc ?? null;
  }

  function normalizeSearchValue(raw: unknown): string {
    return typeof raw === "string" ? raw.trim().slice(0, 100) : "";
  }

  function normalizePageValue(raw: unknown): number {
    if (typeof raw === "number") {
      return Number.isSafeInteger(raw) && raw >= 1 ? raw : 1;
    }
    if (typeof raw !== "string") return 1;
    const trimmed = raw.trim();
    if (!/^\d+$/.test(trimmed)) return 1;
    const value = Number(trimmed);
    return Number.isSafeInteger(value) && value >= 1 ? value : 1;
  }

  function normalizeQuery(q: QueryState): QueryState {
    const view = q.view === "paid" || q.view === "unpaid" || q.view === "cloud" ? q.view : "all";
    if (view === "cloud") {
      return { view, env: "all", attention: false, q: "", sort: "attention", page: 1 };
    }
    const env = q.env === "prod" || q.env === "dev" ? q.env : "all";
    return {
      view,
      env,
      attention: q.attention === true,
      q: normalizeSearchValue(q.q),
      sort: q.sort === "title" ? "title" : "attention",
      page: normalizePageValue(q.page),
    };
  }

  function queryFromSearch(search: string): QueryState {
    const params = new URLSearchParams(search || "");
    return normalizeQuery({
      view: params.get("view") ?? "all",
      env: params.get("env") ?? "all",
      attention: params.get("attention") === "1",
      q: params.get("q") ?? "",
      sort: params.get("sort") ?? "attention",
      page: normalizePageValue(params.get("page")),
    });
  }

  function queryFromHref(href: string): QueryState {
    const index = href.indexOf("?");
    return queryFromSearch(index >= 0 ? href.slice(index) : "");
  }

  function cloneQuery(q: QueryState): QueryState {
    return { view: q.view, env: q.env, attention: q.attention, q: q.q, sort: q.sort, page: q.page };
  }

  function buildQueryUrl(raw: QueryState): string {
    const q = normalizeQuery(raw);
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

  function readCurrentQuery(): QueryState {
    const loc = readLocation();
    return queryFromSearch(loc && typeof loc.search === "string" ? loc.search : "");
  }

  function writeHistory(mode: "push" | "replace", url: string): void {
    const history = (globalThis as unknown as { history?: HistoryLike }).history;
    if (!history) return;
    try {
      if (mode === "push" && typeof history.pushState === "function") {
        history.pushState(null, "", url);
      } else if (mode === "replace" && typeof history.replaceState === "function") {
        history.replaceState(null, "", url);
      }
    } catch {
      // 测试/沙箱环境没有可写 history：忽略，fetch 局部刷新仍可继续。
    }
  }

  function fallbackNavigate(url: string): void {
    const loc = readLocation();
    if (!loc) return;
    if (typeof loc.assign === "function") {
      try {
        loc.assign(url);
        return;
      } catch {
        // 继续尝试 href。
      }
    }
    try {
      loc.href = url;
    } catch {
      // 只读 location：无法整页回退。
    }
  }

  function childrenOf(node: El): El[] {
    const out: El[] = [];
    const children = node.children;
    for (let i = 0; i < children.length; i += 1) {
      const child = children[i] as El | undefined;
      if (child) out.push(child);
    }
    return out;
  }

  function findById(node: El | null, id: string): El | null {
    if (!node) return null;
    if (node.getAttribute("id") === id) return node;
    const children = childrenOf(node);
    for (const child of children) {
      const found = findById(child, id);
      if (found) return found;
    }
    return null;
  }

  function findAll(node: El | null, pred: (el: El) => boolean): El[] {
    const out: El[] = [];
    if (!node) return out;
    if (pred(node)) out.push(node);
    for (const child of childrenOf(node)) {
      const found = findAll(child, pred);
      for (const el of found) out.push(el);
    }
    return out;
  }

  function findAllByAttr(node: El | null, attr: string, value?: string): El[] {
    return findAll(node, (el) => {
      const actual = el.getAttribute(attr);
      return actual !== null && (value === undefined || actual === value);
    });
  }

  function findByAttr(node: El | null, attr: string, value?: string): El | null {
    return findAllByAttr(node, attr, value)[0] ?? null;
  }

  function findDescendant(node: El | null, pred: (el: El) => boolean): El | null {
    if (!node) return null;
    const children = childrenOf(node);
    for (const child of children) {
      if (pred(child)) return child;
      const nested = findDescendant(child, pred);
      if (nested) return nested;
    }
    return null;
  }

  function hasAncestorWithAttr(el: El, attr: string, stop: El | null): boolean {
    let current: El | null = el;
    while (current && current !== stop) {
      if (current.getAttribute(attr) !== null) return true;
      current = current.parentNode as El | null;
    }
    return false;
  }

  function walkUp(
    node: ClientEvent["target"],
    stop: El | null,
    hit: (el: El) => boolean,
  ): El | null {
    let current = (node as El | null) ?? null;
    while (current && current !== stop) {
      if (typeof current.getAttribute === "function" && hit(current)) return current;
      current = current.parentNode as El | null;
    }
    return null;
  }

  function syncHidden(el: El, hidden: boolean): void {
    if (hidden) el.setAttribute("hidden", "");
    else el.removeAttribute("hidden");
  }

  function syncHiddenFrom(oldEl: El, newEl: El): void {
    syncHidden(oldEl, newEl.getAttribute("hidden") !== null);
  }

  function selectedOptionValue(select: El | null): string | null {
    if (!select) return null;
    const options = findAll(select, (el) => el.tagName === "OPTION");
    let first: string | null = null;
    for (const option of options) {
      const value = option.getAttribute("value") ?? option.textContent.trim();
      if (first === null) first = value;
      if (option.getAttribute("selected") !== null) return value;
    }
    return first;
  }

  function pageFromParsed(parsedRoot: El): number {
    const current = findAll(parsedRoot, (el) => hasClass(el, "page-current"))[0] ?? null;
    if (!current) return 1;
    const match = /第\s*(\d+)\s*\/\s*(?:\d+|—)\s*页/.exec(current.textContent || "");
    if (!match) return 1;
    return normalizePageValue(match[1]);
  }

  function canonicalFromParsed(parsedRoot: El, fallback: QueryState): QueryState {
    const parsedMain = findById(parsedRoot, "main");
    const parsedSearch = findById(parsedRoot, "filter-search");
    const parsedSort = findById(parsedRoot, "filter-sort");
    return normalizeQuery({
      view: parsedMain?.getAttribute("data-view") ?? fallback.view,
      env: parsedMain?.getAttribute("data-env") ?? fallback.env,
      attention: parsedMain
        ? parsedMain.getAttribute("data-attention-filter") === "1"
        : fallback.attention,
      q: parsedSearch?.getAttribute("value") ?? fallback.q,
      sort: selectedOptionValue(parsedSort) ?? fallback.sort,
      page: pageFromParsed(parsedRoot),
    });
  }

  function parseHtmlDocument(html: string): El {
    const ParserCtor = (
      globalThis as unknown as {
        DOMParser?: new () => {
          parseFromString: (source: string, type: string) => ParsedDocumentLike;
        };
      }
    ).DOMParser;
    if (typeof ParserCtor !== "function") throw new Error("DOMParser unavailable");
    const parsed = new ParserCtor().parseFromString(html, "text/html");
    const parsedRoot = parsed.body || parsed.documentElement || (parsed as unknown as El);
    if (!parsedRoot || typeof parsedRoot.getAttribute !== "function") {
      throw new Error("parsed document missing root");
    }
    return parsedRoot;
  }

  function syncChromeFromQuery(query: QueryState, syncSearchValue: boolean): void {
    const q = normalizeQuery(query);
    if (mainRoot) {
      mainRoot.setAttribute("data-view", q.view);
      mainRoot.setAttribute("data-env", q.env);
      mainRoot.setAttribute("data-attention-filter", q.attention ? "1" : "0");
    }
    if (pageRoot) {
      const accountsPanel = findByAttr(pageRoot, "data-view-panel", "accounts");
      const cloudPanel = findByAttr(pageRoot, "data-view-panel", "cloud");
      if (accountsPanel) syncHidden(accountsPanel, q.view === "cloud");
      if (cloudPanel) syncHidden(cloudPanel, q.view !== "cloud");
    }
    const sidebarEl = doc.getElementById("sidebar");
    if (sidebarEl) {
      const links = findAllByAttr(sidebarEl, "data-view");
      for (const link of links) {
        if (link.getAttribute("data-view") === q.view) link.setAttribute("aria-current", "page");
        else link.removeAttribute("aria-current");
      }
    }
    for (const id of ["filter-all", "filter-prod", "filter-dev"]) {
      const button = doc.getElementById(id);
      if (button) {
        const active = (button.getAttribute("data-filter-env") ?? "all") === q.env;
        button.setAttribute("aria-pressed", active ? "true" : "false");
      }
    }
    if (attentionToggle) attentionToggle.checked = q.attention;
    if (sortSelect) sortSelect.value = q.sort;
    if (syncSearchValue && searchInput) searchInput.value = q.q;
  }

  function applyPage(parsedRoot: El, canonical: QueryState, syncSearchValue: boolean): void {
    const parsedMain = findById(parsedRoot, "main");
    const newAccounts = findById(parsedRoot, "accounts");
    const newEmpty = findById(parsedRoot, "filter-empty");
    const newPages = findAllByAttr(parsedRoot, PAGINATION_ATTR);
    const newTitle = findById(parsedRoot, "accounts-title");
    const newDesc = findById(parsedRoot, "accounts-desc");
    const newCount = findById(parsedRoot, "filter-count");
    const newAttention = findById(parsedRoot, "filter-attention");
    const newSort = findById(parsedRoot, "filter-sort");
    const newSearchClear = findById(parsedRoot, "filter-search-clear");
    const newSidebar = findById(parsedRoot, "sidebar");
    const newAccountsPanel = findByAttr(parsedRoot, "data-view-panel", "accounts");
    const newCloudPanel = findByAttr(parsedRoot, "data-view-panel", "cloud");
    const newCloudLib = findById(parsedRoot, "cloud-lib");
    const newCloudNote = findDescendant(newCloudPanel, (el) => hasClass(el, "cloud-note"));
    const envIds = ["filter-all", "filter-prod", "filter-dev"];
    const newEnv: Record<string, El> = {};
    for (const id of envIds) {
      const el = findById(parsedRoot, id);
      if (!el) throw new Error(`missing ${id}`);
      newEnv[id] = el;
    }
    if (
      !parsedMain ||
      !newAccounts ||
      !newEmpty ||
      newPages.length < 2 ||
      !newTitle ||
      !newDesc ||
      !newCount ||
      !newAttention ||
      !newSort ||
      !newSearchClear ||
      !newSidebar ||
      !newAccountsPanel ||
      !newCloudPanel
    ) {
      throw new Error("incomplete page fragment");
    }
    if (childrenOf(newCloudPanel).length > 0 && (!newCloudLib || !newCloudNote)) {
      throw new Error("incomplete cloud panel");
    }

    const oldAccounts = doc.getElementById("accounts");
    const oldEmpty = doc.getElementById("filter-empty");
    const oldTitle = doc.getElementById("accounts-title");
    const oldDesc = doc.getElementById("accounts-desc");
    const oldCount = doc.getElementById("filter-count");
    const oldSearchClear = doc.getElementById("filter-search-clear");
    const oldSidebar = doc.getElementById("sidebar");
    const oldAccountsPanel = pageRoot ? findByAttr(pageRoot, "data-view-panel", "accounts") : null;
    const oldCloudPanel = pageRoot ? findByAttr(pageRoot, "data-view-panel", "cloud") : null;
    const oldCloudLib = doc.getElementById("cloud-lib");
    const oldCloudNote = oldCloudPanel
      ? findDescendant(oldCloudPanel, (el) => hasClass(el, "cloud-note"))
      : null;
    const oldPages = pageRoot ? findAllByAttr(pageRoot, PAGINATION_ATTR) : [];
    if (
      !oldAccounts ||
      !oldEmpty ||
      oldPages.length < 2 ||
      !oldTitle ||
      !oldDesc ||
      !oldCount ||
      !oldSearchClear ||
      !oldSidebar ||
      !oldAccountsPanel ||
      !oldCloudPanel
    ) {
      throw new Error("page targets missing");
    }
    if (newCloudLib && !oldCloudLib) throw new Error("cloud library target missing");
    if (newCloudNote && !oldCloudNote) throw new Error("cloud note target missing");

    oldAccounts.innerHTML = newAccounts.innerHTML;
    syncHiddenFrom(oldEmpty, newEmpty);
    oldEmpty.innerHTML = newEmpty.innerHTML;
    for (let i = 0; i < 2; i += 1) {
      syncHiddenFrom(oldPages[i], newPages[i]);
      oldPages[i].innerHTML = newPages[i].innerHTML;
    }
    oldTitle.textContent = newTitle.textContent;
    oldDesc.textContent = newDesc.textContent;
    oldCount.textContent = newCount.textContent;

    for (const id of envIds) {
      const oldButton = doc.getElementById(id);
      if (!oldButton) continue;
      const pressed = newEnv[id].getAttribute("aria-pressed") ?? "false";
      oldButton.setAttribute("aria-pressed", pressed);
      const oldSeg = findDescendant(oldButton, (el) => hasClass(el, "seg-count"));
      const newSeg = findDescendant(newEnv[id], (el) => hasClass(el, "seg-count"));
      if (oldSeg && newSeg) oldSeg.textContent = newSeg.textContent;
    }

    if (attentionToggle) attentionToggle.checked = newAttention.getAttribute("checked") !== null;
    if (sortSelect) {
      const sortValue = selectedOptionValue(newSort);
      if (sortValue) sortSelect.value = sortValue;
    }
    syncHiddenFrom(oldSearchClear, newSearchClear);

    const oldNavLinks = findAllByAttr(oldSidebar, "data-view");
    const newNavLinks = findAllByAttr(newSidebar, "data-view");
    for (const oldLink of oldNavLinks) {
      const view = oldLink.getAttribute("data-view") ?? "";
      const newLink = newNavLinks.find((el) => el.getAttribute("data-view") === view) ?? null;
      if (!newLink) continue;
      const current = newLink.getAttribute("aria-current");
      if (current !== null) oldLink.setAttribute("aria-current", current);
      else oldLink.removeAttribute("aria-current");
      const oldCountEl = findDescendant(oldLink, (el) => el.getAttribute("data-nav-count") !== null);
      const newCountEl = findDescendant(newLink, (el) => el.getAttribute("data-nav-count") !== null);
      if (oldCountEl && newCountEl) oldCountEl.textContent = newCountEl.textContent;
    }

    syncHiddenFrom(oldAccountsPanel, newAccountsPanel);
    syncHiddenFrom(oldCloudPanel, newCloudPanel);
    if (newCloudLib && oldCloudLib) {
      oldCloudLib.textContent = newCloudLib.textContent;
      const total = newCloudLib.getAttribute("data-total");
      if (total === null) oldCloudLib.removeAttribute("data-total");
      else oldCloudLib.setAttribute("data-total", total);
    }
    if (newCloudNote && oldCloudNote) oldCloudNote.textContent = newCloudNote.textContent;
    if (mainRoot) {
      const view = parsedMain.getAttribute("data-view");
      const env = parsedMain.getAttribute("data-env");
      const attention = parsedMain.getAttribute("data-attention-filter");
      if (view !== null) mainRoot.setAttribute("data-view", view);
      if (env !== null) mainRoot.setAttribute("data-env", env);
      if (attention !== null) mainRoot.setAttribute("data-attention-filter", attention);
    }
    if (syncSearchValue && searchInput) searchInput.value = canonical.q;
  }

  let currentState: QueryState = readCurrentQuery();
  let searchTimer: ReturnType<typeof setTimeout> | null = null;
  let navAbort: AbortController | null = null;
  let navSeq = 0;

  function cancelSearchTimer(): void {
    if (searchTimer !== null) {
      clearTimeout(searchTimer);
      searchTimer = null;
    }
  }

  function queryFromControls(): QueryState {
    const q = cloneQuery(currentState);
    if (searchInput && typeof searchInput.value === "string") {
      q.q = normalizeSearchValue(searchInput.value);
    }
    return normalizeQuery(q);
  }

  function scrollPageTop(): void {
    const win = globalThis as unknown as { scrollTo?: (x: number, y: number) => void };
    if (typeof win.scrollTo === "function") {
      try {
        win.scrollTo(0, 0);
      } catch {
        // 滚动失败不影响页面更新。
      }
    }
  }

  interface NavigateOptions {
    history: "push" | "replace" | "none";
    syncSearchInput?: boolean;
    scrollTop?: boolean;
    focus?: El | null;
    /** 仅在局部刷新成功应用后聚焦（分页用）；失败回退整页导航时不聚焦。 */
    focusAfter?: El | null;
  }

  function navigateToQuery(rawQuery: QueryState, options: NavigateOptions): void {
    const query = normalizeQuery(rawQuery);
    cancelSearchTimer();
    const seq = ++navSeq;
    if (navAbort) {
      try {
        navAbort.abort();
      } catch {
        // 已中止或不支持：忽略。
      }
      navAbort = null;
    }
    closeActive(false);
    collapseExpanded();
    const url = buildQueryUrl(query);
    if (options.history === "push") writeHistory("push", url);
    else if (options.history === "replace") writeHistory("replace", url);
    currentState = query;
    const syncSearch = options.syncSearchInput === true || query.view === "cloud";
    syncChromeFromQuery(query, syncSearch);
    if (options.focus && typeof options.focus.focus === "function") options.focus.focus();

    // 云上对账面板只在页面内显隐，DOM/核对结果原样保留，切过去不拉账号页。
    if (query.view === "cloud") return;

    const ParserCtor = (
      globalThis as unknown as { DOMParser?: unknown }
    ).DOMParser;
    if (typeof ParserCtor !== "function") {
      fallbackNavigate(url);
      return;
    }

    const controller = typeof AbortController === "function" ? new AbortController() : null;
    navAbort = controller;
    const init: RequestInit = { method: "GET", headers: { accept: "text/html" } };
    if (controller) init.signal = controller.signal;

    let request: Promise<Response>;
    try {
      request = Promise.resolve(fetchImpl(url, init));
    } catch {
      request = Promise.reject(new Error("fetch failed"));
    }

    request
      .then((response) => {
        if (seq !== navSeq) return null;
        const status = typeof response.status === "number" ? response.status : 200;
        if (!response || status < 200 || status >= 300) return null;
        return response.text().then(
          (text) => ({ text }),
          () => null,
        );
      })
      .then(
        (result) => {
          if (seq !== navSeq) return;
          if (!result) {
            fallbackNavigate(url);
            return;
          }
          let parsedRoot: El;
          let canonical: QueryState;
          try {
            parsedRoot = parseHtmlDocument(result.text);
            canonical = canonicalFromParsed(parsedRoot, query);
          } catch {
            fallbackNavigate(url);
            return;
          }
          try {
            closeActive(false);
            collapseExpanded();
            const shouldSyncSearch = syncSearch || canonical.view === "cloud";
            applyPage(parsedRoot, canonical, shouldSyncSearch);
            currentState = canonical;
            syncChromeFromQuery(canonical, shouldSyncSearch);
            const canonicalUrl = buildQueryUrl(canonical);
            const loc = readLocation();
            const pathname = loc && typeof loc.pathname === "string" && loc.pathname ? loc.pathname : "/";
            const currentUrl = pathname + (loc && typeof loc.search === "string" ? loc.search : "");
            if (canonicalUrl !== currentUrl) writeHistory("replace", canonicalUrl);
            if (options.scrollTop) scrollPageTop();
            if (options.focusAfter && typeof options.focusAfter.focus === "function") {
              options.focusAfter.focus();
            }
            navAbort = null;
          } catch {
            fallbackNavigate(url);
          }
        },
        () => {
          if (seq !== navSeq) return;
          fallbackNavigate(url);
        },
      );
  }

  function scheduleSearch(): void {
    cancelSearchTimer();
    searchTimer = setTimeout(() => {
      searchTimer = null;
      const q = queryFromControls();
      q.page = 1;
      const normalized = normalizeQuery(q);
      if (normalized.q === currentState.q && currentState.page === 1) return;
      navigateToQuery(normalized, { history: "replace" });
    }, 250);
  }

  function submitSearch(): void {
    cancelSearchTimer();
    const q = queryFromControls();
    q.page = 1;
    navigateToQuery(q, { history: "replace" });
  }

  function clearSearchAndNavigate(): void {
    cancelSearchTimer();
    if (searchInput) searchInput.value = "";
    const q = cloneQuery(currentState);
    q.q = "";
    q.page = 1;
    navigateToQuery(q, { history: "replace", syncSearchInput: true, focus: searchInput });
  }

  function clearFiltersAndNavigate(): void {
    cancelSearchTimer();
    if (searchInput) searchInput.value = "";
    if (attentionToggle) attentionToggle.checked = false;
    const q = cloneQuery(currentState);
    q.env = "all";
    q.attention = false;
    q.q = "";
    q.page = 1;
    navigateToQuery(q, { history: "replace", syncSearchInput: true, focus: filterAll });
  }

  if (searchInput) {
    searchInput.addEventListener("input", () => {
      scheduleSearch();
    });
    searchInput.addEventListener("keydown", (event) => {
      if (event.key !== "Enter") return;
      if (typeof event.preventDefault === "function") event.preventDefault();
      if (typeof event.stopPropagation === "function") event.stopPropagation();
      submitSearch();
    });
    const searchForm = walk(searchInput, (el) => el.tagName === "FORM");
    if (searchForm) {
      searchForm.addEventListener("submit", (event) => {
        if (typeof event.preventDefault === "function") event.preventDefault();
        submitSearch();
      });
    }
  }

  if (attentionToggle) {
    attentionToggle.addEventListener("change", () => {
      const q = queryFromControls();
      q.attention = attentionToggle.checked === true;
      q.page = 1;
      navigateToQuery(q, { history: "replace" });
    });
  }

  if (sortSelect) {
    sortSelect.addEventListener("change", () => {
      const q = queryFromControls();
      q.sort = sortSelect.value === "title" ? "title" : "attention";
      q.page = 1;
      navigateToQuery(q, { history: "push" });
    });
  }

  for (const id of ["filter-all", "filter-prod", "filter-dev"]) {
    const button = doc.getElementById(id) as El | null;
    if (!button) continue;
    button.addEventListener("click", () => {
      const q = queryFromControls();
      const value = button.getAttribute("data-filter-env") ?? "all";
      q.env = value === "prod" || value === "dev" ? value : "all";
      q.page = 1;
      navigateToQuery(q, { history: "push" });
    });
  }

  function isPlainLeftClick(event: ClientEvent): boolean {
    if (event.defaultPrevented === true) return false;
    if (typeof event.button === "number" && event.button !== 0) return false;
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return false;
    return true;
  }

  // ---- 窄屏抽屉：焦点陷阱、Esc/遮罩关闭、滚动锁与主内容 aria-hidden ----
  const navToggle = doc.getElementById("nav-toggle") as El | null;
  const sidebar = doc.getElementById("sidebar") as El | null;
  const backdrop = doc.getElementById("backdrop") as El | null;
  const sidebarClose = doc.getElementById("sidebar-close") as El | null;
  let drawerOpen = false;
  let bodyOverflow: string | null = null;

  function isWideViewport(): boolean {
    const width = (globalThis as unknown as { innerWidth?: unknown }).innerWidth;
    return typeof width === "number" && width >= 1280;
  }

  function setScrollLock(locked: boolean): void {
    const body = doc.body;
    if (!body || !body.style) return;
    if (locked) {
      if (bodyOverflow === null) bodyOverflow = body.style.overflow;
      body.style.overflow = "hidden";
    } else if (bodyOverflow !== null) {
      body.style.overflow = bodyOverflow;
      bodyOverflow = null;
    }
  }

  function focusablesInSidebar(): El[] {
    const out: El[] = [];
    if (!sidebar) return out;
    const visit = (node: El): void => {
      for (const child of childrenOf(node)) {
        if (child.getAttribute("hidden") !== null) continue;
        if (child.getAttribute("aria-hidden") === "true") continue;
        const tag = child.tagName;
        const tabIndex = child.getAttribute("tabindex");
        const focusable =
          tag === "A" ||
          tag === "BUTTON" ||
          tag === "INPUT" ||
          tag === "SELECT" ||
          tag === "TEXTAREA" ||
          (tabIndex !== null && Number(tabIndex) >= 0);
        if (focusable && !child.disabled && tabIndex !== "-1") out.push(child);
        visit(child);
      }
    };
    visit(sidebar);
    return out;
  }

  function openDrawer(): void {
    if (drawerOpen || isWideViewport()) return;
    if (!navToggle || !sidebar || !backdrop || !sidebarClose) return;
    drawerOpen = true;
    addClass(sidebar, "open");
    addClass(backdrop, "open");
    navToggle.setAttribute("aria-expanded", "true");
    navToggle.setAttribute("aria-label", "关闭导航");
    if (mainRoot) mainRoot.setAttribute("aria-hidden", "true");
    setScrollLock(true);
    if (typeof sidebarClose.focus === "function") sidebarClose.focus();
  }

  function closeDrawer(restoreFocus: boolean): void {
    if (!drawerOpen) return;
    drawerOpen = false;
    if (sidebar) removeClass(sidebar, "open");
    if (backdrop) removeClass(backdrop, "open");
    if (navToggle) {
      navToggle.setAttribute("aria-expanded", "false");
      navToggle.setAttribute("aria-label", "打开导航");
    }
    if (mainRoot) mainRoot.removeAttribute("aria-hidden");
    setScrollLock(false);
    if (restoreFocus && navToggle && typeof navToggle.focus === "function") navToggle.focus();
  }

  function handleViewLink(link: El, event: ClientEvent): boolean {
    if (!isPlainLeftClick(event)) return false;
    const rawView = link.getAttribute("data-view") ?? "all";
    const view = rawView === "paid" || rawView === "unpaid" || rawView === "cloud" ? rawView : "all";
    let q: QueryState;
    if (view === "cloud") {
      q = { view: "cloud", env: "all", attention: false, q: "", sort: "attention", page: 1 };
    } else {
      q = queryFromControls();
      q.view = view;
      q.page = 1;
    }
    const wasDrawerOpen = drawerOpen;
    if (wasDrawerOpen) closeDrawer(false);
    if (typeof event.preventDefault === "function") event.preventDefault();
    navigateToQuery(q, {
      history: "push",
      syncSearchInput: true,
      focus: wasDrawerOpen ? mainRoot : null,
    });
    return true;
  }

  if (sidebar) {
    sidebar.addEventListener("click", (event) => {
      const link = walkUp(
        event.target,
        sidebar,
        (el) => el.tagName === "A" && el.getAttribute("data-view") !== null,
      );
      if (!link) return;
      handleViewLink(link, event);
    });
  }

  if (navToggle && sidebar && backdrop && sidebarClose) {
    navToggle.addEventListener("click", () => {
      if (drawerOpen) closeDrawer(true);
      else openDrawer();
    });
    sidebarClose.addEventListener("click", () => closeDrawer(true));
    backdrop.addEventListener("click", () => closeDrawer(true));
    sidebar.addEventListener("keydown", (event) => {
      if (!drawerOpen) return;
      if (isWideViewport()) {
        closeDrawer(false);
        return;
      }
      if (event.key === "Escape") {
        if (typeof event.preventDefault === "function") event.preventDefault();
        if (typeof event.stopPropagation === "function") event.stopPropagation();
        closeDrawer(true);
        return;
      }
      if (event.key !== "Tab") return;
      const focusables = focusablesInSidebar();
      if (focusables.length === 0) return;
      let index = -1;
      let current = (event.target as El | null) ?? null;
      while (current) {
        const found = focusables.indexOf(current);
        if (found >= 0) {
          index = found;
          break;
        }
        if (current === sidebar) break;
        current = (current.parentNode as El | null) ?? null;
      }
      const shift = event.shiftKey === true;
      if (index === -1) {
        if (typeof event.preventDefault === "function") event.preventDefault();
        (shift ? focusables[focusables.length - 1] : focusables[0]).focus();
        return;
      }
      if (!shift && index === focusables.length - 1) {
        if (typeof event.preventDefault === "function") event.preventDefault();
        focusables[0].focus();
      } else if (shift && index === 0) {
        if (typeof event.preventDefault === "function") event.preventDefault();
        focusables[focusables.length - 1].focus();
      }
    });
  }

  if (root) {
    root.addEventListener("click", (event) => {
      const viewLink = walk(
        event.target,
        (el) => el.tagName === "A" && el.getAttribute("data-view") !== null,
      );
      if (viewLink) {
        handleViewLink(viewLink, event);
        return;
      }

      const paginationLink = walk(
        event.target,
        (el) =>
          el.tagName === "A" &&
          el.getAttribute("href") !== null &&
          hasAncestorWithAttr(el, PAGINATION_ATTR, root),
      );
      if (paginationLink) {
        if (isPlainLeftClick(event)) {
          const href = paginationLink.getAttribute("href") ?? "";
          if (href) {
            if (typeof event.preventDefault === "function") event.preventDefault();
            navigateToQuery(queryFromHref(href), {
              history: "push",
              scrollTop: true,
              focusAfter: doc.getElementById("accounts-title"),
            });
          }
        }
        return;
      }

      const searchClearButton = walk(
        event.target,
        (el) => el.getAttribute("data-search-clear") !== null,
      );
      if (searchClearButton) {
        clearSearchAndNavigate();
        return;
      }

      const clearFiltersButton = walk(
        event.target,
        (el) => el.getAttribute("id") === "filter-clear",
      );
      if (clearFiltersButton) {
        clearFiltersAndNavigate();
        return;
      }

      const copyButton = walk(event.target, (el) => el.getAttribute("data-copy") !== null);
      if (copyButton) {
        copyText(copyButton);
        return;
      }

      const closeButton = walk(event.target, (el) => el.getAttribute("data-health-close") !== null);
      if (closeButton) {
        if (active && isInside(closeButton, active.panel)) closeActive(true);
        return;
      }

      const expandButton = walk(event.target, (el) => el.getAttribute("data-expand") !== null);
      if (expandButton) {
        toggleExpand(expandButton);
        return;
      }

      const button = walk(event.target, (el) => el.getAttribute("data-health") !== null);
      if (!button || button.disabled) return;
      if (active && active.trigger === button) {
        closeActive(false);
        return;
      }
      const owner = walk(
        button,
        (el) => el.tagName === "LI" && hasClass(el, "node-item"),
      );
      if (!owner) return;

      const env = button.getAttribute("data-env") ?? "";
      const id = button.getAttribute("data-server") ?? "";
      const target = button.getAttribute("data-url") ?? "";
      if (!env || !id || !target) return;
      load(button, owner, env, id, target);
    });

    root.addEventListener("keydown", (event) => {
      if (event.key !== "Escape" || !active) return;
      const target = event.target;
      if (!target) return;
      if (target !== active.trigger && !isInside(target, active.panel)) return;
      if (typeof event.preventDefault === "function") event.preventDefault();
      if (typeof event.stopPropagation === "function") event.stopPropagation();
      closeActive(true);
    });
  }

  const win = globalThis as unknown as {
    addEventListener?: (type: string, listener: () => void) => void;
  };
  if (win && typeof win.addEventListener === "function") {
    win.addEventListener("pagehide", () => {
      cancelSearchTimer();
      navSeq += 1;
      if (navAbort) {
        try {
          navAbort.abort();
        } catch {
          // 忽略中止异常。
        }
        navAbort = null;
      }
      closeActive(false);
      closeDrawer(false);
    });
    win.addEventListener("resize", () => {
      if (drawerOpen && isWideViewport()) closeDrawer(false);
    });
    win.addEventListener("popstate", () => {
      navigateToQuery(readCurrentQuery(), { history: "none", syncSearchInput: true });
    });
  }

  // ---- 云上对账：库内台数常驻，核对按钮点了才调 DO ----
  const cloudCheck = doc.getElementById("cloud-check");
  const cloudStatus = doc.getElementById("cloud-status");
  const cloudDiff = doc.getElementById("cloud-diff");
  const cloudList = doc.getElementById("cloud-list");
  const cloudLib = doc.getElementById("cloud-lib");
  if (!cloudCheck || !cloudStatus || !cloudDiff || !cloudList || !cloudLib) return;

  // 别名：TS 的窄化不会带进下面声明的函数里。
  const statusLink: ClientElement = cloudStatus;
  const diffButton: ClientElement = cloudDiff;
  const listBox: ClientElement = cloudList;
  const libNode: ClientElement = cloudLib;

  function readLibraryTotal(): number | null {
    const raw = libNode.getAttribute("data-total");
    if (raw === null || raw.trim() === "") return null;
    const parsed = Number(raw);
    return Number.isFinite(parsed) && parsed >= 0 ? parsed : null;
  }

  function say(text: string, cls: string): void {
    statusLink.textContent = text;
    statusLink.className = cls ? `cloud-status ${cls}` : "cloud-status";
  }

  function showDiff(show: boolean): void {
    if (show) diffButton.removeAttribute("hidden");
    else diffButton.setAttribute("hidden", "");
  }

  function cloudError(code: string): string {
    if (code === "timeout") return "连接云上接口超时，稍后重试";
    if (code === "bad_response") return "云上接口返回格式异常";
    if (code === "not_configured") return "未配置 DO 只读密钥";
    if (code === "db_unavailable") return "读取库内节点失败，稍后重试";
    return "云上接口返回错误，稍后重试";
  }

  function cloudGet(path: string): Promise<{ status: number; body: unknown } | null> {
    return fetchImpl(path, { method: "GET" }).then(
      (response) =>
        response.json().then(
          (body: unknown) => ({ status: response.status, body }),
          () => ({ status: response.status, body: null }),
        ),
      () => null,
    );
  }

  function replyCode(status: number, body: unknown): string {
    const code = body && typeof (body as { code?: unknown }).code === "string"
      ? (body as { code: string }).code
      : "";
    return code || `HTTP ${status}`;
  }

  function textOf(value: unknown): string {
    return typeof value === "string" ? value : "";
  }

  function orphanLine(entry: Record<string, unknown>): string {
    const created = textOf(entry.created_at);
    return [
      textOf(entry.server_id) || textOf(entry.provider_id) || "—",
      textOf(entry.ip) || "—",
      `账号 ${textOf(entry.account_id) || "—"}`,
      textOf(entry.env) || "—",
      `创建于 ${created.length >= 10 ? created.slice(0, 10) : "—"}`,
    ].join(" · ");
  }

  cloudCheck.addEventListener("click", () => {
    if (cloudCheck.disabled) return;
    cloudCheck.disabled = true;
    say("核对中…", "dim");
    cloudGet("/cloud/count").then((reply) => {
      if (!reply) {
        say("云上接口没有响应，稍后重试", "dangertext");
        cloudCheck.disabled = false;
        return;
      }
      const body = reply.body as { total?: unknown } | null;
      if (reply.status !== 200 || !body || typeof body.total !== "number") {
        const code = replyCode(reply.status, reply.body);
        say(cloudError(code), "dangertext");
        // 没配密钥时再点也没用，按钮保持禁用。
        if (code !== "not_configured") cloudCheck.disabled = false;
        return;
      }
      const libraryTotal = readLibraryTotal();
      if (libraryTotal === null) {
        say(`云上 ${body.total} 台 · 库内未知`, "warntext");
      } else {
        const same = body.total === libraryTotal;
        say(`云上 ${body.total} 台 · 库内 ${libraryTotal} 台`, same ? "dim" : "warntext");
      }
      // 库内台数是页面渲染那一刻的快照：数量相等也可能两边各有一台异常，
      // 所以只要核对成功就给「找差异」。
      showDiff(true);
      cloudCheck.disabled = false;
    });
  });

  cloudDiff.addEventListener("click", () => {
    if (cloudDiff.disabled) return;
    cloudDiff.disabled = true;
    say("正在拉取云上列表…", "dim");
    cloudGet("/cloud/diff").then((reply) => {
      if (!reply) {
        say("云上接口没有响应，稍后重试", "dangertext");
        cloudDiff.disabled = false;
        return;
      }
      const body = reply.body as { orphans?: unknown; truncated?: unknown } | null;
      if (reply.status !== 200 || !body || !Array.isArray(body.orphans)) {
        const code = replyCode(reply.status, reply.body);
        say(cloudError(code), "dangertext");
        if (code !== "not_configured") cloudDiff.disabled = false;
        return;
      }
      const truncated = body.truncated === true;
      const incomplete = "云上机器超过已读取范围，结果可能不全，请重试或调大上限";
      const orphans = body.orphans as Array<Record<string, unknown>>;
      listBox.textContent = "";
      if (orphans.length === 0) {
        listBox.setAttribute("hidden", "");
        say(
          truncated ? incomplete : "未找到差异，可能是有机器正在销毁，稍后重试",
          "warntext",
        );
        cloudDiff.disabled = false;
        return;
      }
      for (const entry of orphans) {
        const line = make("div", "mono");
        line.textContent = orphanLine(entry ?? {});
        listBox.appendChild(line);
      }
      listBox.removeAttribute("hidden");
      say(truncated ? incomplete : `云上多出 ${orphans.length} 台`, "warntext");
      cloudDiff.disabled = false;
    });
  });
}
