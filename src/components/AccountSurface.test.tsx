/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ComponentProps } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  AgentBridge,
  BillingLedger,
  MyServer,
  MyServerAccount,
  MyServerTopup,
  MyServerWallet,
} from "../agent/bridge";
import { AccountSurface } from "./AccountSurface";

afterEach(() => {
  cleanup();
  window.sessionStorage.clear();
});

const WALLET: MyServerWallet = {
  balance_cents: 920,
  currency: "USD",
  denominations_cents: [600, 1000, 2500, 5000, 10000],
  updated_at: new Date(0).toISOString(),
};

const ACCOUNT: MyServerAccount = {
  logged_in: true,
  email: "buyer@example.com",
  account_id: "acct_1",
  device_id: "dev_1",
  account_kind: "email",
  session_expires_at: null,
};

const TOPUP: MyServerTopup = {
  topup_id: "top_1",
  checkout_url: "https://pay.example.com/session/abc",
  denomination_cents: 1000,
};

const LEDGER: BillingLedger = {
  balance_cents: 11806,
  currency: "USD",
  window_days: 30,
  truncated: false,
  totals: { topup_cents: 12000, charge_cents: 294 },
  entries: [
    {
      id: "e1",
      kind: "topup",
      amount_cents: 12000,
      at: Date.UTC(2026, 10, 5, 12),
      server: null,
      note: null,
    },
    {
      id: "e2",
      kind: "machine_day",
      amount_cents: -20,
      at: Date.UTC(2026, 10, 4, 12),
      server: { id: "srv_1", name: "新加坡 1", plan: "s-1vcpu-1gb", region: "sgp1" },
      note: null,
    },
  ],
};

function makeBridge(
  overrides: Partial<Record<keyof AgentBridge, unknown>> = {},
): AgentBridge {
  return {
    myServerBillingLedger: vi.fn(async () => LEDGER),
    ...overrides,
  } as unknown as AgentBridge;
}

function renderSurface(
  over: Partial<ComponentProps<typeof AccountSurface>> = {},
) {
  const props: ComponentProps<typeof AccountSurface> = {
    open: true,
    bridge: makeBridge(),
    account: ACCOUNT,
    wallet: WALLET,
    onTopUp: async () => TOPUP,
    onClose: () => {},
    ...over,
  };
  return render(<AccountSurface {...props} />);
}

describe("账户弹层", () => {
  it("邮箱、余额、充值块与账单都在同一层", async () => {
    const force = vi.fn();
    renderSurface({ onForceRefresh: force });

    expect(screen.getByRole("dialog", { name: "账户" })).toBeTruthy();
    const email = screen.getByText("buyer@example.com");
    expect(email.getAttribute("title")).toBe("buyer@example.com");

    const amount = screen.getByText("$9.20");
    expect(amount.className).toContain("account-surface__amount");
    expect(amount.className).toContain("num");

    fireEvent.click(screen.getByRole("button", { name: "刷新" }));
    expect(force).toHaveBeenCalledTimes(1);

    // 充值默认收起：先点主按钮，档位才出现。
    const topup = screen.getByRole("button", { name: "充值" });
    expect(topup.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(topup);
    expect(topup.getAttribute("aria-expanded")).toBe("true");
    for (const name of ["$6", "$10", "$25", "$50", "$100"]) {
      expect(screen.getByRole("button", { name }), name).toBeTruthy();
    }
    expect(screen.getByRole("button", { name: /明细/ })).toBeTruthy();
  });

  it("打开就刷新一次余额（走门禁），未登录不发", () => {
    const refresh = vi.fn();
    const first = renderSurface({ onRefreshWallet: refresh });
    expect(refresh).toHaveBeenCalledTimes(1);
    expect(refresh).toHaveBeenCalledWith("open_settings");
    first.unmount();

    const gated = vi.fn();
    renderSurface({
      account: { ...ACCOUNT, logged_in: false, email: null },
      onRefreshWallet: gated,
    });
    expect(gated).not.toHaveBeenCalled();
  });

  it("复制邮箱：写剪贴板、短暂显示「已复制」，2 秒后恢复", async () => {
    vi.useFakeTimers();
    try {
      const writeText = vi.fn(async () => {});
      Object.defineProperty(navigator, "clipboard", {
        configurable: true,
        value: { writeText },
      });
      renderSurface();

      await act(async () => {
        fireEvent.click(screen.getByRole("button", { name: "复制" }));
      });
      expect(writeText).toHaveBeenCalledWith("buyer@example.com");
      expect(screen.getByRole("button", { name: "已复制" })).toBeTruthy();

      act(() => {
        vi.advanceTimersByTime(2000);
      });
      expect(screen.getByRole("button", { name: "复制" })).toBeTruthy();
    } finally {
      vi.useRealTimers();
    }
  });

  it("推荐码：显示自己的码、可复制，2 秒后恢复", async () => {
    vi.useFakeTimers();
    try {
      const writeText = vi.fn(async () => {});
      Object.defineProperty(navigator, "clipboard", {
        configurable: true,
        value: { writeText },
      });
      renderSurface({ wallet: { ...WALLET, referral_code: "ref_abc234de" } });

      expect(screen.getByText("我的邀请码")).toBeTruthy();
      expect(screen.getByText("ref_abc234de")).toBeTruthy();
      expect(
        screen.getByText(
          "好友用你的码付款后，你得 $2.10（最低档 7 天），好友得 $0.30（最低档 1 天）",
        ),
      ).toBeTruthy();

      await act(async () => {
        fireEvent.click(screen.getByRole("button", { name: "复制邀请码" }));
      });
      expect(writeText).toHaveBeenCalledWith("ref_abc234de");
      expect(screen.getByText("已复制")).toBeTruthy();

      act(() => {
        vi.advanceTimersByTime(2000);
      });
      expect(screen.getByRole("button", { name: "复制邀请码" }).textContent).toBe("复制");
    } finally {
      vi.useRealTimers();
    }
  });

  it("复制推荐码失败：提示手动选择，码值可整体选中且不崩", async () => {
    const writeText = vi.fn(async () => {
      throw new Error("denied");
    });
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    renderSurface({ wallet: { ...WALLET, referral_code: "ref_abc234de" } });

    fireEvent.click(screen.getByRole("button", { name: "复制邀请码" }));
    expect(await screen.findByText("复制失败，请手动选择")).toBeTruthy();
    expect(screen.getByText("ref_abc234de").className).toContain("is-selectable");
  });

  it("没有推荐码（旧 Host / 匿名账户）不渲染推荐码这一段", () => {
    renderSurface();
    expect(screen.queryByText("我的邀请码")).toBeNull();
  });

  it("referral_bindable 缺省或 false 时充值面板里没有邀请码入口", () => {
    const missing = renderSurface();
    fireEvent.click(screen.getByRole("button", { name: "充值" }));
    expect(screen.queryByRole("button", { name: "有好友的邀请码？" })).toBeNull();
    missing.unmount();

    renderSurface({
      wallet: { ...WALLET, referral_code: "ref_abc234de", referral_bindable: false },
    });
    fireEvent.click(screen.getByRole("button", { name: "充值" }));
    expect(screen.queryByRole("button", { name: "有好友的邀请码？" })).toBeNull();
  });

  it("可绑定时入口在充值面板内，输入框只在邀请码块里展开", () => {
    renderSurface({ wallet: { ...WALLET, referral_bindable: true } });
    fireEvent.click(screen.getByRole("button", { name: "充值" }));

    const toggle = screen.getByRole("button", { name: "有好友的邀请码？" });
    const panel = document.getElementById("account-topup") as HTMLElement;
    expect(panel.contains(toggle)).toBe(true);
    const block = toggle.closest(".account-surface__topup-invite") as HTMLElement;
    expect(block).toBeTruthy();
    // 默认收起：块里没有输入框，别处也没有。
    expect(screen.queryByRole("textbox", { name: "邀请码" })).toBeNull();

    fireEvent.click(toggle);
    const input = screen.getByRole("textbox", { name: "邀请码" });
    expect(block.contains(input)).toBe(true);
    // 邀请码块在档位之前。
    const grid = panel.querySelector(".myservers-topup__grid") as HTMLElement;
    expect(
      block.compareDocumentPosition(grid) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
  });

  it("补绑输入为空时按钮禁用，填写后可用", () => {
    renderSurface({ wallet: { ...WALLET, referral_bindable: true } });
    fireEvent.click(screen.getByRole("button", { name: "充值" }));
    fireEvent.click(screen.getByRole("button", { name: "有好友的邀请码？" }));
    const button = screen.getByRole("button", { name: "绑定" }) as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    // 金额页的安静入口保持幽灵按钮。
    expect(button.className).toContain("btn--ghost");

    fireEvent.change(screen.getByRole("textbox", { name: "邀请码" }), {
      target: { value: "ref_azv8w7yp" },
    });
    expect(button.disabled).toBe(false);
  });

  it("补绑成功：显示已绑定、刷新钱包并收起输入框", async () => {
    const bind = vi.fn(async () => ({ status: "bound" as const }));
    const force = vi.fn();
    renderSurface({
      bridge: makeBridge({ myServerReferralBind: bind }),
      wallet: { ...WALLET, referral_bindable: true },
      onForceRefresh: force,
    });

    fireEvent.click(screen.getByRole("button", { name: "充值" }));
    fireEvent.click(screen.getByRole("button", { name: "有好友的邀请码？" }));
    fireEvent.change(screen.getByRole("textbox", { name: "邀请码" }), {
      target: { value: " ref_azv8w7yp " },
    });
    fireEvent.click(screen.getByRole("button", { name: "绑定" }));

    expect(
      await screen.findByText("已绑定邀请码，双方各得 $0.30（付款时到账）"),
    ).toBeTruthy();
    expect(bind).toHaveBeenCalledWith("ref_azv8w7yp");
    expect(force).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("textbox", { name: "邀请码" })).toBeNull();
  });

  it("补绑成功后被刷新的钱包回收入口：已绑定文案留在邀请码块里", async () => {
    const base: ComponentProps<typeof AccountSurface> = {
      open: true,
      bridge: makeBridge({
        myServerReferralBind: vi.fn(async () => ({ status: "bound" as const })),
      }),
      account: ACCOUNT,
      onTopUp: async () => TOPUP,
      onClose: () => {},
    };
    const view = render(
      <AccountSurface {...base} wallet={{ ...WALLET, referral_bindable: true }} />,
    );

    fireEvent.click(screen.getByRole("button", { name: "充值" }));
    fireEvent.click(screen.getByRole("button", { name: "有好友的邀请码？" }));
    fireEvent.change(screen.getByRole("textbox", { name: "邀请码" }), {
      target: { value: "ref_azv8w7yp" },
    });
    fireEvent.click(screen.getByRole("button", { name: "绑定" }));
    const bound = await screen.findByText("已绑定邀请码，双方各得 $0.30（付款时到账）");
    expect(screen.queryByRole("textbox", { name: "邀请码" })).toBeNull();
    // 结果行在邀请码块下面（不是散在面板别处）。
    expect(bound.closest(".account-surface__topup-invite")).toBeTruthy();

    // 钱包刷新后 referral_bindable 变 false（这里用字段缺失的旧 Host 形态）。
    view.rerender(<AccountSurface {...base} wallet={WALLET} />);
    expect(screen.getByText("已绑定邀请码，双方各得 $0.30（付款时到账）")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "有好友的邀请码？" })).toBeNull();
    expect(screen.queryByRole("textbox", { name: "邀请码" })).toBeNull();
  });

  it("补绑失败：invalid / not_eligible 各自显示文案，输入框保留", async () => {
    for (const [status, copy] of [
      ["invalid", "邀请码无效"],
      ["not_eligible", "这个账号已经绑定过邀请码"],
    ] as const) {
      const force = vi.fn();
      const view = renderSurface({
        bridge: makeBridge({
          myServerReferralBind: vi.fn(async () => ({ status })),
        }),
        wallet: { ...WALLET, referral_bindable: true },
        onForceRefresh: force,
      });
      fireEvent.click(screen.getByRole("button", { name: "充值" }));
      fireEvent.click(screen.getByRole("button", { name: "有好友的邀请码？" }));
      fireEvent.change(screen.getByRole("textbox", { name: "邀请码" }), {
        target: { value: "ref_bad" },
      });
      fireEvent.click(screen.getByRole("button", { name: "绑定" }));

      expect(await screen.findByText(copy)).toBeTruthy();
      expect(screen.getByRole("textbox", { name: "邀请码" })).toBeTruthy();
      // not_eligible 说明这个账号已经不能绑，入口该随刷新消失。
      expect(force).toHaveBeenCalledTimes(status === "not_eligible" ? 1 : 0);
      view.unmount();
    }
  });

  it("换账户后补绑表单与结果清空", async () => {
    const base: ComponentProps<typeof AccountSurface> = {
      open: true,
      bridge: makeBridge({
        myServerReferralBind: vi.fn(async () => ({ status: "invalid" as const })),
      }),
      wallet: { ...WALLET, referral_bindable: true },
      onTopUp: async () => TOPUP,
      onClose: () => {},
    };
    const view = render(<AccountSurface {...base} account={ACCOUNT} />);

    fireEvent.click(screen.getByRole("button", { name: "充值" }));
    fireEvent.click(screen.getByRole("button", { name: "有好友的邀请码？" }));
    fireEvent.change(screen.getByRole("textbox", { name: "邀请码" }), {
      target: { value: "ref_bad" },
    });
    fireEvent.click(screen.getByRole("button", { name: "绑定" }));
    expect(await screen.findByText("邀请码无效")).toBeTruthy();

    view.rerender(
      <AccountSurface {...base} account={{ ...ACCOUNT, account_id: "acct_2" }} />,
    );
    expect(screen.queryByText("邀请码无效")).toBeNull();
    expect(screen.queryByRole("textbox", { name: "邀请码" })).toBeNull();
    expect(screen.getByRole("button", { name: "有好友的邀请码？" })).toBeTruthy();
  });

  it("补绑限流：429 + bind_rate_limited 显示「太频繁」，其它错误走通用失败", async () => {
    const limited = vi.fn(async () => {
      throw { code: "RATE_LIMITED", details: { reason: "bind_rate_limited" } };
    });
    const first = renderSurface({
      bridge: makeBridge({ myServerReferralBind: limited }),
      wallet: { ...WALLET, referral_bindable: true },
    });
    fireEvent.click(screen.getByRole("button", { name: "充值" }));
    fireEvent.click(screen.getByRole("button", { name: "有好友的邀请码？" }));
    fireEvent.change(screen.getByRole("textbox", { name: "邀请码" }), {
      target: { value: "ref_abc" },
    });
    fireEvent.click(screen.getByRole("button", { name: "绑定" }));

    expect(await screen.findByText("操作太频繁，稍后再试")).toBeTruthy();
    expect(screen.queryByText("绑定没成功，稍后再试")).toBeNull();
    first.unmount();

    // 服务端不会返回 disabled（入口不渲染）；真到了这里、或其它错误，都按通用失败处理。
    for (const bind of [
      vi.fn(async () => ({ status: "disabled" as const })),
      vi.fn(async () => {
        throw { code: "INTERNAL", message: "" };
      }),
    ]) {
      const view = renderSurface({
        bridge: makeBridge({ myServerReferralBind: bind }),
        wallet: { ...WALLET, referral_bindable: true },
      });
      fireEvent.click(screen.getByRole("button", { name: "充值" }));
      fireEvent.click(screen.getByRole("button", { name: "有好友的邀请码？" }));
      fireEvent.change(screen.getByRole("textbox", { name: "邀请码" }), {
        target: { value: "ref_abc" },
      });
      fireEvent.click(screen.getByRole("button", { name: "绑定" }));
      expect(await screen.findByText("绑定没成功，稍后再试")).toBeTruthy();
      view.unmount();
    }
  });

  it("补绑进行中：按钮禁用、输入框只读", async () => {
    let resolve!: (value: { status: "bound" }) => void;
    const pending = new Promise<{ status: "bound" }>((done) => {
      resolve = done;
    });
    renderSurface({
      bridge: makeBridge({ myServerReferralBind: vi.fn(() => pending) }),
      wallet: { ...WALLET, referral_bindable: true },
    });

    fireEvent.click(screen.getByRole("button", { name: "充值" }));
    fireEvent.click(screen.getByRole("button", { name: "有好友的邀请码？" }));
    const input = screen.getByRole("textbox", {
      name: "邀请码",
    }) as HTMLInputElement;
    fireEvent.change(input, { target: { value: "ref_abc" } });
    fireEvent.click(screen.getByRole("button", { name: "绑定" }));

    const button = screen.getByRole("button", { name: "绑定" }) as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    expect(input.readOnly).toBe(true);

    await act(async () => {
      resolve({ status: "bound" });
    });
    expect(
      await screen.findByText("已绑定邀请码，双方各得 $0.30（付款时到账）"),
    ).toBeTruthy();
  });

  it("余额读取中显示「读取中」，失败显示同一句话与重试", () => {
    const first = renderSurface({ wallet: null, walletLoading: true });
    expect(screen.getByText("读取中")).toBeTruthy();
    first.unmount();

    const retry = vi.fn();
    renderSurface({ wallet: null, walletError: "down", onRefreshWallet: retry });
    expect(screen.getByText(/余额暂时读不到。/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(retry).toHaveBeenLastCalledWith("retry");
  });

  it("已有旧值、刷新失败：金额保留并写「没刷新成功」", () => {
    renderSurface({ walletStale: true });
    expect(screen.getByText("$9.20")).toBeTruthy();
    expect(screen.getByText("没刷新成功，显示的是上次的余额。")).toBeTruthy();
  });

  it("刷新中：「刷新中」并禁用刷新按钮", () => {
    renderSurface({ walletRefreshing: true });
    const busy = screen.getByRole("button", { name: "刷新中" }) as HTMLButtonElement;
    expect(busy.disabled).toBe(true);
  });

  it("没有接线时余额退化为 —，不崩", () => {
    renderSurface({ wallet: null, walletLoading: false });
    expect(screen.getByText("—")).toBeTruthy();
  });

  it("钱包没读到：不渲染充值区，充值按钮禁用；读到后恢复", () => {
    const base: ComponentProps<typeof AccountSurface> = {
      open: true,
      bridge: makeBridge(),
      account: ACCOUNT,
      wallet: null,
      onTopUp: async () => TOPUP,
      onClose: () => {},
    };
    const view = render(<AccountSurface {...base} />);

    const topup = screen.getByRole("button", { name: "充值" }) as HTMLButtonElement;
    expect(topup.disabled).toBe(true);
    expect(topup.getAttribute("aria-controls")).toBeNull();
    expect(document.getElementById("account-topup")).toBeNull();
    expect(document.querySelector(".myservers-topup__grid")).toBeNull();
    expect(screen.queryByText(/整美元/)).toBeNull();

    view.rerender(<AccountSurface {...base} wallet={WALLET} />);
    const restored = screen.getByRole("button", { name: "充值" }) as HTMLButtonElement;
    expect(restored.disabled).toBe(false);
    fireEvent.click(restored);
    expect(screen.getByRole("button", { name: "$6" })).toBeTruthy();
  });

  it("充值展开时钱包被清空：收起并消失，钱包回来也不自动展开", () => {
    const base: ComponentProps<typeof AccountSurface> = {
      open: true,
      bridge: makeBridge(),
      account: ACCOUNT,
      wallet: WALLET,
      onTopUp: async () => TOPUP,
      onClose: () => {},
    };
    const view = render(<AccountSurface {...base} />);

    fireEvent.click(screen.getByRole("button", { name: "充值" }));
    expect(document.getElementById("account-topup")).toBeTruthy();
    expect(
      screen.getByRole("button", { name: "收起" }).getAttribute("aria-expanded"),
    ).toBe("true");

    view.rerender(<AccountSurface {...base} wallet={null} />);
    expect(document.getElementById("account-topup")).toBeNull();
    expect(
      screen.getByRole("button", { name: "充值" }).getAttribute("aria-expanded"),
    ).toBe("false");

    view.rerender(<AccountSurface {...base} />);
    expect(
      screen.getByRole("button", { name: "充值" }).getAttribute("aria-expanded"),
    ).toBe("false");
    expect(document.getElementById("account-topup")).toBeTruthy();
  });

  it("充值成功打开收银台：面板留着就地等待，主按钮让位", async () => {
    const onCheckoutOpened = vi.fn();
    const onTopUp = vi.fn(async () => TOPUP);
    renderSurface({ onCheckoutOpened, onTopUp });

    const topup = screen.getByRole("button", { name: "充值" });
    expect(topup.className).toContain("btn--primary");
    fireEvent.click(topup);
    // 展开后「收起」降为描边：屏幕上只有一个实心按钮（自定义金额提交）。
    expect(topup.className).toContain("btn--ghost");
    expect(topup.className).not.toContain("btn--primary");

    fireEvent.click(await screen.findByRole("button", { name: "$10" }));
    await waitFor(() => expect(onTopUp).toHaveBeenCalledWith(1000));
    expect(onCheckoutOpened).toHaveBeenCalledTimes(1);
    // 弹层不关，档位整块换成等待态。
    expect(screen.getByRole("dialog", { name: "账户" })).toBeTruthy();
    expect(screen.getByText("已在浏览器打开收付款页")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "$10" })).toBeNull();
    expect(screen.getByRole("button", { name: "收起" }).className).toContain(
      "btn--ghost",
    );

    // 收起再展开：回到选择态，不保留等待块。
    fireEvent.click(screen.getByRole("button", { name: "收起" }));
    fireEvent.click(screen.getByRole("button", { name: "充值" }));
    expect(screen.getByRole("button", { name: "$10" })).toBeTruthy();
    expect(screen.queryByText("已在浏览器打开收付款页")).toBeNull();
  });

  it("余额已经到账（没有 checkout_url）：原地提示已充值", async () => {
    const onCheckoutOpened = vi.fn();
    renderSurface({
      onCheckoutOpened,
      onTopUp: async () => ({ ...TOPUP, checkout_url: null }),
    });

    fireEvent.click(screen.getByRole("button", { name: "充值" }));
    fireEvent.click(await screen.findByRole("button", { name: "$10" }));
    expect(await screen.findByText("已充值 $10.00。")).toBeTruthy();
    expect(onCheckoutOpened).not.toHaveBeenCalled();
  });

  it("账单默认不请求；展开后才显示合计与行，不再弹第二层", async () => {
    const load = vi.fn(async () => LEDGER);
    renderSurface({ bridge: makeBridge({ myServerBillingLedger: load }) });

    const toggle = screen.getByRole("button", { name: /明细/ });
    expect(toggle.textContent).toContain("近 30 天账单");
    expect(toggle.textContent).not.toContain("充值 $120.00");
    expect(load).not.toHaveBeenCalled();
    expect(screen.queryByRole("table")).toBeNull();

    fireEvent.click(toggle);
    expect(load).toHaveBeenCalledTimes(1);
    expect(await screen.findByText("+$120.00")).toBeTruthy();
    // 金额固定两位小数、负号用 −：列宽再紧也不能只剩一位。
    expect(screen.getByText("−$0.20")).toBeTruthy();
    expect(screen.queryByRole("dialog", { name: "近 30 天账单" })).toBeNull();
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
  });

  it("账单空：展开后才请求，给空态", async () => {
    renderSurface({
      bridge: makeBridge({
        myServerBillingLedger: vi.fn(async () => ({ ...LEDGER, entries: [] })),
      }),
    });
    expect(screen.queryByText("最近 30 天没有消费")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /明细/ }));
    expect(await screen.findByText("最近 30 天没有消费")).toBeTruthy();
    expect(screen.getByText(/充值 \$120\.00/)).toBeTruthy();
  });

  it("账单失败就在块内给原因与重试", async () => {
    const load = vi
      .fn()
      .mockRejectedValueOnce({ code: "TIMEOUT", message: "" })
      .mockResolvedValueOnce(LEDGER);
    renderSurface({ bridge: makeBridge({ myServerBillingLedger: load }) });

    fireEvent.click(screen.getByRole("button", { name: /明细/ }));
    expect(await screen.findByText("账单服务没有按时返回。")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(await screen.findByRole("table")).toBeTruthy();
  });

  it("退出登录固定在 footer，正文是唯一滚动容器", async () => {
    const { container } = renderSurface();

    const body = container.querySelector(".account-surface__body") as HTMLElement;
    const footer = container.querySelector(".account-surface__footer") as HTMLElement;
    expect(body).toBeTruthy();
    expect(footer).toBeTruthy();
    const logout = screen.getByRole("button", { name: "退出登录" });
    expect(body.contains(logout)).toBe(false);
    expect(footer.contains(logout)).toBe(true);

    fireEvent.click(screen.getByRole("button", { name: /明细/ }));
    expect(await screen.findByRole("table")).toBeTruthy();
    expect(container.querySelector(".billing-body table")).toBeTruthy();
  });

  it("退出登录：成功后关闭账户层；失败原位给错误与重试", async () => {
    const onClose = vi.fn();
    const first = renderSurface({
      onLogout: async () => ({ ok: true }),
      onClose,
    });
    fireEvent.click(screen.getByRole("button", { name: "退出登录" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
    first.unmount();

    const onLogout = vi.fn(async () => ({ ok: false as const, message: "没网。" }));
    renderSurface({ onLogout });
    fireEvent.click(screen.getByRole("button", { name: "退出登录" }));
    expect(await screen.findByText("没网。")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    await waitFor(() => expect(onLogout).toHaveBeenCalledTimes(2));
  });

  it("设备身份丢了：给说明与重新注册", async () => {
    const onReRegister = vi.fn(async () => true);
    renderSurface({ identityProblem: "lost", onReRegister });

    expect(screen.getByText(/这台设备的身份丢了/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "重新注册设备" }));
    await waitFor(() => expect(onReRegister).toHaveBeenCalledTimes(1));
  });

  it("设备停用：退出失败的错误出现在恢复块里", async () => {
    const onLogout = vi.fn(async () => ({ ok: false as const, message: "没网。" }));
    renderSurface({ identityProblem: "device_revoked", onLogout });

    fireEvent.click(screen.getByRole("button", { name: "退出这台设备" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("没网。");
    expect(alert.textContent).toContain("重试");
  });

  it("账户停用：隐藏余额、充值、账单与退出，只留换账户与退出设备", async () => {
    const onSwitchAccount = vi.fn(async () => true);
    const onLogout = vi.fn(async () => ({ ok: true as const }));
    renderSurface({
      identityProblem: "account_blocked",
      onSwitchAccount,
      onLogout,
    });

    expect(screen.queryByText("余额")).toBeNull();
    expect(screen.queryByText("充值")).toBeNull();
    expect(screen.queryByText("近 30 天账单")).toBeNull();
    expect(screen.queryByRole("button", { name: "退出登录" })).toBeNull();
    expect(screen.getByText(/这个账户已停用/)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "换一个账户" }));
    await waitFor(() => expect(onSwitchAccount).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole("button", { name: "退出这台设备" }));
    await waitFor(() => expect(onLogout).toHaveBeenCalledTimes(1));
  });

  it("未登录：只给登录入口，不出现余额与充值", () => {
    const onLogin = vi.fn();
    renderSurface({
      account: { ...ACCOUNT, logged_in: false, email: null },
      onLogin,
    });

    expect(screen.queryByText("余额")).toBeNull();
    expect(screen.queryByText("充值")).toBeNull();
    const login = screen.getByRole("button", { name: "登录" });
    fireEvent.click(login);
    expect(onLogin).toHaveBeenCalledTimes(1);
  });

  it("trapPaused（AI 告警在上层）：Esc 不关账户层", () => {
    const onClose = vi.fn();
    renderSurface({ onClose, trapPaused: true });
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).not.toHaveBeenCalled();
  });

  it("Esc 与点遮罩都关闭；AI 指路滚到充值块并高亮", () => {
    const onClose = vi.fn();
    const first = renderSurface({ onClose });
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
    first.unmount();

    const backdropClose = vi.fn();
    const second = renderSurface({ onClose: backdropClose });
    fireEvent.mouseDown(second.container.querySelector(".modal-backdrop")!);
    expect(backdropClose).toHaveBeenCalledTimes(1);
    second.unmount();

    const scrollSpy = vi.fn();
    HTMLElement.prototype.scrollIntoView = scrollSpy;
    const third = renderSurface({
      point: { row: "account.topup", nonce: 1 },
    });
    const row = third.container.querySelector(
      '[data-point="account.topup"]',
    ) as HTMLElement;
    expect(row).toBeTruthy();
    expect(scrollSpy).toHaveBeenCalled();
    expect(row.getAttribute("data-pointed")).toBe("true");
  });
});

describe("充值折叠", () => {
  it("默认收起；点开后档位出现，焦点进第一个档位", () => {
    renderSurface();

    const toggle = screen.getByRole("button", { name: "充值" });
    const panel = document.getElementById("account-topup") as HTMLElement;
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(toggle.getAttribute("aria-controls")).toBe("account-topup");
    expect(panel.getAttribute("aria-hidden")).toBe("true");
    expect(panel.hasAttribute("inert")).toBe(true);
    expect(screen.queryByRole("button", { name: "$10" })).toBeNull();

    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(panel.hasAttribute("aria-hidden")).toBe(false);
    expect(panel.hasAttribute("inert")).toBe(false);
    expect(screen.getByRole("button", { name: "$10" })).toBeTruthy();
    expect(document.activeElement?.textContent).toBe("$6");
  });

  it("Esc 先收充值面板，不关账户层，焦点回到主按钮", () => {
    const onClose = vi.fn();
    renderSurface({ onClose });

    const toggle = screen.getByRole("button", { name: "充值" });
    fireEvent.click(toggle);
    expect(document.activeElement?.textContent).toBe("$6");

    fireEvent.keyDown(window, { key: "Escape" });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(onClose).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(toggle);
  });

  it("再点主按钮收起；AI 指路会先展开", () => {
    const first = renderSurface();
    const toggle = screen.getByRole("button", { name: "充值" });
    fireEvent.click(toggle);
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    first.unmount();

    const pointed = renderSurface({ point: { row: "account.topup", nonce: 1 } });
    const panel = pointed.container.querySelector(
      '[data-point="account.topup"]',
    ) as HTMLElement;
    expect(panel.getAttribute("aria-hidden")).toBeNull();
    expect(screen.getByRole("button", { name: "$10" })).toBeTruthy();
  });
});

const GIB = 1024 ** 3;

function listServer(over: Partial<MyServer> = {}): MyServer {
  return {
    server_id: "srv_1",
    name: "新加坡 1",
    region: "sgp1",
    plan: "s-1vcpu-1gb",
    state: "healthy",
    created_at: new Date(0).toISOString(),
    ip: null,
    port: null,
    node_id: null,
    local_node_id: null,
    hourly_usd: 0.00893,
    monthly_usd: 6,
    daily_price_cents: 20,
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

describe("账号流量（2.79.0）", () => {
  it("一级只给已用 / 剩余 / 每日增量，百分比看已用 ÷ 已释放", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [
        listServer({
          traffic_used_bytes: 50 * GIB,
          traffic_limit_bytes: 400 * GIB,
        }),
      ],
      traffic_pool: { usedBytes: 300 * GIB, limitBytes: 400 * GIB },
    }));
    const view = renderSurface({ bridge: makeBridge({ myServerList }) });

    expect(await screen.findByText("75%")).toBeTruthy();
    const figures = view.container.querySelector(
      ".account-surface__traffic-figures",
    ) as HTMLElement;
    expect(figures.textContent).toBe("已用 300 GiB · 剩余 100 GiB");
    // 数字一律走 mono：已用、剩余各一个。
    expect(figures.querySelectorAll(".num")).toHaveLength(2);

    // 1000 GiB 月额度、已释放 400 GiB：每天加 min(1000/28, 600) ≈ 35.7 GiB。
    // 时间按本地时区格式化，只断言「同一句里带时分与增量」。
    const daily = view.container.querySelector(
      ".account-surface__traffic-daily",
    ) as HTMLElement;
    expect(daily.textContent).toMatch(/^每天 \d{2}:\d{2} 再 \+35\.7 GiB$/);

    // 推导数字不进一级：已累计与上限都不出现。
    expect(screen.queryByText(/已累计/)).toBeNull();
    expect(screen.queryByText(/上限/)).toBeNull();
    expect(screen.queryByText(/已用 50 /)).toBeNull();

    // 轨道 = max(上限 1000, 已累计 400)：已用 30%、已累计余量 10%。
    const used = view.container.querySelector(
      ".account-surface__traffic-used",
    ) as HTMLElement;
    const accrued = view.container.querySelector(
      ".account-surface__traffic-accrued",
    ) as HTMLElement;
    expect(used.style.width).toBe("30%");
    expect(accrued.style.width).toBe("10%");
    const bar = view.container.querySelector(
      ".account-surface__traffic-bar",
    ) as HTMLElement;
    expect(bar.getAttribute("aria-hidden")).toBe("true");
  });

  it("已销毁机器冻结的额度进轨道：上限按在跑上限 + 冻结算", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [
        listServer({
          transfer_gib: 500,
          traffic_limit_bytes: 300 * GIB,
        }),
        listServer({
          server_id: "srv_dead",
          state: "destroyed",
          billing_state: "expired",
          transfer_gib: 1500,
          traffic_limit_bytes: 600 * GIB,
        }),
      ],
      traffic_pool: { usedBytes: 100 * GIB, limitBytes: 900 * GIB },
    }));
    const view = renderSurface({ bridge: makeBridge({ myServerList }) });

    // 上限 = 在跑 500 + 冻结 600 = 1100；浅灰 = 1100 − 已累计 900 = 200。
    await waitFor(() =>
      expect(
        document.querySelector(".account-surface__traffic-figures")?.textContent,
      ).toBe("已用 100 GiB · 剩余 800 GiB"),
    );
    fireEvent.click(screen.getByRole("button", { name: /额度怎么算的/ }));
    expect(
      document.querySelector(".account-surface__traffic-help-list")?.textContent,
    ).toContain("本月封顶 1100 GiB");
    const used = view.container.querySelector(
      ".account-surface__traffic-used",
    ) as HTMLElement;
    const accrued = view.container.querySelector(
      ".account-surface__traffic-accrued",
    ) as HTMLElement;
    expect(used.style.width).toBe("9.09%");
    expect(accrued.style.width).toBe("72.73%");
    expect(screen.getByText("11.1%")).toBeTruthy();
  });

  it("DO 侧已失联的机器不进上限、不进日增、不进台数", async () => {
    // 复现真机：一台在跑 500 GiB + 一台在 DO 后台删掉、还没在应用里销
    // 毁的 1000 GiB（state 仍是 active，只有 provider_gone 为真）。
    const myServerList = vi.fn(async () => ({
      servers: [
        listServer({
          transfer_gib: 500,
          traffic_limit_bytes: 36 * GIB,
          daily_price_cents: 30,
        }),
        listServer({
          server_id: "srv_ghost",
          transfer_gib: 1000,
          traffic_limit_bytes: 36 * GIB,
          daily_price_cents: 40,
          provider_gone: true,
        }),
      ],
      traffic_pool: { usedBytes: 3.5 * GIB, limitBytes: 518 * GIB },
    }));
    const view = renderSurface({ bridge: makeBridge({ myServerList }) });

    // 冻结 = 518 − 36 = 482；上限 = 在跑 500 + 482 = 982。
    await waitFor(() =>
      expect(
        document.querySelector(".account-surface__traffic-figures")?.textContent,
      ).toBe("已用 3.5 GiB · 剩余 515 GiB"),
    );
    fireEvent.click(screen.getByRole("button", { name: /额度怎么算的/ }));
    expect(
      document.querySelector(".account-surface__traffic-help-list")?.textContent,
    ).toContain("本月封顶 982 GiB");
    // 幽灵机的 1000 GiB 不该出现在日增里：只剩 500/28 ≈ 17.9。
    expect(
      view.container.querySelector(".account-surface__traffic-daily")
        ?.textContent,
    ).toMatch(/^每天 \d{2}:\d{2} 再 \+17\.9 GiB$/);
    // 「每天约」只算还在扣费的机器。
    expect(await screen.findByText("每天约 $0.30 · 1 台服务器")).toBeTruthy();
  });

  it("已用为 0：不画深色段，已累计段铺满轨道", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [],
      traffic_pool: { usedBytes: 0, limitBytes: 400 * GIB },
    }));
    const view = renderSurface({ bridge: makeBridge({ myServerList }) });

    expect(await screen.findByText("0%")).toBeTruthy();
    const figures = view.container.querySelector(
      ".account-surface__traffic-figures",
    ) as HTMLElement;
    expect(figures.textContent).toBe("已用 0 GiB · 剩余 400 GiB");
    expect(
      view.container.querySelector(".account-surface__traffic-used"),
    ).toBeNull();
    const accrued = view.container.querySelector(
      ".account-surface__traffic-accrued",
    ) as HTMLElement;
    expect(accrued.style.width).toBe("100%");
  });

  it("极小用量：深色段照样渲染（0.2%），不靠宽度撑可见", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [
        listServer({ transfer_gib: 1500, traffic_limit_bytes: 500 * GIB }),
      ],
      traffic_pool: { usedBytes: 3 * GIB, limitBytes: 500 * GIB },
    }));
    const view = renderSurface({ bridge: makeBridge({ myServerList }) });

    expect(await screen.findByText("0.6%")).toBeTruthy();
    const used = view.container.querySelector(
      ".account-surface__traffic-used",
    ) as HTMLElement;
    expect(used).toBeTruthy();
    expect(used.style.width).toBe("0.2%");
  });

  it("轨道宽度只留两位小数", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [],
      traffic_pool: { usedBytes: 100 * GIB, limitBytes: 117 * GIB },
    }));
    const view = renderSurface({ bridge: makeBridge({ myServerList }) });

    expect(await screen.findByText("85.5%")).toBeTruthy();
    const used = view.container.querySelector(
      ".account-surface__traffic-used",
    ) as HTMLElement;
    expect(used.style.width).toBe("85.47%");
  });

  it("near：只有深色段和百分比转琥珀，已累计段保持中性", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [],
      traffic_pool: { usedBytes: 320 * GIB, limitBytes: 400 * GIB },
    }));
    const view = renderSurface({ bridge: makeBridge({ myServerList }) });

    const pct = await screen.findByText("80%");
    expect(pct.className).toContain("is-warn");
    const used = view.container.querySelector(
      ".account-surface__traffic-used",
    ) as HTMLElement;
    expect(used.className).toContain("is-warn");
    expect(used.style.width).toBe("80%");
    const accrued = view.container.querySelector(
      ".account-surface__traffic-accrued",
    ) as HTMLElement;
    expect(accrued.className).not.toContain("is-warn");
    expect(accrued.style.width).toBe("20%");
    expect(screen.queryByText(/^超出 /)).toBeNull();
  });

  it("封顶：不出现每日增量，本月封顶只进折叠区", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [
        listServer({
          transfer_gib: 1000,
          traffic_limit_bytes: 1000 * GIB,
        }),
      ],
      traffic_pool: { usedBytes: 100 * GIB, limitBytes: 150 * GIB },
    }));
    renderSurface({ bridge: makeBridge({ myServerList }) });

    expect(await screen.findByText("66.7%")).toBeTruthy();
    const figures = document.querySelector(
      ".account-surface__traffic-figures",
    ) as HTMLElement;
    expect(figures.textContent).toBe("已用 100 GiB · 剩余 50 GiB");
    fireEvent.click(screen.getByRole("button", { name: /额度怎么算的/ }));
    expect(
      document.querySelector(".account-surface__traffic-help-list")?.textContent,
    ).toContain("本月封顶 1000 GiB");
    expect(screen.queryByText(/^每天 .* 再 /)).toBeNull();
  });

  it("over：条铺满、百分比过百，右侧换成扣费句且不写每日增量", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [],
      traffic_pool: { usedBytes: 450 * GIB, limitBytes: 400 * GIB },
    }));
    const view = renderSurface({ bridge: makeBridge({ myServerList }) });

    const over = await screen.findByText("超出 50 GiB，按 $0.02/GiB 扣余额");
    expect(over.className).toContain("account-surface__traffic-over");
    expect(screen.getByText("112.5%").className).toContain("is-warn");
    const line = over.closest("p");
    expect(line?.textContent).toBe("已用 450 GiB超出 50 GiB，按 $0.02/GiB 扣余额");
    expect(screen.queryByText(/剩余/)).toBeNull();
    expect(screen.queryByText(/^每天 .* 再 /)).toBeNull();
    expect(view.container.querySelector(".account-surface__traffic-accrued")).toBeNull();
    const used = view.container.querySelector(
      ".account-surface__traffic-used",
    ) as HTMLElement;
    expect(used.style.width).toBe("100%");
  });

  it("额度未知：不画条、不给百分比与上限，只留已用与「额度未知」", async () => {
    const unknown = vi.fn(async () => ({
      servers: [],
      traffic_pool: { usedBytes: 12 * GIB, limitBytes: 0 },
    }));
    const first = renderSurface({ bridge: makeBridge({ myServerList: unknown }) });
    await waitFor(() =>
      expect(
        first.container.querySelector(".account-surface__traffic-line")
          ?.textContent,
      ).toContain("已用 12 GiB"),
    );
    expect(screen.getByText("额度未知")).toBeTruthy();
    expect(screen.queryByText(/%$/)).toBeNull();
    expect(
      first.container.querySelector(".account-surface__traffic-bar"),
    ).toBeNull();
    first.unmount();

    const noPool = vi.fn(async () => ({ servers: [] }));
    renderSurface({ bridge: makeBridge({ myServerList: noPool }) });
    await waitFor(() => expect(noPool).toHaveBeenCalled());
    expect(screen.queryByText(/本月流量/)).toBeNull();
  });

  it("脏值不渲染成 —%", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [],
      traffic_pool: { usedBytes: Number.NaN, limitBytes: 100 * GIB },
    }));
    const view = renderSurface({ bridge: makeBridge({ myServerList }) });

    await waitFor(() =>
      expect(view.container.querySelector(".account-surface__traffic-block")).toBeTruthy(),
    );
    expect(view.container.querySelector(".account-surface__traffic-pct")).toBeNull();
    expect(screen.queryByText("—%")).toBeNull();
  });

  it("清零点与标题同一行，并写清每日边界时刻", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [
        listServer({
          traffic_reset_at: new Date(2026, 11, 1, 0, 0, 0).toISOString(),
        }),
      ],
      traffic_pool: { usedBytes: 1 * GIB, limitBytes: 10 * GIB },
    }));
    renderSurface({ bridge: makeBridge({ myServerList }) });

    expect(
      await screen.findByText(/^本月流量 · 12月1日 \d{2}:\d{2} 清零$/),
    ).toBeTruthy();
  });

  it("额度怎么算的：默认收起，展开后三条规则带当前数字", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [
        listServer({
          transfer_gib: 1000,
          traffic_limit_bytes: 400 * GIB,
        }),
      ],
      traffic_pool: { usedBytes: 300 * GIB, limitBytes: 400 * GIB },
    }));
    renderSurface({ bridge: makeBridge({ myServerList }) });

    const help = await screen.findByRole("button", { name: /额度怎么算的/ });
    expect(help.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(help);
    expect(help.getAttribute("aria-expanded")).toBe("true");

    const list = document.querySelector(
      ".account-surface__traffic-help-list",
    ) as HTMLElement;
    expect(list.textContent).toContain("按天到账");
    expect(list.textContent).toContain("（现在 35.7 GiB/天）");
    expect(list.textContent).toContain("本月封顶 1000 GiB");
    expect(list.textContent).toContain("每月 1 日");
    expect(list.textContent).toContain("$0.02/GiB");
  });

  it("本月额度已发满：折叠区说「已发满」，不再写现在每天多少", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [
        listServer({ transfer_gib: 1000, traffic_limit_bytes: 1000 * GIB }),
      ],
      traffic_pool: { usedBytes: 100 * GIB, limitBytes: 500 * GIB },
    }));
    renderSurface({ bridge: makeBridge({ myServerList }) });

    const help = await screen.findByRole("button", { name: /额度怎么算的/ });
    fireEvent.click(help);
    const list = document.querySelector(
      ".account-surface__traffic-help-list",
    ) as HTMLElement;
    expect(list.textContent).toContain("本月额度已发满（28 天）");
    expect(list.textContent).not.toContain("现在");
    expect(screen.queryByText(/^每天 .* 再 /)).toBeNull();
  });

  it("折叠默认 inert：点开去掉 inert/aria-hidden，再点收回", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [],
      traffic_pool: { usedBytes: 1 * GIB, limitBytes: 10 * GIB },
    }));
    renderSurface({ bridge: makeBridge({ myServerList }) });

    const panel = (await waitFor(() => {
      const el = document.getElementById("account-traffic-help");
      expect(el).toBeTruthy();
      return el;
    })) as HTMLElement;
    const help = screen.getByRole("button", { name: /额度怎么算的/ });
    expect(help.getAttribute("aria-expanded")).toBe("false");
    expect(panel.hasAttribute("inert")).toBe(true);
    expect(panel.getAttribute("aria-hidden")).toBe("true");

    fireEvent.click(help);
    expect(help.getAttribute("aria-expanded")).toBe("true");
    expect(panel.hasAttribute("inert")).toBe(false);
    expect(panel.getAttribute("aria-hidden")).toBeNull();

    fireEvent.click(help);
    expect(help.getAttribute("aria-expanded")).toBe("false");
    expect(panel.hasAttribute("inert")).toBe(true);
    expect(panel.getAttribute("aria-hidden")).toBe("true");
  });

  it("没有额度也没有在跑机器：不写剩余与每日增量，折叠区省略动态分句", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [],
      traffic_pool: { usedBytes: 0, limitBytes: 0 },
    }));
    const view = renderSurface({ bridge: makeBridge({ myServerList }) });

    await waitFor(() =>
      expect(view.container.querySelector(".account-surface__traffic-block")).toBeTruthy(),
    );
    expect(screen.queryByText(/剩余/)).toBeNull();
    expect(
      view.container.querySelector(".account-surface__traffic-daily"),
    ).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: /额度怎么算的/ }));
    const list = document.querySelector(
      ".account-surface__traffic-help-list",
    ) as HTMLElement;
    expect(list.textContent).toContain("1/28，不会一次给满。");
    expect(list.textContent).not.toContain("现在");
    expect(list.textContent).toContain("仍留在账号里。");
    expect(list.textContent).not.toContain("本月封顶");
  });

  it("余额下写每天合计与台数，只算在扣费的机器", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [
        listServer({ daily_price_cents: 30 }),
        listServer({
          server_id: "srv_2",
          billing_state: "past_due",
          daily_price_cents: 30,
        }),
        listServer({
          server_id: "srv_3",
          billing_state: "pending",
          daily_price_cents: 99,
        }),
        listServer({
          server_id: "srv_4",
          state: "destroyed",
          billing_state: "expired",
          daily_price_cents: 50,
        }),
      ],
      traffic_pool: { usedBytes: 0, limitBytes: 10 * GIB },
    }));
    renderSurface({ bridge: makeBridge({ myServerList }) });

    expect(await screen.findByText("每天约 $0.60 · 2 台服务器")).toBeTruthy();
  });

  it("余额不足停机的墓碑行不计入台数", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [
        listServer({
          server_id: "srv_gone",
          state: "destroyed",
          // 停机销毁的行 billing_state 仍是 active，只有 state 变了。
          billing_state: "active",
          daily_price_cents: 0,
        }),
      ],
      traffic_pool: { usedBytes: 0, limitBytes: 10 * GIB },
    }));
    renderSurface({ bridge: makeBridge({ myServerList }) });

    await waitFor(() => expect(myServerList).toHaveBeenCalled());
    // 不能出现「每天约 $0.00 · 1 台服务器」。
    expect(
      await screen.findByText("余额按天扣费，每台服务器单独计费。"),
    ).toBeTruthy();
    expect(screen.queryByText(/每天约/)).toBeNull();
  });

  it("控制面给了日价与剩余天数：日价优先，行尾追加天数", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [listServer({ daily_price_cents: 30 })],
      traffic_pool: { usedBytes: 0, limitBytes: 10 * GIB },
    }));
    renderSurface({
      bridge: makeBridge({ myServerList }),
      wallet: { ...WALLET, daily_cents: 70, remaining_days: 66 },
    });

    expect(
      await screen.findByText("每天约 $0.70 · 1 台服务器 · 还能用 66 天"),
    ).toBeTruthy();
  });

  it("剩余天数为 0 照常写 0 天；为 null 时整段不出现", async () => {
    const myServerList = vi.fn(async () => ({
      servers: [listServer({ daily_price_cents: 30 })],
      traffic_pool: { usedBytes: 0, limitBytes: 10 * GIB },
    }));
    const zero = renderSurface({
      bridge: makeBridge({ myServerList }),
      wallet: { ...WALLET, remaining_days: 0 },
    });
    expect(await screen.findByText(/还能用 0 天/)).toBeTruthy();
    zero.unmount();

    renderSurface({
      bridge: makeBridge({ myServerList }),
      wallet: { ...WALLET, remaining_days: null },
    });
    expect(await screen.findByText("每天约 $0.30 · 1 台服务器")).toBeTruthy();
  });

  it("列表读不到时余额下退回固定说明", () => {
    renderSurface();
    expect(
      screen.getByText("余额按天扣费，每台服务器单独计费。"),
    ).toBeTruthy();
  });

  it("列表读取失败：整行不渲染，弹层照常可用", async () => {
    const myServerList = vi.fn(async () => {
      throw new Error("down");
    });
    renderSurface({ bridge: makeBridge({ myServerList }) });

    await waitFor(() => expect(myServerList).toHaveBeenCalled());
    expect(screen.queryByText("本月流量")).toBeNull();
    expect(screen.getByRole("dialog", { name: "账户" })).toBeTruthy();
  });

  it("首次充值：邀请码步骤占住金额页，跳过后才出现档位", () => {
    renderSurface({
      wallet: {
        ...WALLET,
        referral_invite_step: true,
        referral_bindable: true,
      },
    });
    fireEvent.click(screen.getByRole("button", { name: "充值" }));

    expect(screen.getByText("有好友的邀请码吗？")).toBeTruthy();
    expect(
      screen.getByText("填写后，你和好友在付款后各得 $0.30。"),
    ).toBeTruthy();
    expect(screen.getByRole("textbox", { name: "邀请码" })).toBeTruthy();
    // 首屏的「绑定」是主按钮。
    expect(screen.getByRole("button", { name: "绑定" }).className).toContain(
      "btn--primary",
    );
    // 进入步骤时焦点落在邀请码输入框（设计 §7.3.1）。
    expect(document.activeElement).toBe(
      screen.getByRole("textbox", { name: "邀请码" }),
    );
    expect(screen.queryByRole("button", { name: "$6" })).toBeNull();

    fireEvent.click(
      screen.getByRole("button", { name: "没有邀请码，直接充值" }),
    );
    expect(screen.getByRole("button", { name: "$6" })).toBeTruthy();
    expect(screen.queryByText("有好友的邀请码吗？")).toBeNull();
  });

  it("邀请码步骤里绑定成功：进入金额页，顶部留已绑定结果行", async () => {
    const bind = vi.fn(async () => ({ status: "bound" as const }));
    const force = vi.fn();
    renderSurface({
      bridge: makeBridge({ myServerReferralBind: bind }),
      wallet: {
        ...WALLET,
        referral_invite_step: true,
        referral_bindable: true,
      },
      onForceRefresh: force,
    });
    fireEvent.click(screen.getByRole("button", { name: "充值" }));
    fireEvent.change(screen.getByRole("textbox", { name: "邀请码" }), {
      target: { value: "ref_azv8w7yp" },
    });
    fireEvent.click(screen.getByRole("button", { name: "绑定" }));

    expect(
      await screen.findByText("已绑定邀请码，双方各得 $0.30（付款时到账）"),
    ).toBeTruthy();
    expect(bind).toHaveBeenCalledWith("ref_azv8w7yp");
    expect(force).toHaveBeenCalledTimes(1);
    // 已进金额页：档位回来，步骤与输入框都不在。
    expect(screen.getByRole("button", { name: "$6" })).toBeTruthy();
    expect(screen.queryByText("有好友的邀请码吗？")).toBeNull();
    expect(screen.queryByRole("textbox", { name: "邀请码" })).toBeNull();
  });

  it("邀请码步骤里绑定失败：错误行贴在输入框下方，仍可改正", async () => {
    renderSurface({
      bridge: makeBridge({
        myServerReferralBind: vi.fn(async () => ({ status: "invalid" as const })),
      }),
      wallet: {
        ...WALLET,
        referral_invite_step: true,
        referral_bindable: true,
      },
    });
    fireEvent.click(screen.getByRole("button", { name: "充值" }));
    fireEvent.change(screen.getByRole("textbox", { name: "邀请码" }), {
      target: { value: "ref_bad" },
    });
    fireEvent.click(screen.getByRole("button", { name: "绑定" }));

    const error = await screen.findByText("邀请码无效");
    expect(error.getAttribute("role")).toBe("alert");
    const input = screen.getByRole("textbox", { name: "邀请码" });
    expect(
      input.compareDocumentPosition(error) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    // 仍在步骤里，金额页没出现。
    expect(screen.queryByRole("button", { name: "$6" })).toBeNull();

    // 跳过后失败结果作废：金额页顶部不再顶着那行错误。
    fireEvent.click(
      screen.getByRole("button", { name: "没有邀请码，直接充值" }),
    );
    expect(screen.getByRole("button", { name: "$6" })).toBeTruthy();
    expect(screen.queryByText("邀请码无效")).toBeNull();
  });

  it("referral_invite_step 为 false 时不占首屏，金额页上方保留安静入口", () => {
    renderSurface({
      wallet: {
        ...WALLET,
        referral_invite_step: false,
        referral_bindable: true,
      },
    });
    fireEvent.click(screen.getByRole("button", { name: "充值" }));

    expect(screen.getByRole("button", { name: "$6" })).toBeTruthy();
    expect(screen.queryByText("有好友的邀请码吗？")).toBeNull();
    expect(
      screen.getByRole("button", { name: "有好友的邀请码？" }),
    ).toBeTruthy();
  });

  it("不可绑定时步骤与安静入口都不出现", () => {
    renderSurface({
      wallet: {
        ...WALLET,
        referral_invite_step: false,
        referral_bindable: false,
      },
    });
    fireEvent.click(screen.getByRole("button", { name: "充值" }));

    expect(screen.queryByText("有好友的邀请码吗？")).toBeNull();
    expect(
      screen.queryByRole("button", { name: "有好友的邀请码？" }),
    ).toBeNull();
    expect(screen.queryByRole("textbox", { name: "邀请码" })).toBeNull();
  });

  it("邀请码步骤显示时「我的邀请码」块不渲染", () => {
    renderSurface({
      wallet: {
        ...WALLET,
        referral_code: "ref_abc234de",
        referral_invite_step: true,
        referral_bindable: true,
      },
    });
    fireEvent.click(screen.getByRole("button", { name: "充值" }));

    expect(screen.queryByText("我的邀请码")).toBeNull();
    expect(screen.queryByText("ref_abc234de")).toBeNull();
  });

  it("邀请码步骤按账户记住：换账户重新拦，换回或重开原账户不再拦", () => {
    const base: ComponentProps<typeof AccountSurface> = {
      open: true,
      bridge: makeBridge(),
      account: ACCOUNT,
      wallet: { ...WALLET, referral_invite_step: true, referral_bindable: true },
      onTopUp: async () => TOPUP,
      onClose: () => {},
    };
    const view = render(<AccountSurface {...base} />);
    fireEvent.click(screen.getByRole("button", { name: "充值" }));
    expect(screen.getByText("有好友的邀请码吗？")).toBeTruthy();
    fireEvent.click(
      screen.getByRole("button", { name: "没有邀请码，直接充值" }),
    );
    expect(screen.queryByText("有好友的邀请码吗？")).toBeNull();
    expect(
      window.sessionStorage.getItem("veyl.referral.inviteStep.acct_1"),
    ).toBe("1");

    // 新账户用新 key：步骤重新出现。
    view.rerender(
      <AccountSurface {...base} account={{ ...ACCOUNT, account_id: "acct_2" }} />,
    );
    expect(screen.getByText("有好友的邀请码吗？")).toBeTruthy();

    // 换回原账户：标记还在，不再拦。
    view.rerender(<AccountSurface {...base} account={ACCOUNT} />);
    expect(screen.queryByText("有好友的邀请码吗？")).toBeNull();

    // 组件卸载后重开，原账户仍记住。
    view.unmount();
    renderSurface({
      wallet: { ...WALLET, referral_invite_step: true, referral_bindable: true },
    });
    fireEvent.click(screen.getByRole("button", { name: "充值" }));
    expect(screen.queryByText("有好友的邀请码吗？")).toBeNull();
  });
});
