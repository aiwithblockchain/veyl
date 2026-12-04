import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { listen, type EventCallback } from "@tauri-apps/api/event";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";

import type { ConnectionSnapshot } from "../api";
import { Settings } from "./Settings";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn(async () => {}),
}));

const invokeMock = vi.mocked(invoke);
const listenMock = vi.mocked(listen);
const writeTextMock = vi.mocked(writeText);
const onBack = vi.fn();

/** 挂载时订阅上来的事件处理器；用 emit() 往界面里推事件负载。 */
const listeners = new Map<string, EventCallback<unknown>>();

function emit(name: string, payload: unknown) {
  const handler = listeners.get(name);
  if (!handler) throw new Error(`没有监听 ${name}`);
  act(() => {
    handler({ event: name, id: 0, payload });
  });
}

/** 返回入口是设置页的必填项：它只有一个出口，所以夹具里统一给一个。 */
function renderSettings(connection: ConnectionSnapshot | null = null) {
  return render(<Settings onBack={onBack} connection={connection} />);
}

const info = {
  version: "0.1.0",
  identifier: "io.example.veyl.cli",
  autostart: false,
  auto_connect: false,
  helper_status: "enabled" as const,
};

/** 版本行的快照夹具：跟 Rust 侧 camelCase 契约一致。 */
const idleUpdate = {
  status: "idle",
  currentVersion: "0.1.0",
  version: null,
  notes: null,
  size: null,
  percent: null,
  error: null,
};

const readyUpdate = {
  ...idleUpdate,
  status: "ready",
  version: "1.0.4",
  size: 2048,
  percent: 100,
};

function mockBackend(
  overrides: {
    helperStatus?: string;
    autostart?: boolean;
    autoConnect?: boolean;
    /** app_update_status 返回；app_update_install 成功后被 installTo 顶替。 */
    updateStatus?: Record<string, unknown>;
    /** app_update_status 依次返回这些快照（轮询收敛用），耗尽后回落到 idle。 */
    statusSequence?: Record<string, unknown>[];
    /** app_update_check 返回。 */
    updateCheck?: Record<string, unknown>;
    /** 检查挂起不返回：钉住「检查中」的界面。 */
    checkPending?: boolean;
    /** app_update_install 抛出的错误。 */
    installError?: string;
    /** 安装成功后 status() 改返回它（macOS 的 restart_required）。 */
    installTo?: Record<string, unknown>;
  } = {},
) {
  let currentStatus: Record<string, unknown> = overrides.updateStatus ?? idleUpdate;
  invokeMock.mockImplementation(async (command: string) => {
    switch (command) {
      case "settings_get":
        return {
          ...info,
          autostart: overrides.autostart ?? false,
          auto_connect: overrides.autoConnect ?? false,
          helper_status: overrides.helperStatus ?? "enabled",
        };
      case "settings_set_autostart":
        return undefined;
      case "settings_set_auto_connect":
        return undefined;
      case "settings_open_login_items":
        return undefined;
      case "app_update_status":
        if (overrides.statusSequence && overrides.statusSequence.length > 0) {
          return overrides.statusSequence.shift() ?? idleUpdate;
        }
        return currentStatus;
      case "app_update_check":
        if (overrides.checkPending) return new Promise(() => {});
        return overrides.updateCheck ?? idleUpdate;
      case "app_update_install":
        if (overrides.installError) throw overrides.installError;
        if (overrides.installTo) currentStatus = overrides.installTo;
        return undefined;
      default:
        throw new Error(`unexpected command ${command}`);
    }
  });
}

describe("设置页", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    onBack.mockReset();
    listeners.clear();
    listenMock.mockReset();
    listenMock.mockImplementation(async (name, handler) => {
      listeners.set(name, handler);
      return () => {
        listeners.delete(name);
      };
    });
  });

  it("返回入口把出口交给调用方", async () => {
    mockBackend();
    renderSettings();
    fireEvent.click(await screen.findByRole("button", { name: "返回配置" }));
    expect(onBack).toHaveBeenCalledTimes(1);
  });

  it("关于区只列版本与标识", async () => {
    mockBackend();
    renderSettings();
    expect(await screen.findByText("0.1.0")).toBeTruthy();
    expect(screen.getByText("io.example.veyl.cli")).toBeTruthy();
    // 数据目录与后台助手两行已去掉（2026-12-03）。
    expect(screen.queryByText("数据目录")).toBeNull();
    expect(screen.queryByText("后台助手")).toBeNull();
    expect(screen.queryByText("已就绪")).toBeNull();
  });

  it("开机自启开关把选择交给后端", async () => {
    mockBackend({ autostart: false });
    renderSettings();
    const toggle = (await screen.findByRole("switch", {
      name: "开机自启",
    })) as HTMLInputElement;
    expect(toggle.checked).toBe(false);
    // 系统设置里关掉后台项时这个开关不会跟着变，文案要交代清楚。
    expect(screen.getByText(/这里的开关不会跟着变/)).toBeTruthy();

    fireEvent.click(toggle);
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("settings_set_autostart", {
        enabled: true,
      });
    });
  });

  it("启动时自动连接开关把选择交给后端", async () => {
    mockBackend({ autoConnect: true });
    renderSettings();
    const toggle = (await screen.findByRole("switch", {
      name: "启动时自动连接",
    })) as HTMLInputElement;
    expect(toggle.checked).toBe(true);

    fireEvent.click(toggle);
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("settings_set_auto_connect", {
        enabled: false,
      });
    });
  });

  it("需要批准时给出去系统设置的入口", async () => {
    mockBackend({ helperStatus: "requires_approval" });
    renderSettings();
    const button = await screen.findByRole("button", { name: "打开登录项设置" });
    fireEvent.click(button);
    expect(invokeMock).toHaveBeenCalledWith("settings_open_login_items");
  });

  it("Proxy 模式连上后给出本机代理地址", () => {
    mockBackend();
    renderSettings({
      state: "connected",
      config_id: "p1",
      pid: 42,
      node: null,
      uptime_seconds: 5,
      proxy_endpoint: "127.0.0.1:17890",
    });
    expect(screen.getByText("本机代理地址")).toBeTruthy();
    expect(screen.getByText("127.0.0.1:17890")).toBeTruthy();
    // 那段「系统代理已经指向这里…」的说明已去掉：这一行只留标签、地址与复制入口。
    expect(screen.queryByText(/不认系统代理的工具/)).toBeNull();
  });

  it("没有本机代理地址时整段不出现", () => {
    mockBackend();
    renderSettings();
    expect(screen.queryByText("本机代理地址")).toBeNull();
  });

  it("复制按钮把地址交给剪贴板，并给一句回执", async () => {
    mockBackend();
    writeTextMock.mockClear();
    renderSettings({
      state: "connected",
      config_id: "p1",
      pid: 42,
      node: null,
      uptime_seconds: 5,
      proxy_endpoint: "127.0.0.1:17890",
    });

    const copyButton = screen.getByRole("button", { name: "复制" });
    // 复制入口是图标：没有可见文字，无障碍名称仍为「复制」。
    expect(copyButton.querySelector("svg")).toBeTruthy();
    expect(copyButton.textContent).toBe("");

    fireEvent.click(copyButton);
    await waitFor(() =>
      expect(writeTextMock).toHaveBeenCalledWith("127.0.0.1:17890"),
    );
    // 回执仍给：图标换成对勾，无障碍名称变「已复制」。
    expect(await screen.findByRole("button", { name: "已复制" })).toBeTruthy();
  });

  it("版本行显示当前版本；点检查更新把「手动」标记交给后端", async () => {
    mockBackend();
    renderSettings();
    expect(await screen.findByText("0.1.0")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "检查更新" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("app_update_check", {
        manual: true,
      }),
    );
  });

  it("检查进行中：按钮禁用，显示「检查中…」", async () => {
    mockBackend({ checkPending: true });
    renderSettings();
    expect(await screen.findByText("0.1.0")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "检查更新" }));
    const button = screen.getByRole("button", { name: "检查中…" });
    expect((button as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText("正在检查新版本…")).toBeTruthy();
  });

  it("下载进度事件驱动进度条；总大小未知时给不确定文案", async () => {
    mockBackend();
    renderSettings();
    expect(await screen.findByText("0.1.0")).toBeTruthy();

    emit("app-update-progress", { percent: 42 });
    expect(await screen.findByText("下载中 42%")).toBeTruthy();
    expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe(
      "42",
    );

    // percent 缺失按不确定进度降级：事件仍把状态推进到下载中，不抛错。
    emit("app-update-progress", {});
    expect(await screen.findByText("正在下载新版本…")).toBeTruthy();
    const bar = screen.getByRole("progressbar");
    expect(bar.getAttribute("aria-valuenow")).toBeNull();
    expect(bar.classList.contains("is-indeterminate")).toBe(true);
  });

  it("发现新版本后点安装；装完转「已安装，请重新打开应用」（macOS 路径）", async () => {
    const restartUpdate = { ...readyUpdate, status: "restart_required" };
    mockBackend({ updateStatus: readyUpdate, installTo: restartUpdate });
    renderSettings();

    expect(await screen.findByText("发现新版本 v1.0.4")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "安装" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("app_update_install"),
    );
    expect(
      await screen.findByText("已安装 v1.0.4，请重新打开应用。"),
    ).toBeTruthy();
    expect(screen.queryByRole("button", { name: "安装" })).toBeNull();
  });

  it("安装失败把错误说出来，按钮留在原地可重试", async () => {
    mockBackend({ updateStatus: readyUpdate, installError: "安装器没能启动" });
    renderSettings();

    expect(await screen.findByText("发现新版本 v1.0.4")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "安装" }));
    expect(await screen.findByText("安装器没能启动")).toBeTruthy();
    // 后端把状态退回 ready，安装按钮还在；错误文案旁同时给「重新检查」入口。
    expect(screen.getByRole("button", { name: "安装" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "重新检查" })).toBeTruthy();
  });

  it("UPDATE_NOT_READY 翻译成可读文案，并同时给出重新检查入口", async () => {
    mockBackend({ updateStatus: readyUpdate, installError: "UPDATE_NOT_READY" });
    renderSettings();
    expect(await screen.findByText("发现新版本 v1.0.4")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "安装" }));
    expect(
      await screen.findByText("更新包还没准备好。重新检查一次再安装。"),
    ).toBeTruthy();
    // 文案指向「重新检查」：这个按钮必须在场，和「安装」并存。
    expect(screen.getByRole("button", { name: "重新检查" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "安装" })).toBeTruthy();
  });

  it("手动检查失败显示错误；重新检查再发一次请求", async () => {
    mockBackend({
      updateStatus: {
        ...idleUpdate,
        status: "error",
        version: "1.0.4",
        error: "签名校验失败，更新已丢弃。",
      },
    });
    renderSettings();

    expect(await screen.findByText("签名校验失败，更新已丢弃。")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "重新检查" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("app_update_check", {
        manual: true,
      }),
    );
  });

  it("restart_required 只提示重新打开应用，不给操作按钮", async () => {
    mockBackend({
      updateStatus: { ...readyUpdate, status: "restart_required" },
    });
    renderSettings();

    expect(
      await screen.findByText("已安装 v1.0.4，请重新打开应用。"),
    ).toBeTruthy();
    expect(screen.queryByRole("button", { name: "安装" })).toBeNull();
    expect(screen.queryByRole("button", { name: "检查更新" })).toBeNull();
  });

  it("ready 事件把界面切到待安装，迟到的进度帧不把它拉回下载中", async () => {
    mockBackend();
    renderSettings();
    expect(await screen.findByText("0.1.0")).toBeTruthy();

    emit("app-update-ready", { version: "1.0.5", notes: null, size: 2048 });
    expect(await screen.findByText("发现新版本 v1.0.5")).toBeTruthy();
    expect(screen.getByRole("button", { name: "安装" })).toBeTruthy();

    // 进度事件按 100ms 节流，ready 之后可能收到下载期的末帧。
    emit("app-update-progress", { percent: 99 });
    expect(screen.getByText("发现新版本 v1.0.5")).toBeTruthy();
    expect(screen.queryByRole("progressbar")).toBeNull();

    emit("app-update-restart-required", { version: "1.0.5" });
    expect(
      await screen.findByText("已安装 v1.0.5，请重新打开应用。"),
    ).toBeTruthy();
  });

  it("app-update-failed 事件把界面带到错误态，可重新检查", async () => {
    mockBackend();
    renderSettings();
    expect(await screen.findByText("0.1.0")).toBeTruthy();

    emit("app-update-failed", { code: "CHECK_FAILED", message: "网络连接中断" });
    expect(await screen.findByText("网络连接中断")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "重新检查" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("app_update_check", {
        manual: true,
      }),
    );
  });

  it("ready / restart-required 事件缺版本号时按畸形负载丢弃", async () => {
    mockBackend();
    renderSettings();
    expect(await screen.findByText("0.1.0")).toBeTruthy();

    emit("app-update-ready", { notes: null, size: 2048 });
    emit("app-update-restart-required", {});
    // 事件被丢弃：界面仍停在 idle，检查更新入口还在。
    expect(screen.queryByText(/发现新版本/)).toBeNull();
    expect(screen.queryByText(/请重新打开应用/)).toBeNull();
    expect(screen.getByRole("button", { name: "检查更新" })).toBeTruthy();
  });

  it("轮询：后端静默回到 idle（无事件）时，界面自己收敛并停表", async () => {
    vi.useFakeTimers();
    try {
      mockBackend({
        statusSequence: [{ ...idleUpdate, status: "checking" }, idleUpdate],
      });
      renderSettings();
      // 冲掉初始快照请求：挂载时后端「正在检查」（自动检查进行中）。
      await act(async () => {
        for (let i = 0; i < 5; i += 1) await Promise.resolve();
      });
      expect(screen.getByText("正在检查新版本…")).toBeTruthy();

      // 1 秒轮询拿回新快照：后端已静默回 idle（没有事件），界面跟着恢复。
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
      expect(screen.queryByText("正在检查新版本…")).toBeNull();
      expect(screen.getByRole("button", { name: "检查更新" })).toBeTruthy();

      // 状态离开 checking 后轮询停表：再走两秒不再发 app_update_status。
      const statusCalls = () =>
        invokeMock.mock.calls.filter(
          ([command]) => command === "app_update_status",
        ).length;
      const settledCalls = statusCalls();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(2000);
      });
      expect(statusCalls()).toBe(settledCalls);
    } finally {
      vi.useRealTimers();
    }
  });

  it("挂载时订阅四个更新事件，卸载时全部取消", async () => {
    mockBackend();
    const view = renderSettings();
    expect(await screen.findByText("0.1.0")).toBeTruthy();
    expect([...listeners.keys()].sort()).toEqual([
      "app-update-failed",
      "app-update-progress",
      "app-update-ready",
      "app-update-restart-required",
    ]);

    view.unmount();
    expect(listeners.size).toBe(0);
  });
});
