import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import App from "./App";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

const invokeMock = vi.mocked(invoke);
const listenMock = vi.mocked(listen);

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
        case "profile_edit_url":
          return profile;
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

  it("导入成功后空态按钮卸载，焦点落回左栏的 +，后端选中跟上新配置", async () => {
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
    // 导入就把选中交给后端：只改界面高亮的话，前后端选中会分家，
    // 托盘「连接」连的是旧那条，之后的事件还会把高亮弹回去。
    expect(invokeMock).toHaveBeenCalledWith("profile_select", { id: "p1" });
  });

  it("自动刷新事件到达后，详情节点与选中态立即更新", async () => {
    const updated = {
      ...profile,
      node_count: 2,
      last_synced_at: 1_763_000_100_000,
    };
    let detailCalls = 0;
    invokeMock.mockImplementation(async (command: string) => {
      switch (command) {
        case "profiles_list":
          return [profile];
        case "profiles_active":
          return profile.id;
        case "profile_detail": {
          detailCalls += 1;
          return detailCalls === 1
            ? {
                profile,
                source_label: profile.source.host,
                nodes: [{ tag: "东京 01", kind: "shadowsocks" }],
                selected_node: "东京 01",
                scope_supported: true,
              }
            : {
                profile: updated,
                source_label: updated.source.host,
                nodes: [{ tag: "大阪 01", kind: "shadowsocks" }],
                selected_node: "大阪 01",
                scope_supported: true,
              };
        }
        case "connection_status":
          return { state: "idle", uptime_seconds: null, selected_node: null };
        default:
          return null;
      }
    });

    render(<App />);
    expect(await screen.findByText("东京 01")).toBeTruthy();

    // 后端自动刷新完成后的 sync-changed：元数据之外，节点列表与选中态也要更新。
    const handler = listenMock.mock.calls.find(
      (call) => call[0] === "sync-changed",
    )?.[1] as unknown as
      | ((event: { payload: unknown }) => void)
      | undefined;
    expect(handler).toBeTruthy();

    await act(async () => {
      handler!({ payload: updated });
    });

    await waitFor(() => expect(detailCalls).toBe(2));
    expect(await screen.findByText("大阪 01")).toBeTruthy();
    expect(screen.queryByText("东京 01")).toBeNull();
    expect(
      screen.getByText("大阪 01").closest("button")?.getAttribute("aria-current"),
    ).toBe("true");
  });

  it("重取还在飞时连续事件合并：最终只多取一次，界面是最新的", async () => {
    const step1 = { ...profile, node_count: 2, last_synced_at: 1_763_000_100_000 };
    const step3 = { ...profile, node_count: 3, last_synced_at: 1_763_000_300_000 };
    const detailFor = (item: typeof profile, tag: string) => ({
      profile: item,
      source_label: item.source.host,
      nodes: [{ tag, kind: "shadowsocks" }],
      selected_node: tag,
      scope_supported: true,
    });

    let detailCalls = 0;
    let releaseSecond: (() => void) | null = null;
    let releaseThird: (() => void) | null = null;
    invokeMock.mockImplementation(async (command: string) => {
      switch (command) {
        case "profiles_list":
          return [profile];
        case "profiles_active":
          return profile.id;
        case "profile_detail": {
          detailCalls += 1;
          if (detailCalls === 1) return detailFor(profile, "东京 01");
          if (detailCalls === 2) {
            await new Promise<void>((resolve) => {
              releaseSecond = resolve;
            });
            return detailFor(step1, "大阪 01");
          }
          await new Promise<void>((resolve) => {
            releaseThird = resolve;
          });
          return detailFor(step3, "京都 01");
        }
        case "connection_status":
          return { state: "idle", uptime_seconds: null, selected_node: null };
        default:
          return null;
      }
    });

    render(<App />);
    expect(await screen.findByText("东京 01")).toBeTruthy();

    const handler = listenMock.mock.calls.find(
      (call) => call[0] === "sync-changed",
    )?.[1] as unknown as
      | ((event: { payload: unknown }) => void)
      | undefined;

    await act(async () => {
      handler!({ payload: step1 });
    });
    expect(detailCalls).toBe(2);

    // 第一次重取还没回来：再来一条事件只合并，不会并发再发一次。
    await act(async () => {
      handler!({ payload: step3 });
    });
    expect(detailCalls).toBe(2);

    await act(async () => {
      releaseSecond!();
    });
    await waitFor(() => expect(detailCalls).toBe(3));

    await act(async () => {
      releaseThird!();
    });
    await waitFor(() => expect(screen.getByText("京都 01")).toBeTruthy());
    expect(screen.queryByText("大阪 01")).toBeNull();
    expect(detailCalls).toBe(3);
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

  it("新加的配置排在列表最上面", async () => {
    const older = { ...profile, id: "old", name: "早先的" };
    const newer = {
      ...profile,
      id: "new",
      name: "新加的",
      created_at: profile.created_at + 900_000,
    };
    invokeMock.mockImplementation(async (command: string) => {
      switch (command) {
        // 存储里是加入顺序（早的在前面），界面要按创建时间倒过来。
        case "profiles_list":
          return [older, newer];
        case "profiles_active":
          return older.id;
        case "profile_detail":
          return {
            profile: older,
            source_label: older.source.host,
            nodes: [],
            scope_supported: true,
          };
        case "connection_status":
          return { state: "idle", uptime_seconds: null, selected_node: null };
        default:
          return null;
      }
    });

    render(<App />);
    const rows = await screen.findAllByRole("button", {
      name: /^(早先的|新加的)$/,
    });
    expect(rows.map((row) => row.getAttribute("aria-label"))).toEqual([
      "新加的",
      "早先的",
    ]);
  });

  it("后台助手被系统拦下时给引导，而不是丢一行错误", async () => {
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
            nodes: [],
            scope_supported: true,
          };
        case "connection_status":
          return { state: "idle", uptime_seconds: null, selected_node: null };
        case "connect":
          throw {
            code: "TUN_DENIED",
            message: "系统拦下了后台助手",
            reason: "",
            hint: "",
          };
        default:
          return null;
      }
    });

    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "连接" }));

    expect(
      await screen.findByRole("dialog", { name: "需要允许后台助手" }),
    ).toBeTruthy();
    // 引导接管了这次失败，不再额外挂一条错误条。
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("连接失败折叠进 failed 快照时同样弹引导", async () => {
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
            nodes: [],
            scope_supported: true,
          };
        case "connection_status":
          return { state: "idle", uptime_seconds: null, selected_node: null };
        case "connect":
          // 后端把连接失败折成 Failed 快照返回、不再抛错（connect_profile）：
          // 授权失败也要走引导，不能只留一行错误。
          return {
            state: "failed",
            code: "TUN_DENIED",
            message:
              "请在「系统设置 › 登录项与扩展」允许 veyl-cli 的后台助手，然后回来点连接",
            reason: "后台助手还没有被系统允许。",
            hint: "到「系统设置 → 通用 → 登录项」里允许本应用的后台项，然后再连一次。",
            uptime_seconds: null,
            selected_node: null,
          };
        default:
          return null;
      }
    });

    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "连接" }));

    expect(
      await screen.findByRole("dialog", { name: "需要允许后台助手" }),
    ).toBeTruthy();
    // 引导接管了这次失败：详情里的红色错误条让位，不重复同一段话。
    expect(screen.queryByRole("alert")).toBeNull();
  });
  it("在系统设置里允许后自动重试连接一次", async () => {
    let approved = false;
    let connects = 0;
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
            nodes: [],
            scope_supported: true,
          };
        case "connection_status":
          return { state: "idle", uptime_seconds: null, selected_node: null };
        case "connect":
          connects += 1;
          return {
            state: "failed",
            code: "TUN_DENIED",
            message: "系统拦下了后台助手",
            reason: "后台助手还没有被系统允许。",
            hint: "",
            uptime_seconds: null,
            selected_node: null,
          };
        case "settings_get":
          return { helper_status: approved ? "enabled" : "requires_approval" };
        default:
          return null;
      }
    });
    render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: "连接" }));
    await screen.findByRole("dialog", { name: "需要允许后台助手" });

    // 弹层一打开就在轮询（主路径后端已自动打开系统设置），不用再点按钮。
    approved = true;
    await waitFor(() => expect(connects).toBe(2), { timeout: 4000 });
  });

  it("助手装在等批准时（HELPER_MISSING）走引导", async () => {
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
            nodes: [],
            scope_supported: true,
          };
        case "connection_status":
          return { state: "idle", uptime_seconds: null, selected_node: null };
        case "connect":
          throw {
            code: "HELPER_MISSING",
            message: "找不到后台助手",
            reason: "",
            hint: "",
          };
        case "settings_get":
          return { helper_status: "requires_approval" };
        default:
          return null;
      }
    });

    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "连接" }));
    expect(
      await screen.findByRole("dialog", { name: "需要允许后台助手" }),
    ).toBeTruthy();
  });

  it("助手压根没装时不给引导，照旧给错误条", async () => {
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
            nodes: [],
            scope_supported: true,
          };
        case "connection_status":
          return { state: "idle", uptime_seconds: null, selected_node: null };
        case "connect":
          throw {
            code: "HELPER_MISSING",
            message: "找不到后台助手",
            reason: "随包助手不在",
            hint: "重新安装应用。",
          };
        // 同是 HELPER_MISSING，但这次只是「没装」：不能把人往系统设置引。
        case "settings_get":
          return { helper_status: "not_registered" };
        default:
          return null;
      }
    });

    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "连接" }));

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("找不到后台助手");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  /** 按「当前这套的接管方式」和「助手状态」搭一个后台。 */
  function backendWith(mode: "tun" | "system_proxy", helperStatus: string) {
    const current = { ...profile, connect_mode: mode };
    invokeMock.mockImplementation(async (command: string) => {
      switch (command) {
        case "profiles_list":
          return [current];
        case "profiles_active":
          return current.id;
        case "profile_detail":
          return {
            profile: current,
            source_label: current.source.host,
            nodes: [],
            scope_supported: true,
          };
        case "connection_status":
          return { state: "idle", uptime_seconds: null, selected_node: null };
        case "settings_get":
          return { helper_status: helperStatus };
        default:
          return null;
      }
    });
    return current;
  }

  it("启动时选中的是 Tun 模式且助手在等批准，直接给引导", async () => {
    backendWith("tun", "requires_approval");
    render(<App />);
    expect(
      await screen.findByRole("dialog", { name: "需要允许后台助手" }),
    ).toBeTruthy();
  });

  it("助手已就绪时启动不打扰", async () => {
    backendWith("tun", "enabled");
    render(<App />);
    await screen.findByRole("button", { name: "连接" });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("切到 Tun 模式时若助手在等批准，先给引导、模式不动", async () => {
    backendWith("system_proxy", "requires_approval");
    render(<App />);

    fireEvent.click(
      await screen.findByRole("button", { name: "接管方式：Proxy 模式" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    // 切到 Tun 先过就地确认，确认之后才轮到助手预查。
    fireEvent.click(screen.getByRole("button", { name: "继续" }));

    expect(
      await screen.findByRole("dialog", { name: "需要允许后台助手" }),
    ).toBeTruthy();
    expect(invokeMock).not.toHaveBeenCalledWith(
      "profile_set_connect_mode",
      expect.anything(),
    );
  });

  it("切到 Tun 模式时后端回权限失败，同样弹引导", async () => {
    const current = { ...profile, connect_mode: "system_proxy" as const };
    invokeMock.mockImplementation(async (command: string) => {
      switch (command) {
        case "profiles_list":
          return [current];
        case "profiles_active":
          return current.id;
        case "profile_detail":
          return {
            profile: current,
            source_label: current.source.host,
            nodes: [],
            scope_supported: true,
          };
        case "connection_status":
          // 已连接才可能触发「断开再重连」，也才是这条失败的真实场景。
          return {
            state: "connected",
            config_id: "p1",
            pid: 42,
            node: null,
            uptime_seconds: 5,
            selected_node: null,
          };
        case "settings_get":
          // 预查看不到待批准（状态还没转过去），真正的拦下来自切换本身。
          return { helper_status: "enabled" };
        case "profile_set_connect_mode":
          // 后端把切换后的连接失败折成 Failed 快照返回（connect_profile），
          // 不是抛错：引导要在这条真实形状上弹出来。
          return {
            state: "failed",
            code: "TUN_DENIED",
            message: "系统拦下了后台助手",
            reason: "后台助手还没有被系统允许。",
            hint: "",
            uptime_seconds: null,
            selected_node: null,
          };
        default:
          return null;
      }
    });
    render(<App />);

    fireEvent.click(
      await screen.findByRole("button", { name: "接管方式：Proxy 模式" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    fireEvent.click(screen.getByRole("button", { name: "继续" }));

    expect(
      await screen.findByRole("dialog", { name: "需要允许后台助手" }),
    ).toBeTruthy();
    // 切换失败时后端已回滚模式，详情页不能再提示「已切到」。
    expect(screen.queryByText(/已切到/)).toBeNull();
  });

  it("切模式失败后放行：重试模式并补一次连接", async () => {
    const current = { ...profile, connect_mode: "system_proxy" as const };
    let approved = false;
    let modeCalls = 0;
    let connects = 0;
    invokeMock.mockImplementation(async (command: string) => {
      switch (command) {
        case "profiles_list":
          return [current];
        case "profiles_active":
          return current.id;
        case "profile_detail":
          return {
            profile: current,
            source_label: current.source.host,
            nodes: [],
            scope_supported: true,
          };
        case "connection_status":
          return {
            state: "connected",
            config_id: "p1",
            pid: 42,
            node: null,
            uptime_seconds: 5,
            selected_node: null,
          };
        case "settings_get":
          // 预查先通过；切换失败后系统转为待批准，放行后回到 enabled。
          return {
            helper_status:
              approved || modeCalls === 0 ? "enabled" : "requires_approval",
          };
        case "profile_set_connect_mode":
          modeCalls += 1;
          if (modeCalls === 1) {
            return {
              state: "failed",
              code: "TUN_DENIED",
              message: "系统拦下了后台助手",
              reason: "后台助手还没有被系统允许。",
              hint: "",
              uptime_seconds: null,
              selected_node: null,
            };
          }
          // 放行后重试：模式应用成功（未连接，早返回 idle 快照）。
          return { state: "idle", uptime_seconds: null, selected_node: null };
        case "connect":
          connects += 1;
          return {
            state: "connected",
            config_id: "p1",
            pid: 43,
            node: null,
            uptime_seconds: 0,
            selected_node: null,
          };
        default:
          return null;
      }
    });
    render(<App />);

    fireEvent.click(
      await screen.findByRole("button", { name: "接管方式：Proxy 模式" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    fireEvent.click(screen.getByRole("button", { name: "继续" }));
    await screen.findByRole("dialog", { name: "需要允许后台助手" });

    approved = true;
    await waitFor(() => expect(connects).toBe(1), { timeout: 4000 });
    expect(modeCalls).toBe(2);
  });

  it("未连接时切回 Proxy 不会拿旧的 failed 快照再弹引导", async () => {
    const current = { ...profile, connect_mode: "tun" as const };
    const stale = {
      state: "failed",
      code: "TUN_DENIED",
      message: "系统拦下了后台助手",
      reason: "后台助手还没有被系统允许。",
      hint: "",
      uptime_seconds: null,
      selected_node: null,
    };
    invokeMock.mockImplementation(async (command: string) => {
      switch (command) {
        case "profiles_list":
          return [current];
        case "profiles_active":
          return current.id;
        case "profile_detail":
          return {
            profile: current,
            source_label: current.source.host,
            nodes: [],
            scope_supported: true,
          };
        case "connection_status":
          // 上次连接失败后留下的 failed：用户已经取消过引导。
          return stale;
        case "settings_get":
          return { helper_status: "enabled" };
        case "profile_set_connect_mode":
          // 未连接时后端原样返回当前快照（含这条旧 failed），不是本次切换的失败。
          return stale;
        default:
          return null;
      }
    });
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
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("切到 Proxy 模式不受这个预查影响", async () => {
    backendWith("tun", "requires_approval");
    render(<App />);

    // 启动预查会弹引导，先关掉，再验切换本身。
    fireEvent.click(
      await screen.findByRole("button", { name: "取消" }),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "接管方式：Tun 模式" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "Proxy 模式" }));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("profile_set_connect_mode", {
        id: "p1",
        mode: "system_proxy",
      }),
    );
  });

  it("零配置时进设置页还能回首页", async () => {
    // 左栏没有行可点时，点配置行这条回首页的路就不存在了；设置页得自己有出口，
    // 否则它是单向门。
    invokeMock.mockImplementation(async (command: string) => {
      switch (command) {
        case "profiles_list":
          return [];
        case "profiles_active":
          return null;
        case "profile_detail":
          return null;
        case "connection_status":
          return { state: "idle", uptime_seconds: null, selected_node: null };
        case "settings_get":
          return {
            version: "0.1.0",
            identifier: "io.example.veyl.cli",
            autostart: false,
            auto_connect: false,
            helper_status: "enabled",
          };
        default:
          return null;
      }
    });

    render(<App />);
    // 左栏与中间空态都写着「还没有配置」，用标题角色把它们分开。
    expect(
      await screen.findByRole("heading", { name: "还没有配置" }),
    ).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "设置" }));
    expect(await screen.findByRole("heading", { name: "设置" })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "还没有配置" })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "返回配置" }));
    expect(
      await screen.findByRole("heading", { name: "还没有配置" }),
    ).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "设置" })).toBeNull();
  });

  it("后台隧道被外部停掉后，状态轮询把界面翻回未连接", async () => {
    let status: Record<string, unknown> = {
      state: "connected",
      config_id: profile.id,
      pid: 4242,
      node: "东京 01",
      uptime_seconds: 1,
      selected_node: "东京 01",
    };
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
          return status;
        default:
          return null;
      }
    });

    vi.useFakeTimers();
    try {
      render(<App />);
      // 首屏：列表 + 首次 connection_status 都已落地。
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(screen.getByText("已连接")).toBeTruthy();

      // 另一个产品接管：服务端把内核停掉，客户端只会在下一次 status 发现。
      status = { state: "idle", uptime_seconds: null, selected_node: null };
      await act(async () => {
        await vi.advanceTimersByTimeAsync(5_000);
      });
      expect(screen.getByText("未连接")).toBeTruthy();
    } finally {
      vi.useRealTimers();
    }
  });

  it("菜单里的编辑信息打开编辑弹层，保存后把新链接交给后端", async () => {
    render(<App />);

    fireEvent.click(
      await screen.findByRole("button", { name: "更多操作 vpn.example.com" }),
    );
    fireEvent.click(screen.getByRole("menuitem", { name: "编辑信息" }));

    const dialog = await screen.findByRole("dialog");
    expect(dialog.textContent).toContain("编辑配置信息");
    // 现有链接带令牌，界面上不该出现：输入框是空的。
    expect((screen.getByLabelText("订阅链接") as HTMLInputElement).value).toBe("");

    const link = `https://veyl:mp_${"a".repeat(43)}@vpn.example.com/v1/mobile/profile`;
    fireEvent.change(screen.getByLabelText("订阅链接"), {
      target: { value: link },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("profile_edit_url", {
        id: "p1",
        url: link,
      }),
    );
    // 换好后自己收起弹层，左栏重新读一遍（这条配置还在，名字没变）。
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  /// 连接 / 断开是详情页的动作，与「刷新这条订阅」是两条互不相干的路径：
  /// 连接在飞的时候左栏那行的刷新按钮不该跟着被按住（主客户端里两者也不互相禁用）。
  it("连接进行中不牵连左栏的刷新按钮", async () => {
    let finishConnect!: (snapshot: unknown) => void;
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
        case "connect":
          return new Promise((resolve) => {
            finishConnect = resolve;
          });
        default:
          return null;
      }
    });

    render(<App />);
    const refresh = (await screen.findByRole("button", {
      name: "刷新 vpn.example.com",
    })) as HTMLButtonElement;
    const connect = (await screen.findByRole("button", {
      name: "连接",
    })) as HTMLButtonElement;

    fireEvent.click(connect);
    await waitFor(() => expect(connect.disabled).toBe(true));
    expect(refresh.disabled).toBe(false);

    await act(async () => {
      finishConnect({ state: "idle", uptime_seconds: null, selected_node: null });
    });
  });

  /// 反向同理：订阅数据动作（刷新 / 重命名 / 删除）改的是列表本身，不碰隧道，
  /// 因此不进详情页那条连接锁——连接 / 断开按钮在它们在飞时照样可点。
  /// 主客户端里两者也是两条互不相干的锁（刷新按行独立、连接只看连接状态）。
  const detailOf = (item: typeof profile) => ({
    profile: item,
    source_label: item.source.host,
    nodes: [{ tag: "东京 01", kind: "shadowsocks" }],
    scope_supported: true,
  });

  function hangingDetailApp(command: string) {
    let finish!: () => void;
    invokeMock.mockImplementation(async (name: string) => {
      switch (name) {
        case "profiles_list":
          return [profile];
        case "profiles_active":
          return profile.id;
        case "profile_detail":
          return detailOf(profile);
        case "connection_status":
          return { state: "idle", uptime_seconds: null, selected_node: null };
        default:
          return name === command
            ? new Promise((resolve) => {
                finish = () => resolve(profile);
              })
            : null;
      }
    });
    return () => finish();
  }

  it("刷新进行中不按住详情页的连接按钮", async () => {
    const release = hangingDetailApp("profile_refresh");
    render(<App />);

    const refresh = (await screen.findByRole("button", {
      name: "刷新 vpn.example.com",
    })) as HTMLButtonElement;
    const connect = (await screen.findByRole("button", {
      name: "连接",
    })) as HTMLButtonElement;

    fireEvent.click(refresh);
    // 行内转圈证明这次拉取确实还在飞，此时连接按钮不该跟着被按住。
    await waitFor(() => expect(refresh.className).toContain("is-spinning"));
    expect(connect.disabled).toBe(false);

    await act(async () => {
      release();
    });
  });

  it("重命名在飞时不按住详情页的连接按钮", async () => {
    const release = hangingDetailApp("profile_rename");
    render(<App />);

    const connect = (await screen.findByRole("button", {
      name: "连接",
    })) as HTMLButtonElement;

    fireEvent.doubleClick(
      screen.getByText("vpn.example.com", { selector: ".profile-row__name" }),
    );
    const input = screen.getByLabelText("配置名称") as HTMLInputElement;
    fireEvent.change(input, { target: { value: "新名字" } });
    fireEvent.keyDown(input, { key: "Enter" });

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("profile_rename", {
        id: "p1",
        name: "新名字",
      }),
    );
    expect(connect.disabled).toBe(false);

    await act(async () => {
      release();
    });
  });

  it("删除确认后进行中不按住详情页的连接按钮", async () => {
    const release = hangingDetailApp("profile_remove");
    render(<App />);

    const connect = (await screen.findByRole("button", {
      name: "连接",
    })) as HTMLButtonElement;

    fireEvent.click(
      screen.getByRole("button", { name: "更多操作 vpn.example.com" }),
    );
    fireEvent.click(screen.getByRole("menuitem", { name: "删除" }));
    fireEvent.click(screen.getByRole("button", { name: "确认删除" }));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("profile_remove", { id: "p1" }),
    );
    expect(connect.disabled).toBe(false);

    await act(async () => {
      release();
    });
  });

  /// 界面选中与后端 `active_id` 必须同源：刷新一条配置只换它的数据，不该动选中。
  /// 否则高亮会跑到被刷新的那一条，而后端 active 还停在原来那条——之后任何一个
  /// `profiles-changed` 到达（改名、切接管方式、切流量范围都会发），界面就按后端
  /// active 重新挑选中，高亮弹回那一行（真机表现为「跳到第一个配置」）。
  /// 历史评审：client/pc/docs/review-2026-12-02.md P1-2。
  it("刷新另一条配置不改变当前选中，后续事件也不会把选中弹回去", async () => {
    const newer = {
      ...profile,
      id: "p2",
      name: "新的订阅",
      created_at: 1_763_100_000_000,
    };
    let active = "p2";
    const detailFor = (id: string) => {
      const item = id === "p2" ? newer : profile;
      return {
        profile: item,
        source_label: item.source.host,
        nodes: [
          { tag: id === "p2" ? "大阪 01" : "东京 01", kind: "shadowsocks" },
        ],
        scope_supported: true,
      };
    };
    invokeMock.mockImplementation(
      async (command: string, args?: unknown) => {
        const id = (args as { id?: string } | undefined)?.id;
        switch (command) {
          case "profiles_list":
            // 新的那条（p2）排在最上面，界面第一行是它。
            return [newer, profile];
          case "profiles_active":
            return active;
          case "profile_select":
            active = id ?? active;
            return null;
          case "profile_detail":
            return detailFor(id ?? "p1");
          case "connection_status":
            return { state: "idle", uptime_seconds: null, selected_node: null };
          case "profile_refresh":
            return newer;
          default:
            return null;
        }
      },
    );

    render(<App />);
    // 首屏跟后端 active 走：落在第一行（p2）。
    await screen.findByText("大阪 01");

    // 点第二行：界面与后端一起切到它。
    fireEvent.click(screen.getByRole("button", { name: "vpn.example.com" }));
    await screen.findByText("东京 01");

    // 刷新第一行：数据换了，选中不该跟着跑。
    fireEvent.click(screen.getByRole("button", { name: "刷新 新的订阅" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("profile_refresh", { id: "p2" }),
    );
    await waitFor(() =>
      expect(
        screen
          .getByRole("button", { name: "vpn.example.com" })
          .getAttribute("aria-current"),
      ).toBe("true"),
    );
    expect(screen.queryByText("大阪 01")).toBeNull();

    // 之后任意一个 profiles-changed 到达，选中也不该被弹回后端旧值。
    const handler = listenMock.mock.calls.find(
      (call) => call[0] === "profiles-changed",
    )?.[1] as unknown as ((event: { payload: unknown }) => void) | undefined;
    expect(handler).toBeTruthy();
    await act(async () => {
      handler!({ payload: {} });
    });
    await waitFor(() =>
      expect(
        screen
          .getByRole("button", { name: "vpn.example.com" })
          .getAttribute("aria-current"),
      ).toBe("true"),
    );
    expect(screen.queryByText("大阪 01")).toBeNull();
  });

  /// 拉取在飞时用户切到了另一条：回来时不能拿「点刷新那一刻」的旧选中去压
  /// 后端真值（后端 active 此时已经是新那条）。拿旧值压回去会把选中弹回原来
  /// 那条，也重新制造前后端分家（P1-2 同一条路）。范围切换同理，它的 await 更长。
  it("刷新在飞时切到另一条配置，拉取完成不会把选中弹回去", async () => {
    const newer = {
      ...profile,
      id: "p2",
      name: "新的订阅",
      created_at: 1_763_100_000_000,
    };
    let active = "p1";
    let finishRefresh!: () => void;
    const detailFor = (id: string) => {
      const item = id === "p2" ? newer : profile;
      return {
        profile: item,
        source_label: item.source.host,
        nodes: [
          { tag: id === "p2" ? "大阪 01" : "东京 01", kind: "shadowsocks" },
        ],
        scope_supported: true,
      };
    };
    invokeMock.mockImplementation(
      async (command: string, args?: unknown) => {
        const id = (args as { id?: string } | undefined)?.id;
        switch (command) {
          case "profiles_list":
            return [newer, profile];
          case "profiles_active":
            return active;
          case "profile_select":
            active = id ?? active;
            return null;
          case "profile_detail":
            return detailFor(id ?? "p1");
          case "connection_status":
            return { state: "idle", uptime_seconds: null, selected_node: null };
          case "profile_refresh":
            return new Promise((resolve) => {
              finishRefresh = () => resolve(newer);
            });
          default:
            return null;
        }
      },
    );

    render(<App />);
    // 首屏跟后端 active 走：落在第二行（p1）。
    await screen.findByText("东京 01");

    // 刷新第一行（p2）：一次拉取要很久，先让它挂着。
    fireEvent.click(screen.getByRole("button", { name: "刷新 新的订阅" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("profile_refresh", { id: "p2" }),
    );

    // 拉取还在飞时切到第一行那条：界面与后端一起过去。
    fireEvent.click(screen.getByRole("button", { name: "新的订阅" }));
    await screen.findByText("大阪 01");

    // 拉取回来：选中仍是刚切过去的那条，不该被旧选中弹回去。
    await act(async () => {
      finishRefresh();
    });
    await waitFor(() =>
      expect(
        screen
          .getByRole("button", { name: "新的订阅" })
          .getAttribute("aria-current"),
      ).toBe("true"),
    );
    expect(screen.queryByText("东京 01")).toBeNull();
  });

  /// 导入后的收尾是「先让后端接受这次选中、再重读列表」。后端没接住时不能
  /// 整段中断：错误要说出来，列表与详情照旧重读，否则界面停在空态、连个错误都没有。
  it("导入后后端没接受选中：错误条出来，列表照旧重读", async () => {
    let imported = false;
    invokeMock.mockImplementation(async (command: string) => {
      switch (command) {
        case "profiles_list":
          return imported ? [profile] : [];
        case "profiles_active":
          return imported ? profile.id : null;
        case "profile_detail":
          return {
            profile,
            source_label: profile.source.host,
            nodes: [{ tag: "东京 01", kind: "shadowsocks" }],
            scope_supported: true,
          };
        case "profile_import_url":
          imported = true;
          return profile;
        case "profile_select":
          // 这次选中没写进后端。
          throw {
            code: "IPC_FAILED",
            message: "这次选中没写进后端",
            reason: "",
            hint: "",
          };
        case "connection_status":
          return { state: "idle", uptime_seconds: null, selected_node: null };
        default:
          return null;
      }
    });

    render(<App />);
    const emptyButton = (await screen.findByText("导入订阅")).closest("button");
    fireEvent.click(emptyButton!);
    fireEvent.change(screen.getByLabelText("订阅链接"), {
      target: { value: "https://veyl:mp_token@vpn.example.com/v1/mobile/profile" },
    });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));

    expect(await screen.findByText("这次选中没写进后端")).toBeTruthy();
    expect(
      await screen.findByRole("button", { name: "vpn.example.com" }),
    ).toBeTruthy();
  });

  /// 「编辑信息」改的是某一条的链接，不是「切到那一条」：收尾必须用无参 reload，
  /// 否则选中会从当前那条挪到被编辑的那条，而后端 active 没动——下一次
  /// profiles-changed 再按后端把它弹回去（P1-2 同一条路）。
  it("编辑非当前那条的信息，保存后选中不跟着挪过去", async () => {
    const newer = {
      ...profile,
      id: "p2",
      name: "新的订阅",
      created_at: 1_763_100_000_000,
    };
    let active = "p1";
    const detailFor = (id: string) => {
      const item = id === "p2" ? newer : profile;
      return {
        profile: item,
        source_label: item.source.host,
        nodes: [
          { tag: id === "p2" ? "大阪 01" : "东京 01", kind: "shadowsocks" },
        ],
        scope_supported: true,
      };
    };
    invokeMock.mockImplementation(
      async (command: string, args?: unknown) => {
        const id = (args as { id?: string } | undefined)?.id;
        switch (command) {
          case "profiles_list":
            // 第一行是 p2，选中的第二行是 p1。
            return [newer, profile];
          case "profiles_active":
            return active;
          case "profile_select":
            active = id ?? active;
            return null;
          case "profile_detail":
            return detailFor(id ?? "p1");
          case "connection_status":
            return { state: "idle", uptime_seconds: null, selected_node: null };
          case "profile_edit_url":
            return newer;
          default:
            return null;
        }
      },
    );

    render(<App />);
    // 首屏跟后端 active 走：落在第二行（p1）。
    await screen.findByText("东京 01");

    // 编辑第一行（p2，不是当前那条）的链接。
    fireEvent.click(
      screen.getByRole("button", { name: "更多操作 新的订阅" }),
    );
    fireEvent.click(screen.getByRole("menuitem", { name: "编辑信息" }));
    await screen.findByRole("dialog");
    fireEvent.change(screen.getByLabelText("订阅链接"), {
      target: {
        value: `https://veyl:mp_${"a".repeat(43)}@vpn.example.com/v1/mobile/profile`,
      },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("profile_edit_url", {
        id: "p2",
        url: `https://veyl:mp_${"a".repeat(43)}@vpn.example.com/v1/mobile/profile`,
      }),
    );
    // 选中仍在第二行，详情也没被换成被编辑那条的。
    expect(
      screen
        .getByRole("button", { name: "vpn.example.com" })
        .getAttribute("aria-current"),
    ).toBe("true");
    expect(screen.queryByText("大阪 01")).toBeNull();
  });
});
