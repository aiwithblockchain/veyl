/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentBridge, TunHelperInfo, TunHelperState } from "../agent/bridge";
import { TunHelperRow, useTunHelper } from "./TunHelper";
import { setLanguage } from "../i18n";

afterEach(() => {
  cleanup();
  setLanguage("zh");
});

function helperInfo(state: TunHelperState, extra: Partial<TunHelperInfo> = {}): TunHelperInfo {
  return {
    runningBuild: state === "running" ? "2026.11.1" : null,
    helperVersion: state === "running" ? "2026.11.1" : null,
    expectedBuild: "2026.11.1",
    stale: state === "stale",
    state,
    needsAdminRestart: false,
    registration: "enabled",
    ...extra,
  };
}

function harness(
  info: TunHelperInfo,
  {
    active = false,
    overrides = {},
  }: {
    active?: boolean;
    overrides?: Partial<Record<keyof AgentBridge, unknown>>;
  } = {},
) {
  const bridge = {
    mode: "mock",
    tunHelperInfo: vi.fn(async () => info),
    tunHelperRestart: vi.fn(async () => ({
      ok: true,
      restarted: true,
      needsAdminRestart: false,
    })),
    tunHelperOpenSettings: vi.fn(async () => undefined),
    ...overrides,
  } as unknown as AgentBridge;

  function Harness() {
    const controller = useTunHelper({ bridge, enabled: true });
    return <TunHelperRow controller={controller} activeConnection={active} />;
  }

  render(<Harness />);
  return { bridge };
}

describe("TunHelperRow：英文界面", () => {
  it("标签与状态取 en 字典", async () => {
    setLanguage("en");
    harness(helperInfo("running"));
    expect(await screen.findByText("Update background helper")).toBeTruthy();
    expect(await screen.findByText("Up to date (2026.11.1)")).toBeTruthy();
  });
});

describe("TunHelperRow", () => {
  it("已是最新时只报状态，不给任何操作", async () => {
    harness(helperInfo("running"));
    expect(await screen.findByText("已是最新（2026.11.1）")).toBeTruthy();
    expect(screen.getByText("接管全部流量时要用的系统服务。")).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("没有版本号时不显示括号", async () => {
    harness(helperInfo("running", { helperVersion: null }));
    expect(await screen.findByText("已是最新")).toBeTruthy();
  });

  it("空闲退出时说明下次连接会启动，并给系统设置入口", async () => {
    harness(helperInfo("not_running"));
    expect(await screen.findByText("现在没有运行，连接时会自动启动。")).toBeTruthy();
    expect(screen.getByRole("button", { name: "打开系统设置" })).toBeTruthy();
  });

  it("有更新时说明下次连接自动完成，不给跳转入口", async () => {
    harness(helperInfo("stale"));
    expect(await screen.findByText("有更新，下次连接时自动完成。")).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("有更新且正在连接时说明断开后完成", async () => {
    harness(helperInfo("stale"), { active: true });
    expect(await screen.findByText("有更新，断开后自动完成。")).toBeTruthy();
  });

  it("打开系统设置按钮调用后端引导命令", async () => {
    const { bridge } = harness(helperInfo("not_running"));
    fireEvent.click(await screen.findByRole("button", { name: "打开系统设置" }));
    await waitFor(() => expect(bridge.tunHelperOpenSettings).toHaveBeenCalledTimes(1));
  });

  it("启动失败压成一行", async () => {
    harness(helperInfo("start_failed"));
    expect(
      await screen.findByText("没有启动成功，连接「全部流量」时会再试一次。"),
    ).toBeTruthy();
    expect(screen.getByRole("button", { name: "打开系统设置" })).toBeTruthy();
  });

  it("文件校验失败只给重装建议，不提授权", async () => {
    harness(helperInfo("file_invalid", { needsAdminRestart: true }));
    expect(await screen.findByText("文件校验失败，重新安装 Veyl 可以修复。")).toBeTruthy();
    expect(screen.queryByText(/会请求一次系统授权/)).toBeNull();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("等批准时状态写「等你批准」，并给系统设置入口", async () => {
    harness(helperInfo("not_running", { registration: "requires_approval" }));
    expect(
      await screen.findByText("等你在系统设置里允许后台助手。"),
    ).toBeTruthy();
    // 不能显示成「未运行」：用户会以为只是没启动。
    expect(screen.queryByText("现在没有运行，连接时会自动启动。")).toBeNull();
    expect(screen.getByRole("button", { name: "打开系统设置" })).toBeTruthy();
  });

  it("文件校验失败时即使注册在等批准，也只给重装建议", async () => {
    harness(helperInfo("file_invalid", { registration: "requires_approval" }));
    expect(await screen.findByText("文件校验失败，重新安装 Veyl 可以修复。")).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("文件校验失败不算 helper 在等批准，代理看门狗提示仍然显示", async () => {
    harness(
      helperInfo("file_invalid", {
        registration: "requires_approval",
        proxyGuardRegistration: "requires_approval",
      }),
    );
    expect(await screen.findByText("文件校验失败，重新安装 Veyl 可以修复。")).toBeTruthy();
    expect(screen.getByText("代理崩溃恢复待批准。")).toBeTruthy();
  });

  it("代理崩溃恢复待批准时单独提示，并给系统设置入口", async () => {
    harness(helperInfo("running", { proxyGuardRegistration: "requires_approval" }));
    expect(await screen.findByText("代理崩溃恢复待批准。")).toBeTruthy();
    expect(screen.getByRole("button", { name: "打开系统设置" })).toBeTruthy();
  });

  it("helper 本身也在等批准时不重复代理看门狗提示", async () => {
    harness(
      helperInfo("not_running", {
        registration: "requires_approval",
        proxyGuardRegistration: "requires_approval",
      }),
    );
    expect(await screen.findByText("等你在系统设置里允许后台助手。")).toBeTruthy();
    expect(screen.queryByText("代理崩溃恢复待批准。")).toBeNull();
  });

  it("需要授权时给一句说明和一个更新按钮", async () => {
    harness(helperInfo("not_running", { needsAdminRestart: true }));
    expect(
      await screen.findByText("需要更新：连接「全部流量」时会请求一次系统授权。"),
    ).toBeTruthy();
    expect(screen.getByRole("button", { name: "更新" })).toBeTruthy();
  });

  it("更新成功后回到正常行并刷新状态", async () => {
    const { bridge } = harness(helperInfo("not_running", { needsAdminRestart: true }), {
      overrides: {
        tunHelperInfo: vi
          .fn()
          .mockResolvedValueOnce(helperInfo("not_running", { needsAdminRestart: true }))
          .mockResolvedValue(helperInfo("running")),
      },
    });

    fireEvent.click(await screen.findByRole("button", { name: "更新" }));

    expect(await screen.findByText("后台组件已更新。")).toBeTruthy();
    expect(await screen.findByText("已是最新（2026.11.1）")).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
    expect(bridge.tunHelperRestart).toHaveBeenCalledTimes(1);
    expect(bridge.tunHelperInfo).toHaveBeenCalledTimes(2);
  });

  it("取消授权后仍停在需要授权，可再试一次", async () => {
    harness(helperInfo("not_running", { needsAdminRestart: true }), {
      overrides: {
        tunHelperRestart: vi.fn(async () => {
          throw { code: "AUTH_DENIED", message: "用户拒绝管理员授权" };
        }),
      },
    });

    fireEvent.click(await screen.findByRole("button", { name: "更新" }));

    expect(await screen.findByText("这次没有授权，可以再试一次。")).toBeTruthy();
    expect(screen.getByRole("button", { name: "更新" })).toBeTruthy();
    expect(screen.getByRole("alert")).toBeTruthy();
  });

  it("更新失败只给一行提示", async () => {
    harness(helperInfo("not_running", { needsAdminRestart: true }), {
      overrides: {
        tunHelperRestart: vi.fn(async () => {
          throw { code: "HELPER_INSTALL_FAILED", message: "后台组件安装失败" };
        }),
      },
    });

    fireEvent.click(await screen.findByRole("button", { name: "更新" }));

    expect(await screen.findByText("更新没有完成，请稍后再试。")).toBeTruthy();
    expect(screen.queryByText(/直连可用/)).toBeNull();
  });

  it("PRECONDITION_FAILED + retryable 视为正在准备", async () => {
    harness(helperInfo("running", { needsAdminRestart: true }), {
      overrides: {
        tunHelperRestart: vi.fn(async () => {
          throw {
            code: "PRECONDITION_FAILED",
            retryable: true,
            message: "后台组件正在准备",
            details: { reason: "helper_busy" },
          };
        }),
      },
    });

    fireEvent.click(await screen.findByRole("button", { name: "更新" }));

    expect(await screen.findByText("正在准备，请稍后再试。")).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("helper_busy 原因同样按正在准备处理", async () => {
    harness(helperInfo("running", { needsAdminRestart: true }), {
      overrides: {
        tunHelperRestart: vi.fn(async () => {
          throw {
            code: "PRECONDITION_FAILED",
            message: "后台组件正在准备",
            details: { reason: "helper_busy" },
          };
        }),
      },
    });

    fireEvent.click(await screen.findByRole("button", { name: "更新" }));

    expect(await screen.findByText("正在准备，请稍后再试。")).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("命令缺失时降级为只读", async () => {
    harness(helperInfo("running"), {
      overrides: {
        tunHelperInfo: vi.fn(async () => {
          throw new Error("Command tun_helper_info not found");
        }),
      },
    });

    expect(await screen.findByText("暂时读不到后台组件状态。")).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("更新命令缺失时也转为只读", async () => {
    harness(helperInfo("running", { needsAdminRestart: true }), {
      overrides: {
        tunHelperRestart: vi.fn(async () => {
          throw new Error("Command tun_helper_restart not found");
        }),
      },
    });

    fireEvent.click(await screen.findByRole("button", { name: "更新" }));

    await waitFor(() => expect(screen.queryByRole("button")).toBeNull());
    expect(screen.getByText("已是最新（2026.11.1）")).toBeTruthy();
  });
});

describe("TunHelperRow：readiness 收口", () => {
  it("none：保持「已是最新」，不给操作", async () => {
    harness(helperInfo("running", { readiness: "none" }));
    expect(await screen.findByText("已是最新（2026.11.1）")).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("approval：等批准并给系统设置入口", async () => {
    const { bridge } = harness(helperInfo("running", { readiness: "approval" }));
    expect(
      await screen.findByText("等你在系统设置里允许后台助手。"),
    ).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "打开系统设置" }));
    await waitFor(() =>
      expect(bridge.tunHelperOpenSettings).toHaveBeenCalledTimes(1),
    );
  });

  it("install（Windows）：报未安装并可安装", async () => {
    const { bridge } = harness(
      helperInfo("not_running", { readiness: "install" }),
      {
        overrides: {
          osPlatform: vi.fn(async () => "windows"),
          tunServiceStatus: vi.fn(async () => ({
            installed: false,
            running: false,
            stale: false,
          })),
          installTunService: vi.fn(async () => ({
            ok: true,
            installed: true,
            running: true,
            exitCode: 0,
          })),
        },
      },
    );
    expect(await screen.findByText("后台服务未安装。")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "以管理员身份安装" }));
    await waitFor(() =>
      expect(bridge.installTunService).toHaveBeenCalledTimes(1),
    );
  });

  it("update（Windows）：报需要更新并可更新", async () => {
    const { bridge } = harness(
      helperInfo("stale", { readiness: "update" }),
      {
        overrides: {
          osPlatform: vi.fn(async () => "windows"),
          tunServiceStatus: vi.fn(async () => ({
            installed: true,
            running: true,
            stale: true,
          })),
          installTunService: vi.fn(async () => ({
            ok: true,
            installed: true,
            running: true,
            exitCode: 0,
          })),
        },
      },
    );
    expect(await screen.findByText("需要更新。")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "更新" }));
    await waitFor(() =>
      expect(bridge.installTunService).toHaveBeenCalledTimes(1),
    );
  });

  it("restart：说明连接时自动启动，重启按钮调后端；需要管理员时补一句", async () => {
    const { bridge } = harness(
      helperInfo("not_running", { readiness: "restart", needsAdminRestart: true }),
      {
        overrides: {
          tunHelperRestart: vi.fn(async () => ({
            ok: true,
            restarted: true,
            needsAdminRestart: true,
          })),
        },
      },
    );
    expect(
      await screen.findByText("现在没有运行，连接时会自动启动。"),
    ).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "重启后台组件" }));
    await waitFor(() =>
      expect(bridge.tunHelperRestart).toHaveBeenCalledTimes(1),
    );
    expect(await screen.findByText("重启可能需要管理员授权。")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "打开系统设置" })).toBeNull();
  });

  it("reinstall：只给重装建议，不给按钮", async () => {
    harness(helperInfo("file_invalid", { readiness: "reinstall" }));
    expect(
      await screen.findByText("文件校验失败，重新安装 Veyl 可以修复。"),
    ).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("unregistered：重试注册后刷新状态", async () => {
    const { bridge } = harness(
      helperInfo("not_running", { readiness: "unregistered" }),
      {
        overrides: {
          tunHelperPrepare: vi.fn(async () => ({ registration: "enabled" })),
          tunHelperInfo: vi
            .fn()
            .mockResolvedValueOnce(
              helperInfo("not_running", { readiness: "unregistered" }),
            )
            .mockResolvedValue(helperInfo("running", { readiness: "none" })),
        },
      },
    );
    expect(
      await screen.findByText("后台组件没能注册，可能需要重新安装 Veyl。"),
    ).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "重试注册" }));
    await waitFor(() =>
      expect(bridge.tunHelperPrepare).toHaveBeenCalledTimes(1),
    );
    expect(await screen.findByText("已是最新（2026.11.1）")).toBeTruthy();
    expect(bridge.tunHelperInfo).toHaveBeenCalledTimes(2);
  });

  it("unsupported：保持不可用文案，不给系统设置入口", async () => {
    harness(helperInfo("not_running", { readiness: "unsupported" }));
    expect(await screen.findByText("暂时读不到后台组件状态。")).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("restart + stale：按「有更新」说明，不说没在运行", async () => {
    harness(helperInfo("stale", { readiness: "restart" }));
    expect(
      await screen.findByText("有更新，下次连接时自动完成。"),
    ).toBeTruthy();
    expect(screen.queryByText("现在没有运行，连接时会自动启动。")).toBeNull();
  });

  it("restart + stale 且正在连接：说明断开后完成", async () => {
    harness(helperInfo("stale", { readiness: "restart" }), { active: true });
    expect(await screen.findByText("有更新，断开后自动完成。")).toBeTruthy();
  });

  it("restart + running + needsAdminRestart：说明连接时会请求授权", async () => {
    harness(
      helperInfo("running", { readiness: "restart", needsAdminRestart: true }),
    );
    expect(
      await screen.findByText(
        "需要更新：连接「全部流量」时会请求一次系统授权。",
      ),
    ).toBeTruthy();
  });

  it("TUN 运行中重启：给「先断开」的专门提示", async () => {
    const { bridge } = harness(
      helperInfo("not_running", { readiness: "restart" }),
      {
        overrides: {
          tunHelperRestart: vi.fn(async () => {
            throw {
              code: "PRECONDITION_FAILED",
              message: "",
              retryable: false,
              details: { reason: "tun_running" },
            };
          }),
        },
      },
    );
    fireEvent.click(await screen.findByRole("button", { name: "重启后台组件" }));
    await waitFor(() =>
      expect(bridge.tunHelperRestart).toHaveBeenCalledTimes(1),
    );
    expect(
      await screen.findByText("TUN 正在连接，先断开再重启后台组件。"),
    ).toBeTruthy();
    expect(screen.queryByText("更新没有完成，请稍后再试。")).toBeNull();
  });

  it("readiness 模式下命令缺失：行内说明，不再降级只读", async () => {
    const { bridge } = harness(helperInfo("running", { readiness: "approval" }), {
      overrides: {
        tunHelperOpenSettings: vi.fn(async () => {
          throw new Error("Command tun_helper_open_settings not found");
        }),
      },
    });
    fireEvent.click(await screen.findByRole("button", { name: "打开系统设置" }));
    await waitFor(() =>
      expect(bridge.tunHelperOpenSettings).toHaveBeenCalledTimes(1),
    );
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("暂时读不到后台组件状态。");
    // 按钮还在：不是不可解释的禁用。
    expect(
      screen.getByRole("button", { name: "打开系统设置" }),
    ).toBeTruthy();
  });

  it("代理看门狗待批准在 readiness 行里仍然独立提示", async () => {
    harness(
      helperInfo("not_running", {
        readiness: "restart",
        proxyGuardRegistration: "requires_approval",
      }),
    );
    expect(await screen.findByText("代理崩溃恢复待批准。")).toBeTruthy();
  });
});

describe("TunHelperRow：Windows", () => {
  function windowsOverrides(extra: Record<string, unknown> = {}) {
    return {
      osPlatform: vi.fn(async () => "windows"),
      tunServiceStatus: vi.fn(async () => ({
        installed: true,
        running: true,
        stale: false,
      })),
      installTunService: vi.fn(async () => ({
        ok: true,
        installed: true,
        running: true,
        exitCode: 0,
      })),
      ...extra,
    };
  }

  it("新 Host readiness=none：走服务三态文案，不给按钮", async () => {
    harness(helperInfo("running", { readiness: "none" }), {
      overrides: windowsOverrides(),
    });
    expect(await screen.findByText("后台服务已安装，运行中。")).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("旧 Host 无 readiness：仍按服务三态显示更新", async () => {
    harness(helperInfo("running"), {
      overrides: windowsOverrides({
        tunServiceStatus: vi.fn(async () => ({
          installed: true,
          running: true,
          stale: true,
        })),
      }),
    });
    expect(await screen.findByText("需要更新。")).toBeTruthy();
    expect(screen.getByRole("button", { name: "更新" })).toBeTruthy();
  });

  it("平台未解析前不渲染 macOS 行，只放占位", () => {
    harness(helperInfo("running"), {
      overrides: windowsOverrides({
        osPlatform: vi.fn(() => new Promise(() => {})),
      }),
    });
    expect(screen.getByText("正在读取状态…")).toBeTruthy();
    expect(screen.queryByText("已是最新（2026.11.1）")).toBeNull();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("服务是旧版本时显示需要更新，并可点「更新」替换", async () => {
    const { bridge } = harness(helperInfo("running"), {
      overrides: windowsOverrides({
        tunServiceStatus: vi
          .fn()
          .mockResolvedValueOnce({ installed: true, running: true, stale: true })
          .mockResolvedValue({ installed: true, running: true, stale: false }),
      }),
    });

    expect(await screen.findByText("需要更新。")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "更新" }));

    await waitFor(() => expect(bridge.installTunService).toHaveBeenCalledTimes(1));
    expect(await screen.findByText("后台服务已安装，运行中。")).toBeTruthy();
  });

  it("服务未安装时按钮仍是「以管理员身份安装」", async () => {
    harness(helperInfo("running"), {
      overrides: windowsOverrides({
        tunServiceStatus: vi.fn(async () => ({
          installed: false,
          running: false,
          stale: false,
        })),
      }),
    });

    expect(await screen.findByText("后台服务未安装。")).toBeTruthy();
    expect(screen.getByRole("button", { name: "以管理员身份安装" })).toBeTruthy();
  });

  it("exitCode 5 映射成「另一个安装或卸载正在进行」", async () => {
    harness(helperInfo("running"), {
      overrides: windowsOverrides({
        tunServiceStatus: vi.fn(async () => ({
          installed: false,
          running: false,
          stale: false,
        })),
        installTunService: vi.fn(async () => ({
          ok: false,
          installed: false,
          running: false,
          exitCode: 5,
        })),
      }),
    });

    fireEvent.click(await screen.findByRole("button", { name: "以管理员身份安装" }));

    expect(await screen.findByText(/另一个安装或卸载正在进行/)).toBeTruthy();
  });

  it("未安装时给安装按钮，成功后刷新为运行中", async () => {
    const { bridge } = harness(helperInfo("running"), {
      overrides: windowsOverrides({
        tunServiceStatus: vi
          .fn()
          .mockResolvedValueOnce({ installed: false, running: false })
          .mockResolvedValue({ installed: true, running: true }),
      }),
    });

    expect(await screen.findByText("后台服务未安装。")).toBeTruthy();
    expect(screen.queryByText(/系统设置/)).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "以管理员身份安装" }));

    expect(await screen.findByText("后台服务已安装，运行中。")).toBeTruthy();
    expect(screen.getByText("后台服务已安装。")).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
    expect(bridge.installTunService).toHaveBeenCalledTimes(1);
  });

  it("Windows 不显示 macOS 的授权与系统设置文案", async () => {
    harness(helperInfo("not_running", {
      registration: "requires_approval",
      needsAdminRestart: true,
    }), {
      overrides: windowsOverrides(),
    });

    expect(await screen.findByText("后台服务已安装，运行中。")).toBeTruthy();
    expect(screen.queryByText(/系统设置/)).toBeNull();
    expect(screen.queryByText(/等你在系统设置里允许后台助手/)).toBeNull();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("安装失败显示后端 message，按钮留着再试", async () => {
    harness(helperInfo("running"), {
      overrides: windowsOverrides({
        tunServiceStatus: vi.fn(async () => ({ installed: false, running: false })),
        installTunService: vi.fn(async () => {
          throw { code: "install_failed", message: "启动安装程序失败" };
        }),
      }),
    });

    fireEvent.click(await screen.findByRole("button", { name: "以管理员身份安装" }));

    expect(await screen.findByText(/启动安装程序失败/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "以管理员身份安装" })).toBeTruthy();
  });
});
