/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setLanguage } from "../i18n";
import { StageQuickToggles } from "./StageQuickToggles";

afterEach(() => {
  cleanup();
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
  render(<StageQuickToggles {...props} />);
  return { onAskAi };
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
