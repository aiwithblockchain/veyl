/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import App from "./App";
import { emptyRuntimeView, getAgentBridge } from "./agent";
import { AGENT_EVENTS, CONTRACT_VERSION } from "./agent/protocol";
import type {
  AgentEvent,
  ConfigDetail,
  ConfigSummary,
  RuntimeSnapshot,
  RuntimeState,
} from "./agent/protocol";
import type { RuntimeStartResult } from "./agent/bridge";
import { rememberPlatform } from "./agent/platform";
import { t } from "./i18n";

const CONFIG_ID = "cfg_tun_1";

const DETAIL: ConfigDetail = {
  config_id: CONFIG_ID,
  name: "全部流量",
  connect_mode: "tun",
  routing_mode: "direct",
  node_count: 1,
  listen_port: null,
  is_active: true,
  current_node_id: "node_1",
  created_at: 0,
  updated_at: 0,
  last_used_at: null,
  nodes: [
    {
      node_id: "node_1",
      name: "东京 01",
      server: "203.0.113.1",
      port: 8388,
      method: "aes-128-gcm",
      protocol: "shadowsocks",
      source: "seed",
      created_at: 0,
    },
  ],
  dns: { mode: "auto", local: [], remote: [] },
  tun_excludes: [],
  layout: null,
  layout_revision: null,
};

const SUMMARY: ConfigSummary = {
  config_id: DETAIL.config_id,
  name: DETAIL.name,
  connect_mode: DETAIL.connect_mode,
  routing_mode: DETAIL.routing_mode,
  node_count: DETAIL.node_count,
  listen_port: DETAIL.listen_port,
  is_active: true,
  current_node_id: DETAIL.current_node_id,
  created_at: 0,
  updated_at: 0,
  last_used_at: null,
};

let appClock = Date.now() - 60_000;

function stateEvent(
  from: RuntimeState,
  to: RuntimeState,
  configId: string | null = CONFIG_ID,
): AgentEvent {
  appClock += 1000;
  const at = new Date(appClock).toISOString();
  return {
    name: AGENT_EVENTS.runtimeStateChanged,
    payload: {
      contract_version: CONTRACT_VERSION,
      from,
      to,
      event:
        to === "running"
          ? "process_ready"
          : to === "stopping"
            ? "stop_req"
            : "stopped",
      pid: null,
      upstream_version: null,
      reason: null,
      error: null,
      snapshot: {
        state: to,
        config_id:
          to === "running" || to === "degraded" ? configId : null,
        last_transition_at: at,
      } as RuntimeSnapshot,
      emitted_at: at,
    },
  };
}

/** runtime_start 的返回：默认按成功连上。 */
function startResult(
  configId: string | null = CONFIG_ID,
  state: RuntimeState = "running",
): RuntimeStartResult {
  return {
    state,
    config_id: state === "running" || state === "degraded" ? configId : null,
    last_transition_at: new Date(appClock).toISOString(),
  } as RuntimeStartResult;
}

function deferred<T>() {  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

function healthEvent(): AgentEvent {
  return {
    name: AGENT_EVENTS.runtimeHealthChanged,
    payload: {
      contract_version: CONTRACT_VERSION,
      health: emptyRuntimeView().health,
      emitted_at: "",
    },
  };
}

const bridge = getAgentBridge();
const modeDescriptor = Object.getOwnPropertyDescriptor(bridge, "mode");
const widthDescriptor = Object.getOwnPropertyDescriptor(window, "innerWidth");

beforeAll(async () => {
  // AI 是必需路径：先备好 Key，测试才能停在主界面。
  await bridge.saveDeepSeekKey("sk-" + "abcdefghijklmnopqrstuvwxyz0123");
});

afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.restoreAllMocks();
  if (modeDescriptor) Object.defineProperty(bridge, "mode", modeDescriptor);
  // 平台缓存按桥共享：用例切过 Windows 后要还原，否则后面的引导标题对不上。
  rememberPlatform(bridge, "macos");
  if (widthDescriptor) {
    Object.defineProperty(window, "innerWidth", widthDescriptor);
  } else {
    Object.defineProperty(window, "innerWidth", { value: 1024, configurable: true });
  }
});

function renderStartWithFailure(error: unknown) {
  Object.defineProperty(bridge, "mode", { value: "tauri", configurable: true });

  vi.spyOn(bridge, "configList").mockResolvedValue({
    configs: [SUMMARY],
    active_config_id: CONFIG_ID,
  });
  vi.spyOn(bridge, "configDetail").mockResolvedValue(DETAIL);
  vi.spyOn(bridge, "getRuntimeSnapshot").mockResolvedValue(null);
  vi.spyOn(bridge, "tunHelperInfo").mockResolvedValue({
    runningBuild: null,
    expectedBuild: "2026.11.1",
    stale: false,
    state: "not_running",
    needsAdminRestart: false,
    registration: "enabled",
  } as never);
  vi.spyOn(bridge, "runtimeStart").mockRejectedValue(error);
  vi.spyOn(bridge, "runtimeStop").mockResolvedValue(undefined);
  return render(<App />);
}


describe("TUN 启动成功后的界面状态", () => {
  it("runtimeStart 挂起时来了 failed 事件，成功后仍显示已连接", async () => {
    // 用真实分支（非 mock）跑 App；桥本身仍是 mock 实现。
    Object.defineProperty(bridge, "mode", { value: "tauri", configurable: true });
  
    const gate = deferred<unknown>();
    vi.spyOn(bridge, "configList").mockResolvedValue({
      configs: [SUMMARY],
      active_config_id: CONFIG_ID,
    });
    vi.spyOn(bridge, "configDetail").mockResolvedValue(DETAIL);
    vi.spyOn(bridge, "getRuntimeSnapshot").mockResolvedValue(null);
    vi.spyOn(bridge, "tunHelperInfo").mockResolvedValue({
      runningBuild: "2026.11.1",
      expectedBuild: "2026.11.1",
      stale: false,
      state: "running",
      needsAdminRestart: false,
      registration: "enabled",
    } as never);
    vi.spyOn(bridge, "runtimeStart").mockImplementation(() => gate.promise as unknown as Promise<RuntimeStartResult>);
    vi.spyOn(bridge, "runtimeStop").mockResolvedValue(undefined);

    const { container } = render(<App />);
    const start = await screen.findByRole("button", { name: "连接节点" });
    fireEvent.click(start);

    await waitFor(() => expect(bridge.runtimeStart).toHaveBeenCalledTimes(1));

    // 28 秒里后端先报了一个非 running 的状态：界面此时会变成失败。
    act(() => {
      (bridge as unknown as { emit(event: AgentEvent): void }).emit(
        stateEvent("starting", "failed"),
      );
    });
    await waitFor(() =>
      expect(container.querySelector(".state-word")?.textContent).toContain("连接失败"),
    );

    // runtimeStart 最终成功：必须回到已连接，而不是停在失败。
    await act(async () => {
      gate.resolve({});
    });

    await waitFor(() =>
      expect(container.querySelector(".state-line__label")?.textContent).toContain("已连接"),
    );
    expect(container.querySelector(".state-word")).toBeNull();
  }, 15_000);

  it("连接态的健康事件最多每 5 秒补拉一次快照", async () => {
    Object.defineProperty(bridge, "mode", { value: "tauri", configurable: true });

    // 渲染前就把时钟钉在 BASE：应用记录「上次拉快照」的时刻也落在这个点上。
    // 若以「连接完成后的 Date.now()」为基准，整套并发时连接流程与基准之间的真实
    // 耗时会把 BASE+4s 推过 5s 节流窗，用例随机器负载偶发红。
    const BASE = Date.now();
    const nowSpy = vi.spyOn(Date, "now").mockReturnValue(BASE);

    vi.spyOn(bridge, "configList").mockResolvedValue({
      configs: [SUMMARY],
      active_config_id: CONFIG_ID,
    });
    vi.spyOn(bridge, "configDetail").mockResolvedValue(DETAIL);
    const snapshots = vi.spyOn(bridge, "getRuntimeSnapshot").mockResolvedValue(null);
    vi.spyOn(bridge, "tunHelperInfo").mockResolvedValue({
      runningBuild: "2026.11.1",
      expectedBuild: "2026.11.1",
      stale: false,
      state: "running",
      needsAdminRestart: false,
      registration: "enabled",
    } as never);
    vi.spyOn(bridge, "runtimeStart").mockResolvedValue(startResult());

    const { container } = render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "连接节点" }));
    await waitFor(() =>
      expect(container.querySelector(".state-line__label")?.textContent).toContain("已连接"),
    );
    // 启停链路里的 refreshReal 可能晚一拍才读快照：等异步收尾再取基准，
    // 否则晚到的读会算进「4 秒内不该补拉」的计数里。
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20));
    });

    const before = snapshots.mock.calls.length;
    nowSpy.mockReturnValue(BASE + 4_000);
    act(() => {
      (bridge as unknown as { emit(event: AgentEvent): void }).emit(healthEvent());
    });
    await act(async () => {});
    expect(snapshots.mock.calls.length).toBe(before);

    nowSpy.mockReturnValue(BASE + 6_000);
    act(() => {
      (bridge as unknown as { emit(event: AgentEvent): void }).emit(healthEvent());
    });
    await act(async () => {});
    expect(snapshots.mock.calls.length).toBe(before + 1);
  }, 15_000);

  it("dev_unbundled 不弹引导，只说要换打包后的 App", async () => {
    const { container } = renderStartWithFailure({
      code: "PRECONDITION_FAILED",
      message:
        "当前是未打包的调试进程，系统不认这个后台助手；请用 bash scripts/dev/tun-dev.sh 启动打包后的 Veyl.app。代理模式与直连仍可用。",
      details: { reason: "dev_unbundled" },
    });
    fireEvent.click(await screen.findByRole("button", { name: "连接节点" }));

    await waitFor(() =>
      expect(container.querySelector(".app-toast")?.textContent).toContain("tun-dev.sh"),
    );
    expect(screen.queryByRole("dialog")).toBeNull();
  }, 15_000);

  it("helper_missing 不弹引导，原样显示后端的失败原因", async () => {
    const { container } = renderStartWithFailure({
      code: "PRECONDITION_FAILED",
      message: "安装后台助手失败",
      details: { reason: "helper_missing" },
    });
    fireEvent.click(await screen.findByRole("button", { name: "连接节点" }));

    await waitFor(() =>
      expect(container.querySelector(".app-toast")?.textContent).toContain("安装后台助手失败"),
    );
    expect(screen.queryByRole("dialog")).toBeNull();
  }, 15_000);

  it("tun_denied 也打开引导，不显示 toast", async () => {
    const { container } = renderStartWithFailure({
      code: "PRECONDITION_FAILED",
      message: "需要你在「系统设置 › 登录项与扩展」里允许 Veyl 的后台助手",
      details: { reason: "tun_denied" },
    });
    fireEvent.click(await screen.findByRole("button", { name: "连接节点" }));

    expect(await screen.findByRole("dialog", { name: "需要允许后台助手" })).toBeTruthy();
    expect(container.querySelector(".app-toast")).toBeNull();
  }, 15_000);

  it("helper_busy 不打开引导，只报提示", async () => {
    const { container } = renderStartWithFailure({
      code: "PRECONDITION_FAILED",
      retryable: true,
      message: "后台组件正在准备，请稍后再试",
      details: { reason: "helper_busy" },
    });
    fireEvent.click(await screen.findByRole("button", { name: "连接节点" }));

    await waitFor(() =>
      expect(container.querySelector(".app-toast")?.textContent).toContain("后台组件正在准备"),
    );
    expect(screen.queryByRole("dialog")).toBeNull();
  }, 15_000);

  it("helper_file_invalid 不打开引导，只报重装提示", async () => {
    const { container } = renderStartWithFailure({
      code: "PRECONDITION_FAILED",
      message: "后台组件文件不可用（验签未通过），请重新安装 Veyl。代理模式与直连仍可用。",
      details: { reason: "helper_file_invalid" },
    });
    fireEvent.click(await screen.findByRole("button", { name: "连接节点" }));

    await waitFor(() =>
      expect(container.querySelector(".app-toast")?.textContent).toContain("重新安装"),
    );
    expect(screen.queryByRole("dialog")).toBeNull();
  }, 15_000);

  it("helper_lease_unavailable 不打开引导，按 reason 给文案", async () => {
    const { container } = renderStartWithFailure({
      code: "PRECONDITION_FAILED",
      message: "无法建立后台组件会话租约，暂时不能接管全部流量。",
      details: { reason: "helper_lease_unavailable" },
    });
    fireEvent.click(await screen.findByRole("button", { name: "连接节点" }));

    await waitFor(() =>
      expect(container.querySelector(".app-toast")?.textContent).toContain(
        t("error.reason.helperLeaseUnavailable"),
      ),
    );
    // 旧后端术语不再出现在界面。
    expect(container.querySelector(".app-toast")?.textContent).not.toContain("租约");
    expect(screen.queryByRole("dialog")).toBeNull();
  }, 15_000);

  it("未知 reason 不打开引导", async () => {
    const { container } = renderStartWithFailure({
      code: "PRECONDITION_FAILED",
      message: "未来才有的原因",
      details: { reason: "future_unknown_reason" },
    });
    fireEvent.click(await screen.findByRole("button", { name: "连接节点" }));

    // 未登记的 reason 落到调用点兜底，原始诊断不进界面。
    await waitFor(() =>
      expect(container.querySelector(".app-toast")?.textContent).toContain("启动失败"),
    );
    expect(container.querySelector(".app-toast")?.textContent).not.toContain(
      "未来才有的原因",
    );
    expect(screen.queryByRole("dialog")).toBeNull();
  }, 15_000);
});

describe("切到 Tun 的后台助手拒止（后端判定）", () => {
  const PROXY_DETAIL: ConfigDetail = { ...DETAIL, connect_mode: "system_proxy" };
  const PROXY_SUMMARY: ConfigSummary = { ...SUMMARY, connect_mode: "system_proxy" };

  function prepare(registration: "enabled" | "not_registered" | "requires_approval" = "enabled") {
    Object.defineProperty(bridge, "mode", { value: "tauri", configurable: true });
    vi.spyOn(bridge, "configList").mockResolvedValue({
      configs: [PROXY_SUMMARY],
      active_config_id: CONFIG_ID,
    });
    vi.spyOn(bridge, "configDetail").mockResolvedValue(PROXY_DETAIL);
    vi.spyOn(bridge, "getRuntimeSnapshot").mockResolvedValue(null);
    vi.spyOn(bridge, "tunHelperInfo").mockResolvedValue({
      runningBuild: "2026.11.1",
      helperVersion: "2026.11.1",
      expectedBuild: "2026.11.1",
      stale: false,
      state: "not_running",
      needsAdminRestart: false,
      registration,
    } as never);
    return {
      setMode: vi.spyOn(bridge, "configSetMode").mockResolvedValue({
        connect_mode: "tun",
      } as never),
    };
  }

  /** 停连前拒止的真实响应：没有 restored，库也没改。 */
  function rejectSetMode(reason: string, readiness?: string) {
    return vi.spyOn(bridge, "configSetMode").mockRejectedValue({
      code: "PRECONDITION_FAILED",
      message: "",
      retryable: false,
      details: { reason, readiness, changed: false, connected: true },
    } as never);
  }

  async function openConnectionSection(): Promise<HTMLButtonElement> {
    fireEvent.click(await screen.findByRole("button", { name: t("activity.settings") }));
    fireEvent.click(
      await screen.findByRole("tab", { name: t("settings.tab.connection") }),
    );
    const tun = (await screen.findByRole("button", { name: t("stage.mode.tun") })) as HTMLButtonElement;
    await waitFor(() => expect(tun.disabled).toBe(false));
    return tun;
  }

  /** 舞台 chip 的切换路径：失败提示只在这一条链路上出现。 */
  async function switchFromStage() {
    fireEvent.click(
      await screen.findByRole("button", { name: "接管方式，当前 Proxy 模式" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    fireEvent.click(await screen.findByRole("button", { name: "继续" }));
  }

  it("直接调 config_set_mode，不再做前端预检", async () => {
    const { setMode } = prepare();
    const prepareSpy = vi.spyOn(bridge, "tunHelperPrepare");
    render(<App />);
    const tun = await openConnectionSection();

    fireEvent.click(tun);

    await waitFor(() =>
      expect(setMode).toHaveBeenCalledWith({ configId: CONFIG_ID, mode: "tun" }),
    );
    expect(prepareSpy).not.toHaveBeenCalled();
  });

  it("未注册时照常切换：不再被前端预检拦下", async () => {
    const { setMode } = prepare("not_registered");
    render(<App />);
    const tun = await openConnectionSection();

    fireEvent.click(tun);

    await waitFor(() =>
      expect(setMode).toHaveBeenCalledWith({ configId: CONFIG_ID, mode: "tun" }),
    );
    expect(screen.queryByRole("dialog", { name: t("helper.title") })).toBeNull();
  });

  it("configSetMode 被系统拒绝时弹引导，不显示红色失败", async () => {
    prepare();
    rememberPlatform(bridge, "macos");
    rejectSetMode("tun_denied");
    render(<App />);
    await switchFromStage();

    expect(
      await screen.findByRole("dialog", { name: t("helper.title") }),
    ).toBeTruthy();
    expect(screen.queryByText(/没能切换到/)).toBeNull();
  });

  it("configSetMode 返回 helper_requires_approval 时转引导", async () => {
    prepare();
    rememberPlatform(bridge, "macos");
    rejectSetMode("helper_requires_approval", "approval");
    render(<App />);
    await switchFromStage();

    expect(
      await screen.findByRole("dialog", { name: t("helper.title") }),
    ).toBeTruthy();
    expect(screen.queryByText(/没能切换到/)).toBeNull();
  });

  it("configSetMode 返回 helper_missing 且确在等批准时转引导", async () => {
    prepare();
    rememberPlatform(bridge, "macos");
    vi.spyOn(bridge, "tunHelperInfo").mockResolvedValue({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "not_running",
      needsAdminRestart: false,
      registration: "requires_approval",
    } as never);
    rejectSetMode("helper_missing");
    render(<App />);
    await switchFromStage();

    expect(
      await screen.findByRole("dialog", { name: t("helper.title") }),
    ).toBeTruthy();
  });

  it.each([
    [
      "helper_requires_reinstall",
      "reinstall",
      "后台组件文件校验失败，只能重新安装 Veyl。",
    ],
    [
      "helper_registration_failed",
      "unregistered",
      "后台组件没能注册，可能需要重新安装 Veyl。",
    ],
  ])("%s：chip 显示原因文案，不弹引导、不重试、不闪恢复中", async (reason, readiness, text) => {
    prepare();
    rememberPlatform(bridge, "macos");
    const setMode = rejectSetMode(reason, readiness);
    const start = vi.spyOn(bridge, "runtimeStart").mockResolvedValue(startResult());
    render(<App />);
    // 舞台 chip 路径不读实际模式，只在 restored===null 时优先播 message。
    await switchFromStage();

    expect(await screen.findByText(text)).toBeTruthy();
    expect(screen.queryByText(/没能切换到/)).toBeNull();
    expect(screen.queryByText("正在恢复…")).toBeNull();
    expect(screen.queryByRole("dialog", { name: t("helper.title") })).toBeNull();
    expect(setMode).toHaveBeenCalledTimes(1);
    expect(start).not.toHaveBeenCalled();
  });

  it("runtime_missing 切模式失败：具体原因算进 cause 并接在「已回到」后", async () => {
    prepare();
    rememberPlatform(bridge, "macos");
    vi.spyOn(bridge, "configSetMode").mockRejectedValue({
      code: "tun_start_failed",
      message: "",
      retryable: false,
      details: {
        reason: "tun_start_failed",
        wire_code: "runtime_missing",
        detail: { wire_code: "runtime_missing" },
        restored: true,
        connected: true,
      },
    } as never);
    const start = vi.spyOn(bridge, "runtimeStart").mockResolvedValue(startResult());
    render(<App />);
    await switchFromStage();

    expect(
      await screen.findByText(
        "没能切换到 Tun 模式，已回到 Proxy 模式。接管全部流量缺少可用的运行时组件。请确认 Veyl 已正确安装（macOS 需把 Veyl 拖进「应用程序」文件夹再从那里打开）；仍失败请重新下载安装 Veyl。",
      ),
    ).toBeTruthy();
    expect(start).not.toHaveBeenCalled();
  });

  it("configSetMode 被系统拒绝且连接已断开时：引导照弹，失败提示也在", async () => {
    prepare();
    rememberPlatform(bridge, "macos");
    vi.spyOn(bridge, "configSetMode").mockRejectedValue({
      code: "tun_denied",
      message: "",
      retryable: false,
      details: { reason: "tun_denied", restored: false, connected: false },
    });
    render(<App />);
    await switchFromStage();

    expect(
      await screen.findByRole("dialog", { name: t("helper.title") }),
    ).toBeTruthy();
    // 回滚也失败：不能把断线吞掉，舞台仍要显示「没能切换到 Tun，连接已断开」。
    expect(await screen.findByText(/没能切换到/)).toBeTruthy();
  });

  it("装好后台服务后按来源重试切换模式，而不是重连", async () => {
    prepare();
    // Windows 引导：主按钮是安装服务，装好后触发 onInstalled。
    rememberPlatform(bridge, "windows");
    vi.spyOn(bridge, "configSetMode")
      .mockRejectedValueOnce({
        code: "PRECONDITION_FAILED",
        message: "",
        retryable: false,
        details: {
          reason: "helper_requires_approval",
          readiness: "approval",
          changed: false,
          connected: true,
        },
      } as never)
      .mockResolvedValue({ connect_mode: "tun" } as never);
    const start = vi.spyOn(bridge, "runtimeStart").mockResolvedValue(startResult());
    vi.spyOn(bridge, "installTunService").mockResolvedValue({
      ok: true,
      installed: true,
      running: true,
      exitCode: 0,
    } as never);

    render(<App />);
    const tun = await openConnectionSection();
    fireEvent.click(tun);
    fireEvent.click(
      await screen.findByRole("button", { name: t("helper.win.install") }),
    );

    await waitFor(() =>
      expect(bridge.configSetMode).toHaveBeenCalledTimes(2),
    );
    expect(bridge.configSetMode).toHaveBeenLastCalledWith({
      configId: CONFIG_ID,
      mode: "tun",
    });
    expect(start).not.toHaveBeenCalled();
  });

  it("用户动作引导：readiness 就绪后自动重试一次并关闭", async () => {
    const { setMode } = prepare();
    rememberPlatform(bridge, "macos");
    setMode
      .mockRejectedValueOnce({
        code: "PRECONDITION_FAILED",
        message: "",
        retryable: false,
        details: {
          reason: "helper_requires_approval",
          readiness: "approval",
          changed: false,
          connected: true,
        },
      } as never)
      .mockResolvedValue({ connect_mode: "tun" } as never);
    const info = vi.spyOn(bridge, "tunHelperInfo").mockResolvedValue({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "not_running",
      needsAdminRestart: false,
      registration: "requires_approval",
      readiness: "approval",
    } as never);
    render(<App />);
    const tun = await openConnectionSection();
    fireEvent.click(tun);
    await screen.findByRole("dialog", { name: t("helper.title") });

    // 用户在系统设置里允许：下一次轮询看到 none 后自动继续。
    info.mockResolvedValue({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "not_running",
      needsAdminRestart: false,
      registration: "enabled",
      readiness: "none",
    } as never);

    await waitFor(() => expect(setMode).toHaveBeenCalledTimes(2), {
      timeout: 4000,
    });
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: t("helper.title") }),
      ).toBeNull(),
    );
  });

  it("macOS 打开系统设置后弹层仍在，就绪后自动继续", async () => {
    const { setMode } = prepare();
    rememberPlatform(bridge, "macos");
    const openSettings = vi
      .spyOn(bridge, "tunHelperOpenSettings")
      .mockResolvedValue(undefined);
    setMode
      .mockRejectedValueOnce({
        code: "PRECONDITION_FAILED",
        message: "",
        retryable: false,
        details: {
          reason: "helper_requires_approval",
          readiness: "approval",
          changed: false,
          connected: true,
        },
      } as never)
      .mockResolvedValue({ connect_mode: "tun" } as never);
    const info = vi.spyOn(bridge, "tunHelperInfo").mockResolvedValue({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "not_running",
      needsAdminRestart: false,
      registration: "requires_approval",
      readiness: "approval",
    } as never);
    render(<App />);
    const tun = await openConnectionSection();
    fireEvent.click(tun);
    await screen.findByRole("dialog", { name: t("helper.title") });

    fireEvent.click(screen.getByRole("button", { name: "打开系统设置" }));
    await waitFor(() => expect(openSettings).toHaveBeenCalledTimes(1));
    // 不关闭：用户允许后由轮询自动继续。
    expect(
      screen.getByRole("dialog", { name: t("helper.title") }),
    ).toBeTruthy();

    info.mockResolvedValue({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "not_running",
      needsAdminRestart: false,
      registration: "enabled",
      readiness: "none",
    } as never);

    await waitFor(() => expect(setMode).toHaveBeenCalledTimes(2), {
      timeout: 4000,
    });
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: t("helper.title") }),
      ).toBeNull(),
    );
  });

  it("Windows：安装成功后再报就绪也只自动重试一次，且仍走切模式", async () => {
    const { setMode } = prepare();
    rememberPlatform(bridge, "windows");
    setMode
      .mockRejectedValueOnce({
        code: "PRECONDITION_FAILED",
        message: "",
        retryable: false,
        details: {
          reason: "helper_requires_approval",
          readiness: "approval",
          changed: false,
          connected: true,
        },
      } as never)
      .mockResolvedValue({ connect_mode: "tun" } as never);
    const info = vi.spyOn(bridge, "tunHelperInfo").mockResolvedValue({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "not_running",
      needsAdminRestart: false,
      registration: "requires_approval",
      readiness: "approval",
    } as never);
    const start = vi.spyOn(bridge, "runtimeStart").mockResolvedValue(startResult());
    vi.spyOn(bridge, "installTunService").mockResolvedValue({
      ok: true,
      installed: true,
      running: true,
      exitCode: 0,
    } as never);

    render(<App />);
    const tun = await openConnectionSection();
    fireEvent.click(tun);
    await screen.findByRole("dialog", { name: t("helper.win.title") });

    fireEvent.click(screen.getByRole("button", { name: t("helper.win.install") }));
    await waitFor(() => expect(setMode).toHaveBeenCalledTimes(2), {
      timeout: 4000,
    });

    // 弹层已关；轮询即使再报就绪也不能触发第二次动作。
    info.mockResolvedValue({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "running",
      needsAdminRestart: false,
      registration: "enabled",
      readiness: "none",
    } as never);
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 1200));
    });

    expect(setMode).toHaveBeenCalledTimes(2);
    expect(setMode).toHaveBeenLastCalledWith({ configId: CONFIG_ID, mode: "tun" });
    expect(start).not.toHaveBeenCalled();
  }, 20_000);

  it("自动重试过一次后，新的引导仍会获得一次自动重试", async () => {
    const { setMode } = prepare();
    rememberPlatform(bridge, "macos");
    const approvalError = {
      code: "PRECONDITION_FAILED",
      message: "",
      retryable: false,
      details: {
        reason: "helper_requires_approval",
        readiness: "approval",
        changed: false,
        connected: true,
      },
    };
    setMode
      .mockRejectedValueOnce(approvalError as never)
      .mockResolvedValueOnce({ connect_mode: "tun" } as never)
      .mockRejectedValueOnce(approvalError as never)
      .mockResolvedValue({ connect_mode: "tun" } as never);
    const info = vi.spyOn(bridge, "tunHelperInfo").mockResolvedValue({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "not_running",
      needsAdminRestart: false,
      registration: "requires_approval",
      readiness: "approval",
    } as never);

    render(<App />);
    const tun1 = await openConnectionSection();
    fireEvent.click(tun1);
    await screen.findByRole("dialog", { name: t("helper.title") });

    info.mockResolvedValue({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "running",
      needsAdminRestart: false,
      registration: "enabled",
      readiness: "none",
    } as never);
    await waitFor(() => expect(setMode).toHaveBeenCalledTimes(2), {
      timeout: 4000,
    });
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: t("helper.title") }),
      ).toBeNull(),
    );

    // 再一次被拒：新引导重新获得一次自动重试机会。
    const tun2 = (await screen.findByRole("button", {
      name: t("stage.mode.tun"),
    })) as HTMLButtonElement;
    await waitFor(() => expect(tun2.disabled).toBe(false));
    fireEvent.click(tun2);
    await screen.findByRole("dialog", { name: t("helper.title") });
    await waitFor(() => expect(setMode).toHaveBeenCalledTimes(4), {
      timeout: 4000,
    });
  }, 20_000);

  it("connect 来源：readiness 就绪后自动重试一次连接", async () => {
    Object.defineProperty(bridge, "mode", { value: "tauri", configurable: true });
    vi.spyOn(bridge, "configList").mockResolvedValue({
      configs: [SUMMARY],
      active_config_id: CONFIG_ID,
    });
    vi.spyOn(bridge, "configDetail").mockResolvedValue(DETAIL);
    vi.spyOn(bridge, "getRuntimeSnapshot").mockResolvedValue(null);
    const info = vi.spyOn(bridge, "tunHelperInfo").mockResolvedValue({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "not_running",
      needsAdminRestart: false,
      registration: "requires_approval",
      readiness: "approval",
    } as never);
    const start = vi
      .spyOn(bridge, "runtimeStart")
      .mockRejectedValueOnce({
        code: "PRECONDITION_FAILED",
        message: "",
        retryable: false,
        details: { reason: "tun_denied", restored: true, connected: false },
      } as never)
      .mockResolvedValue(startResult());
    vi.spyOn(bridge, "runtimeStop").mockResolvedValue(undefined);

    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "连接节点" }));
    await screen.findByRole("dialog", { name: t("helper.title") });

    info.mockResolvedValue({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "running",
      needsAdminRestart: false,
      registration: "enabled",
      readiness: "none",
    } as never);

    await waitFor(() => expect(start).toHaveBeenCalledTimes(2), { timeout: 4000 });
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: t("helper.title") }),
      ).toBeNull(),
    );
  }, 20_000);

  it("Windows：服务过期（哈希钉住失配）时连接直接进「更新并连接」，不发起 runtimeStart", async () => {
    Object.defineProperty(bridge, "mode", { value: "tauri", configurable: true });
    rememberPlatform(bridge, "windows");
    vi.spyOn(bridge, "configList").mockResolvedValue({
      configs: [SUMMARY],
      active_config_id: CONFIG_ID,
    });
    vi.spyOn(bridge, "configDetail").mockResolvedValue(DETAIL);
    vi.spyOn(bridge, "getRuntimeSnapshot").mockResolvedValue(null);
    const info = vi.spyOn(bridge, "tunHelperInfo").mockResolvedValue({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: true,
      state: "stale",
      needsAdminRestart: false,
      registration: "unsupported",
      readiness: "update",
    } as never);
    const start = vi
      .spyOn(bridge, "runtimeStart")
      .mockResolvedValue(startResult());
    const install = vi.spyOn(bridge, "installTunService").mockResolvedValue({
      ok: true,
      installed: true,
      running: true,
      exitCode: 0,
    } as never);

    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "连接节点" }));

    // 不再拿旧服务去连：直接弹既有的更新引导，文案/按钮是「更新并连接」。
    expect(
      await screen.findByRole("dialog", { name: t("helper.win.updateTitle") }),
    ).toBeTruthy();
    expect(start).not.toHaveBeenCalled();

    // 用户点一次（只这一次 UAC）：更新完成后自动继续连接。
    info.mockResolvedValue({
      runningBuild: "2026.11.1",
      helperVersion: "2026.11.1",
      expectedBuild: "2026.11.1",
      stale: false,
      state: "running",
      needsAdminRestart: false,
      registration: "unsupported",
      readiness: "none",
    } as never);
    fireEvent.click(
      screen.getByRole("button", { name: t("helper.win.updateAndConnect") }),
    );
    await waitFor(() => expect(install).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(start).toHaveBeenCalledTimes(1), {
      timeout: 4000,
    });
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: t("helper.win.updateTitle") }),
      ).toBeNull(),
    );
  }, 20_000);

  it("自动重试切模式再失败：显示错误提示，不再重开引导", async () => {
    const { setMode } = prepare();
    rememberPlatform(bridge, "macos");
    setMode.mockRejectedValue({
      code: "PRECONDITION_FAILED",
      message: "",
      retryable: false,
      details: {
        reason: "helper_requires_approval",
        readiness: "approval",
        changed: false,
        connected: true,
      },
    } as never);
    const info = vi.spyOn(bridge, "tunHelperInfo").mockResolvedValue({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "not_running",
      needsAdminRestart: false,
      registration: "requires_approval",
      readiness: "approval",
    } as never);
    render(<App />);
    const tun = await openConnectionSection();
    fireEvent.click(tun);
    await screen.findByRole("dialog", { name: t("helper.title") });

    info.mockResolvedValue({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "not_running",
      needsAdminRestart: false,
      registration: "requires_approval",
      readiness: "none",
    } as never);

    await waitFor(() => expect(setMode).toHaveBeenCalledTimes(2), {
      timeout: 4000,
    });
    // 重试没有调用方展示结果：错误必须由共享重试用 appNotice 报出来。
    expect(
      await screen.findByText("没能切换接管方式，稍后再试。"),
    ).toBeTruthy();
    expect(screen.queryByRole("dialog", { name: t("helper.title") })).toBeNull();
  }, 20_000);

  /** 启动用保存为 Tun 的配置：即使注册态是等批准也不再预查。 */
  function prepareStartup(registration: "not_registered" | "requires_approval") {
    Object.defineProperty(bridge, "mode", { value: "tauri", configurable: true });
    vi.spyOn(bridge, "configList").mockResolvedValue({
      configs: [SUMMARY],
      active_config_id: CONFIG_ID,
    });
    vi.spyOn(bridge, "configDetail").mockResolvedValue(DETAIL);
    vi.spyOn(bridge, "getRuntimeSnapshot").mockResolvedValue(null);
    return vi.spyOn(bridge, "tunHelperInfo").mockResolvedValue({
      runningBuild: "2026.11.1",
      helperVersion: "2026.11.1",
      expectedBuild: "2026.11.1",
      stale: false,
      state: "not_running",
      needsAdminRestart: false,
      registration,
    } as never);
  }

  it("启动不再预查：保存为 Tun 且等批准也不弹引导", async () => {
    prepareStartup("requires_approval");
    render(<App />);
    await screen.findByRole("button", { name: "连接节点" });
    // 启动是异步收尾：再让出一拍，确认没有迟到的弹层。
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    expect(screen.queryByRole("dialog", { name: t("helper.title") })).toBeNull();
  });
});

describe("AI 工具发起的后台助手引导", () => {
  function requestedEvent(
    id: string,
    source: "connect" | "mode" = "mode",
  ): AgentEvent {
    return {
      name: AGENT_EVENTS.helperGuideRequested,
      payload: {
        contract_version: CONTRACT_VERSION,
        request_id: id,
        source,
        emitted_at: new Date().toISOString(),
      },
    };
  }

  function settledEvent(
    id: string,
    outcome: "approved" | "cancelled" | "timeout" = "approved",
  ): AgentEvent {
    return {
      name: AGENT_EVENTS.helperGuideSettled,
      payload: {
        contract_version: CONTRACT_VERSION,
        request_id: id,
        outcome,
        emitted_at: new Date().toISOString(),
      },
    };
  }

  function emitEvent(event: AgentEvent) {
    act(() => {
      (bridge as unknown as { emit(event: AgentEvent): void }).emit(event);
    });
  }

  function renderForGuide(platform: "macos" | "windows" = "macos") {
    Object.defineProperty(bridge, "mode", { value: "tauri", configurable: true });
    rememberPlatform(bridge, platform);
    vi.spyOn(bridge, "configList").mockResolvedValue({
      configs: [SUMMARY],
      active_config_id: CONFIG_ID,
    });
    vi.spyOn(bridge, "configDetail").mockResolvedValue(DETAIL);
    vi.spyOn(bridge, "getRuntimeSnapshot").mockResolvedValue(null);
    const cancel = vi
      .spyOn(bridge, "helperGuideCancel")
      .mockResolvedValue(undefined);
    const setMode = vi.spyOn(bridge, "configSetMode").mockResolvedValue({} as never);
    const start = vi
      .spyOn(bridge, "runtimeStart")
      .mockResolvedValue(startResult());
    const install = vi.spyOn(bridge, "installTunService").mockResolvedValue({
      ok: true,
      installed: true,
      running: true,
      exitCode: 0,
    });
    vi.spyOn(bridge, "tunHelperOpenSettings").mockResolvedValue(undefined);
    render(<App />);
    return { cancel, setMode, start, install };
  }

  it("requested 打开引导；工具来源正文说「允许后会自动继续」", async () => {
    renderForGuide();
    await waitFor(() => expect(bridge.configList).toHaveBeenCalled());

    emitEvent(requestedEvent("guide_mode", "mode"));
    const dialog = await screen.findByRole("dialog", {
      name: "需要允许后台助手",
    });
    expect(within(dialog).getByText(/允许后会自动继续/)).toBeTruthy();
    expect(within(dialog).queryByText(/再点一次/)).toBeNull();
  }, 15_000);

  it("工具来源：弹层打开期间不轮询、不自动重试", async () => {
    const { setMode, start } = renderForGuide();
    vi.spyOn(bridge, "tunHelperInfo").mockResolvedValue({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "not_running",
      needsAdminRestart: false,
      registration: "enabled",
      readiness: "none",
    } as never);
    await waitFor(() => expect(bridge.configList).toHaveBeenCalled());

    emitEvent(requestedEvent("guide_poll", "mode"));
    await screen.findByRole("dialog", { name: "需要允许后台助手" });
    // 足够跨过两轮轮询：工具来源仍只等 settled。
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 1200));
    });

    expect(setMode).not.toHaveBeenCalled();
    expect(start).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog", { name: "需要允许后台助手" })).toBeTruthy();
  }, 15_000);

  it("关闭工具来源的引导：只调 helper_guide_cancel，不重试切换或连接", async () => {
    const { cancel, setMode, start } = renderForGuide();
    await waitFor(() => expect(bridge.configList).toHaveBeenCalled());

    emitEvent(requestedEvent("guide_close", "mode"));
    await screen.findByRole("dialog", { name: "需要允许后台助手" });
    fireEvent.click(screen.getByRole("button", { name: "取消" }));

    await waitFor(() => expect(cancel).toHaveBeenCalledWith("guide_close"));
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "需要允许后台助手" }),
      ).toBeNull(),
    );
    expect(setMode).not.toHaveBeenCalled();
    expect(start).not.toHaveBeenCalled();
  }, 15_000);

  it("settled(approved) 自动关闭，且不发取消", async () => {
    const { cancel } = renderForGuide();
    await waitFor(() => expect(bridge.configList).toHaveBeenCalled());

    emitEvent(requestedEvent("guide_ok", "connect"));
    await screen.findByRole("dialog", { name: "需要允许后台助手" });
    emitEvent(settledEvent("guide_ok", "approved"));

    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "需要允许后台助手" }),
      ).toBeNull(),
    );
    expect(cancel).not.toHaveBeenCalled();
  }, 15_000);

  it("settled 的 request_id 对不上时不关弹层", async () => {
    renderForGuide();
    await waitFor(() => expect(bridge.configList).toHaveBeenCalled());

    emitEvent(requestedEvent("guide_current", "mode"));
    await screen.findByRole("dialog", { name: "需要允许后台助手" });
    emitEvent(settledEvent("guide_other", "approved"));

    expect(screen.getByRole("dialog", { name: "需要允许后台助手" })).toBeTruthy();
  }, 15_000);

  it("别处请求结束不影响当前工具引导", async () => {
    const { cancel } = renderForGuide();
    await waitFor(() => expect(bridge.configList).toHaveBeenCalled());

    emitEvent(requestedEvent("guide_keep", "mode"));
    await screen.findByRole("dialog", { name: "需要允许后台助手" });
    // request_end 按会话计，等待归属全局：别的请求结束不能关掉这次引导。
    emitEvent({
      name: AGENT_EVENTS.requestEnd,
      payload: {
        contract_version: CONTRACT_VERSION,
        request_id: "req_other",
        assistant_message_id: "asst_other",
        result: "success",
        final_text: null,
        error: null,
        usage: null,
        duration_ms: 10,
        emitted_at: new Date().toISOString(),
      },
    });

    expect(screen.getByRole("dialog", { name: "需要允许后台助手" })).toBeTruthy();
    expect(cancel).not.toHaveBeenCalled();
  }, 15_000);

  it("settled(cancelled) 关闭引导，但不再发一次取消", async () => {
    const { cancel } = renderForGuide();
    await waitFor(() => expect(bridge.configList).toHaveBeenCalled());

    emitEvent(requestedEvent("guide_cancelled", "mode"));
    await screen.findByRole("dialog", { name: "需要允许后台助手" });
    emitEvent(settledEvent("guide_cancelled", "cancelled"));

    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "需要允许后台助手" }),
      ).toBeNull(),
    );
    expect(cancel).not.toHaveBeenCalled();
  }, 15_000);

  it("macOS 交接后不取消等待，settled(approved) 静默收尾", async () => {
    const { cancel } = renderForGuide();
    await waitFor(() => expect(bridge.configList).toHaveBeenCalled());

    emitEvent(requestedEvent("guide_handoff", "mode"));
    await screen.findByRole("dialog", { name: "需要允许后台助手" });
    fireEvent.click(screen.getByRole("button", { name: "打开系统设置" }));

    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "需要允许后台助手" }),
      ).toBeNull(),
    );
    // 工具还在等：交接只收弹层，不能取消。
    expect(cancel).not.toHaveBeenCalled();

    emitEvent(settledEvent("guide_handoff", "approved"));
    expect(
      screen.queryByRole("dialog", { name: "需要允许后台助手" }),
    ).toBeNull();
    expect(cancel).not.toHaveBeenCalled();
  }, 15_000);

  it("Windows 工具来源：装好后只关弹层，不重试连接、不发取消", async () => {
    const { cancel, setMode, start, install } = renderForGuide("windows");
    await waitFor(() => expect(bridge.configList).toHaveBeenCalled());

    emitEvent(requestedEvent("guide_win", "connect"));
    await screen.findByRole("dialog", { name: "需要管理员授权" });
    fireEvent.click(screen.getByRole("button", { name: "以管理员身份安装" }));

    await waitFor(() => expect(install).toHaveBeenCalledTimes(1));
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "需要管理员授权" }),
      ).toBeNull(),
    );
    expect(setMode).not.toHaveBeenCalled();
    expect(start).not.toHaveBeenCalled();
    expect(cancel).not.toHaveBeenCalled();
  }, 15_000);
});
