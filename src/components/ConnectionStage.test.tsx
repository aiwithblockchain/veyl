/** @vitest-environment jsdom */
// @ts-expect-error 测试跑在 Node 里；项目 tsconfig 只带浏览器类型（vite/client），没有 @types/node。
import { readFileSync } from "node:fs";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  ConfigConnectMode,
  ConfigDetail,
  ConfigRouteMode,
  RuntimeView,
} from "../agent/protocol";import { emptyRuntimeView } from "../agent/bridge";
import { MockAgentBridge } from "../agent/mockAgent";
import type { NodeProbesController } from "../config/useNodeProbes";
import type { AgentBridge } from "../agent/bridge";
import {
  ConnectionStage,
  type CommunityNodesPanelState,
  type PendingServerNode,
} from "./ConnectionStage";

vi.mock("../log/uiLog", () => ({ uiLog: vi.fn() }));

const css = readFileSync("src/styles/app.css", "utf8");

afterEach(() => {
  cleanup();
});

const CONFIG: ConfigDetail = {
  config_id: "cfg_1",
  name: "免费节点",
  connect_mode: "tun",
  routing_mode: "direct",
  node_count: 2,
  listen_port: null,
  is_active: true,
  current_node_id: "n1",
  created_at: 0,
  updated_at: 0,
  last_used_at: null,
  nodes: [
    {
      node_id: "n1",
      name: "东京 01",
      server: "203.0.113.1",
      port: 8388,
      method: "aes-256-gcm",
      protocol: "shadowsocks",
      source: "seed",
      created_at: 0,
    },
    {
      node_id: "n2",
      name: "新加坡 01",
      server: "203.0.113.2",
      port: 8388,
      method: "aes-256-gcm",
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

function probes(over: Partial<NodeProbesController> = {}): NodeProbesController {
  return {
    results: {},
    run: null,
    starting: false,
    probing: new Set(),
    forget: () => {},
    finished: null,
    notice: null,
    available: true,
    recordResults: () => {},
    markProbing: () => {},
    loadSnapshot: async () => {},
    start: async () => ({ ok: true }),
    cancel: async () => {},
    clearNotice: () => {},
    ...over,
  };
}

function probeResult(nodeId: string, latency: number) {
  return {
    node_id: nodeId,
    status: "ok" as const,
    reachable: true as const,
    latency_ms: latency,
    probe_method: "clash_delay" as const,
    checked_at: Date.now(),
    error: null,
  };
}

function failedProbe(nodeId: string) {
  return {
    node_id: nodeId,
    status: "unreachable" as const,
    reachable: false as const,
    latency_ms: null,
    probe_method: "clash_delay" as const,
    checked_at: Date.now(),
    error: { code: "PROBE_TIMEOUT", message: "" },
  };
}

/** 没测成：reachable 为 null，既不是可用也不是连不上。 */
function untestedProbe(nodeId: string) {
  return {
    node_id: nodeId,
    status: "untested" as const,
    reachable: null,
    latency_ms: null,
    probe_method: "none" as const,
    checked_at: 0,
    error: null,
  };
}

function probeRun(runId: string): NonNullable<NodeProbesController["run"]> {
  return {
    runId,
    configId: "cfg_1",
    done: 0,
    total: 2,
    startedAt: Date.now(),
    phase: "probing",
    method: "clash",
    ignored: 0,
  };
}

function probeFinished(
  over: Partial<NonNullable<NodeProbesController["finished"]>> = {},
): NonNullable<NodeProbesController["finished"]> {
  return {
    configId: "cfg_1",
    total: 2,
    ok: 2,
    failed: 0,
    untested: 0,
    method: "clash",
    cancelled: false,
    reason: null,
    network: "ok",
    ...over,
  };
}

interface StageOverrides {
  config?: ConfigDetail | null;
  runtime?: RuntimeView;
  connection?: "idle" | "starting" | "connected" | "stopping";
  nodeProbes?: NodeProbesController;
  onStart?: () => void;
  onStop?: () => void;
  onReconnect?: () => void;
  failedAfterConnected?: boolean;
  onSwitchNode?: (nodeId: string) => Promise<{ ok: boolean; message?: string }>;
  onEditNode?: (node: import("../agent/protocol").NodeSummary) => void;
  onRemoveNode?: (nodeId: string) => Promise<{
    ok: boolean;
    message?: string;
    wasCurrent?: boolean;
  }>;
  preselect?: {
    configId: string;
    nodeId: string;
    nonce: number;
    markFastest?: boolean;
  } | null;
  trialSummary?: { configId: string; count: number; fastestMs: number | null } | null;
  trialExpiresAt?: string | null;
  trialState?: "available" | "active" | "expired" | null;
  danglingNodeIds?: ReadonlySet<string>;
  onProbe?: () => void;
  onProbeCancel?: () => void;
  onAddNode?: () => void;
  onNewNode?: () => void;
  hasOwnServers?: boolean;
  installingServerCount?: number;
  trialFlow?: import("./ConnectionStage").TrialFlowView | null;
  onRetryTrial?: () => void;
  onSkipTrialProbe?: () => void;
  manualProbed?: boolean;
  onProbeAvailabilityChange?: (available: boolean) => void;
  onTrialNewNodeAvailabilityChange?: (available: boolean) => void;
  routingMode?: ConfigRouteMode | null;
  onSetConnectMode?: (
    mode: ConfigConnectMode,
    options?: { onRestoring?: () => void },
  ) => Promise<{
    ok: boolean;
    restored?: boolean | null;
    actualMode?: ConfigConnectMode | null;
    message?: string;
  }>;
  onSetRoutingMode?: (
    mode: "direct" | "proxy_all",
  ) => Promise<{ ok: boolean; message?: string }>;
  onReportProblem?: () => void;
  reportBusy?: boolean;
  onAskAi?: (prompt: string) => void;
  onAskAiAboutNode?: (nodeId: string, prompt: string) => void;
  serverIdForNode?: (nodeId: string) => string | null;
  serverLookupPending?: boolean;
  serverLookupFailed?: boolean;
  onAnalyzeNode?: (target: { serverId: string; nodeName: string }) => void;
  onReconnectAndTest?: () => Promise<boolean>;
  staleConfigNode?: boolean;
  onStaleConfigRetry?: () => void;
  pendingServerNodes?: PendingServerNode[];
  balanceRunway?: { dailyCents: number; remainingDays: number | null } | null;
  onOpenAccount?: () => void;
  community?: CommunityNodesPanelState | null;
  onCommunityConsent?: () => void;
  onCommunityRefresh?: () => void;
  onCommunityRevoke?: () => void;
  communityNotice?: string | null;
  communityRevokeFailed?: boolean;
  bridge?: import("../agent/bridge").AgentBridge | null;
}

function stageElement(over: StageOverrides = {}) {
  return (
    <ConnectionStage
      config={over.config === undefined ? CONFIG : over.config}
      connection={over.connection ?? "idle"}
      runtime={over.runtime ?? emptyRuntimeView()}
      onStart={over.onStart ?? vi.fn()}
      onStop={over.onStop ?? vi.fn()}
      onReconnect={over.onReconnect ?? vi.fn()}
      onSwitchNode={over.onSwitchNode ?? (async () => ({ ok: true }))}
      onRemoveNode={over.onRemoveNode}
      onEditNode={over.onEditNode}
      nodeProbes={over.nodeProbes ?? probes()}
      failedAfterConnected={over.failedAfterConnected ?? false}
      helperPreparing={false}
      preselect={over.preselect ?? null}
      trialSummary={over.trialSummary ?? null}
      trialExpiresAt={over.trialExpiresAt ?? null}
      trialState={over.trialState ?? null}
      danglingNodeIds={over.danglingNodeIds}
      onProbe={over.onProbe}
      onProbeCancel={over.onProbeCancel}
      onAddNode={over.onAddNode}
      onNewNode={over.onNewNode}
      hasOwnServers={over.hasOwnServers ?? false}
      installingServerCount={over.installingServerCount ?? 0}
      trialFlow={over.trialFlow ?? null}
      onRetryTrial={over.onRetryTrial}
      onSkipTrialProbe={over.onSkipTrialProbe}
      bridge={over.bridge ?? null}
      manualProbed={over.manualProbed ?? false}
      onProbeAvailabilityChange={over.onProbeAvailabilityChange}
      onTrialNewNodeAvailabilityChange={
        over.onTrialNewNodeAvailabilityChange
      }
      routingMode={over.routingMode ?? null}
      onSetConnectMode={over.onSetConnectMode}
      onSetRoutingMode={over.onSetRoutingMode}
      onReportProblem={over.onReportProblem}
      reportBusy={over.reportBusy}
      onAskAi={over.onAskAi}
      onAskAiAboutNode={over.onAskAiAboutNode}
      serverIdForNode={over.serverIdForNode}
      serverLookupPending={over.serverLookupPending}
      serverLookupFailed={over.serverLookupFailed}
      onAnalyzeNode={over.onAnalyzeNode}
      onReconnectAndTest={over.onReconnectAndTest}
      staleConfigNode={over.staleConfigNode}
      onStaleConfigRetry={over.onStaleConfigRetry}
      pendingServerNodes={over.pendingServerNodes}
      balanceRunway={over.balanceRunway ?? null}
      onOpenAccount={over.onOpenAccount ?? vi.fn()}
      community={over.community ?? null}
      onCommunityConsent={over.onCommunityConsent}
      onCommunityRefresh={over.onCommunityRefresh}
      onCommunityRevoke={over.onCommunityRevoke}
      communityNotice={over.communityNotice ?? null}
      communityRevokeFailed={over.communityRevokeFailed ?? false}
    />
  );
}

function renderStage(over: StageOverrides = {}) {
  return render(stageElement(over));
}

/**
 * 节点行不再是 option/listbox（P1-06）：行容器 `.stage-node` 里是选中按钮
 * `.stage-node__select`（aria-current="true" 标记当前节点）与行尾操作按钮。
 */
function nodeRows(scope: ParentNode = document): HTMLElement[] {
  return Array.from(scope.querySelectorAll<HTMLElement>(".stage-node"));
}

function nodeSelect(row: Element): HTMLElement {
  const select = row.querySelector<HTMLElement>(".stage-node__select");
  if (!select) throw new Error("节点行缺少选中按钮");
  return select;
}

function nodeRow(label: string, scope: ParentNode = document): HTMLElement {
  const match = nodeRows(scope).find((row) =>
    (row.querySelector(".stage-node__name")?.textContent ?? "").includes(label),
  );
  if (!match) throw new Error(`没有匹配的节点行：${label}`);
  return match;
}

function runtime(over: Partial<RuntimeView> = {}): RuntimeView {
  const base = emptyRuntimeView();
  return { ...base, ...over, health: { ...base.health, ...(over.health ?? {}) } };
}

/** 数据面失败、归因为指定三态的运行时。 */
function noTrafficRuntime(nodeReachable: boolean | null): RuntimeView {
  return runtime({
    state: "running",
    connected_since: new Date().toISOString(),
    health: {
      ...emptyRuntimeView().health,
      data_plane: false,
      node_reachable: nodeReachable,
      checked_at: new Date().toISOString(),
    },
  });
}

describe("连接舞台", () => {
  it("未连接：状态灯不带任何 tone class，用默认灰", () => {
    renderStage();
    const led = document.querySelector(".state-word .led");
    expect(led).not.toBeNull();
    for (const tone of ["is-ok", "is-connecting", "is-warn", "is-err"]) {
      expect(led?.classList.contains(tone)).toBe(false);
    }
  });

  it("失败：状态灯是 is-err", () => {
    renderStage({ runtime: runtime({ state: "failed" }) });
    expect(
      document.querySelector(".state-word .led")?.classList.contains("is-err"),
    ).toBe(true);
  });

  it("连接中：状态灯是 is-connecting", () => {
    renderStage({ connection: "starting" });
    expect(
      document.querySelector(".state-word .led")?.classList.contains(
        "is-connecting",
      ),
    ).toBe(true);
  });

  it("已连接时状态带显示计时，按钮是断开", async () => {
    const onStop = vi.fn();
    renderStage({
      connection: "connected",
      runtime: runtime({
        state: "running",
        connected_since: new Date(Date.now() - 5000).toISOString(),
        health: { ...emptyRuntimeView().health, data_plane: true, checked_at: new Date().toISOString() },
      }),
      onStop,
    });

    await screen.findAllByText("已连接");
    expect(screen.getByText(/^00:00:0[0-9]$/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "断开连接" }));
    expect(onStop).toHaveBeenCalledTimes(1);
  });

  it("已连接不通：不带计时，按钮是重新连接", async () => {
    const onReconnect = vi.fn();
    renderStage({
      connection: "connected",
      runtime: runtime({
        state: "running",
        connected_since: new Date().toISOString(),
        health: {
          ...emptyRuntimeView().health,
          data_plane: false,
          checked_at: new Date().toISOString(),
        },
      }),
      onReconnect,
    });

    expect(await screen.findByText("已连接，不通")).toBeTruthy();
    expect(screen.queryByText(/^00:00:/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "重新连接" }));
    expect(onReconnect).toHaveBeenCalledTimes(1);
  });

  it("归因不可达：原因句 + 原有动作句拼成一段", async () => {
    renderStage({ connection: "connected", runtime: noTrafficRuntime(false) });

    await screen.findAllByText("已连接，不通");
    const action =
      "网页打不开时，点上面的「重新连接」；还是不行，就换一个节点再试。";
    expect(document.querySelector(".stage-note")?.textContent).toBe(
      `当前节点连不上。${action}`,
    );
    expect(document.querySelector(".stage-band .sr-only")?.textContent).toBe(
      `已连接，不通。当前节点连不上。${action}`,
    );
  });

  it("归因节点可达：说明问题在本机路径，动作句不变", async () => {
    renderStage({ connection: "connected", runtime: noTrafficRuntime(true) });

    await screen.findAllByText("已连接，不通");
    const cause =
      "节点能连上，但流量没出去，问题更像在本机的隧道或代理设置上。";
    const action =
      "网页打不开时，点上面的「重新连接」；还是不行，就换一个节点再试。";
    expect(document.querySelector(".stage-note")?.textContent).toBe(
      `${cause}${action}`,
    );
    expect(document.querySelector(".stage-band .sr-only")?.textContent).toBe(
      `已连接，不通。${cause}${action}`,
    );
  });

  it("归因未知：可见文案与读屏都与现有逐字一致", async () => {
    renderStage({ connection: "connected", runtime: noTrafficRuntime(null) });

    await screen.findAllByText("已连接，不通");
    const action =
      "网页打不开时，点上面的「重新连接」；还是不行，就换一个节点再试。";
    expect(document.querySelector(".stage-note")?.textContent).toBe(action);
    expect(document.querySelector(".stage-band .sr-only")?.textContent).toBe(
      `已连接，不通。${action}`,
    );
  });

  it("托管节点失败：主按钮是智能诊断，旁边保留重新连接", async () => {
    const onDiagnose = vi.fn();
    const onStart = vi.fn();
    const ownedNode = {
      ...CONFIG.nodes[0],
      node_id: "m1",
      name: "托管服务器",
      source: "owned" as const,
    };
    render(
      <ConnectionStage
        config={{ ...CONFIG, current_node_id: "m1", nodes: [ownedNode] }}
        connection="idle"
        runtime={runtime({
          state: "failed",
          last_error: {
            contract_version: "2.15.0",
            code: "INTERNAL",
            message: "没连上。",
            retryable: true,
            details: null,
            request_id: "req_1",
          },
        })}
        onStart={onStart}
        onStop={() => {}}
        onReconnect={() => {}}
        onSwitchNode={async () => ({ ok: true })}
        nodeProbes={probes()}
        failedAfterConnected={false}
        helperPreparing={false}
        onDiagnose={onDiagnose}
        onOpenAccount={() => {}}
        hasOwnServers={false}
      />,
    );

    fireEvent.click(await screen.findByRole("button", { name: "智能诊断" }));
    expect(onDiagnose).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "重新连接" }));
    expect(onStart).toHaveBeenCalledTimes(1);
  });

  it("免费节点失败：主按钮不是智能诊断，只剩重新连接", () => {
    const onDiagnose = vi.fn();
    render(
      <ConnectionStage
        config={CONFIG}
        connection="idle"
        runtime={runtime({ state: "failed" })}
        onStart={() => {}}
        onStop={() => {}}
        onReconnect={() => {}}
        onSwitchNode={async () => ({ ok: true })}
        nodeProbes={probes()}
        failedAfterConnected={false}
        helperPreparing={false}
        onDiagnose={onDiagnose}
        onOpenAccount={() => {}}
        hasOwnServers={false}
      />,
    );

    expect(
      screen.queryByRole("button", { name: "智能诊断" }),
    ).toBeNull();
    expect(
      (document.querySelector("button.stage-primary") as HTMLButtonElement)
        .textContent,
    ).toBe("重新连接");
    expect(onDiagnose).not.toHaveBeenCalled();
  });

  it("失败态显示原因与报告入口", async () => {
    const onReport = vi.fn();
    render(
      <ConnectionStage
        config={CONFIG}
        connection="idle"
        runtime={runtime({
          state: "failed",
          last_error: {
            contract_version: "2.15.0",
            code: "INTERNAL",
            message: "装环境超时。",
            retryable: true,
            details: null,
            request_id: "req_1",
          },
        })}
        onStart={() => {}}
        onStop={() => {}}
        onReconnect={() => {}}
        onSwitchNode={async () => ({ ok: true })}
        nodeProbes={probes()}
        failedAfterConnected={false}
        helperPreparing={false}
        onReportProblem={onReport}
        onOpenAccount={() => {}}
        hasOwnServers={false}
      />,
    );

    // 后端 message 只进日志：未登记的码不追加原因行。
    expect(await screen.findByText(/没有连上节点/)).toBeTruthy();
    expect(screen.queryByText(/装环境超时/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "报告问题" }));
    expect(onReport).toHaveBeenCalledTimes(1);
  });

  it("节点行显示测速结果，未测到写「未测」", async () => {
    renderStage({
      nodeProbes: probes({
        results: {
          n2: {
            node_id: "n2",
            status: "ok",
            reachable: true,
            latency_ms: 42,
            probe_method: "clash_delay",
            checked_at: Date.now(),
            error: null,
          },
        },
      }),
    });

    expect(await screen.findByText("42 毫秒")).toBeTruthy();
    // n1 没有结果
    expect(screen.getAllByText("未测").length).toBeGreaterThan(0);
    expect(screen.queryByText("—")).toBeNull();
  });

  it("免费节点按国家 + 序号显示，原名只进 title", () => {
    renderStage({
      config: {
        ...CONFIG,
        current_node_id: "n1",
        nodes: [
          { ...CONFIG.nodes[0], name: "meshflux69 [美国]" },
          { ...CONFIG.nodes[1], name: "meshflux10 [美国2]" },
        ],
      },
    });

    const us1 = nodeRow("美国 01");
    const us2 = nodeRow("美国 02");
    expect(us1.querySelector(".stage-node__name")?.getAttribute("title")).toBe(
      "meshflux69 [美国]",
    );
    expect(us2.querySelector(".stage-node__name")?.getAttribute("title")).toBe(
      "meshflux10 [美国2]",
    );
    expect(screen.queryByText(/meshflux69/)).toBeNull();
  });

  it("已连接时状态标签、当前节点与计时器在同一行", async () => {
    renderStage({
      connection: "connected",
      runtime: runtime({
        state: "running",
        connected_since: new Date(Date.now() - 5000).toISOString(),
        health: {
          ...emptyRuntimeView().health,
          data_plane: true,
          checked_at: new Date().toISOString(),
        },
      }),
    });

    await screen.findAllByText("已连接");
    const line = document.querySelector(".state-line");
    expect(line).not.toBeNull();
    const children = [...(line?.children ?? [])];
    expect(children[0].className).toContain("state-line__label");
    expect(children[1].className).toContain("state-line__node");
    expect(children[2].className).toContain("timecode");
    // jsdom 不计算 flex 布局：这里只锁结构顺序与类名，
    // 真正的一行排列由 `app.css` 的 `.state-line { flex-direction: row }` 保证。
  });

  it("自动测速结果不产生预选，也不标最快", () => {
    const onSwitch = vi.fn(async () => ({ ok: true }));
    renderStage({
      config: { ...CONFIG, current_node_id: null },
      nodeProbes: probes({
        results: { n1: probeResult("n1", 90), n2: probeResult("n2", 42) },
      }),
      onSwitchNode: onSwitch,
    });

    const rows = nodeRows();
    expect(nodeSelect(rows[0]).getAttribute("aria-current")).toBeNull();
    expect(nodeSelect(rows[1]).getAttribute("aria-current")).toBeNull();
    expect(document.querySelectorAll(".stage-node__fastest").length).toBe(0);
    expect(onSwitch).not.toHaveBeenCalled();
  });

  it("试用完成只预选一次，之后测速不重新推导", () => {
    const preselect = { configId: "cfg_1", nodeId: "n2", nonce: 1, markFastest: true };
    const view = renderStage({
      config: { ...CONFIG, current_node_id: null },
      nodeProbes: probes({
        results: { n1: probeResult("n1", 90), n2: probeResult("n2", 42) },
      }),
      preselect,
    });
    let rows = nodeRows();
    expect(nodeSelect(rows[1]).getAttribute("aria-current")).toBe("true");
    expect(rows[1].querySelector(".stage-node__fastest")?.textContent).toBe("最快");

    // 后续自动测速把 n1 变成最快：预选不重算，标记也不挪。
    view.rerender(
      stageElement({
        config: { ...CONFIG, current_node_id: null },
        nodeProbes: probes({
          results: { n1: probeResult("n1", 30), n2: probeResult("n2", 42) },
        }),
        preselect,
      }),
    );
    rows = nodeRows();
    expect(nodeSelect(rows[1]).getAttribute("aria-current")).toBe("true");
    expect(rows[1].querySelector(".stage-node__fastest")).not.toBeNull();
    expect(rows[0].querySelector(".stage-node__fastest")).toBeNull();
  });

  it("预选缺省不标「最快」：从服务器详情跳过来没测过速", () => {
    renderStage({
      config: { ...CONFIG, current_node_id: null },
      nodeProbes: probes({
        results: { n1: probeResult("n1", 90), n2: probeResult("n2", 42) },
      }),
      preselect: { configId: "cfg_1", nodeId: "n2", nonce: 1 },
    });

    const rows = nodeRows();
    expect(nodeSelect(rows[1]).getAttribute("aria-current")).toBe("true");
    expect(document.querySelectorAll(".stage-node__fastest").length).toBe(0);
  });

  it("本地预选不写任何本地存储", () => {
    localStorage.clear();
    sessionStorage.clear();
    renderStage({
      config: { ...CONFIG, current_node_id: null },
      nodeProbes: probes({
        results: { n1: probeResult("n1", 90), n2: probeResult("n2", 42) },
      }),
      preselect: { configId: "cfg_1", nodeId: "n2", nonce: 1, markFastest: true },
    });
    expect(document.querySelectorAll(".stage-node__fastest").length).toBe(1);
    expect(localStorage.length).toBe(0);
    expect(sessionStorage.length).toBe(0);
  });

  it("点连接先切到本地预选的节点，再发起连接", async () => {
    const onSwitch = vi.fn(async () => ({ ok: true }));
    const onStart = vi.fn();
    renderStage({
      config: { ...CONFIG, current_node_id: null },
      nodeProbes: probes({
        results: { n1: probeResult("n1", 90), n2: probeResult("n2", 42) },
      }),
      preselect: { configId: "cfg_1", nodeId: "n2", nonce: 1 },
      onSwitchNode: onSwitch,
      onStart,
    });

    fireEvent.click(screen.getByRole("button", { name: "连接节点" }));
    await waitFor(() => expect(onStart).toHaveBeenCalledTimes(1));
    expect(onSwitch).toHaveBeenCalledWith("n2");
    expect(onSwitch.mock.invocationCallOrder[0]).toBeLessThan(
      onStart.mock.invocationCallOrder[0],
    );
  });

  it("切换失败就停下，并说明是切换失败", async () => {
    const onSwitch = vi.fn(async () => ({
      ok: false,
      message: "节点不存在。",
    }));
    const onStart = vi.fn();
    renderStage({
      config: { ...CONFIG, current_node_id: null },
      nodeProbes: probes({
        results: { n1: probeResult("n1", 90), n2: probeResult("n2", 42) },
      }),
      preselect: { configId: "cfg_1", nodeId: "n2", nonce: 1 },
      onSwitchNode: onSwitch,
      onStart,
    });

    fireEvent.click(screen.getByRole("button", { name: "连接节点" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("切换节点失败");
    expect(alert.textContent).toContain("节点不存在。");
    expect(onStart).not.toHaveBeenCalled();
  });

  it("已连接时点行不改选中，以当前节点为准", async () => {
    const onSwitch = vi.fn(async () => ({ ok: true }));
    renderStage({
      config: { ...CONFIG, current_node_id: "n1" },
      connection: "connected",
      runtime: runtime({
        state: "running",
        connected_since: new Date(Date.now() - 5000).toISOString(),
        health: {
          ...emptyRuntimeView().health,
          data_plane: true,
          checked_at: new Date().toISOString(),
        },
      }),
      nodeProbes: probes({
        results: { n1: probeResult("n1", 90), n2: probeResult("n2", 42) },
      }),
      // 即使有旧的本地预选，已连接也不采用。
      preselect: { configId: "cfg_1", nodeId: "n2", nonce: 1 },
      onSwitchNode: onSwitch,
    });

    fireEvent.click(nodeSelect(nodeRow("新加坡 01")));
    await waitFor(() => expect(onSwitch).toHaveBeenCalledWith("n2"));
    const rows = nodeRows();
    expect(nodeSelect(rows[0]).getAttribute("aria-current")).toBe("true");
    expect(nodeSelect(rows[1]).getAttribute("aria-current")).toBeNull();
  });

  it("已连接切换失败后仍可再点重试", async () => {
    const onSwitch = vi
      .fn()
      .mockResolvedValueOnce({ ok: false, message: "节点不存在。" })
      .mockResolvedValueOnce({ ok: true });
    renderStage({
      config: { ...CONFIG, current_node_id: "n1" },
      connection: "connected",
      runtime: runtime({
        state: "running",
        connected_since: new Date(Date.now() - 5000).toISOString(),
        health: {
          ...emptyRuntimeView().health,
          data_plane: true,
          checked_at: new Date().toISOString(),
        },
      }),
      nodeProbes: probes({
        results: { n1: probeResult("n1", 90), n2: probeResult("n2", 42) },
      }),
      onSwitchNode: onSwitch,
    });

    const row = nodeRow("新加坡 01");
    fireEvent.click(row);
    await waitFor(() => expect(onSwitch).toHaveBeenCalledTimes(1));
    expect((await screen.findByRole("alert")).textContent).toContain("节点不存在。");
    // 失败后选中仍是当前节点，点同一行还能再发一次切换。
    expect(
      nodeSelect(nodeRows()[0]).getAttribute("aria-current"),
    ).toBe("true");
    fireEvent.click(row);
    await waitFor(() => expect(onSwitch).toHaveBeenCalledTimes(2));
  });

  it("未连接时跟随外部 current_node_id 变化，不被旧预选拉回", async () => {
    const nodes = [
      CONFIG.nodes[0],
      CONFIG.nodes[1],
      { ...CONFIG.nodes[0], node_id: "n3", name: "纽约 01" },
    ];
    const onSwitch = vi.fn(async () => ({ ok: true }));
    const onStart = vi.fn();
    const view = renderStage({
      config: { ...CONFIG, nodes, current_node_id: "n1" },
      nodeProbes: probes({ results: {} }),
      onSwitchNode: onSwitch,
      onStart,
    });

    // 用户本地选了新加坡（不发命令）。
    fireEvent.click(nodeSelect(nodeRow("新加坡 01")));
    expect(
      nodeSelect(nodeRows()[1]).getAttribute("aria-current"),
    ).toBe("true");
    expect(onSwitch).not.toHaveBeenCalled();

    // AI 在未连接时把当前节点改成纽约：界面跟随，不被本地预选拉回。
    view.rerender(
      stageElement({
        config: { ...CONFIG, nodes, current_node_id: "n3" },
        nodeProbes: probes({ results: {} }),
        onSwitchNode: onSwitch,
        onStart,
      }),
    );
    await waitFor(() =>
      expect(
        nodeSelect(nodeRows()[2]).getAttribute("aria-current"),
      ).toBe("true"),
    );
    expect(
      nodeSelect(nodeRows()[1]).getAttribute("aria-current"),
    ).toBeNull();

    // 点连接连的是新的当前节点，不需要再切换。
    fireEvent.click(screen.getByRole("button", { name: "连接节点" }));
    await waitFor(() => expect(onStart).toHaveBeenCalledTimes(1));
    expect(onSwitch).not.toHaveBeenCalled();
  });

  it("没有测速结果时不预选，按钮仍可用并连当前 / 第一个", async () => {
    const onSwitch = vi.fn(async () => ({ ok: true }));
    const onStart = vi.fn();
    renderStage({
      config: { ...CONFIG, current_node_id: null },
      nodeProbes: probes({ results: {} }),
      onSwitchNode: onSwitch,
      onStart,
    });

    const rows = nodeRows();
    expect(nodeSelect(rows[0]).getAttribute("aria-current")).toBeNull();
    expect(nodeSelect(rows[1]).getAttribute("aria-current")).toBeNull();
    const primary = screen.getByRole("button", { name: "连接节点" });
    expect((primary as HTMLButtonElement).disabled).toBe(false);

    fireEvent.click(primary);
    await waitFor(() => expect(onStart).toHaveBeenCalledTimes(1));
    expect(onSwitch).toHaveBeenCalledWith("n1");
  });

  it("没有本会话步骤流时不显示收尾句", () => {
    renderStage({
      config: { ...CONFIG, current_node_id: null },
      nodeProbes: probes({
        results: { n1: probeResult("n1", 42), n2: probeResult("n2", 90) },
      }),
    });
    expect(screen.queryByText(/已加入/)).toBeNull();
  });

  it("收尾句只显示在试用步骤流对应的配置上", () => {
    renderStage({
      trialSummary: { configId: "cfg_other", count: 2, fastestMs: 42 },
    });
    expect(screen.queryByText(/已加入/)).toBeNull();
    cleanup();

    renderStage({
      trialSummary: { configId: "cfg_1", count: 2, fastestMs: 42 },
    });
    expect(screen.getByText(/已加入 2 个试用节点 · 最快 42ms/)).toBeTruthy();
  });

  it("手动测速只更新延迟，不改选中、不连接", () => {
    const onProbe = vi.fn();
    const onSwitch = vi.fn(async () => ({ ok: true }));
    const onStart = vi.fn();
    renderStage({
      config: { ...CONFIG, current_node_id: "n1" },
      onProbe,
      onSwitchNode: onSwitch,
      onStart,
    });

    fireEvent.click(screen.getByRole("button", { name: "测速" }));
    expect(onProbe).toHaveBeenCalledTimes(1);
    expect(onSwitch).not.toHaveBeenCalled();
    expect(onStart).not.toHaveBeenCalled();
    expect(
      nodeSelect(nodeRows()[0]).getAttribute("aria-current"),
    ).toBe("true");
  });

  it("批次在跑：测速入口变成「停止测速」，点击调取消", () => {
    const onProbe = vi.fn();
    const onProbeCancel = vi.fn();
    renderStage({
      nodeProbes: probes({ run: probeRun("r1") }),
      onProbe,
      onProbeCancel,
    });

    const stop = screen.getByRole("button", { name: "停止测速" });
    expect((stop as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(stop);
    expect(onProbeCancel).toHaveBeenCalledTimes(1);
    expect(onProbe).not.toHaveBeenCalled();
  });

  it("命令刚发出、批次还没回来：仍显示测速中且禁用", () => {
    const onProbe = vi.fn();
    renderStage({ nodeProbes: probes({ starting: true }), onProbe });

    const button = screen.getByRole("button", { name: /测速中/ });
    expect((button as HTMLButtonElement).disabled).toBe(true);
    expect(button.querySelectorAll(".stage-step__dots span").length).toBe(3);
    fireEvent.click(button);
    expect(onProbe).not.toHaveBeenCalled();
  });

  it("主动测速后最快标记跟随本次结果移动", () => {
    const onProbe = vi.fn();
    const base: StageOverrides = {
      nodeProbes: probes({
        results: { n1: probeResult("n1", 238), n2: probeResult("n2", 300) },
      }),
      preselect: { configId: "cfg_1", nodeId: "n1", nonce: 1, markFastest: true },
      onProbe,
    };
    const view = renderStage(base);
    expect(
      nodeRows()[0].querySelector(".stage-node__fastest"),
    ).not.toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "测速" }));
    // 一批开始：手动测速不立刻清标记。
    view.rerender(
      stageElement({
        ...base,
        nodeProbes: probes({
          run: probeRun("r_manual"),
          results: { n1: probeResult("n1", 238), n2: probeResult("n2", 300) },
        }),
      }),
    );
    // 结束：n2 更低，标记移过去。
    view.rerender(
      stageElement({
        ...base,
        nodeProbes: probes({
          finished: probeFinished(),
          results: { n1: probeResult("n1", 238), n2: probeResult("n2", 180) },
        }),
      }),
    );
    const rows = nodeRows();
    expect(rows[1].querySelector(".stage-node__fastest")).not.toBeNull();
    expect(rows[0].querySelector(".stage-node__fastest")).toBeNull();
  });

  it("自动测速只清掉标记，不移动", () => {
    const base: StageOverrides = {
      nodeProbes: probes({
        results: { n1: probeResult("n1", 238), n2: probeResult("n2", 300) },
      }),
      preselect: { configId: "cfg_1", nodeId: "n1", nonce: 1, markFastest: true },
    };
    const view = renderStage(base);
    expect(
      nodeRows()[0].querySelector(".stage-node__fastest"),
    ).not.toBeNull();

    view.rerender(
      stageElement({
        ...base,
        nodeProbes: probes({
          run: probeRun("r_auto"),
          results: { n1: probeResult("n1", 238), n2: probeResult("n2", 300) },
        }),
      }),
    );
    view.rerender(
      stageElement({
        ...base,
        nodeProbes: probes({
          finished: probeFinished(),
          results: { n1: probeResult("n1", 238), n2: probeResult("n2", 180) },
        }),
      }),
    );
    expect(document.querySelectorAll(".stage-node__fastest").length).toBe(0);
  });

  it("全部失败：失败行写「测不通」并与无障碍名一致，卡内给再试一次", async () => {
    renderStage({
      runtime: runtime({ node_id: "n1", node_latency_ms: 40 }),
      nodeProbes: probes({
        finished: probeFinished({ ok: 0, failed: 2 }),
        results: { n1: failedProbe("n1"), n2: failedProbe("n2") },
      }),
      onProbe: () => {},
    });

    expect(await screen.findByText("这次都没测通。")).toBeTruthy();
    expect(
      document
        .querySelector(".stage-card__probe-note")
        ?.classList.contains("stage-card__probe-note--error"),
    ).toBe(true);
    expect(
      await screen.findByRole("button", { name: "再试一次" }),
    ).toBeTruthy();
    const values = [...document.querySelectorAll(".stage-node__ms")].map(
      (node) => node.textContent,
    );
    // 测过但没通：写「测不通」，不再和「还没测」的破折号混在一起。
    expect(values).toEqual(["测不通", "测不通"]);
    expect(document.querySelectorAll(".stage-node__ms.is-muted").length).toBe(2);
    expect(screen.getAllByLabelText("这次没测通").length).toBe(2);
  });

  it("整批没测成（method=none）：说「这次没测成」，不说连不通，按钮不变成再试一次", async () => {
    renderStage({
      nodeProbes: probes({
        finished: probeFinished({ ok: 0, failed: 0, method: "none" }),
        results: { n1: untestedProbe("n1"), n2: untestedProbe("n2") },
      }),
      onProbe: () => {},
    });

    expect(await screen.findByText("这次没测成。")).toBeTruthy();
    expect(screen.queryByText("这次都没测通。")).toBeNull();
    expect(screen.queryByRole("button", { name: "再试一次" })).toBeNull();
    expect(screen.getByRole("button", { name: "测速" })).toBeTruthy();
    const values = [...document.querySelectorAll(".stage-node__ms")].map(
      (node) => node.textContent,
    );
    expect(values).toEqual(["未测", "未测"]);
  });

  it("三态行：ok 写数值、unreachable 写「测不通」、untested 写「未测」并带原因", () => {
    const config = {
      ...CONFIG,
      nodes: [
        ...CONFIG.nodes,
        { ...CONFIG.nodes[0], node_id: "n3", name: "洛杉矶 01" },
      ],
    };
    renderStage({
      config,
      nodeProbes: probes({
        results: {
          n1: probeResult("n1", 238),
          n2: failedProbe("n2"),
          n3: {
            ...untestedProbe("n3"),
            error: { code: "RUNTIME_FAILED", message: "临时运行时没起来" },
          },
        },
      }),
    });

    const values = [...document.querySelectorAll(".stage-node__ms")];
    expect(values.map((node) => node.textContent)).toEqual([
      "238 毫秒",
      "测不通",
      "未测",
    ]);
    expect(values[2].getAttribute("title")).toBe("临时运行时没起来");
    expect(values[1].getAttribute("title")).toBeNull();
  });

  it("混合批：部分连不上、部分没测成，只列没测成的数量，不写都没测通", () => {
    renderStage({
      nodeProbes: probes({
        finished: probeFinished({ ok: 0, failed: 1, untested: 1 }),
        results: { n1: failedProbe("n1"), n2: untestedProbe("n2") },
      }),
      onProbe: () => {},
    });

    expect(screen.queryByText("这次都没测通。")).toBeNull();
    expect(screen.getByText("1 个没测成。")).toBeTruthy();
    const values = [...document.querySelectorAll(".stage-node__ms")].map(
      (node) => node.textContent,
    );
    expect(values).toEqual(["测不通", "未测"]);
  });

  it("有可用也有未测：照样列「N 个没测成」，不改成失败提示", () => {
    renderStage({
      nodeProbes: probes({
        finished: probeFinished({ ok: 2, failed: 0, untested: 1 }),
        results: { n1: probeResult("n1", 38), n2: probeResult("n2", 52) },
      }),
      onProbe: () => {},
    });

    expect(screen.queryByText("这次都没测通。")).toBeNull();
    expect(screen.getByText("1 个没测成。")).toBeTruthy();
  });

  it("没测成的原因是运行配置里还没有它：说清楚要重新连接，不只写没测成", () => {
    renderStage({
      nodeProbes: probes({
        finished: probeFinished({ ok: 1, failed: 0, untested: 1 }),
        results: {
          n1: probeResult("n1", 38),
          n2: {
            ...untestedProbe("n2"),
            error: {
              code: "PROBE_UNAVAILABLE",
              message: "节点还没进运行中的配置，重新连接后再测",
              reason: "node_not_in_running_config",
            },
          },
        },
      }),
      onProbe: () => {},
    });

    expect(screen.getByText("有 1 个节点要重新连接后才能测。")).toBeTruthy();
    expect(screen.queryByText("1 个没测成。")).toBeNull();
  });

  it("运行配置还是旧凭据：同样指向重新连接", () => {
    renderStage({
      nodeProbes: probes({
        finished: probeFinished({ ok: 0, failed: 0, untested: 2 }),
        results: {
          n1: {
            ...untestedProbe("n1"),
            error: {
              code: "PROBE_UNAVAILABLE",
              message: "运行中的配置还是旧凭据，断开重新连接后再测",
              reason: "running_config_stale",
            },
          },
          n2: {
            ...untestedProbe("n2"),
            error: {
              code: "PROBE_UNAVAILABLE",
              message: "运行中的配置还是旧凭据，断开重新连接后再测",
              reason: "running_config_stale",
            },
          },
        },
      }),
      onProbe: () => {},
    });

    expect(screen.getByText("有 2 个节点要重新连接后才能测。")).toBeTruthy();
  });

  it("配置过期没测成的自有节点也给「智能诊断」：点进去同步或重连", () => {
    const onAnalyzeNode = vi.fn();
    const owned = {
      ...CONFIG.nodes[0],
      node_id: "o1",
      name: "新加坡 1 01",
      source: "owned" as const,
    };
    renderStage({
      config: {
        ...CONFIG,
        node_count: 1,
        current_node_id: owned.node_id,
        nodes: [owned],
      },
      nodeProbes: probes({
        finished: probeFinished({ ok: 0, failed: 0, untested: 1 }),
        results: {
          o1: {
            ...untestedProbe("o1"),
            error: {
              code: "PROBE_UNAVAILABLE",
              message: "运行中的配置还是旧凭据，断开重新连接后再测",
              reason: "running_config_stale",
            },
          },
        },
      }),
      onAskAi: vi.fn(),
      onAnalyzeNode,
      serverIdForNode: () => "srv_o1",
      onProbe: () => {},
    });

    expect(screen.getByText("有 1 个节点要重新连接后才能测。")).toBeTruthy();
    const rows = nodeRows(
      screen.getByRole("group", { name: "我的服务器" }),
    );
    // 读数仍是「未测」，不冒称测不通。
    expect(within(rows[0]).getByText("未测")).toBeTruthy();
    expect(within(rows[0]).queryByRole("button", { name: /问 AI/ })).toBeNull();
    fireEvent.click(
      within(rows[0]).getByRole("button", {
        name: "对新加坡 1 01进行智能诊断",
      }),
    );
    expect(onAnalyzeNode).toHaveBeenCalledWith({
      serverId: "srv_o1",
      nodeName: "新加坡 1 01",
    });
  });

  it("没测成的原因与运行配置无关：仍按原来的「N 个没测成」", () => {
    renderStage({
      nodeProbes: probes({
        finished: probeFinished({ ok: 1, failed: 0, untested: 1 }),
        results: {
          n1: probeResult("n1", 38),
          n2: {
            ...untestedProbe("n2"),
            error: {
              code: "PROBE_UNAVAILABLE",
              message: "临时运行时没起来",
              reason: "runtime_failed",
            },
          },
        },
      }),
      onProbe: () => {},
    });

    expect(screen.getByText("1 个没测成。")).toBeTruthy();
    expect(screen.queryByText(/重新连接后才能测/)).toBeNull();
  });

  it("重新连接后，旧结果不再提示重新连接", () => {
    renderStage({
      connection: "connected",
      runtime: runtime({
        state: "running",
        connected_since: new Date().toISOString(),
      }),
      nodeProbes: probes({
        finished: probeFinished({ ok: 0, failed: 0, untested: 1 }),
        results: {
          n1: {
            ...untestedProbe("n1"),
            checked_at: Date.now() - 60_000,
            error: {
              code: "PROBE_UNAVAILABLE",
              message: "节点还没进运行中的配置，重新连接后再测",
              reason: "node_not_in_running_config",
            },
          },
        },
      }),
      onProbe: () => {},
    });

    expect(screen.queryByText(/重新连接后才能测/)).toBeNull();
  });

  it("到期节点不给「重新连接」建议：这条建议对它不成立", () => {
    const stale = {
      ...untestedProbe("n1"),
      error: {
        code: "PROBE_UNAVAILABLE",
        message: "节点还没进运行中的配置，重新连接后再测",
        reason: "node_not_in_running_config",
      },
    };
    renderStage({
      trialState: "expired",
      nodeProbes: probes({
        finished: probeFinished({ ok: 0, failed: 0, untested: 1 }),
        results: { n1: stale },
      }),
      onProbe: () => {},
    });

    expect(screen.queryByText(/重新连接后才能测/)).toBeNull();
  });

  it("切到没测过的配置：不带上一套的「都没测通」", () => {
    const base: StageOverrides = {
      nodeProbes: probes({
        finished: probeFinished({ ok: 0, failed: 2 }),
        results: { n1: failedProbe("n1"), n2: failedProbe("n2") },
      }),
      onProbe: () => {},
    };
    const view = renderStage(base);
    expect(screen.getByText("这次都没测通。")).toBeTruthy();

    view.rerender(
      stageElement({
        ...base,
        config: { ...CONFIG, config_id: "cfg_2" },
        nodeProbes: probes({ results: {} }),
      }),
    );
    expect(screen.queryByText("这次都没测通。")).toBeNull();
    expect(screen.queryByText("这次没测成。")).toBeNull();
  });

  it("切到一套整批未测的配置：显示「这次没测成」，不串台成都没测通", () => {
    const base: StageOverrides = {
      nodeProbes: probes({
        finished: probeFinished({ ok: 0, failed: 2 }),
        results: { n1: failedProbe("n1"), n2: failedProbe("n2") },
      }),
      onProbe: () => {},
    };
    const view = renderStage(base);
    expect(screen.getByText("这次都没测通。")).toBeTruthy();

    view.rerender(
      stageElement({
        ...base,
        config: { ...CONFIG, config_id: "cfg_2" },
        nodeProbes: probes({
          finished: probeFinished({
            configId: "cfg_2",
            ok: 0,
            failed: 0,
            untested: 2,
            method: "none",
          }),
          results: { n1: untestedProbe("n1"), n2: untestedProbe("n2") },
        }),
      }),
    );
    expect(screen.queryByText("这次都没测通。")).toBeNull();
    expect(screen.getByText("这次没测成。")).toBeTruthy();
  });

  it("部分失败：只有失败行标「测不通」，不触发整批失败提示", () => {
    renderStage({
      nodeProbes: probes({
        finished: probeFinished({ ok: 1, failed: 1 }),
        results: { n1: probeResult("n1", 238), n2: failedProbe("n2") },
      }),
      onProbe: () => {},
    });

    expect(screen.queryByText("这次都没测通。")).toBeNull();
    expect(screen.getByRole("button", { name: "测速" })).toBeTruthy();
    const values = [...document.querySelectorAll(".stage-node__ms")].map(
      (node) => node.textContent,
    );
    expect(values).toEqual(["238 毫秒", "测不通"]);
  });

  it("测速状态链：点击 → 立即进行中 → 数值或失败标记", () => {
    const onProbe = vi.fn();
    const base: StageOverrides = { onProbe };
    const view = renderStage({
      ...base,
      nodeProbes: probes({ results: {} }),
    });

    fireEvent.click(screen.getByRole("button", { name: "测速" }));
    expect(onProbe).toHaveBeenCalledTimes(1);

    // 命令刚发出（starting）：入口立刻变成「测速中」且不可再点。
    view.rerender(
      stageElement({ ...base, nodeProbes: probes({ starting: true }) }),
    );
    const busy = screen.getByRole("button", { name: /测速中/ });
    expect((busy as HTMLButtonElement).disabled).toBe(true);

    // 行内也立刻有反馈。
    view.rerender(
      stageElement({
        ...base,
        nodeProbes: probes({ starting: true, probing: new Set(["n1"]) }),
      }),
    );
    expect(
      nodeRows()[0].querySelector(".stage-node__ms")?.textContent,
    ).toBe("测速中");

    // 只回了 n1：n2 还没测，写「未测」。
    view.rerender(
      stageElement({
        ...base,
        nodeProbes: probes({ results: { n1: probeResult("n1", 238) } }),
      }),
    );
    expect(
      [...document.querySelectorAll(".stage-node__ms")].map(
        (node) => node.textContent,
      ),
    ).toEqual(["238 毫秒", "未测"]);

    // 结果回来：clash 与直连都用同一个毫秒格式；失败写「测不通」。
    view.rerender(
      stageElement({
        ...base,
        nodeProbes: probes({
          results: {
            n1: { ...probeResult("n1", 238), probe_method: "clash_delay" },
            n2: {
              ...failedProbe("n2"),
              error: { code: "CLASH_DELAY_FAILED", message: "no such outbound" },
            },
          },
        }),
      }),
    );
    const values = [...document.querySelectorAll(".stage-node__ms")];
    expect(values[0].textContent).toBe("238 毫秒");
    expect(values[1].textContent).toBe("测不通");
    expect(values[1].textContent).not.toBe("未测");
    expect(values[1].getAttribute("title")).toBe("no such outbound");
    // 两种文字态都小一档；数值仍是 13px 读数。
    expect(values[0].classList.contains("is-muted")).toBe(false);
    expect(values[1].classList.contains("is-muted")).toBe(true);

    // 可达却没有数值（契约异常）：按测不通处理，不冒称「未测」。
    view.rerender(
      stageElement({
        ...base,
        nodeProbes: probes({
          results: {
            n1: probeResult("n1", 238),
            n2: { ...probeResult("n2", 1), latency_ms: null },
          },
        }),
      }),
    );
    expect(
      [...document.querySelectorAll(".stage-node__ms")][1].textContent,
    ).toBe("测不通");

    // 没测成（reachable === null）：保持「未测」，不掉进「测不通」。
    view.rerender(
      stageElement({
        ...base,
        nodeProbes: probes({
          results: { n1: probeResult("n1", 238), n2: untestedProbe("n2") },
        }),
      }),
    );
    expect(
      [...document.querySelectorAll(".stage-node__ms")][1].textContent,
    ).toBe("未测");
  });

  it("手动测速后收尾句去掉数字", () => {
    renderStage({
      trialSummary: { configId: "cfg_1", count: 2, fastestMs: 238 },
    });
    expect(screen.getByText(/已加入 2 个试用节点 · 最快 238ms/)).toBeTruthy();
    cleanup();

    renderStage({
      trialSummary: { configId: "cfg_1", count: 2, fastestMs: 238 },
      manualProbed: true,
    });
    expect(screen.getByText("已加入 2 个试用节点")).toBeTruthy();
    expect(screen.queryByText(/最快 238ms/)).toBeNull();
  });
});

describe("舞台快捷切换", () => {
  const proxyConfig: ConfigDetail = { ...CONFIG, connect_mode: "system_proxy" };

  function openModeLayer() {
    fireEvent.click(
      screen.getByRole("button", { name: "接管方式，当前 Proxy 模式" }),
    );
  }

  it("只在有节点时出现，初始不展开", () => {
    renderStage({
      routingMode: "direct",
      onSetConnectMode: async () => ({ ok: true }),
      onSetRoutingMode: async () => ({ ok: true }),
    });
    expect(
      screen.getByRole("button", { name: "接管方式，当前 Tun 模式" }),
    ).toBeTruthy();
    expect(
      screen.getByRole("button", { name: "流量范围，当前 智能" }),
    ).toBeTruthy();
    expect(screen.queryByRole("listbox", { name: "接管方式" })).toBeNull();
    cleanup();

    renderStage({
      config: { ...proxyConfig, nodes: [], node_count: 0 },
      routingMode: "direct",
      onSetConnectMode: async () => ({ ok: true }),
      onSetRoutingMode: async () => ({ ok: true }),
    });
    expect(screen.queryByRole("button", { name: /接管方式/ })).toBeNull();
  });

  it("点 chip 只展开，不调用切换", () => {
    const onSetConnectMode = vi.fn(async () => ({ ok: true }));
    renderStage({
      config: proxyConfig,
      routingMode: "direct",
      onSetConnectMode,
      onSetRoutingMode: async () => ({ ok: true }),
    });

    openModeLayer();

    expect(screen.getByRole("listbox", { name: "接管方式" })).toBeTruthy();
    expect(
      screen.getByRole("option", { name: "Proxy 模式" }),
    ).toBeTruthy();
    expect(screen.getByRole("option", { name: "Tun 模式" })).toBeTruthy();
    expect(onSetConnectMode).not.toHaveBeenCalled();
    // 再点同一个 chip 收起。
    openModeLayer();
    expect(screen.queryByRole("listbox", { name: "接管方式" })).toBeNull();
  });

  it("接管方式选定目标值：先确认，确认后才调用", async () => {
    const onSetConnectMode = vi.fn(async () => ({ ok: true }));
    renderStage({
      config: proxyConfig,
      routingMode: "direct",
      onSetConnectMode,
      onSetRoutingMode: async () => ({ ok: true }),
    });

    openModeLayer();
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));

    expect(
      screen.getByText(
        "切到 Tun 模式？接管全部软件；首次使用需要系统授权。",
      ),
    ).toBeTruthy();
    expect(onSetConnectMode).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "继续" }));

    await waitFor(() =>
      expect(onSetConnectMode).toHaveBeenCalledWith(
        "tun",
        expect.objectContaining({ onRestoring: expect.any(Function) }),
      ),
    );
    expect(await screen.findByText("已切到 Tun 模式")).toBeTruthy();
  });

  it("流量范围选定后立即热切，不等确认", async () => {
    const onSetRoutingMode = vi.fn(async () => ({ ok: true }));
    renderStage({
      config: proxyConfig,
      routingMode: "direct",
      onSetConnectMode: async () => ({ ok: true }),
      onSetRoutingMode,
    });

    fireEvent.click(
      screen.getByRole("button", { name: "流量范围，当前 智能" }),
    );
    expect(screen.getByRole("listbox", { name: "流量范围" })).toBeTruthy();
    fireEvent.click(screen.getByRole("option", { name: "全局" }));

    await waitFor(() => expect(onSetRoutingMode).toHaveBeenCalledWith("proxy_all"));
    expect(await screen.findByText("已切到全局")).toBeTruthy();
    expect(screen.queryByRole("listbox", { name: "接管方式" })).toBeNull();
    // 不弹确认条。
    expect(screen.queryByRole("button", { name: "继续" })).toBeNull();
  });

  it("选中当前值：只关层，不发命令", () => {
    const onSetConnectMode = vi.fn(async () => ({ ok: true }));
    const onSetRoutingMode = vi.fn(async () => ({ ok: true }));
    renderStage({
      config: proxyConfig,
      routingMode: "direct",
      onSetConnectMode,
      onSetRoutingMode,
    });

    openModeLayer();
    fireEvent.click(screen.getByRole("option", { name: "Proxy 模式" }));

    expect(screen.queryByRole("listbox", { name: "接管方式" })).toBeNull();
    expect(screen.queryByRole("button", { name: "继续" })).toBeNull();
    expect(onSetConnectMode).not.toHaveBeenCalled();
  });

  it("Esc 与点层外都能关闭选择层", () => {
    renderStage({
      config: proxyConfig,
      routingMode: "direct",
      onSetConnectMode: async () => ({ ok: true }),
      onSetRoutingMode: async () => ({ ok: true }),
    });

    openModeLayer();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByRole("listbox", { name: "接管方式" })).toBeNull();
    // 焦点回到打开它的 chip。
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "接管方式，当前 Proxy 模式" }),
    );

    openModeLayer();
    fireEvent.pointerDown(document.body);
    expect(screen.queryByRole("listbox", { name: "接管方式" })).toBeNull();
  });

  it("同时只开一个选择层", () => {
    renderStage({
      config: proxyConfig,
      routingMode: "direct",
      onSetConnectMode: async () => ({ ok: true }),
      onSetRoutingMode: async () => ({ ok: true }),
    });

    openModeLayer();
    expect(screen.getByRole("listbox", { name: "接管方式" })).toBeTruthy();

    fireEvent.click(
      screen.getByRole("button", { name: "流量范围，当前 智能" }),
    );

    expect(screen.queryByRole("listbox", { name: "接管方式" })).toBeNull();
    expect(screen.getByRole("listbox", { name: "流量范围" })).toBeTruthy();
  });

  it("确认后进入进行中态，成功后播报", async () => {
    let release: (value: { ok: boolean }) => void = () => {};
    const pending = new Promise<{ ok: boolean }>((resolve) => {
      release = resolve;
    });
    const onSetConnectMode = vi.fn(() => pending);
    renderStage({
      config: proxyConfig,
      routingMode: "direct",
      onSetConnectMode,
      onSetRoutingMode: async () => ({ ok: true }),
    });

    openModeLayer();
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    fireEvent.click(screen.getByRole("button", { name: "继续" }));

    const busy = await screen.findByText("正在切换到 Tun 模式…");
    expect(busy.closest("[aria-busy=\"true\"]")).not.toBeNull();
    expect(screen.queryByRole("button", { name: /接管方式/ })).toBeNull();

    release({ ok: true });

    expect(await screen.findByText("已切到 Tun 模式")).toBeTruthy();
  });

  it("失败回退后标签仍是 Proxy，并说明已回到 Proxy 模式", async () => {
    renderStage({
      config: proxyConfig,
      routingMode: "direct",
      onSetConnectMode: async () => ({ ok: false, restored: true }),
      onSetRoutingMode: async () => ({ ok: true }),
    });

    openModeLayer();
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    fireEvent.click(screen.getByRole("button", { name: "继续" }));

    expect(
      await screen.findByText("没能切换到 Tun 模式，已回到 Proxy 模式。"),
    ).toBeTruthy();
    expect(
      screen.getByRole("button", { name: "接管方式，当前 Proxy 模式" }),
    ).toBeTruthy();
  });

  it("失败回退带具体原因：在「已回到」后面接上原因", async () => {
    renderStage({
      config: proxyConfig,
      routingMode: "direct",
      onSetConnectMode: async () => ({
        ok: false,
        restored: true,
        cause:
          "Veyl 需要从「应用程序」文件夹运行。请先把 Veyl 拖进「应用程序」，再重新打开。",
      }),
      onSetRoutingMode: async () => ({ ok: true }),
    });

    openModeLayer();
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    fireEvent.click(screen.getByRole("button", { name: "继续" }));

    expect(
      await screen.findByText(
        "没能切换到 Tun 模式，已回到 Proxy 模式。Veyl 需要从「应用程序」文件夹运行。请先把 Veyl 拖进「应用程序」，再重新打开。",
      ),
    ).toBeTruthy();
  });

  it("回滚失败：说明连接已断开，不写「已回到」", async () => {
    renderStage({
      config: proxyConfig,
      routingMode: "direct",
      onSetConnectMode: async () => ({ ok: false, restored: false }),
      onSetRoutingMode: async () => ({ ok: true }),
    });

    openModeLayer();
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    fireEvent.click(screen.getByRole("button", { name: "继续" }));

    expect(
      await screen.findByText("没能切换到 Tun 模式，连接已断开。"),
    ).toBeTruthy();
    expect(screen.queryByText(/已回到 Proxy 模式/)).toBeNull();
  });

  it("回滚结果与库值都未知：只说连接状态未知", async () => {
    renderStage({
      config: proxyConfig,
      routingMode: "direct",
      onSetConnectMode: async () => ({
        ok: false,
        restored: null,
        actualMode: null,
      }),
      onSetRoutingMode: async () => ({ ok: true }),
    });

    openModeLayer();
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    fireEvent.click(screen.getByRole("button", { name: "继续" }));

    expect(
      await screen.findByText("没能切换到 Tun 模式，连接状态未知。"),
    ).toBeTruthy();
    expect(screen.queryByText(/已回到/)).toBeNull();
    expect(screen.queryByText(/连接已断开/)).toBeNull();
  });

  it("连接中接管方式禁用，流量范围仍可展开", () => {
    renderStage({
      config: proxyConfig,
      routingMode: "direct",
      connection: "starting",
      runtime: runtime({ state: "starting" }),
      onSetConnectMode: async () => ({ ok: true }),
      onSetRoutingMode: async () => ({ ok: true }),
    });

    expect(
      (
        screen.getByRole("button", {
          name: "接管方式，当前 Proxy 模式",
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(true);
    expect(
      (
        screen.getByRole("button", {
          name: "流量范围，当前 智能",
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(false);
  });

  it("旧数据的 proxy_selected：不渲染流量范围入口", () => {
    renderStage({
      config: proxyConfig,
      routingMode: "proxy_selected",
      onSetConnectMode: async () => ({ ok: true }),
      onSetRoutingMode: async () => ({ ok: true }),
    });

    expect(
      screen.getByRole("button", { name: "接管方式，当前 Proxy 模式" }),
    ).toBeTruthy();
    expect(screen.queryByRole("button", { name: /流量范围/ })).toBeNull();
  });

  it("键盘：打开后焦点在当前值，↑↓ 移动，Enter 选定", () => {
    const onSetConnectMode = vi.fn(async () => ({ ok: true }));
    renderStage({
      config: proxyConfig,
      routingMode: "direct",
      onSetConnectMode,
      onSetRoutingMode: async () => ({ ok: true }),
    });

    openModeLayer();
    const current = screen.getByRole("option", { name: "Proxy 模式" });
    expect(document.activeElement).toBe(current);

    fireEvent.keyDown(current, { key: "ArrowDown" });
    const tun = screen.getByRole("option", { name: "Tun 模式" });
    expect(document.activeElement).toBe(tun);

    fireEvent.keyDown(tun, { key: "ArrowUp" });
    expect(document.activeElement).toBe(current);

    fireEvent.keyDown(current, { key: "ArrowDown" });
    fireEvent.keyDown(tun, { key: "Enter" });

    // 选定 Tun 先出确认条，还没有发命令。
    expect(
      screen.getByText("切到 Tun 模式？接管全部软件；首次使用需要系统授权。"),
    ).toBeTruthy();
    expect(onSetConnectMode).not.toHaveBeenCalled();
  });

  it("Tab 关闭选择层", () => {
    renderStage({
      config: proxyConfig,
      routingMode: "direct",
      onSetConnectMode: async () => ({ ok: true }),
      onSetRoutingMode: async () => ({ ok: true }),
    });

    openModeLayer();
    expect(screen.getByRole("listbox", { name: "接管方式" })).toBeTruthy();
    fireEvent.keyDown(document.activeElement ?? window, { key: "Tab" });
    expect(
      screen.queryByRole("listbox", { name: "接管方式" }),
    ).toBeNull();
  });

  it("选中当前值：焦点回到各自的 chip", () => {
    renderStage({
      config: proxyConfig,
      routingMode: "direct",
      onSetConnectMode: async () => ({ ok: true }),
      onSetRoutingMode: async () => ({ ok: true }),
    });

    openModeLayer();
    fireEvent.click(screen.getByRole("option", { name: "Proxy 模式" }));
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "接管方式，当前 Proxy 模式" }),
    );

    fireEvent.click(
      screen.getByRole("button", { name: "流量范围，当前 智能" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "智能" }));
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "流量范围，当前 智能" }),
    );
  });

  it("流量范围切换生效后焦点回到 chip", async () => {
    renderStage({
      config: proxyConfig,
      routingMode: "direct",
      onSetConnectMode: async () => ({ ok: true }),
      onSetRoutingMode: async () => ({ ok: true }),
    });

    fireEvent.click(
      screen.getByRole("button", { name: "流量范围，当前 智能" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "全局" }));

    await screen.findByText("已切到全局");
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "流量范围，当前 智能" }),
    );
  });

});

describe("报告问题入口", () => {
  it("正常状态不出现；failed 与 noTraffic 出现", async () => {
    const onReport = vi.fn();
    renderStage({ onReportProblem: onReport });
    expect(screen.queryByRole("button", { name: "报告问题" })).toBeNull();
    cleanup();

    renderStage({
      runtime: runtime({
        state: "failed",
        last_error: {
          contract_version: "2.15.0",
          code: "INTERNAL",
          message: "装环境超时。",
          retryable: true,
          details: null,
          request_id: "req_1",
        },
      }),
      onReportProblem: onReport,
    });
    expect(
      await screen.findByRole("button", { name: "报告问题" }),
    ).toBeTruthy();
    cleanup();

    // 连上了但没流量：同样是需要报告的失败态。
    renderStage({
      connection: "connected",
      runtime: runtime({
        state: "running",
        connected_since: new Date(Date.now() - 5000).toISOString(),
        health: {
          ...emptyRuntimeView().health,
          data_plane: false,
          checked_at: new Date().toISOString(),
        },
      }),
      onReportProblem: onReport,
    });
    expect(
      await screen.findByRole("button", { name: "报告问题" }),
    ).toBeTruthy();
  });

  it("失败态下切换接管方式失败：报告问题只留一处", async () => {
    const onReport = vi.fn();
    renderStage({
      runtime: runtime({ state: "failed" }),
      onReportProblem: onReport,
      onSetConnectMode: async () => ({ ok: false, restored: true }),
      onSetRoutingMode: async () => ({ ok: true }),
    });

    fireEvent.click(
      screen.getByRole("button", { name: "接管方式，当前 Tun 模式" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "Proxy 模式" }));

    await screen.findByText("没能切换到 Proxy 模式，已回到 Tun 模式。");
    expect(screen.getAllByRole("button", { name: "报告问题" })).toHaveLength(1);
  });
});

describe("混池节点卡：试用 + 自建", () => {
  const OWNED: ConfigDetail["nodes"][number] = {
    node_id: "o1",
    name: "东京 1 号",
    server: "198.51.100.1",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "owned",
    created_at: 0,
  };
  const FREE: ConfigDetail["nodes"][number] = {
    node_id: "f2",
    name: "洛杉矶 02",
    server: "203.0.113.9",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "seed",
    created_at: 0,
  };
  const CUSTOM: ConfigDetail["nodes"][number] = {
    node_id: "c3",
    name: "自建 03",
    server: "192.0.2.30",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "manual",
    created_at: 0,
  };
  const COMMUNITY: ConfigDetail["nodes"][number] = {
    node_id: "m9",
    name: "美国 69",
    server: "198.51.100.69",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "community",
    created_at: 0,
  };

  function configWith(nodes: ConfigDetail["nodes"]): ConfigDetail {
    return {
      ...CONFIG,
      name: "免费节点",
      node_count: nodes.length,
      current_node_id: nodes[0]?.node_id ?? null,
      nodes,
    };
  }

  it("卡片标题固定为节点，不再用配置名", () => {
    renderStage({ config: configWith([OWNED, FREE]) });

    const card = document.querySelector(
      ".stage-card",
    );
    expect(card?.getAttribute("aria-label")).toBe("节点");
    expect(screen.getByRole("heading", { name: "节点" })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "免费节点" })).toBeNull();
  });

  it("试用归「我的服务器」：免费标签只留公开节点", () => {
    renderStage({ config: configWith([FREE, OWNED]) });

    const tabs = screen.getAllByRole("tab");
    // 试用不计入 tab 计数；计数为 0 不渲染数字。
    expect(
      tabs.map((tab) => tab.textContent?.replace(/\s+/g, "")),
    ).toEqual(["我的服务器1", "自定义节点", "免费节点"]);
    // 默认落在我的服务器；自有行 + Veyl 试用组同栏。
    expect(tabs[0].getAttribute("aria-selected")).toBe("true");
    const owned = screen.getByRole("group", { name: "我的服务器" });
    expect(within(owned).getByText("东京 1 号")).toBeTruthy();
    const official = screen.getByRole("group", { name: "Veyl 试用" });
    expect(within(official).getByText("洛杉矶 02")).toBeTruthy();
    expect(within(official).getByText("试用")).toBeTruthy();
    expect(within(official).getByText("1 个节点 · 试用中")).toBeTruthy();

    // 免费标签：只有公开组与同意门，没有 seed。
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));
    const community = screen.getByRole("group", { name: "公开免费节点" });
    expect(
      within(community).getByRole("button", { name: "确认使用" }),
    ).toBeTruthy();
    expect(community.querySelector(".stage-node")).toBeNull();
    expect(screen.queryByRole("group", { name: "Veyl 试用" })).toBeNull();
    expect(
      document.querySelector("#stage-node-list")?.textContent,
    ).not.toContain("洛杉矶 02");
  });

  it("切换来源标签只改视图：不切换节点、不发连接命令", () => {
    const onSwitchNode = vi.fn(async () => ({ ok: true as const }));
    const onStart = vi.fn();
    renderStage({
      config: configWith([FREE, OWNED]),
      onSwitchNode,
      onStart,
    });

    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));
    expect(onSwitchNode).not.toHaveBeenCalled();
    expect(onStart).not.toHaveBeenCalled();

    // 方向键在标签之间移动：自定义 → 右 → 免费节点。
    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));
    fireEvent.keyDown(screen.getByRole("tab", { name: /自定义节点/ }), {
      key: "ArrowRight",
    });
    expect(
      screen.getByRole("tab", { name: /免费节点/ }).getAttribute(
        "aria-selected",
      ),
    ).toBe("true");
  });

  it("当前节点显示在状态行：切到别的组仍显示，点它回到所在组", () => {
    renderStage({ config: configWith([OWNED, CUSTOM]) });

    const heroNode = screen.getByRole("button", {
      name: /当前节点.*东京 1 号/,
    });
    expect(heroNode.closest(".stage-band")).toBeTruthy();

    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));
    expect(
      within(screen.getByRole("group", { name: "自定义节点" })).queryByText(
        "东京 1 号",
      ),
    ).toBeNull();
    // 状态行仍写着当前节点，不会因为切组而消失。
    const current = screen.getByRole("button", {
      name: /当前节点.*东京 1 号/,
    });

    fireEvent.click(current);
    expect(
      screen.getByRole("tab", { name: /我的服务器/ }).getAttribute(
        "aria-selected",
      ),
    ).toBe("true");
    expect(
      within(screen.getByRole("group", { name: "我的服务器" })).getByText(
        "东京 1 号",
      ),
    ).toBeTruthy();
  });

  it("使用中节点所在的标签带绿点", () => {
    renderStage({
      config: configWith([OWNED, CUSTOM]),
      connection: "connected",
      runtime: runtime({
        state: "running",
        connected_since: new Date(Date.now() - 5000).toISOString(),
        health: {
          ...emptyRuntimeView().health,
          data_plane: true,
          checked_at: new Date().toISOString(),
        },
      }),
    });

    const ownedTab = screen.getByRole("tab", {
      name: /使用中.*我的服务器/,
    });
    expect(ownedTab.querySelector(".stage-tabs__inuse")).toBeTruthy();
    expect(
      screen
        .getByRole("tab", { name: /自定义节点/ })
        .querySelector(".stage-tabs__inuse"),
    ).toBeNull();

    // 切到另一个标签，绿点仍留在使用中节点所在的标签上。
    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));
    expect(
      screen
        .getByRole("tab", { name: /使用中.*我的服务器/ })
        .querySelector(".stage-tabs__inuse"),
    ).toBeTruthy();
  });

  it("未连接时标签读作「当前」", () => {
    renderStage({ config: configWith([OWNED, CUSTOM]) });

    const ownedTab = screen.getByRole("tab", { name: /当前.*我的服务器/ });
    expect(ownedTab.querySelector(".stage-tabs__inuse")).toBeTruthy();
  });

  it("只有试用节点：默认仍落在我的服务器，计数不显示", () => {
    const { rerender } = renderStage();
    // 试用不计入计数，三个 tab 都是 0 时都不写数字。
    expect(
      screen.getAllByRole("tab").map((tab) => tab.textContent?.replace(/\s+/g, "")),
    ).toEqual(["我的服务器", "自定义节点", "免费节点"]);
    expect(
      screen.getByRole("tab", { name: /我的服务器/ }).getAttribute("aria-selected"),
    ).toBe("true");
    const official = screen.getByRole("group", { name: "Veyl 试用" });
    expect(nodeRows(official)).toHaveLength(2);
    // 只有试用行：不渲染空的自有组。
    expect(screen.queryByRole("group", { name: "我的服务器" })).toBeNull();

    // 没有试用节点也没有其它来源：仍停在我的服务器，免费标签常驻但不写 0。
    rerender(stageElement({ config: configWith([OWNED]) }));
    expect(
      screen.getAllByRole("tab").map((tab) => tab.textContent?.replace(/\s+/g, "")),
    ).toEqual(["我的服务器1", "自定义节点", "免费节点"]);
    expect(screen.getByRole("tab", { name: /免费节点/ })).toBeTruthy();
    expect(screen.getByText("1 个节点")).toBeTruthy();
  });

  it("空组可切换：自定义组给「添加节点」入口，不发连接命令", () => {
    const onSwitchNode = vi.fn(async () => ({ ok: true as const }));
    const onAddNode = vi.fn();
    renderStage({
      config: configWith([FREE]),
      onSwitchNode,
      onAddNode,
      bridge: {
        subscriptionList: vi.fn(async () => ({ subscriptions: [] })),
        subscribe: vi.fn(() => () => {}),
      } as unknown as AgentBridge,
    });

    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));
    // 空态只留说明文字；「添加节点」与「添加订阅」并排放在手动节点分组标题行。
    expect(screen.getByText("还没有添加自己的节点")).toBeTruthy();
    expect(document.querySelector(".stage-group-empty button")).toBeNull();

    const manual = screen.getByText("手动节点").closest(
      ".stage-subgroup",
    ) as HTMLElement;
    expect(
      within(manual).getByRole("button", { name: "添加订阅" }),
    ).toBeTruthy();
    fireEvent.click(within(manual).getByRole("button", { name: "添加节点" }));
    expect(onAddNode).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));
    // 试用行就在我的服务器里，所以不出现空组说明。
    expect(screen.queryByText("还没有服务器节点")).toBeNull();
    expect(
      within(screen.getByRole("group", { name: "Veyl 试用" })).getByText(
        "洛杉矶 02",
      ),
    ).toBeTruthy();
    expect(onSwitchNode).not.toHaveBeenCalled();
  });

  it("只有自定义节点时只出现「自定义节点」一组，行内保留「自定义」小标", () => {
    renderStage({ config: configWith([CUSTOM]) });

    const groups = screen.getAllByRole("group");
    expect(groups.map((group) => group.getAttribute("aria-label"))).toEqual([
      "自定义节点",
    ]);
    expect(within(groups[0]).getByText("自建 03")).toBeTruthy();
    expect(within(groups[0]).getByText("自定义")).toBeTruthy();
  });

  it("三类节点：三个标签，行内小标只属于自定义组", () => {
    renderStage({ config: configWith([FREE, CUSTOM, OWNED]) });

    expect(
      screen.getAllByRole("tab").map((tab) => tab.textContent?.replace(/\s+/g, "")),
    ).toEqual(["我的服务器1", "自定义节点1", "免费节点"]);

    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));
    const owned = screen.getByRole("group", { name: "我的服务器" });
    expect(within(owned).getByText("东京 1 号")).toBeTruthy();
    expect(within(owned).queryByText("自定义")).toBeNull();
    const official = screen.getByRole("group", { name: "Veyl 试用" });
    expect(within(official).getByText("洛杉矶 02")).toBeTruthy();
    expect(within(official).getByText("试用")).toBeTruthy();
    expect(within(official).queryByText("自定义")).toBeNull();

    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));
    const custom = screen.getByRole("group", { name: "自定义节点" });
    expect(within(custom).getByText("自建 03")).toBeTruthy();
    expect(within(custom).getByText("自定义")).toBeTruthy();

    // 免费标签只剩公开组，不再出现试用行。
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));
    expect(screen.queryByRole("group", { name: "Veyl 试用" })).toBeNull();
    expect(
      document.querySelector("#stage-node-list")?.textContent,
    ).not.toContain("洛杉矶 02");
  });

  it("试用组头吸顶；「试用」小标只用现有 token", () => {
    renderStage({ config: configWith([OWNED, FREE]) });

    const head = document.querySelector(".stage-group-head--sticky");
    expect(head).not.toBeNull();
    const rule =
      /\.stage-group-head--sticky\s*\{([^}]*)\}/.exec(css)?.[1] ?? "";
    expect(rule).toContain("position: sticky");
    expect(rule).toContain("top: 0");
    const badge = /\.stage-node__trial\s*\{([^}]*)\}/.exec(css)?.[1] ?? "";
    expect(badge).toContain("font-size: 11px");
    expect(badge).toContain("color: var(--ink-3)");
    expect(badge).toContain("border: 1px solid var(--hair-strong)");
  });

  it("当前节点是试用节点：我的服务器 tab 显示使用中绿点", () => {
    renderStage({
      config: configWith([FREE, OWNED]),
      connection: "connected",
      runtime: runtime({
        state: "running",
        connected_since: new Date(Date.now() - 5000).toISOString(),
        health: {
          ...emptyRuntimeView().health,
          data_plane: true,
          checked_at: new Date().toISOString(),
        },
      }),
    });

    const tab = screen.getByRole("tab", { name: /使用中.*我的服务器/ });
    expect(tab.querySelector(".stage-tabs__inuse")).toBeTruthy();
  });

  it("三类 + 待接入行：待接入行排在「我的服务器」组末尾", () => {
    renderStage({
      config: configWith([FREE, CUSTOM, OWNED]),
      pendingServerNodes: [{ nodeId: "local_pending", name: "待接入机器" }],
    });

    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));
    const owned = screen.getByRole("group", { name: "我的服务器" });
    const ownedRows = nodeRows(owned);
    expect(ownedRows).toHaveLength(2);
    expect(ownedRows[0].textContent).toContain("东京 1 号");
    expect(ownedRows[ownedRows.length - 1].textContent).toContain(
      "待接入机器",
    );
    // 待接入只属于「我的服务器」，另外两组不重复出现。
    expect(screen.getAllByText("待接入机器")).toHaveLength(1);
  });

  it("公开节点被清理后：免费标签仍在，计数归零不写数字", () => {
    const { rerender } = renderStage({ config: configWith([OWNED, COMMUNITY]) });
    expect(
      screen.getAllByRole("tab").map((tab) => tab.textContent?.replace(/\s+/g, "")),
    ).toEqual(["我的服务器1", "自定义节点", "免费节点1"]);

    rerender(stageElement({ config: configWith([OWNED]) }));
    expect(
      screen.getAllByRole("tab").map((tab) => tab.textContent?.replace(/\s+/g, "")),
    ).toEqual(["我的服务器1", "自定义节点", "免费节点"]);
    expect(screen.getByRole("tab", { name: /免费节点/ })).toBeTruthy();
    expect(
      within(screen.getByRole("group", { name: "我的服务器" })).getByText(
        "东京 1 号",
      ),
    ).toBeTruthy();
    expect(screen.getByText("1 个节点")).toBeTruthy();
  });

  it("公开节点未同意：只给风险提示与「确认使用」，没有行", () => {
    const onCommunityConsent = vi.fn();
    renderStage({
      config: configWith([OWNED]),
      trialState: "expired",
      onCommunityConsent,
      community: {
        consented: false,
        nodeCount: 0,
        checkedAt: null,
        pending: null,
        lastError: null,
      },
    });
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));

    const group = screen.getByRole("group", { name: "公开免费节点" });
    expect(
      within(group).getByText(
        "网上公开的免费列表，与 Veyl 无关。运营方能看到你访问的网站——用它们时不要登录账号或付款。",
      ),
    ).toBeTruthy();
    expect(group.querySelector(".stage-node")).toBeNull();
    expect(
      within(group).queryByText("网上公开免费节点，风险与 Veyl 无关。"),
    ).toBeNull();
    const ack = within(group).getByRole("button", { name: "确认使用" });
    // 同意是这一组的唯一动作：用实心主按钮，不再是弱描边的 ghost。
    expect(ack.className).toContain("btn--primary");
    fireEvent.click(ack);
    expect(onCommunityConsent).toHaveBeenCalledTimes(1);
  });

  it("公开节点已同意：显示数量与更新时间，关闭要二次确认", () => {
    const onCommunityRevoke = vi.fn();
    renderStage({
      config: configWith([COMMUNITY]),
      onCommunityRevoke,
      community: {
        consented: true,
        nodeCount: 1,
        checkedAt: new Date(Date.now() - 2 * 3_600_000).toISOString(),
        pending: null,
        lastError: null,
      },
    });

    const group = screen.getByRole("group", { name: "公开免费节点" });
    expect(within(group).getByText("美国 69")).toBeTruthy();
    expect(within(group).getByText("2 小时前")).toBeTruthy();
    expect(within(group).getByText("（1）")).toBeTruthy();
    // 开启后风险提示仍在：品红小字常驻，不随同意消失。
    expect(
      within(group).getByText("网上公开免费节点，风险与 Veyl 无关。"),
    ).toBeTruthy();

    fireEvent.click(within(group).getByRole("button", { name: "关闭" }));
    expect(onCommunityRevoke).not.toHaveBeenCalled();
    const dialog = screen.getByRole("alertdialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "关闭" }));
    expect(onCommunityRevoke).toHaveBeenCalledTimes(1);
  });

  it("更新时间边界：59 秒内写「刚刚」，满 1 分钟写「1 分钟前」", () => {
    const base = {
      consented: true,
      nodeCount: 1,
      pending: null,
      lastError: null,
    };
    const { rerender } = renderStage({
      config: configWith([COMMUNITY]),
      community: {
        ...base,
        checkedAt: new Date(Date.now() - 59_000).toISOString(),
      },
    });
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));
    const group = screen.getByRole("group", { name: "公开免费节点" });
    expect(within(group).getByText("刚刚")).toBeTruthy();

    rerender(
      stageElement({
        config: configWith([COMMUNITY]),
        community: {
          ...base,
          checkedAt: new Date(Date.now() - 60_500).toISOString(),
        },
      }),
    );
    expect(within(group).getByText("1 分钟前")).toBeTruthy();
  });

  it("上次失败但有旧结果：写「上次 X 前」；刚刚成功过就只说「刚刚」", () => {
    const base = {
      consented: true,
      nodeCount: 1,
      pending: null,
      lastError: "offline" as const,
    };
    const { rerender } = renderStage({
      config: configWith([COMMUNITY]),
      community: {
        ...base,
        checkedAt: new Date(Date.now() - 2 * 3_600_000).toISOString(),
      },
    });
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));
    const group = screen.getByRole("group", { name: "公开免费节点" });
    expect(within(group).getByText("上次 2 小时前")).toBeTruthy();

    rerender(
      stageElement({
        config: configWith([COMMUNITY]),
        community: {
          ...base,
          checkedAt: new Date(Date.now() - 30_000).toISOString(),
        },
      }),
    );
    expect(within(group).getByText("刚刚")).toBeTruthy();
    expect(within(group).queryByText("上次 刚刚")).toBeNull();
  });

  it("公开组「只显示可用」：只留测通的节点，取消后恢复", () => {
    const communityB = {
      ...COMMUNITY,
      node_id: "m10",
      name: "美国 70",
      server: "198.51.100.70",
    };
    renderStage({
      config: configWith([COMMUNITY, communityB]),
      community: {
        consented: true,
        nodeCount: 2,
        checkedAt: new Date().toISOString(),
        pending: null,
        lastError: null,
      },
      nodeProbes: probes({
        results: {
          [COMMUNITY.node_id]: probeResult(COMMUNITY.node_id, 120),
          [communityB.node_id]: failedProbe(communityB.node_id),
        },
      }),
    });
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));

    const group = screen.getByRole("group", { name: "公开免费节点" });
    expect(nodeRows(group)).toHaveLength(2);

    const filter = within(group).getByRole("checkbox", {
      name: "只显示可用",
    });
    fireEvent.click(filter);
    expect(nodeRows(group)).toHaveLength(1);
    expect(within(group).getByText("美国 69")).toBeTruthy();
    expect(within(group).queryByText("美国 70")).toBeNull();

    // 取消过滤：测不通的那条回来，测速仍覆盖整组，不会漏测。
    fireEvent.click(filter);
    expect(nodeRows(group)).toHaveLength(2);
  });

  it("公开组「只显示可用」且没有测通：给提示而不是空白列表", () => {
    renderStage({
      config: configWith([COMMUNITY]),
      community: {
        consented: true,
        nodeCount: 1,
        checkedAt: new Date().toISOString(),
        pending: null,
        lastError: null,
      },
      nodeProbes: probes({
        results: { [COMMUNITY.node_id]: failedProbe(COMMUNITY.node_id) },
      }),
    });
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));

    const group = screen.getByRole("group", { name: "公开免费节点" });
    fireEvent.click(
      within(group).getByRole("checkbox", { name: "只显示可用" }),
    );
    expect(nodeRows(group)).toHaveLength(0);
    expect(
      within(group).getByText(
        "还没有测通的节点，先点测速，或者取消「只显示可用」。",
      ),
    ).toBeTruthy();
  });

  it("「只显示可用」勾选后测速仍覆盖整组：被隐藏的节点也送去测", () => {
    const onProbe = vi.fn();
    const communityB = {
      ...COMMUNITY,
      node_id: "m10",
      name: "美国 70",
      server: "198.51.100.70",
    };
    renderStage({
      config: configWith([COMMUNITY, communityB]),
      community: {
        consented: true,
        nodeCount: 2,
        checkedAt: new Date().toISOString(),
        pending: null,
        lastError: null,
      },
      nodeProbes: probes({
        results: {
          [COMMUNITY.node_id]: probeResult(COMMUNITY.node_id, 120),
          [communityB.node_id]: failedProbe(communityB.node_id),
        },
      }),
      onProbe,
    });
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));

    const group = screen.getByRole("group", { name: "公开免费节点" });
    fireEvent.click(
      within(group).getByRole("checkbox", { name: "只显示可用" }),
    );
    expect(nodeRows(group)).toHaveLength(1);

    fireEvent.click(screen.getByRole("button", { name: "测速" }));
    expect(onProbe).toHaveBeenCalledTimes(1);
    const probed = onProbe.mock.calls[0][0] as string[];
    expect([...probed].sort()).toEqual(
      [COMMUNITY.node_id, communityB.node_id].sort(),
    );
  });

  it("过滤把当前节点藏起来时，点状态行节点名会先取消过滤再定位", () => {
    renderStage({
      config: configWith([COMMUNITY]),
      community: {
        consented: true,
        nodeCount: 1,
        checkedAt: new Date().toISOString(),
        pending: null,
        lastError: null,
      },
      nodeProbes: probes({
        results: { [COMMUNITY.node_id]: failedProbe(COMMUNITY.node_id) },
      }),
    });
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));

    const group = screen.getByRole("group", { name: "公开免费节点" });
    fireEvent.click(
      within(group).getByRole("checkbox", { name: "只显示可用" }),
    );
    expect(nodeRows(group)).toHaveLength(0);

    fireEvent.click(
      screen.getByRole("button", {
        name: "当前节点「美国 69」，点击定位到所在分组",
      }),
    );
    // 定位前先取消过滤：行回到列表，不会点了没反应。
    expect(
      (
        within(group).getByRole("checkbox", {
          name: "只显示可用",
        }) as HTMLInputElement
      ).checked,
    ).toBe(false);
    expect(nodeRows(group)).toHaveLength(1);
  });

  it("关闭失败：组内明确说节点仍在", () => {
    renderStage({
      config: configWith([COMMUNITY]),
      communityRevokeFailed: true,
      community: {
        consented: true,
        nodeCount: 1,
        checkedAt: null,
        pending: null,
        lastError: null,
      },
    });

    const group = screen.getByRole("group", { name: "公开免费节点" });
    expect(
      within(group).getByText("关闭失败，公开节点仍在。可以再试一次。"),
    ).toBeTruthy();
    expect(within(group).getByText("美国 69")).toBeTruthy();
  });

  it("公开节点刷新失败且没有旧行：组内给重试", () => {
    const onCommunityRefresh = vi.fn();
    renderStage({
      config: configWith([OWNED]),
      onCommunityRefresh,
      community: {
        consented: true,
        nodeCount: 0,
        checkedAt: null,
        pending: null,
        lastError: "offline",
      },
    });
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));

    const group = screen.getByRole("group", { name: "公开免费节点" });
    expect(
      within(group).getByText("暂时获取不到公开节点，稍后会自动重试"),
    ).toBeTruthy();
    fireEvent.click(within(group).getByRole("button", { name: "重试" }));
    expect(onCommunityRefresh).toHaveBeenCalledTimes(1);
  });

  it("免费标签不再出现旧到期提示与「知道了」", () => {
    renderStage({ config: configWith([]), trialState: "expired" });
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));

    expect(screen.queryByText("试用已到期：免费节点已不可用")).toBeNull();
    expect(screen.queryByRole("button", { name: "知道了" })).toBeNull();
    // 只剩公开组与同意门。
    expect(screen.getByRole("group", { name: "公开免费节点" })).toBeTruthy();
    expect(screen.queryByRole("group", { name: "Veyl 试用" })).toBeNull();
  });

  it("免费标签已同意且离线：由重试说明承担空态，不叠到期卡", () => {
    renderStage({
      config: configWith([]),
      trialState: "active",
      community: {
        consented: true,
        nodeCount: 0,
        checkedAt: null,
        pending: null,
        lastError: "offline",
      },
    });
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));

    expect(screen.queryByText("试用已到期")).toBeNull();
    expect(
      screen.getByText("暂时获取不到公开节点，稍后会自动重试"),
    ).toBeTruthy();
  });

  it("免费标签零节点：只留公开组空态，不叠到期卡", () => {
    renderStage({
      config: configWith([]),
      trialState: "active",
      community: {
        consented: true,
        nodeCount: 0,
        checkedAt: null,
        pending: null,
        lastError: null,
      },
    });
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));

    expect(screen.queryByText("试用已到期")).toBeNull();
    expect(screen.getByRole("group", { name: "公开免费节点" })).toBeTruthy();
  });

  it("免费标签已同意但没有公开节点：给空态与「刷新」，刷新中禁用", () => {
    const onCommunityRefresh = vi.fn();
    const { rerender } = renderStage({
      config: configWith([]),
      trialState: "active",
      onCommunityRefresh,
      community: {
        consented: true,
        nodeCount: 0,
        checkedAt: null,
        pending: null,
        lastError: null,
      },
    });
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));

    const group = screen.getByRole("group", { name: "公开免费节点" });
    expect(
      within(group).getByText("还没有可用的公开免费节点。"),
    ).toBeTruthy();
    fireEvent.click(within(group).getByRole("button", { name: "刷新" }));
    expect(onCommunityRefresh).toHaveBeenCalledTimes(1);

    rerender(
      stageElement({
        config: configWith([]),
        trialState: "active",
        onCommunityRefresh,
        community: {
          consented: true,
          nodeCount: 0,
          checkedAt: null,
          pending: "refresh",
          lastError: null,
        },
      }),
    );
    const pendingRefresh = within(group).getByRole("button", {
      name: "刷新",
    }) as HTMLButtonElement;
    expect(pendingRefresh.disabled).toBe(true);
  });

  it("非免费标签零节点：整卡落到期卡，不再叠卡级空态", () => {
    renderStage({ config: configWith([]) });
    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));

    expect(screen.getByText("试用已到期")).toBeTruthy();
  });

  it("试用未开始且没有节点：流程进行时组内渲染准备行，不再给「开始试用」入口", () => {
    renderStage({
      config: configWith([]),
      trialState: "available",
      trialFlow: { phase: "join", failedStep: null, error: null },
    });
    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));

    const official = screen.getByRole("group", { name: "Veyl 试用" });
    expect(
      within(official).getByText("正在准备试用节点"),
    ).toBeTruthy();
    expect(within(official).getByText("拉取预置配置")).toBeTruthy();
    expect(within(official).getByText("加入节点池")).toBeTruthy();
    expect(within(official).getByText("逐个测速")).toBeTruthy();
    expect(
      within(official).queryByRole("button", { name: "开始试用" }),
    ).toBeNull();
    expect(screen.queryByText("试用已到期")).toBeNull();
  });

  it("只有自有节点、试用未开始且没有流程：不渲染试用组，也不给假准备行", () => {
    renderStage({
      config: configWith([OWNED]),
      trialState: "available",
    });

    expect(screen.queryByRole("group", { name: "Veyl 试用" })).toBeNull();
    expect(screen.queryByText("正在准备试用节点")).toBeNull();
    expect(screen.queryByText("节点还没准备好")).toBeNull();
  });

  it("试用未开始、流程已完成且试用行被删光：不渲染空组头", () => {
    renderStage({
      config: configWith([OWNED]),
      trialState: "available",
      trialFlow: { phase: "done", failedStep: null, error: null },
    });

    expect(screen.queryByRole("group", { name: "Veyl 试用" })).toBeNull();
    expect(screen.queryByText("正在准备试用节点")).toBeNull();
    expect(screen.queryByText("试用已到期")).toBeNull();
  });

  it("试用未开始、流程已完成且空池：落到期卡", () => {
    renderStage({
      config: configWith([]),
      trialState: "available",
      trialFlow: { phase: "done", failedStep: null, error: null },
    });

    expect(screen.getByText("试用已到期")).toBeTruthy();
    expect(screen.queryByRole("group", { name: "Veyl 试用" })).toBeNull();
    expect(screen.queryByText("正在准备试用节点")).toBeNull();
  });

  it("首连提示：试用未开始且选中试用节点时显示", () => {
    renderStage({
      config: configWith([FREE, OWNED]),
      trialState: "available",
    });

    expect(screen.getByText("连接后开始 7 天试用。")).toBeTruthy();
  });

  it("首连提示：没有本地选中时按连接目标判断，nodes[0] 是试用节点就显示", () => {
    renderStage({
      config: { ...configWith([FREE, OWNED]), current_node_id: null },
      trialState: "available",
    });

    expect(screen.getByText("连接后开始 7 天试用。")).toBeTruthy();
  });

  it("首连提示：流程已完成但选中自有节点时不显示", () => {
    renderStage({
      config: configWith([OWNED]),
      trialState: "available",
      trialFlow: { phase: "done", failedStep: null, error: null },
    });

    expect(screen.queryByText("连接后开始 7 天试用。")).toBeNull();
  });

  it("首连提示：准备流程进行中且没有连接目标时显示", () => {
    renderStage({
      config: null,
      trialState: "available",
      trialFlow: { phase: "join", failedStep: null, error: null },
    });

    expect(screen.getByText("连接后开始 7 天试用。")).toBeTruthy();
  });

  it("首连提示：准备流程失败且没有连接目标时不显示", () => {
    renderStage({
      config: null,
      trialState: "available",
      trialFlow: { phase: "failed", failedStep: "fetch", error: null },
    });

    expect(screen.queryByText("连接后开始 7 天试用。")).toBeNull();
  });

  it("首连提示：试用进行中、已到期、状态未知时都不显示", () => {
    const { rerender } = renderStage({
      config: configWith([FREE, OWNED]),
      trialState: "active",
    });
    expect(screen.queryByText("连接后开始 7 天试用。")).toBeNull();

    rerender(
      stageElement({ config: configWith([FREE, OWNED]), trialState: "expired" }),
    );
    expect(screen.queryByText("连接后开始 7 天试用。")).toBeNull();

    rerender(
      stageElement({ config: configWith([FREE, OWNED]), trialState: null }),
    );
    expect(screen.queryByText("连接后开始 7 天试用。")).toBeNull();
  });

  it("首连提示：已连接时不显示", () => {
    renderStage({
      config: configWith([FREE, OWNED]),
      trialState: "available",
      connection: "connected",
      runtime: runtime({ state: "running" }),
    });

    expect(screen.queryByText("连接后开始 7 天试用。")).toBeNull();
  });

  it("试用进行中但空池：落到期卡，不再说节点还没准备好", () => {
    renderStage({ config: configWith([]), trialState: "active" });
    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));

    expect(screen.getByText("试用已到期")).toBeTruthy();
    expect(screen.queryByText("节点还没准备好")).toBeNull();
    expect(screen.queryByRole("group", { name: "Veyl 试用" })).toBeNull();
  });

  it("试用进行中、池里有自有节点但没有试用行：不渲染空组头，也不出到期卡", () => {
    renderStage({ config: configWith([OWNED]), trialState: "active" });

    expect(screen.queryByRole("group", { name: "Veyl 试用" })).toBeNull();
    expect(screen.queryByText("试用已到期")).toBeNull();
    expect(screen.queryByText("节点还没准备好")).toBeNull();
  });

  it("试用准备中：三步链标当前步骤，live region 逐步播报", () => {
    const { rerender } = renderStage({
      config: configWith([OWNED]),
      trialState: "active",
      trialFlow: { phase: "fetch", failedStep: null, error: null },
    });
    const row = screen
      .getByText("正在准备试用节点")
      .closest(".stage-trial-progress") as HTMLElement;
    expect(row).not.toBeNull();
    const live = within(row).getByRole("status");
    expect(live.textContent).toBe("当前：拉取预置配置");
    // 完整三步链都在，当前步骤加重并标 aria-current。
    expect(screen.getByText("拉取预置配置").className).toContain("is-current");
    expect(screen.getByText("拉取预置配置").getAttribute("aria-current")).toBe(
      "step",
    );
    expect(screen.getByText("加入节点池").className).not.toContain("is-current");
    expect(
      screen.getByText("加入节点池").getAttribute("aria-current"),
    ).toBeNull();
    expect(screen.getByText("逐个测速").getAttribute("aria-current")).toBeNull();

    rerender(
      stageElement({
        config: configWith([OWNED]),
        trialState: "active",
        trialFlow: { phase: "join", failedStep: null, error: null },
      }),
    );
    expect(screen.getByText("加入节点池").className).toContain("is-current");
    expect(screen.getByText("加入节点池").getAttribute("aria-current")).toBe(
      "step",
    );
    expect(live.textContent).toBe("当前：加入节点池");

    rerender(
      stageElement({
        config: configWith([OWNED]),
        trialState: "active",
        trialFlow: { phase: "probe", failedStep: null, error: null },
      }),
    );
    expect(screen.getByText("逐个测速").className).toContain("is-current");
    expect(screen.getByText("逐个测速").getAttribute("aria-current")).toBe(
      "step",
    );
    expect(live.textContent).toBe("当前：逐个测速");
  });

  it("available 准备失败：只留失败行，不再叠准备行或兜底文案", () => {
    renderStage({
      config: configWith([]),
      trialState: "available",
      onRetryTrial: vi.fn(),
      trialFlow: {
        phase: "failed",
        failedStep: "fetch",
        error: "没拉到预置配置，再试一次。",
      },
    });

    expect(screen.getByText("试用节点没准备好。")).toBeTruthy();
    expect(screen.queryByText("正在准备试用节点")).toBeNull();
    expect(screen.queryByText("拉取预置配置")).toBeNull();
    expect(screen.queryByText("节点还没准备好")).toBeNull();
    expect(screen.queryByText("试用已到期")).toBeNull();
  });

  it("试用准备失败：说明原因并可重试；重试后回到准备行", () => {
    const onRetryTrial = vi.fn();
    const { rerender } = renderStage({
      config: configWith([OWNED]),
      trialState: "active",
      trialFlow: {
        phase: "failed",
        failedStep: "fetch",
        error: "没拉到预置配置，再试一次。",
      },
      onRetryTrial,
    });

    expect(screen.getByText("试用节点没准备好。")).toBeTruthy();
    expect(screen.getByText("没拉到预置配置，再试一次。")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(onRetryTrial).toHaveBeenCalledTimes(1);

    rerender(
      stageElement({
        config: configWith([OWNED]),
        trialState: "active",
        trialFlow: { phase: "fetch", failedStep: null, error: null },
        onRetryTrial,
      }),
    );
    expect(screen.getByText("正在准备试用节点")).toBeTruthy();
  });

  it("测速失败且有试用行：行保留并给「跳过测速」；其它步骤失败不给", () => {
    const onSkipTrialProbe = vi.fn();
    const { rerender } = renderStage({
      config: configWith([FREE]),
      trialState: "active",
      trialFlow: {
        phase: "failed",
        failedStep: "probe",
        error: "两个节点都没测成。",
      },
      onSkipTrialProbe,
    });

    const official = screen.getByRole("group", { name: "Veyl 试用" });
    expect(within(official).getByText("洛杉矶 02")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "跳过测速" }));
    expect(onSkipTrialProbe).toHaveBeenCalledTimes(1);

    rerender(
      stageElement({
        config: configWith([FREE]),
        trialState: "active",
        trialFlow: { phase: "failed", failedStep: "fetch", error: null },
        onSkipTrialProbe,
      }),
    );
    expect(screen.queryByRole("button", { name: "跳过测速" })).toBeNull();
  });

  it("空池（config 为 null）且没有流程：准备行占位，不闪到期卡", () => {
    renderStage({
      config: null,
      trialState: "available",
    });

    const connect = screen.getByRole("button", {
      name: "连接节点",
    }) as HTMLButtonElement;
    expect(connect.disabled).toBe(true);
    const official = screen.getByRole("group", { name: "Veyl 试用" });
    expect(within(official).getByText("正在准备试用节点")).toBeTruthy();
    expect(within(official).getByText("逐个测速")).toBeTruthy();
    // 流程还没建立：没有当前步骤，也不播报空的「当前：」。
    const row = within(official)
      .getByText("正在准备试用节点")
      .closest(".stage-trial-progress") as HTMLElement;
    expect(row.querySelector('[aria-current="step"]')).toBeNull();
    expect(within(row).getByRole("status").textContent).toBe("");
    expect(screen.queryByText("试用已到期")).toBeNull();
    expect(screen.queryByRole("group", { name: "我的服务器" })).toBeNull();
  });

  it("试用状态未知且没有行：不渲染空的 Veyl 试用组", () => {
    renderStage({ config: configWith([OWNED]) });

    expect(screen.queryByRole("group", { name: "Veyl 试用" })).toBeNull();
    const owned = screen.getByRole("group", { name: "我的服务器" });
    expect(within(owned).getByText("东京 1 号")).toBeTruthy();
  });

  it("active 但到期时间已过：先判过期，不显示准备中", () => {
    renderStage({
      config: configWith([]),
      trialState: "active",
      trialExpiresAt: new Date(Date.now() - 3_600_000).toISOString(),
    });
    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));

    const official = screen.queryByRole("group", { name: "Veyl 试用" });
    expect(official).toBeNull();
    expect(screen.queryByText("节点还没准备好")).toBeNull();
    expect(screen.queryByText("试用已到期：免费节点已不可用")).toBeNull();
  });

  it("空池首次导入：自动切到自定义标签", () => {
    const { rerender } = renderStage({ config: configWith([]) });
    expect(screen.getAllByRole("tab")).toHaveLength(3);

    rerender(stageElement({ config: configWith([CUSTOM]) }));
    expect(
      screen.getByRole("tab", { name: /自定义节点/ }).getAttribute(
        "aria-selected",
      ),
    ).toBe("true");
    expect(
      within(screen.getByRole("group", { name: "自定义节点" })).getByText(
        "自建 03",
      ),
    ).toBeTruthy();
  });

  it("种子 / 公开节点刷新不抢用户所在的标签", () => {
    const { rerender } = renderStage({ config: configWith([OWNED]) });
    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));

    rerender(stageElement({ config: configWith([OWNED, FREE]) }));
    expect(
      screen.getByRole("tab", { name: /我的服务器/ }).getAttribute(
        "aria-selected",
      ),
    ).toBe("true");

    rerender(stageElement({ config: configWith([OWNED, FREE, COMMUNITY]) }));
    expect(
      screen.getByRole("tab", { name: /我的服务器/ }).getAttribute(
        "aria-selected",
      ),
    ).toBe("true");
  });

  it("批量导入多个：切到最后一条新节点所在的标签", () => {
    const { rerender } = renderStage({ config: configWith([OWNED]) });
    const MANUAL_B: ConfigDetail["nodes"][number] = {
      ...CUSTOM,
      node_id: "c4",
      name: "自建 04",
      server: "192.0.2.31",
    };

    rerender(stageElement({ config: configWith([OWNED, CUSTOM, MANUAL_B]) }));
    expect(
      screen.getByRole("tab", { name: /自定义节点/ }).getAttribute(
        "aria-selected",
      ),
    ).toBe("true");
  });

  it("Veyl 试用组标题：节点数 + 倒计时 / 试用中 / 到期隐藏", () => {
    const inDays = (days: number) =>
      new Date(Date.now() + days * 86_400_000).toISOString();
    const hintText = () =>
      document.querySelector(".stage-group-head__meta")?.textContent;

    // 取整与边界由 labels.test.ts 统一钉住，这里只验证组标题确实读那份口径。
    const { rerender } = renderStage({
      config: configWith([OWNED, FREE]),
      trialExpiresAt: inDays(3.2),
    });
    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));
    expect(hintText()).toBe("1 个节点 · 剩 3 天");
    expect(hintText()).not.toContain("试用中");
    expect(hintText()).not.toContain("已到期");

    rerender(
      stageElement({ config: configWith([OWNED, FREE]), trialExpiresAt: null }),
    );
    expect(hintText()).toBe("1 个节点 · 试用中");
    expect(hintText()).not.toContain("剩");

    rerender(
      stageElement({
        config: configWith([OWNED, FREE]),
        trialExpiresAt: "not-a-date",
      }),
    );
    expect(hintText()).toBe("1 个节点 · 试用中");

    rerender(
      stageElement({
        config: configWith([OWNED, FREE]),
        trialExpiresAt: inDays(-0.1),
      }),
    );
    // 到期后试用组整组隐藏（批 2 由到期卡接管），旧免费 tab 提醒已删除。
    expect(hintText()).toBeUndefined();
    expect(screen.queryByText("试用已到期：免费节点已不可用")).toBeNull();
  });

  it("最快标记仍在Veyl 试用组的行内，不进组标题", () => {
    renderStage({
      config: configWith([OWNED, FREE]),
      nodeProbes: probes({
        results: { o1: probeResult("o1", 90), f2: probeResult("f2", 42) },
      }),
      preselect: { configId: "cfg_1", nodeId: "f2", nonce: 1, markFastest: true },
    });

    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));
    const trialGroup = screen.getByRole("group", { name: "Veyl 试用" });
    expect(trialGroup.querySelector(".stage-node-group__head .stage-node__fastest")).toBeNull();
    expect(
      nodeRows(trialGroup)[0]
        .querySelector(".stage-node__fastest")?.textContent,
    ).toBe("最快");
  });

  it("选中的自建节点测不通：给线路提示；整批测完失败时两行并存", () => {
    const view = renderStage({
      config: configWith([OWNED]),
      nodeProbes: probes({ results: { o1: failedProbe("o1") } }),
    });

    expect(
      screen.getAllByText(/你当前的网络到那个地区的线路不通很常见/),
    ).toHaveLength(1);

    // 真实点完测速：整批失败提示与线路提示同时出现，文字可分辨。
    view.rerender(
      stageElement({
        config: configWith([OWNED]),
        nodeProbes: probes({
          finished: probeFinished({ ok: 0, failed: 1, total: 1 }),
          results: { o1: failedProbe("o1") },
        }),
      }),
    );
    expect(screen.getByText("这次都没测通。")).toBeTruthy();
    expect(screen.getAllByText(/线路不通很常见/)).toHaveLength(1);
    expect(document.querySelectorAll(".stage-card__probe-note")).toHaveLength(2);
  });

  it("免费节点测不通、或自建节点只是没测成：不给线路提示", () => {
    renderStage({
      config: configWith([FREE]),
      nodeProbes: probes({ results: { f2: failedProbe("f2") } }),
    });
    expect(screen.queryByText(/线路不通很常见/)).toBeNull();
    cleanup();

    renderStage({
      config: configWith([OWNED]),
      nodeProbes: probes({ results: { o1: untestedProbe("o1") } }),
    });
    expect(screen.queryByText(/线路不通很常见/)).toBeNull();
  });

  it("只按选中的那台判断：别的自建节点失败不算", () => {
    const OTHER: ConfigDetail["nodes"][number] = {
      ...OWNED,
      node_id: "o2",
      name: "大阪 2 号",
    };

    // 选中的是免费节点，另一台自建失败：不提示。
    renderStage({
      config: configWith([FREE, OTHER]),
      nodeProbes: probes({
        results: { f2: probeResult("f2", 50), o2: failedProbe("o2") },
      }),
    });
    expect(screen.queryByText(/线路不通很常见/)).toBeNull();
    cleanup();

    // 选中的自建没测成，另一台自建失败：不提示。
    renderStage({
      config: configWith([OWNED, OTHER]),
      nodeProbes: probes({
        results: { o1: untestedProbe("o1"), o2: failedProbe("o2") },
      }),
    });
    expect(screen.queryByText(/线路不通很常见/)).toBeNull();
    cleanup();

    // 反过来：选中的自建失败，另一台没测成：提示。
    renderStage({
      config: configWith([OWNED, OTHER]),
      nodeProbes: probes({
        results: { o1: failedProbe("o1"), o2: untestedProbe("o2") },
      }),
    });
    expect(screen.getAllByText(/线路不通很常见/)).toHaveLength(1);
  });

  it("线路提示只属于「我的服务器」栏目", () => {
    renderStage({
      config: configWith([OWNED, CUSTOM]),
      nodeProbes: probes({ results: { o1: failedProbe("o1") } }),
    });

    // 当前选中的是托管节点：提示落在这条栏目里。
    expect(screen.getByText(/线路不通很常见/)).toBeTruthy();

    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));
    expect(screen.queryByText(/线路不通很常见/)).toBeNull();

    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));
    expect(screen.getByText(/线路不通很常见/)).toBeTruthy();
  });

  it("单组超过 12 个节点才出现搜索；搜索只过滤当前组", () => {
    const many = Array.from({ length: 13 }, (_, index) => ({
      ...OWNED,
      node_id: `o${index + 1}`,
      name: `东京 ${String(index + 1).padStart(2, "0")} 号`,
    }));
    renderStage({ config: configWith(many) });

    const search = screen.getByRole("searchbox");
    expect(search).toBeTruthy();
    expect(nodeRows()).toHaveLength(13);

    fireEvent.change(search, { target: { value: "13" } });
    expect(nodeRows()).toHaveLength(1);
    expect(screen.getByText("东京 13 号")).toBeTruthy();

    fireEvent.change(search, { target: { value: "没有这个" } });
    expect(screen.getByText("没有匹配的节点")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "清除搜索" }));
    expect(nodeRows()).toHaveLength(13);
  });

  it("12 个及以下不出现搜索框", () => {
    const nodes = Array.from({ length: 12 }, (_, index) => ({
      ...OWNED,
      node_id: `o${index + 1}`,
      name: `东京 ${String(index + 1).padStart(2, "0")} 号`,
    }));
    renderStage({ config: configWith(nodes) });

    expect(screen.queryByRole("searchbox")).toBeNull();
  });

  it("我的服务器搜索命中试用节点：只出现 Veyl 试用组，不留空的自有组", () => {
    const many = Array.from({ length: 13 }, (_, index) => ({
      ...OWNED,
      node_id: `o${index + 1}`,
      name: `东京 ${String(index + 1).padStart(2, "0")} 号`,
    }));
    renderStage({ config: configWith([...many, FREE]) });

    fireEvent.change(screen.getByRole("searchbox"), {
      target: { value: "洛杉矶" },
    });

    const official = screen.getByRole("group", { name: "Veyl 试用" });
    expect(nodeRows(official)).toHaveLength(1);
    expect(within(official).getByText("洛杉矶 02")).toBeTruthy();
    expect(screen.queryByRole("group", { name: "我的服务器" })).toBeNull();
    expect(screen.queryByText("还没有服务器节点")).toBeNull();
    expect(screen.queryByText("没有匹配的节点")).toBeNull();
  });

  it("到期且 Host 没清池、有自有服务器：搜索命中种子名给搜索空态，不留空白", () => {
    const seeds = Array.from({ length: 13 }, (_, index) => ({
      ...FREE,
      node_id: `s${index + 1}`,
      name: `试用 ${String(index + 1).padStart(2, "0")}`,
    }));
    renderStage({
      config: configWith(seeds),
      trialState: "expired",
      hasOwnServers: true,
    });

    fireEvent.change(screen.getByRole("searchbox"), {
      target: { value: "试用 01" },
    });

    expect(screen.getByText("没有匹配的节点")).toBeTruthy();
    expect(
      screen.queryByText("暂无可用节点，去「我的服务器」查看。"),
    ).toBeNull();
  });

  it("主按钮固定在 Hero 内，排在节点卡之前", () => {
    renderStage();

    const hero = document.querySelector(".stage-hero") as HTMLElement;
    expect(hero).toBeTruthy();
    const primary = screen.getByRole("button", { name: "连接节点" });
    expect(hero.contains(primary)).toBe(true);

    const card = document.querySelector(
      ".stage-card",
    ) as HTMLElement;
    expect(
      primary.compareDocumentPosition(card) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
  });
});

describe("免费节点到期后就地拒绝", () => {
  const OWNED: ConfigDetail["nodes"][number] = {
    node_id: "o1",
    name: "东京 1 号",
    server: "198.51.100.1",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "owned",
    created_at: 0,
  };
  const FREE: ConfigDetail["nodes"][number] = {
    node_id: "f2",
    name: "洛杉矶 02",
    server: "203.0.113.9",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "seed",
    created_at: 0,
  };

  function configWith(
    nodes: ConfigDetail["nodes"],
    current: string | null = nodes[0]?.node_id ?? null,
  ): ConfigDetail {
    return { ...CONFIG, node_count: nodes.length, current_node_id: current, nodes };
  }

  const inHours = (hours: number) =>
    new Date(Date.now() + hours * 3_600_000).toISOString();

  it("试用到期：试用组整组换成到期卡，不列可点行", () => {
    const onSwitchNode = vi.fn(async () => ({ ok: true as const }));
    const onStart = vi.fn();
    renderStage({
      config: configWith([OWNED, FREE], FREE.node_id),
      trialExpiresAt: inHours(-1),
      onSwitchNode,
      onStart,
    });

    // 到期卡：标题、正文与「新建节点」；host 还没清池也不列试用行。
    const card = screen.getByRole("group", { name: "试用已到期" });
    expect(
      within(card).getByText(
        "试用节点已从节点池移除，每人只有一次。建一台自己的服务器，节点可以导出到手机和另一台电脑。",
      ),
    ).toBeTruthy();
    // 试用组与元信息消失；旧的到期提醒与「知道了」也已删除。
    expect(screen.queryByRole("group", { name: "Veyl 试用" })).toBeNull();
    expect(screen.queryByText("试用已到期：免费节点已不可用")).toBeNull();
    expect(screen.queryByRole("button", { name: "知道了" })).toBeNull();
    // 到期后不再列试用行（自有行仍可点）。
    expect(
      document.querySelector("#stage-node-list")?.textContent,
    ).not.toContain("洛杉矶 02");
    expect(onSwitchNode).not.toHaveBeenCalled();
    expect(onStart).not.toHaveBeenCalled();
  });

  it("到期卡「新建节点」点击回调；不传回调时只显示文案", () => {
    const onNewNode = vi.fn();
    const { rerender } = renderStage({
      config: configWith([OWNED]),
      trialState: "expired",
      onNewNode,
    });

    fireEvent.click(
      within(screen.getByRole("group", { name: "试用已到期" })).getByRole(
        "button",
        { name: "新建节点" },
      ),
    );
    expect(onNewNode).toHaveBeenCalledTimes(1);

    rerender(stageElement({ config: configWith([OWNED]), trialState: "expired" }));
    expect(
      within(screen.getByRole("group", { name: "试用已到期" })).queryByRole(
        "button",
        { name: "新建节点" },
      ),
    ).toBeNull();
  });

  it("试用有效期内：组底引导行「新建节点 · 服务器归你所有」点击回调", () => {
    const onNewNode = vi.fn();
    renderStage({
      config: configWith([FREE]),
      trialState: "active",
      onNewNode,
    });

    const guide = screen.getByRole("button", {
      name: /新建节点\s*服务器归你所有/,
    });
    fireEvent.click(guide);
    expect(onNewNode).toHaveBeenCalledTimes(1);
    // 引导行不是实心按钮：用透明背景的整行命中区。
    expect(guide.className).toContain("stage-trial-guide");
    expect(guide.className).not.toContain("btn--primary");
  });

  it("已有自有服务器：试用有效期内不渲染组底引导行", () => {
    renderStage({
      config: configWith([FREE, OWNED]),
      trialState: "active",
      onNewNode: vi.fn(),
      hasOwnServers: true,
    });

    expect(
      screen.queryByRole("button", { name: /新建节点\s*服务器归你所有/ }),
    ).toBeNull();
  });

  it("已有自有服务器：试用到期整张到期卡不渲染", () => {
    const onNewNode = vi.fn();
    renderStage({
      config: configWith([OWNED]),
      trialState: "expired",
      onNewNode,
      hasOwnServers: true,
    });

    expect(screen.queryByText("试用已到期")).toBeNull();
    expect(screen.queryByRole("group", { name: "试用已到期" })).toBeNull();
    expect(screen.queryByText(/试用节点已从节点池移除/)).toBeNull();
    expect(screen.queryByRole("button", { name: "新建节点" })).toBeNull();
    expect(onNewNode).not.toHaveBeenCalled();
    // 自有行照常显示。
    expect(
      within(
        document.querySelector("#stage-node-list") as HTMLElement,
      ).getByText("东京 1 号"),
    ).toBeTruthy();
  });

  it("已有自有服务器：到期且 Host 没清池也不渲染卡片或试用组", () => {
    renderStage({
      config: configWith([OWNED, FREE], FREE.node_id),
      trialExpiresAt: inHours(-1),
      onNewNode: vi.fn(),
      hasOwnServers: true,
    });

    expect(screen.queryByText("试用已到期")).toBeNull();
    expect(screen.queryByRole("group", { name: "Veyl 试用" })).toBeNull();
    expect(
      document.querySelector("#stage-node-list")?.textContent,
    ).not.toContain("洛杉矶 02");
    expect(screen.getByText("东京 1 号")).toBeTruthy();
  });

  it("已有自有服务器、到期且 Host 没清池：节点区给查看空态，不给新建", () => {
    renderStage({
      config: configWith([FREE]),
      trialState: "expired",
      onNewNode: vi.fn(),
      hasOwnServers: true,
    });

    expect(
      screen.getByText("暂无可用节点，去「我的服务器」查看。"),
    ).toBeTruthy();
    expect(screen.queryByText("试用已到期")).toBeNull();
    expect(
      screen.queryByRole("button", { name: /新建节点\s*服务器归你所有/ }),
    ).toBeNull();
    expect(screen.queryByRole("button", { name: "新建节点" })).toBeNull();
    expect(
      document.querySelector("#stage-node-list")?.textContent,
    ).not.toContain("洛杉矶 02");
  });

  it("已有自有服务器、空池：节点区给查看空态", () => {
    renderStage({
      config: configWith([]),
      trialState: "expired",
      hasOwnServers: true,
    });

    expect(
      screen.getByText("暂无可用节点，去「我的服务器」查看。"),
    ).toBeTruthy();
    expect(screen.queryByText("试用已到期")).toBeNull();
  });

  it("已有自有服务器、试用 available 且流程已完成：节点区给查看空态", () => {
    renderStage({
      config: configWith([]),
      trialState: "available",
      trialFlow: { phase: "done", failedStep: null, error: null },
      hasOwnServers: true,
    });

    expect(
      screen.getByText("暂无可用节点，去「我的服务器」查看。"),
    ).toBeTruthy();
    expect(screen.queryByText("试用已到期")).toBeNull();
    expect(screen.queryByRole("group", { name: "Veyl 试用" })).toBeNull();
  });

  it("已有自有服务器、建机中：节点区空态说明正在准备", () => {
    renderStage({
      config: configWith([]),
      trialState: "expired",
      hasOwnServers: true,
      installingServerCount: 1,
    });

    expect(
      screen.getByText("服务器正在准备，装好后节点会出现在这里。"),
    ).toBeTruthy();
    expect(
      screen.queryByText("暂无可用节点，去「我的服务器」查看。"),
    ).toBeNull();
  });

  it("已有自有服务器且有自有行：不显示节点区空态", () => {
    renderStage({
      config: configWith([OWNED]),
      trialState: "expired",
      hasOwnServers: true,
    });

    expect(
      screen.queryByText("暂无可用节点，去「我的服务器」查看。"),
    ).toBeNull();
    expect(
      screen.queryByText("服务器正在准备，装好后节点会出现在这里。"),
    ).toBeNull();
  });

  it("没有自有服务器、到期：到期卡与「新建节点」按原样出现", () => {
    const onNewNode = vi.fn();
    renderStage({
      config: configWith([FREE]),
      trialState: "expired",
      onNewNode,
      hasOwnServers: false,
    });

    const card = screen.getByRole("group", { name: "试用已到期" });
    fireEvent.click(within(card).getByRole("button", { name: "新建节点" }));
    expect(onNewNode).toHaveBeenCalledTimes(1);
    expect(
      screen.queryByText("暂无可用节点，去「我的服务器」查看。"),
    ).toBeNull();
  });

  /** 「我的服务器」列表要等控制面返回（实测 ~1.2 秒）：这期间不能把「还不知道」
      当成「一台也没有」，否则启动瞬间会闪一张与事实相反的引导卡。 */
  it("服务器列表还在读取：到期不闪引导卡，读回后才按真实数量判定", () => {
    const guideVisible = vi.fn();
    const onNewNode = vi.fn();
    const props = {
      config: configWith([FREE]),
      trialState: "expired" as const,
      onNewNode,
      serverLookupPending: true,
      onTrialNewNodeAvailabilityChange: guideVisible,
    };
    const { rerender } = renderStage(props);

    expect(screen.queryByRole("group", { name: "试用已到期" })).toBeNull();
    expect(guideVisible).toHaveBeenLastCalledWith(false);

    rerender(stageElement({ ...props, serverLookupPending: false }));

    expect(screen.getByRole("group", { name: "试用已到期" })).toBeTruthy();
    expect(guideVisible).toHaveBeenLastCalledWith(true);
  });

  it("服务器列表还在读取：试用组里不闪「新建节点」引导", () => {
    const props = {
      config: CONFIG,
      trialState: "active" as const,
      onNewNode: vi.fn(),
    };
    const { rerender } = renderStage({ ...props, serverLookupPending: true });

    // 组本身在场：否则「没有引导行」是空转断言。
    expect(screen.getByRole("group", { name: "Veyl 试用" })).toBeTruthy();
    expect(document.querySelector(".stage-trial-guide")).toBeNull();

    rerender(stageElement({ ...props, serverLookupPending: false }));

    expect(document.querySelector(".stage-trial-guide")).not.toBeNull();
  });

  it("服务器列表还在读取：自有栏给「正在读取服务器列表」而不是空白", () => {
    const props = {
      config: configWith([FREE]),
      trialState: "expired" as const,
    };
    const { rerender } = renderStage({ ...props, serverLookupPending: true });

    expect(screen.queryByRole("group", { name: "试用已到期" })).toBeNull();
    expect(screen.getByText("正在读取服务器列表…")).toBeTruthy();

    rerender(stageElement({ ...props, serverLookupPending: false }));

    expect(screen.getByRole("group", { name: "试用已到期" })).toBeTruthy();
    expect(screen.queryByText("正在读取服务器列表…")).toBeNull();
  });

  it("服务器列表读失败：同样不出到期卡，改说「读不到」", () => {
    const props = {
      config: configWith([FREE]),
      trialState: "expired" as const,
    };
    const { rerender } = renderStage({ ...props, serverLookupFailed: true });

    // 读失败时我们并不知道他有没有服务器：不能反过来引导他「去建一台」。
    expect(screen.queryByRole("group", { name: "试用已到期" })).toBeNull();
    expect(screen.getByText("服务器列表暂时读不到，稍后再试。")).toBeTruthy();

    // 失败标记清掉（读回了一次）后照原样出卡。
    rerender(stageElement({ ...props, serverLookupFailed: false }));

    expect(screen.getByRole("group", { name: "试用已到期" })).toBeTruthy();
    expect(screen.queryByText("服务器列表暂时读不到，稍后再试。")).toBeNull();
  });

  it("到期卡不在这一栏：自定义栏搜索没命中也给搜索空态，不留空白", () => {
    const manuals = Array.from({ length: 13 }, (_, index) => ({
      ...OWNED,
      node_id: `m${index + 1}`,
      name: `自建 ${String(index + 1).padStart(2, "0")}`,
      source: "manual" as const,
    }));
    renderStage({ config: configWith(manuals), trialState: "expired" });

    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));
    fireEvent.change(screen.getByRole("searchbox"), {
      target: { value: "没有这个" },
    });

    expect(screen.getByText("没有匹配的节点")).toBeTruthy();
  });

  it("「新建节点」入口可见性上报：引导行与到期卡为真，有自有服务器为假", () => {
    const guideVisible = vi.fn();
    const { rerender } = renderStage({
      config: configWith([FREE]),
      trialState: "active",
      onNewNode: vi.fn(),
      onTrialNewNodeAvailabilityChange: guideVisible,
    });
    expect(guideVisible).toHaveBeenLastCalledWith(true);

    const cardVisible = vi.fn();
    rerender(
      stageElement({
        config: configWith([]),
        trialState: "expired",
        onNewNode: vi.fn(),
        onTrialNewNodeAvailabilityChange: cardVisible,
      }),
    );
    expect(cardVisible).toHaveBeenLastCalledWith(true);

    const hidden = vi.fn();
    rerender(
      stageElement({
        config: configWith([FREE]),
        trialState: "active",
        onNewNode: vi.fn(),
        hasOwnServers: true,
        onTrialNewNodeAvailabilityChange: hidden,
      }),
    );
    expect(hidden).toHaveBeenLastCalledWith(false);
  });

  it("「新建节点」可见性随标签切换：切到免费为假，切回我的服务器恢复为真", () => {
    const availability = vi.fn();
    renderStage({
      config: configWith([FREE]),
      trialState: "active",
      onNewNode: vi.fn(),
      onTrialNewNodeAvailabilityChange: availability,
    });
    expect(availability).toHaveBeenLastCalledWith(true);

    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));
    expect(availability).toHaveBeenLastCalledWith(false);

    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));
    expect(availability).toHaveBeenLastCalledWith(true);
  });

  it("旧「知道了」本地键被忽略", () => {
    localStorage.setItem("veyl.ui.trialExpiredDismissed.v1", "1");
    renderStage({
      config: configWith([OWNED, FREE], FREE.node_id),
      trialExpiresAt: inHours(-1),
    });

    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));
    expect(screen.queryByRole("group", { name: "Veyl 试用" })).toBeNull();
    expect(screen.queryByText("试用已到期：免费节点已不可用")).toBeNull();
  });

  it("当前选中是过期行：主按钮禁用并给说明，换成自建后恢复", () => {
    renderStage({
      config: configWith([OWNED, FREE], FREE.node_id),
      trialExpiresAt: inHours(-1),
    });

    const blocked = screen.getByRole("button", {
      name: "连接节点",
    }) as HTMLButtonElement;
    expect(blocked.disabled).toBe(true);
    expect(
      screen.getByText("当前节点已到期，换一个节点再连接。"),
    ).toBeTruthy();

    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));
    fireEvent.click(
      nodeSelect(
        nodeRow("东京 1 号", screen.getByRole("group", { name: "我的服务器" })),
      ),
    );
    expect(
      screen.queryByText("当前节点已到期，换一个节点再连接。"),
    ).toBeNull();
    expect(
      (
        screen.getByRole("button", {
          name: "连接节点",
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(false);
  });

  it("已连接时自建节点照旧可切换，到期的试用组整组隐藏", () => {
    const onSwitchNode = vi.fn(async () => ({ ok: true as const }));
    renderStage({
      config: configWith([OWNED, FREE], OWNED.node_id),
      connection: "connected",
      runtime: runtime({
        state: "running",
        connected_since: new Date(Date.now() - 5000).toISOString(),
        health: {
          ...emptyRuntimeView().health,
          data_plane: true,
          checked_at: new Date().toISOString(),
        },
      }),
      trialExpiresAt: inHours(-1),
      onSwitchNode,
    });

    const ownedRow = nodeRows(
      screen.getByRole("group", { name: "我的服务器" }),
    )[0];
    expect(ownedRow.getAttribute("aria-disabled")).toBeNull();
    // 到期的试用行不再列出；旧的免费 tab 到期提醒也已删除。
    expect(screen.queryByRole("group", { name: "Veyl 试用" })).toBeNull();
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));
    expect(screen.queryByText("试用已到期：免费节点已不可用")).toBeNull();
    expect(document.querySelector("#stage-node-list .stage-node")).toBeNull();
    expect(onSwitchNode).not.toHaveBeenCalled();
    expect(
      (screen.getByRole("button", { name: "断开连接" }) as HTMLButtonElement)
        .disabled,
    ).toBe(false);
  });

  it("整池都过期：说明不指向不存在的替代节点", () => {
    renderStage({
      config: configWith([FREE], FREE.node_id),
      trialExpiresAt: inHours(-1),
    });

    expect(
      screen.getByText("试用已到期，试用节点已不可用。"),
    ).toBeTruthy();
    expect(
      screen.queryByText("当前节点已到期，换一个节点再连接。"),
    ).toBeNull();
  });

  it("已连接、当前正是过期 seed：主按钮仍是可点的断开", async () => {
    const onStop = vi.fn();
    renderStage({
      config: configWith([OWNED, FREE], FREE.node_id),
      connection: "connected",
      runtime: runtime({
        state: "running",
        connected_since: new Date(Date.now() - 5000).toISOString(),
        health: {
          ...emptyRuntimeView().health,
          data_plane: true,
          checked_at: new Date().toISOString(),
        },
      }),
      trialExpiresAt: inHours(-1),
      onStop,
    });

    await screen.findAllByText("已连接");
    const disconnect = screen.getByRole("button", {
      name: "断开连接",
    }) as HTMLButtonElement;
    expect(disconnect.disabled).toBe(false);
    fireEvent.click(disconnect);
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(
      screen.queryByText("当前节点已到期，换一个节点再连接。"),
    ).toBeNull();
  });

  it("到期前 1 小时的种子节点仍可点", () => {
    const onSwitchNode = vi.fn(async () => ({ ok: true as const }));
    renderStage({
      config: configWith([OWNED, FREE], OWNED.node_id),
      trialExpiresAt: inHours(1),
      onSwitchNode,
    });

    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));
    const trialRow = nodeRows(
      screen.getByRole("group", { name: "Veyl 试用" }),
    )[0];
    expect(trialRow.getAttribute("aria-disabled")).toBeNull();
    expect(trialRow.classList.contains("is-expired")).toBe(false);
    expect(trialRow.querySelector(".stage-node__sub")).toBeNull();

    fireEvent.click(trialRow);
    expect(nodeSelect(trialRow).getAttribute("aria-current")).toBe("true");
  });
});

describe("待接入的服务器节点", () => {
  const OWNED: ConfigDetail["nodes"][number] = {
    node_id: "o1",
    name: "东京 1 号",
    server: "198.51.100.1",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "owned",
    created_at: 0,
  };
  const FREE: ConfigDetail["nodes"][number] = {
    node_id: "f2",
    name: "洛杉矶 02",
    server: "203.0.113.9",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "seed",
    created_at: 0,
  };

  function configWith(
    nodes: ConfigDetail["nodes"],
    over: Partial<ConfigDetail> = {},
  ): ConfigDetail {
    return {
      ...CONFIG,
      node_count: nodes.length,
      current_node_id: nodes[0]?.node_id ?? null,
      nodes,
      ...over,
    };
  }

  it("渲染成禁用行，位于「我的服务器」组末尾且带「重新连接后可用」", () => {
    const onSwitchNode = vi.fn(async () => ({ ok: true as const }));
    renderStage({
      // node_count 故意写 3：顶部计数按节点行数，不读这个字段。
      config: configWith([FREE, OWNED], { node_count: 3 }),
      pendingServerNodes: [{ nodeId: "local_pending", name: "你的服务器4gUQ" }],
      onSwitchNode,
    });

    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));
    const ownedGroup = screen.getByRole("group", { name: "我的服务器" });
    const pendingRow = within(ownedGroup)
      .getByText("你的服务器4gUQ")
      .closest(".stage-node") as HTMLElement;
    expect(pendingRow).toBeTruthy();
    // 灰显、不可点、不是按钮：选中态只看配置里的节点。
    expect(pendingRow.classList.contains("is-pending")).toBe(true);
    expect(pendingRow.getAttribute("aria-disabled")).toBe("true");
    // 键盘不可达：没有 tabindex，Tab 会跳过它。
    expect(pendingRow.getAttribute("tabindex")).toBeNull();
    expect(pendingRow.tagName).not.toBe("BUTTON");
    expect(within(pendingRow).getByText("重新连接后可用")).toBeTruthy();
    // 排在可用节点后面。
    const rows = nodeRows(ownedGroup);
    expect(rows[rows.length - 1]).toBe(pendingRow);
    // 计数按全部来源：两条节点行（不等于故意写错的 node_count = 3）。
    const nodeCard = document.querySelector(
      ".stage-card",
    ) as HTMLElement;
    expect(within(nodeCard).getByText("2 个节点")).toBeTruthy();
    // 试用行与待接入行同在我的服务器：试用组在自有组之后。
    expect(
      within(screen.getByRole("group", { name: "Veyl 试用" })).getByText(
        "洛杉矶 02",
      ),
    ).toBeTruthy();

    fireEvent.click(pendingRow);
    expect(onSwitchNode).not.toHaveBeenCalled();
  });

  it("节点已在配置里时只保留正常行，同一 id 的待接入行不重复", () => {
    renderStage({
      config: configWith([FREE, OWNED]),
      pendingServerNodes: [
        { nodeId: OWNED.node_id, name: "已入池的服务器" },
        { nodeId: "local_dup", name: "同一台服务器" },
        { nodeId: "local_dup", name: "同一台服务器" },
      ],
    });

    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));
    expect(screen.queryByText("已入池的服务器")).toBeNull();
    expect(screen.getAllByText("东京 1 号")).toHaveLength(1);
    expect(screen.getAllByText("同一台服务器")).toHaveLength(1);
    // 去重后只剩一条待接入行。
    expect(screen.getAllByText("重新连接后可用")).toHaveLength(1);
    // 本组：1 个可用节点 + 1 个待接入行；试用行单独成组。
    const ownedGroup = screen.getByRole("group", { name: "我的服务器" });
    expect(nodeRows(ownedGroup)).toHaveLength(2);
    expect(screen.getByRole("tab", { name: /免费节点/ })).toBeTruthy();
  });
});

describe("隧道在跑但没有可用节点", () => {
  const EMPTY: ConfigDetail = {
    ...CONFIG,
    nodes: [],
    node_count: 0,
    current_node_id: null,
  };

  it("running + 没有任何节点：主按钮是「断开」，点它停掉隧道", async () => {
    const onStop = vi.fn();
    const onReconnect = vi.fn();
    renderStage({
      config: EMPTY,
      connection: "connected",
      runtime: runtime({
        state: "running",
        connected_since: new Date(Date.now() - 5000).toISOString(),
        health: {
          ...emptyRuntimeView().health,
          data_plane: false,
          checked_at: new Date().toISOString(),
        },
      }),
      onStop,
      onReconnect,
    });

    await screen.findAllByText("已连接，不通");
    // 指路文案跟着按钮走：没有节点可换，就不再叫用户点不存在的「重新连接」。
    expect(
      screen.getByText("没有可用节点了，点「断开」停掉隧道，再去处理节点。"),
    ).toBeTruthy();
    expect(screen.queryByText(/点上面的「重新连接」/)).toBeNull();
    const primary = screen.getByRole("button", {
      name: "断开连接",
    }) as HTMLButtonElement;
    expect(primary.disabled).toBe(false);
    expect(screen.queryByRole("button", { name: "重新连接" })).toBeNull();

    fireEvent.click(primary);
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(onReconnect).not.toHaveBeenCalled();
  });

  it("running + 有可用节点 + 不通：仍然是「重新连接」", async () => {
    const onStop = vi.fn();
    const onReconnect = vi.fn();
    renderStage({
      connection: "connected",
      runtime: runtime({
        state: "running",
        connected_since: new Date(Date.now() - 5000).toISOString(),
        health: {
          ...emptyRuntimeView().health,
          data_plane: false,
          checked_at: new Date().toISOString(),
        },
      }),
      onStop,
      onReconnect,
    });

    await screen.findAllByText("已连接，不通");
    // 有可用节点：指路文案保持原文案（sr-only 与可见段同句，段里查一次就够）。
    expect(
      document.querySelector(".stage-note")?.textContent,
    ).toContain("点上面的「重新连接」");
    fireEvent.click(screen.getByRole("button", { name: "重新连接" }));
    expect(onReconnect).toHaveBeenCalledTimes(1);
    expect(onStop).not.toHaveBeenCalled();
  });

  it("没有任何节点：主按钮是按规则禁用的「连接」", () => {
    const onStart = vi.fn();
    renderStage({ config: EMPTY, onStart });

    // 默认落在我的服务器：空池统一落到期卡；免费标签自己解释空态，不叠卡。
    expect(screen.getByText("试用已到期")).toBeTruthy();
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));
    expect(screen.queryByText("试用已到期")).toBeNull();
    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));
    expect(screen.getByText("试用已到期")).toBeTruthy();
    const primary = screen.getByRole("button", {
      name: "连接节点",
    }) as HTMLButtonElement;
    expect(primary.disabled).toBe(true);
    fireEvent.click(primary);
    expect(onStart).not.toHaveBeenCalled();
  });

  it("目标不可用但池里还有别的节点：指路先说断开再选一个", async () => {
    const DEAD: ConfigDetail["nodes"][number] = {
      node_id: "local_9",
      name: "东京 9 号",
      server: "198.51.100.9",
      port: 8388,
      method: "aes-256-gcm",
      protocol: "shadowsocks",
      source: "owned",
      created_at: 0,
    };
    const ALIVE: ConfigDetail["nodes"][number] = {
      ...DEAD,
      node_id: "local_8",
      name: "大阪 8 号",
    };
    renderStage({
      config: {
        ...CONFIG,
        node_count: 2,
        current_node_id: DEAD.node_id,
        nodes: [DEAD, ALIVE],
      },
      connection: "connected",
      danglingNodeIds: new Set([DEAD.node_id]),
      runtime: runtime({
        state: "running",
        connected_since: new Date(Date.now() - 5000).toISOString(),
        health: {
          ...emptyRuntimeView().health,
          data_plane: false,
          checked_at: new Date().toISOString(),
        },
      }),
    });

    await screen.findAllByText("已连接，不通");
    expect(
      screen.getByText("先点「断开」停掉隧道，再选一个节点连接。"),
    ).toBeTruthy();
    expect(screen.queryByText(/没有可用节点了/)).toBeNull();
    expect(
      (screen.getByRole("button", { name: "断开连接" }) as HTMLButtonElement)
        .disabled,
    ).toBe(false);
  });

  it("0 个节点但有待接入行：照常列待接入行，不落到期卡", () => {
    renderStage({
      config: EMPTY,
      pendingServerNodes: [{ nodeId: "local_pending", name: "你的服务器4gUQ" }],
    });

    expect(screen.getByText("重新连接后可用")).toBeTruthy();
    expect(screen.queryByText("试用已到期")).toBeNull();
  });

  it("失败态：没有目标行时次级「重新连接」也禁用", () => {
    const onStart = vi.fn();
    renderStage({
      config: EMPTY,
      runtime: runtime({ state: "failed" }),
      onStart,
    });

    const again = document.querySelector(
      "button.stage-secondary",
    ) as HTMLButtonElement;
    expect(again.textContent).toBe("重新连接");
    expect(again.disabled).toBe(true);
    fireEvent.click(again);
    expect(onStart).not.toHaveBeenCalled();
  });
});

describe("停机删除的悬挂节点", () => {
  const DEAD: ConfigDetail["nodes"][number] = {
    node_id: "local_9",
    name: "东京 9 号",
    server: "198.51.100.9",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "owned",
    created_at: 0,
  };
  const ALIVE: ConfigDetail["nodes"][number] = {
    ...DEAD,
    node_id: "local_8",
    name: "大阪 8 号",
  };
  const FREE: ConfigDetail["nodes"][number] = {
    node_id: "f2",
    name: "洛杉矶 02",
    server: "203.0.113.9",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "seed",
    created_at: 0,
  };
  const withNodes = (nodes: ConfigDetail["nodes"], current: string | null = nodes[0]?.node_id ?? null): ConfigDetail => ({
    ...CONFIG,
    node_count: nodes.length,
    current_node_id: current,
    nodes,
  });

  it("那一行写「停机删除」、不可点、不显示时延", () => {
    const onSwitchNode = vi.fn(async () => ({ ok: true as const }));
    renderStage({
      config: withNodes([DEAD, ALIVE], DEAD.node_id),
      danglingNodeIds: new Set([DEAD.node_id]),
      onSwitchNode,
    });

    const deadRow = nodeRows()[0];
    expect(deadRow.getAttribute("aria-disabled")).toBe("true");
    expect(deadRow.classList.contains("is-dangling")).toBe(true);
    expect(deadRow.querySelector(".stage-node__sub")?.textContent).toBe("停机删除");
    // 不能测速：右侧时延位不出现。
    expect(deadRow.querySelector(".stage-node__ms")).toBeNull();

    fireEvent.click(deadRow);
    expect(onSwitchNode).not.toHaveBeenCalled();
    expect(nodeSelect(deadRow).getAttribute("aria-current")).toBe("true");

    // 另一台正常节点照旧能选：点一下就顶掉当前那台。
    const aliveRow = nodeRows()[1];
    expect(aliveRow.getAttribute("aria-disabled")).toBeNull();
    fireEvent.click(aliveRow);
    expect(nodeSelect(aliveRow).getAttribute("aria-current")).toBe("true");
    expect(nodeSelect(deadRow).getAttribute("aria-current")).toBeNull();
  });

  it("悬挂的自建行不算替代节点：只剩过期免费行时按「免费节点已不可用」说", () => {
    renderStage({
      config: withNodes([DEAD, FREE], FREE.node_id),
      danglingNodeIds: new Set([DEAD.node_id]),
      trialExpiresAt: new Date(Date.now() - 3_600_000).toISOString(),
    });

    expect(screen.getByText("试用已到期，试用节点已不可用。")).toBeTruthy();
    expect(screen.queryByText("当前节点已到期，换一个节点再连接。")).toBeNull();
  });

  it("当前选中的就是悬挂节点：主按钮禁用，提示换一个", () => {
    const onStart = vi.fn();
    renderStage({
      config: withNodes([DEAD, ALIVE], DEAD.node_id),
      danglingNodeIds: new Set([DEAD.node_id]),
      onStart,
    });

    const primary = screen.getByRole("button", { name: "连接节点" });
    expect((primary as HTMLButtonElement).disabled).toBe(true);
    expect(
      screen.getByText("当前节点已停机删除，换一个节点再连接。"),
    ).toBeTruthy();
    fireEvent.click(primary);
    expect(onStart).not.toHaveBeenCalled();
  });

  it("池里只剩悬挂节点：引导去删或新建，主按钮同样禁用", () => {
    renderStage({
      config: withNodes([DEAD], DEAD.node_id),
      danglingNodeIds: new Set([DEAD.node_id]),
    });

    expect(
      screen.getByText("节点已停机删除，去我的服务器删除它，或新建一个节点。"),
    ).toBeTruthy();
    expect(
      (screen.getByRole("button", { name: "连接节点" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
  });

  it("失败态下面那个「重新连接」也不拿悬挂节点当目标", () => {
    const onStart = vi.fn();
    renderStage({
      config: withNodes([DEAD, ALIVE], DEAD.node_id),
      danglingNodeIds: new Set([DEAD.node_id]),
      runtime: runtime({ state: "failed" }),
      onStart,
    });

    const again = document.querySelector(
      "button.stage-secondary",
    ) as HTMLButtonElement;
    expect(again.textContent).toBe("重新连接");
    expect(again.disabled).toBe(true);
    fireEvent.click(again);
    expect(onStart).not.toHaveBeenCalled();
  });
});

describe("测不通时的智能诊断入口", () => {
  const OWNED: ConfigDetail["nodes"][number] = {
    ...CONFIG.nodes[1],
    node_id: "o1",
    name: "悉尼0.2u",
    source: "owned",
  };

  function withNodes(
    nodes: ConfigDetail["nodes"],
    current: string | null = nodes[0]?.node_id ?? null,
  ): ConfigDetail {
    return { ...CONFIG, node_count: nodes.length, current_node_id: current, nodes };
  }

  const mapServer = (nodeId: string) => (nodeId === "o1" ? "srv_o1" : null);

  it("自有坏行只给「智能诊断」：点击把服务器 id 与节点名交给 App，不切节点", () => {
    const onAnalyzeNode = vi.fn();
    const onAskAi = vi.fn();
    const onSwitchNode = vi.fn(async () => ({ ok: true as const }));
    renderStage({
      config: withNodes([OWNED, CONFIG.nodes[0]], OWNED.node_id),
      nodeProbes: probes({
        results: { o1: failedProbe("o1"), n1: probeResult("n1", 42) },
      }),
      onAskAi,
      onAnalyzeNode,
      serverIdForNode: mapServer,
      onSwitchNode,
    });

    const rows = nodeRows(
      screen.getByRole("group", { name: "我的服务器" }),
    );
    expect(within(rows[0]).queryByRole("button", { name: /问 AI/ })).toBeNull();
    const analyze = within(rows[0]).getByRole("button", {
      name: "对悉尼0.2u进行智能诊断",
    });

    fireEvent.click(analyze);
    expect(onAnalyzeNode).toHaveBeenCalledWith({
      serverId: "srv_o1",
      nodeName: "悉尼0.2u",
    });
    expect(onAskAi).not.toHaveBeenCalled();
    expect(onSwitchNode).not.toHaveBeenCalled();
    expect(nodeSelect(rows[0]).getAttribute("aria-current")).toBe("true");

    // 试用行同在我的服务器：那里也不给智能诊断。
    const trialGroup = screen.getByRole("group", { name: "Veyl 试用" });
    expect(
      within(trialGroup).queryByRole("button", { name: /智能诊断/ }),
    ).toBeNull();
  });

  it("服务器列表还没加载完：坏行先不弹「问 AI」，列表到齐后再给兜底入口", () => {
    const onAskAi = vi.fn();
    const onAskAiAboutNode = vi.fn();
    const base = {
      config: withNodes([OWNED], OWNED.node_id),
      nodeProbes: probes({ results: { o1: failedProbe("o1") } }),
      onAskAi,
      onAskAiAboutNode,
      onAnalyzeNode: vi.fn(),
      // 列表还没回来：映射不到服务器，诊断入口本来就没有；
      // 也不能拿固定提示冒充诊断，列表到齐后入口会自己出现。
      serverIdForNode: () => null,
    };

    renderStage({ ...base, serverLookupPending: true });
    const rows = nodeRows(
      screen.getByRole("group", { name: "我的服务器" }),
    );
    expect(within(rows[0]).getByText("测不通")).toBeTruthy();
    expect(
      within(rows[0]).queryByRole("button", {
        name: /智能诊断|咨询 AI|问 AI|更多操作/,
      }),
    ).toBeNull();
    cleanup();

    renderStage({ ...base, serverLookupPending: false });
    const after = nodeRows(
      screen.getByRole("group", { name: "我的服务器" }),
    );
    fireEvent.click(
      within(after[0]).getByRole("button", {
        name: "就悉尼0.2u测不通咨询 AI",
      }),
    );
    expect(onAskAiAboutNode).toHaveBeenCalledWith(
      "o1",
      expect.stringContaining("悉尼0.2u"),
    );
    expect(onAskAi).not.toHaveBeenCalled();
  });

  it("手动导入节点测不通：没有任何诊断入口", () => {
    const MANUAL: ConfigDetail["nodes"][number] = {
      ...CONFIG.nodes[0],
      node_id: "m1",
      name: "订阅节点",
      source: "manual",
    };
    const onAskAi = vi.fn();
    renderStage({
      config: withNodes([MANUAL], MANUAL.node_id),
      nodeProbes: probes({ results: { m1: failedProbe("m1") } }),
      onAskAi,
      onAnalyzeNode: vi.fn(),
      serverIdForNode: () => null,
    });

    expect(screen.queryByRole("button", { name: /智能诊断/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /咨询 AI/ })).toBeNull();
    // 自定义节点不归我们修：不出现「销毁重建」那条托管线路提示。
    expect(screen.queryByText(/线路不通很常见/)).toBeNull();
    expect(onAskAi).not.toHaveBeenCalled();
  });

  it("免费节点测不通：只有「测不通」文字，没有任何按钮", () => {
    const onAskAi = vi.fn();
    renderStage({
      config: withNodes([CONFIG.nodes[0]], CONFIG.nodes[0].node_id),
      nodeProbes: probes({ results: { n1: failedProbe("n1") } }),
      onAskAi,
      onAnalyzeNode: vi.fn(),
      serverIdForNode: () => null,
    });

    const row = nodeRows()[0];
    expect(within(row).getByText("测不通")).toBeTruthy();
    // 只有承担选中的按钮，没有诊断 / 问 AI / 更多入口。
    expect(nodeSelect(row)).toBeTruthy();
    expect(
      within(row).queryByRole("button", {
        name: /智能诊断|咨询 AI|问 AI|更多操作/,
      }),
    ).toBeNull();
    expect(
      screen.queryByRole("button", { name: /智能诊断|咨询 AI|问 AI/ }),
    ).toBeNull();
  });

  it("未测、测速中、停机删除、查不到服务器都不出现智能诊断入口", () => {
    const base = {
      onAskAi: vi.fn(),
      onAnalyzeNode: vi.fn(),
      serverIdForNode: mapServer,
    };

    for (const result of [probeResult("o1", 42), untestedProbe("o1")]) {
      renderStage({
        config: withNodes([OWNED], OWNED.node_id),
        nodeProbes: probes({ results: { o1: result } }),
        ...base,
      });
      expect(screen.queryByRole("button", { name: /智能诊断/ })).toBeNull();
      cleanup();
    }

    renderStage({
      config: withNodes([OWNED], OWNED.node_id),
      nodeProbes: probes({
        probing: new Set(["o1"]),
        results: { o1: failedProbe("o1") },
      }),
      ...base,
    });
    expect(screen.queryByRole("button", { name: /智能诊断/ })).toBeNull();
    cleanup();

    renderStage({
      config: withNodes([OWNED], OWNED.node_id),
      danglingNodeIds: new Set(["o1"]),
      nodeProbes: probes({ results: { o1: failedProbe("o1") } }),
      ...base,
    });
    expect(screen.queryByRole("button", { name: /智能诊断/ })).toBeNull();
    cleanup();

    renderStage({
      config: withNodes([OWNED], OWNED.node_id),
      nodeProbes: probes({ results: { o1: failedProbe("o1") } }),
      onAskAi: vi.fn(),
      onAnalyzeNode: vi.fn(),
      serverIdForNode: () => null,
    });
    expect(screen.queryByRole("button", { name: /智能诊断/ })).toBeNull();
  });
});

describe("周期同步发现当前节点变更（hero 提示）", () => {
  it("已连接时在 hero 给出提示，主按钮切成「重新连接」，点击走重连再测", async () => {
    const start = vi.fn(async () => ({ ok: true }));
    const onStaleConfigRetry = vi.fn();
    const onReconnectAndTest = vi.fn(async () => true);
    renderStage({
      runtime: runtime({ state: "running" }),
      nodeProbes: probes({ results: { n1: probeResult("n1", 42) }, start }),
      staleConfigNode: true,
      onStaleConfigRetry,
      onReconnectAndTest,
    });

    expect(screen.getByText("配置已变更，请重新连接")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "重新连接" }));

    await waitFor(() => expect(onReconnectAndTest).toHaveBeenCalledTimes(1));
    expect(onStaleConfigRetry).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(start).toHaveBeenCalledWith("cfg_1", ["n1"]));
  });

  it("没标记时不出提示，主按钮保持原义", () => {
    renderStage({
      runtime: runtime({ state: "running" }),
      nodeProbes: probes({ results: { n1: probeResult("n1", 42) } }),
    });
    expect(screen.queryByText("配置已变更，请重新连接")).toBeNull();
    expect(screen.getByRole("button", { name: "断开连接" })).toBeTruthy();
  });
});

describe("节点卡添加节点入口", () => {
  function subscriptionBridge(): AgentBridge {
    return {
      subscriptionList: vi.fn(async () => ({ subscriptions: [] })),
      subscribe: vi.fn(() => () => {}),
    } as unknown as AgentBridge;
  }

  function openCustomTab() {
    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));
  }

  function manualGroup(): HTMLElement {
    return screen.getByText("手动节点").closest(".stage-subgroup") as HTMLElement;
  }

  it("手动分组头的「添加节点」上报 onAddNode，卡片头不再有加号", () => {
    const onAddNode = vi.fn();
    renderStage({ onAddNode, bridge: subscriptionBridge() });

    openCustomTab();
    const cardActions = document.querySelector(
      ".stage-card__actions",
    ) as HTMLElement;
    expect(
      within(cardActions).queryByRole("button", { name: "添加节点" }),
    ).toBeNull();
    fireEvent.click(
      within(manualGroup()).getByRole("button", { name: "添加节点" }),
    );

    expect(onAddNode).toHaveBeenCalledTimes(1);
  });

  it("没有节点时手动分组头的入口仍然显示", () => {
    renderStage({
      config: { ...CONFIG, node_count: 0, nodes: [] },
      onAddNode: vi.fn(),
      bridge: subscriptionBridge(),
    });

    openCustomTab();
    expect(
      within(manualGroup()).getByRole("button", { name: "添加节点" }),
    ).toBeTruthy();
  });

  it("没传 onAddNode 时不渲染入口，但「添加订阅」仍在", () => {
    renderStage({ bridge: subscriptionBridge() });

    openCustomTab();
    expect(
      within(manualGroup()).queryByRole("button", { name: "添加节点" }),
    ).toBeNull();
    expect(
      within(manualGroup()).getByRole("button", { name: "添加订阅" }),
    ).toBeTruthy();
  });

  it("自定义空标签只有一个「添加节点」", () => {
    renderStage({
      config: {
        ...CONFIG,
        node_count: 1,
        current_node_id: "o1",
        nodes: [
          { ...CONFIG.nodes[0], node_id: "o1", name: "东京 1 号", source: "owned" },
        ],
      },
      onAddNode: vi.fn(),
      bridge: subscriptionBridge(),
    });

    openCustomTab();
    expect(
      screen.getAllByRole("button", { name: "添加节点" }),
    ).toHaveLength(1);
  });

  it("无订阅：手动分组头同时有「添加节点」与「添加订阅」，卡片头没有加号", () => {
    renderStage({ onAddNode: vi.fn(), bridge: subscriptionBridge() });

    openCustomTab();
    const actions = manualGroup().querySelector(
      ".stage-subgroup__actions",
    ) as HTMLElement;
    expect(actions).toBeTruthy();
    expect(
      within(actions).getByRole("button", { name: "添加节点" }),
    ).toBeTruthy();
    expect(
      within(actions).getByRole("button", { name: "添加订阅" }),
    ).toBeTruthy();
    const cardActions = document.querySelector(
      ".stage-card__actions",
    ) as HTMLElement;
    expect(
      within(cardActions).queryByRole("button", { name: "添加节点" }),
    ).toBeNull();
  });
});

describe("自定义节点标记", () => {
  function withSource(source: ConfigDetail["nodes"][number]["source"]) {
    return {
      ...CONFIG,
      node_count: 1,
      current_node_id: "n1",
      nodes: [{ ...CONFIG.nodes[0], source }],
    };
  }

  function customTag(): Element | null {
    const row = nodeRows()[0];
    return row.querySelector(".stage-node__custom");
  }

  it("订阅导入的节点显示「自定义」", () => {
    renderStage({ config: withSource("url") });

    expect(customTag()?.textContent).toBe("自定义");
  });

  it("手动填写的节点显示「自定义」", () => {
    renderStage({ config: withSource("manual") });

    expect(customTag()?.textContent).toBe("自定义");
  });

  it("托管服务器节点不显示「自定义」", () => {
    renderStage({ config: withSource("owned") });

    expect(customTag()).toBeNull();
  });

  it("免费节点不显示「自定义」", () => {
    renderStage({ config: withSource("seed") });

    expect(customTag()).toBeNull();
  });
});

describe("自定义节点移除", () => {
  const CUSTOM_CONFIG: ConfigDetail = {
    ...CONFIG,
    node_count: 3,
    current_node_id: "n3",
    nodes: [
      CONFIG.nodes[0],
      {
        node_id: "n2",
        name: "托管 01",
        server: "203.0.113.3",
        port: 8388,
        method: "aes-256-gcm",
        protocol: "shadowsocks",
        source: "owned",
        created_at: 0,
      },
      {
        node_id: "n3",
        name: "美国 01",
        server: "203.0.113.4",
        port: 8388,
        method: "aes-256-gcm",
        protocol: "shadowsocks",
        source: "url",
        created_at: 0,
      },
    ],
  };

  it("只有 url / manual 节点有「更多」入口，且 ⋯ 在时延左侧", () => {
    renderStage({ config: CUSTOM_CONFIG, onRemoveNode: vi.fn() });

    const more = screen.getByRole("button", { name: "更多操作：美国 01" });
    expect(more).toBeTruthy();
    expect(screen.queryByRole("button", { name: "更多操作：托管 01" })).toBeNull();
    expect(screen.queryByRole("button", { name: "更多操作：东京 01" })).toBeNull();

    const row = more.closest(".stage-node") as HTMLElement;
    const tail = row.querySelector(".stage-node__tail") as HTMLElement;
    expect([...tail.children][0].className).toContain("stage-node__more-wrap");
    expect([...tail.children][1].className).toContain("stage-node__ms");
  });

  it("自定义坏行：⋯ 在「测不通」左侧，测不通用报错红", () => {
    renderStage({
      config: CUSTOM_CONFIG,
      onRemoveNode: vi.fn(),
      nodeProbes: probes({ results: { n3: failedProbe("n3") } }),
    });

    const row = nodeRows(
      screen.getByRole("group", { name: "自定义节点" }),
    )[0];
    const tail = row.querySelector(".stage-node__tail") as HTMLElement;
    const kids = [...tail.children];
    expect(kids[0].className).toContain("stage-node__more-wrap");
    expect(kids[1].className).toContain("stage-node__ms");
    expect(kids[1].classList.contains("is-bad")).toBe(true);
  });

  it("传了编辑回调时菜单先给「编辑节点」，点了把节点交给调用方", () => {
    const onEditNode = vi.fn();
    const onRemoveNode = vi.fn(async () => ({ ok: true }));
    renderStage({ config: CUSTOM_CONFIG, onEditNode, onRemoveNode });

    fireEvent.click(screen.getByRole("button", { name: "更多操作：美国 01" }));
    expect(
      screen.getAllByRole("menuitem").map((item) => item.textContent),
    ).toEqual(["编辑节点", "移除节点"]);

    fireEvent.click(screen.getByRole("menuitem", { name: "编辑节点" }));

    expect(onEditNode).toHaveBeenCalledTimes(1);
    expect(onEditNode.mock.calls[0][0]).toMatchObject({
      node_id: "n3",
      name: "美国 01",
      source: "url",
    });
    expect(onRemoveNode).not.toHaveBeenCalled();
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("菜单放不下时向上展开，放得下就向下", () => {
    const rect = (top: number, bottom: number) =>
      ({
        top,
        bottom,
        left: 0,
        right: 0,
        width: 0,
        height: bottom - top,
        x: 0,
        y: top,
        toJSON: () => ({}),
      }) as DOMRect;

    const { unmount } = renderStage({
      config: CUSTOM_CONFIG,
      onRemoveNode: vi.fn(),
      onEditNode: vi.fn(),
    });
    const card = document.querySelector(
      ".stage-card",
    ) as HTMLElement;
    vi.spyOn(card, "getBoundingClientRect").mockReturnValue(rect(0, 400));
    const tight = screen.getByRole("button", { name: "更多操作：美国 01" });
    vi.spyOn(tight, "getBoundingClientRect").mockReturnValue(rect(380, 420));
    fireEvent.click(tight);
    expect(
      document.querySelector(".stage-node__menu")?.className,
    ).toContain("stage-node__menu--up");
    unmount();

    renderStage({
      config: CUSTOM_CONFIG,
      onRemoveNode: vi.fn(),
      onEditNode: vi.fn(),
    });
    const tallCard = document.querySelector(
      ".stage-card",
    ) as HTMLElement;
    vi.spyOn(tallCard, "getBoundingClientRect").mockReturnValue(rect(0, 900));
    const roomy = screen.getByRole("button", { name: "更多操作：美国 01" });
    vi.spyOn(roomy, "getBoundingClientRect").mockReturnValue(rect(380, 420));
    fireEvent.click(roomy);
    expect(
      document.querySelector(".stage-node__menu")?.className,
    ).not.toContain("stage-node__menu--up");
  });

  it("测速只测当前标签里的节点，切标签后范围跟着换", () => {
    const onProbe = vi.fn();
    renderStage({ config: CUSTOM_CONFIG, onProbe });
    const nodeCard = document.querySelector(
      ".stage-card",
    ) as HTMLElement;

    // 当前选中在自定义组的 n3（美国 01）。
    fireEvent.click(within(nodeCard).getByRole("button", { name: "测速" }));
    expect(onProbe).toHaveBeenLastCalledWith(["n3"]);

    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));
    fireEvent.click(within(nodeCard).getByRole("button", { name: "测速" }));
    // 我的服务器覆盖自有 + 试用两组，顺序与显示一致（自有行在前）。
    expect(onProbe).toHaveBeenLastCalledWith(["n2", "n1"]);
  });

  it("免费标签的测速只测公开节点", () => {
    const onProbe = vi.fn();
    renderStage({
      config: {
        ...CUSTOM_CONFIG,
        node_count: 4,
        nodes: [
          ...CUSTOM_CONFIG.nodes,
          {
            node_id: "m9",
            name: "公开 09",
            server: "198.51.100.69",
            port: 8388,
            method: "aes-256-gcm",
            protocol: "shadowsocks",
            source: "community",
            created_at: 0,
          },
        ],
      },
      onProbe,
      community: {
        consented: true,
        nodeCount: 1,
        checkedAt: null,
        pending: null,
        lastError: null,
      },
    });
    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));
    const nodeCard = document.querySelector(".stage-card") as HTMLElement;

    fireEvent.click(within(nodeCard).getByRole("button", { name: "测速" }));
    expect(onProbe).toHaveBeenLastCalledWith(["m9"]);
  });

  it("测速反馈跟着栏目走：切标签不带走上一栏的结论", () => {
    const onProbe = vi.fn();
    renderStage({
      config: CUSTOM_CONFIG,
      onProbe,
      nodeProbes: probes({
        finished: probeFinished({ ok: 0, failed: 3, total: 3 }),
        results: {
          n1: failedProbe("n1"),
          n2: failedProbe("n2"),
          n3: failedProbe("n3"),
        },
      }),
    });
    const nodeCard = document.querySelector(
      ".stage-card",
    ) as HTMLElement;

    // 当前在自定义组：自动批次的结论落在这里。
    expect(within(nodeCard).getByText("这次都没测通。")).toBeTruthy();
    // 手动测一次，把结论绑定到自定义栏目。
    fireEvent.click(within(nodeCard).getByRole("button", { name: "再试一次" }));

    fireEvent.click(screen.getByRole("tab", { name: /我的服务器/ }));
    expect(within(nodeCard).queryByText("这次都没测通。")).toBeNull();
    expect(
      within(nodeCard).getByRole("button", { name: "测速" }),
    ).toBeTruthy();

    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));
    expect(within(nodeCard).getByText("这次都没测通。")).toBeTruthy();
  });

  it("测速结论跟着栏目走：免费标签的结论不落进其它标签", () => {
    const onProbe = vi.fn();
    renderStage({
      config: {
        ...CUSTOM_CONFIG,
        node_count: 4,
        nodes: [
          ...CUSTOM_CONFIG.nodes,
          {
            node_id: "m9",
            name: "公开 09",
            server: "198.51.100.69",
            port: 8388,
            method: "aes-256-gcm",
            protocol: "shadowsocks",
            source: "community",
            created_at: 0,
          },
        ],
      },
      onProbe,
      community: {
        consented: true,
        nodeCount: 1,
        checkedAt: null,
        pending: null,
        lastError: null,
      },
      nodeProbes: probes({
        finished: probeFinished({ ok: 0, failed: 3, total: 3 }),
        results: {
          n1: failedProbe("n1"),
          n2: failedProbe("n2"),
          n3: failedProbe("n3"),
        },
      }),
    });
    const nodeCard = document.querySelector(".stage-card") as HTMLElement;

    expect(within(nodeCard).getByText("这次都没测通。")).toBeTruthy();

    fireEvent.click(screen.getByRole("tab", { name: /免费节点/ }));
    fireEvent.click(within(nodeCard).getByRole("button", { name: "再试一次" }));
    expect(within(nodeCard).getByText("这次都没测通。")).toBeTruthy();

    // 手动测速绑定在免费标签：切回自定义后结论不跟过来。
    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));
    expect(within(nodeCard).queryByText("这次都没测通。")).toBeNull();
  });

  it("菜单 → 就地确认 → 移除成功", async () => {
    const onRemoveNode = vi.fn(async () => ({ ok: true, wasCurrent: true }));
    renderStage({ config: CUSTOM_CONFIG, onRemoveNode });

    fireEvent.click(screen.getByRole("button", { name: "更多操作：美国 01" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "移除节点" }));

    const dialog = screen.getByRole("alertdialog");
    expect(within(dialog).getByText("移除「美国 01」？")).toBeTruthy();
    expect(
      within(dialog).getByText(/只从这台电脑的节点池移除/),
    ).toBeTruthy();
    expect(
      within(dialog).getByText("当前正在使用，会先断开连接。"),
    ).toBeTruthy();

    fireEvent.click(within(dialog).getByRole("button", { name: "移除" }));

    await waitFor(() => expect(onRemoveNode).toHaveBeenCalledWith("n3"));
    expect(await screen.findByText("已移除「美国 01」")).toBeTruthy();
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("移除失败留在确认区，错误就地显示", async () => {
    const onRemoveNode = vi.fn(async () => ({
      ok: false,
      message: "没能移除，稍后再试。",
    }));
    renderStage({ config: CUSTOM_CONFIG, onRemoveNode });

    fireEvent.click(screen.getByRole("button", { name: "更多操作：美国 01" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "移除节点" }));
    fireEvent.click(screen.getByRole("button", { name: "移除" }));

    expect(await screen.findByText("没能移除，稍后再试。")).toBeTruthy();
    expect(screen.getByRole("alertdialog")).toBeTruthy();
  });

  it("取消不调用移除", () => {
    const onRemoveNode = vi.fn();
    renderStage({ config: CUSTOM_CONFIG, onRemoveNode });

    fireEvent.click(screen.getByRole("button", { name: "更多操作：美国 01" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "移除节点" }));
    fireEvent.click(screen.getByRole("button", { name: "取消" }));

    expect(onRemoveNode).not.toHaveBeenCalled();
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });
});

describe("余额预估", () => {
  it("快用完（3 天）：一行写清每天金额与还能用几天，数字等宽", () => {
    renderStage({
      balanceRunway: { dailyCents: 360, remainingDays: 3 },
    });

    const row = screen.getByRole("button", {
      name: "账户每天约 $3.60 · 约 3 天后余额用尽",
    });
    expect(row.textContent).toBe("账户每天约 $3.60 · 约 3 天后余额用尽");
    expect(row.querySelectorAll(".num")).toHaveLength(2);
  });

  it("正好 7 天：还没到提醒线，整行不渲染", () => {
    renderStage({ balanceRunway: { dailyCents: 360, remainingDays: 7 } });

    expect(screen.queryByRole("button", { name: /每天约/ })).toBeNull();
  });

  it("余额充足（10 天）：不常驻提醒，整行不渲染", () => {
    renderStage({ balanceRunway: { dailyCents: 360, remainingDays: 10 } });

    expect(screen.queryByRole("button", { name: /每天约/ })).toBeNull();
  });

  it("剩余 0 天：只说余额不足，不再报每天多少钱", () => {
    renderStage({ balanceRunway: { dailyCents: 360, remainingDays: 0 } });

    expect(
      screen.getByRole("button", { name: "余额不足，服务即将停止" }),
    ).toBeTruthy();
    expect(screen.queryByRole("button", { name: /每天约/ })).toBeNull();
  });

  it("没有剩余天数（未登录 / 无计费中机器）整行不渲染", () => {
    renderStage({ balanceRunway: null });

    expect(screen.queryByRole("button", { name: /余额/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /每天约/ })).toBeNull();
  });

  it("点击打开账号弹层", () => {
    const onOpenAccount = vi.fn();
    renderStage({
      balanceRunway: { dailyCents: 120, remainingDays: 3 },
      onOpenAccount,
    });

    fireEvent.click(screen.getByRole("button", { name: /每天约/ }));
    expect(onOpenAccount).toHaveBeenCalledTimes(1);
  });
});

describe("自定义节点里的订阅管理", () => {
  const MANUAL: ConfigDetail["nodes"][number] = {
    node_id: "c3",
    name: "自建 03",
    server: "192.0.2.30",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "manual",
    created_at: 0,
  };

  function manualConfig(): ConfigDetail {
    return {
      ...CONFIG,
      name: "自定义",
      node_count: 1,
      current_node_id: MANUAL.node_id,
      nodes: [MANUAL],
    };
  }

  async function openCustomTab() {
    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));
  }

  it("没有订阅时不显示订阅子分组，只在手动分组给「添加订阅」", async () => {
    renderStage({ config: manualConfig(), bridge: new MockAgentBridge() });
    await openCustomTab();

    expect(screen.getByRole("heading", { name: "手动节点" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "添加订阅" })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "订阅" })).toBeNull();
    expect(
      screen.getByText("自建 03", { selector: ".stage-node__name-text" }),
    ).toBeTruthy();
  });

  it("有订阅时按订阅分组，节点行不带逐个编辑入口", async () => {
    const bridge = new MockAgentBridge();
    bridge.seedSubscription({ name: "机场 A" });
    renderStage({ config: manualConfig(), bridge });
    await openCustomTab();

    await waitFor(() => expect(screen.getByText("机场 A")).toBeTruthy());
    expect(screen.getByText("订阅")).toBeTruthy();
    expect(screen.getByText("机场 A 1")).toBeTruthy();
    expect(screen.getByText(/2 个节点 ·/)).toBeTruthy();
    // 订阅节点没有「⋯」菜单；手动节点仍保留。
    expect(screen.queryByRole("button", { name: /更多（机场 A 1）/ })).toBeNull();
  });

  it("更新失败显示「上次更新失败」，原因放进 title", async () => {
    const bridge = new MockAgentBridge();
    bridge.seedSubscription({
      name: "机场 B",
      last_result: "offline",
      last_reason: "timeout",
    });
    renderStage({ config: manualConfig(), bridge });
    await openCustomTab();

    await waitFor(() => expect(screen.getByText("上次更新失败")).toBeTruthy());
    const meta = screen.getByText("上次更新失败");
    // reason 翻成人话，不把原始码塞进 title。
    expect(meta.getAttribute("title")).toBe("网络不通，稍后重试");
  });

  it("删除订阅先确认节点会一起移除，最终按钮用危险描边", async () => {
    const bridge = new MockAgentBridge();
    const seeded = bridge.seedSubscription({ name: "机场 C", node_count: 3 });
    renderStage({ config: manualConfig(), bridge });
    await openCustomTab();
    await waitFor(() => expect(screen.getByText("机场 C")).toBeTruthy());

    fireEvent.click(
      screen.getByRole("button", { name: "更多（机场 C）" }),
    );
    fireEvent.click(screen.getByRole("menuitem", { name: "删除订阅" }));

    const dialog = screen.getByRole("dialog");
    expect(dialog.textContent).toContain("这 3 个节点会一起移除");
    expect(dialog.textContent).toContain("仍被其他订阅使用的节点会保留");
    expect(dialog.textContent).toContain("正在连接不会中断");
    const confirm = within(dialog).getByRole("button", {
      name: "删除订阅",
    });
    expect(confirm.className).toContain("btn--danger-ghost");

    fireEvent.click(confirm);
    await waitFor(() =>
      expect(screen.queryByText("机场 C")).toBeNull(),
    );
    // 最后一条订阅删掉后整个订阅区卸载，提示仍要留在自定义标签里。
    expect(screen.getByText(/已删除订阅/)).toBeTruthy();
    expect(seeded.id.startsWith("sub_")).toBe(true);
  });

  it("刷新后当前节点被替换时告诉用户", async () => {
    const bridge = new MockAgentBridge();
    bridge.seedSubscription({ name: "机场 G" });
    vi.spyOn(bridge, "subscriptionRefresh").mockResolvedValue({
      state: "updated",
      node_count: 2,
      added: 0,
      removed: 1,
      renamed: 0,
      current_node_changed: true,
      replacement_node_name: "机场 G 2",
      reason: null,
    });
    renderStage({ config: manualConfig(), bridge });
    await openCustomTab();
    await waitFor(() => expect(screen.getByText("机场 G")).toBeTruthy());

    fireEvent.click(screen.getByRole("button", { name: "立即更新" }));
    await waitFor(() =>
      expect(screen.getByText(/当前节点已切到 机场 G 2/)).toBeTruthy(),
    );
  });
});

describe("订阅节点改名", () => {
  it("订阅节点行只给「重命名」，复用编辑流程", async () => {
    const bridge = new MockAgentBridge();
    const seeded = bridge.seedSubscription({ name: "机场 D", node_count: 1 });
    const nodeId = `nod_${seeded.id.slice(4)}_1`;
    const config: ConfigDetail = {
      ...CONFIG,
      node_count: 1,
      current_node_id: nodeId,
      nodes: [
        {
          node_id: nodeId,
          name: "机场 D 1",
          server: "203.0.113.1",
          port: 8388,
          method: "aes-256-gcm",
          protocol: "shadowsocks",
          source: "url",
          created_at: 0,
        },
      ],
    };
    const onEditNode = vi.fn();
    renderStage({ config, bridge, onEditNode });
    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));

    // 先等订阅分组出现（详情是异步拉的），再限定在这一组里查节点：
    // 行里外层名称 span 与内层 `.stage-node__name-text` 文本相同，全局 getByText 会命中两个。
    await screen.findByText("机场 D", { selector: ".stage-sub__name" });
    const subNodes = document.querySelector(".stage-sub__nodes");
    expect(subNodes).not.toBeNull();
    const scope = within(subNodes as HTMLElement);
    await scope.findByText("机场 D 1", { selector: ".stage-node__name-text" });
    fireEvent.click(scope.getByRole("button", { name: "重命名" }));
    expect(onEditNode).toHaveBeenCalledTimes(1);
    expect(onEditNode.mock.calls[0][0].node_id).toBe(nodeId);
    // 订阅行没有删除入口。
    expect(
      screen.queryByRole("button", { name: /移除|删除/ }),
    ).toBeNull();
  });
});

describe("订阅节点参与测速与搜索", () => {
  function urlConfig(nodeId: string, name: string): ConfigDetail {
    return {
      ...CONFIG,
      node_count: 1,
      current_node_id: nodeId,
      nodes: [
        {
          node_id: nodeId,
          name,
          server: "203.0.113.1",
          port: 8388,
          method: "aes-256-gcm",
          protocol: "shadowsocks",
          source: "url",
          created_at: 0,
        },
      ],
    };
  }

  it("自定义标签测速覆盖订阅节点", async () => {
    const bridge = new MockAgentBridge();
    const seeded = bridge.seedSubscription({ name: "机场 E", node_count: 1 });
    const nodeId = `nod_${seeded.id.slice(4)}_1`;
    const onProbe = vi.fn();
    renderStage({
      config: urlConfig(nodeId, "机场 E 1"),
      bridge,
      onProbe,
    });
    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));

    await screen.findByText("机场 E", { selector: ".stage-sub__name" });
    fireEvent.click(screen.getByRole("button", { name: "测速" }));
    expect(onProbe).toHaveBeenCalledTimes(1);
    expect((onProbe.mock.calls[0] as unknown[])[0]).toEqual([nodeId]);
  });

  it("搜索命中订阅节点时不显示「没有匹配」", async () => {
    const bridge = new MockAgentBridge();
    bridge.seedSubscription({ name: "机场 F", node_count: 13 });
    renderStage({ config: CONFIG, bridge });
    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));

    // 先等订阅节点行出现（详情与 list 同一批落地），再输入搜索词。
    await screen.findByText("机场 F 1", { selector: ".stage-node__name-text" });
    fireEvent.change(
      screen.getByPlaceholderText("搜索这组节点"),
      { target: { value: "机场 F 1" } },
    );
    expect(screen.queryByText("没有匹配的节点")).toBeNull();
    expect(
      screen.getByText("机场 F 1", { selector: ".stage-node__name-text" }),
    ).toBeTruthy();
  });

  it("订阅列表首载失败给提示与重试", async () => {
    const bridge = new MockAgentBridge();
    // 组件挂载会重拉两次（初始 + 配置变化），失败态要一直保持到用户点重试。
    let fail = true;
    vi.spyOn(bridge, "subscriptionList").mockImplementation(async () => {
      if (fail) throw new Error("boom");
      return { subscriptions: [] };
    });
    renderStage({ config: CONFIG, bridge });
    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));

    await screen.findByText("订阅列表加载失败");
    fail = false;
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    await waitFor(() =>
      expect(screen.queryByText("订阅列表加载失败")).toBeNull(),
    );
  });
});

describe("P0-02 订阅弹层与内联确认的焦点管理", () => {
  const MANUAL_NODE: ConfigDetail["nodes"][number] = {
    node_id: "c3",
    name: "自建 03",
    server: "192.0.2.30",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "manual",
    created_at: 0,
  };
  const MANUAL_CONFIG: ConfigDetail = {
    ...CONFIG,
    name: "自定义",
    node_count: 1,
    current_node_id: MANUAL_NODE.node_id,
    nodes: [MANUAL_NODE],
  };
  const URL_NODE: ConfigDetail["nodes"][number] = {
    node_id: "n3",
    name: "美国 01",
    server: "203.0.113.4",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "url",
    created_at: 0,
  };
  const REMOVE_CONFIG: ConfigDetail = {
    ...CONFIG,
    node_count: 1,
    current_node_id: URL_NODE.node_id,
    nodes: [URL_NODE],
  };
  const COMMUNITY_NODE: ConfigDetail["nodes"][number] = {
    node_id: "m9",
    name: "美国 69",
    server: "198.51.100.69",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "community",
    created_at: 0,
  };
  const COMMUNITY_CONFIG: ConfigDetail = {
    ...CONFIG,
    node_count: 1,
    current_node_id: COMMUNITY_NODE.node_id,
    nodes: [COMMUNITY_NODE],
  };

  function openCustomTab() {
    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));
  }

  it("公开节点关闭确认：焦点在确认区循环，Esc 关闭并回到触发按钮", () => {
    const onCommunityRevoke = vi.fn();
    renderStage({
      config: COMMUNITY_CONFIG,
      onCommunityRevoke,
      community: {
        consented: true,
        nodeCount: 1,
        checkedAt: null,
        pending: null,
        lastError: null,
      },
    });
    const group = screen.getByRole("group", { name: "公开免费节点" });
    const trigger = within(group).getByRole("button", { name: "关闭" });
    fireEvent.click(trigger);

    const dialog = screen.getByRole("alertdialog");
    const cancel = within(dialog).getByRole("button", { name: "取消" });
    const confirm = within(dialog).getByRole("button", { name: "关闭" });
    expect(document.activeElement).toBe(cancel);

    confirm.focus();
    fireEvent.keyDown(confirm, { key: "Tab" });
    expect(document.activeElement).toBe(cancel);
    cancel.focus();
    fireEvent.keyDown(cancel, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(confirm);
    expect(dialog.contains(document.activeElement)).toBe(true);

    // IME 组合态的 Esc 不关闭。
    fireEvent.keyDown(confirm, { key: "Escape", keyCode: 229 });
    expect(screen.getByRole("alertdialog")).toBeTruthy();

    fireEvent.keyDown(confirm, { key: "Escape" });
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(onCommunityRevoke).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(trigger);
  });

  it("公开节点关闭确认：取消/确认后焦点回到触发按钮", () => {
    const onCommunityRevoke = vi.fn();
    renderStage({
      config: COMMUNITY_CONFIG,
      onCommunityRevoke,
      community: {
        consented: true,
        nodeCount: 1,
        checkedAt: null,
        pending: null,
        lastError: null,
      },
    });
    const group = screen.getByRole("group", { name: "公开免费节点" });
    const trigger = within(group).getByRole("button", { name: "关闭" });

    fireEvent.click(trigger);
    fireEvent.click(
      within(screen.getByRole("alertdialog")).getByRole("button", {
        name: "取消",
      }),
    );
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(document.activeElement).toBe(trigger);

    fireEvent.click(trigger);
    fireEvent.click(
      within(screen.getByRole("alertdialog")).getByRole("button", {
        name: "关闭",
      }),
    );
    expect(onCommunityRevoke).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it("节点移除确认：Tab 循环，Esc 关闭回「更多」按钮", () => {
    const onRemoveNode = vi.fn(async () => ({ ok: true }));
    renderStage({ config: REMOVE_CONFIG, onRemoveNode });
    const more = screen.getByRole("button", { name: "更多操作：美国 01" });
    fireEvent.click(more);
    fireEvent.click(screen.getByRole("menuitem", { name: "移除节点" }));

    const dialog = screen.getByRole("alertdialog");
    const cancel = within(dialog).getByRole("button", { name: "取消" });
    const confirm = within(dialog).getByRole("button", { name: "移除" });
    expect(document.activeElement).toBe(cancel);

    confirm.focus();
    fireEvent.keyDown(confirm, { key: "Tab" });
    expect(document.activeElement).toBe(cancel);
    cancel.focus();
    fireEvent.keyDown(cancel, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(confirm);
    expect(dialog.contains(document.activeElement)).toBe(true);

    fireEvent.keyDown(confirm, { key: "Escape", keyCode: 229 });
    expect(screen.getByRole("alertdialog")).toBeTruthy();

    fireEvent.keyDown(confirm, { key: "Escape" });
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(onRemoveNode).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(more);
  });

  it("节点移除 busy 时 Esc 不关闭，失败错误不被吞；结束可正常 Esc 关闭", async () => {
    let resolveRemove!: (result: { ok: boolean; message?: string }) => void;
    const onRemoveNode = vi.fn(
      () =>
        new Promise<{ ok: boolean; message?: string }>((resolve) => {
          resolveRemove = resolve;
        }),
    );
    renderStage({ config: REMOVE_CONFIG, onRemoveNode });
    const more = screen.getByRole("button", { name: "更多操作：美国 01" });
    fireEvent.click(more);
    fireEvent.click(screen.getByRole("menuitem", { name: "移除节点" }));
    const dialog = screen.getByRole("alertdialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "移除" }));

    const busy = within(dialog).getByRole("button", {
      name: "正在移除…",
    }) as HTMLButtonElement;
    expect(busy.disabled).toBe(true);
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(screen.getByRole("alertdialog")).toBeTruthy();

    await act(async () => {
      resolveRemove({ ok: false, message: "没能移除，稍后再试。" });
    });
    expect(await screen.findByText("没能移除，稍后再试。")).toBeTruthy();
    expect(screen.getByRole("alertdialog")).toBeTruthy();

    fireEvent.keyDown(
      within(screen.getByRole("alertdialog")).getByRole("button", {
        name: "取消",
      }),
      { key: "Escape" },
    );
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(document.activeElement).toBe(more);
  });

  it("节点移除确认：取消、确认移除后焦点归还「更多」按钮", async () => {
    const onRemoveNode = vi.fn(async () => ({ ok: true }));
    renderStage({ config: REMOVE_CONFIG, onRemoveNode });
    const more = screen.getByRole("button", { name: "更多操作：美国 01" });

    fireEvent.click(more);
    fireEvent.click(screen.getByRole("menuitem", { name: "移除节点" }));
    fireEvent.click(
      within(screen.getByRole("alertdialog")).getByRole("button", {
        name: "取消",
      }),
    );
    expect(onRemoveNode).not.toHaveBeenCalled();
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(document.activeElement).toBe(more);

    fireEvent.click(more);
    fireEvent.click(screen.getByRole("menuitem", { name: "移除节点" }));
    fireEvent.click(
      within(screen.getByRole("alertdialog")).getByRole("button", {
        name: "移除",
      }),
    );
    await waitFor(() => expect(onRemoveNode).toHaveBeenCalledWith("n3"));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(document.activeElement).toBe(more);
  });

  it("新建订阅弹层：初始焦点在订阅地址输入框，Tab 循环，Esc 回触发按钮", async () => {
    const bridge = new MockAgentBridge();
    renderStage({ config: MANUAL_CONFIG, bridge });
    openCustomTab();
    await waitFor(() =>
      expect(screen.getByRole("heading", { name: "手动节点" })).toBeTruthy(),
    );
    const trigger = screen.getByRole("button", { name: "添加订阅" });
    fireEvent.click(trigger);

    const dialog = screen.getByRole("dialog");
    const urlInput = within(dialog).getByLabelText("订阅地址") as HTMLInputElement;
    expect(document.activeElement).toBe(urlInput);

    const focusables = Array.from(
      dialog.querySelectorAll<HTMLElement>(
        'button:not([disabled]), input:not([disabled])',
      ),
    );
    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    expect(focusables.length).toBeGreaterThan(2);
    last.focus();
    fireEvent.keyDown(last, { key: "Tab" });
    expect(document.activeElement).toBe(first);
    first.focus();
    fireEvent.keyDown(first, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(last);
    expect(dialog.contains(document.activeElement)).toBe(true);

    fireEvent.keyDown(urlInput, { key: "Escape", keyCode: 229 });
    expect(screen.getByRole("dialog")).toBeTruthy();

    fireEvent.keyDown(urlInput, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it("重命名 / 删除订阅弹层：初始焦点与 Esc 归还更多按钮", async () => {
    const bridge = new MockAgentBridge();
    bridge.seedSubscription({ name: "机场 A" });
    renderStage({ config: MANUAL_CONFIG, bridge });
    openCustomTab();
    await waitFor(() => expect(screen.getByText("机场 A")).toBeTruthy());
    const more = screen.getByRole("button", { name: "更多（机场 A）" });

    fireEvent.click(more);
    fireEvent.click(screen.getByRole("menuitem", { name: "重命名" }));
    let dialog = screen.getByRole("dialog");
    const nameInput = within(dialog).getByLabelText("名称") as HTMLInputElement;
    expect(document.activeElement).toBe(nameInput);
    expect(nameInput.value).toBe("机场 A");
    fireEvent.keyDown(nameInput, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(more);

    fireEvent.click(more);
    fireEvent.click(screen.getByRole("menuitem", { name: "删除订阅" }));
    dialog = screen.getByRole("dialog");
    const cancel = within(dialog).getByRole("button", { name: "取消" });
    expect(document.activeElement).toBe(cancel);
    fireEvent.keyDown(cancel, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(more);
  });

  it("订阅弹层提交中（busy）Esc 不关闭", async () => {
    const bridge = new MockAgentBridge();
    vi.spyOn(bridge, "subscriptionCreate").mockReturnValue(
      new Promise<never>(() => {}),
    );
    renderStage({ config: MANUAL_CONFIG, bridge });
    openCustomTab();
    fireEvent.click(screen.getByRole("button", { name: "添加订阅" }));
    const dialog = screen.getByRole("dialog");
    fireEvent.change(within(dialog).getByLabelText("订阅地址"), {
      target: { value: "https://example.com/sub" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "添加" }));

    const busy = within(dialog).getByRole("button", {
      name: "正在添加",
    }) as HTMLButtonElement;
    expect(busy.disabled).toBe(true);
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(screen.getByRole("dialog")).toBeTruthy();
  });
});

describe("节点行与来源标签的 ARIA 语义", () => {
  const OWNED: ConfigDetail["nodes"][number] = {
    ...CONFIG.nodes[1],
    node_id: "o1",
    name: "悉尼0.2u",
    source: "owned",
  };

  it("节点行：选中是按钮，行内操作按钮平级，不再出现 option/listbox", () => {
    renderStage({
      config: {
        ...CONFIG,
        node_count: 2,
        current_node_id: OWNED.node_id,
        nodes: [OWNED, CONFIG.nodes[0]],
      },
      nodeProbes: probes({ results: { o1: failedProbe("o1") } }),
      onAnalyzeNode: vi.fn(),
      serverIdForNode: (nodeId) => (nodeId === "o1" ? "srv_o1" : null),
    });

    const row = nodeRow("悉尼0.2u");
    const select = nodeSelect(row);
    expect(select.tagName).toBe("BUTTON");
    expect(select.getAttribute("type")).toBe("button");
    expect(select.getAttribute("aria-current")).toBe("true");
    expect(select.parentElement).toBe(row);
    // 行内操作按钮在选中按钮之外，不是嵌套在可交互控件里的按钮。
    const analyze = within(row).getByRole("button", {
      name: "对悉尼0.2u进行智能诊断",
    });
    expect(select.contains(analyze)).toBe(false);
    expect(analyze.closest(".stage-node__select")).toBeNull();
    expect(select.querySelector("button, a, input, select, textarea")).toBeNull();

    const panel = screen.getByRole("tabpanel");
    expect(screen.queryAllByRole("option")).toHaveLength(0);
    expect(within(panel).queryByRole("listbox")).toBeNull();
  });

  it("键盘 Enter / Space 选中节点；锁定行不可聚焦也不触发切换", async () => {
    const onSwitch = vi.fn(async () => ({ ok: true }));
    renderStage({
      config: { ...CONFIG, current_node_id: "n1" },
      connection: "connected",
      runtime: runtime({
        state: "running",
        connected_since: new Date(Date.now() - 5000).toISOString(),
        health: {
          ...emptyRuntimeView().health,
          data_plane: true,
          checked_at: new Date().toISOString(),
        },
      }),
      nodeProbes: probes({
        results: { n1: probeResult("n1", 90), n2: probeResult("n2", 42) },
      }),
      onSwitchNode: onSwitch,
    });

    const target = nodeSelect(nodeRow("新加坡 01"));
    expect(fireEvent.keyDown(target, { key: "Enter" })).toBe(false);
    await waitFor(() => expect(onSwitch).toHaveBeenCalledWith("n2"));
    expect(fireEvent.keyDown(target, { key: " " })).toBe(false);
    await waitFor(() => expect(onSwitch).toHaveBeenCalledTimes(2));
    // 其他键不触发选中。
    fireEvent.keyDown(target, { key: "ArrowDown" });
    expect(onSwitch).toHaveBeenCalledTimes(2);
    cleanup();

    const lockedSwitch = vi.fn(async () => ({ ok: true }));
    renderStage({
      config: { ...CONFIG, current_node_id: "n1" },
      connection: "connected",
      runtime: runtime({
        state: "running",
        connected_since: new Date(Date.now() - 5000).toISOString(),
        health: {
          ...emptyRuntimeView().health,
          data_plane: true,
          checked_at: new Date().toISOString(),
        },
      }),
      danglingNodeIds: new Set(["n2"]),
      onSwitchNode: lockedSwitch,
    });
    const locked = nodeSelect(nodeRow("新加坡 01"));
    expect(locked.getAttribute("aria-disabled")).toBe("true");
    expect(locked.tabIndex).toBe(-1);
    fireEvent.keyDown(locked, { key: "Enter" });
    fireEvent.keyDown(locked, { key: " " });
    expect(lockedSwitch).not.toHaveBeenCalled();
  });

  it("来源标签与面板关联：tablist 横向，tab 指向 tabpanel，面板由当前 tab 命名", () => {
    renderStage({
      config: { ...CONFIG, current_node_id: "n1" },
      nodeProbes: probes({
        results: { n1: probeResult("n1", 90), n2: probeResult("n2", 42) },
      }),
    });

    const tablist = screen.getByRole("tablist", { name: "节点来源" });
    expect(tablist.getAttribute("aria-orientation")).toBe("horizontal");
    const tabs = within(tablist).getAllByRole("tab");
    expect(tabs.length).toBeGreaterThan(0);

    const panel = screen.getByRole("tabpanel");
    expect(panel.id).toBe("stage-node-list");
    expect(panel.getAttribute("aria-label")).toBeNull();
    for (const tab of tabs) {
      expect(tab.getAttribute("aria-controls")).toBe(panel.id);
      expect(document.getElementById(tab.id)).toBe(tab);
    }

    const ownedTab = screen.getByRole("tab", { name: /我的服务器/ });
    expect(panel.getAttribute("aria-labelledby")).toBe(ownedTab.id);

    fireEvent.click(screen.getByRole("tab", { name: /自定义节点/ }));
    const customTab = screen.getByRole("tab", { name: /自定义节点/ });
    expect(customTab.getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("tabpanel").getAttribute("aria-labelledby")).toBe(
      customTab.id,
    );
  });
});
