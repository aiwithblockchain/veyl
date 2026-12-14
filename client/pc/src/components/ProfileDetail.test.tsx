import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import type {
  ConnectMode,
  ConnectionSnapshot,
  NodeDelay,
  ProfileDetail as ProfileDetailData,
  SyncState,
  TrafficScope,
} from "../api";
import { ProfileDetail } from "./ProfileDetail";

function detail(
  nodeCount = 2,
  scopeSupported = true,
  connectMode: ConnectMode = "tun",
  sync: { state: SyncState; error: string } | null = null,
): ProfileDetailData {
  return {
    profile: {
      id: "p1",
      name: "配置一",
      source: { kind: "subscription", host: "vpn.example.com" },
      node_count: nodeCount,
      last_synced_at: 1_763_000_000_000,
      sync_state: sync?.state ?? "ok",
      sync_error: sync?.error ?? null,
      created_at: 1_763_000_000_000,
      kernel_check: "passed",
      connect_mode: connectMode,
      traffic_scope: "smart",
    },
    source_label: "vpn.example.com",
    scope_supported: scopeSupported,
    nodes: nodeCount
      ? [
          { tag: "悉尼", kind: "shadowsocks" },
          { tag: "新加坡", kind: "shadowsocks" },
        ]
      : [],
  };
}

const idle: ConnectionSnapshot = { state: "idle", uptime_seconds: null };

const connected: ConnectionSnapshot = {
  state: "connected",
  config_id: "p1",
  pid: 42,
  since: "2026-11-27T00:00:00Z",
  node: "悉尼",
  uptime_seconds: 65,
};

function renderDetail(overrides: {
  connection?: ConnectionSnapshot | null;
  nodeCount?: number;
  scopeSupported?: boolean;
  connectMode?: ConnectMode;
  onConnect?: () => void;
  onDisconnect?: () => void;
  onSwitchNode?: (tag: string) => void;
  onSetScope?: (scope: TrafficScope) => void;
  onSetMode?: (mode: ConnectMode) => void;
  onTestNodes?: (silent?: boolean) => Promise<NodeDelay[]>;
  autoTested?: { current: Set<string> };
  sync?: { state: SyncState; error: string };
} = {}) {
  // 默认当成「已经自动测过」，免得多数的用例被自动测速干扰。
  const autoTested = overrides.autoTested ?? { current: new Set(["p1"]) };
  return render(
    <ProfileDetail
      detail={detail(
        overrides.nodeCount,
        overrides.scopeSupported ?? true,
        overrides.connectMode,
        overrides.sync ?? null,
      )}
      busy={false}
      connection={overrides.connection ?? idle}
      onConnect={overrides.onConnect ?? (() => {})}
      onDisconnect={overrides.onDisconnect ?? (() => {})}
      onSwitchNode={overrides.onSwitchNode ?? (() => {})}
      onSetScope={overrides.onSetScope ?? (() => {})}
      onSetMode={overrides.onSetMode ?? (() => {})}
      onTestNodes={overrides.onTestNodes ?? (async () => [])}
      autoTested={autoTested}
    />,
  );
}

describe("配置详情的连接入口", () => {
  it("未连接时给「连接」", () => {
    const onConnect = vi.fn();
    renderDetail({ onConnect });
    expect(screen.getByText("未连接")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "连接" }));
    expect(onConnect).toHaveBeenCalled();
  });

  it("已连接时给「断开 VPN」与计时器", () => {
    const onDisconnect = vi.fn();
    renderDetail({ connection: connected, onDisconnect });
    expect(screen.getByText("已连接")).toBeTruthy();
    expect(screen.getByText("01:05")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "断开 VPN" }));
    expect(onDisconnect).toHaveBeenCalled();
  });

  it("零节点时不能连接", () => {
    renderDetail({ nodeCount: 0 });
    const start = screen.getByRole("button", { name: "连接" }) as HTMLButtonElement;
    expect(start.disabled).toBe(true);
    expect(screen.getByText(/没有可用节点/)).toBeTruthy();
  });

  it("点节点行即切换", () => {
    const onSwitchNode = vi.fn();
    renderDetail({ connection: connected, onSwitchNode });
    fireEvent.click(screen.getByRole("button", { name: /新加坡/ }));
    expect(onSwitchNode).toHaveBeenCalledWith("新加坡");
  });

  it("失败时按三段式显示原因与动作", () => {
    renderDetail({
      connection: {
        state: "failed",
        code: "TUN_DENIED",
        message: "需要先允许后台项",
        reason: "系统还没有批准",
        hint: "到登录项里允许后再试。",
        uptime_seconds: null,
      },
    });
    const alert = screen.getByRole("alert");
    expect(alert.textContent).toContain("需要先允许后台项");
    expect(alert.textContent).toContain("系统还没有批准");
    expect(alert.textContent).toContain("到登录项里允许后再试。");
    expect(screen.getByRole("button", { name: "重新连接" })).toBeTruthy();
  });

  it("连接中用连接中的状态点，不是空闲色", () => {
    const { container } = renderDetail({
      connection: { state: "connecting", config_id: "p1", uptime_seconds: null },
    });
    expect(container.querySelector(".dot--connecting")).toBeTruthy();
    expect(container.querySelector(".dot--never")).toBeNull();
  });

  it("流量范围跟随配置并可选", () => {
    const onSetScope = vi.fn();
    renderDetail({ onSetScope });
    const chip = screen.getByRole("button", { name: "流量范围：智能" });
    fireEvent.click(chip);
    fireEvent.click(screen.getByRole("option", { name: "全局" }));
    expect(onSetScope).toHaveBeenCalledWith("global");
  });

  it("没有可切换的分流规则时不显示选项并说明", () => {
    renderDetail({ scopeSupported: false });
    expect(screen.queryByRole("button", { name: /流量范围/ })).toBeNull();
    expect(screen.getByText(/没有可切换的分流规则/)).toBeTruthy();
  });

  it("连接过程中不能再切流量范围", () => {
    renderDetail({
      connection: { state: "connecting", config_id: "p1", uptime_seconds: null },
    });
    const chip = screen.getByRole("button", {
      name: "流量范围：智能",
    }) as HTMLButtonElement;
    expect(chip.disabled).toBe(true);
  });

  it("接管方式可选，默认 Tun 模式", () => {
    const onSetMode = vi.fn();
    renderDetail({ onSetMode });
    fireEvent.click(screen.getByRole("button", { name: "接管方式：Tun 模式" }));
    fireEvent.click(screen.getByRole("option", { name: "Proxy 模式" }));
    expect(onSetMode).toHaveBeenCalledWith("system_proxy");
  });

  it("切到 Tun 模式先就地确认，确认后才交给后端", () => {
    const onSetMode = vi.fn();
    renderDetail({ connectMode: "system_proxy", onSetMode });
    fireEvent.click(
      screen.getByRole("button", { name: "接管方式：Proxy 模式" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));

    expect(
      screen.getByText("切到 Tun 模式？接管全部软件；首次使用需要系统授权。"),
    ).toBeTruthy();
    expect(onSetMode).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "继续" }));
    expect(onSetMode).toHaveBeenCalledWith("tun");
    expect(screen.queryByText(/切到 Tun 模式？/)).toBeNull();
  });

  it("确认条上取消不改模式", () => {
    const onSetMode = vi.fn();
    renderDetail({ connectMode: "system_proxy", onSetMode });
    fireEvent.click(
      screen.getByRole("button", { name: "接管方式：Proxy 模式" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    fireEvent.click(screen.getByRole("button", { name: "取消" }));

    expect(onSetMode).not.toHaveBeenCalled();
    expect(screen.queryByText(/切到 Tun 模式？/)).toBeNull();
  });

  it("已连接时切回 Proxy 也要确认，文案说会断开", () => {
    const onSetMode = vi.fn();
    renderDetail({ connection: connected, onSetMode });
    fireEvent.click(screen.getByRole("button", { name: "接管方式：Tun 模式" }));
    fireEvent.click(screen.getByRole("option", { name: "Proxy 模式" }));

    expect(
      screen.getByText("切回 Proxy 模式？会短暂断开当前连接。"),
    ).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "继续" }));
    expect(onSetMode).toHaveBeenCalledWith("system_proxy");
  });

  it("切换成功后给一条与主客户端一致的轻提示", async () => {
    const onSetMode = vi.fn(async () => true);
    renderDetail({ onSetMode });
    fireEvent.click(screen.getByRole("button", { name: "接管方式：Tun 模式" }));
    fireEvent.click(screen.getByRole("option", { name: "Proxy 模式" }));

    expect(await screen.findByText("已切到 Proxy 模式")).toBeTruthy();
  });

  it("过确认条切到 Tun 后同样给轻提示", async () => {
    const onSetMode = vi.fn(async () => true);
    renderDetail({ connectMode: "system_proxy", onSetMode });
    fireEvent.click(
      screen.getByRole("button", { name: "接管方式：Proxy 模式" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    fireEvent.click(screen.getByRole("button", { name: "继续" }));

    expect(await screen.findByText("已切到 Tun 模式")).toBeTruthy();
  });

  it("切换失败时不给轻提示，交给错误条", async () => {
    const onSetMode = vi.fn(async () => false);
    renderDetail({ onSetMode });
    fireEvent.click(screen.getByRole("button", { name: "接管方式：Tun 模式" }));
    fireEvent.click(screen.getByRole("option", { name: "Proxy 模式" }));

    await waitFor(() => expect(onSetMode).toHaveBeenCalled());
    expect(screen.queryByText(/已切到/)).toBeNull();
  });

  it("Proxy 模式连接后不显示本机代理地址", () => {
    renderDetail({
      connection: {
        state: "connected",
        config_id: "p1",
        pid: 42,
        node: null,
        uptime_seconds: 5,
        proxy_endpoint: "127.0.0.1:17890",
      },
    });
    // 后端还在这个字段里给地址，但界面上不摆出来。
    expect(screen.queryByText(/127\.0\.0\.1:17890/)).toBeNull();
  });

  it("连接过程中不能切接管方式", () => {
    renderDetail({
      connection: { state: "connecting", config_id: "p1", uptime_seconds: null },
    });
    const chip = screen.getByRole("button", {
      name: "接管方式：Tun 模式",
    }) as HTMLButtonElement;
    expect(chip.disabled).toBe(true);
  });

  it("测速把延迟、测不通与未测显示在行里", async () => {
    const onTestNodes = vi.fn(async () => [
      { tag: "悉尼", delay_ms: 42, error: null },
      { tag: "新加坡", delay_ms: null, error: "timeout" },
    ]);
    renderDetail({ connection: connected, onTestNodes });

    expect(screen.getAllByText("未测")).toHaveLength(2);

    fireEvent.click(screen.getByRole("button", { name: "测速" }));
    await waitFor(() => expect(screen.getByText("42 ms")).toBeTruthy());
    expect(screen.getByText("测不通")).toBeTruthy();
    expect(screen.queryByText("未测")).toBeNull();
    expect(onTestNodes).toHaveBeenCalled();
    // 有失败时测速入口变成「再试一次」。
    expect(screen.getByRole("button", { name: "测速" }).textContent).toBe(
      "再试一次",
    );
  });

  it("进入详情页自动测一次（静默），手点那次才弹错误条", async () => {
    const onTestNodes = vi.fn(async (_silent?: boolean) => [
      { tag: "悉尼", delay_ms: 20, error: null },
    ]);
    renderDetail({ onTestNodes, autoTested: { current: new Set() } });

    await waitFor(() => expect(onTestNodes).toHaveBeenCalledTimes(1));
    expect(onTestNodes.mock.calls[0][0]).toBe(true);

    // 同一配置不会再自动跑第二次；手动点的那次不走静默。
    fireEvent.click(screen.getByRole("button", { name: "测速" }));
    await waitFor(() => expect(onTestNodes).toHaveBeenCalledTimes(2));
    expect(onTestNodes.mock.calls[1][0]).toBe(false);
  });

  it("窗口不可见时不自动测速，露面后再测", async () => {
    const onTestNodes = vi.fn(async (_silent?: boolean) => []);
    const setVisibility = (value: "hidden" | "visible", notify = false) => {
      Object.defineProperty(document, "visibilityState", {
        configurable: true,
        get: () => value,
      });
      if (notify) document.dispatchEvent(new Event("visibilitychange"));
    };

    setVisibility("hidden");
    try {
      renderDetail({ onTestNodes, autoTested: { current: new Set() } });
      await Promise.resolve();
      expect(onTestNodes).not.toHaveBeenCalled();

      // 窗口露面：这时才自动测那一遍。
      setVisibility("visible", true);
      await waitFor(() => expect(onTestNodes).toHaveBeenCalledTimes(1));
      expect(onTestNodes.mock.calls[0][0]).toBe(true);
    } finally {
      setVisibility("visible");
    }
  });

  it("未连接也能测速", async () => {
    const onTestNodes = vi.fn(async () => [
      { tag: "悉尼", delay_ms: 30, error: null },
    ]);
    renderDetail({ onTestNodes });
    const button = screen.getByRole("button", {
      name: "测速",
    }) as HTMLButtonElement;
    expect(button.disabled).toBe(false);
    fireEvent.click(button);
    await waitFor(() => expect(onTestNodes).toHaveBeenCalled());
  });

  it("断开连接后保留上次的测速结果，不回退成未测", async () => {
    const onTestNodes = vi.fn(async () => [
      { tag: "悉尼", delay_ms: 42, error: null },
      { tag: "新加坡", delay_ms: 30, error: null },
    ]);
    const props = {
      detail: detail(),
      busy: false,
      onConnect: () => {},
      onDisconnect: () => {},
      onSwitchNode: () => {},
      onSetScope: () => {},
      onSetMode: () => {},
      onTestNodes,
      autoTested: { current: new Set(["p1"]) },
    };
    const { rerender } = render(
      <ProfileDetail {...props} connection={connected} />,
    );
    fireEvent.click(screen.getByRole("button", { name: "测速" }));
    await waitFor(() => expect(screen.getByText("42 ms")).toBeTruthy());

    // 断开：测速结果属于缓存，不该随连接状态消失（与主客户端一致）。
    rerender(<ProfileDetail {...props} connection={idle} />);
    expect(screen.getByText("42 ms")).toBeTruthy();
    expect(screen.getByText("30 ms")).toBeTruthy();
    expect(screen.queryByText("未测")).toBeNull();
  });

  it("换配置后清空上一次的测速结果", async () => {
    const onTestNodes = vi.fn(async () => [
      { tag: "悉尼", delay_ms: 42, error: null },
      { tag: "新加坡", delay_ms: 30, error: null },
    ]);
    const props = {
      detail: detail(),
      busy: false,
      onConnect: () => {},
      onDisconnect: () => {},
      onSwitchNode: () => {},
      onSetScope: () => {},
      onSetMode: () => {},
      onTestNodes,
      // 两个配置都当作已自动测过，免得换配置后自动测速把结果又填回来。
      autoTested: { current: new Set(["p1", "p2"]) },
    };
    const { rerender } = render(<ProfileDetail {...props} connection={idle} />);
    fireEvent.click(screen.getByRole("button", { name: "测速" }));
    await waitFor(() => expect(screen.getByText("42 ms")).toBeTruthy());

    // 换到另一套配置：上一次的读数不再属于它，整片回到未测。
    rerender(
      <ProfileDetail
        {...props}
        connection={idle}
        detail={{ ...detail(), profile: { ...detail().profile, id: "p2" } }}
      />,
    );
    expect(screen.getAllByText("未测")).toHaveLength(2);
  });
});

describe("订阅同步提示", () => {
  it("同步失败：说清是订阅没能更新，原因与下一步并成一行", () => {
    renderDetail({ sync: { state: "failed", error: "连不上订阅服务器" } });
    expect(screen.getByText("订阅没能更新")).toBeTruthy();
    expect(
      screen.getByText("连不上订阅服务器，点左栏那行的刷新再试一次。"),
    ).toBeTruthy();
  });

  /// 链接失效时刷新没有用，原因里自带「回主客户端重新复制」。
  it("链接失效：不给刷新建议", () => {
    renderDetail({
      sync: { state: "unauthorized", error: "链接已失效，回主客户端重新复制" },
    });
    expect(screen.getByText("订阅没能更新")).toBeTruthy();
    expect(screen.getByText("链接已失效，回主客户端重新复制")).toBeTruthy();
    expect(screen.queryByText(/点左栏那行的刷新再试一次/)).toBeNull();
  });

  it("同步正常：没有这条提示", () => {
    renderDetail();
    expect(screen.queryByText("订阅没能更新")).toBeNull();
  });
});
