import { beforeEach, describe, expect, it, vi } from "vitest";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
}));

import { TauriAgentBridge } from "./tauriBridge";

beforeEach(() => {
  invoke.mockReset();
});

const FORMATS = ["singbox", "clash", "ss", "shadowrocket"] as const;

describe("手机端导出的格式白名单", () => {
  it("四种格式全部透传：漏一种界面就会显示「暂时生成不了」", async () => {
    invoke.mockResolvedValueOnce({
      state: "ok",
      node_count: 1,
      created_at: 1,
      site_url: "https://veyl.dessage.org",
      formats: FORMATS.map((format) => ({
        format,
        url: `https://veyl:t@veyl.example/v1/mobile/profile/${format}`,
        qr_data_url: "data:image/svg+xml;base64,AA==",
      })),
    });

    const bridge = new TauriAgentBridge();
    const data = await bridge.mobileExportGet();
    expect(data.state).toBe("ok");
    if (data.state !== "ok") return;
    expect(data.formats.map((item) => item.format)).toEqual([...FORMATS]);
    // 站点 origin 原样透传，跟 profile 的 API 主机无关。
    expect(data.site_url).toBe("https://veyl.dessage.org");
  });

  it("旧二进制没有 site_url 时落空串，不把 undefined 带到组件", async () => {
    invoke.mockResolvedValueOnce({
      state: "ok",
      node_count: 1,
      created_at: 1,
      formats: [
        {
          format: "singbox",
          url: "https://veyl:t@veyl.example/v1/mobile/profile",
          qr_data_url: "data:image/svg+xml;base64,AA==",
        },
      ],
    });

    const bridge = new TauriAgentBridge();
    const data = await bridge.mobileExportGet();
    if (data.state !== "ok") throw new Error("应为 ok");
    expect(data.site_url).toBe("");
  });

  it("未知格式丢弃，不让它变成没有 url 的半条数据", async () => {
    invoke.mockResolvedValueOnce({
      state: "ok",
      node_count: 1,
      created_at: 1,
      formats: [
        { format: "surge", url: "https://x/1", qr_data_url: "data:x" },
        { format: "ss", url: "https://x/2", qr_data_url: "data:y" },
        { format: "shadowrocket", url: "https://x/3" },
      ],
    });

    const bridge = new TauriAgentBridge();
    const data = await bridge.mobileExportGet();
    if (data.state !== "ok") throw new Error("应为 ok");
    expect(data.formats.map((item) => item.format)).toEqual(["ss"]);
  });
});

const SVG = "data:image/svg+xml;base64,AA==";

describe("mobileClientsQr 的平台与二维码解析", () => {
  it("hiddify 五个平台全部解析：手机带 SVG 二维码，桌面恒为 null", async () => {
    const platforms = [
      { platform: "windows", url: "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Windows-Setup-x64.exe", qr_data_url: null },
      { platform: "macos", url: "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-MacOS.dmg", qr_data_url: null },
      { platform: "linux", url: "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Linux-x64.AppImage", qr_data_url: null },
      { platform: "ios", url: "https://apps.apple.com/us/app/hiddify-proxy-vpn/id6596777532", qr_data_url: SVG },
      { platform: "android", url: "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Android-universal.apk", qr_data_url: SVG },
    ];
    invoke.mockResolvedValueOnce({ platforms });

    const bridge = new TauriAgentBridge();
    const data = await bridge.mobileClientsQr("hiddify");

    expect(invoke).toHaveBeenCalledWith("mobile_clients_qr", { client: "hiddify" });
    expect(data.platforms).toEqual(platforms);
    expect(data.platforms.slice(0, 3).map((entry) => entry.qr_data_url)).toEqual([null, null, null]);
    expect(data.platforms.slice(3).map((entry) => entry.qr_data_url)).toEqual([SVG, SVG]);
  });

  it("clashmi / clashverge / flclash 可正常解析并按原顺序透传", async () => {
    const cases = [
      {
        client: "clashmi" as const,
        platforms: [
          { platform: "windows", url: "https://github.com/KaringX/clashmi/releases/latest", qr_data_url: null },
          { platform: "macos", url: "https://github.com/KaringX/clashmi/releases/latest", qr_data_url: null },
          { platform: "linux", url: "https://github.com/KaringX/clashmi/releases/latest", qr_data_url: null },
          { platform: "ios", url: "https://apps.apple.com/us/app/clash-mi/id6744321968", qr_data_url: SVG },
          { platform: "android", url: "https://github.com/KaringX/clashmi/releases/latest", qr_data_url: SVG },
        ],
      },
      {
        client: "clashverge" as const,
        platforms: [
          { platform: "windows", url: "https://github.com/clash-verge-rev/clash-verge-rev/releases/latest", qr_data_url: null },
          { platform: "macos", url: "https://github.com/clash-verge-rev/clash-verge-rev/releases/latest", qr_data_url: null },
          { platform: "linux", url: "https://github.com/clash-verge-rev/clash-verge-rev/releases/latest", qr_data_url: null },
        ],
      },
      {
        client: "flclash" as const,
        platforms: [
          { platform: "windows", url: "https://github.com/concord-net/FlClash/releases/latest", qr_data_url: null },
          { platform: "macos", url: "https://github.com/concord-net/FlClash/releases/latest", qr_data_url: null },
          { platform: "linux", url: "https://github.com/concord-net/FlClash/releases/latest", qr_data_url: null },
          { platform: "android", url: "https://github.com/concord-net/FlClash/releases/latest", qr_data_url: SVG },
        ],
      },
    ];

    for (const item of cases) {
      invoke.mockResolvedValueOnce({ platforms: item.platforms });
      const data = await new TauriAgentBridge().mobileClientsQr(item.client);
      expect(invoke).toHaveBeenLastCalledWith("mobile_clients_qr", { client: item.client });
      expect(data.platforms.map((entry) => entry.platform)).toEqual(
        item.platforms.map((entry) => entry.platform),
      );
      expect(data.platforms).toEqual(item.platforms);
    }
  });

  it("非法 platform 与 qr_data_url 非 string|null 的条目被丢弃，合法条目保留", async () => {
    invoke.mockResolvedValueOnce({
      platforms: [
        { platform: "web", url: "https://x/1", qr_data_url: null },
        { platform: "ios", url: "https://x/2", qr_data_url: 123 },
        { platform: "android", url: "https://x/3" },
        { platform: "windows", url: "https://x/4", qr_data_url: { svg: true } },
        { platform: "macos", url: "https://x/5", qr_data_url: null },
      ],
    });

    const data = await new TauriAgentBridge().mobileClientsQr("clashverge");

    expect(data.platforms).toEqual([
      { platform: "macos", url: "https://x/5", qr_data_url: null },
    ]);
  });

  it("缺少 platforms、空数组或合法条目全被丢完时报 UPSTREAM_ERROR", async () => {
    for (const raw of [
      {},
      { platforms: [] },
      {
        platforms: [
          { platform: "desktop", url: "https://x/1", qr_data_url: null },
          { platform: "linux", url: "https://x/2", qr_data_url: undefined },
        ],
      },
    ]) {
      invoke.mockResolvedValueOnce(raw);
      await expect(new TauriAgentBridge().mobileClientsQr("flclash")).rejects.toMatchObject({
        code: "UPSTREAM_ERROR",
      });
    }
  });
});
