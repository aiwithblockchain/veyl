import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { HelperPermissionDialog } from "./HelperPermissionDialog";

describe("后台助手引导", () => {
  it("关闭时不渲染", () => {
    render(
      <HelperPermissionDialog
        open={false}
        onClose={() => {}}
        onOpenSettings={async () => {}}
      />,
    );
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("说清去哪允许，并且只有引导按钮、没有重试", () => {
    render(
      <HelperPermissionDialog
        open
        onClose={() => {}}
        onOpenSettings={async () => {}}
      />,
    );
    expect(
      screen.getByRole("dialog", { name: "需要允许后台助手" }),
    ).toBeTruthy();
    expect(screen.getByText(/系统设置 › 通用 › 登录项与扩展/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "取消" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "打开系统设置" })).toBeTruthy();
    // 开关没打开之前，重试还是同一个结果：不提供这个按钮。
    expect(screen.queryByRole("button", { name: /重试/ })).toBeNull();
  });

  it("打开时焦点落在「打开系统设置」上", () => {
    render(
      <HelperPermissionDialog
        open
        onClose={() => {}}
        onOpenSettings={async () => {}}
      />,
    );
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "打开系统设置" }),
    );
  });

  it("点「打开系统设置」：先叫后端，再关掉", async () => {
    const onOpenSettings = vi.fn(async () => {});
    const onClose = vi.fn();
    render(
      <HelperPermissionDialog
        open
        onClose={onClose}
        onOpenSettings={onOpenSettings}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "打开系统设置" }));
    await waitFor(() => expect(onOpenSettings).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
  });

  it("能轮询时一打开就等，放行后自动继续", async () => {
    const onReady = vi.fn();
    let approved = false;
    render(
      <HelperPermissionDialog
        open
        onClose={() => {}}
        onOpenSettings={async () => {}}
        isApproved={async () => approved}
        onReady={onReady}
      />,
    );

    expect(await screen.findByText(/等你允许/)).toBeTruthy();
    approved = true;
    await waitFor(() => expect(onReady).toHaveBeenCalledTimes(1), {
      timeout: 3000,
    });
  });

  it("打开设置按钮只重新唤出面板，不关弹层", async () => {
    const onOpenSettings = vi.fn(async () => {});
    const onClose = vi.fn();
    const onReady = vi.fn();
    render(
      <HelperPermissionDialog
        open
        onClose={onClose}
        onOpenSettings={onOpenSettings}
        isApproved={async () => false}
        onReady={onReady}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "打开系统设置" }));
    await waitFor(() => expect(onOpenSettings).toHaveBeenCalledTimes(1));
    expect(onClose).not.toHaveBeenCalled();
  });

  it("五分钟没放行就停下轮询并提示手动重试", async () => {
    vi.useFakeTimers();
    try {
      const onReady = vi.fn();
      render(
        <HelperPermissionDialog
          open
          onClose={() => {}}
          onOpenSettings={async () => {}}
          isApproved={async () => false}
          onReady={onReady}
        />,
      );

      await act(async () => {
        await vi.advanceTimersByTimeAsync(5 * 60 * 1000 + 2 * 1000);
      });
      expect(onReady).not.toHaveBeenCalled();
      expect(screen.getByText(/还没看到系统放行/)).toBeTruthy();
    } finally {
      vi.useRealTimers();
    }
  });

  it("关掉弹层后停止轮询", async () => {
    vi.useFakeTimers();
    try {
      const isApproved = vi.fn(async () => false);
      const onReady = vi.fn();
      const { rerender } = render(
        <HelperPermissionDialog
          open
          onClose={() => {}}
          onOpenSettings={async () => {}}
          isApproved={isApproved}
          onReady={onReady}
        />,
      );
      rerender(
        <HelperPermissionDialog
          open={false}
          onClose={() => {}}
          onOpenSettings={async () => {}}
          isApproved={isApproved}
          onReady={onReady}
        />,
      );

      const calls = isApproved.mock.calls.length;
      await act(async () => {
        await vi.advanceTimersByTimeAsync(10_000);
      });
      expect(isApproved.mock.calls.length).toBe(calls);
      expect(onReady).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("打不开时留在原地，并写出手动路径", async () => {
    const onClose = vi.fn();
    render(
      <HelperPermissionDialog
        open
        onClose={onClose}
        onOpenSettings={async () => {
          throw new Error("command not found");
        }}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "打开系统设置" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("手动打开");
    expect(onClose).not.toHaveBeenCalled();
  });

  it("按 Esc 关闭", () => {
    const onClose = vi.fn();
    render(
      <HelperPermissionDialog
        open
        onClose={onClose}
        onOpenSettings={async () => {}}
      />,
    );
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
