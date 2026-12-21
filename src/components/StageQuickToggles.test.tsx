/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setLanguage } from "../i18n";
import { StageQuickToggles } from "./StageQuickToggles";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
  setLanguage("zh");
});

function renderToggles(
  overrides: Partial<Parameters<typeof StageQuickToggles>[0]> = {},
) {
  const onAskAi = vi.fn();
  const props = {
    connectMode: "system_proxy" as const,
    routingMode: "direct" as const,
    connected: false,
    modeLocked: false,
    helperPreparing: false,
    onSetConnectMode: vi.fn(async () => ({ ok: true })),
    onSetRoutingMode: vi.fn(async () => ({ ok: true })),
    onAskAi,
    ...overrides,
  };
  const view = render(<StageQuickToggles {...props} />);
  return { onAskAi, ...view };
}

function noticeTimerId(setTimeoutSpy: {
  mock: {
    calls: ReadonlyArray<ReadonlyArray<unknown>>;
    results: ReadonlyArray<{ value?: unknown }>;
  };
}) {
  const matches = setTimeoutSpy.mock.calls.filter((call) => call[1] === 4000);
  expect(matches).toHaveLength(1);
  const index = setTimeoutSpy.mock.calls.findIndex((call) => call[1] === 4000);
  return setTimeoutSpy.mock.results[index]?.value;
}

describe("两个 chip 的「问 AI」", () => {
  it("Proxy + 智能：提示词带当前两个值，并要求分场景说明", () => {
    const { onAskAi } = renderToggles();
    fireEvent.click(screen.getByRole("button", { name: "问 AI" }));

    expect(onAskAi).toHaveBeenCalledTimes(1);
    const prompt = onAskAi.mock.calls[0][0] as string;
    // 当前组合必须原样带进去，模型才知道用户选的是什么。
    expect(prompt).toContain("当前是「Proxy 模式」+「智能」");
    // 结构固定：先接管方式、再流量范围，两种情况分别说清楚。
    expect(prompt).toContain("一、接管方式");
    expect(prompt).toContain("二、流量范围");
    // 三个场景少一个都不行：只留章节标题时这条会红。
    expect(prompt).toContain("1. 只需要浏览器能访问网站");
    expect(prompt).toContain("2. 希望 App 也能走");
    expect(prompt).toContain("3. 希望所有软件都能走");
    expect(prompt).toContain("逐个给 App 配代理");
    expect(prompt).toContain("不要出现 HTTP/3、QUIC、分流、规则、DNS 这类词");
  });

  it("Tun + 全局：提示词跟着当前值变", () => {
    const { onAskAi } = renderToggles({
      connectMode: "tun",
      routingMode: "proxy_all",
    });
    fireEvent.click(screen.getByRole("button", { name: "问 AI" }));

    const prompt = onAskAi.mock.calls[0][0] as string;
    expect(prompt).toContain("「Tun 模式」+「全局」");
  });

  it("英文提示词同样带三种场景与流量范围", () => {
    setLanguage("en");
    const { onAskAi } = renderToggles();
    fireEvent.click(screen.getByRole("button", { name: "Ask AI" }));

    const prompt = onAskAi.mock.calls[0][0] as string;
    expect(prompt).toContain("Capture mode");
    expect(prompt).toContain("Traffic scope");
    expect(prompt).toContain("Only the browser needs to reach websites");
    expect(prompt).toContain("configuring proxies one by one");
  });

  it("正在请求授权时不出现「问 AI」", () => {
    renderToggles({ helperPreparing: true });

    expect(screen.queryByRole("button", { name: "问 AI" })).toBeNull();
  });

  it("没有流量范围（routingMode 为 null）时不出现「问 AI」", () => {
    renderToggles({ routingMode: null });

    expect(screen.queryByRole("button", { name: "问 AI" })).toBeNull();
  });

  it("没有传 onAskAi 时不渲染「问 AI」", () => {
    render(
      <StageQuickToggles
        connectMode="system_proxy"
        routingMode="direct"
        connected={false}
        modeLocked={false}
        helperPreparing={false}
        onSetConnectMode={vi.fn(async () => ({ ok: true }))}
        onSetRoutingMode={vi.fn(async () => ({ ok: true }))}
      />,
    );

    expect(screen.queryByRole("button", { name: "问 AI" })).toBeNull();
  });
});

describe("菜单 aria-controls", () => {
  it("仅在展开时指向存在的菜单，两个菜单 id 不冲突", () => {
    renderToggles();
    const modeChip = screen.getByRole("button", { name: "接管方式，当前 Proxy 模式" });
    const scopeChip = screen.getByRole("button", { name: "流量范围，当前 智能" });

    expect(modeChip.getAttribute("aria-controls")).toBeNull();
    expect(scopeChip.getAttribute("aria-controls")).toBeNull();

    fireEvent.click(modeChip);
    const modeId = modeChip.getAttribute("aria-controls");
    expect(modeId).toBeTruthy();
    const modeMenu = screen.getByRole("listbox", { name: "接管方式" });
    expect(modeMenu.id).toBe(modeId);
    expect(document.getElementById(modeId ?? "")).toBe(modeMenu);
    expect(scopeChip.getAttribute("aria-controls")).toBeNull();

    fireEvent.click(scopeChip);
    const scopeId = scopeChip.getAttribute("aria-controls");
    expect(scopeId).toBeTruthy();
    expect(scopeId).not.toBe(modeId);
    const scopeMenu = screen.getByRole("listbox", { name: "流量范围" });
    expect(scopeMenu.id).toBe(scopeId);
    expect(document.getElementById(scopeId ?? "")).toBe(scopeMenu);
    expect(modeChip.getAttribute("aria-controls")).toBeNull();
    expect(document.getElementById(modeId ?? "")).toBeNull();

    fireEvent.click(scopeChip);
    expect(scopeChip.getAttribute("aria-controls")).toBeNull();
    expect(screen.queryByRole("listbox", { name: "流量范围" })).toBeNull();
  });
});

describe("接管方式切换的等待授权", () => {
  it("pending 结果既不报失败，也不播「已切换」", async () => {
    const onSetConnectMode = vi.fn(async () => ({ ok: true, pending: true }));
    renderToggles({ onSetConnectMode });

    fireEvent.click(
      screen.getByRole("button", { name: "接管方式，当前 Proxy 模式" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    fireEvent.click(screen.getByRole("button", { name: "继续" }));

    await waitFor(() => expect(onSetConnectMode).toHaveBeenCalled());
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.queryByText(/已切到/)).toBeNull();
    expect(screen.queryByText(/没能切换到/)).toBeNull();
  });

  it("停连前拒止（restored 为 null）时直接播原因文案", async () => {
    const onSetConnectMode = vi.fn(async () => ({
      ok: false,
      restored: null,
      actualMode: "system_proxy" as const,
      message: "后台组件文件校验失败，只能重新安装 Veyl。",
    }));
    renderToggles({ onSetConnectMode });

    fireEvent.click(
      screen.getByRole("button", { name: "接管方式，当前 Proxy 模式" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    fireEvent.click(screen.getByRole("button", { name: "继续" }));

    expect(
      await screen.findByText("后台组件文件校验失败，只能重新安装 Veyl。"),
    ).toBeTruthy();
    // 库没改过：不套「已回到 Proxy 模式」，也不出现恢复中。
    expect(screen.queryByText(/已回到/)).toBeNull();
    expect(screen.queryByText("正在恢复…")).toBeNull();
  });

  it("有过回滚（restored 为 true）时仍播既有恢复文案，不播 message", async () => {
    const onSetConnectMode = vi.fn(async () => ({
      ok: false,
      restored: true,
      actualMode: "system_proxy" as const,
      message: "后台组件没能注册，可能需要重新安装 Veyl。",
    }));
    renderToggles({ onSetConnectMode });

    fireEvent.click(
      screen.getByRole("button", { name: "接管方式，当前 Proxy 模式" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    fireEvent.click(screen.getByRole("button", { name: "继续" }));

    expect(await screen.findByText(/已回到 Proxy 模式/)).toBeTruthy();
    expect(
      screen.queryByText("后台组件没能注册，可能需要重新安装 Veyl。"),
    ).toBeNull();
  });
});

describe("操作反馈提示", () => {
  function switchToGlobal() {
    fireEvent.click(screen.getByRole("button", { name: "流量范围，当前 智能" }));
    fireEvent.click(screen.getByRole("option", { name: "全局" }));
  }

  it("成功提示保留到 4 秒后才自动消失", async () => {
    vi.useFakeTimers();
    renderToggles();

    switchToGlobal();
    await act(async () => {
      await Promise.resolve();
    });

    expect(screen.getByRole("status").textContent).toContain("已切到全局");
    expect(screen.getByRole("button", { name: "关闭" })).toBeTruthy();
    act(() => {
      vi.advanceTimersByTime(3999);
    });
    expect(screen.queryByText("已切到全局")).toBeTruthy();
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(screen.queryByText("已切到全局")).toBeNull();
  });

  it("成功提示可手动关闭并取消自动消失定时器", async () => {
    vi.useFakeTimers();
    renderToggles();
    await act(async () => {
      await Promise.resolve();
    });
    const setTimeoutSpy = vi.spyOn(window, "setTimeout");
    const clearTimeoutSpy = vi.spyOn(window, "clearTimeout");

    switchToGlobal();
    await act(async () => {
      await Promise.resolve();
    });

    const noticeTimer = noticeTimerId(setTimeoutSpy);
    expect(noticeTimer).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "关闭" }));
    expect(screen.queryByText("已切到全局")).toBeNull();
    expect(clearTimeoutSpy).toHaveBeenCalledWith(noticeTimer);
    act(() => {
      vi.advanceTimersByTime(5000);
    });
    expect(screen.queryByText("已切到全局")).toBeNull();
  });

  it("卸载时清理提示定时器", async () => {
    vi.useFakeTimers();
    const { unmount } = renderToggles();
    await act(async () => {
      await Promise.resolve();
    });
    const setTimeoutSpy = vi.spyOn(window, "setTimeout");
    const clearTimeoutSpy = vi.spyOn(window, "clearTimeout");

    switchToGlobal();
    await act(async () => {
      await Promise.resolve();
    });
    const noticeTimer = noticeTimerId(setTimeoutSpy);
    expect(noticeTimer).toBeDefined();
    unmount();
    expect(clearTimeoutSpy).toHaveBeenCalledWith(noticeTimer);
  });

  it("失败提示不被后续菜单开关和切换静默清掉，新失败替换、新成功覆盖", async () => {
    let call = 0;
    let releaseSecond: (value: { ok: boolean; message?: string }) => void = () => {};
    const onSetRoutingMode = vi.fn(async () => {
      call += 1;
      if (call === 1) return { ok: false, message: "第一次失败" };
      if (call === 2) {
        return new Promise<{ ok: boolean; message?: string }>((resolve) => {
          releaseSecond = resolve;
        });
      }
      return { ok: true };
    });
    renderToggles({ onSetRoutingMode });

    switchToGlobal();
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.getByRole("alert").textContent).toContain("第一次失败");

    fireEvent.click(screen.getByRole("button", { name: "接管方式，当前 Proxy 模式" }));
    expect(screen.getByRole("alert").textContent).toContain("第一次失败");
    fireEvent.click(screen.getByRole("button", { name: "接管方式，当前 Proxy 模式" }));
    expect(screen.getByRole("alert").textContent).toContain("第一次失败");

    switchToGlobal();
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.getByRole("alert").textContent).toContain("第一次失败");

    await act(async () => {
      releaseSecond({ ok: false, message: "第二次失败" });
      await Promise.resolve();
    });
    expect(screen.getByRole("alert").textContent).toContain("第二次失败");
    expect(screen.queryByText("第一次失败")).toBeNull();

    switchToGlobal();
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.getByRole("status").textContent).toContain("已切到全局");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("失败提示可手动关闭", async () => {
    const onSetConnectMode = vi.fn(async () => ({ ok: false, restored: true }));
    renderToggles({ onSetConnectMode });

    fireEvent.click(screen.getByRole("button", { name: "接管方式，当前 Proxy 模式" }));
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    fireEvent.click(screen.getByRole("button", { name: "继续" }));
    await act(async () => {
      await Promise.resolve();
    });

    expect(screen.getByRole("alert").textContent).toContain(
      "没能切换到 Tun 模式，已回到 Proxy 模式。",
    );
    fireEvent.click(screen.getByRole("button", { name: "关闭" }));
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("旧成功提示的定时器不会清掉后续失败提示", async () => {
    vi.useFakeTimers();
    let call = 0;
    const onSetRoutingMode = vi.fn(async () => {
      call += 1;
      return call === 1 ? { ok: true } : { ok: false, message: "第二次失败" };
    });
    renderToggles({ onSetRoutingMode });

    switchToGlobal();
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.getByRole("status").textContent).toContain("已切到全局");
    act(() => {
      vi.advanceTimersByTime(2000);
    });

    switchToGlobal();
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.getByRole("alert").textContent).toContain("第二次失败");
    act(() => {
      vi.advanceTimersByTime(5000);
    });
    expect(screen.getByRole("alert").textContent).toContain("第二次失败");
  });

  it("提示内「关闭」聚焦时自动消失，焦点归还到流量范围 chip", async () => {
    vi.useFakeTimers();
    renderToggles();

    switchToGlobal();
    await act(async () => {
      await Promise.resolve();
    });
    const close = screen.getByRole("button", { name: "关闭" });
    close.focus();
    expect(document.activeElement).toBe(close);

    act(() => {
      vi.advanceTimersByTime(4000);
    });
    expect(screen.queryByText("已切到全局")).toBeNull();
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "流量范围，当前 智能" }),
    );
  });

  it("点「关闭」收起提示时，焦点归还到流量范围 chip", async () => {
    vi.useFakeTimers();
    renderToggles();

    switchToGlobal();
    await act(async () => {
      await Promise.resolve();
    });
    const close = screen.getByRole("button", { name: "关闭" });
    close.focus();
    fireEvent.click(close);

    expect(screen.queryByText("已切到全局")).toBeNull();
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "流量范围，当前 智能" }),
    );
  });

  it("焦点在提示外时，提示自动消失或手动关闭都不抢焦点", async () => {
    vi.useFakeTimers();
    renderToggles();
    render(<input aria-label="其他输入框" />);
    const input = screen.getByRole("textbox", { name: "其他输入框" });

    switchToGlobal();
    await act(async () => {
      await Promise.resolve();
    });
    input.focus();
    expect(document.activeElement).toBe(input);

    act(() => {
      vi.advanceTimersByTime(4000);
    });
    expect(screen.queryByText("已切到全局")).toBeNull();
    expect(document.activeElement).toBe(input);

    switchToGlobal();
    await act(async () => {
      await Promise.resolve();
    });
    input.focus();
    fireEvent.click(screen.getByRole("button", { name: "关闭" }));
    expect(screen.queryByText("已切到全局")).toBeNull();
    expect(document.activeElement).toBe(input);
  });

  it("没有流量范围 chip 时，提示消失后焦点归还到接管方式 chip", async () => {
    vi.useFakeTimers();
    renderToggles({ routingMode: null });

    fireEvent.click(
      screen.getByRole("button", { name: "接管方式，当前 Proxy 模式" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    fireEvent.click(screen.getByRole("button", { name: "继续" }));
    await act(async () => {
      await Promise.resolve();
    });

    const close = screen.getByRole("button", { name: "关闭" });
    close.focus();
    act(() => {
      vi.advanceTimersByTime(4000);
    });

    expect(screen.queryByText(/已切到/)).toBeNull();
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "接管方式，当前 Proxy 模式" }),
    );
  });

  it("失败文案更新复用提示节点时，不移动提示内焦点", async () => {
    let releaseSecond: (value: { ok: boolean; message?: string }) => void = () => {};
    let call = 0;
    const onSetRoutingMode = vi.fn(async () => {
      call += 1;
      if (call === 1) return { ok: false, message: "第一次失败" };
      return new Promise<{ ok: boolean; message?: string }>((resolve) => {
        releaseSecond = resolve;
      });
    });
    renderToggles({ onSetRoutingMode });

    switchToGlobal();
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.getByRole("alert").textContent).toContain("第一次失败");

    switchToGlobal();
    const close = screen.getByRole("button", { name: "关闭" });
    close.focus();
    await act(async () => {
      releaseSecond({ ok: false, message: "第二次失败" });
      await Promise.resolve();
    });

    expect(screen.getByRole("alert").textContent).toContain("第二次失败");
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "关闭" }),
    );
  });

  it("失败提示被成功结果替换且焦点在「报告问题」时，焦点归还到稳定 chip", async () => {
    let releaseSecond: (value: { ok: boolean }) => void = () => {};
    let call = 0;
    const onSetRoutingMode = vi.fn(async () => {
      call += 1;
      if (call === 1) return { ok: false, message: "第一次失败" };
      return new Promise<{ ok: boolean }>((resolve) => {
        releaseSecond = resolve;
      });
    });
    renderToggles({ onSetRoutingMode, onReportProblem: vi.fn() });

    switchToGlobal();
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.getByRole("alert").textContent).toContain("第一次失败");

    switchToGlobal();
    const report = screen.getByRole("button", { name: "报告问题" });
    report.focus();
    await act(async () => {
      releaseSecond({ ok: true });
      await Promise.resolve();
    });

    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByRole("status").textContent).toContain("已切到全局");
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "流量范围，当前 智能" }),
    );
  });

  it("已有成功提示时发起等待授权的切换：旧提示先清掉，pending 结果不播报", async () => {
    let releaseMode: (value: { ok: boolean; pending?: boolean }) => void = () => {};
    const onSetConnectMode = vi.fn(
      async (): Promise<{ ok: boolean; pending?: boolean }> =>
        new Promise<{ ok: boolean; pending?: boolean }>((resolve) => {
          releaseMode = resolve;
        }),
    );
    renderToggles({ onSetConnectMode });

    switchToGlobal();
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.getByRole("status").textContent).toContain("已切到全局");

    fireEvent.click(
      screen.getByRole("button", { name: "接管方式，当前 Proxy 模式" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    fireEvent.click(screen.getByRole("button", { name: "继续" }));

    expect(document.querySelector(".stage-quick__notice")).toBeNull();
    expect(screen.queryByText("已切到全局")).toBeNull();

    await act(async () => {
      releaseMode({ ok: true, pending: true });
      await Promise.resolve();
    });
    expect(document.querySelector(".stage-quick__notice")).toBeNull();
    expect(screen.queryByRole("status")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByText(/已切到/)).toBeNull();
  });

  it("已有失败提示时发起等待授权的切换：失败提示保留到后续结果替换", async () => {
    let releaseMode: (value: { ok: boolean; pending?: boolean }) => void = () => {};
    let routeCall = 0;
    const onSetRoutingMode = vi.fn(async () => {
      routeCall += 1;
      return routeCall === 1
        ? { ok: false, message: "第一次失败" }
        : { ok: true };
    });
    const onSetConnectMode = vi.fn(
      async (): Promise<{ ok: boolean; pending?: boolean }> =>
        new Promise<{ ok: boolean; pending?: boolean }>((resolve) => {
          releaseMode = resolve;
        }),
    );
    renderToggles({ onSetRoutingMode, onSetConnectMode });

    switchToGlobal();
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.getByRole("alert").textContent).toContain("第一次失败");

    fireEvent.click(
      screen.getByRole("button", { name: "接管方式，当前 Proxy 模式" }),
    );
    fireEvent.click(screen.getByRole("option", { name: "Tun 模式" }));
    fireEvent.click(screen.getByRole("button", { name: "继续" }));
    expect(screen.getByRole("alert").textContent).toContain("第一次失败");

    await act(async () => {
      releaseMode({ ok: true, pending: true });
      await Promise.resolve();
    });
    expect(screen.getByRole("alert").textContent).toContain("第一次失败");
    expect(screen.queryByRole("status")).toBeNull();
    expect(screen.queryByText(/已切到/)).toBeNull();

    switchToGlobal();
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByRole("status").textContent).toContain("已切到全局");
  });
});
