import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";

import { Settings } from "./Settings";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn(async () => {}),
}));

const invokeMock = vi.mocked(invoke);
const writeTextMock = vi.mocked(writeText);

const info = {
  version: "0.1.0",
  identifier: "io.example.veyl.cli",
  autostart: false,
  auto_connect: false,
  helper_status: "enabled" as const,
  data_dir: "/Users/x/Library/Application Support/io.example.veyl.cli",
  app_logs_dir: "/Users/x/Library/Application Support/io.example.veyl.cli/logs",
  helper_logs_dir: "/Users/x/.veyl-cli/helper-logs",
};

const files = [
  {
    source: "singbox" as const,
    name: "sing-box.log",
    size: 2048,
    modified: 1_764_500_000_000,
  },
  {
    source: "helper" as const,
    name: "helper.log",
    size: 1024,
    modified: 1_764_400_000_000,
  },
  {
    source: "app" as const,
    name: "app-2026-11-30.log",
    size: 512,
    modified: 1_764_300_000_000,
  },
];

function mockBackend(
  overrides: { helperStatus?: string; autostart?: boolean; autoConnect?: boolean } = {},
) {
  invokeMock.mockImplementation(async (command: string, rawArgs?: unknown) => {
    const args = rawArgs as Record<string, unknown> | undefined;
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
      case "logs_list":
        return files;
      case "logs_tail":
        return [`${String(args?.name)} 的第一行`, "第二行"];
      case "logs_open_folder":
        return undefined;
      default:
        throw new Error(`unexpected command ${command}`);
    }
  });
}

describe("设置页", () => {
  beforeEach(() => {
    invokeMock.mockReset();
  });

  it("展示版本、标识与后台助手状态", async () => {
    mockBackend();
    render(<Settings />);
    expect(await screen.findByText("0.1.0")).toBeTruthy();
    expect(screen.getByText("io.example.veyl.cli")).toBeTruthy();
    expect(screen.getByText("已就绪")).toBeTruthy();
  });

  it("开机自启开关把选择交给后端", async () => {
    mockBackend({ autostart: false });
    render(<Settings />);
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
    render(<Settings />);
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

  it("列着日志但不替用户选中任何一份", async () => {
    mockBackend();
    render(<Settings />);

    // 内核日志里有节点服务器地址，进设置页就把它贴出来不合适：先只列文件名。
    expect(
      await screen.findByRole("button", { name: /sing-box\.log/ }),
    ).toBeTruthy();
    expect(screen.queryByLabelText("日志内容")).toBeNull();
    expect(screen.getByText("选一份日志看内容。")).toBeTruthy();
    expect(screen.queryByText(/会记录节点服务器地址/)).toBeNull();
    expect(invokeMock).not.toHaveBeenCalledWith("logs_tail", expect.anything());
  });

  it("点一份日志才读取并显示内容", async () => {
    mockBackend();
    render(<Settings />);

    fireEvent.click(await screen.findByRole("button", { name: /sing-box\.log/ }));
    const view = (await screen.findByLabelText("日志内容")) as HTMLElement;
    expect(view.textContent).toContain("sing-box.log 的第一行");
    expect(invokeMock).toHaveBeenCalledWith("logs_tail", {
      source: "singbox",
      name: "sing-box.log",
      lines: undefined,
    });
  });

  it("切到另一份日志会重新读取", async () => {
    mockBackend();
    render(<Settings />);

    fireEvent.click(await screen.findByRole("button", { name: /helper\.log/ }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("logs_tail", {
        source: "helper",
        name: "helper.log",
        lines: undefined,
      });
    });
    const view = await screen.findByLabelText("日志内容");
    expect(view.textContent).toContain("helper.log 的第一行");
  });

  it("从「查看日志」进来时预先选中 sing-box 日志", async () => {
    mockBackend();
    render(<Settings focusLogs />);
    const view = await screen.findByLabelText("日志内容");
    expect(view.textContent).toContain("sing-box.log 的第一行");
    expect(invokeMock).toHaveBeenCalledWith("logs_tail", {
      source: "singbox",
      name: "sing-box.log",
      lines: undefined,
    });
  });

  it("选中内核日志时提示里面含节点地址与连接目标", async () => {
    mockBackend();
    render(<Settings />);

    fireEvent.click(await screen.findByRole("button", { name: /sing-box\.log/ }));
    await screen.findByLabelText("日志内容");
    expect(screen.getByText(/会记录节点服务器地址和连接目标/)).toBeTruthy();

    fireEvent.click(
      screen.getByRole("button", { name: /app-2026-11-30\.log/ }),
    );
    await waitFor(() => {
      expect(screen.queryByText(/会记录节点服务器地址和连接目标/)).toBeNull();
    });
  });

  it("需要批准时给出去系统设置的入口", async () => {
    mockBackend({ helperStatus: "requires_approval" });
    render(<Settings />);
    const button = await screen.findByRole("button", { name: "打开登录项设置" });
    fireEvent.click(button);
    expect(invokeMock).toHaveBeenCalledWith("settings_open_login_items");
  });

  it("Proxy 模式连上后给出本机代理地址", () => {
    mockBackend();
    render(
      <Settings
        connection={{
          state: "connected",
          config_id: "p1",
          pid: 42,
          node: null,
          uptime_seconds: 5,
          proxy_endpoint: "127.0.0.1:17890",
        }}
      />,
    );
    expect(screen.getByText("本机代理地址")).toBeTruthy();
    expect(screen.getByText("127.0.0.1:17890")).toBeTruthy();
    expect(screen.getByText(/不认系统代理的工具/)).toBeTruthy();
  });

  it("没有本机代理地址时整段不出现", () => {
    mockBackend();
    render(<Settings />);
    expect(screen.queryByText("本机代理地址")).toBeNull();
  });

  it("复制按钮把地址交给剪贴板，并给一句回执", async () => {
    mockBackend();
    writeTextMock.mockClear();
    render(
      <Settings
        connection={{
          state: "connected",
          config_id: "p1",
          pid: 42,
          node: null,
          uptime_seconds: 5,
          proxy_endpoint: "127.0.0.1:17890",
        }}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "复制" }));
    await waitFor(() =>
      expect(writeTextMock).toHaveBeenCalledWith("127.0.0.1:17890"),
    );
    // 按钮说的词与结果一致：按「复制」，回执就是「已复制」。
    expect(await screen.findByRole("button", { name: "已复制" })).toBeTruthy();
  });
});
