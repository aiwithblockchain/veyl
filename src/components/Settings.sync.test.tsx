/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentBridge, SyncIntervalMinutes } from "../agent/bridge";
import { emptyRuntimeView } from "../agent/bridge";
import type { NodeRefreshClassResult, NodeRefreshSource } from "../agent/protocol";
import type { NodeRefreshController } from "../config/useNodeRefresh";
import { setLanguage } from "../i18n";
import { Settings } from "./Settings";

afterEach(cleanup);

function makeBridge(): AgentBridge {
  return {
    mode: "mock",
    subscribe: vi.fn(() => () => {}),
    subscriptionList: vi.fn(async () => ({ subscriptions: [] })),
    coreInfo: vi.fn(async () => ({
      bundledVersion: "1.14.4",
      activeVersion: "1.14.4",
      activeSource: "bundled" as const,
      restartRequired: false,
    })),
    tunHelperInfo: vi.fn(async () => ({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "not_running" as const,
      needsAdminRestart: false,
    })),
    llmProviderList: vi.fn(async () => ({
      providers: [],
      activeProviderId: null,
    })),
    getAppVersion: vi.fn(async () => "0.1.0"),
  } as unknown as AgentBridge;
}

function classResult(
  state: NodeRefreshClassResult["state"],
  over: Partial<NodeRefreshClassResult> = {},
): NodeRefreshClassResult {
  return { state, reason: null, node_count: 0, added: 0, removed: 0, ...over };
}

type Rows = Record<NodeRefreshSource, { phase: "waiting" | "running" | "done"; result: NodeRefreshClassResult | null }>;

function waitingRows(): Rows {
  return {
    servers: { phase: "waiting", result: null },
    seed: { phase: "waiting", result: null },
    community: { phase: "waiting", result: null },
    subscriptions: { phase: "waiting", result: null },
  };
}

function makeController(
  over: Partial<NodeRefreshController> = {},
): NodeRefreshController {
  return {
    settings: {
      interval_minutes: 360,
      servers_enabled: true,
      seed_enabled: true,
      subscriptions_enabled: true,
    },
    settingsError: null,
    report: null,
    rows: waitingRows(),
    hasRound: false,
    active: false,
    background: false,
    busy: false,
    summary: null,
    error: null,
    pendingSwitch: null,
    reloadSettings: vi.fn(async () => {}),
    setEnabled: vi.fn(async () => {}),
    sync: vi.fn(async () => {}),
    ...over,
  };
}

interface SyncProps {
  syncInterval?: SyncIntervalMinutes;
  onSyncIntervalChange?: (minutes: SyncIntervalMinutes) => void;
  syncIntervalUnsaved?: boolean;
  lastSyncedAt?: number | null;
  nodeRefresh?: NodeRefreshController | null;
  trialExpired?: boolean;
  communityConsented?: boolean;
  onGoConsole?: () => void;
  bridge?: AgentBridge;
}

function settingsElement({
  syncInterval = 360 as SyncIntervalMinutes,
  onSyncIntervalChange,
  syncIntervalUnsaved = false,
  lastSyncedAt = null,
  nodeRefresh = makeController(),
  trialExpired = false,
  communityConsented = true,
  onGoConsole,
  bridge = makeBridge(),
}: SyncProps = {}) {
  return (
    <Settings
      open
      bridge={bridge}
      runtime={emptyRuntimeView()}
      defaultProfile={null}
      configId="cfg_1"
      onClose={() => {}}
      onRestartOnboarding={() => {}}
      onOpenLogs={() => {}}
      onRestoreNetwork={() => {}}
      onAskAi={() => {}}
      initialSection="network"
      syncInterval={syncInterval}
      onSyncIntervalChange={onSyncIntervalChange}
      syncIntervalUnsaved={syncIntervalUnsaved}
      lastSyncedAt={lastSyncedAt}
      nodeRefresh={nodeRefresh}
      trialExpired={trialExpired}
      communityConsented={communityConsented}
      onGoConsole={onGoConsole}
    />
  );
}

function renderSettings(props: SyncProps = {}) {
  return render(settingsElement(props));
}

function refreshRow(): HTMLElement {
  return screen.getByText("节点刷新").closest(".settings-row") as HTMLElement;
}

describe("设置 › 节点刷新", () => {
  it("渲染间隔档位、三个开关与立即同步按钮", () => {
    renderSettings({ onSyncIntervalChange: () => {} });

    expect(screen.getByText("节点刷新")).toBeTruthy();
    const select = screen.getByLabelText("刷新间隔") as HTMLSelectElement;
    expect(select.value).toBe("360");
    expect(
      Array.from(select.options).map((option) => option.textContent),
    ).toEqual([
      "仅手动",
      "2 小时",
      "4 小时",
      "6 小时",
      "10 小时",
      "24 小时",
    ]);
    // 默认 6 小时：手动档的说明不出现。
    expect(screen.queryByText("启动时也不刷新。")).toBeNull();
    expect(screen.getByRole("switch", { name: "我的服务器" })).toBeTruthy();
    expect(screen.getByRole("switch", { name: "Veyl 节点" })).toBeTruthy();
    expect(screen.getByRole("switch", { name: "订阅" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "立即同步" })).toBeTruthy();
  });

  it("手动档时把「启动时也不刷新」放在标签下方，不塞进下拉选项", () => {
    renderSettings({ syncInterval: 0 as SyncIntervalMinutes, onSyncIntervalChange: () => {} });

    const select = screen.getByLabelText("刷新间隔") as HTMLSelectElement;
    expect(select.selectedOptions[0].textContent).toBe("仅手动");
    expect(select.getAttribute("aria-describedby")).toBe("settings-sync-manual-hint");
    const row = refreshRow();
    expect(row.textContent).toContain("启动时也不刷新。");
    expect(select.textContent).not.toContain("启动时也不刷新");
  });

  it("切换间隔只回调新值", () => {
    const onSyncIntervalChange = vi.fn();
    renderSettings({ onSyncIntervalChange });

    fireEvent.change(screen.getByLabelText("刷新间隔"), {
      target: { value: "120" },
    });

    expect(onSyncIntervalChange).toHaveBeenCalledTimes(1);
    expect(onSyncIntervalChange).toHaveBeenCalledWith(120);
  });

  it("点「立即同步」触发 sync；忙碌时按钮禁用", () => {
    const sync = vi.fn(async () => {});
    renderSettings({ nodeRefresh: makeController({ sync }) });

    fireEvent.click(screen.getByRole("button", { name: "立即同步" }));
    expect(sync).toHaveBeenCalledTimes(1);

    cleanup();
    renderSettings({
      nodeRefresh: makeController({ busy: true, sync }),
    });
    const busy = screen.getByRole("button", { name: "同步中…" }) as HTMLButtonElement;
    expect(busy.disabled).toBe(true);
  });

  it("切换类开关走 setEnabled，并带上新值", () => {
    const setEnabled = vi.fn(async () => {});
    renderSettings({ nodeRefresh: makeController({ setEnabled }) });

    fireEvent.click(screen.getByRole("switch", { name: "我的服务器" }));
    expect(setEnabled).toHaveBeenCalledWith("servers_enabled", false);
  });

  it("四类状态：等待 / 同步中 / 结果与总结", () => {
    const rows: Rows = {
      servers: {
        phase: "done",
        result: classResult("updated", { node_count: 2, added: 2 }),
      },
      seed: { phase: "running", result: null },
      community: {
        phase: "done",
        result: classResult("skipped", { reason: "not_consented" }),
      },
      subscriptions: {
        phase: "done",
        result: classResult("offline", { reason: "offline" }),
      },
    };
    renderSettings({
      nodeRefresh: makeController({
        rows,
        hasRound: true,
        summary: { kind: "updated", added: 2, removed: 0 },
      }),
    });

    const row = refreshRow();
    expect(row.textContent).toContain("已更新 2 个节点");
    expect(row.textContent).toContain("同步中…");
    expect(row.textContent).toContain("已跳过（未开启公开免费节点）");
    expect(row.textContent).toContain("失败（暂时连不上）");
    expect(row.textContent).toContain("本轮更新了 2 个节点");
  });

  it("订阅更新用本轮增删，不用去重总量", () => {
    const rows: Rows = {
      servers: { phase: "done", result: classResult("unchanged") },
      seed: { phase: "done", result: classResult("unchanged") },
      community: {
        phase: "done",
        result: classResult("skipped", { reason: "not_consented" }),
      },
      subscriptions: {
        phase: "done",
        result: classResult("updated", {
          node_count: 40,
          added: 2,
          removed: 1,
        }),
      },
    };
    renderSettings({
      nodeRefresh: makeController({
        rows,
        hasRound: true,
        summary: { kind: "updated", added: 2, removed: 1 },
      }),
    });

    expect(refreshRow().textContent).toContain("新增 2、移除 1");
    expect(refreshRow().textContent).toContain(
      "本轮新增 2 个、移除 1 个节点",
    );
    expect(refreshRow().textContent).not.toContain("已更新 40 个节点");
  });

  it("全部跳过：总结写「已跳过，没有可同步的内容」", () => {
    const rows: Rows = {
      servers: {
        phase: "done",
        result: classResult("skipped", { reason: "signed_out" }),
      },
      seed: {
        phase: "done",
        result: classResult("skipped", { reason: "trial_expired" }),
      },
      community: {
        phase: "done",
        result: classResult("skipped", { reason: "not_consented" }),
      },
      subscriptions: {
        phase: "done",
        result: classResult("skipped", { reason: "no_subscriptions" }),
      },
    };
    renderSettings({
      nodeRefresh: makeController({
        rows,
        hasRound: true,
        summary: { kind: "skipped" },
      }),
    });

    expect(refreshRow().textContent).toContain("已跳过，没有可同步的内容");
    expect(refreshRow().textContent).not.toContain("已是最新");
  });

  it("撞上后台轮：总结写「后台同步中…」", () => {
    renderSettings({
      nodeRefresh: makeController({
        rows: waitingRows(),
        hasRound: true,
        active: true,
        background: true,
        busy: true,
        summary: { kind: "background" },
      }),
    });

    expect(refreshRow().textContent).toContain("后台同步中…");
  });

  it("试用已结束：试用开关置灰并说明", () => {
    renderSettings({ trialExpired: true });

    const seed = screen.getByRole("switch", { name: "Veyl 节点" }) as HTMLButtonElement;
    expect(seed.disabled).toBe(true);
    expect(screen.getByText("试用已结束")).toBeTruthy();
  });

  it("没有订阅：订阅开关置灰并说明", async () => {
    renderSettings();

    const subs = (await screen.findByRole("switch", {
      name: "订阅",
    })) as HTMLButtonElement;
    await screen.findByText("还没有订阅");
    expect(subs.disabled).toBe(true);
  });

  it("公开免费节点只读：已开启没有开关，未开启给「去控制台开启」", () => {
    const onGoConsole = vi.fn();
    renderSettings({ communityConsented: false, onGoConsole });

    const row = refreshRow();
    expect(row.textContent).toContain("公开免费节点：未开启");
    fireEvent.click(screen.getByRole("button", { name: "去控制台开启" }));
    expect(onGoConsole).toHaveBeenCalledTimes(1);
    // 公开免费没有开关：开关只有三个。
    expect(screen.getAllByRole("switch")).toHaveLength(3);
  });

  it("间隔写库失败时行内标「未保存」", () => {
    renderSettings({ syncIntervalUnsaved: true });
    expect(screen.getByText("未保存")).toBeTruthy();
  });

  it("最近一次同步显示在行内", () => {
    setLanguage("zh");
    renderSettings({ lastSyncedAt: Date.now() });
    expect(screen.getByText("刚刚同步")).toBeTruthy();
  });
});
