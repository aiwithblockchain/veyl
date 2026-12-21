/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { emptyRuntimeView, getAgentBridge } from "./agent";
import type { LlmProvider, NodeRefreshReport } from "./agent/bridge";
import { AGENT_EVENTS, CONTRACT_VERSION } from "./agent/protocol";
import type {
  AgentEvent,
  ConfigDetail,
  ConfigSummary,
  NodeRefreshClassResult,
  NodeRefreshSource,
  NodeRefreshState,
  NodeSummary,
} from "./agent/protocol";

const CONFIG_ID = "cfg_proxy_ask";

const DETAIL: ConfigDetail = {
  config_id: CONFIG_ID,
  name: "浏览器",
  connect_mode: "system_proxy",
  routing_mode: "proxy_selected",
  node_count: 1,
  listen_port: null,
  is_active: true,
  current_node_id: "node_1",
  created_at: 0,
  updated_at: 0,
  last_used_at: null,
  nodes: [
    {
      node_id: "node_1",
      name: "东京 01",
      server: "203.0.113.1",
      port: 8388,
      method: "aes-128-gcm",
      protocol: "shadowsocks",
      source: "seed",
      created_at: 0,
    },
  ],
  dns: { mode: "auto", local: [], remote: [] },
  tun_excludes: [],
  layout: null,
  layout_revision: null,
};

const SUMMARY: ConfigSummary = {
  config_id: DETAIL.config_id,
  name: DETAIL.name,
  connect_mode: DETAIL.connect_mode,
  routing_mode: DETAIL.routing_mode,
  node_count: DETAIL.node_count,
  listen_port: DETAIL.listen_port,
  is_active: true,
  current_node_id: DETAIL.current_node_id,
  created_at: 0,
  updated_at: 0,
  last_used_at: null,
};

const bridge = getAgentBridge();
const modeDescriptor = Object.getOwnPropertyDescriptor(bridge, "mode");
const widthDescriptor = Object.getOwnPropertyDescriptor(window, "innerWidth");

const NODE2: NodeSummary = {
  node_id: "node_2",
  name: "大阪 02",
  server: "203.0.113.2",
  port: 8389,
  method: "aes-128-gcm",
  protocol: "shadowsocks",
  source: "manual",
  created_at: 0,
};

let providers: LlmProvider[] = [];

function providerList(): LlmProvider[] {
  return [
    {
      providerId: "deepseek",
      name: "DeepSeek",
      protocol: "openai",
      baseUrl: "https://api.deepseek.com",
      model: "deepseek-chat",
      hasKey: true,
      isActive: true,
      isBuiltin: true,
    },
    {
      providerId: "openai",
      name: "OpenAI",
      protocol: "openai",
      baseUrl: "https://api.openai.com",
      model: "gpt-4o-mini",
      hasKey: true,
      isActive: false,
      isBuiltin: false,
    },
  ];
}

function emit(event: AgentEvent) {
  (bridge as unknown as { emit(event: AgentEvent): void }).emit(event);
}

beforeEach(() => {
  Object.defineProperty(bridge, "mode", { value: "tauri", configurable: true });
  // 宽屏才默认展开右栏，服务名才在 DOM 里。
  Object.defineProperty(window, "innerWidth", { value: 1440, configurable: true });
  providers = providerList();
  vi.spyOn(bridge, "configList").mockResolvedValue({
    configs: [SUMMARY],
    active_config_id: CONFIG_ID,
  });
  vi.spyOn(bridge, "configDetail").mockResolvedValue(DETAIL);
  vi.spyOn(bridge, "getRuntimeSnapshot").mockResolvedValue(null);
  vi.spyOn(bridge, "getDeepSeekKey").mockResolvedValue({
    masked: "sk-****abcd",
    verified: true,
    validation: "ok",
  });
  vi.spyOn(bridge, "llmProviderList").mockImplementation(async () => ({
    providers,
    activeProviderId: providers.find((item) => item.isActive)?.providerId ?? null,
  }));
  vi.spyOn(bridge, "llmProviderActivate").mockImplementation(async (providerId: string) => {
    providers = providers.map((item) => ({
      ...item,
      isActive: item.providerId === providerId,
    }));
  });
  vi.spyOn(bridge, "sendMessage").mockResolvedValue({ requestId: "req_1" });
});

afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.restoreAllMocks();
  if (modeDescriptor) Object.defineProperty(bridge, "mode", modeDescriptor);
  if (widthDescriptor) {
    Object.defineProperty(window, "innerWidth", widthDescriptor);
  } else {
    Object.defineProperty(window, "innerWidth", { value: 1024, configurable: true });
  }
});

describe("设置 → 咨询 AI", () => {
  it("咨询时不关设置，助手并排；关闭后重开回到连接 tab", async () => {
    const { container } = render(<App />);
    await waitFor(() => expect(bridge.llmProviderList).toHaveBeenCalled());
    await act(async () => {});

    fireEvent.click(await screen.findByRole("button", { name: "设置" }));
    fireEvent.click(await screen.findByRole("tab", { name: "连接" }));
    expect(await screen.findByText("接管方式")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "咨询 AI" }));
    expect(screen.getByRole("dialog", { name: "设置" })).toBeTruthy();
    await waitFor(() =>
      expect(container.querySelector(".settings-assistant")).toBeTruthy(),
    );
    expect(container.querySelector(".assistant-slot")).toBeNull();
    expect(container.querySelector(".assistant-overlay")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "咨询 AI" }));
    await waitFor(() =>
      expect(container.querySelector(".settings-assistant")).toBeNull(),
    );

    fireEvent.click(screen.getByRole("button", { name: "关闭设置" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: "设置" })).toBeNull(),
    );

    fireEvent.click(await screen.findByRole("button", { name: "设置" }));
    expect(await screen.findByText("接管方式")).toBeTruthy();
    expect(
      screen.getByRole("tab", { name: "连接" }).getAttribute("aria-selected"),
    ).toBe("true");
  }, 15_000);

  it("咨询开场带上当前分区与这一区的事实", async () => {
    render(<App />);
    await waitFor(() => expect(bridge.llmProviderList).toHaveBeenCalled());
    await act(async () => {});

    fireEvent.click(await screen.findByRole("button", { name: "设置" }));
    fireEvent.click(await screen.findByRole("tab", { name: "连接" }));
    await screen.findByText("接管方式");

    fireEvent.click(screen.getByRole("button", { name: "咨询 AI" }));

    await waitFor(() => expect(bridge.sendMessage).toHaveBeenCalled());
    // 只发一条：咨询开场不会重复发。
    await waitFor(() => expect(bridge.sendMessage).toHaveBeenCalledTimes(1));
    const call = (bridge.sendMessage as unknown as ReturnType<typeof vi.fn>)
      .mock.calls[0];
    expect(call[1]).toContain("我在 Veyl 的设置页，当前在「连接」分区");
    expect(call[1]).toContain("本地代理端口：");
    // 不再反问模块。
    expect(call[1]).not.toContain("想咨询哪个模块");
  }, 15_000);

  it("咨询开关来回切两次，输入框里的草稿还在", async () => {
    const { container } = render(<App />);
    await waitFor(() => expect(bridge.llmProviderList).toHaveBeenCalled());
    await act(async () => {});

    fireEvent.click(await screen.findByRole("button", { name: "设置" }));
    const consult = await screen.findByRole("button", { name: "咨询 AI" });
    const textarea = () =>
      container.querySelector<HTMLTextAreaElement>(".settings-assistant textarea");

    fireEvent.click(consult);
    await waitFor(() => expect(textarea()).toBeTruthy());
    fireEvent.change(textarea()!, { target: { value: "草稿还在吗" } });
    expect(textarea()!.value).toBe("草稿还在吗");

    for (let round = 0; round < 2; round += 1) {
      fireEvent.click(consult);
      await waitFor(() =>
        expect(container.querySelector(".settings-assistant")).toBeNull(),
      );
      fireEvent.click(consult);
      await waitFor(() => expect(textarea()).toBeTruthy());
      expect(textarea()!.value).toBe("草稿还在吗");
    }
  }, 15_000);

  it("关闭设置后右栏服务名立即刷新", async () => {
    render(<App />);
    await waitFor(() =>
      expect(document.querySelector(".ai-panel__model")?.textContent).toBe("DeepSeek"),
    );

    fireEvent.click(screen.getByRole("button", { name: "设置" }));
    fireEvent.click(await screen.findByRole("button", { name: "使用这个服务" }));
    await waitFor(() =>
      expect(bridge.llmProviderActivate).toHaveBeenCalledWith("openai"),
    );

    fireEvent.click(await screen.findByRole("button", { name: "关闭设置" }));

    await waitFor(() =>
      expect(document.querySelector(".ai-panel__model")?.textContent).toBe("OpenAI"),
    );
  }, 15_000);

  it("设置保持打开期间，激活服务商后右栏 AI 就绪态立即刷新", async () => {
    localStorage.setItem("veyl.onboarding.skipped", "1");
    providers = providerList().map((provider) =>
      provider.providerId === "deepseek"
        ? { ...provider, hasKey: false }
        : { ...provider, hasKey: true, isActive: false },
    );
    render(<App />);
    await waitFor(() =>
      expect(document.querySelector(".ai-panel__model")?.textContent).toBe("未连接 AI"),
    );

    fireEvent.click(screen.getByRole("button", { name: "设置" }));
    const dialog = await screen.findByRole("dialog", { name: "设置" });
    const activate = await within(dialog).findByRole("button", { name: "使用这个服务" });
    expect((activate as HTMLButtonElement).disabled).toBe(false);

    fireEvent.click(activate);
    await waitFor(() =>
      expect(bridge.llmProviderActivate).toHaveBeenCalledWith("openai"),
    );

    await waitFor(() =>
      expect(document.querySelector(".ai-panel__model")?.textContent).toBe("OpenAI"),
    );
    expect(screen.getByRole("dialog", { name: "设置" })).toBeTruthy();
    expect(screen.queryByText("未连接 AI")).toBeNull();
  }, 15_000);

  it("窄屏设置打开时自动展开助手，焦点仍留在设置弹层", async () => {
    Object.defineProperty(window, "innerWidth", { value: 1024, configurable: true });
    localStorage.setItem("veyl.onboarding.skipped", "1");
    providers = providerList().map((provider) =>
      provider.providerId === "deepseek"
        ? { ...provider, hasKey: false }
        : { ...provider, hasKey: true, isActive: false },
    );
    render(<App />);
    await waitFor(() =>
      expect(document.querySelector(".app")).not.toBeNull(),
    );
    expect(document.querySelector(".assistant-overlay")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "设置" }));
    const dialog = await screen.findByRole("dialog", { name: "设置" });
    const activate = await within(dialog).findByRole("button", { name: "使用这个服务" });
    const closeButton = within(dialog).getByRole("button", { name: "关闭设置" });
    closeButton.focus();
    expect(dialog.contains(document.activeElement)).toBe(true);

    fireEvent.click(activate);
    await waitFor(() =>
      expect(document.querySelector(".assistant-overlay")).not.toBeNull(),
    );

    expect(screen.getByRole("dialog", { name: "设置" })).toBeTruthy();
    expect(dialog.contains(document.activeElement)).toBe(true);
    fireEvent.keyDown(document, { key: "Tab" });
    expect(dialog.contains(document.activeElement)).toBe(true);
  }, 15_000);
});

describe("节点卡 → 添加节点", () => {
  it("手动添加落到当前配置，主界面节点数随之变化", async () => {
    let detail: ConfigDetail = DETAIL;
    vi.spyOn(bridge, "configDetail").mockImplementation(async () => detail);
    vi.spyOn(bridge, "nodeCreate").mockImplementation(async (input) => {
      detail = {
        ...detail,
        node_count: 2,
        nodes: [...detail.nodes, NODE2],
      };
      act(() => {
        emit({
          name: AGENT_EVENTS.nodeListChanged,
          payload: {
            contract_version: CONTRACT_VERSION,
            reason: "manual_create",
            config_id: CONFIG_ID,
            node_count_total: 2,
            changed_node_ids: [NODE2.node_id],
            emitted_at: "",
          },
        });
      });
      return {
        ...NODE2,
        name: input.name,
        server: input.server,
        port: input.port,
        method: input.method,
      };
    });

    render(<App />);
    await screen.findAllByText("东京 01");

    // 添加节点是自定义节点的功能：入口在「自定义节点 › 手动节点」分组标题行。
    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));
    fireEvent.click(await screen.findByRole("button", { name: "添加节点" }));

    const dialog = await screen.findByRole("dialog", { name: "添加节点" });
    fireEvent.change(
      within(dialog).getByRole("textbox", { name: "节点名" }),
      { target: { value: "大阪 02" } },
    );
    fireEvent.change(
      within(dialog).getByPlaceholderText("example.com 或 1.2.3.4"),
      { target: { value: "203.0.113.2" } },
    );
    fireEvent.change(within(dialog).getByPlaceholderText("8388"), {
      target: { value: "8388" },
    });
    fireEvent.change(within(dialog).getByPlaceholderText("连接密码"), {
      target: { value: "secret" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "添加节点" }));

    await waitFor(() =>
      expect(bridge.nodeCreate).toHaveBeenCalledWith({
        name: "大阪 02",
        server: "203.0.113.2",
        port: 8388,
        method: "aes-256-gcm",
        password: "secret",
      }),
    );
    fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));

    await waitFor(() => {
      expect(screen.getByText("大阪 02")).toBeTruthy();
      const nodeCard = document.querySelector(
        ".stage-card",
      );
      expect(
        nodeCard?.querySelector(".stage-card__sub")?.textContent,
      ).toContain("2 个节点");
    });
  }, 15_000);
});

describe("设置页 Esc 与输入法", () => {
  it("组合态的 Esc 不关闭设置，普通 Esc 才关", async () => {
    render(<App />);
    await waitFor(() => expect(bridge.llmProviderList).toHaveBeenCalled());
    await act(async () => {});

    fireEvent.click(await screen.findByRole("button", { name: "设置" }));
    expect(screen.getByRole("dialog", { name: "设置" })).toBeTruthy();

    fireEvent.keyDown(window, { key: "Escape", keyCode: 229 });
    expect(screen.getByRole("dialog", { name: "设置" })).toBeTruthy();

    const composing = new KeyboardEvent("keydown", {
      key: "Escape",
      bubbles: true,
      cancelable: true,
    });
    Object.defineProperty(composing, "isComposing", { value: true });
    window.dispatchEvent(composing);
    expect(screen.getByRole("dialog", { name: "设置" })).toBeTruthy();

    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: "设置" })).toBeNull(),
    );
  });
});

describe("settings-point（AI 指路）", () => {
  function point(
    section: "ai" | "connection" | "advanced",
    row: string | null,
  ) {
    act(() => {
      (
        bridge as unknown as {
          pointSettingsDemo: (
            section: "ai" | "connection" | "advanced",
            row: string | null,
          ) => void;
        }
      ).pointSettingsDemo(section, row);
    });
  }

  async function readyApp() {
    render(<App />);
    await waitFor(() => expect(bridge.llmProviderList).toHaveBeenCalled());
    await act(async () => {});
  }

  it("打开设置、切到对应段，并把行高亮 2 秒", async () => {
    await readyApp();
    point("connection", "connection.mode");

    await screen.findByRole("dialog", { name: "设置" });
    expect(
      screen.getByRole("tab", { name: "连接" }).getAttribute("aria-selected"),
    ).toBe("true");

    const row = document.querySelector('[data-point="connection.mode"]') as HTMLElement;
    expect(row).toBeTruthy();
    await waitFor(() => expect(row.getAttribute("data-pointed")).toBe("true"));
    await waitFor(() => expect(row.getAttribute("data-pointed")).toBeNull(), {
      timeout: 3000,
    });
  }, 15_000);

  it("高级里的行会先展开折叠块再高亮", async () => {
    await readyApp();
    point("advanced", "advanced.logs");

    await screen.findByRole("dialog", { name: "设置" });
    const row = document.querySelector('[data-point="advanced.logs"]') as HTMLElement;
    await waitFor(() => expect(row.getAttribute("data-pointed")).toBe("true"));
    expect(row.closest("details")?.open).toBe(true);
  }, 15_000);
});

describe("设置页不再单列试用节点", () => {
  const EXPIRED = {
    state: "expired" as const,
    started_at: new Date(0).toISOString(),
    expires_at: new Date(86_400_000).toISOString(),
    remaining_ms: 0,
    seed_node_count: 0,
  };

  it("连接页只留「节点刷新」一行，没有「更新试用节点」", async () => {
    vi.spyOn(bridge, "trialStatus").mockResolvedValue(EXPIRED);
    render(<App />);
    await waitFor(() => expect(bridge.trialStatus).toHaveBeenCalled());

    fireEvent.click(await screen.findByRole("button", { name: "设置" }));
    fireEvent.click(await screen.findByRole("tab", { name: "连接" }));
    await screen.findByText("节点刷新");

    expect(screen.queryByText("更新试用节点")).toBeNull();
    expect(screen.queryByText("试用节点已过期")).toBeNull();
    expect(screen.getByRole("button", { name: "立即同步" })).toBeTruthy();
  }, 15_000);
});

describe("余额刷新的门禁（App 接线）", () => {
  function prepareWallet() {
    vi.spyOn(bridge, "myServerAccount").mockResolvedValue({
      logged_in: true,
      email: "buyer@example.com",
      account_id: "acct_1",
      device_id: "dev_1",
      account_kind: "email",
      session_expires_at: null,
    });
    vi.spyOn(bridge, "myServerIdentity").mockResolvedValue({
      has_identity: true,
      account_id: "acct_1",
    });
    vi.spyOn(bridge, "trialStatus").mockResolvedValue({
      state: "active",
      started_at: new Date(0).toISOString(),
      expires_at: new Date(7 * 86_400_000).toISOString(),
      remaining_ms: 7 * 86_400_000,
      seed_node_count: 1,
    });
    vi.spyOn(bridge, "myServerCatalog").mockResolvedValue({
      regions: [],
      plans: [],
      currency: "USD",
      updated_at: new Date(0).toISOString(),
    });
    vi.spyOn(bridge, "myServerList").mockResolvedValue({ servers: [] });
    return vi.spyOn(bridge, "myServerWallet").mockResolvedValue({
      balance_cents: 920,
      currency: "USD",
      denominations_cents: [1000],
      updated_at: new Date(0).toISOString(),
    });
  }

  it("账户弹层打开即刷新：30 秒内重开只发一次；「刷新」不受门禁", async () => {
    const wallet = prepareWallet();
    render(<App />);

    const avatar = await screen.findByRole("button", { name: /^账户，/ });
    fireEvent.click(avatar);
    await screen.findByRole("dialog", { name: "账户" });
    await waitFor(() => expect(wallet.mock.calls.length).toBe(1));

    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: "账户" })).toBeNull(),
    );
    fireEvent.click(screen.getByRole("button", { name: /^账户，/ }));
    await screen.findByRole("dialog", { name: "账户" });
    expect(wallet.mock.calls.length).toBe(1);

    fireEvent.click(screen.getByRole("button", { name: "刷新" }));
    await waitFor(() => expect(wallet.mock.calls.length).toBe(2));
  });

  it("收银台打开后：面板留着显示等待态，回窗口时补刷一次余额", async () => {
    const wallet = prepareWallet();
    vi.spyOn(bridge, "myServerTopup").mockResolvedValue({
      topup_id: "top_1",
      checkout_url: "https://pay.example.com/session/abc",
      denomination_cents: 1000,
    });
    render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: /^账户，/ }));
    fireEvent.click(await screen.findByRole("button", { name: "充值" }));
    fireEvent.click(await screen.findByRole("button", { name: "$10" }));

    // 面板不关、也不再弹 toast：就地换成等待态。
    expect(await screen.findByText("已在浏览器打开收付款页")).toBeTruthy();
    expect(screen.getByRole("dialog", { name: "账户" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "$10" })).toBeNull();

    const before = wallet.mock.calls.length;
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    await waitFor(() => expect(wallet.mock.calls.length).toBe(before + 1));

    // 余额没变：仍是等待态，不误报已到账。
    expect(screen.getByText("已在浏览器打开收付款页")).toBeTruthy();
    expect(screen.queryByText(/已到账/)).toBeNull();

    // 一次性：再回窗口不再补刷。
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(wallet.mock.calls.length).toBe(before + 1);
  });

});

describe("节点刷新（App 接线，统一入口）", () => {
  const ACCOUNT = {
    logged_in: true,
    email: "me@example.com",
    account_id: "acc_1",
    device_id: "dev_1",
    account_kind: "email" as const,
    session_expires_at: null,
  };

  function classResult(
    state: NodeRefreshState,
    over: Partial<NodeRefreshClassResult> = {},
  ): NodeRefreshClassResult {
    return {
      state,
      reason: null,
      node_count: 0,
      added: 0,
      removed: 0,
      ...over,
    };
  }

  function report(over: Partial<NodeRefreshReport> = {}): NodeRefreshReport {
    return {
      run_id: "nrf_0000000000000001",
      trigger: "manual",
      started_at: new Date(0).toISOString(),
      finished_at: new Date().toISOString(),
      servers: {
        ...classResult("updated", { node_count: 2, added: 2 }),
        data: { servers: [], changed: [], failed: [] },
      },
      seed: classResult("unchanged"),
      community: classResult("skipped", { reason: "not_consented" }),
      subscriptions: {
        ...classResult("skipped", { reason: "no_subscriptions" }),
        items: [],
      },
      ...over,
    };
  }

  function inFlightReport(runId: string): NodeRefreshReport {
    const skipped = classResult("skipped", { reason: "in_flight" });
    return {
      run_id: runId,
      trigger: "manual",
      started_at: "",
      finished_at: "",
      servers: { ...skipped, data: null },
      seed: skipped,
      community: skipped,
      subscriptions: { ...skipped, items: [] },
    };
  }

  function progressEvent(
    runId: string,
    source: NodeRefreshSource,
    phase: "started" | "finished",
    result?: NodeRefreshClassResult,
  ): AgentEvent {
    return {
      name: AGENT_EVENTS.nodeRefreshProgress,
      payload: {
        contract_version: CONTRACT_VERSION,
        run_id: runId,
        trigger: "scheduled",
        source,
        phase,
        state: result?.state ?? null,
        reason: result?.reason ?? null,
        node_count: result?.node_count ?? 0,
        added: result?.added ?? 0,
        removed: result?.removed ?? 0,
        changed: null,
        failed: null,
        emitted_at: "",
      },
    };
  }

  function mockRefresh() {
    vi.spyOn(bridge, "myServerAccount").mockResolvedValue(ACCOUNT);
    // 登录态要和账户命令链路自洽：钱包 / 列表都不能回 auth 错误，否则 hook 会自行登出。
    vi.spyOn(bridge, "myServerWallet").mockResolvedValue({
      balance_cents: 5000,
      currency: "usd",
      denominations_cents: [1200, 2400, 3600, 4800],
      updated_at: new Date().toISOString(),
    });
    vi.spyOn(bridge, "myServerList").mockResolvedValue({ servers: [] });
    vi.spyOn(bridge, "serverSyncIntervalGet").mockResolvedValue({ minutes: 0 });
    vi.spyOn(bridge, "nodeRefreshSettingsGet").mockResolvedValue({
      interval_minutes: 0,
      servers_enabled: true,
      seed_enabled: true,
      subscriptions_enabled: true,
    });
    vi.spyOn(bridge, "subscriptionList").mockResolvedValue({
      subscriptions: [],
    });
    return vi.spyOn(bridge, "nodeRefreshAll").mockResolvedValue(report());
  }

  async function openRefresh(): Promise<HTMLButtonElement> {
    // 等登录态真正落到 myServers 状态里，再点同步。
    await screen.findByRole("button", { name: /me@example\.com/ });
    fireEvent.click(await screen.findByRole("button", { name: "设置" }));
    fireEvent.click(await screen.findByRole("tab", { name: "连接" }));
    return (await screen.findByRole("button", {
      name: "立即同步",
    })) as HTMLButtonElement;
  }

  function refreshRow(): HTMLElement {
    return screen.getByText("节点刷新").closest(".settings-row") as HTMLElement;
  }

  it("手动同步：只调一次 node_refresh_all，逐类行与总结句", async () => {
    const refresh = mockRefresh();

    render(<App />);
    fireEvent.click(await openRefresh());

    await waitFor(() => expect(refresh).toHaveBeenCalledTimes(1));
    expect(
      await within(refreshRow()).findByText("已更新 2 个节点"),
    ).toBeTruthy();
    expect(within(refreshRow()).getByText("已是最新")).toBeTruthy();
    expect(
      within(refreshRow()).getByText("已跳过（未开启公开免费节点）"),
    ).toBeTruthy();
    expect(
      within(refreshRow()).getByText("已跳过（还没有启用的订阅）"),
    ).toBeTruthy();
    expect(within(refreshRow()).getByText("本轮更新了 2 个节点")).toBeTruthy();
  }, 15_000);

  it("同步完成后补读公开节点状态：304 也把「X 前」刷新成刚刚", async () => {
    mockRefresh();
    const status = vi.spyOn(bridge, "communityNodesStatus");
    // 启动时读到的是三小时前的旧时间；同步后补读（304 不产生 node-list-changed）。
    status.mockResolvedValueOnce({
      consented: true,
      node_count: 179,
      checked_at: new Date(Date.now() - 3 * 3_600_000).toISOString(),
      source: "https://radarhub.top/sing-box.json",
    });
    status.mockResolvedValue({
      consented: true,
      node_count: 179,
      checked_at: new Date().toISOString(),
      source: "https://radarhub.top/sing-box.json",
    });

    render(<App />);
    fireEvent.click(await openRefresh());

    await waitFor(() => expect(status.mock.calls.length).toBeGreaterThanOrEqual(2));
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));
    const group = await screen.findByRole("group", { name: "公开免费节点" });
    expect(await within(group).findByText("刚刚")).toBeTruthy();
  }, 15_000);

  it("全部跳过：总结不能落成「已是最新」", async () => {
    const refresh = mockRefresh();
    refresh.mockResolvedValue(
      report({
        servers: {
          ...classResult("skipped", { reason: "signed_out" }),
          data: null,
        },
        seed: classResult("skipped", { reason: "trial_expired" }),
        community: classResult("skipped", { reason: "not_consented" }),
        subscriptions: {
          ...classResult("skipped", { reason: "no_subscriptions" }),
          items: [],
        },
      }),
    );

    render(<App />);
    fireEvent.click(await openRefresh());

    expect(
      await within(refreshRow()).findByText("已跳过，没有可同步的内容"),
    ).toBeTruthy();
    expect(
      within(refreshRow()).queryByText("已是最新"),
    ).toBeNull();
  }, 15_000);

  it("定时轮没有事件的跳过项：按本地状态写清原因，不留空白「已跳过」", async () => {
    mockRefresh();
    vi.spyOn(bridge, "communityNodesStatus").mockResolvedValue({
      consented: true,
      node_count: 179,
      checked_at: new Date().toISOString(),
      source: "https://radarhub.top/sing-box.json",
    });
    // 订阅全部停用：定时轮没有到期项，但原因应是「还没有启用的订阅」，不是「没到刷新时间」。
    vi.spyOn(bridge, "subscriptionList").mockResolvedValue({
      subscriptions: [
        {
          id: "sub_1",
          name: "机场 A",
          enabled: false,
          node_count: 1,
          url_host: "example.com",
          last_checked_at: null,
          last_success_at: null,
          last_result: "never",
          last_reason: null,
          created_at: new Date().toISOString(),
          updated_at: new Date().toISOString(),
        },
      ],
    });

    render(<App />);
    await openRefresh();

    // 一轮定时：托管与种子跑过；公开组未到刷新时间、订阅没有到期项，都不发事件。
    act(() => {
      emit(progressEvent("nrf_sched_1", "servers", "started"));
      emit(
        progressEvent(
          "nrf_sched_1",
          "servers",
          "finished",
          classResult("unchanged"),
        ),
      );
      emit(progressEvent("nrf_sched_1", "seed", "started"));
      emit(
        progressEvent("nrf_sched_1", "seed", "finished", classResult("unchanged")),
      );
      // 订阅类的 finished 就是本轮结束；它自己也没有具体原因。
      emit(
        progressEvent(
          "nrf_sched_1",
          "subscriptions",
          "finished",
          classResult("skipped"),
        ),
      );
    });

    const classRow = (label: string): HTMLElement => {
      const hit = Array.from(
        refreshRow().querySelectorAll(".settings-sync__class-label"),
      ).find((element) => element.textContent === label);
      return hit?.closest("li") as HTMLElement;
    };
    await waitFor(() =>
      expect(
        within(classRow("公开免费节点")).getByText(
          "已跳过（还没到刷新时间）",
        ),
      ).toBeTruthy(),
    );
    expect(
      within(classRow("订阅")).getByText("已跳过（还没有启用的订阅）"),
    ).toBeTruthy();
  }, 15_000);

  it("撞上后台轮：挂到那一轮事件上，总结显示后台同步中", async () => {
    const refresh = mockRefresh();
    refresh.mockResolvedValue(inFlightReport("nrf_00000000000000ff"));

    render(<App />);
    fireEvent.click(await openRefresh());

    await waitFor(() => expect(refresh).toHaveBeenCalledTimes(1));
    expect(
      await within(refreshRow()).findByText("后台同步中…"),
    ).toBeTruthy();

    act(() => {
      emit(
        progressEvent(
          "nrf_00000000000000ff",
          "servers",
          "finished",
          classResult("updated", { node_count: 1, added: 1 }),
        ),
      );
    });
    expect(
      await within(refreshRow()).findByText("已更新 1 个节点"),
    ).toBeTruthy();

    act(() => {
      emit(
        progressEvent(
          "nrf_00000000000000ff",
          "subscriptions",
          "finished",
          classResult("skipped", { reason: "no_subscriptions" }),
        ),
      );
    });
    await waitFor(() =>
      expect(within(refreshRow()).queryByText("后台同步中…")).toBeNull(),
    );
  }, 15_000);

  it("挂载后不自动同步：后端常驻循环是唯一调度器", async () => {
    const refresh = mockRefresh();

    render(<App />);
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "设置" })).toBeTruthy(),
    );
    await act(async () => {});
    expect(refresh).not.toHaveBeenCalled();
  }, 15_000);
});

describe("公开免费节点（App 接线）", () => {
  const notConsented = {
    consented: false,
    node_count: 0,
    checked_at: null,
    source: "",
  };
  const consented = {
    consented: true,
    node_count: 3,
    checked_at: new Date(0).toISOString(),
    source: "list",
  };

  function mockConsentRefresh() {
    vi.spyOn(bridge, "communityNodesStatus")
      .mockResolvedValueOnce(notConsented)
      .mockResolvedValue(consented);
    const consentSet = vi
      .spyOn(bridge, "communityNodesConsentSet")
      .mockResolvedValue(consented);
    vi.spyOn(bridge, "communityNodesRefresh").mockResolvedValue({
      state: "updated",
      node_count: 3,
      added: 3,
      removed: 0,
      removed_node_name: null,
      replacement_node_name: null,
      runtime_rebuild: { status: "failed", restored: false },
    });
    return consentSet;
  }

  async function consentAndRefresh(): Promise<void> {
    render(<App />);
    await waitFor(() => expect(document.querySelector(".app")).not.toBeNull());
    fireEvent.click(await screen.findByRole("tab", { name: /免费节点/ }));
    fireEvent.click(await screen.findByRole("button", { name: "确认使用" }));
  }

  it("同意后刷新成功且确实断开：更新提示后追加断线提醒", async () => {
    const consentSet = mockConsentRefresh();

    await consentAndRefresh();

    expect(consentSet).toHaveBeenCalledWith(true);
    expect(
      await screen.findByText(
        "公开节点已更新，共 3 个。VPN 现在是断开状态，重新连接后才能使用这些节点。",
      ),
    ).toBeTruthy();
  }, 15_000);

  it("连接其实还在（重建被接管）：不追加断线提示", async () => {
    mockConsentRefresh();
    vi.spyOn(bridge, "getRuntimeSnapshot").mockResolvedValue({
      ...emptyRuntimeView(),
      contract_version: "2.0.0",
      state: "running",
      mode: "tun",
      pid: 123,
      config_id: CONFIG_ID,
      config_name: DETAIL.name,
      node_id: DETAIL.nodes[0].node_id,
      node_name: DETAIL.nodes[0].name,
      connected_since: new Date(Date.now() - 5000).toISOString(),
      last_transition_at: "",
    });

    await consentAndRefresh();

    expect(await screen.findByText("公开节点已更新，共 3 个")).toBeTruthy();
    expect(screen.queryByText(/VPN 现在是断开状态/)).toBeNull();
  }, 15_000);
});
