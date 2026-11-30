/** @vitest-environment jsdom */
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  AgentBridge,
  NodeRefreshClassResult,
  NodeRefreshReport,
} from "../agent/bridge";
import { AGENT_EVENTS, CONTRACT_VERSION } from "../agent/protocol";
import type { AgentEvent, NodeRefreshSource } from "../agent/protocol";
import { useNodeRefresh } from "./useNodeRefresh";

afterEach(cleanup);

type Listener = (event: AgentEvent) => void;

function makeBridge(nodeRefreshAll: AgentBridge["nodeRefreshAll"]) {
  const listeners = new Set<Listener>();
  const bridge = {
    mode: "mock",
    subscribe(listener: Listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    nodeRefreshSettingsGet: vi.fn(async () => ({
      interval_minutes: 360 as const,
      servers_enabled: true,
      seed_enabled: true,
      subscriptions_enabled: true,
    })),
    nodeRefreshSettingsSet: vi.fn(async (patch: Record<string, boolean>) => ({
      interval_minutes: 360 as const,
      servers_enabled: true,
      seed_enabled: true,
      subscriptions_enabled: true,
      ...patch,
    })),
    nodeRefreshAll,
  } as unknown as AgentBridge;
  const emit = (event: AgentEvent) => {
    for (const listener of listeners) listener(event);
  };
  return { bridge, emit };
}

function classResult(
  state: NodeRefreshClassResult["state"],
  over: Partial<NodeRefreshClassResult> = {},
): NodeRefreshClassResult {
  return { state, reason: null, node_count: 0, added: 0, removed: 0, ...over };
}

function report(over: Partial<NodeRefreshReport> = {}): NodeRefreshReport {
  return {
    run_id: "nrf_0000000000000001",
    trigger: "manual",
    started_at: "",
    finished_at: "",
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

function progress(
  runId: string,
  source: NodeRefreshSource,
  phase: "started" | "finished",
  result?: NodeRefreshClassResult,
  trigger: "manual" | "scheduled" = "manual",
  emittedAt = "",
): AgentEvent {
  return {
    name: AGENT_EVENTS.nodeRefreshProgress,
    payload: {
      contract_version: CONTRACT_VERSION,
      run_id: runId,
      trigger,
      source,
      phase,
      state: result?.state ?? null,
      reason: result?.reason ?? null,
      node_count: result?.node_count ?? 0,
      added: result?.added ?? 0,
      removed: result?.removed ?? 0,
      changed: null,
      failed: null,
      emitted_at: emittedAt,
    },
  };
}

describe("useNodeRefresh", () => {
  it("挂载时读一次设置开关", async () => {
    const { bridge } = makeBridge(vi.fn(async () => report()));
    const { result } = renderHook(() => useNodeRefresh(bridge));

    await waitFor(() => expect(result.current.settings).not.toBeNull());
    expect(result.current.settings?.servers_enabled).toBe(true);
    expect(result.current.hasRound).toBe(false);
  });

  it("手动同步：用命令返回落地四类结果与总结", async () => {
    const onServersSynced = vi.fn();
    const { bridge } = makeBridge(vi.fn(async () => report()));
    const { result } = renderHook(() =>
      useNodeRefresh(bridge, { onServersSynced }),
    );

    await act(async () => {
      await result.current.sync();
    });

    expect(result.current.rows.servers.result?.state).toBe("updated");
    expect(result.current.rows.seed.result?.state).toBe("unchanged");
    expect(result.current.hasRound).toBe(true);
    expect(result.current.summary).toEqual({
      kind: "updated",
      added: 2,
      removed: 0,
    });
    expect(onServersSynced).toHaveBeenCalledTimes(1);
  });

  it("撞上后台轮：先显示后台同步中，等事件补齐再收尾", async () => {
    const { bridge, emit } = makeBridge(
      vi.fn(async () => inFlightReport("nrf_00000000000000ff")),
    );
    const { result } = renderHook(() => useNodeRefresh(bridge));

    await act(async () => {
      await result.current.sync();
    });
    expect(result.current.background).toBe(true);
    expect(result.current.summary).toEqual({ kind: "background" });

    act(() => {
      emit(progress("nrf_00000000000000ff", "servers", "finished", classResult("updated", { node_count: 1, added: 1 })));
    });
    expect(result.current.rows.servers.result?.state).toBe("updated");

    act(() => {
      emit(progress("nrf_00000000000000ff", "subscriptions", "finished", classResult("skipped", { reason: "no_subscriptions" })));
    });
    await waitFor(() => expect(result.current.active).toBe(false));
    await waitFor(() =>
      expect(result.current.summary).toEqual({
        kind: "updated",
        added: 1,
        removed: 0,
      }),
    );
  });

  it("页面开着时，定时轮原地更新", async () => {
    const { bridge, emit } = makeBridge(vi.fn(async () => report()));
    const { result } = renderHook(() => useNodeRefresh(bridge));

    act(() => {
      emit(progress("nrf_00000000000000aa", "servers", "started", undefined, "scheduled"));
    });
    expect(result.current.active).toBe(true);
    expect(result.current.background).toBe(true);
    expect(result.current.rows.servers.phase).toBe("running");

    act(() => {
      emit(progress("nrf_00000000000000aa", "servers", "finished", classResult("unchanged"), "scheduled"));
    });
    act(() => {
      emit(progress("nrf_00000000000000aa", "subscriptions", "finished", classResult("skipped", { reason: "no_subscriptions" }), "scheduled"));
    });

    await waitFor(() => expect(result.current.active).toBe(false));
    expect(result.current.rows.servers.result?.state).toBe("unchanged");
    await waitFor(() =>
      expect(result.current.summary).toEqual({ kind: "unchanged" }),
    );
  });

  it("定时轮拼的报告用本轮事件时间，不沿用上一轮", async () => {
    const { bridge, emit } = makeBridge(
      vi.fn(async () =>
        report({
          run_id: "nrf_00000000000000a1",
          started_at: "2026-01-01T00:00:00Z",
          finished_at: "2026-01-01T00:00:10Z",
        }),
      ),
    );
    const { result } = renderHook(() => useNodeRefresh(bridge));

    await act(async () => {
      await result.current.sync();
    });
    expect(result.current.report?.finished_at).toBe("2026-01-01T00:00:10Z");

    act(() => {
      emit(
        progress(
          "nrf_00000000000000b2",
          "servers",
          "started",
          undefined,
          "scheduled",
          "2026-01-02T00:00:00Z",
        ),
      );
    });
    act(() => {
      emit(
        progress(
          "nrf_00000000000000b2",
          "subscriptions",
          "finished",
          classResult("skipped", { reason: "no_subscriptions" }),
          "scheduled",
          "2026-01-02T00:00:05Z",
        ),
      );
    });

    await waitFor(() =>
      expect(result.current.report?.run_id).toBe("nrf_00000000000000b2"),
    );
    expect(result.current.report?.started_at).toBe("2026-01-02T00:00:00Z");
    expect(result.current.report?.finished_at).toBe("2026-01-02T00:00:05Z");
  });

  it("开关写失败记错误，成功则以返回值为准", async () => {
    const { bridge } = makeBridge(vi.fn(async () => report()));
    const { result } = renderHook(() => useNodeRefresh(bridge));

    await waitFor(() => expect(result.current.settings).not.toBeNull());
    await act(async () => {
      await result.current.setEnabled("seed_enabled", false);
    });
    expect(result.current.settings?.seed_enabled).toBe(false);

    (
      bridge.nodeRefreshSettingsSet as unknown as ReturnType<typeof vi.fn>
    ).mockRejectedValueOnce({ code: "INTERNAL", message: "" });
    await act(async () => {
      await result.current.setEnabled("servers_enabled", false);
    });
    expect(result.current.settingsError).not.toBeNull();
    // 失败不改本地值。
    expect(result.current.settings?.servers_enabled).toBe(true);
  });
});
