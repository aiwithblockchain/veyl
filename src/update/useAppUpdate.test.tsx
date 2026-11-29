/** @vitest-environment jsdom */
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppUpdate } from "./useAppUpdate";
import type { AppUpdateEvent, AppUpdateSnapshot } from "./types";

/** status 的返回值由各用例控制；默认永不 resolve，模拟后端死锁 / IPC 卡住。 */
const mock = vi.hoisted(() => {
  const handlers = new Set<(event: AppUpdateEvent) => void>();
  const state: { statusImpl: () => Promise<unknown> } = {
    statusImpl: () => new Promise(() => {}),
  };
  return {
    handlers,
    state,
    getAppUpdateClient: () => ({
      status: () => state.statusImpl(),
      check: async () => null,
      install: async () => {},
      subscribe: (handler: (event: AppUpdateEvent) => void) => {
        handlers.add(handler);
        return () => {
          handlers.delete(handler);
        };
      },
    }),
  };
});

vi.mock("./client", () => ({ getAppUpdateClient: mock.getAppUpdateClient }));

function snapshot(over: Partial<AppUpdateSnapshot>): AppUpdateSnapshot {
  return {
    status: "idle",
    currentVersion: "",
    version: null,
    notes: null,
    size: null,
    percent: null,
    error: null,
    ...over,
  };
}

function fireEvent(event: AppUpdateEvent) {
  act(() => {
    mock.handlers.forEach((handler) => handler(event));
  });
}

function Probe() {
  const update = useAppUpdate();
  return (
    <span>
      {update.loaded ? update.snapshot.status : "waiting"}|{update.snapshot.percent ?? "-"}
    </span>
  );
}

function text() {
  return screen.getByText(/^(waiting|idle|checking|downloading|ready|installing|error)\|/);
}

beforeEach(() => {
  mock.state.statusImpl = () => new Promise(() => {});
});

afterEach(() => {
  cleanup();
  mock.handlers.clear();
  vi.useRealTimers();
});

describe("启动快照的超时兜底", () => {
  it("status 一直不返回时，1.5 秒后按 idle 放行；后续事件仍能更新", () => {
    vi.useFakeTimers();
    render(<Probe />);
    expect(text().textContent).toBe("waiting|-");

    act(() => {
      vi.advanceTimersByTime(1_600);
    });
    expect(text().textContent).toBe("idle|-");

    fireEvent({ type: "ready", version: "1.2.0", notes: null, size: 1 });
    expect(text().textContent).toBe("ready|100");
  });
});

describe("installing 整屏锁的出口", () => {
  it("超过 30 秒放行主界面，不把用户锁死", async () => {
    vi.useFakeTimers();
    mock.state.statusImpl = async () =>
      snapshot({ status: "installing", version: "1.2.0", percent: 100 });
    render(<Probe />);
    await act(async () => {});
    expect(text().textContent).toBe("installing|100");

    act(() => {
      vi.advanceTimersByTime(30_100);
    });
    expect(text().textContent).toBe("idle|-");
  });

  it("安装期间收到新状态立刻接管，不用等超时", async () => {
    vi.useFakeTimers();
    mock.state.statusImpl = async () =>
      snapshot({ status: "installing", version: "1.2.0", percent: 100 });
    render(<Probe />);
    await act(async () => {});
    expect(text().textContent).toBe("installing|100");

    fireEvent({ type: "failed", code: "INSTALL_FAILED", message: "", manual: false });
    expect(text().textContent).toBe("idle|-");
  });
});

describe("下载进度的 null 百分比", () => {
  it("Content-Length 未知时保留 downloading 状态与 null 进度", () => {
    vi.useFakeTimers();
    render(<Probe />);
    act(() => {
      vi.advanceTimersByTime(1_600);
    });

    fireEvent({ type: "progress", percent: null, downloaded: 1024, total: 0 });
    expect(text().textContent).toBe("downloading|-");
  });
});
