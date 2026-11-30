import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";

import App from "./App";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

const invokeMock = vi.mocked(invoke);

const profile = {
  id: "p1",
  name: "vpn.example.com",
  source: { kind: "subscription" as const, host: "vpn.example.com" },
  node_count: 1,
  last_synced_at: 1_763_000_000_000,
  sync_state: "ok" as const,
  sync_error: null,
  created_at: 1_763_000_000_000,
  kernel_check: "passed" as const,
  connect_mode: "tun" as const,
  traffic_scope: "smart" as const,
};

describe("主界面", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    invokeMock.mockImplementation(async (command: string) => {
      switch (command) {
        case "profiles_list":
          return [profile];
        case "profiles_active":
          return profile.id;
        case "profile_detail":
          return {
            profile,
            source_label: profile.source.host,
            nodes: [{ tag: "东京 01", kind: "shadowsocks" }],
            scope_supported: true,
          };
        case "connection_status":
          return { state: "idle", uptime_seconds: null, selected_node: null };
        default:
          return null;
      }
    });
  });

  it("关闭导入弹层后焦点回到触发按钮", async () => {
    render(<App />);
    const trigger = await screen.findByRole("button", { name: "导入订阅" });

    fireEvent.click(trigger);
    const dialog = await screen.findByRole("dialog");
    expect(dialog).toBeTruthy();

    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(trigger));
  });

  it("导入成功后空态按钮卸载，焦点落回左栏的 +", async () => {
    let imported = false;
    invokeMock.mockImplementation(async (command: string) => {
      switch (command) {
        case "profiles_list":
          return imported ? [profile] : [];
        case "profiles_active":
          return imported ? profile.id : null;
        case "profile_detail":
          return imported
            ? {
                profile,
                source_label: profile.source.host,
                nodes: [],
                scope_supported: true,
              }
            : null;
        case "profile_import_url":
          imported = true;
          return profile;
        case "connection_status":
          return { state: "idle", uptime_seconds: null, selected_node: null };
        default:
          return null;
      }
    });

    render(<App />);
    // 空态的主按钮带文字；左栏的 + 只有 aria-label。
    const emptyButton = (await screen.findByText("导入订阅")).closest("button");
    expect(emptyButton).toBeTruthy();
    fireEvent.click(emptyButton!);

    fireEvent.change(screen.getByLabelText("订阅链接"), {
      target: { value: "https://veyl:mp_token@vpn.example.com/v1/mobile/profile" },
    });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() =>
      expect(document.activeElement?.getAttribute("aria-label")).toBe("导入订阅"),
    );
    const active = document.activeElement as HTMLElement;
    expect(active.closest(".rail__head")).toBeTruthy();
  });

  it("切换流量范围把选择交给后端", async () => {
    render(<App />);
    fireEvent.click(
      await screen.findByRole("button", { name: "流量范围：智能" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "全局" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("profile_set_traffic_scope", {
        id: "p1",
        scope: "global",
      }),
    );
  });

  it("切换接管方式把选择交给后端", async () => {
    render(<App />);
    fireEvent.click(
      await screen.findByRole("button", { name: "接管方式：Tun 模式" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "Proxy 模式" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("profile_set_connect_mode", {
        id: "p1",
        mode: "system_proxy",
      }),
    );
  });
});
