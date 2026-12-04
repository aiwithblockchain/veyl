import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";

import type { ConnectionSnapshot } from "../api";
import { Settings } from "./Settings";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn(async () => {}),
}));

const invokeMock = vi.mocked(invoke);
const writeTextMock = vi.mocked(writeText);
const onBack = vi.fn();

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

function mockBackend(
  overrides: { helperStatus?: string; autostart?: boolean; autoConnect?: boolean } = {},
) {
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
      default:
        throw new Error(`unexpected command ${command}`);
    }
  });
}

describe("设置页", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    onBack.mockReset();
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
});
