/** @vitest-environment jsdom */
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { getAgentBridge } from "./agent";

const updateMock = vi.hoisted(() => {
  const idleSnapshot = {
    status: "idle",
    currentVersion: "1.1.0",
    version: null,
    notes: null,
    size: null,
    percent: null,
    error: null,
  };
  const state: { statusImpl: () => Promise<unknown> } = {
    statusImpl: () => Promise.resolve(idleSnapshot),
  };
  const client = {
    status: () => state.statusImpl(),
    check: async () => idleSnapshot,
    install: async () => {},
    subscribe: () => () => {},
  };
  return { state, client, idleSnapshot };
});

vi.mock("./update/client", () => ({
  getAppUpdateClient: () => updateMock.client,
}));

const BOOT_DELAY_MS = 250;
const bridge = getAgentBridge();
const modeDescriptor = Object.getOwnPropertyDescriptor(bridge, "mode");

function prepareBridge() {
  Object.defineProperty(bridge, "mode", { value: "tauri", configurable: true });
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
  vi.spyOn(bridge, "configList").mockResolvedValue({
    configs: [],
    active_config_id: null,
  });
  vi.spyOn(bridge, "getRuntimeSnapshot").mockResolvedValue(null);
  vi.spyOn(bridge, "tunHelperInfo").mockResolvedValue({
    runningBuild: null,
    expectedBuild: "2026.11.1",
    stale: false,
    state: "not_running",
    needsAdminRestart: false,
    registration: "enabled",
  } as never);
  vi.spyOn(bridge, "trialStatus").mockResolvedValue({
    state: "available",
    started_at: null,
    expires_at: null,
    remaining_ms: null,
    seed_node_count: 0,
  });
}

async function flushPromises() {
  for (let i = 0; i < 8; i += 1) {
    await act(async () => {
      await Promise.resolve();
    });
  }
}

function bootTimerId(setTimeoutSpy: {
  mock: {
    calls: ReadonlyArray<ReadonlyArray<unknown>>;
    results: ReadonlyArray<{ value?: unknown }>;
  };
}) {
  const index = setTimeoutSpy.mock.calls.findIndex(
    (call) => call[1] === BOOT_DELAY_MS,
  );
  expect(index).toBeGreaterThan(-1);
  return setTimeoutSpy.mock.results[index]?.value;
}

beforeEach(() => {
  prepareBridge();
  updateMock.state.statusImpl = async () => updateMock.idleSnapshot;
});

afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.useRealTimers();
  vi.restoreAllMocks();
  if (modeDescriptor) Object.defineProperty(bridge, "mode", modeDescriptor);
});

describe("启动空白期状态", () => {
  it("appUpdate 未加载：未满 250ms 不显示，满 250ms 出现可读状态", async () => {
    vi.useFakeTimers();
    updateMock.state.statusImpl = () => new Promise<never>(() => {});
    const { container, unmount } = render(<App />);

    expect(container.querySelector(".app-boot")?.hasAttribute("aria-hidden")).toBe(
      true,
    );
    expect(container.querySelector(".app-boot__status")).toBeNull();

    await act(async () => {
      vi.advanceTimersByTime(BOOT_DELAY_MS - 1);
    });
    expect(container.querySelector(".app-boot__status")).toBeNull();

    await act(async () => {
      vi.advanceTimersByTime(1);
    });
    const status = container.querySelector(".app-boot__status");
    expect(status).not.toBeNull();
    expect(status?.getAttribute("role")).toBe("status");
    expect(status?.getAttribute("aria-busy")).toBe("true");
    expect(status?.textContent).toBe("正在启动…");
    expect(screen.getByRole("status").textContent).toBe("正在启动…");
    expect(container.querySelector(".app-boot")?.hasAttribute("aria-hidden")).toBe(
      false,
    );
    unmount();
  });

  it("onboarding 未加载：同样延迟显示启动状态", async () => {
    vi.useFakeTimers();
    vi.mocked(bridge.llmProviderList).mockImplementation(
      () => new Promise<never>(() => {}),
    );
    const { container, unmount } = render(<App />);
    await flushPromises();

    expect(container.querySelector(".app-boot")).not.toBeNull();
    await act(async () => {
      vi.advanceTimersByTime(BOOT_DELAY_MS - 1);
    });
    expect(container.querySelector(".app-boot__status")).toBeNull();
    await act(async () => {
      vi.advanceTimersByTime(1);
    });
    expect(screen.getByRole("status").textContent).toBe("正在启动…");
    unmount();
  });

  it("stageReady 未就绪：同样延迟显示启动状态", async () => {
    vi.useFakeTimers();
    vi.mocked(bridge.trialStatus).mockImplementation(
      () => new Promise<never>(() => {}),
    );
    const { container, unmount } = render(<App />);
    await flushPromises();

    expect(container.querySelector(".app-boot")).not.toBeNull();
    await act(async () => {
      vi.advanceTimersByTime(BOOT_DELAY_MS - 1);
    });
    expect(container.querySelector(".app-boot__status")).toBeNull();
    await act(async () => {
      vi.advanceTimersByTime(1);
    });
    expect(screen.getByRole("status").textContent).toBe("正在启动…");
    unmount();
  });

  it("快速完成（<250ms）：不显示启动状态并清掉延迟定时器", async () => {
    vi.useFakeTimers();
    let resolveStatus!: (value: unknown) => void;
    updateMock.state.statusImpl = () =>
      new Promise<unknown>((resolve) => {
        resolveStatus = resolve;
      });
    const setTimeoutSpy = vi.spyOn(window, "setTimeout");
    const clearTimeoutSpy = vi.spyOn(window, "clearTimeout");
    const { container } = render(<App />);
    const bootId = bootTimerId(setTimeoutSpy);

    await act(async () => {
      vi.advanceTimersByTime(100);
    });
    expect(container.querySelector(".app-boot__status")).toBeNull();

    await act(async () => {
      resolveStatus(updateMock.idleSnapshot);
    });
    await flushPromises();

    expect(clearTimeoutSpy).toHaveBeenCalledWith(bootId);
    expect(container.querySelector(".app-boot")).toBeNull();
    expect(container.querySelector(".app-boot__status")).toBeNull();

    await act(async () => {
      vi.advanceTimersByTime(300);
    });
    expect(container.querySelector(".app-boot__status")).toBeNull();
  });

  it("等待期间卸载会清掉延迟定时器", async () => {
    vi.useFakeTimers();
    updateMock.state.statusImpl = () => new Promise<never>(() => {});
    const setTimeoutSpy = vi.spyOn(window, "setTimeout");
    const clearTimeoutSpy = vi.spyOn(window, "clearTimeout");
    const { container, unmount } = render(<App />);
    const bootId = bootTimerId(setTimeoutSpy);

    unmount();
    expect(clearTimeoutSpy).toHaveBeenCalledWith(bootId);
    await act(async () => {
      vi.advanceTimersByTime(BOOT_DELAY_MS);
    });
    expect(container.querySelector(".app-boot__status")).toBeNull();
  });

  it("更新安装中仍立即显示原有文案，不被延迟占位替代", async () => {
    updateMock.state.statusImpl = async () => ({
      ...updateMock.idleSnapshot,
      status: "installing",
      percent: 100,
    });
    const { container, unmount } = render(<App />);
    await flushPromises();

    expect(container.querySelector(".app-boot--update")?.textContent).toBe(
      "正在完成更新…",
    );
    expect(container.querySelector(".app-boot__status")).toBeNull();
    unmount();
  });
});
