import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import type {
  ConnectMode,
  ConnectionSnapshot,
  NodeDelay,
  ProfileDetail as ProfileDetailData,
  Traffic,
  TrafficScope,
} from "../api";
import { ProfileDetail } from "./ProfileDetail";

function detail(nodeCount = 2, scopeSupported = true): ProfileDetailData {
  return {
    profile: {
      id: "p1",
      name: "配置一",
      source: { kind: "subscription", host: "vpn.example.com" },
      node_count: nodeCount,
      last_synced_at: 1_763_000_000_000,
      sync_state: "ok",
      sync_error: null,
      created_at: 1_763_000_000_000,
      kernel_check: "passed",
      connect_mode: "tun",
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
  traffic?: Traffic | null;
  onConnect?: () => void;
  onDisconnect?: () => void;
  onSwitchNode?: (tag: string) => void;
  onShowLogs?: () => void;
  onSetScope?: (scope: TrafficScope) => void;
  onSetMode?: (mode: ConnectMode) => void;
  onTestNodes?: () => Promise<NodeDelay[]>;
} = {}) {
  return render(
    <ProfileDetail
      detail={detail(overrides.nodeCount, overrides.scopeSupported ?? true)}
      busy={false}
      connection={overrides.connection ?? idle}
      traffic={overrides.traffic ?? null}
      onRefresh={() => {}}
      onRename={() => {}}
      onDelete={() => {}}
      onConnect={overrides.onConnect ?? (() => {})}
      onDisconnect={overrides.onDisconnect ?? (() => {})}
      onSwitchNode={overrides.onSwitchNode ?? (() => {})}
      onShowLogs={overrides.onShowLogs ?? (() => {})}
      onSetScope={overrides.onSetScope ?? (() => {})}
      onSetMode={overrides.onSetMode ?? (() => {})}
      onTestNodes={overrides.onTestNodes ?? (async () => [])}
    />,
  );
}

describe("配置详情的连接入口", () => {
  it("未连接时给「启动 VPN」", () => {
    const onConnect = vi.fn();
    renderDetail({ onConnect });
    expect(screen.getByText("未连接")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "启动 VPN" }));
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

  it("零节点时不能启动", () => {
    renderDetail({ nodeCount: 0 });
    const start = screen.getByRole("button", { name: "启动 VPN" }) as HTMLButtonElement;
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

  it("失败时能直达日志", () => {
    const onShowLogs = vi.fn();
    renderDetail({
      connection: {
        state: "failed",
        code: "TUN_EXITED",
        message: "隧道退出了",
        reason: "",
        hint: "",
        uptime_seconds: null,
      },
      onShowLogs,
    });
    fireEvent.click(screen.getByRole("button", { name: "查看日志" }));
    expect(onShowLogs).toHaveBeenCalled();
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

  it("Proxy 模式连接后显示本机代理地址", () => {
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
    expect(screen.getByText(/127\.0\.0\.1:17890/)).toBeTruthy();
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

  it("已连接时显示实时速率", () => {
    renderDetail({
      connection: connected,
      traffic: { up: 1536, down: 3 * 1024 * 1024, up_total: 100, down_total: 200 },
    });
    const readout = screen.getByLabelText("实时速度");
    expect(readout.textContent).toContain("↑ 1.5 KB/s");
    expect(readout.textContent).toContain("↓ 3.0 MB/s");
  });

  it("测速把每个节点的延迟显示在行里", async () => {
    const onTestNodes = vi.fn(async () => [
      { tag: "悉尼", delay_ms: 42, error: null },
      { tag: "新加坡", delay_ms: null, error: "timeout" },
    ]);
    renderDetail({ connection: connected, onTestNodes });

    fireEvent.click(screen.getByRole("button", { name: "测速" }));
    await waitFor(() => expect(screen.getByText("42 ms")).toBeTruthy());
    expect(screen.getByText("失败")).toBeTruthy();
    expect(onTestNodes).toHaveBeenCalled();
  });

  it("未连接时不能测速", () => {
    renderDetail();
    const button = screen.getByRole("button", {
      name: "测速",
    }) as HTMLButtonElement;
    expect(button.disabled).toBe(true);
  });
});
