/** @vitest-environment jsdom */
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentBridge } from "../agent/bridge";
import type {
  AgentEvent,
  ConfigDetail,
  ConfigSummary,
  Layout,
  RuntimeSnapshot,
  RuntimeState,
} from "../agent/protocol";
import { AGENT_EVENTS, CONTRACT_VERSION } from "../agent/protocol";
import { isHelperPermissionReason, useVpnSession } from "./useVpnSession";
import type { ActionResult } from "./useVpnSession";

afterEach(() => {
  cleanup();
  localStorage.clear();
});

// 事件时刻从当前时间往前推，避免写死日期在不同时区跑成「未来事件」。
const STALE_AT = Date.now() - 120_000;
let runtimeClock = Date.now() - 60_000;

function runtimeSnapshot(state: RuntimeState, at = runtimeClock): RuntimeSnapshot {
  return {
    state,
    config_id: state === "running" || state === "degraded" ? "cfg_1" : null,
    last_transition_at: new Date(at).toISOString(),
  } as RuntimeSnapshot;
}

function stateEvent(from: RuntimeState, to: RuntimeState): AgentEvent {
  runtimeClock += 1000;
  return {
    name: AGENT_EVENTS.runtimeStateChanged,
    payload: {
      contract_version: CONTRACT_VERSION,
      from,
      to,
      event:
        to === "running"
          ? "process_ready"
          : to === "stopping"
            ? "stop_req"
            : "stopped",
      pid: null,
      upstream_version: null,
      reason: null,
      error: null,
      snapshot: runtimeSnapshot(to),
      emitted_at: new Date(runtimeClock).toISOString(),
    },
  };
}

function configChangedEvent(): AgentEvent {
  return {
    name: AGENT_EVENTS.configChanged,
    payload: {
      contract_version: CONTRACT_VERSION,
      change: "updated",
      config_id: "cfg_1",
      config: null,
      active_config_id: null,
      emitted_at: new Date(runtimeClock).toISOString(),
    },
  };
}

function healthEvent(): AgentEvent {
  return {
    name: AGENT_EVENTS.runtimeHealthChanged,
    payload: {
      contract_version: CONTRACT_VERSION,
      health: {
        contract_version: CONTRACT_VERSION,
        process: true,
        clash_api: true,
        data_plane: true,
        exit_ip: "203.0.113.9",
        consecutive_failures: 0,
        checked_at: "",
      },
      emitted_at: "",
    },
  };
}

/** 快照永远不回来，顺便数一数被拉了几次。 */
function makeBridge() {
  const bus: { emit: ((event: AgentEvent) => void) | null } = { emit: null };
  const calls = { snapshots: 0 };
  const bridge = {
    subscribe: (listener: (event: AgentEvent) => void) => {
      bus.emit = listener;
      return () => {
        bus.emit = null;
      };
    },
    configList: async () => ({ configs: [], active_config_id: null }),
    getRuntimeSnapshot: () => {
      calls.snapshots += 1;
      return new Promise<RuntimeSnapshot | null>(() => {});
    },
  } as unknown as AgentBridge;
  return { bridge, bus, calls };
}

describe("useVpnSession 状态迁移", () => {
  /** 挂载时的快照立即返回，之后可随时改成本次用例需要的陈旧值。 */
  function makeSnapshotBridge(initial: RuntimeSnapshot | null = null) {
    const bus: { emit: ((event: AgentEvent) => void) | null } = { emit: null };
    const calls = { snapshots: 0 };
    let next = initial;
    const bridge = {
      subscribe: (listener: (event: AgentEvent) => void) => {
        bus.emit = listener;
        return () => {
          bus.emit = null;
        };
      },
      configList: async () => ({ configs: [], active_config_id: null }),
      getRuntimeSnapshot: async () => {
        calls.snapshots += 1;
        return next;
      },
      runtimeStop: async () => undefined,
    } as unknown as AgentBridge;
    return {
      bridge,
      bus,
      calls,
      setSnapshot: (snap: RuntimeSnapshot | null) => {
        next = snap;
      },
    };
  }

  it("收到 runtimeStateChanged 时 connection 立即切换，不等快照", () => {
    const { bridge, bus } = makeBridge();
    const { result } = renderHook(() => useVpnSession(bridge, false));
    expect(result.current.connection).toBe("idle");

    act(() => bus.emit?.(stateEvent("idle", "starting")));
    expect(result.current.connection).toBe("starting");

    act(() => bus.emit?.(stateEvent("starting", "running")));
    expect(result.current.connection).toBe("connected");

    act(() => bus.emit?.(stateEvent("running", "failed")));
    expect(result.current.connection).toBe("idle");
  });

  it("断开后的 refreshReal 不会用滞后 running 快照把连接态改回已连接", async () => {
    const { bridge, bus, calls, setSnapshot } = makeSnapshotBridge();
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.loading).toBe(false));

    act(() => bus.emit?.(stateEvent("idle", "starting")));
    act(() => bus.emit?.(stateEvent("starting", "running")));
    act(() => bus.emit?.(stateEvent("running", "stopping")));
    act(() => bus.emit?.(stateEvent("stopping", "idle")));
    expect(result.current.connection).toBe("idle");

    // 改名 / 重新读取触发的 refreshReal 拿到的仍是 running。
    setSnapshot(runtimeSnapshot("running", STALE_AT));
    act(() => bus.emit?.(configChangedEvent()));
    await waitFor(() => expect(calls.snapshots).toBe(2));
    expect(result.current.connection).toBe("idle");
  });

  it("已连接时 refreshReal 拿到滞后 idle 快照也不会改回未连接", async () => {
    const { bridge, bus, calls, setSnapshot } = makeSnapshotBridge();
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.loading).toBe(false));

    act(() => bus.emit?.(stateEvent("idle", "starting")));
    act(() => bus.emit?.(stateEvent("starting", "running")));
    expect(result.current.connection).toBe("connected");

    setSnapshot(runtimeSnapshot("idle", STALE_AT));
    act(() => bus.emit?.(configChangedEvent()));
    await waitFor(() => expect(calls.snapshots).toBe(2));
    expect(result.current.connection).toBe("connected");
  });

  it("对账：服务端快照说已断开时，界面从已连接翻回未连接", async () => {
    const { bridge } = makeSnapshotBridge(runtimeSnapshot("running"));
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.connection).toBe("connected"));

    // 外部终止：事件可能没到，对账快照虽然时刻更旧，但它是服务端刚给的事实。
    act(() => result.current.reconcile(runtimeSnapshot("idle", STALE_AT)));

    expect(result.current.connection).toBe("idle");
    expect(result.current.connectedConfigId).toBeNull();
  });

  it("对账：服务端快照说在跑时，界面从未连接纠正为已连接（旧时刻也认）", async () => {
    const { bridge } = makeSnapshotBridge(runtimeSnapshot("idle"));
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current.connection).toBe("idle");

    // 事件丢失 / 启动接手撞上 IPC 抖动：快照时刻（连接起始）比本地标记旧，
    // 普通刷新会按陈旧数据丢弃，对账必须认。
    act(() => result.current.reconcile(runtimeSnapshot("running", STALE_AT)));

    expect(result.current.connection).toBe("connected");
    expect(result.current.connectedConfigId).toBe("cfg_1");
  });

  it("断开在途时对账不把界面推回已连接", async () => {
    const { bridge } = makeSnapshotBridge(runtimeSnapshot("running"));
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.connection).toBe("connected"));

    const gate = deferred<void>();
    (bridge as unknown as { runtimeStop: unknown }).runtimeStop = vi.fn(
      () => gate.promise,
    );
    act(() => {
      void result.current.stop();
    });
    await waitFor(() => expect(result.current.connection).toBe("stopping"));

    act(() => result.current.reconcile(runtimeSnapshot("running")));
    expect(result.current.connection).toBe("stopping");

    await act(async () => {
      gate.resolve();
    });
    await waitFor(() => expect(result.current.connection).toBe("idle"));
  });

  it("服务器改名就地更新节点名，不重拉配置详情", async () => {
    const bus: { emit: ((event: AgentEvent) => void) | null } = { emit: null };
    let detailCalls = 0;
    const bridge = {
      subscribe: (listener: (event: AgentEvent) => void) => {
        bus.emit = listener;
        return () => {
          bus.emit = null;
        };
      },
      configList: async () => ({ configs: [], active_config_id: CONFIG_ID }),
      configDetail: async () => {
        detailCalls += 1;
        return startDetail("tun");
      },
      getRuntimeSnapshot: async () => runtimeSnapshot("idle"),
    } as unknown as AgentBridge;

    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(detailCalls).toBe(1);
    expect(result.current.activeConfig?.nodes[0]?.name).toBe("东京 01");

    act(() =>
      bus.emit?.({
        name: AGENT_EVENTS.myServerRenamed,
        payload: {
          contract_version: CONTRACT_VERSION,
          server_id: "srv_1",
          name: "改后的名字",
          local_node_id: "node_1",
          emitted_at: new Date().toISOString(),
        },
      }),
    );

    await waitFor(() =>
      expect(result.current.activeConfig?.nodes[0]?.name).toBe("改后的名字"),
    );
    // 就地替换，没有退化成重拉。
    expect(detailCalls).toBe(1);
  });

  it("改名事件没有本地节点时什么都不做：activeConfig 引用不变", async () => {
    const bus: { emit: ((event: AgentEvent) => void) | null } = { emit: null };
    const bridge = {
      subscribe: (listener: (event: AgentEvent) => void) => {
        bus.emit = listener;
        return () => {
          bus.emit = null;
        };
      },
      configList: async () => ({ configs: [], active_config_id: CONFIG_ID }),
      configDetail: async () => startDetail("tun"),
      getRuntimeSnapshot: async () => runtimeSnapshot("idle"),
    } as unknown as AgentBridge;

    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.loading).toBe(false));
    const before = result.current.activeConfig;

    act(() =>
      bus.emit?.({
        name: AGENT_EVENTS.myServerRenamed,
        payload: {
          contract_version: CONTRACT_VERSION,
          server_id: "srv_1",
          name: "没有节点的名字",
          local_node_id: null,
          emitted_at: new Date().toISOString(),
        },
      }),
    );

    expect(result.current.activeConfig).toBe(before);
  });

  it("乱序到达时先到的 idle 事件收尾，迟到的 stopping 不会卡住界面", () => {
    const { bridge, bus } = makeBridge();
    const { result } = renderHook(() => useVpnSession(bridge, false));

    act(() => bus.emit?.(stateEvent("idle", "starting")));
    act(() => bus.emit?.(stateEvent("starting", "running")));
    expect(result.current.connection).toBe("connected");

    const stopping = stateEvent("running", "stopping");
    const idle = stateEvent("stopping", "idle");
    act(() => bus.emit?.(idle));
    expect(result.current.connection).toBe("idle");

    act(() => bus.emit?.(stopping));
    expect(result.current.connection).toBe("idle");
  });

  it("stop() 成功后迟到的 stopping 事件不会把界面卡在正在断开", async () => {
    const { bridge, bus } = makeSnapshotBridge();
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.loading).toBe(false));

    act(() => bus.emit?.(stateEvent("idle", "starting")));
    act(() => bus.emit?.(stateEvent("starting", "running")));
    expect(result.current.connection).toBe("connected");

    await act(async () => {
      await result.current.stop();
    });
    expect(result.current.connection).toBe("idle");

    act(() => bus.emit?.(stateEvent("running", "stopping")));
    expect(result.current.connection).toBe("idle");
  });

  it("健康事件与状态迁移都不再拉全量快照（事件自带快照）", async () => {
    const { bridge, bus, calls } = makeBridge();
    renderHook(() => useVpnSession(bridge, false));
    // 只有挂载时 refreshReal 拉一次。
    await waitFor(() => expect(calls.snapshots).toBe(1));

    act(() => bus.emit?.(healthEvent()));
    expect(calls.snapshots).toBe(1);

    act(() => bus.emit?.(healthEvent()));
    expect(calls.snapshots).toBe(1);

    act(() => bus.emit?.(stateEvent("idle", "starting")));
    expect(calls.snapshots).toBe(1);
  });
});

const CONFIG_ID = "cfg_1";

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

function startDetail(mode: "tun" | "system_proxy"): ConfigDetail {
  return {
    config_id: CONFIG_ID,
    name: "测试配置",
    connect_mode: mode,
    routing_mode: "proxy_all",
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
}

function startSummary(mode: "tun" | "system_proxy"): ConfigSummary {
  const detail = startDetail(mode);
  return {
    config_id: detail.config_id,
    name: detail.name,
    connect_mode: detail.connect_mode,
    routing_mode: detail.routing_mode,
    node_count: detail.node_count,
    listen_port: detail.listen_port,
    is_active: detail.is_active,
    current_node_id: detail.current_node_id,
    created_at: detail.created_at,
    updated_at: detail.updated_at,
    last_used_at: detail.last_used_at,
  };
}

function makeStartBridge(
  mode: "tun" | "system_proxy",
  {
    needsAdmin = false,
    runtimeStart,
  }: { needsAdmin?: boolean; runtimeStart?: () => Promise<unknown> } = {},
) {
  return {
    subscribe: () => () => {},
    configList: async () => ({ configs: [startSummary(mode)], active_config_id: CONFIG_ID }),
    configDetail: async () => startDetail(mode),
    getRuntimeSnapshot: async () => null,
    runtimeStart: vi.fn(runtimeStart ?? (async () => ({}))),
    runtimeStop: vi.fn(async () => ({})),
    tunHelperInfo: vi.fn(async () => ({
      runningBuild: "2026.11.1",
      expectedBuild: "2026.11.1",
      stale: needsAdmin,
      state: needsAdmin ? ("stale" as const) : ("running" as const),
      needsAdminRestart: needsAdmin,
      registration: "enabled" as const,
    })),
    osPlatform: vi.fn(async () => "macos" as const),
    tunServiceStatus: vi.fn(async () => ({ installed: true, running: true, stale: false })),
  } as unknown as AgentBridge;
}

/** 拿得到事件回调的启动桥，用来模拟 start 挂起期间的后端事件。 */
function makeEventedStartBridge(
  mode: "tun" | "system_proxy",
  options: { needsAdmin?: boolean; runtimeStart?: () => Promise<unknown> } = {},
) {
  const bridge = makeStartBridge(mode, options);
  let emit: ((event: AgentEvent) => void) | null = null;
  (
    bridge as unknown as {
      subscribe: (listener: (event: AgentEvent) => void) => () => void;
    }
  ).subscribe = (listener) => {
    emit = listener;
    return () => {
      emit = null;
    };
  };
  return { bridge, emit: (event: AgentEvent) => emit?.(event) };
}

describe("连接前告知后台组件授权", () => {
  it("接管全部流量需要授权时，准备提示先出现并一直显示到连接返回", async () => {
    const gate = deferred<unknown>();
    const bridge = makeStartBridge("tun", {
      needsAdmin: true,
      runtimeStart: () => gate.promise,
    });
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let pending!: Promise<ActionResult>;
    act(() => {
      pending = result.current.start();
    });

    // 后端这一步会卡在系统弹窗上：弹窗期间提示必须一直在。
    await waitFor(() => expect(result.current.preparingHelper).toBe(true));
    expect(bridge.runtimeStart).toHaveBeenCalledTimes(1);

    await act(async () => {
      gate.resolve({});
      await pending;
    });
    expect(result.current.preparingHelper).toBe(false);
  });

  it("不需要授权时不显示准备提示", async () => {
    const bridge = makeStartBridge("tun");
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let result_: ActionResult | undefined;
    await act(async () => {
      result_ = await result.current.start();
    });

    expect(result_?.ok).toBe(true);
    expect(bridge.tunHelperInfo).toHaveBeenCalledTimes(1);
    expect(result.current.preparingHelper).toBe(false);
  });

  it("代理模式不查后台组件，也不显示准备提示", async () => {
    const bridge = makeStartBridge("system_proxy", { needsAdmin: true });
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    await act(async () => {
      await result.current.start();
    });

    expect(bridge.tunHelperInfo).not.toHaveBeenCalled();
    expect(result.current.preparingHelper).toBe(false);
  });

  it("需要管理员授权时把原因交给界面弹引导", async () => {
    const bridge = makeStartBridge("tun", {
      needsAdmin: true,
      runtimeStart: async () => {
        throw {
          code: "PRECONDITION_FAILED",
          message: "需要你在「系统设置 › 登录项与扩展」里允许 Veyl 的后台助手",
          details: { reason: "tun_denied" },
        };
      },
    });
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let result_: ActionResult | undefined;
    await act(async () => {
      result_ = await result.current.start();
    });

    expect(result_).toEqual({ ok: false, reason: "tun_denied" });
    expect(result.current.preparingHelper).toBe(false);
    expect(result.current.connection).toBe("idle");
  });

  it("取消管理员授权只给普通重试提示，不弹去系统设置的引导", async () => {
    const bridge = makeStartBridge("tun", {
      runtimeStart: async () => {
        throw {
          code: "PRECONDITION_FAILED",
          message: "需要管理员授权",
          details: { reason: "helper_admin_cancelled" },
        };
      },
    });
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let result_: ActionResult | undefined;
    await act(async () => {
      result_ = await result.current.start();
    });

    expect(result_).toEqual({
      ok: false,
      message: "这次没有授权，可以再试一次。",
      reason: "helper_admin_cancelled",
    });
    expect(isHelperPermissionReason("helper_admin_cancelled")).toBe(false);
  });

  it("用户取消授权只给普通重试提示，不弹去系统设置的引导", async () => {
    const bridge = makeStartBridge("tun", {
      runtimeStart: async () => {
        throw {
          code: "USER_CANCELLED",
          message: "已取消",
          details: { reason: "user_cancelled" },
        };
      },
    });
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let result_: ActionResult | undefined;
    await act(async () => {
      result_ = await result.current.start();
    });

    expect(result_).toEqual({
      ok: false,
      message: "这次没有授权，可以再试一次。",
      reason: "user_cancelled",
    });
    expect(isHelperPermissionReason("user_cancelled")).toBe(false);
  });

  it("组件缺失且没有等批准：原因照旧带回，但不弹引导", async () => {
    const bridge = makeStartBridge("tun", {
      runtimeStart: async () => {
        throw {
          code: "PRECONDITION_FAILED",
          message: "安装后台助手失败",
          details: { reason: "helper_missing" },
        };
      },
    });
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let result_: ActionResult | undefined;
    await act(async () => {
      result_ = await result.current.start();
    });

    // 原因照旧带回界面：它决定用户该做什么，不能被换成「去点允许」。
    expect(result_).toEqual({
      ok: false,
      message: "安装后台助手失败，可以再试一次。",
      reason: "helper_missing",
    });
    expect(isHelperPermissionReason("helper_missing")).toBe(false);
    expect(isHelperPermissionReason("dev_unbundled")).toBe(false);
    expect(isHelperPermissionReason("tun_denied")).toBe(true);
  });

  it("文件校验失败仍然只报文案，不弹引导", async () => {
    const bridge = makeStartBridge("tun", {
      runtimeStart: async () => {
        throw {
          code: "PRECONDITION_FAILED",
          message: "后台组件文件不可用，请重新安装 Veyl。代理模式与直连仍可用。",
          details: { reason: "helper_file_invalid" },
        };
      },
    });
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let result_: ActionResult | undefined;
    await act(async () => {
      result_ = await result.current.start();
    });

    expect(result_?.ok).toBe(false);
    expect(result_?.reason).toBe("helper_file_invalid");
    expect(result_?.message).toContain("重新安装");
  });

  it("helper_missing 且后台助手在等批准：切成授权引导", async () => {
    const bridge = makeStartBridge("tun", {
      runtimeStart: async () => {
        throw {
          code: "PRECONDITION_FAILED",
          message: "安装后台助手失败",
          details: { reason: "helper_missing" },
        };
      },
    });
    (bridge as unknown as { tunHelperInfo: unknown }).tunHelperInfo = vi.fn(async () => ({
      runningBuild: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "not_running" as const,
      needsAdminRestart: false,
      registration: "requires_approval" as const,
    }));
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let result_: ActionResult | undefined;
    await act(async () => {
      result_ = await result.current.start();
    });

    // 原因换成引导路径的决定项，界面据此弹「允许后台助手」。
    expect(result_).toEqual({ ok: false, reason: "helper_requires_approval" });
    expect(isHelperPermissionReason(result_?.reason)).toBe(true);
    expect(bridge.tunHelperInfo).toHaveBeenCalledTimes(2);
  });

  it("helper_missing 但文件校验失败：即使注册在等批准也不弹引导", async () => {
    const bridge = makeStartBridge("tun", {
      runtimeStart: async () => {
        throw {
          code: "PRECONDITION_FAILED",
          message: "后台组件文件不可用，请重新安装 Veyl。",
          details: { reason: "helper_missing" },
        };
      },
    });
    (bridge as unknown as { tunHelperInfo: unknown }).tunHelperInfo = vi.fn(async () => ({
      runningBuild: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "file_invalid" as const,
      needsAdminRestart: false,
      registration: "requires_approval" as const,
    }));
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let result_: ActionResult | undefined;
    await act(async () => {
      result_ = await result.current.start();
    });

    expect(result_?.ok).toBe(false);
    expect(result_?.reason).toBe("helper_missing");
    expect(isHelperPermissionReason(result_?.reason)).toBe(false);
  });

  it("Windows：后台服务未运行也切成授权引导", async () => {
    const bridge = makeStartBridge("tun", {
      runtimeStart: async () => {
        throw {
          code: "PRECONDITION_FAILED",
          message: "安装后台助手失败",
          details: { reason: "helper_missing" },
        };
      },
    });
    (bridge as unknown as { osPlatform: unknown }).osPlatform = vi.fn(
      async () => "windows",
    );
    (bridge as unknown as { tunServiceStatus: unknown }).tunServiceStatus = vi.fn(
      async () => ({ installed: true, running: false, stale: false }),
    );
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let result_: ActionResult | undefined;
    await act(async () => {
      result_ = await result.current.start();
    });

    expect(result_).toEqual({ ok: false, reason: "helper_requires_approval" });
    // 连接前预检查一次服务三态，helper_missing 引导再查一次。
    expect(bridge.tunServiceStatus).toHaveBeenCalledTimes(2);
  });

  it("Windows：服务在跑但二进制过期（或 pin 失配）时不发起连接，直接进更新流程", async () => {
    const bridge = makeStartBridge("tun", {
      runtimeStart: async () => {
        throw new Error("服务过期时不应真的发起连接");
      },
    });
    (bridge as unknown as { osPlatform: unknown }).osPlatform = vi.fn(
      async () => "windows",
    );
    (bridge as unknown as { tunServiceStatus: unknown }).tunServiceStatus = vi.fn(
      async () => ({ installed: true, running: true, stale: true }),
    );
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let result_: ActionResult | undefined;
    await act(async () => {
      result_ = await result.current.start();
    });

    // 不进 runtimeStart：旧服务会直接拒绝哈希不符的客户端。
    expect(bridge.runtimeStart).not.toHaveBeenCalled();
    expect(result_).toEqual({
      ok: false,
      reason: "helper_requires_approval",
      readiness: "update",
    });
    expect(isHelperPermissionReason(result_?.reason)).toBe(true);
    expect(result.current.connection).toBe("idle");
    expect(result.current.checkingHelper).toBe(false);
  });

  it("新 Host readiness=update：连接前不发起 runtimeStart", async () => {
    const bridge = makeStartBridge("tun");
    (bridge as unknown as { tunHelperInfo: unknown }).tunHelperInfo = vi.fn(
      async () => ({
        runningBuild: "2026.11.1",
        expectedBuild: "2026.11.1",
        stale: true,
        state: "stale" as const,
        needsAdminRestart: false,
        registration: "enabled" as const,
        readiness: "update" as const,
      }),
    );
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let result_: ActionResult | undefined;
    await act(async () => {
      result_ = await result.current.start();
    });

    expect(bridge.runtimeStart).not.toHaveBeenCalled();
    expect(bridge.tunServiceStatus).not.toHaveBeenCalled();
    expect(result_).toEqual({
      ok: false,
      reason: "helper_requires_approval",
      readiness: "update",
    });
  });

  it("Windows：哈希拒绝（服务断开不回包）后重查 stale，转成更新引导", async () => {
    const bridge = makeStartBridge("tun", {
      runtimeStart: async () => {
        throw {
          code: "PRECONDITION_FAILED",
          message: "与 Veyl 特权服务的连接失败",
          details: { reason: "tun_start_failed", local_code: "transport_error" },
        };
      },
    });
    (bridge as unknown as { osPlatform: unknown }).osPlatform = vi.fn(
      async () => "windows",
    );
    // 预检时状态还正常；连接时服务端拒绝了哈希——失败后重查才看到 stale。
    (bridge as unknown as { tunServiceStatus: unknown }).tunServiceStatus = vi
      .fn()
      .mockResolvedValueOnce({ installed: true, running: true, stale: false })
      .mockResolvedValue({ installed: true, running: true, stale: true });
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let result_: ActionResult | undefined;
    await act(async () => {
      result_ = await result.current.start();
    });

    expect(bridge.runtimeStart).toHaveBeenCalledTimes(1);
    expect(result_).toEqual({
      ok: false,
      reason: "helper_requires_approval",
      readiness: "update",
    });
    expect(isHelperPermissionReason(result_?.reason)).toBe(true);
  });

  it("Windows：服务不 stale 时哈希拒绝仍按普通错误，不误引导", async () => {
    const bridge = makeStartBridge("tun", {
      runtimeStart: async () => {
        throw {
          code: "PRECONDITION_FAILED",
          message: "与 Veyl 特权服务的连接失败",
          details: { reason: "tun_start_failed", local_code: "transport_error" },
        };
      },
    });
    (bridge as unknown as { osPlatform: unknown }).osPlatform = vi.fn(
      async () => "windows",
    );
    (bridge as unknown as { tunServiceStatus: unknown }).tunServiceStatus = vi.fn(
      async () => ({ installed: true, running: true, stale: false }),
    );
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let result_: ActionResult | undefined;
    await act(async () => {
      result_ = await result.current.start();
    });

    expect(result_?.ok).toBe(false);
    expect(result_?.reason).toBe("tun_start_failed");
    expect(isHelperPermissionReason(result_?.reason)).toBe(false);
  });

  it("取不到平台：回退 macOS 的注册判断，引导不丢", async () => {
    const bridge = makeStartBridge("tun", {
      runtimeStart: async () => {
        throw {
          code: "PRECONDITION_FAILED",
          message: "安装后台助手失败",
          details: { reason: "helper_missing" },
        };
      },
    });
    (bridge as unknown as { osPlatform: unknown }).osPlatform = vi.fn(
      async () => {
        throw { code: "INTERNAL", message: "unknown command os_platform" };
      },
    );
    (bridge as unknown as { tunHelperInfo: unknown }).tunHelperInfo = vi.fn(
      async () => ({
        runningBuild: null,
        expectedBuild: "2026.11.1",
        stale: false,
        state: "not_running" as const,
        needsAdminRestart: false,
        registration: "requires_approval" as const,
      }),
    );
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let result_: ActionResult | undefined;
    await act(async () => {
      result_ = await result.current.start();
    });

    expect(result_).toEqual({ ok: false, reason: "helper_requires_approval" });
  });

  it("Windows：服务状态查询失败按普通错误，不弹引导", async () => {
    const bridge = makeStartBridge("tun", {
      runtimeStart: async () => {
        throw {
          code: "PRECONDITION_FAILED",
          message: "安装后台助手失败",
          details: { reason: "helper_missing" },
        };
      },
    });
    (bridge as unknown as { osPlatform: unknown }).osPlatform = vi.fn(
      async () => "windows",
    );
    (bridge as unknown as { tunServiceStatus: unknown }).tunServiceStatus = vi.fn(
      async () => {
        throw { code: "INTERNAL", message: "状态查询不可用" };
      },
    );
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let result_: ActionResult | undefined;
    await act(async () => {
      result_ = await result.current.start();
    });

    expect(result_?.ok).toBe(false);
    expect(result_?.reason).toBe("helper_missing");
    expect(isHelperPermissionReason(result_?.reason)).toBe(false);
    expect(result_?.message).toContain("安装后台助手失败");
  });
});

describe("点击后立即反馈", () => {
  function helperInfo(needsAdmin: boolean) {
    return {
      runningBuild: "2026.11.1",
      expectedBuild: "2026.11.1",
      stale: needsAdmin,
      state: needsAdmin ? ("stale" as const) : ("running" as const),
      needsAdminRestart: needsAdmin,
      registration: "enabled" as const,
    };
  }

  it("点击那一刻就进入连接中，不等后台组件查询返回", async () => {
    const helperGate = deferred<unknown>();
    const bridge = makeStartBridge("tun", { needsAdmin: true });
    (bridge as unknown as { tunHelperInfo: unknown }).tunHelperInfo = vi.fn(
      () => helperGate.promise,
    );

    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let pending!: Promise<ActionResult>;
    act(() => {
      pending = result.current.start();
    });

    // 同步断言：这次调用返回时中间态就应该在了，遮罩下一帧可见。
    expect(result.current.connection).toBe("starting");
    // 授权文案要等查询结果，但「已经点到了」不依赖它。
    expect(result.current.preparingHelper).toBe(false);
    expect(result.current.checkingHelper).toBe(true);
    expect(bridge.runtimeStart).not.toHaveBeenCalled();

    await act(async () => {
      helperGate.resolve(helperInfo(true));
      await pending;
    });
    expect(result.current.checkingHelper).toBe(false);
    expect(bridge.runtimeStart).toHaveBeenCalledTimes(1);
    expect(result.current.connection).toBe("connected");
  });

  it("中间态里再点一次不会发起第二次连接", async () => {
    const gate = deferred<unknown>();
    const bridge = makeStartBridge("tun", { runtimeStart: () => gate.promise });

    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let first!: Promise<ActionResult>;
    let second!: Promise<ActionResult>;
    let secondOutcome: ActionResult | undefined;
    act(() => {
      first = result.current.start();
      second = result.current.start().then((value) => (secondOutcome = value));
    });
    await waitFor(() => expect(bridge.runtimeStart).toHaveBeenCalledTimes(1));

    await act(async () => {
      gate.resolve({});
      await first;
      await second;
    });
    expect(bridge.runtimeStart).toHaveBeenCalledTimes(1);
    expect(result.current.connection).toBe("connected");
    // 重入按成功返回、不带 message：调用方 showActionResult 不会弹成功提示。
    expect(secondOutcome).toEqual({ ok: true });
  });

  it("后台组件查询很慢时保持中间态，查询完再继续连接", async () => {
    const helperGate = deferred<unknown>();
    const gate = deferred<unknown>();
    const bridge = makeStartBridge("tun", {
      needsAdmin: true,
      runtimeStart: () => gate.promise,
    });
    (bridge as unknown as { tunHelperInfo: unknown }).tunHelperInfo = vi.fn(
      () => helperGate.promise,
    );

    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let pending!: Promise<ActionResult>;
    act(() => {
      pending = result.current.start();
    });
    expect(result.current.connection).toBe("starting");
    expect(result.current.checkingHelper).toBe(true);

    await act(async () => {
      helperGate.resolve(helperInfo(true));
    });
    await waitFor(() => expect(result.current.preparingHelper).toBe(true));
    expect(result.current.checkingHelper).toBe(false);
    expect(result.current.connection).toBe("starting");
    await waitFor(() => expect(bridge.runtimeStart).toHaveBeenCalledTimes(1));

    await act(async () => {
      gate.resolve({});
      await pending;
    });
    expect(result.current.checkingHelper).toBe(false);
    expect(result.current.preparingHelper).toBe(false);
  });

  it("前置检查之后的启动失败回到未连接，不会卡在连接中", async () => {
    const helperGate = deferred<unknown>();
    const bridge = makeStartBridge("tun", {
      needsAdmin: true,
      runtimeStart: async () => {
        throw { code: "INTERNAL", message: "启动失败" };
      },
    });
    (bridge as unknown as { tunHelperInfo: unknown }).tunHelperInfo = vi.fn(
      () => helperGate.promise,
    );

    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let pending!: Promise<ActionResult>;
    let outcome: ActionResult | undefined;
    act(() => {
      pending = result.current.start().then((value) => (outcome = value));
    });
    expect(result.current.connection).toBe("starting");

    await act(async () => {
      helperGate.resolve(helperInfo(true));
      await pending;
    });

    expect(outcome?.ok).toBe(false);
    expect(result.current.connection).toBe("idle");
    expect(result.current.preparingHelper).toBe(false);

    // 闸必须在 finally 里释放：失败后还能再发起一次。
    let retry: ActionResult | undefined;
    await act(async () => {
      retry = await result.current.start();
    });
    expect(retry?.ok).toBe(false);
    expect(bridge.runtimeStart).toHaveBeenCalledTimes(2);
    expect(result.current.connection).toBe("idle");
  });

  it("后台组件查询期间取消：不发起连接，状态停在 idle", async () => {
    const helperGate = deferred<unknown>();
    const bridge = makeStartBridge("tun", { needsAdmin: true });
    (bridge as unknown as { tunHelperInfo: unknown }).tunHelperInfo = vi.fn(
      () => helperGate.promise,
    );

    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let pending!: Promise<ActionResult>;
    let outcome: ActionResult | undefined;
    act(() => {
      pending = result.current.start().then((value) => (outcome = value));
    });
    expect(result.current.connection).toBe("starting");
    expect(result.current.checkingHelper).toBe(true);

    let stopped: ActionResult | undefined;
    await act(async () => {
      stopped = await result.current.stop();
    });
    expect(stopped?.ok).toBe(true);
    expect(result.current.connection).toBe("idle");

    await act(async () => {
      helperGate.resolve(helperInfo(true));
      await pending;
    });

    // 主动取消不是失败：不报错，也不再发起连接。
    expect(outcome).toEqual({ ok: true });
    expect(bridge.runtimeStart).not.toHaveBeenCalled();
    expect(result.current.connection).toBe("idle");
    expect(result.current.checkingHelper).toBe(false);
  });

  it("runtimeStart 进行中取消：补一次 runtimeStop，最终 idle", async () => {
    const gate = deferred<unknown>();
    const bridge = makeStartBridge("tun", { runtimeStart: () => gate.promise });

    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let pending!: Promise<ActionResult>;
    let outcome: ActionResult | undefined;
    act(() => {
      pending = result.current.start().then((value) => (outcome = value));
    });
    await waitFor(() => expect(bridge.runtimeStart).toHaveBeenCalledTimes(1));

    await act(async () => {
      await result.current.stop();
    });
    expect(result.current.connection).toBe("idle");

    await act(async () => {
      gate.resolve({});
      await pending;
    });

    // 用户 stop 一次 + 这轮 start 补一次收尾，运行时不会留在跑着的状态。
    expect(bridge.runtimeStop).toHaveBeenCalledTimes(2);
    expect(outcome).toEqual({ ok: true });
    expect(result.current.connection).toBe("idle");
  });

  it("后台组件查询本身失败时照旧连接，不会把中间态挂住", async () => {
    const bridge = makeStartBridge("tun");
    (bridge as unknown as { tunHelperInfo: unknown }).tunHelperInfo = vi.fn(async () => {
      throw new Error("unknown command tun_helper_info");
    });

    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let res: ActionResult | undefined;
    await act(async () => {
      res = await result.current.start();
    });

    expect(res?.ok).toBe(true);
    expect(bridge.runtimeStart).toHaveBeenCalledTimes(1);
    expect(result.current.connection).toBe("connected");
  });

  it("runtimeStart 挂起（日志里的 28 秒）后成功，最终仍是 connected", async () => {
    const gate = deferred<unknown>();
    const bridge = makeStartBridge("tun", { runtimeStart: () => gate.promise });

    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let pending!: Promise<ActionResult>;
    act(() => {
      pending = result.current.start();
    });
    await waitFor(() => expect(bridge.runtimeStart).toHaveBeenCalledTimes(1));
    // 这 28 秒里没有状态事件，界面应一直停在 starting，不能被别的快照推回去。
    expect(result.current.connection).toBe("starting");

    await act(async () => {
      gate.resolve({});
      await pending;
    });
    expect(result.current.connection).toBe("connected");
    expect(result.current.connectedConfigId).toBe(CONFIG_ID);
  });

  it("runtimeStart 挂起期间收到 failed 状态事件，成功后仍回到 connected", async () => {
    const gate = deferred<unknown>();
    const { bridge, emit } = makeEventedStartBridge("tun", {
      runtimeStart: () => gate.promise,
    });

    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let pending!: Promise<ActionResult>;
    let outcome: ActionResult | undefined;
    act(() => {
      pending = result.current.start().then((value) => (outcome = value));
    });
    await waitFor(() => expect(bridge.runtimeStart).toHaveBeenCalledTimes(1));

    // 后端在挂起期间先报了一个非 running 的状态。
    act(() => {
      emit(stateEvent("starting", "failed"));
    });
    await waitFor(() => expect(result.current.connection).toBe("idle"));

    await act(async () => {
      gate.resolve({});
      await pending;
    });
    // runtimeStart 最终成功，说明连接是成功的，不能被中间事件留在未连接。
    expect(outcome).toEqual({ ok: true, connected: true });
    expect(result.current.connection).toBe("connected");
  });
});

describe("启动返回快照", () => {
  it("幂等返回 starting：保持启动中，不假装已连接", async () => {
    const bridge = makeStartBridge("system_proxy", {
      runtimeStart: async () =>
        ({
          state: "starting",
          config_id: CONFIG_ID,
          last_transition_at: new Date().toISOString(),
        }) as never,
    });
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let outcome: ActionResult | undefined;
    await act(async () => {
      outcome = await result.current.start();
    });

    expect(outcome).toEqual({ ok: true });
    expect(result.current.connection).toBe("starting");
    expect(result.current.startingConfigId).toBe(CONFIG_ID);
    expect(result.current.connectedConfigId).toBeNull();
  });
});

describe("切换配置只改 active", () => {
  it("只调用 configActivate(configId)，不带确认参数", async () => {
    const bridge = makeStartBridge("system_proxy");
    const activate = vi.fn(async () => ({ active_config_id: CONFIG_ID }));
    (
      bridge as unknown as { configActivate: typeof activate }
    ).configActivate = activate;

    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let res: ActionResult | undefined;
    await act(async () => {
      res = await result.current.selectConfig(CONFIG_ID);
    });

    expect(res).toEqual({ ok: true });
    expect(activate).toHaveBeenCalledWith(CONFIG_ID);
    expect(activate.mock.calls[0]).toHaveLength(1);
  });

  it("已连接时切换不改变连接态", async () => {
    const { bridge, emit } = makeEventedStartBridge("system_proxy");
    const activate = vi.fn(async () => ({ active_config_id: CONFIG_ID }));
    (
      bridge as unknown as { configActivate: typeof activate }
    ).configActivate = activate;

    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());
    act(() => emit(stateEvent("idle", "running")));
    expect(result.current.connection).toBe("connected");

    await act(async () => {
      await result.current.selectConfig(CONFIG_ID);
    });

    expect(result.current.connection).toBe("connected");
    expect(result.current.connectedConfigId).toBe(CONFIG_ID);
  });
});

describe("切换节点结果", () => {
  async function runSwitchNode(reason: string) {
    const bridge = makeStartBridge("system_proxy");
    const nodeSwitch = vi.fn(async () => {
      throw {
        code: "PRECONDITION_FAILED",
        message: "backend text",
        details: { reason },
      };
    });
    (bridge as unknown as { nodeSwitch: typeof nodeSwitch }).nodeSwitch = nodeSwitch;

    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let res: ActionResult | undefined;
    await act(async () => {
      res = await result.current.switchNode("node_2");
    });
    return { res, nodeSwitch };
  }

  it("config_launching 给中文兜底文案", async () => {
    const { res } = await runSwitchNode("config_launching");
    expect(res).toEqual({
      ok: false,
      message: "这套配置正在连接，等连上以后再切换节点。",
      reason: "config_launching",
    });
  });
});

describe("用户取消连接", () => {
  it("reason=cancelled 时不报错、不弹提示，收回到未连接", async () => {
    const bridge = makeStartBridge("tun", {
      runtimeStart: async () => {
        throw {
          code: "PRECONDITION_FAILED",
          message: "这次连接已被新的操作取消",
          details: { reason: "cancelled" },
        };
      },
    });
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let res: ActionResult | undefined;
    await act(async () => {
      res = await result.current.start();
    });

    // 没有 message 才会不弹 toast；成功标记避免调用方当失败处理。
    expect(res).toEqual({ ok: true });
    expect(result.current.connection).toBe("idle");
  });
});

describe("mock 启动", () => {
  it("点下去立刻进入 starting，700ms 后 connected", async () => {
    localStorage.setItem(
      "veyl.configs.mock.v1",
      JSON.stringify({
        configs: [startDetail("system_proxy")],
        activeId: CONFIG_ID,
      }),
    );
    const bridge = makeStartBridge("system_proxy");
    const { result } = renderHook(() => useVpnSession(bridge, true));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let pending!: Promise<ActionResult>;
    act(() => {
      pending = result.current.start();
    });
    // 不依赖任何 await：mock 分支也必须先给出中间态。
    expect(result.current.connection).toBe("starting");
    expect(result.current.connectedConfigId).toBeNull();

    await act(async () => {
      await pending;
    });
    await waitFor(() => expect(result.current.connection).toBe("connected"), {
      timeout: 1500,
    });
    expect(result.current.connectedConfigId).toBe(CONFIG_ID);
    expect(bridge.runtimeStart).toHaveBeenCalledTimes(1);
  });
});

describe("断开的状态收尾", () => {
  async function connectedHook(bridge: AgentBridge) {
    const utils = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(utils.result.current.activeConfig).not.toBeNull());
    await act(async () => {
      await utils.result.current.start();
    });
    expect(utils.result.current.connection).toBe("connected");
    return utils;
  }

  it("断开成功后进入 idle，并标记 stopped", async () => {
    const bridge = makeStartBridge("system_proxy");
    const { result } = await connectedHook(bridge);

    let outcome: ActionResult | undefined;
    await act(async () => {
      outcome = await result.current.stop();
    });

    expect(outcome).toEqual({ ok: true, stopped: true });
    expect(result.current.connection).toBe("idle");
    expect(result.current.connectedConfigId).toBeNull();
  });

  it("断开期间收到迟到的 running 事件，完成后仍是 idle", async () => {
    const stopGate = deferred<void>();
    const { bridge, emit } = makeEventedStartBridge("system_proxy");
    const { result } = await connectedHook(bridge);
    (bridge as unknown as { runtimeStop: unknown }).runtimeStop = vi.fn(
      () => stopGate.promise,
    );

    let pending!: Promise<ActionResult>;
    let outcome: ActionResult | undefined;
    act(() => {
      pending = result.current.stop().then((value) => (outcome = value));
    });
    await waitFor(() => expect(bridge.runtimeStop).toHaveBeenCalledTimes(1));

    act(() => {
      emit(stateEvent("stopping", "running"));
    });
    // 断开中的迟到在线事件被忽略，界面继续停在「正在断开」。
    expect(result.current.connection).toBe("stopping");

    await act(async () => {
      stopGate.resolve();
      await pending;
    });
    expect(outcome).toEqual({ ok: true, stopped: true });
    expect(result.current.connection).toBe("idle");
  });

  it("断开失败保持已连接并报错", async () => {
    const bridge = makeStartBridge("system_proxy");
    const { result } = await connectedHook(bridge);
    (bridge as unknown as { runtimeStop: unknown }).runtimeStop = vi.fn(async () => {
      throw { code: "INTERNAL", message: "断开失败" };
    });

    let outcome: ActionResult | undefined;
    await act(async () => {
      outcome = await result.current.stop();
    });

    expect(outcome).toEqual({ ok: false, message: "断开失败" });
    expect(result.current.connection).toBe("connected");
    expect(result.current.connectedConfigId).toBe(CONFIG_ID);
  });
});

function makeLayoutBridge(detail: ConfigDetail = startDetail("tun")) {
  let emit: ((event: AgentEvent) => void) | null = null;
  const bridge = {
    subscribe: (listener: (event: AgentEvent) => void) => {
      emit = listener;
      return () => {
        emit = null;
      };
    },
    configList: async () => ({
      configs: [startSummary("tun")],
      active_config_id: CONFIG_ID,
    }),
    configDetail: async () => ({ ...detail }),
    getRuntimeSnapshot: async () => null,
  } as unknown as AgentBridge;
  return {
    bridge,
    emit: (event: AgentEvent) => {
      emit?.(event);
    },
  };
}

function layoutEvent(
  configId: string,
  revision: number,
  blocks: Layout["blocks"],
): AgentEvent {
  return {
    name: AGENT_EVENTS.layoutUpdated,
    payload: {
      contract_version: CONTRACT_VERSION,
      config_id: configId,
      revision,
      layout: { version: 1, blocks },
      emitted_at: "",
    },
  };
}

describe("layout-updated 消费", () => {
  it("当前配置的更新 revision 直接打补丁，不改其它字段", async () => {
    const { bridge, emit } = makeLayoutBridge();
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    act(() => {
      emit(layoutEvent(CONFIG_ID, 1, [{ type: "empty_hint" }]));
    });

    expect(result.current.activeConfig?.layout).toEqual({
      version: 1,
      blocks: [{ type: "empty_hint" }],
    });
    expect(result.current.activeConfig?.layout_revision).toBe(1);
    expect(result.current.activeConfig?.name).toBe("测试配置");
  });

  it("revision 不更新的迟到事件丢弃", async () => {
    const detail = { ...startDetail("tun") };
    detail.layout = { version: 1, blocks: [{ type: "source_choice" }] };
    detail.layout_revision = 3;
    const { bridge, emit } = makeLayoutBridge(detail);
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    act(() => {
      emit(layoutEvent(CONFIG_ID, 3, [{ type: "empty_hint" }]));
      emit(layoutEvent(CONFIG_ID, 2, [{ type: "empty_hint" }]));
    });
    expect(result.current.activeConfig?.layout).toEqual({
      version: 1,
      blocks: [{ type: "source_choice" }],
    });

    act(() => {
      emit(layoutEvent(CONFIG_ID, 4, [{ type: "empty_hint" }]));
    });
    expect(result.current.activeConfig?.layout_revision).toBe(4);
  });

  it("别的配置的事件不会串到当前配置", async () => {
    const { bridge, emit } = makeLayoutBridge();
    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    act(() => {
      emit(layoutEvent("cfg_other", 99, [{ type: "proxy_card" }]));
    });
    expect(result.current.activeConfig?.layout).toBeNull();
    expect(result.current.activeConfig?.layout_revision).toBeNull();
  });
});

describe("过渡状态在请求结束时必须收敛", () => {
  it("启动成功但刷新快照失败：连接状态落到已连接，过渡层不会挂住", async () => {
    const bridge = makeStartBridge("tun");
    const list = vi
      .fn()
      .mockResolvedValueOnce({ configs: [startSummary("tun")], active_config_id: CONFIG_ID })
      .mockRejectedValue(new Error("boom"));
    (bridge as unknown as { configList: unknown }).configList = list;

    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let res: ActionResult | undefined;
    await act(async () => {
      res = await result.current.start();
    });

    expect(res?.ok).toBe(true);
    expect(result.current.connection).toBe("connected");
  });

  it("启动失败且刷新快照也失败：回到 idle，不让遮罩停在「正在连接」", async () => {
    const bridge = makeStartBridge("tun", {
      runtimeStart: async () => {
        throw { code: "INTERNAL", message: "启动失败" };
      },
    });
    const list = vi
      .fn()
      .mockResolvedValueOnce({ configs: [startSummary("tun")], active_config_id: CONFIG_ID })
      .mockRejectedValue(new Error("boom"));
    (bridge as unknown as { configList: unknown }).configList = list;

    const { result } = renderHook(() => useVpnSession(bridge, false));
    await waitFor(() => expect(result.current.activeConfig).not.toBeNull());

    let res: ActionResult | undefined;
    await act(async () => {
      res = await result.current.start();
    });

    expect(res?.ok).toBe(false);
    expect(result.current.connection).toBe("idle");
  });
});

describe("全局节点池 attachNodes（mock）", () => {
  it("池空时懒创建默认配置；重复附加种子是幂等的", async () => {
    const bridge = makeStartBridge("system_proxy");
    const { result } = renderHook(() => useVpnSession(bridge, true));
    await waitFor(() => expect(result.current.loading).toBe(false));

    let first!: ActionResult;
    await act(async () => {
      first = await result.current.attachNodes({ source: "seed" });
    });

    expect(first.ok).toBe(true);
    expect(first.configId).toBeTruthy();
    expect(result.current.configs).toHaveLength(1);
    expect(result.current.activeConfig?.name).toBe("默认配置");
    expect(result.current.activeConfig?.node_count).toBe(2);
    // attach 不改当前节点，等用户点连接或显式切节点。
    expect(result.current.activeConfig?.current_node_id).toBeNull();

    await act(async () => {
      await result.current.attachNodes({ source: "seed" });
    });

    expect(result.current.configs).toHaveLength(1);
    expect(result.current.activeConfig?.node_count).toBe(2);
  });

  it("既没 source 也没 nodeIds：说明缺来源，不改池子", async () => {
    const bridge = makeStartBridge("system_proxy");
    const { result } = renderHook(() => useVpnSession(bridge, true));
    await waitFor(() => expect(result.current.loading).toBe(false));

    let res!: ActionResult;
    await act(async () => {
      res = await result.current.attachNodes({});
    });

    expect(res.ok).toBe(false);
    expect(res.reason).toBe("source_required");
    expect(result.current.configs).toHaveLength(0);
  });
});
