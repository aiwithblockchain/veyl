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
    // 整块一个按钮：内部没有嵌套的可点元素。
    expect(cta?.querySelector("a, button")).toBeNull();
    fireEvent.click(cta as HTMLButtonElement);
    expect(onNew).toHaveBeenCalledTimes(1);
  });

  it("有服务器：试用行在上、入口在下", () => {
    const { container } = renderCta({
      trialHint: "还有 2 个免费节点可用，剩 6 天。",
    });
    const hint = container.querySelector(".myservers__trial-hint--rail");
    const cta = container.querySelector(".rail-build");
    expect(hint).not.toBeNull();
    expect(cta).not.toBeNull();
    expect(hint?.nextElementSibling).toBe(cta);
  });

  it("已登录零台：不渲染入口（中间空态已有主按钮）", () => {
    const { container } = renderCta({ servers: [] });
    expect(container.querySelector(".myservers__trial-hint--rail")).toBeNull();
    expect(container.querySelector(".rail-build")).toBeNull();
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

  it("导出页开着：底部实心「新建节点」不渲染，顶部＋仍在", () => {
    const { container } = renderWithMobile({ mobileSelected: true });
    expect(container.querySelector(".rail-build")).toBeNull();
    expect(container.querySelector(".rail__add")).not.toBeNull();
    // 没有主按钮就没有那条分隔线。
    expect(container.querySelector(".rail__action-divider")).toBeNull();
  });

  it("导出页没开：入口行在主按钮上方，两者之间一条分隔线", () => {
    const { container } = renderWithMobile({
      mobileSelected: false,
      onMobile: () => {},
    });
    const row = container.querySelector(".rail__action-row");
    const divider = container.querySelector(".rail__action-divider");
    const cta = container.querySelector(".rail-build");
    expect(row).not.toBeNull();
    expect(divider).not.toBeNull();
    expect(cta).not.toBeNull();
    expect(row?.nextElementSibling).toBe(divider);
    expect(divider?.nextElementSibling).toBe(cta);
  });

  it("导出页没开：底部实心「新建节点」照常渲染", () => {
    const { container } = renderWithMobile({ mobileSelected: false });
    expect(container.querySelector(".rail-build")).not.toBeNull();
  });

  it("分隔线与主按钮的间距收紧到 4，无分隔线时主按钮仍是 8", () => {
    expect(cssRule(".rail__action-divider")).toContain("margin: 4px 8px 0");
    expect(cssRule(".rail__action-divider + .rail-build")).toContain(
      "margin-top: 4px",
    );
    // 只在线后收紧，不改 .rail-build 的默认值。
    expect(cssRule(".rail-build")).toContain("margin-top: 8px");
  });

  it("列表加载中：入口行、分隔线、主按钮都不渲染", () => {
    const { container } = renderWithMobile({ loading: true });
    expect(container.querySelector(".rail__action-row")).toBeNull();
    expect(container.querySelector(".rail__action-divider")).toBeNull();
    expect(container.querySelector(".rail-build")).toBeNull();
  });

  it("选中态有样式：与 .rail-server.is-active 同一套", () => {
    const body = cssRule(".rail__action-row.is-active");
    expect(body).toContain("background: var(--card)");
    expect(body).toContain("box-shadow: inset 2px 0 var(--focus)");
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
    // 抽屉顺序保持既有：新建 ghost 在顶部，入口行不带分隔线。
    expect(container.querySelector(".rail-drawer__new")).not.toBeNull();
    expect(container.querySelector(".rail__action-divider")).toBeNull();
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
