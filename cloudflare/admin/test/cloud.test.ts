import { describe, expect, it } from "vitest";

import {
  countDroplets,
  diffDroplets,
  listDroplets,
  parseDroplet,
  type CloudDroplet,
  type KnownServer,
} from "../src/cloud";

function droplet(overrides: Partial<CloudDroplet> = {}): CloudDroplet {
  return {
    provider_id: "1",
    name: "veyl-1",
    ip: "203.0.113.9",
    tags: [],
    created_at: "2026-11-27T10:00:00Z",
    ...overrides,
  };
}

type FakeFetch = (url: string, init?: RequestInit) => Promise<Response>;

describe("parseDroplet", () => {
  it("数字 id 统一成字符串，取 public IPv4 与 tag", () => {
    const parsed = parseDroplet({
      id: 4242,
      name: "veyl-a",
      created_at: "2026-11-27T10:00:00Z",
      tags: ["veyl:srv:srv_1", "veyl:env:production"],
      networks: {
        v4: [
          { ip_address: "10.0.0.2", type: "private" },
          { ip_address: "203.0.113.7", type: "public" },
        ],
      },
    });

    expect(parsed).toEqual({
      provider_id: "4242",
      name: "veyl-a",
      ip: "203.0.113.7",
      tags: ["veyl:srv:srv_1", "veyl:env:production"],
      created_at: "2026-11-27T10:00:00Z",
    });
  });

  it("没有 id 的条目直接丢弃", () => {
    expect(parseDroplet({ name: "x" })).toBeNull();
  });
});

describe("diffDroplets", () => {
  it("数字 id 与字符串 provider_id 视为同一台，只报云上有、库里没有的", () => {
    const droplets = [
      droplet({ provider_id: "100" }),
      droplet({ provider_id: "200", name: "orphan" }),
    ];
    const known: KnownServer[] = [
      { id: "srv_a", account_id: "acct_a", env: "prod", provider_id: "100" },
    ];

    const orphans = diffDroplets(droplets, known);

    expect(orphans.map((entry) => entry.provider_id)).toEqual(["200"]);
  });

  it("从 tag 解析 server / account / env，缺失时留空", () => {
    const tagged = droplet({
      provider_id: "9",
      tags: ["veyl:srv:srv_9", "veyl:acct:acct_9", "veyl:env:production"],
    });
    const untagged = droplet({ provider_id: "10" });

    const orphans = diffDroplets([tagged, untagged], []);

    expect(orphans[0]).toMatchObject({
      server_id: "srv_9",
      account_id: "acct_9",
      env: "production",
    });
    expect(orphans[1]).toMatchObject({ server_id: "", account_id: "", env: "" });
  });

  it("provider_id 为空的库行不参与匹配", () => {
    const known: KnownServer[] = [
      { id: "srv_x", account_id: "acct", env: "dev", provider_id: null },
    ];
    expect(diffDroplets([droplet({ provider_id: "5" })], known)).toHaveLength(1);
  });

  it("provider_id 还没写回、但 veyl:srv tag 命中 server id：不算孤儿", () => {
    const fresh = droplet({ provider_id: "999", tags: ["veyl:srv:srv_new"] });
    const known: KnownServer[] = [
      { id: "srv_new", account_id: "acct", env: "prod", provider_id: null },
    ];

    expect(diffDroplets([fresh], known)).toEqual([]);
  });
});

describe("DO 调用", () => {
  it("计数取 meta.total，带 Bearer 且 per_page=1", async () => {
    const calls: string[] = [];
    const fake: FakeFetch = async (url, init) => {
      calls.push(url);
      expect((init?.headers as Record<string, string>).authorization).toBe("Bearer do-token");
      return new Response(JSON.stringify({ meta: { total: 15 } }), { status: 200 });
    };

    expect(await countDroplets("do-token", fake)).toEqual({ ok: true, value: { total: 15 } });
    expect(calls[0]).toBe("https://api.digitalocean.com/v2/droplets?per_page=1");
  });

  it("列表按 links.next 或 page*200>=total 截止", async () => {
    const pages: number[] = [];
    const fake: FakeFetch = async (url) => {
      const page = Number(new URL(url).searchParams.get("page"));
      pages.push(page);
      const droplets =
        page === 1
          ? Array.from({ length: 200 }, (_, index) => ({ id: index + 1, name: `d${index}` }))
          : Array.from({ length: 50 }, (_, index) => ({ id: 201 + index, name: `d${200 + index}` }));
      return new Response(
        JSON.stringify({
          droplets,
          meta: { total: 250 },
          links: { pages: page < 2 ? { next: "https://api.digitalocean.com/v2/droplets?page=2" } : {} },
        }),
        { status: 200 },
      );
    };

    const result = await listDroplets("t", fake);

    expect(result.ok && result.value.droplets).toHaveLength(250);
    expect(result.ok && result.value.truncated).toBe(false);
    expect(pages).toEqual([1, 2]);
  });

  it("撞到 10 页上限时标记 truncated", async () => {
    const pages: number[] = [];
    const fake: FakeFetch = async (url) => {
      const page = Number(new URL(url).searchParams.get("page"));
      pages.push(page);
      return new Response(
        JSON.stringify({
          droplets: [{ id: page * 200, name: `d${page}` }],
          meta: { total: 5_000 },
          links: { pages: { next: `https://api.digitalocean.com/v2/droplets?page=${page + 1}` } },
        }),
        { status: 200 },
      );
    };

    const result = await listDroplets("t", fake);

    expect(result.ok && result.value.truncated).toBe(true);
    expect(pages).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
  });

  it("非 200 只回稳定 code，不把上游正文带出去", async () => {
    const fake: FakeFetch = async () =>
      new Response("secret upstream text", { status: 500 });

    const result = await countDroplets("t", fake);

    expect(result).toEqual({ ok: false, code: "upstream_error" });
    expect(JSON.stringify(result)).not.toContain("secret upstream text");
  });

  it("网络错误回稳定 code", async () => {
    const fake: FakeFetch = async () => {
      throw new Error("net down");
    };
    expect(await countDroplets("t", fake)).toEqual({ ok: false, code: "upstream_error" });
  });
});
