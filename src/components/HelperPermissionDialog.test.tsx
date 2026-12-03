/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentBridge } from "../agent/bridge";
import { HelperPermissionDialog } from "./HelperPermissionDialog";

afterEach(cleanup);

function makeBridge(overrides: Record<string, unknown> = {}): AgentBridge {
  return {
    osPlatform: vi.fn(async () => "macos"),
    installTunService: vi.fn(async () => ({
      ok: true,
      installed: true,
      running: true,
      exitCode: 0,
    })),
    ...overrides,
  } as unknown as AgentBridge;
}

function windowsBridge(overrides: Record<string, unknown> = {}): AgentBridge {
  return makeBridge({ osPlatform: vi.fn(async () => "windows"), ...overrides });
}

describe("HelperPermissionDialog", () => {
  it("关闭时不渲染", () => {
    render(
      <HelperPermissionDialog
        open={false}
        bridge={makeBridge()}
        onClose={() => {}}
        onOpenSettings={async () => {}}
      />,
    );
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("平台未解析时不渲染 macOS 文案与主按钮", async () => {
    let resolvePlatform: (value: "macos" | "windows") => void = () => {};
    render(
      <HelperPermissionDialog
        open
        bridge={makeBridge({
          osPlatform: vi.fn(
            () =>
              new Promise<"macos" | "windows">((resolve) => {
                resolvePlatform = resolve;
              }),
          ),
        })}
        onClose={vi.fn()}
        onOpenSettings={async () => {}}
      />,
    );
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.queryByText(/系统设置 › 通用/)).toBeNull();
    expect(screen.queryByRole("button", { name: "打开系统设置" })).toBeNull();

    await act(async () => {
      resolvePlatform("macos");
    });
    expect(
      await screen.findByRole("dialog", { name: "需要允许后台助手" }),
    ).toBeTruthy();
  });

  it("说明去哪允许后台助手，并且只有引导按钮", async () => {
    render(
      <HelperPermissionDialog
        open
        bridge={makeBridge()}
        onClose={vi.fn()}
        onOpenSettings={async () => {}}
      />,
    );
    expect(
      await screen.findByRole("dialog", { name: "需要允许后台助手" }),
    ).toBeTruthy();
    expect(screen.getByText(/系统设置 › 通用 › 登录项与扩展/)).toBeTruthy();
    // 界面自己发起的引导：允许后要回来再点一次。
    expect(screen.getByText(/再点一次「启动 VPN」/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "取消" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "打开系统设置" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /重试/ })).toBeNull();
  });

  it("连接来源：允许后回来再点一次「启动 VPN」", async () => {
    render(
      <HelperPermissionDialog
        open
        bridge={makeBridge()}
        onClose={vi.fn()}
        onOpenSettings={async () => {}}
      />,
    );
    await screen.findByRole("dialog", { name: "需要允许后台助手" });
    expect(screen.getByText(/再点一次「启动 VPN」/)).toBeTruthy();
  });

  it("切模式来源：允许后回来再点一次「Tun 模式」", async () => {
    render(
      <HelperPermissionDialog
        open
        bridge={makeBridge()}
        reason="mode"
        onClose={vi.fn()}
        onOpenSettings={async () => {}}
      />,
    );
    await screen.findByRole("dialog", { name: "需要允许后台助手" });
    expect(screen.getByText(/再点一次「Tun 模式」/)).toBeTruthy();
    expect(screen.queryByText(/再点一次「启动 VPN」/)).toBeNull();
  });

  it("打开时焦点在「打开系统设置」", async () => {
    render(
      <HelperPermissionDialog
        open
        bridge={makeBridge()}
        onClose={vi.fn()}
        onOpenSettings={async () => {}}
      />,
    );
    await screen.findByRole("dialog", { name: "需要允许后台助手" });
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "打开系统设置" }),
    );
  });

  it("点打开系统设置：先调用后端，再关闭", async () => {
    const onOpenSettings = vi.fn(async () => undefined);
    const onClose = vi.fn();
    render(
      <HelperPermissionDialog
        open
        bridge={makeBridge()}
        onClose={onClose}
        onOpenSettings={onOpenSettings}
      />,
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "打开系统设置" }),
    );
    await waitFor(() => expect(onOpenSettings).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
  });

  it("打开失败时留在原地，并给出手动路径", async () => {
    const onClose = vi.fn();
    render(
      <HelperPermissionDialog
        open
        bridge={makeBridge()}
        onClose={onClose}
        onOpenSettings={vi.fn(async () => {
          throw new Error("command not found");
        })}
      />,
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "打开系统设置" }),
    );
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("手动打开");
    expect(onClose).not.toHaveBeenCalled();
  });

  it("Esc 关闭", async () => {
    const onClose = vi.fn();
    render(
      <HelperPermissionDialog
        open
        bridge={makeBridge()}
        onClose={onClose}
        onOpenSettings={async () => {}}
      />,
    );
    await screen.findByRole("dialog", { name: "需要允许后台助手" });
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("Windows：说明后台服务并给安装按钮，不给系统设置入口", async () => {
    render(
      <HelperPermissionDialog
        open
        bridge={windowsBridge()}
        onClose={vi.fn()}
        onOpenSettings={vi.fn(async () => {})}
      />,
    );
    expect(await screen.findByRole("dialog", { name: "需要管理员授权" })).toBeTruthy();
    expect(screen.getByText(/Tun 模式依赖 Veyl 的后台服务/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "以管理员身份安装" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "打开系统设置" })).toBeNull();
  });

  it("Windows：点安装调用后端，成功后回调 onInstalled", async () => {
    const bridge = windowsBridge();
    const onInstalled = vi.fn();
    const onOpenSettings = vi.fn(async () => {});
    render(
      <HelperPermissionDialog
        open
        bridge={bridge}
        onClose={vi.fn()}
        onOpenSettings={onOpenSettings}
        onInstalled={onInstalled}
      />,
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "以管理员身份安装" }),
    );
    await waitFor(() => expect(bridge.installTunService).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(onInstalled).toHaveBeenCalledTimes(1));
    expect(onOpenSettings).not.toHaveBeenCalled();
  });

  it("Windows：装上了但服务没运行，就地提示且不回调", async () => {
    const onInstalled = vi.fn();
    render(
      <HelperPermissionDialog
        open
        bridge={windowsBridge({
          installTunService: vi.fn(async () => ({
            ok: true,
            installed: true,
            running: false,
            exitCode: 0,
          })),
        })}
        onClose={vi.fn()}
        onOpenSettings={async () => {}}
        onInstalled={onInstalled}
      />,
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "以管理员身份安装" }),
    );
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("已安装但没有运行");
    expect(onInstalled).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "以管理员身份安装" })).toBeTruthy();
  });

  it("Windows：安装中按钮显示「正在安装…」并禁用", async () => {
    let release: (value: unknown) => void = () => {};
    const bridge = windowsBridge({
      installTunService: vi.fn(
        () =>
          new Promise((resolve) => {
            release = resolve;
          }),
      ),
    });
    render(
      <HelperPermissionDialog
        open
        bridge={bridge}
        onClose={vi.fn()}
        onOpenSettings={async () => {}}
        onInstalled={vi.fn()}
      />,
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "以管理员身份安装" }),
    );
    const installing = await screen.findByRole("button", { name: "正在安装…" });
    expect((installing as HTMLButtonElement).disabled).toBe(true);
    await act(async () => {
      release({ ok: true, installed: true, running: true, exitCode: 0 });
    });
  });

  it("Windows：取消安装就地提示可以再试", async () => {
    const onInstalled = vi.fn();
    render(
      <HelperPermissionDialog
        open
        bridge={windowsBridge({
          installTunService: vi.fn(async () => {
            throw { code: "cancelled", message: "已取消管理员授权，后台服务未安装" };
          }),
        })}
        onClose={vi.fn()}
        onOpenSettings={async () => {}}
        onInstalled={onInstalled}
      />,
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "以管理员身份安装" }),
    );
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("已取消，可以再试一次");
    // 不想授权也有出口：关窗用 Proxy，不是只有「再试一次」一条路。
    expect(screen.getByText(/先用 Proxy 模式/)).toBeTruthy();
    expect(onInstalled).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "以管理员身份安装" })).toBeTruthy();
  });

  it("Windows：安装失败就地显示后端 message", async () => {
    render(
      <HelperPermissionDialog
        open
        bridge={windowsBridge({
          installTunService: vi.fn(async () => {
            throw { code: "install_failed", message: "启动安装程序失败" };
          }),
        })}
        onClose={vi.fn()}
        onOpenSettings={async () => {}}
        onInstalled={vi.fn()}
      />,
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "以管理员身份安装" }),
    );
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("启动安装程序失败");
    expect(screen.getByText(/先用 Proxy 模式/)).toBeTruthy();
  });

  it("Windows：安装进程非 0 退出时带 exitCode", async () => {
    render(
      <HelperPermissionDialog
        open
        bridge={windowsBridge({
          installTunService: vi.fn(async () => ({
            ok: false,
            installed: false,
            running: false,
            exitCode: 7,
          })),
        })}
        onClose={vi.fn()}
        onOpenSettings={async () => {}}
        onInstalled={vi.fn()}
      />,
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "以管理员身份安装" }),
    );
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("exitCode 7");
  });

  it("工具来源（macOS）：打开系统设置成功后只交接，不关闭、不取消", async () => {
    const onClose = vi.fn();
    const onHandoff = vi.fn();
    const onOpenSettings = vi.fn(async () => {});
    render(
      <HelperPermissionDialog
        open
        bridge={makeBridge()}
        toolOrigin
        onClose={onClose}
        onHandoff={onHandoff}
        onOpenSettings={onOpenSettings}
      />,
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "打开系统设置" }),
    );
    await waitFor(() => expect(onHandoff).toHaveBeenCalledTimes(1));
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
    // 工具还在等：关弹层会被调用方当成取消，所以这里不能走 onClose。
    expect(onClose).not.toHaveBeenCalled();
    // 工具来源：正文说「允许后会自动继续」，不再让人回来重试。
    expect(screen.getByText(/允许后会自动继续/)).toBeTruthy();
    expect(screen.queryByText(/再点一次/)).toBeNull();
    // 主按钮仍是「打开系统设置」，不因工具来源改词。
    expect(
      screen.getByRole("button", { name: "打开系统设置" }),
    ).toBeTruthy();
  });

  it("工具来源（Windows）：装好后交给 onInstalled，不关闭也不自行收尾", async () => {
    const onClose = vi.fn();
    const onInstalled = vi.fn();
    render(
      <HelperPermissionDialog
        open
        bridge={windowsBridge()}
        toolOrigin
        onClose={onClose}
        onOpenSettings={async () => {}}
        onInstalled={onInstalled}
      />,
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "以管理员身份安装" }),
    );
    await waitFor(() => expect(onInstalled).toHaveBeenCalledTimes(1));
    expect(onClose).not.toHaveBeenCalled();
    // Windows 正文本来就没有「回来重试」，工具来源也不额外加一句。
    expect(screen.queryByText(/再点一次/)).toBeNull();
    expect(screen.queryByText(/允许后会自动继续/)).toBeNull();
    expect(screen.getByText(/Tun 模式依赖 Veyl 的后台服务/)).toBeTruthy();
  });
});
