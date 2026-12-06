/** @vitest-environment jsdom */
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { getAgentBridge } from "./agent";
import { AGENT_EVENTS, CONTRACT_VERSION } from "./agent/protocol";
import type {
  ConfigDetail,
  ConfigSummary,
  RuntimeSnapshot,
  RuntimeState,
} from "./agent/protocol";

const CONFIG_ID = "cfg_reconcile";
const SKIP_KEY = "veyl.onboarding.skipped";

const DETAIL: ConfigDetail = {
  config_id: CONFIG_ID,
  name: "浏览器",
  connect_mode: "tun",
  routing_mode: "direct",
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

/** 运行时快照。running 的 `last_transition_at` 故意很旧（= 连接起始时刻），
 *  普通「按时刻判新旧」的刷新会丢弃它；对账必须认。 */
function runtimeSnapshot(state: RuntimeState): RuntimeSnapshot {
  const running = state === "running" || state === "degraded";
  return {
    contract_version: "2.8.0",
    state,
    mode: running ? "tun" : null,
    pid: running ? 4242 : null,
    upstream_version: "1.14.4",
    uptime_seconds: running ? 60 : null,
    config_id: running ? CONFIG_ID : null,
    config_name: running ? DETAIL.name : null,
    node_id: running ? "node_1" : null,
    node_name: running ? "东京 01" : null,
    connected_since: running ? "2026-11-01T00:00:00Z" : null,
    mixed_port: null,
    port_fallback: null,
    latency_ms: null,
    node_latency_ms: null,
    direct_ip: null,
    config_hash: null,
    applied_route_revision: null,
    route_region: null,
    system_proxy_enabled: false,
    system_dns: null,
    health: {
      contract_version: "2.8.0",
      process: running,
      clash_api: false,
      data_plane: running,
      exit_ip: null,
      consecutive_failures: 0,
      checked_at: new Date().toISOString(),
    },
    traffic: null,
    connections: null,
    restart_count: 0,
    last_error: null,
    last_transition_at: running
      ? "2026-11-01T00:00:00Z"
      : new Date().toISOString(),
  } as unknown as RuntimeSnapshot;
}

function emitStateChanged(
  from: RuntimeState,
  to: RuntimeState,
  event: string,
  snapshot: RuntimeSnapshot,
) {
  act(() => {
    (
      bridge as unknown as { emit: (event: unknown) => void }
    ).emit({
      name: AGENT_EVENTS.runtimeStateChanged,
      payload: {
        contract_version: CONTRACT_VERSION,
        from,
        to,
        event,
        pid: snapshot.pid ?? null,
        upstream_version: null,
        reason: event === "crash" ? "runtime_exited" : null,
        error: null,
        snapshot,
        // 用当前时刻：crash 之后 App 会立刻强制对账，emitted_at 不能在未来。
        emitted_at: new Date().toISOString(),
      },
    });
  });
}

beforeEach(() => {
  Object.defineProperty(bridge, "mode", { value: "tauri", configurable: true });
  Object.defineProperty(window, "innerWidth", {
    value: 1440,
    configurable: true,
  });
  localStorage.setItem(SKIP_KEY, "1");
  vi.spyOn(bridge, "configList").mockResolvedValue({
    configs: [SUMMARY],
    active_config_id: CONFIG_ID,
  });
  vi.spyOn(bridge, "configDetail").mockResolvedValue(DETAIL);
  vi.spyOn(bridge, "getRuntimeSnapshot").mockResolvedValue(null);
  vi.spyOn(bridge, "getDeepSeekKey").mockResolvedValue({
    masked: null,
    verified: false,
    validation: "unverified",
  });
  vi.spyOn(bridge, "llmProviderList").mockResolvedValue({
    providers: [],
    activeProviderId: null,
  });
});

afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.restoreAllMocks();
  if (modeDescriptor) Object.defineProperty(bridge, "mode", modeDescriptor);
  if (widthDescriptor) {
    Object.defineProperty(window, "innerWidth", widthDescriptor);
  }
});

describe("运行时状态对账", () => {
  it("crash 误报后强制对账：旧 last_transition_at 的 running 快照把舞台拉回已连接", async () => {
    render(<App />);
    expect(
      await screen.findByRole("button", { name: "连接节点" }),
    ).toBeTruthy();

    // 先是已连接。
    emitStateChanged("idle", "running", "process_ready", runtimeSnapshot("running"));
    expect(
      await screen.findByRole("button", { name: "断开连接" }),
    ).toBeTruthy();

    // Host 误报 crash（事件说 idle），但服务端快照说隧道还在跑。
    // 快照的 last_transition_at 是连接起始时刻，比本地 idle 标记旧——
    // 这正是「界面断开、内核在跑」过去纠正不回来的地方。
    vi.mocked(bridge.getRuntimeSnapshot).mockResolvedValue(
      runtimeSnapshot("running"),
    );
    await act(async () => {
      await new Promise((resolve) => window.setTimeout(resolve, 5));
    });
    emitStateChanged("running", "idle", "crash", runtimeSnapshot("idle"));

    await waitFor(() =>
      expect(screen.getByRole("button", { name: "断开连接" })).toBeTruthy(),
    );
    expect(screen.queryByRole("button", { name: "连接节点" })).toBeNull();
  });
});
