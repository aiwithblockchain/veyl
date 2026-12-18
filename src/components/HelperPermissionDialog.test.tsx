/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentBridge } from "../agent/bridge";
import { HelperPermissionDialog } from "./HelperPermissionDialog";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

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
        onReady={vi.fn()}
      />,
    );
    expect(
      await screen.findByRole("dialog", { name: "需要允许后台助手" }),
    ).toBeTruthy();
    expect(screen.getByText(/系统设置 › 通用 › 登录项与扩展/)).toBeTruthy();
    // 用户动作来源也承诺自动继续，不再让人回来重试。
    expect(screen.getByText(/允许后会自动继续/)).toBeTruthy();
    expect(screen.queryByText(/再点一次/)).toBeNull();
    expect(screen.getByRole("button", { name: "取消" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "打开系统设置" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /重试/ })).toBeNull();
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

  it("点打开系统设置：调用后端后留在弹层继续等", async () => {
    const onOpenSettings = vi.fn(async () => undefined);
    const onClose = vi.fn();
    render(
      <HelperPermissionDialog
        open
        bridge={makeBridge()}
        onClose={onClose}
        onOpenSettings={onOpenSettings}
        onReady={vi.fn()}
      />,
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "打开系统设置" }),
    );
    await waitFor(() => expect(onOpenSettings).toHaveBeenCalledTimes(1));
    // 用户来源：打开系统设置后不关闭，系统允许后由轮询自动继续。
    expect(onClose).not.toHaveBeenCalled();
    expect(
      screen.getByRole("dialog", { name: "需要允许后台助手" }),
    ).toBeTruthy();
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
  it("Tab 在弹窗内循环：末尾回到关闭，首个 Shift+Tab 回到主按钮", async () => {
    render(
      <HelperPermissionDialog
        open
        bridge={makeBridge()}
        onClose={vi.fn()}
        onOpenSettings={async () => {}}
      />,
    );
    const dialog = await screen.findByRole("dialog", {
      name: "需要允许后台助手",
    });
    const close = screen.getByRole("button", { name: "关闭" });
    const primary = screen.getByRole("button", { name: "打开系统设置" });
    expect(document.activeElement).toBe(primary);

    fireEvent.keyDown(document, { key: "Tab" });
    expect(document.activeElement).toBe(close);
    expect(dialog.contains(document.activeElement)).toBe(true);

    fireEvent.keyDown(document, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(primary);
    expect(dialog.contains(document.activeElement)).toBe(true);
  });

  it("Esc 关闭并归还焦点；组合态 Esc 不关闭", async () => {
    const opener = document.createElement("button");
    opener.textContent = "打开引导";
    document.body.appendChild(opener);
    opener.focus();
    const onClose = vi.fn();
    const { unmount } = render(
      <HelperPermissionDialog
        open
        bridge={makeBridge()}
        onClose={onClose}
        onOpenSettings={async () => {}}
      />,
    );
    try {
      await screen.findByRole("dialog", { name: "需要允许后台助手" });
      expect(document.activeElement).toBe(
        screen.getByRole("button", { name: "打开系统设置" }),
      );

      fireEvent.keyDown(window, { key: "Escape", keyCode: 229 });
      expect(onClose).not.toHaveBeenCalled();

      fireEvent.keyDown(window, { key: "Escape" });
      expect(onClose).toHaveBeenCalledTimes(1);

      unmount();
      expect(document.activeElement).toBe(opener);
    } finally {
      opener.remove();
    }
  });

  it("busy 时 Esc 不关闭", async () => {
    let release!: () => void;
    const onClose = vi.fn();
    const onOpenSettings = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          release = resolve;
        }),
    );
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
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).not.toHaveBeenCalled();
    await act(async () => {
      release();
    });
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

  it("Windows 更新模式：文案与按钮是「更新并连接」，点击走同一安装命令", async () => {
    const bridge = windowsBridge();
    const onInstalled = vi.fn();
    render(
      <HelperPermissionDialog
        open
        bridge={bridge}
        onClose={vi.fn()}
        onOpenSettings={vi.fn(async () => {})}
        onInstalled={onInstalled}
        updateMode
      />,
    );
    expect(
      await screen.findByRole("dialog", { name: "需要更新后台服务" }),
    ).toBeTruthy();
    expect(screen.getByText(/需要更新后才能连接「全部流量」/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "更新并连接" }));
    await waitFor(() => expect(bridge.installTunService).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(onInstalled).toHaveBeenCalledTimes(1));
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

  describe("用户动作来源的就绪轮询", () => {
    async function mountForPolling(readinessRef: { value: string | undefined }) {
      vi.useFakeTimers();
      const onReady = vi.fn();
      const onClose = vi.fn();
      const bridge = makeBridge({
        tunHelperInfo: vi.fn(async () => ({ readiness: readinessRef.value })),
      });
      const view = render(
        <HelperPermissionDialog
          open
          bridge={bridge}
          onClose={onClose}
          onOpenSettings={async () => {}}
          onReady={onReady}
        />,
      );
      // 让平台解析的异步结果落地，轮询 effect 才会启动。
      await act(async () => {
        await Promise.resolve();
      });
      return { onReady, onClose, bridge, view };
    }

    it("readiness 变为 none 后自动继续一次，随后停止轮询", async () => {
      const readiness = { value: "approval" as string | undefined };
      const { onReady } = await mountForPolling(readiness);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(2000);
      });
      expect(onReady).not.toHaveBeenCalled();

      readiness.value = "none";
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
      expect(onReady).toHaveBeenCalledTimes(1);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(5000);
      });
      expect(onReady).toHaveBeenCalledTimes(1);
    });

    it("readiness 保持 approval 时不自动重试", async () => {
      const { onReady } = await mountForPolling({ value: "approval" });

      await act(async () => {
        await vi.advanceTimersByTimeAsync(10_000);
      });
      expect(onReady).not.toHaveBeenCalled();
    });

    it("5 分钟仍未就绪：提示一句并停止轮询", async () => {
      const readiness = { value: "approval" as string | undefined };
      const { onReady } = await mountForPolling(readiness);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(300_000);
      });
      expect(
        screen.getByText("还没检测到允许，可以关闭后重试。"),
      ).toBeTruthy();
      expect(onReady).not.toHaveBeenCalled();

      // 超时后即使就绪也不再自动继续。
      readiness.value = "none";
      await act(async () => {
        await vi.advanceTimersByTimeAsync(5000);
      });
      expect(onReady).not.toHaveBeenCalled();
    });

    it("关闭弹层后停止轮询", async () => {
      const readiness = { value: "approval" as string | undefined };
      const { onReady, bridge, view } = await mountForPolling(readiness);

      view.rerender(
        <HelperPermissionDialog
          open={false}
          bridge={bridge}
          onClose={vi.fn()}
          onOpenSettings={async () => {}}
          onReady={onReady}
        />,
      );
      readiness.value = "none";
      await act(async () => {
        await vi.advanceTimersByTimeAsync(5000);
      });
      expect(onReady).not.toHaveBeenCalled();
    });

    it("旧 Host 无 readiness：等批准继续等，其它注册态视为就绪", async () => {
      vi.useFakeTimers();
      const onReady = vi.fn();
      let info = { registration: "requires_approval", state: "not_running" };
      const bridge = makeBridge({ tunHelperInfo: vi.fn(async () => info) });
      render(
        <HelperPermissionDialog
          open
          bridge={bridge}
          onClose={vi.fn()}
          onOpenSettings={async () => {}}
          onReady={onReady}
        />,
      );
      await act(async () => {
        await Promise.resolve();
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(3000);
      });
      expect(onReady).not.toHaveBeenCalled();

      info = { registration: "enabled", state: "not_running" };
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
      expect(onReady).toHaveBeenCalledTimes(1);
    });

    it("旧 Host 文件校验失败：视为就绪，不再等", async () => {
      vi.useFakeTimers();
      const onReady = vi.fn();
      const bridge = makeBridge({
        tunHelperInfo: vi.fn(async () => ({
          registration: "requires_approval",
          state: "file_invalid",
        })),
      });
      render(
        <HelperPermissionDialog
          open
          bridge={bridge}
          onClose={vi.fn()}
          onOpenSettings={async () => {}}
          onReady={onReady}
        />,
      );
      await act(async () => {
        await Promise.resolve();
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
      expect(onReady).toHaveBeenCalledTimes(1);
    });

    it("旧 Host（Windows）：服务未安装继续等，装好后自动继续", async () => {
      vi.useFakeTimers();
      const onReady = vi.fn();
      let status = { installed: false, running: false, stale: false };
      const bridge = windowsBridge({
        tunHelperInfo: vi.fn(async () => ({
          registration: "unsupported",
          state: "not_running",
        })),
        tunServiceStatus: vi.fn(async () => status),
      });
      render(
        <HelperPermissionDialog
          open
          bridge={bridge}
          onClose={vi.fn()}
          onOpenSettings={async () => {}}
          onReady={onReady}
        />,
      );
      await act(async () => {
        await Promise.resolve();
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(3000);
      });
      expect(onReady).not.toHaveBeenCalled();

      status = { installed: true, running: true, stale: false };
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
      expect(onReady).toHaveBeenCalledTimes(1);
    });

    it("工具来源不轮询、不自动重试", async () => {
      vi.useFakeTimers();
      const onReady = vi.fn();
      const bridge = makeBridge({
        tunHelperInfo: vi.fn(async () => ({ readiness: "none" })),
      });
      render(
        <HelperPermissionDialog
          open
          bridge={bridge}
          toolOrigin
          onClose={vi.fn()}
          onOpenSettings={async () => {}}
          onReady={onReady}
        />,
      );
      await act(async () => {
        await Promise.resolve();
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(5000);
      });
      expect(onReady).not.toHaveBeenCalled();
    });

    it("macOS 打开系统设置后弹层仍在，就绪后自动继续", async () => {
      const readiness = { value: "approval" as string | undefined };
      const { onReady, onClose } = await mountForPolling(readiness);

      fireEvent.click(screen.getByRole("button", { name: "打开系统设置" }));
      await act(async () => {
        await Promise.resolve();
      });
      expect(onClose).not.toHaveBeenCalled();
      expect(
        screen.getByRole("dialog", { name: "需要允许后台助手" }),
      ).toBeTruthy();

      readiness.value = "none";
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
      expect(onReady).toHaveBeenCalledTimes(1);
    });
  });
});
