/** @vitest-environment jsdom */
import { beforeEach, describe, expect, it } from "vitest";
import { CONTINENT_LABELS } from "./labels";
import {
  MOCK_MY_SERVER_REGIONS,
  MockMyServerService,
} from "./mockMyServerService";

describe("套餐可售地区", () => {
  it("与 DO 目录一致：16 个地区、中文名", () => {
    expect(MOCK_MY_SERVER_REGIONS).toHaveLength(16);
    expect(MOCK_MY_SERVER_REGIONS[0]).toEqual({
      id: "sgp1",
      name: "新加坡 1",
      continent: "asia",
    });
  });

  it("不含已下线的旧地区；顺序稳定", () => {
    const ids = MOCK_MY_SERVER_REGIONS.map((region) => region.id);
    ["nrt", "lax", "gru", "bkk"].forEach((id) => expect(ids).not.toContain(id));
    expect(ids.slice(0, 4)).toEqual(["sgp1", "blr1", "nyc1", "nyc2"]);
    expect(ids[7]).toBe("tor1");
  });

  it("每个地区都有已知大陆分组", () => {
    MOCK_MY_SERVER_REGIONS.forEach((region) =>
      expect(CONTINENT_LABELS[region.continent]).toBeTruthy(),
    );
  });
});

describe("mock 目录套餐", () => {
  it("三档次序与价格和控制面一致", () => {
    const { plans } = new MockMyServerService().catalog();
    expect(plans).toEqual([
      {
        id: "s-1vcpu-512mb-10gb",
        label: "1 核 · 512 MB",
        hourly_usd: 0.00595,
        monthly_usd: 6,
        daily_price_cents: 20,
        transfer_gib: 500,
      },
      {
        id: "s-1vcpu-1gb",
        label: "1 核 · 1 GB",
        hourly_usd: 0.00893,
        monthly_usd: 9,
        daily_price_cents: 30,
        transfer_gib: 1000,
      },
      {
        id: "s-1vcpu-2gb",
        label: "1 核 · 2 GB",
        hourly_usd: 0.01786,
        monthly_usd: 18,
        daily_price_cents: 60,
        transfer_gib: 2000,
      },
    ]);
  });
});

describe("mock 默认数据", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it("没有存档时是空库，不预置演示服务器", () => {
    const { servers } = new MockMyServerService().list();
    expect(servers).toEqual([]);
  });

  it("账号默认未登录，钱包要求先登录", () => {
    const service = new MockMyServerService();
    expect(service.account()).toMatchObject({ logged_in: false, email: null });
    expect(() => service.wallet()).toThrow();
  });
});

describe("mock 邀请码（优惠券模型）", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  function signedIn() {
    const service = new MockMyServerService();
    service.loginVerify("buyer@example.com", "123456");
    return service;
  }

  it("有效演示码：充值被接受，钱包 referral_used 变 true；同一账户再用码回 invalid", () => {
    const service = signedIn();
    expect(service.wallet().referral_used).toBe(false);
    service.topup(1000, "ref_azv8w7yp");
    expect(service.wallet().referral_used).toBe(true);

    let failure: unknown;
    try {
      service.topup(1000, "ref_azv8w7yp");
    } catch (error) {
      failure = error;
    }
    expect(failure).toMatchObject({
      code: "INVALID_ARGUMENT",
      details: { reason: "referral_code_invalid" },
    });
  });

  it("未知码：充值被拒，账户保持未用", () => {
    const service = signedIn();
    let failure: unknown;
    try {
      service.topup(1000, "ref_unknown");
    } catch (error) {
      failure = error;
    }
    expect(failure).toMatchObject({
      code: "INVALID_ARGUMENT",
      details: { reason: "referral_code_invalid" },
    });
    expect(service.wallet().referral_used).toBe(false);
  });

  it("不带码：照常充值，不置已用", () => {
    const service = signedIn();
    service.topup(1000);
    expect(service.wallet().referral_used).toBe(false);
  });
});

describe("流量样例（第三段验界面）", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it("seedTrafficDemo 只有 ok / unpaid，账号池合计落在 85% 附近", () => {
    const service = new MockMyServerService();
    service.seedTrafficDemo();
    const { servers, traffic_pool } = service.list();

    expect(servers).toHaveLength(5);
    expect(servers.map((server) => server.traffic_state)).toEqual([
      "ok",
      "ok",
      "ok",
      "ok",
      "unpaid",
    ]);

    const byId = new Map(servers.map((server) => [server.server_id, server]));
    const okA = byId.get("srv_traffic_ok_a")!;
    const okB = byId.get("srv_traffic_ok_b")!;
    const okC = byId.get("srv_traffic_ok_c")!;
    const unknown = byId.get("srv_traffic_unknown")!;
    const unpaid = byId.get("srv_traffic_unpaid")!;

    // 额度按 §4.1：1000 GiB 月额度 / 28 天。
    const limit = Math.floor((1000 * 1024 ** 3) / 28);
    for (const server of [okA, okB, okC]) {
      expect(server.traffic_limit_bytes).toBe(limit);
      // 单台不再有 over：ok 的已用不超过自己的已释放额度。
      expect(server.traffic_used_bytes).toBeLessThanOrEqual(limit);
    }
    // 三台 ok 的已用量各不相同，界面一眼能分辨。
    expect(
      new Set([okA.traffic_used_bytes, okB.traffic_used_bytes, okC.traffic_used_bytes])
        .size,
    ).toBe(3);

    // 额度未知：limit = 0，状态必须是 ok（不知道额度就不能断言超支）。
    expect(unknown.traffic_limit_bytes).toBe(0);
    expect(unknown.traffic_state).toBe("ok");
    expect(unknown.traffic_used_bytes).toBeGreaterThan(0);

    // 流量超支停机：destroyed 墓碑 + traffic_overage，已用超过已释放。
    expect(unpaid.state).toBe("destroyed");
    expect(unpaid.failure).toMatchObject({
      code: "traffic_overage",
      retryable: false,
    });
    expect(unpaid.traffic_used_bytes).toBeGreaterThan(unpaid.traffic_limit_bytes);

    // 账号池：已用 ≈ 已释放的 85.4%（含列表里看不到的那台用户销毁机器），
    // 账户弹层能直接看到琥珀提示。
    const ratio = traffic_pool!.usedBytes / traffic_pool!.limitBytes;
    expect(ratio).toBeGreaterThanOrEqual(0.853);
    expect(ratio).toBeLessThanOrEqual(0.855);
    expect(servers.map((server) => server.server_id)).not.toContain(
      "srv_traffic_deleted",
    );

    for (const server of servers) {
      expect(server.traffic_used_bytes).toBeGreaterThan(0);
      if (server.traffic_limit_bytes > 0) {
        expect(server.traffic_reset_at).toMatch(/^\d{4}-\d{2}-01T00:00:00\.000Z$/);
      }
    }
  });

  it("用户主动销毁的机器不在列表里，但已用与已释放计入账号池", () => {
    const service = new MockMyServerService();
    service.seedTrafficDemo();
    const key = "veyl.mock.myServers";
    const store = JSON.parse(localStorage.getItem(key) ?? "{}") as {
      servers: Array<Record<string, unknown>>;
    };
    const deleted = store.servers.find(
      (server) => server.server_id === "srv_traffic_deleted",
    );
    expect(deleted).toBeDefined();
    expect(deleted?.state).toBe("destroyed");
    expect(deleted?.failure).toBeNull();
    expect(deleted?.traffic_used_bytes as number).toBeGreaterThan(0);

    const { servers, traffic_pool } = service.list();
    expect(servers).toHaveLength(5);
    expect(servers.map((server) => server.server_id)).not.toContain(
      "srv_traffic_deleted",
    );
    expect(traffic_pool?.usedBytes).toBe(
      store.servers.reduce(
        (sum, server) => sum + (server.traffic_used_bytes as number),
        0,
      ),
    );
    expect(traffic_pool?.limitBytes).toBe(
      store.servers.reduce(
        (sum, server) => sum + (server.traffic_limit_bytes as number),
        0,
      ),
    );
  });

  it("账号池对全量机器求和，包含列表里看不到的手动销毁行", () => {
    const service = new MockMyServerService();
    service.seedTrafficDemo();
    const key = "veyl.mock.myServers";
    const store = JSON.parse(localStorage.getItem(key) ?? "{}") as {
      servers: Array<Record<string, unknown>>;
    };
    store.servers.push({
      ...store.servers[0],
      server_id: "srv_gone_manual",
      state: "destroyed",
      failure: null,
      traffic_used_bytes: 3_221_225_472,
    });
    localStorage.setItem(key, JSON.stringify(store));

    const { servers, traffic_pool } = service.list();
    expect(servers.map((server) => server.server_id)).not.toContain(
      "srv_gone_manual",
    );
    expect(traffic_pool?.usedBytes).toBe(
      store.servers.reduce(
        (sum, server) => sum + (server.traffic_used_bytes as number),
        0,
      ),
    );
  });

  it("重复 seed 不重复加行", () => {
    const service = new MockMyServerService();
    service.seedTrafficDemo();
    service.seedTrafficDemo();
    expect(service.list().servers).toHaveLength(5);
  });
});

describe("首次取凭据才落本地节点行", () => {
  const STORE_KEY = "veyl.mock.myServers";

  it("就绪后列表里仍为空，credentials() 落库后下一次列表才可见", () => {
    localStorage.clear();
    const started = Date.now() - 60_000;
    localStorage.setItem(
      STORE_KEY,
      JSON.stringify({
        servers: [
          {
            server_id: "srv_1",
            name: "新加坡 1 · DigitalOcean",
            region: "sgp1",
            plan: "s-1vcpu-1gb",
            state: "creating",
            created_at: new Date(started).toISOString(),
            ip: "45.76.10.20", // secret-scan:allow 测试夹具
            port: null,
            node_id: null,
            local_node_id: null,
            hourly_usd: 0.00893,
            monthly_usd: 9,
            daily_price_cents: 30,
            transfer_gib: 1000,
            paid_until: null,
            billing_state: "pending",
            grace_ends_at: null,
            failure: null,
            started_at: started,
          },
        ],
        orders: [],
        next_id: 2,
        balance_cents: 0,
      }),
    );
    const service = new MockMyServerService();

    const ready = service.list().servers[0];
    expect(ready.state).toBe("healthy");
    // node_id 是控制面 id；本地节点行要等取凭据才落。
    expect(ready.node_id).toBe("node_srv_1");
    expect(ready.local_node_id).toBeNull();

    expect(service.credentials("srv_1").node_id).toBe("local_srv_1");
    expect(service.list().servers[0].local_node_id).toBe("local_srv_1");
  });
});

describe("账单流水样例", () => {
  const STORE_KEY = "veyl.mock.myServers";
  const ACCOUNT_KEY = "veyl.mock.account";

  beforeEach(() => {
    localStorage.clear();
    localStorage.setItem(
      ACCOUNT_KEY,
      JSON.stringify({ logged_in: true, email: "a@b.co" }),
    );
    localStorage.setItem(
      STORE_KEY,
      JSON.stringify({
        servers: [],
        orders: [],
        next_id: 1,
        balance_cents: 420,
      }),
    );
  });

  it("22 笔、六类齐全，推荐奖拆成推荐人 / 充值人，totals 与逐行求和一致", () => {
    const ledger = new MockMyServerService().billingLedger();

    expect(ledger.entries).toHaveLength(22);
    expect(new Set(ledger.entries.map((entry) => entry.kind))).toEqual(
      new Set(["topup", "machine_day", "traffic", "refund", "referral", "other"]),
    );
    expect(ledger.entries.some((entry) => entry.server === null)).toBe(true);
    expect(ledger.entries.some((entry) => entry.server !== null)).toBe(true);
    expect(ledger.entries.some((entry) => entry.amount_cents > 0)).toBe(true);
    expect(ledger.entries.some((entry) => entry.amount_cents < 0)).toBe(true);
    // referral 两笔各带 role，界面据此拆两行。
    const referral = ledger.entries.filter((entry) => entry.kind === "referral");
    expect(referral.map((entry) => entry.role).sort()).toEqual(["referee", "referrer"]);
    // other 类也要一正一负：否则界面里认不出的类别永远测不到正负号。
    const other = ledger.entries.filter((entry) => entry.kind === "other");
    expect(other.some((entry) => entry.amount_cents > 0)).toBe(true);
    expect(other.some((entry) => entry.amount_cents < 0)).toBe(true);
    expect(ledger.truncated).toBe(false);
    // totals 与控制面同口径：充值只合计 topup，推荐奖单独进 bonus，扣费合计所有负数。
    expect(ledger.totals.topup_cents).toBe(
      ledger.entries
        .filter((entry) => entry.kind === "topup")
        .reduce((sum, entry) => sum + entry.amount_cents, 0),
    );
    expect(ledger.totals.bonus_cents).toBe(240);
    expect(ledger.totals.charge_cents).toBe(
      -ledger.entries
        .filter((entry) => entry.amount_cents < 0)
        .reduce((sum, entry) => sum + entry.amount_cents, 0),
    );
    // 倒序：第一条最新；时间都是毫秒且落在窗口内。
    expect(ledger.entries[0].at).toBeGreaterThan(ledger.entries[21].at);
    expect(ledger.entries[0].at).toBeGreaterThan(Date.now() - 86_400_000);
    expect(ledger.balance_cents).toBe(420);
  });

  it("days 合法就用它，越界与省略都回落 30", () => {
    const service = new MockMyServerService();
    expect(service.billingLedger(7).window_days).toBe(7);
    expect(service.billingLedger(100).window_days).toBe(30);
    expect(service.billingLedger(0).window_days).toBe(30);
    expect(service.billingLedger().window_days).toBe(30);
  });

  it("未登录不返回样例", () => {
    localStorage.setItem(
      ACCOUNT_KEY,
      JSON.stringify({ logged_in: false, email: null }),
    );
    expect(() => new MockMyServerService().billingLedger()).toThrow();
  });
});

describe("建机余额门槛（日价 × 7）", () => {
  const STORE_KEY = "veyl.mock.myServers";
  const ACCOUNT_KEY = "veyl.mock.account";

  function seed(balanceCents: number) {
    localStorage.setItem(
      ACCOUNT_KEY,
      JSON.stringify({ logged_in: true, email: "a@b.co" }),
    );
    localStorage.setItem(
      STORE_KEY,
      JSON.stringify({
        servers: [],
        orders: [],
        next_id: 1,
        balance_cents: balanceCents,
      }),
    );
  }

  function setBalance(balanceCents: number) {
    const store = JSON.parse(localStorage.getItem(STORE_KEY) as string);
    store.balance_cents = balanceCents;
    localStorage.setItem(STORE_KEY, JSON.stringify(store));
  }

  function order(service: MockMyServerService, key: string) {
    return service.create({
      region: "sgp1",
      plan: "s-1vcpu-1gb",
      idempotencyKey: key,
    });
  }

  it("余额 6 天费用被拒：短差按 7 天门槛算", () => {
    // $0.30/天 × 7 = 210 分；200 分只够 6 天。
    seed(200);
    const service = new MockMyServerService();
    const created = order(service, "k1");

    let thrown: unknown = null;
    try {
      service.checkout(created.order_id);
    } catch (error) {
      thrown = error;
    }
    expect(thrown).toMatchObject({
      code: "PRECONDITION_FAILED",
      details: {
        reason: "insufficient_balance",
        required_cents: 210,
        shortfall_cents: 10,
        min_days: 7,
      },
    });
    // 拒绝时不扣钱。
    expect(service.wallet().balance_cents).toBe(200);
  });

  it("余额正好 7 天放行：只扣 1 天", () => {
    seed(200);
    const service = new MockMyServerService();
    const created = order(service, "k2");
    setBalance(210);

    const paid = service.checkout(created.order_id);
    // 2.39.0 起返回订单：server_id 写在订单上，没有扣费字段。
    expect(paid.order_id).toBe(created.order_id);
    expect(paid.state).toBe("provisioning");
    expect(paid.server_id).toBeTruthy();
    expect("charged_cents" in paid).toBe(false);
    // 余额仍只扣 1 天。
    expect(service.wallet().balance_cents).toBe(180);
  });
});
