/** @vitest-environment jsdom */
// @ts-expect-error 测试跑在 Node 里；项目 tsconfig 只带浏览器类型（vite/client），没有 @types/node。
import { readFileSync } from "node:fs";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MyServer, MyServerCatalog } from "../agent/bridge";
import { MyServersRail } from "./MyServersRail";

const css = readFileSync("src/styles/app.css", "utf8");

function cssRule(selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const match = new RegExp(`(?:^|\\n)${escaped}\\s*\\{([^}]*)\\}`).exec(css);
  expect(match, `缺少规则 ${selector}`).not.toBeNull();
  return match![1];
}

function server(over: Partial<MyServer> = {}): MyServer {
  return {
    server_id: "srv_1",
    name: "东京 2 · Vultr",
    region: "nrt1",
    plan: "s-1vcpu-1gb",
    state: "active",
    created_at: new Date(0).toISOString(),
    ip: "45.76.20.11", // secret-scan:allow 测试夹具
    port: 8388,
    node_id: "nd_1",
    local_node_id: "local_1",
    hourly_usd: 0.00893,
    monthly_usd: 9,
    daily_price_cents: 30,
    paid_until: null,
    billing_state: "active",
    grace_ends_at: null,
    transfer_gib: 1000,
    traffic_used_bytes: 0,
    traffic_limit_bytes: 0,
    traffic_reset_at: "",
    traffic_state: "ok",
    failure: null,
    ...over,
  };
}

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const CATALOG: MyServerCatalog = {
  regions: [],
  plans: [
    {
      id: "big",
      label: "2 GB",
      hourly_usd: 0.02,
      monthly_usd: 18,
      daily_price_cents: 200,
      transfer_gib: 2000,
    },
    {
      id: "small",
      label: "1 GB",
      hourly_usd: 0.01,
      monthly_usd: 9,
      daily_price_cents: 100,
      transfer_gib: 1000,
    },
    {
      id: "no_region",
      label: "无地区",
      hourly_usd: 0.01,
      monthly_usd: 6,
      daily_price_cents: 50,
      transfer_gib: 500,
      regions: [],
    },
  ],
  currency: "USD",
  updated_at: new Date(0).toISOString(),
};

function renderCta(
  over: {
    servers?: MyServer[];
    catalog?: MyServerCatalog | null;
    signedIn?: boolean;
    accountError?: boolean;
    catalogError?: boolean;
    compact?: boolean;
    trialHint?: string | null;
    loading?: boolean;
    error?: string | null;
    onNew?: () => void;
  } = {},
) {
  const { servers = [server()], ...rest } = over;
  return render(
    <MyServersRail
      servers={servers}
      selectedId={null}
      loading={false}
      catalog={CATALOG}
      onSelect={() => {}}
      onNew={() => {}}
      {...rest}
    />,
  );
}

describe("左栏底部的「新建节点」入口", () => {
  it("有服务器：实心主按钮，点击调用 onNew", () => {
    const onNew = vi.fn();
    const { container } = renderCta({ onNew });
    const cta = container.querySelector<HTMLButtonElement>(".rail-build");
    expect(cta).not.toBeNull();
    expect(cta?.className).toContain("btn");
    expect(cta?.className).toContain("btn--primary");
    expect(cta?.textContent).toContain("新建节点");
    // 标题行不再有同名 ＋：整栏只有列表顶部这一枚建机入口。
    expect(
      Array.from(container.querySelectorAll("button")).filter(
        (button) => button.textContent?.includes("新建节点") || button.getAttribute("aria-label") === "新建节点",
      ),
    ).toHaveLength(1);
    // 整块一个按钮：内部没有嵌套的可点元素。
    expect(cta?.querySelector("a, button")).toBeNull();
    fireEvent.click(cta as HTMLButtonElement);
    expect(onNew).toHaveBeenCalledTimes(1);
  });

  it("有服务器：新建节点在服务器行上方，试用旁注只写倒计时", () => {
    const { container } = renderCta({ trialHint: "试用剩 6 天" });
    const body = container.querySelector(".rail__body");
    const cta = body?.firstElementChild;
    expect(cta?.classList.contains("rail-build")).toBe(true);
    expect(cta?.nextElementSibling?.classList.contains("rail-servers")).toBe(
      true,
    );
    // 试用旁注常驻在滚动区下方，不跟着列表滚；左栏只留倒计时，不带链接。
    const hint = body?.nextElementSibling;
    expect(hint?.classList.contains("myservers__trial-hint--rail")).toBe(true);
    expect(hint?.textContent).toBe("试用剩 6 天");
    expect(hint?.querySelector("button, a")).toBeNull();
    // 主按钮上 8 下 12，与第一张服务器卡片留出正常区块间距（4px 网格）；
    // 左右 8px 与列表内边距同一档，按钮左右缘与服务器卡片齐平。
    // 宽度必须把这两档外边距扣掉：inline-flex 的 100% 不含外边距，会向右溢出。
    const build = cssRule(".rail-build");
    expect(build).toContain("margin: 8px 8px 12px");
    expect(build).toContain("width: calc(100% - 16px)");
    expect(cssRule(".rail-servers")).toContain("padding: 0 8px");
  });

  it("已登录零台：左栏不渲染新建入口", () => {
    const { container } = renderCta({ servers: [] });
    // 0 台时唯一主按钮在中间空态；左栏列表区与标题行都不出现建机入口。
    expect(container.querySelector(".rail-build")).toBeNull();
    expect(container.querySelector(".rail__body")?.textContent).not.toContain(
      "新建节点",
    );
  });

  it("已登录零台：抽屉里同样不渲染新建入口", () => {
    const { container } = renderCta({ servers: [], compact: true });
    fireEvent.click(container.querySelector(".rail__drawer-btn") as HTMLElement);
    expect(container.querySelector(".rail-drawer")).not.toBeNull();
    expect(container.querySelector(".rail-drawer__new")).toBeNull();
  });

  it("未登录：不渲染服务器行与入口，只留一行提示", () => {
    const { container } = renderCta({ servers: [], signedIn: false });
    expect(container.querySelector(".rail-server")).toBeNull();
    expect(container.textContent).toContain("登录后这里会列出你的服务器。");
    expect(container.querySelector(".rail-build")).toBeNull();
  });

  it("未登录且控制面不可达：只显示「连不上」，同样没有入口", () => {
    for (const props of [{ accountError: true }, { catalogError: true }]) {
      const { container, unmount } = render(
        <MyServersRail
          servers={[]}
          selectedId={null}
          loading={false}
          signedIn={false}
          catalog={CATALOG}
          {...props}
          onSelect={() => {}}
          onNew={() => {}}
        />,
      );
      expect(container.textContent).toContain("连不上服务器，稍后再试");
      expect(container.querySelector(".rail-build")).toBeNull();
      unmount();
    }
  });

  it("列表加载中 / 读取失败：入口不出现", () => {
    const loadingView = renderCta({ loading: true });
    expect(loadingView.container.querySelector(".rail-build")).toBeNull();
    loadingView.unmount();

    const errorView = renderCta({ error: "连不上服务器，稍后再试" });
    expect(errorView.container.querySelector(".rail-build")).toBeNull();
  });

  it("compact（抽屉）形态：左栏不出现入口", () => {
    const { container } = renderCta({ compact: true });
    expect(container.querySelector(".rail-build")).toBeNull();
  });
});

function renderRail(servers: MyServer[]) {
  const { container } = render(
    <MyServersRail
      servers={servers}
      selectedId={null}
      loading={false}
      onSelect={() => {}}
      onNew={() => {}}
    />,
  );
  const row = container.querySelector(".rail-server");
  return {
    container,
    ledClass: row?.querySelector(".led")?.className ?? "",
    meta: row?.querySelector(".rail-server__meta")?.textContent ?? "",
  };
}

describe("服务器列表左栏", () => {
  it("未登录且控制面不可达（账户或目录）：给「连不上」而不是登录提示", () => {
    for (const props of [{ accountError: true }, { catalogError: true }]) {
      const { container, unmount } = render(
        <MyServersRail
          servers={[]}
          selectedId={null}
          loading={false}
          signedIn={false}
          {...props}
          onSelect={() => {}}
          onNew={() => {}}
        />,
      );
      expect(container.textContent).toContain("连不上服务器，稍后再试");
      expect(container.textContent).not.toContain("登录后这里会列出你的服务器。");
      expect(container.querySelector('[role="alert"]')).not.toBeNull();
      unmount();
    }
  });

  it("已登录但控制面不可达：仍显示已有服务器行", () => {
    const { container } = render(
      <MyServersRail
        servers={[server()]}
        selectedId={null}
        loading={false}
        accountError
        catalogError
        onSelect={() => {}}
        onNew={() => {}}
      />,
    );
    expect(container.querySelector(".rail-server")).not.toBeNull();
    expect(container.textContent).not.toContain("连不上服务器，稍后再试");
  });

  it("已登录零台且控制面不可达：左栏不写「连不上」，留给中间区", () => {
    const { container } = render(
      <MyServersRail
        servers={[]}
        selectedId={null}
        loading={false}
        accountError
        catalogError
        onSelect={() => {}}
        onNew={() => {}}
      />,
    );
    expect(container.textContent).not.toContain("连不上服务器，稍后再试");
    expect(container.querySelector('[role="alert"]')).toBeNull();
    // 仍保留标题行：左栏不是空白。
    expect(container.textContent).toContain("我的服务器");
  });

  it("日价用等宽数字：金额套 .num，「/天」在数字之外", () => {
    const { container } = render(
      <MyServersRail
        servers={[server()]}
        selectedId={null}
        loading={false}
        onSelect={() => {}}
        onNew={() => {}}
      />,
    );

    const meta = container.querySelector(".rail-server__meta");
    expect(meta?.textContent).toContain("$0.30/天");
    expect(meta?.querySelector(".num")?.textContent).toBe("$0.30");
  });

  it("active 但欠费：点变 is-warn，状态词写「已欠费」", () => {
    const { ledClass, meta } = renderRail([server({ billing_state: "past_due" })]);
    expect(ledClass).toContain("is-warn");
    expect(meta).toContain("已欠费");
  });

  it("停用：点变 is-warn，状态词写「已停用」", () => {
    const { ledClass, meta } = renderRail([server({ billing_state: "expired" })]);
    expect(ledClass).toContain("is-warn");
    expect(meta).toContain("已停用");
  });

  it("进行中的机器不受欠费覆盖：仍是中性点与阶段词", () => {
    const { ledClass, meta } = renderRail([
      server({ state: "installing", billing_state: "pending" }),
    ]);
    expect(ledClass).toContain("is-idle");
    expect(meta).toContain("安装中");
    expect(meta).not.toContain("已欠费");
  });
});

describe("进行中行的计时", () => {
  it("显示从 created_at 起算的总用时，并随时间前进；整张列表只用一个时钟", () => {
    vi.useFakeTimers({ now: new Date(2026, 10, 23, 10, 0, 0) });
    const created_at = new Date(2026, 10, 23, 9, 55, 14).toISOString();
    const { container } = renderRail([
      server({ server_id: "a", state: "installing", created_at }),
      server({ server_id: "b", state: "creating", created_at }),
    ]);

    const meta = container.querySelector(".rail-server__meta");
    expect(meta?.textContent).toContain("安装中 4:46 · nrt1");
    const timer = meta?.querySelector(".num");
    expect(timer?.textContent).toBe("4:46");
    // 计时不进按钮的无障碍名。
    expect(timer?.getAttribute("aria-hidden")).toBe("true");
    // 进行中的行不写「开通中」，也不报日价。
    expect(meta?.textContent).not.toContain("开通中");
    expect(meta?.textContent).not.toContain("$");
    // 两台进行中：仍只有一个每秒时钟。
    expect(vi.getTimerCount()).toBe(1);

    act(() => {
      vi.advanceTimersByTime(75_000);
    });
    const timers = [...container.querySelectorAll(".rail-server__meta .num")];
    expect(timers[0]?.textContent).toBe("6:01");
    expect(timers[1]?.textContent).toBe("6:01");
  });

  it("created_at 无效时不显示计时", () => {
    vi.useFakeTimers({ now: new Date(2026, 10, 23, 10, 0, 0) });
    const { container } = renderRail([
      server({ state: "installing", created_at: "not-a-date" }),
    ]);

    const meta = container.querySelector(".rail-server__meta");
    expect(meta?.textContent).toContain("安装中");
    expect(meta?.querySelector(".num")).toBeNull();
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe("左栏底部的在其它设备上使用", () => {
  function renderWithMobile(over: {
    showMobile?: boolean;
    mobileSelected?: boolean;
    compact?: boolean;
    loading?: boolean;
    error?: string | null;
    disabled?: boolean;
    onMobile?: (trigger: HTMLElement) => void;
  }) {
    return render(
      <MyServersRail
        servers={[server()]}
        selectedId={null}
        loading={over.loading ?? false}
        error={over.error ?? null}
        compact={over.compact ?? false}
        disabled={over.disabled ?? false}
        showMobile={over.showMobile ?? true}
        mobileSelected={over.mobileSelected ?? false}
        onMobile={over.onMobile}
        onSelect={() => {}}
        onNew={() => {}}
      />,
    );
  }

  it("出现时是可点按钮；入口不再有 dialog 语义", () => {
    const onMobile = vi.fn();
    const { container } = renderWithMobile({ onMobile });

    const row = container.querySelector<HTMLButtonElement>(".rail__action-row");
    expect(row).toBeTruthy();
    expect(row?.getAttribute("aria-haspopup")).toBeNull();
    expect(row?.hasAttribute("aria-current")).toBe(false);
    expect(row?.textContent).toBe("在其它设备上使用");
    row?.click();
    expect(onMobile).toHaveBeenCalledTimes(1);
    expect(onMobile.mock.calls[0][0]).toBe(row);
  });

  it("导出页开着：入口行显示选中态（aria-current 与 is-active）", () => {
    const { container } = renderWithMobile({
      mobileSelected: true,
      onMobile: () => {},
    });
    const row = container.querySelector<HTMLButtonElement>(".rail__action-row");
    expect(row?.getAttribute("aria-current")).toBe("page");
    expect(row?.className).toContain("is-active");
  });

  it("导出页开着：新建节点仍在列表顶部，入口行选中", () => {
    const { container } = renderWithMobile({ mobileSelected: true });
    const body = container.querySelector(".rail__body");
    expect(body?.querySelector(".rail-build")).not.toBeNull();
  });

  it("入口在列表下方的 footer 里", () => {
    const { container } = renderWithMobile({
      mobileSelected: false,
      onMobile: () => {},
    });
    const body = container.querySelector(".rail__body");
    const footer = container.querySelector(".rail__footer");
    const row = container.querySelector(".rail__action-row");
    expect(row).not.toBeNull();
    // footer 在滚动区之后，入口行在 footer 里；新建按钮在滚动区最上面。
    expect(body?.nextElementSibling).toBe(footer);
    expect(footer?.querySelector(".rail__action-row")).toBe(row);
    expect(body?.firstElementChild?.classList.contains("rail-build")).toBe(
      true,
    );
  });

  it("列表加载中：入口行与主按钮都不渲染", () => {
    const { container } = renderWithMobile({ loading: true });
    expect(container.querySelector(".rail__action-row")).toBeNull();
    expect(container.querySelector(".rail-build")).toBeNull();
  });

  it("底部 footer：贴边、左栏同底、发丝线分隔；入口行 40px 透明底", () => {
    const { container } = renderWithMobile({ onMobile: () => {} });
    const row = container.querySelector<HTMLButtonElement>(".rail__action-row");
    expect(row?.parentElement?.classList.contains("rail__footer")).toBe(true);
    expect(
      row?.querySelector(".rail__action-row__chevron"),
    ).not.toBeNull();
    const footer = cssRule(".rail__footer");
    expect(footer).toContain("border-top: 1px solid var(--hair-strong)");
    // 与左栏同底：导航层 --rail 比内容 --canvas 压深一档，卡片 --card 再高一级。
    expect(footer).toContain("background: var(--rail)");
    expect(cssRule(".rail")).toContain("background: var(--rail)");
    expect(cssRule(".activity")).toContain("background: var(--rail)");
    // 抽屉是窄窗下的导航层，同铺 --rail，footer 才不会露出一块异色底。
    expect(cssRule(".rail-drawer")).toContain("background: var(--rail)");
    expect(css).toContain("--rail: #E9E8E3");
    expect(css).toContain("--rail: #1E2126");
    expect(footer).toContain("padding: 8px 0");
    expect(footer).toContain("margin: 0 -16px -16px");
    const body = cssRule(".rail__action-row");
    expect(body).toContain("height: 40px");
    // 左右内边距在行上：悬停背景横贯左栏，文字左对齐 34px、右侧 24px。
    expect(body).toContain("padding: 0 24px 0 34px");
    expect(body).toContain("background: transparent");
    expect(body).toContain("color: var(--ink)");
    expect(body).toContain("font-size: 13px");
    expect(body).toContain("font-weight: 500");
    expect(body).not.toContain("background: var(--card)");
    expect(body).not.toContain("border-radius");
    expect(body).not.toContain("--line-strong");
    // 电话图标与文字同色；chevron 弱一档。
    expect(cssRule(".rail__new-row__icon")).toContain("color: inherit");
    expect(cssRule(".rail__action-row__chevron")).toContain(
      "color: var(--ink-3)",
    );
    // 英文文案更长：标签单行省略，不撑破整宽行。
    const label = cssRule(".rail__action-row__label");
    expect(label).toContain("white-space: nowrap");
    expect(label).toContain("text-overflow: ellipsis");
    expect(label).toContain("overflow: hidden");
    expect(label).toContain("min-width: 0");
  });

  it("选中态只有 2px 左竖条，不铺卡片底", () => {
    const body = cssRule(".rail__action-row.is-active");
    expect(body).toContain("box-shadow: inset 2px 0 var(--focus)");
    expect(body).toContain("background: transparent");
    expect(body).not.toContain("background: var(--card)");
    expect(body).toContain("color: var(--ink)");
    expect(body).toContain("font-weight: 600");
  });

  it("抽屉模式：入口在抽屉里，点了先关抽屉再打开导出页", () => {
    const onMobile = vi.fn();
    const { container } = renderWithMobile({ compact: true, onMobile });

    // 没开抽屉时只有计数按钮，不渲染这一行。
    expect(container.querySelector(".rail__action-row")).toBeNull();
    fireEvent.click(container.querySelector(".rail__drawer-btn") as HTMLElement);

    const row = container.querySelector<HTMLButtonElement>(".rail__action-row");
    expect(row).toBeTruthy();
    expect(row?.textContent).toBe("在其它设备上使用");
    // 抽屉顺序保持既有：新建 ghost 在顶部，入口行在抽屉底部 footer 里（上方发丝线）。
    expect(container.querySelector(".rail-drawer__new")).not.toBeNull();
    expect(row?.parentElement?.classList.contains("rail__footer")).toBe(true);
    // 抽屉 footer 贴边，行内边距与抽屉文本对齐。
    expect(cssRule(".rail-drawer .rail__footer")).toContain("padding: 8px 0");
    expect(cssRule(".rail-drawer .rail__action-row")).toContain(
      "padding: 0 24px",
    );
    // fireEvent 才会把随后的重渲染刷进 act：原生 .click() 读不到关闭结果。
    fireEvent.click(row as HTMLElement);
    expect(onMobile).toHaveBeenCalledTimes(1);
    expect(onMobile.mock.calls[0][0]).toBe(row);
    // 抽屉是遮罩层：不关掉会盖住刚打开的导出页。
    expect(container.querySelector(".rail-drawer")).toBeNull();
  });

  it("抽屉模式：加载中或读取失败时抽屉里也不出现", () => {
    for (const over of [{ loading: true }, { error: "down" }]) {
      const { container } = renderWithMobile({
        compact: true,
        onMobile: () => {},
        ...over,
      });
      fireEvent.click(container.querySelector(".rail__drawer-btn") as HTMLElement);
      expect(container.querySelector(".rail__action-row")).toBeNull();
      cleanup();
    }
  });

  it("列表加载中或读取失败时不出现", () => {
    expect(
      renderWithMobile({ loading: true, onMobile: () => {} }).container.querySelector(
        ".rail__action-row",
      ),
    ).toBeNull();
    cleanup();
    expect(
      renderWithMobile({ error: "down", onMobile: () => {} }).container.querySelector(
        ".rail__action-row",
      ),
    ).toBeNull();
  });

  it("向导锁定时保留但禁用", () => {
    const { container } = renderWithMobile({
      disabled: true,
      onMobile: () => {},
    });
    const row = container.querySelector<HTMLButtonElement>(".rail__action-row");
    expect(row?.disabled).toBe(true);
  });
});

describe("窄窗抽屉：焦点陷阱、Esc 与焦点归还", () => {
  function renderCompact(
    over: {
      servers?: MyServer[];
      onSelect?: (serverId: string) => void;
      onNew?: () => void;
      onMobile?: (trigger: HTMLElement) => void;
      onSync?: () => void;
    } = {},
  ) {
    const view = render(
      <MyServersRail
        servers={over.servers ?? [server()]}
        selectedId={null}
        loading={false}
        compact
        catalog={CATALOG}
        showMobile={over.onMobile !== undefined}
        onMobile={over.onMobile}
        onSync={over.onSync}
        onSelect={over.onSelect ?? (() => {})}
        onNew={over.onNew ?? (() => {})}
      />,
    );
    const trigger = view.container.querySelector<HTMLButtonElement>(
      ".rail__drawer-btn",
    ) as HTMLButtonElement;
    return { ...view, trigger };
  }

  it("触发按钮 aria-controls 指向抽屉 id；打开后焦点进入第一个可聚焦控件", () => {
    const { container, trigger } = renderCompact();
    expect(trigger.getAttribute("aria-controls")).toBe("rail-drawer");
    expect(trigger.getAttribute("aria-expanded")).toBe("false");

    fireEvent.click(trigger);

    expect(trigger.getAttribute("aria-expanded")).toBe("true");
    const drawer = container.querySelector<HTMLElement>(".rail-drawer");
    expect(drawer?.id).toBe("rail-drawer");
    expect(drawer?.getAttribute("role")).toBe("dialog");
    expect(drawer?.getAttribute("aria-modal")).toBe("true");
    // 没有 onSync 时首个可聚焦控件是抽屉头的关闭按钮。
    expect(document.activeElement?.getAttribute("aria-label")).toBe(
      "关闭服务器列表",
    );
    expect(drawer?.contains(document.activeElement)).toBe(true);
  });

  it("Tab 从末尾循环到第一个，Shift+Tab 从第一个循环到末尾，焦点不逃出抽屉", () => {
    const { container, trigger } = renderCompact();
    fireEvent.click(trigger);
    const drawer = container.querySelector<HTMLElement>(".rail-drawer")!;
    const focusables = Array.from(
      drawer.querySelectorAll<HTMLElement>("button:not([disabled])"),
    );
    expect(focusables.length).toBeGreaterThan(1);
    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    expect(document.activeElement).toBe(first);

    last.focus();
    fireEvent.keyDown(document, { key: "Tab" });
    expect(document.activeElement).toBe(first);
    expect(drawer.contains(document.activeElement)).toBe(true);

    first.focus();
    fireEvent.keyDown(document, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(last);
    expect(drawer.contains(document.activeElement)).toBe(true);
  });

  it("Esc 关闭抽屉并把焦点还给触发按钮，且不传给宿主 Esc 监听", () => {
    const hostEsc = vi.fn();
    window.addEventListener("keydown", hostEsc);
    try {
      const { container, trigger } = renderCompact();
      fireEvent.click(trigger);
      const drawer = container.querySelector<HTMLElement>(".rail-drawer")!;

      fireEvent.keyDown(drawer, { key: "Escape" });

      expect(container.querySelector(".rail-drawer")).toBeNull();
      expect(document.activeElement).toBe(trigger);
      expect(hostEsc).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener("keydown", hostEsc);
    }
  });

  it("IME 组合态的 Esc 不关闭抽屉", () => {
    const { container, trigger } = renderCompact();
    fireEvent.click(trigger);
    const drawer = container.querySelector<HTMLElement>(".rail-drawer")!;

    const composing = new KeyboardEvent("keydown", {
      key: "Escape",
      bubbles: true,
      cancelable: true,
    });
    Object.defineProperty(composing, "isComposing", { value: true });
    act(() => {
      drawer.dispatchEvent(composing);
    });
    expect(container.querySelector(".rail-drawer")).not.toBeNull();

    fireEvent.keyDown(drawer, { key: "Escape", keyCode: 229 });
    expect(container.querySelector(".rail-drawer")).not.toBeNull();

    // 组合结束后正常 Esc 仍能关闭。
    fireEvent.keyDown(drawer, { key: "Escape" });
    expect(container.querySelector(".rail-drawer")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it("关闭按钮与背景点击关闭后焦点都回到触发按钮", () => {
    const closeView = renderCompact();
    fireEvent.click(closeView.trigger);
    const close = closeView.container.querySelector<HTMLButtonElement>(
      '.rail-drawer button[aria-label="关闭服务器列表"]',
    );
    fireEvent.click(close!);
    expect(closeView.container.querySelector(".rail-drawer")).toBeNull();
    expect(document.activeElement).toBe(closeView.trigger);
    cleanup();

    const backdropView = renderCompact();
    fireEvent.click(backdropView.trigger);
    fireEvent.mouseDown(
      backdropView.container.querySelector(".rail-drawer-backdrop")!,
    );
    expect(backdropView.container.querySelector(".rail-drawer")).toBeNull();
    expect(document.activeElement).toBe(backdropView.trigger);
  });

  it("抽屉内选服务器行 / 新建 / 入口：既有回调照常，关闭后焦点归还", () => {
    const onSelect = vi.fn();
    const selectView = renderCompact({ onSelect });
    fireEvent.click(selectView.trigger);
    fireEvent.click(
      selectView.container.querySelector(".rail-drawer .rail-server")!,
    );
    expect(onSelect).toHaveBeenCalledWith("srv_1");
    expect(selectView.container.querySelector(".rail-drawer")).toBeNull();
    expect(document.activeElement).toBe(selectView.trigger);
    cleanup();

    const onNew = vi.fn();
    const newView = renderCompact({ onNew });
    fireEvent.click(newView.trigger);
    fireEvent.click(newView.container.querySelector(".rail-drawer__new")!);
    expect(onNew).toHaveBeenCalledTimes(1);
    expect(newView.container.querySelector(".rail-drawer")).toBeNull();
    expect(document.activeElement).toBe(newView.trigger);
    cleanup();

    const onMobile = vi.fn();
    const mobileView = renderCompact({ onMobile });
    fireEvent.click(mobileView.trigger);
    const row = mobileView.container.querySelector<HTMLButtonElement>(
      ".rail-drawer .rail__action-row",
    )!;
    fireEvent.click(row);
    expect(onMobile).toHaveBeenCalledWith(row);
    expect(mobileView.container.querySelector(".rail-drawer")).toBeNull();
    expect(document.activeElement).toBe(mobileView.trigger);
  });

  it("compact 切回停靠态会关闭抽屉，再回 compact 不自动重开", () => {
    const props = {
      servers: [server()],
      selectedId: null,
      loading: false,
      catalog: CATALOG,
      onSelect: () => {},
      onNew: () => {},
    };
    const { container, rerender } = render(<MyServersRail {...props} compact />);
    fireEvent.click(container.querySelector(".rail__drawer-btn")!);
    expect(container.querySelector(".rail-drawer")).not.toBeNull();

    rerender(<MyServersRail {...props} compact={false} />);
    expect(container.querySelector(".rail-drawer")).toBeNull();

    rerender(<MyServersRail {...props} compact />);
    expect(container.querySelector(".rail-drawer")).toBeNull();
  });

  it("抽屉打开时 signedIn 变 false：卸载抽屉、Tab 不再被拦截，恢复登录不自动重开", () => {
    const props = {
      servers: [server()],
      selectedId: null,
      loading: false,
      compact: true,
      catalog: CATALOG,
      onSelect: () => {},
      onNew: () => {},
    };
    const { container, rerender } = render(
      <MyServersRail {...props} signedIn />,
    );
    fireEvent.click(container.querySelector(".rail__drawer-btn")!);
    const drawer = container.querySelector<HTMLElement>(".rail-drawer")!;
    expect(document.activeElement).toBe(
      drawer.querySelector<HTMLElement>("button:not([disabled])"),
    );

    rerender(<MyServersRail {...props} signedIn={false} />);
    expect(container.querySelector(".rail-drawer")).toBeNull();

    // trap 已随抽屉关闭：外部按钮上的 Tab 不被 preventDefault，焦点不被抓回。
    const outside = document.createElement("button");
    document.body.appendChild(outside);
    outside.focus();
    expect(fireEvent.keyDown(outside, { key: "Tab" })).toBe(true);
    expect(document.activeElement).toBe(outside);
    outside.remove();

    rerender(<MyServersRail {...props} signedIn />);
    expect(container.querySelector(".rail__drawer-btn")).not.toBeNull();
    expect(container.querySelector(".rail-drawer")).toBeNull();
  });
});

describe("云服务商侧已删除的机器", () => {
  it("左栏副行不报日价：已经不扣费了", () => {
    const { container } = renderCta({
      servers: [server({ provider_gone: true })],
    });
    const row = container.querySelector(".rail-server") as HTMLElement;
    expect(row.textContent).toContain("东京 2 · Vultr");
    expect(row.textContent).not.toContain("$");
    expect(row.textContent).not.toContain("/天");
    // 状态词点明「云服务商已删除」，状态点按异常画琥珀，不是绿点。
    expect(row.textContent).toContain("云服务商已删除");
    expect(row.querySelector(".led")?.className).toContain("is-warn");
  });

  it("正常机器照常报日价", () => {
    const { container } = renderCta();
    const row = container.querySelector(".rail-server") as HTMLElement;
    expect(row.textContent).toContain("$0.30");
    expect(row.textContent).toContain("/天");
  });
});
