/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentBridge, BillingLedger } from "../agent/bridge";
import { BillingLedgerTable, formatBillingDay } from "./BillingLedgerTable";

afterEach(cleanup);

const DAY = 24 * 60 * 60 * 1000;
const AT = new Date(2026, 10, 5, 12, 0, 0).getTime();
const SERVER = {
  id: "srv_1",
  name: "新加坡 1",
  plan: "s-1vcpu-1gb",
  region: "sgp1",
};

function referralEntry(id: string, role?: "referrer" | "referee") {
  return {
    id,
    kind: "referral" as const,
    amount_cents: 60,
    at: AT,
    server: null,
    note: null,
    ...(role ? { role } : {}),
  };
}

function ledger(over: Partial<BillingLedger> = {}): BillingLedger {
  return {
    balance_cents: 11806,
    currency: "USD",
    window_days: 30,
    truncated: false,
    // 与 entries 故意对不上：界面必须只用 totals。
    totals: { topup_cents: 12000, charge_cents: 294 },
    entries: [
      {
        id: "e1",
        kind: "topup",
        amount_cents: 12000,
        at: AT,
        server: null,
        note: null,
      },
      {
        id: "e2",
        kind: "machine_day",
        amount_cents: -20,
        at: AT - DAY,
        server: SERVER,
        note: null,
      },
      {
        id: "e3",
        kind: "traffic",
        amount_cents: -45,
        at: AT - 2 * DAY,
        server: SERVER,
        note: null,
      },
      {
        id: "e4",
        kind: "refund",
        amount_cents: 200,
        at: AT - 3 * DAY,
        server: SERVER,
        note: null,
      },
      {
        id: "e5",
        kind: "other",
        amount_cents: -80,
        at: AT - 4 * DAY,
        server: null,
        note: null,
      },
    ],
    ...over,
  };
}

function makeBridge(load: () => Promise<BillingLedger>): AgentBridge {
  return {
    mode: "mock",
    subscribe: vi.fn(() => () => {}),
    myServerBillingLedger: vi.fn(load),
  } as unknown as AgentBridge;
}

function renderTable(bridge: AgentBridge, language: "zh" | "en" = "zh") {
  const view = render(<BillingLedgerTable bridge={bridge} language={language} />);
  return view;
}

function expand() {
  fireEvent.click(screen.getByRole("button", { name: /明细/ }));
}

async function expandAndWait() {
  expand();
  await screen.findByRole("table");
}

describe("近 30 天账单", () => {
  it("默认折叠：不请求，也不显示合计", () => {
    const load = vi.fn(async () => ledger());
    renderTable(makeBridge(load));

    const toggle = screen.getByRole("button", { name: /明细/ });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(toggle.getAttribute("aria-controls")).toBe("account-billing-details");
    expect(toggle.textContent).toBe("近 30 天账单明细");
    expect(toggle.textContent).not.toContain("充值");
    expect(load).not.toHaveBeenCalled();
    expect(screen.queryByRole("table")).toBeNull();

    const details = document.getElementById("account-billing-details") as HTMLElement;
    expect(details).toBeTruthy();
    expect(details.getAttribute("aria-hidden")).toBe("true");
    expect(details.hasAttribute("inert")).toBe(true);
  });

  it("第一次展开才请求：先骨架，再表格与合计", async () => {
    const load = vi.fn(async () => ledger());
    renderTable(makeBridge(load));

    expand();
    expect(load).toHaveBeenCalledTimes(1);
    expect(screen.getByText("读取中…")).toBeTruthy();
    expect(await screen.findByRole("table")).toBeTruthy();
    expect(screen.getByText("+$120.00")).toBeTruthy();
    const toggle = screen.getByRole("button", { name: /收起/ });
    expect(toggle.textContent).toContain("本期 充值 $120.00 · 扣费 $2.94");
    expect(screen.queryByText("读取中…")).toBeNull();
  });

  it("有邀请奖励时摘要多一段「邀请奖励」，为 0 或缺省时不显示", async () => {
    const withBonus = vi.fn(async () =>
      ledger({
        totals: { topup_cents: 12000, bonus_cents: 120, charge_cents: 294 },
      }),
    );
    const first = renderTable(makeBridge(withBonus));
    expand();
    const toggle = await screen.findByRole("button", { name: /收起/ });
    expect(toggle.textContent).toContain("本期 充值 $120.00 · 邀请奖励 $1.20 · 扣费 $2.94");
    first.unmount();

    for (const totals of [
      { topup_cents: 12000, bonus_cents: 0, charge_cents: 294 },
      { topup_cents: 12000, charge_cents: 294 },
    ]) {
      const load = vi.fn(async () => ledger({ totals }));
      const view = renderTable(makeBridge(load));
      expand();
      const text = (await screen.findByRole("button", { name: /收起/ })).textContent;
      expect(text).toContain("本期 充值 $120.00 · 扣费 $2.94");
      expect(text).not.toContain("邀请奖励");
      view.unmount();
    }
  });

  it("邀请奖励显示为独立类别；认不出的类别落到「其他」不崩", async () => {
    const load = vi.fn(async () =>
      ledger({
        entries: [
          {
            id: "e6",
            kind: "referral",
            amount_cents: 60,
            at: AT,
            server: null,
            note: null,
          },
          {
            id: "e7",
            kind: "mystery" as never,
            amount_cents: -1,
            at: AT - DAY,
            server: null,
            note: null,
          },
        ],
      }),
    );
    renderTable(makeBridge(load));
    await expandAndWait();

    const rows = screen.getAllByRole("row").slice(1);
    const labels = rows.map((row) => within(row).getAllByRole("cell")[0].textContent);
    expect(labels[0]).toContain("邀请奖励");
    expect(labels[1]).toContain("其他");
  });

  it("邀请奖励：referrer 行显示「邀请好友所得」", async () => {
    renderTable(
      makeBridge(async () => ledger({ entries: [referralEntry("r1", "referrer")] })),
    );
    await expandAndWait();
    expect(screen.getByText("邀请好友所得")).toBeTruthy();
  });

  it("邀请奖励：referee 行显示「被邀请奖励」", async () => {
    renderTable(
      makeBridge(async () => ledger({ entries: [referralEntry("r2", "referee")] })),
    );
    await expandAndWait();
    expect(screen.getByText("被邀请奖励")).toBeTruthy();
  });

  it("邀请奖励：缺 role 的旧行仍是「邀请奖励」", async () => {
    renderTable(
      makeBridge(async () => ledger({ entries: [referralEntry("r3")] })),
    );
    await expandAndWait();
    expect(screen.getByText("邀请奖励")).toBeTruthy();
    expect(screen.queryByText("邀请好友所得")).toBeNull();
    expect(screen.queryByText("被邀请奖励")).toBeNull();
  });

  it("同一打开周期内折叠再展开不重取", async () => {
    const load = vi.fn(async () => ledger());
    renderTable(makeBridge(load));
    const toggle = screen.getByRole("button", { name: /明细/ });

    fireEvent.click(toggle);
    await screen.findByRole("table");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(await screen.findByRole("table")).toBeTruthy();
    expect(load).toHaveBeenCalledTimes(1);
  });

  it("展开后五种类别都有中文标签；机器费 / 流量超支 / 退款补机器标识", async () => {
    renderTable(makeBridge(async () => ledger()));
    await expandAndWait();

    await screen.findByText("机器费");
    expect(screen.getByText("充值")).toBeTruthy();
    expect(screen.getByText("流量超支")).toBeTruthy();
    expect(screen.getByText("退款")).toBeTruthy();
    expect(screen.getByText("其他")).toBeTruthy();
    expect(
      screen.getAllByText("新加坡 1 · s-1vcpu-1gb / sgp1"),
    ).toHaveLength(3);
  });

  it("三列表头；机器名挂在类别格第二行，充值行不留空格子", async () => {
    renderTable(makeBridge(async () => ledger()));
    await expandAndWait();

    await screen.findByText("机器费");
    expect(
      screen.getAllByRole("columnheader").map((head) => head.textContent),
    ).toEqual(["类别", "日期", "金额"]);

    const rows = screen.getAllByRole("row").slice(1);
    const topup = rows.find((row) => row.textContent?.includes("充值"))!;
    const topupCells = within(topup).getAllByRole("cell");
    expect(topupCells).toHaveLength(3);
    expect(topupCells[0].textContent).toBe("充值");
    expect(within(topupCells[0]).queryByText(/新加坡/)).toBeNull();

    const machine = rows.find((row) => row.textContent?.includes("机器费"))!;
    const machineCells = within(machine).getAllByRole("cell");
    expect(machineCells[0].textContent).toBe(
      "机器费 新加坡 1 · s-1vcpu-1gb / sgp1",
    );
    expect(
      within(machineCells[0]).getByText("新加坡 1 · s-1vcpu-1gb / sgp1").className,
    ).toContain("billing-table__server");
  });

  it("金额带正负号、固定两位小数；零金额不带号", async () => {
    renderTable(makeBridge(async () => ledger()));
    await expandAndWait();
    await screen.findByText("+$120.00");

    expect(screen.getByText("−$0.20")).toBeTruthy();
    expect(screen.getByText("−$0.45")).toBeTruthy();
    expect(screen.getByText("+$2.00")).toBeTruthy();
    expect(screen.getByText("−$0.80")).toBeTruthy();
    cleanup();

    renderTable(
      makeBridge(async () =>
        ledger({
          entries: [
            {
              id: "z1",
              kind: "other",
              amount_cents: 0,
              at: AT,
              server: null,
              note: null,
            },
          ],
        }),
      ),
    );
    await expandAndWait();
    expect(await screen.findByText("$0.00")).toBeTruthy();
    expect(screen.queryByText("+$0.00")).toBeNull();
    expect(screen.queryByText("−$0.00")).toBeNull();
  });

  it("日期按本地日显示，毫秒当毫秒用", async () => {
    renderTable(makeBridge(async () => ledger()));
    await expandAndWait();
    await screen.findByText("11月5日");
    expect(screen.getByText("11月4日")).toBeTruthy();
    expect(formatBillingDay(AT, "en")).toMatch(/^Nov\s+5$/);
  });

  it("空账本：展开后给合计与空态", async () => {
    const load = vi.fn(async () => ledger({ entries: [] }));
    renderTable(makeBridge(load));

    expand();
    expect(await screen.findByText("最近 30 天没有消费")).toBeTruthy();
    expect(screen.getByText(/充值 \$120\.00/)).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
    expect(load).toHaveBeenCalledTimes(1);
  });

  it("被截断时表格底部有一行脚注", async () => {
    renderTable(makeBridge(async () => ledger({ truncated: true })));
    await expandAndWait();
    await screen.findByText("只显示最近 1000 笔");
  });

  it("显示更多每次 +100，焦点落到新出现的第一行", async () => {
    const entries = Array.from({ length: 150 }, (_, index) => ({
      id: `e${index + 1}`,
      kind: "machine_day" as const,
      amount_cents: -20,
      at: AT - index * DAY,
      server: SERVER,
      note: null,
    }));
    renderTable(makeBridge(async () => ledger({ entries })));
    await expandAndWait();

    const rows = () => screen.getAllByRole("row").slice(1);
    expect(rows()).toHaveLength(40);

    fireEvent.click(screen.getByRole("button", { name: "显示更多" }));
    expect(rows()).toHaveLength(140);
    expect(document.activeElement?.getAttribute("data-entry-id")).toBe("e41");

    fireEvent.click(screen.getByRole("button", { name: "显示更多" }));
    expect(rows()).toHaveLength(150);
    expect(screen.queryByRole("button", { name: "显示更多" })).toBeNull();
  });

  it("失败态：展开后才请求，给原因与重试", async () => {
    const load = vi
      .fn()
      .mockRejectedValueOnce({ code: "TIMEOUT", message: "" })
      .mockResolvedValueOnce(ledger());
    renderTable(makeBridge(load as unknown as () => Promise<BillingLedger>));

    expect(screen.queryByText("账单服务没有按时返回。")).toBeNull();
    expand();
    expect(await screen.findByText("账单服务没有按时返回。")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(await screen.findByRole("table")).toBeTruthy();
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("权限错误用全站同一句；业务错误不冒充「连不上」", async () => {
    renderTable(
      makeBridge(async () => {
        throw { code: "PERMISSION_DENIED", message: "" };
      }),
    );
    expand();
    await screen.findByText("没有权限做这个操作。");
    cleanup();

    renderTable(
      makeBridge(async () => {
        throw {
          code: "PRECONDITION_FAILED",
          message: "",
          details: { reason: "conflict" },
        };
      }),
    );
    expand();
    await screen.findByText("账单暂时打不开。");
    expect(screen.queryByText("账单服务暂时连不上。")).toBeNull();
  });

  it("未登录与数据不完整各有自己的原因句", async () => {
    renderTable(
      makeBridge(async () => {
        throw { code: "UNAUTHENTICATED", message: "" };
      }),
    );
    expand();
    await screen.findByText("需要先登录才能看账单。");
    cleanup();

    renderTable(
      makeBridge(async () => {
        throw {
          code: "UPSTREAM_ERROR",
          message: "",
          details: { reason: "invalid_response" },
        };
      }),
    );
    expand();
    await screen.findByText("账单数据不完整。");
  });

  it("读取中只有静态骨架与状态句", () => {
    renderTable(makeBridge(() => new Promise<BillingLedger>(() => {})));
    expect(screen.queryByText("读取中…")).toBeNull();
    expand();
    expect(screen.getByText("读取中…")).toBeTruthy();
    expect(document.querySelector(".billing-skeleton")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
  });
});
