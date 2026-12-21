import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { listen, type EventCallback } from "@tauri-apps/api/event";

import { UpdateBanner } from "./UpdateBanner";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const invokeMock = vi.mocked(invoke);
const listenMock = vi.mocked(listen);

/** 挂载时订阅上来的事件处理器；用 emit() 往界面里推事件负载。 */
const listeners = new Map<string, EventCallback<unknown>>();

function emit(name: string, payload: unknown) {
  const handler = listeners.get(name);
  if (!handler) throw new Error(`没有监听 ${name}`);
  act(() => {
    handler({ event: name, id: 0, payload });
  });
}

/** 与 Rust 侧 camelCase 契约一致的空闲快照。 */
const idleUpdate = {
  status: "idle",
  currentVersion: "1.0.8",
  version: null,
  notes: null,
  size: null,
  percent: null,
  error: null,
};

const readyUpdate = {
  ...idleUpdate,
  status: "ready",
  version: "1.0.9",
  size: 27104259,
  percent: 100,
};

const downloadingUpdate = {
  ...idleUpdate,
  status: "downloading",
  version: "1.0.9",
  percent: 42,
};

const errorUpdate = {
  ...idleUpdate,
  status: "error",
  error: "更新包下载失败：网络中断。",
};

function mockBackend(
  status: Record<string, unknown>,
  options: { checkResult?: Record<string, unknown> } = {},
) {
  invokeMock.mockImplementation(async (command: string) => {
    switch (command) {
      case "app_update_status":
        return status;
      case "app_update_check":
        return options.checkResult ?? status;
      case "app_update_install":
        return undefined;
      default:
        throw new Error(`未知命令 ${command}`);
    }
  });
  listenMock.mockImplementation(async (name: string, handler) => {
    listeners.set(name, handler as EventCallback<unknown>);
    return () => {
      listeners.delete(name);
    };
  });
}

beforeEach(() => {
  invokeMock.mockReset();
  listenMock.mockReset();
  listeners.clear();
});

describe("UpdateBanner", () => {
  it("就绪时给出安装按钮，点击调用安装命令", async () => {
    mockBackend(readyUpdate);
    render(<UpdateBanner />);

    expect(await screen.findByText("新版本 v1.0.9 已就绪")).toBeTruthy();
    const install = screen.getByRole("button", { name: /安装/ });
    fireEvent.click(install);

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("app_update_install"),
    );
  });

  it("「稍后」只收起当前版本的提示", async () => {
    mockBackend(readyUpdate);
    render(<UpdateBanner />);

    await screen.findByText("新版本 v1.0.9 已就绪");
    fireEvent.click(screen.getByRole("button", { name: "稍后" }));

    await waitFor(() =>
      expect(screen.queryByText("新版本 v1.0.9 已就绪")).toBeNull(),
    );
  });

  it("下载中显示进度，不出现操作按钮", async () => {
    mockBackend(downloadingUpdate);
    render(<UpdateBanner />);

    expect(await screen.findByText("正在下载新版本 v1.0.9")).toBeTruthy();
    expect(screen.getByText("42%")).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("失败时显示原因，「重新检查」把手动标记交给后端", async () => {
    mockBackend(errorUpdate);
    render(<UpdateBanner />);

    expect(await screen.findByText("更新失败")).toBeTruthy();
    expect(screen.getByText("更新包下载失败：网络中断。")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "重新检查" }));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("app_update_check", {
        manual: true,
      }),
    );
  });

  it("空闲时不渲染更新条", async () => {
    mockBackend(idleUpdate);
    const { container } = render(<UpdateBanner />);

    await waitFor(() => expect(invokeMock).toHaveBeenCalled());
    expect(container.querySelector(".update-bar")).toBeNull();
  });

  it("就绪事件到达时立即出现，不依赖轮询", async () => {
    mockBackend(idleUpdate);
    render(<UpdateBanner />);
    await waitFor(() => expect(listeners.size).toBeGreaterThan(0));

    emit("app-update-ready", {
      version: "1.0.9",
      notes: null,
      size: 27104259,
    });

    expect(await screen.findByText("新版本 v1.0.9 已就绪")).toBeTruthy();
  });
});
