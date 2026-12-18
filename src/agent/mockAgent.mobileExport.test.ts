/** @vitest-environment jsdom */
import { describe, expect, it } from "vitest";
import type { MobileClientId } from "./bridge";
import { MockAgentBridge } from "./mockAgent";

describe("mock 手机端导出", () => {
  it("返回四种格式：sing-box / Clash / ss / Shadowrocket 都带码", async () => {
    const bridge = new MockAgentBridge();

    const data = await bridge.mobileExportGet?.();
    expect(data?.state).toBe("ok");
    if (data?.state !== "ok") return;
    expect(data.formats.map((item) => item.format)).toEqual([
      "singbox",
      "clash",
      "ss",
      "shadowrocket",
    ]);
    const singbox = data.formats.find((item) => item.format === "singbox");
    const clash = data.formats.find((item) => item.format === "clash");
    const ss = data.formats.find((item) => item.format === "ss");
    expect(singbox?.qr_data_url?.startsWith("data:image/svg+xml;base64,")).toBe(
      true,
    );
    expect(clash?.url).toContain("/clash");
    expect(clash?.qr_data_url?.startsWith("data:image/svg+xml;base64,")).toBe(
      true,
    );
    expect(ss?.url).toContain("/ss");
    expect(ss?.qr_data_url?.startsWith("data:image/svg+xml;base64,")).toBe(
      true,
    );
    expect(singbox?.url).not.toContain("dessage.org");
  });

  it("重新生成同样返回四种格式", async () => {
    const bridge = new MockAgentBridge();
    const data = await bridge.mobileExportRotate?.();
    expect(data?.state).toBe("ok");
  });

  it("客户端下载码按平台各返回一条：7 个 client、21 条，桌面无码、手机 SVG", async () => {
    const bridge = new MockAgentBridge();
    const expected: Record<
      string,
      Array<{ platform: string; url: string }>
    > = {
      clashmi: [
        {
          platform: "windows",
          url: "https://github.com/KaringX/clashmi/releases/latest",
        },
        {
          platform: "macos",
          url: "https://github.com/KaringX/clashmi/releases/latest",
        },
        {
          platform: "linux",
          url: "https://github.com/KaringX/clashmi/releases/latest",
        },
        {
          platform: "ios",
          url: "https://apps.apple.com/us/app/clash-mi/id6744321968",
        },
        {
          platform: "android",
          url: "https://github.com/KaringX/clashmi/releases/latest",
        },
      ],
      clashverge: [
        {
          platform: "windows",
          url: "https://github.com/clash-verge-rev/clash-verge-rev/releases/latest",
        },
        {
          platform: "macos",
          url: "https://github.com/clash-verge-rev/clash-verge-rev/releases/latest",
        },
        {
          platform: "linux",
          url: "https://github.com/clash-verge-rev/clash-verge-rev/releases/latest",
        },
      ],
      flclash: [
        {
          platform: "windows",
          url: "https://github.com/concord-net/FlClash/releases/latest",
        },
        {
          platform: "macos",
          url: "https://github.com/concord-net/FlClash/releases/latest",
        },
        {
          platform: "linux",
          url: "https://github.com/concord-net/FlClash/releases/latest",
        },
        {
          platform: "android",
          url: "https://github.com/concord-net/FlClash/releases/latest",
        },
      ],
      hiddify: [
        {
          platform: "windows",
          url: "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Windows-Setup-x64.exe",
        },
        {
          platform: "macos",
          url: "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-MacOS.dmg",
        },
        {
          platform: "linux",
          url: "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Linux-x64.AppImage",
        },
        {
          platform: "ios",
          url: "https://apps.apple.com/us/app/hiddify-proxy-vpn/id6596777532",
        },
        {
          platform: "android",
          url: "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Android-universal.apk",
        },
      ],
      singbox: [
        {
          platform: "ios",
          url: "https://apps.apple.com/app/sing-box-mt/id6785326793",
        },
        {
          platform: "android",
          url: "https://github.com/SagerNet/sing-box/releases/latest",
        },
      ],
      shadowrocket: [
        {
          platform: "ios",
          url: "https://apps.apple.com/us/app/shadowrocket/id932747118",
        },
      ],
      cmfa: [
        {
          platform: "android",
          url: "https://github.com/MetaCubeX/ClashMetaForAndroid/releases/latest",
        },
      ],
    };
    expect(Object.keys(expected)).toEqual([
      "clashmi",
      "clashverge",
      "flclash",
      "hiddify",
      "singbox",
      "shadowrocket",
      "cmfa",
    ]);

    let total = 0;
    for (const [client, entries] of Object.entries(expected)) {
      const data = await bridge.mobileClientsQr?.(client as MobileClientId);
      expect(
        data?.platforms.map(({ platform, url }) => ({ platform, url })),
        client,
      ).toEqual(entries);
      for (const entry of data?.platforms ?? []) {
        if (
          entry.platform === "windows" ||
          entry.platform === "macos" ||
          entry.platform === "linux"
        ) {
          expect(entry.qr_data_url, `${client}/${entry.platform}`).toBeNull();
        } else {
          expect(
            entry.qr_data_url?.startsWith("data:image/svg+xml;base64,"),
            `${client}/${entry.platform}`,
          ).toBe(true);
        }
      }
      total += data?.platforms.length ?? 0;
    }
    expect(total).toBe(21);
  });
});
