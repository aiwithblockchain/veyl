/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { getAgentBridge } from "./agent";
import type { DefaultProfileStatus } from "./agent/bridge";
import type { ConfigDetail } from "./agent/protocol";

const SKIP_KEY = "veyl.onboarding.skipped";
const CONFIG_ID = "cfg_trial";

const SEED_A = {
  node_id: "s1",
  name: "试用 01",
  server: "203.0.113.11",
  port: 8388,
  method: "aes-256-gcm",
  protocol: "shadowsocks" as const,
  source: "seed" as const,
  created_at: 0,
};

const SEED_B = {
  ...SEED_A,
  node_id: "s2",
  name: "试用 02",
  server: "203.0.113.12",
};

const OWNED_NODE = {
  node_id: "o1",
  name: "东京 1 号",
  server: "198.51.100.1",
  port: 8388,
  method: "aes-256-gcm",
  protocol: "shadowsocks" as const,
  source: "owned" as const,
  created_at: 0,
};

const DETAIL: ConfigDetail = {
  config_id: CONFIG_ID,
  name: "默认配置",
  connect_mode: "system_proxy",
  routing_mode: "direct",
  node_count: 1,
  listen_port: null,
  is_active: true,
  current_node_id: OWNED_NODE.node_id,
  created_at: 0,
  updated_at: 0,
  last_used_at: null,
  nodes: [OWNED_NODE],
  dns: { mode: "auto", local: [], remote: [] },
  tun_excludes: [],
  layout: null,
  layout_revision: null,
};

const bridge = getAgentBridge();
const modeDescriptor = Object.getOwnPropertyDescriptor(bridge, "mode");

function profile(over: Partial<DefaultProfileStatus> = {}): DefaultProfileStatus {
  return {
    packageId: "veyl_seed",
    version: "3",
    appliedAt: null,
    newVersionAvailable: false,
    nodeCount: 0,
    checkedAt: null,
    source: "network",
    changed: false,
    reason: null,
    added: 0,
    removed: 0,
    ...over,
  };
}

/** 空池：首启自动准备试用的前置条件。 */
function poolWith(nodeCount: number) {
  return {
    configs: [
      {
        config_id: CONFIG_ID,
        name: DETAIL.name,
        connect_mode: DETAIL.connect_mode,
        routing_mode: DETAIL.routing_mode,
        node_count: nodeCount,
        listen_port: null,
        is_active: true,
        current_node_id: nodeCount > 0 ? OWNED_NODE.node_id : null,
        created_at: 0,
        updated_at: 0,
        last_used_at: null,
      },
    ],
    active_config_id: CONFIG_ID,
  };
}

beforeEach(() => {
  Object.defineProperty(bridge, "mode", { value: "tauri", configurable: true });
  Object.defineProperty(window, "innerWidth", { value: 1440, configurable: true });
  localStorage.setItem(SKIP_KEY, "1");
  vi.spyOn(bridge, "configList").mockResolvedValue({
    configs: [
      {
        config_id: CONFIG_ID,
        name: DETAIL.name,
        connect_mode: DETAIL.connect_mode,
        routing_mode: DETAIL.routing_mode,
        node_count: 1,
        listen_port: null,
        is_active: true,
        current_node_id: OWNED_NODE.node_id,
        created_at: 0,
        updated_at: 0,
        last_used_at: null,
      },
    ],
    active_config_id: CONFIG_ID,
  });
  vi.spyOn(bridge, "configDetail").mockResolvedValue(DETAIL);
  vi.spyOn(bridge, "getRuntimeSnapshot").mockResolvedValue(null);
  vi.spyOn(bridge, "getDeepSeekKey").mockResolvedValue({
    masked: "sk-****abcd",
    verified: true,
    validation: "ok",
  });
  vi.spyOn(bridge, "trialStatus").mockResolvedValue({
    state: "available",
    started_at: null,
    expires_at: null,
    remaining_ms: null,
    seed_node_count: 0,
  });
  vi.spyOn(bridge, "defaultProfileStatus").mockResolvedValue(profile());
  vi.spyOn(bridge, "defaultProfileRefresh").mockResolvedValue(profile());
  // attach 挂起：用例只验证接线与进入试用流程，不跑完整个测速流。
  vi.spyOn(bridge, "nodeAttach").mockImplementation(() => new Promise(() => {}));
});

afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.restoreAllMocks();
  if (modeDescriptor) Object.defineProperty(bridge, "mode", modeDescriptor);
});

describe("未开始试用：空池首启自动准备", () => {
  it("空池首启：自动刷新种子、attach seed 节点并进入试用流程", async () => {
    vi.spyOn(bridge, "configList").mockResolvedValue(poolWith(0));
    vi.spyOn(bridge, "configDetail").mockResolvedValue({
      ...DETAIL,
      node_count: 0,
      current_node_id: null,
      nodes: [],
    });

    render(<App />);
    await waitFor(() => expect(document.querySelector(".app")).not.toBeNull());

    await waitFor(() =>
      expect(bridge.defaultProfileRefresh).toHaveBeenCalledTimes(1),
    );
    expect(bridge.nodeAttach).toHaveBeenCalledWith({ source: "seed" });
    // 准备行内联在试用组里：舞台不消失，只多一行进度。
    fireEvent.click(await screen.findByRole("tab", { name: /我的服务器/ }));
    expect(await screen.findByText("正在准备试用节点")).toBeTruthy();
  }, 15_000);

  it("挂入试用节点后重读试用状态：seed_node_count 立即更新，不循环", async () => {
    let seeds = 0;
    let trialReads = 0;
    vi.spyOn(bridge, "configList").mockResolvedValue(poolWith(0));
    vi.spyOn(bridge, "configDetail").mockImplementation(async () => ({
      ...DETAIL,
      node_count: seeds,
      current_node_id: seeds > 0 ? SEED_A.node_id : null,
      nodes: seeds > 0 ? [SEED_A, SEED_B] : [],
    }));
    vi.spyOn(bridge, "trialStatus").mockImplementation(async () => {
      trialReads += 1;
      return {
        state: "available",
        started_at: null,
        expires_at: null,
        remaining_ms: null,
        seed_node_count: seeds,
      };
    });
    vi.spyOn(bridge, "nodeAttach").mockImplementation(async () => {
      seeds = 2;
      return {
        config_id: CONFIG_ID,
        created_config: false,
        attached_node_ids: [SEED_A.node_id, SEED_B.node_id],
        skipped_node_ids: [],
        node_count: 2,
        current_node_id: SEED_A.node_id,
      };
    });
    const probe = vi
      .spyOn(bridge, "nodeProbe")
      .mockImplementation(async (nodeId: string) => ({
        node_id: nodeId,
        status: "ok" as const,
        reachable: true as const,
        latency_ms: 50,
        probe_method: "clash_delay" as const,
        checked_at: Date.now(),
        error: null,
      }));

    render(<App />);
    await waitFor(() => expect(probe).toHaveBeenCalledTimes(2), {
      timeout: 5000,
    });
    // 启动读一次 + 挂入后重读一次；测速完成后不应再重读。
    await waitFor(() => expect(trialReads).toBe(2));
    expect(trialReads).toBe(2);
  }, 15_000);

  it("测速只测试用节点：自有节点不参与，摘要与预选都按 seed 算", async () => {
    let nodes: ConfigDetail["nodes"] = [];
    vi.spyOn(bridge, "configList").mockResolvedValue(poolWith(0));
    vi.spyOn(bridge, "configDetail").mockImplementation(async () => ({
      ...DETAIL,
      node_count: nodes.length,
      current_node_id: nodes[0]?.node_id ?? null,
      nodes,
    }));
    vi.spyOn(bridge, "nodeAttach").mockImplementation(async () => {
      nodes = [OWNED_NODE, SEED_A, SEED_B];
      return {
        config_id: CONFIG_ID,
        created_config: false,
        attached_node_ids: [SEED_A.node_id, SEED_B.node_id],
        skipped_node_ids: [],
        node_count: nodes.length,
        current_node_id: OWNED_NODE.node_id,
      };
    });
    const probe = vi
      .spyOn(bridge, "nodeProbe")
      .mockImplementation(async (nodeId: string) => ({
        node_id: nodeId,
        status: "ok" as const,
        reachable: true as const,
        latency_ms: nodeId === SEED_B.node_id ? 40 : 60,
        probe_method: "clash_delay" as const,
        checked_at: Date.now(),
        error: null,
      }));

    render(<App />);
    await waitFor(() => expect(document.querySelector(".app")).not.toBeNull());

    await waitFor(() => expect(probe).toHaveBeenCalledTimes(2), {
      timeout: 5000,
    });
    const probed = probe.mock.calls.map((call) => call[0]).sort();
    expect(probed).toEqual([SEED_A.node_id, SEED_B.node_id]);
    expect(probed).not.toContain(OWNED_NODE.node_id);

    // 摘要只算试用节点。
    expect(
      await screen.findByText(/已加入 2 个试用节点/),
    ).toBeTruthy();

    // 预选落在更快的 seed 上，而不是自有节点。
    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));
    const official = await screen.findByRole("group", { name: "Veyl 试用" });
    const rows = official.querySelectorAll(".stage-node");
    const selected = [...rows].find(
      (row) =>
        row
          .querySelector(".stage-node__select")
          ?.getAttribute("aria-current") === "true",
    );
    expect(selected?.textContent).toContain(SEED_B.name);
  }, 15_000);
});

describe("试用到期：舞台常驻", () => {
  it("到期且空池：渲染舞台与到期卡", async () => {
    vi.spyOn(bridge, "trialStatus").mockResolvedValue({
      state: "expired",
      started_at: new Date(Date.now() - 8 * 86_400_000).toISOString(),
      expires_at: new Date(Date.now() - 86_400_000).toISOString(),
      remaining_ms: 0,
      seed_node_count: 0,
    });
    vi.spyOn(bridge, "configList").mockResolvedValue({
      configs: [],
      active_config_id: null,
    });
    vi.spyOn(bridge, "llmProviderList").mockResolvedValue({
      providers: [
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
      ],
      activeProviderId: "deepseek",
    });

    render(<App />);
    await waitFor(() => expect(document.querySelector(".app")).not.toBeNull());

    expect(await screen.findByText("试用已到期")).toBeTruthy();
    expect(
      screen.getByText(
        "试用节点已从节点池移除，每人只有一次。建一台自己的服务器，节点可以导出到手机和另一台电脑。",
      ),
    ).toBeTruthy();
    expect(screen.getByRole("button", { name: "新建节点" })).toBeTruthy();
    // 到期卡是舞台里的一块，不是整屏：hero 的主按钮仍在。
    expect(screen.getByRole("button", { name: "连接节点" })).toBeTruthy();

    // 跨层：这一屏报给模型的 screen 是到期，不是「选择节点」。
    const send = vi.spyOn(bridge, "sendMessage").mockResolvedValue({
      requestId: "req_expired",
    });
    const toggle = screen.queryByRole("button", { name: "展开助手" });
    if (toggle) fireEvent.click(toggle);
    const presets = await screen.findByRole("group", { name: "可以这样问" });
    fireEvent.click(within(presets).getAllByRole("button")[0]);
    await waitFor(() => expect(send).toHaveBeenCalledTimes(1));
    expect(
      (send.mock.calls[0][2] as { context: { screen: string } }).context.screen,
    ).toBe("trial_expired");
  }, 15_000);

  it("服务器列表还没读回：不闪到期卡，读回后才出现", async () => {
    vi.spyOn(bridge, "trialStatus").mockResolvedValue({
      state: "expired",
      started_at: new Date(Date.now() - 8 * 86_400_000).toISOString(),
      expires_at: new Date(Date.now() - 86_400_000).toISOString(),
      remaining_ms: 0,
      seed_node_count: 0,
    });
    vi.spyOn(bridge, "configList").mockResolvedValue({
      configs: [],
      active_config_id: null,
    });
    vi.spyOn(bridge, "myServerAccount").mockResolvedValue({
      logged_in: true,
      email: "me@example.com",
      account_id: "acct_1",
      device_id: "dev_1",
      account_kind: "email",
      session_expires_at: null,
    });
    // 余额读不到会按 auth_required 判成登录过期，把账号清掉：这里让它成功，才能停在「已登录、列表未读回」。
    vi.spyOn(bridge, "myServerWallet").mockResolvedValue({
      balance_cents: 1000,
      currency: "USD",
      denominations_cents: [1000],
      updated_at: new Date(0).toISOString(),
    });
    let releaseList: () => void = () => {};
    vi.spyOn(bridge, "myServerList").mockImplementation(
      () =>
        new Promise((resolve) => {
          releaseList = () => resolve({ servers: [] });
        }),
    );

    render(<App />);
    await waitFor(() => expect(document.querySelector(".app")).not.toBeNull());

    // 列表还在读：这一栏说清在读，而不是先闪一张与事实相反的到期卡。
    expect(await screen.findByText("正在读取服务器列表…")).toBeTruthy();
    expect(screen.queryByText("试用已到期")).toBeNull();

    await act(async () => {
      releaseList();
      await Promise.resolve();
    });

    expect(await screen.findByText("试用已到期")).toBeTruthy();
    expect(screen.queryByText("正在读取服务器列表…")).toBeNull();
  }, 15_000);

  it("服务器列表读失败：不出到期卡，改说「读不到」", async () => {
    vi.spyOn(bridge, "trialStatus").mockResolvedValue({
      state: "expired",
      started_at: new Date(Date.now() - 8 * 86_400_000).toISOString(),
      expires_at: new Date(Date.now() - 86_400_000).toISOString(),
      remaining_ms: 0,
      seed_node_count: 0,
    });
    vi.spyOn(bridge, "configList").mockResolvedValue({
      configs: [],
      active_config_id: null,
    });
    vi.spyOn(bridge, "myServerAccount").mockResolvedValue({
      logged_in: true,
      email: "me@example.com",
      account_id: "acct_1",
      device_id: "dev_1",
      account_kind: "email",
      session_expires_at: null,
    });
    vi.spyOn(bridge, "myServerWallet").mockResolvedValue({
      balance_cents: 1000,
      currency: "USD",
      denominations_cents: [1000],
      updated_at: new Date(0).toISOString(),
    });
    vi.spyOn(bridge, "myServerList").mockRejectedValue({
      code: "UPSTREAM_ERROR",
      message: "boom",
      retryable: true,
    });

    render(<App />);
    await waitFor(() => expect(document.querySelector(".app")).not.toBeNull());

    // 读失败时我们并不知道他有没有服务器：不能反过来引导他「去建一台」。
    expect(
      await screen.findByText("服务器列表暂时读不到，稍后再试。"),
    ).toBeTruthy();
    expect(screen.queryByText("试用已到期")).toBeNull();
  }, 15_000);

  it("冷启动断网：账户读不到时不说「一台也没有」，不出到期卡", async () => {
    vi.spyOn(bridge, "trialStatus").mockResolvedValue({
      state: "expired",
      started_at: new Date(Date.now() - 8 * 86_400_000).toISOString(),
      expires_at: new Date(Date.now() - 86_400_000).toISOString(),
      remaining_ms: 0,
      seed_node_count: 0,
    });
    vi.spyOn(bridge, "configList").mockResolvedValue({
      configs: [],
      active_config_id: null,
    });
    // 断网冷启动：控制面不可达，Host 把「登录态读不到」当错误返回而不是「未登录」，
    // 于是列表压根没发请求——这一拍「有没有自有服务器」同样是未知。
    vi.spyOn(bridge, "myServerAccount").mockRejectedValue({
      code: "UPSTREAM_ERROR",
      message: "控制面不可达",
      retryable: true,
      details: { reason: "network" },
    });
    const listSpy = vi.spyOn(bridge, "myServerList");

    render(<App />);
    await waitFor(() => expect(document.querySelector(".app")).not.toBeNull());

    expect(screen.queryByText("试用已到期")).toBeNull();
    // 账户都读不到，就不是「还在读」：这一栏说清读不到，而不是一直转「正在读取」。
    expect(
      await screen.findByText("服务器列表暂时读不到，稍后再试。"),
    ).toBeTruthy();
    expect(listSpy).not.toHaveBeenCalled();
  }, 15_000);
});

describe("首启自动准备试用节点", () => {
  const EMPTY_SUMMARY = {
    config_id: CONFIG_ID,
    name: DETAIL.name,
    connect_mode: DETAIL.connect_mode,
    routing_mode: DETAIL.routing_mode,
    node_count: 0,
    listen_port: null,
    is_active: true,
    current_node_id: null,
    created_at: 0,
    updated_at: 0,
    last_used_at: null,
  };

  function emptyPool() {
    vi.spyOn(bridge, "configList").mockResolvedValue({
      configs: [EMPTY_SUMMARY],
      active_config_id: CONFIG_ID,
    });
    vi.spyOn(bridge, "configDetail").mockResolvedValue({
      ...DETAIL,
      node_count: 0,
      current_node_id: null,
      nodes: [],
    });
  }

  it("空池 + 试用未开始：启动后自动准备一次，不自动连接", async () => {
    emptyPool();
    const start = vi.spyOn(bridge, "runtimeStart");

    render(<App />);

    await waitFor(
      () => expect(bridge.nodeAttach).toHaveBeenCalledWith({ source: "seed" }),
      { timeout: 5000 },
    );
    expect(bridge.defaultProfileRefresh).toHaveBeenCalled();
    // 准备行内联在舞台里，界面没被整屏挡住。
    expect(screen.getByText("正在准备试用节点")).toBeTruthy();
    expect(start).not.toHaveBeenCalled();
  }, 15_000);

  it("全新安装零配置：activeConfig 为 null 也自动准备", async () => {
    vi.spyOn(bridge, "configList").mockResolvedValue({
      configs: [],
      active_config_id: null,
    });
    const start = vi.spyOn(bridge, "runtimeStart");

    render(<App />);

    await waitFor(
      () => expect(bridge.nodeAttach).toHaveBeenCalledWith({ source: "seed" }),
      { timeout: 5000 },
    );
    expect(start).not.toHaveBeenCalled();
  }, 15_000);

  it.each([
    [
      "active",
      {
        state: "active",
        started_at: new Date(Date.now() - 86_400_000).toISOString(),
        expires_at: new Date(Date.now() + 6 * 86_400_000).toISOString(),
        remaining_ms: 6 * 86_400_000,
        seed_node_count: 0,
      },
    ],
    [
      "expired",
      {
        state: "expired",
        started_at: new Date(Date.now() - 8 * 86_400_000).toISOString(),
        expires_at: new Date(Date.now() - 86_400_000).toISOString(),
        remaining_ms: 0,
        seed_node_count: 0,
      },
    ],
  ])("试用 %s：空池也不自动准备", async (_name, status) => {
    emptyPool();
    vi.spyOn(bridge, "trialStatus").mockResolvedValue(status as never);

    render(<App />);
    // 正向信号：试用状态已读回并落到到期卡。
    expect(await screen.findByText("试用已到期")).toBeTruthy();

    expect(bridge.nodeAttach).not.toHaveBeenCalled();
  }, 15_000);

  it("试用状态读不到：不自动准备", async () => {
    emptyPool();
    vi.spyOn(bridge, "trialStatus").mockRejectedValue(new Error("no command"));

    render(<App />);
    // 正向信号：状态读不到同样落到到期卡。
    expect(await screen.findByText("试用已到期")).toBeTruthy();

    expect(bridge.nodeAttach).not.toHaveBeenCalled();
  }, 15_000);

  it("池里已有节点：不自动准备", async () => {
    // beforeEach 的池里就有一个自有节点。
    const probeAll = vi.spyOn(bridge, "nodeProbeAll").mockResolvedValue({
      runId: "run-1",
      configId: CONFIG_ID,
      total: 1,
      concurrency: 1,
      ignoredNodeIds: [],
    });
    render(<App />);
    // 舞台自动测速批次与自动准备同一副作用 flush：先等它跑过。
    await waitFor(() => expect(probeAll).toHaveBeenCalled());

    expect(bridge.nodeAttach).not.toHaveBeenCalled();
  }, 15_000);

  it("自动准备失败：只尝试一次，不自动重试", async () => {
    emptyPool();
    const status = vi.spyOn(bridge, "defaultProfileStatus");
    // 第一次是启动读默认配置；第二次（自动流程）失败。
    status.mockResolvedValueOnce(profile());
    status.mockRejectedValueOnce({
      code: "NETWORK",
      message: "",
      retryable: true,
    });

    render(<App />);

    expect(await screen.findByText("试用节点没准备好。")).toBeTruthy();
    const callsAfterFail = status.mock.calls.length;
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(status.mock.calls.length).toBe(callsAfterFail);
    expect(bridge.nodeAttach).not.toHaveBeenCalled();
  }, 15_000);
});
