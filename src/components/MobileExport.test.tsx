/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  AgentBridge,
  MobileClientId,
  MobileClientsQrData,
  MobileExportData,
  MobilePlatform,
} from "../agent/bridge";
import { MockAgentBridge } from "../agent/mockAgent";
import { MobileExport } from "./MobileExport";
import type { MobileNoReadyReason } from "./MobileExport";
import { setLanguage } from "../i18n";

const SINGBOX_URL =
  "https://veyl:secret-token@veyl-api.dessage.org/v1/mobile/profile";
const CLASH_URL = `${SINGBOX_URL}/clash`;
const SS_URL = `${SINGBOX_URL}/ss`;
const SINGBOX_QR = "data:image/svg+xml;base64,PHN2Zy1zaW5nYm94Lz4=";
const CLASH_QR = "data:image/svg+xml;base64,PHN2Zy1jbGFzaC8+";
const SS_QR = "data:image/svg+xml;base64,PHN2Zy1zcy8+";
const SHADOWROCKET_URL = `${SINGBOX_URL}/shadowrocket`;
const SHADOWROCKET_QR = "data:image/svg+xml;base64,PHN2Zy1zci8+";
const CLIENT_QR = "data:image/svg+xml;base64,PHN2Zy1jbGllbnQvPg==";

const CLIENT_PLATFORMS: Record<
  MobileClientId,
  Array<{ platform: MobilePlatform; url: string }>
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

const CMFA_ANDROID = CLIENT_PLATFORMS.cmfa[0].url;

const PHONE_PLATFORMS: readonly MobilePlatform[] = ["ios", "android"];

const APP_NAMES = [
  "veyl-cli",
  "Clash Mi",
  "Clash Verge Rev",
  "FlClash",
  "Hiddify",
  "sing-box",
  "Shadowrocket",
  "Clash Meta for Android",
  "我的 App 不在列表里",
];

const OK: MobileExportData = {
  state: "ok",
  node_count: 2,
  created_at: 1,
  site_url: "https://veyl.dessage.org",
  formats: [
    { format: "singbox", url: SINGBOX_URL, qr_data_url: SINGBOX_QR },
    { format: "clash", url: CLASH_URL, qr_data_url: CLASH_QR },
    { format: "ss", url: SS_URL, qr_data_url: SS_QR },
    {
      format: "shadowrocket",
      url: SHADOWROCKET_URL,
      qr_data_url: SHADOWROCKET_QR,
    },
  ],
};

function makeBridge(
  get: () => Promise<MobileExportData>,
  rotate: () => Promise<MobileExportData> = get,
  clients: (
    client: MobileClientId,
  ) => Promise<MobileClientsQrData> = async (client) => ({
    platforms: CLIENT_PLATFORMS[client].map((entry) => ({
      platform: entry.platform,
      url: entry.url,
      qr_data_url: PHONE_PLATFORMS.includes(entry.platform) ? CLIENT_QR : null,
    })),
  }),
) {
  return {
    openExternal: vi.fn(async () => {}),
    mobileExportGet: vi.fn(get),
    mobileExportRotate: vi.fn(rotate),
    mobileClientsQr: vi.fn(clients),
    pickProfileSavePath: vi.fn(async () => "/tmp/veyl-profile.json"),
    mobileExportSaveFile: vi.fn(async (path: string) => ({
      state: "saved" as const,
      path,
      node_count: 2,
    })),
  } as unknown as AgentBridge & {
    openExternal: ReturnType<typeof vi.fn>;
    mobileExportGet: ReturnType<typeof vi.fn>;
    mobileExportRotate: ReturnType<typeof vi.fn>;
    mobileClientsQr: ReturnType<typeof vi.fn>;
    pickProfileSavePath: ReturnType<typeof vi.fn>;
    mobileExportSaveFile: ReturnType<typeof vi.fn>;
  };
}

function setup(
  bridge: AgentBridge,
  props: { noReadyReason?: MobileNoReadyReason; onNewNode?: () => void } = {},
) {
  const onLogin = vi.fn();
  const onGoServers = vi.fn();
  const onAskAi = vi.fn();
  const view = render(
    <MobileExport
      bridge={bridge}
      onLogin={onLogin}
      onGoServers={onGoServers}
      noReadyReason={props.noReadyReason}
      onNewNode={props.onNewNode}
      onAskAi={onAskAi}
    />,
  );
  const page = screen.getByRole("main", { name: "在其它设备上使用" });
  return { page, onLogin, onGoServers, onAskAi, unmount: view.unmount };
}

function row(page: HTMLElement, name: string) {
  return within(page).getByRole("tab", {
    name: new RegExp(`^${name}`),
  });
}

/** 下载入口平时收着，点一下才出平台码卡片；要断言码或下载链接先调它。 */
function openDownload(page: HTMLElement) {
  fireEvent.click(
    within(page).getByRole("button", { name: "还没有 App？先下载" }),
  );
  return page.querySelector(".mobile-export__download-card") as HTMLElement;
}

/** 渲染结果里所有用户能读到的文字：可见文本 + alt / title / aria-label。 */
function readableText(root: HTMLElement): string {
  const parts: string[] = [root.textContent ?? ""];
  root.querySelectorAll("*").forEach((el) => {
    for (const attr of ["alt", "title", "aria-label"]) {
      const value = el.getAttribute(attr);
      if (value) parts.push(value);
    }
  });
  // App 自己的产品名允许出现；去掉它再查「Clash」这一格式词。
  return parts.join("\n").replaceAll("Clash Meta for Android", "");
}

afterEach(() => {
  cleanup();
  setLanguage("zh");
  vi.restoreAllMocks();
});

describe("MobileExport：英文界面", () => {
  it("标题与入口取 en 字典", async () => {
    setLanguage("en");
    render(
      <MobileExport
        bridge={makeBridge(async () => OK)}
        onLogin={vi.fn()}
        onGoServers={vi.fn()}
        onAskAi={vi.fn()}
      />,
    );
    expect(
      await screen.findByRole("main", { name: "Use on other devices" }),
    ).toBeTruthy();
    expect(screen.getByText("Use on other devices")).toBeTruthy();
  });

  it("veyl-cli 官网下载入口指向 /en/#download", async () => {
    setLanguage("en");
    render(
      <MobileExport
        bridge={makeBridge(async () => OK)}
        onLogin={vi.fn()}
        onGoServers={vi.fn()}
        onAskAi={vi.fn()}
      />,
    );
    const page = await screen.findByRole("main", {
      name: "Use on other devices",
    });
    fireEvent.click(within(page).getByRole("tab", { name: /^veyl-cli/ }));
    const download = await within(page).findByRole("link", {
      name: /Download it/,
    });
    expect(download.getAttribute("href")).toBe(
      "https://veyl.dessage.org/en/#download",
    );
  });
});

describe("在其它设备上使用：按设备或 App 分类", () => {
  it("默认选中 veyl-cli：九行顺序、引导句与归属句", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    expect(
      within(page).getByText(
        "把你买来的节点装到手机或另一台电脑。按提示扫码、复制链接或导出文件。",
      ),
    ).toBeTruthy();
    const names = Array.from(
      page.querySelectorAll(".mobile-export__app-name"),
    ).map((node) => node.textContent);
    expect(names).toEqual(APP_NAMES);
    // 页面永不为空：默认选中 veyl-cli（推荐项），右侧已有详情。
    expect(page.querySelectorAll(".mobile-export__panel")).toHaveLength(1);
    expect(row(page, "veyl-cli").getAttribute("aria-selected")).toBe("true");
    expect(
      within(page).getByRole("heading", { name: "veyl-cli" }),
    ).toBeTruthy();
    expect(
      within(page).getByText(
        "列表里的第三方 App 不是我们开发的，Veyl 只提供节点。",
      ),
    ).toBeTruthy();

    await waitFor(() => expect(bridge.mobileExportGet).toHaveBeenCalled());
  });

  it("点行只切换面板：选中态跟手，再点同一行不动", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "Shadowrocket"));
    expect(row(page, "Shadowrocket").getAttribute("aria-selected")).toBe(
      "true",
    );
    expect(row(page, "sing-box").getAttribute("aria-selected")).toBe("false");
    await waitFor(() =>
      expect(
        within(page).getByRole("img", { name: "导入二维码" }).getAttribute(
          "src",
        ),
      ).toBe(SHADOWROCKET_QR),
    );

    fireEvent.click(row(page, "Hiddify"));
    expect(page.querySelectorAll(".mobile-export__panel")).toHaveLength(1);
    expect(row(page, "Shadowrocket").getAttribute("aria-selected")).toBe(
      "false",
    );
    await waitFor(() =>
      expect(
        within(page).getByRole("img", { name: "导入二维码" }).getAttribute(
          "src",
        ),
      ).toBe(SINGBOX_QR),
    );

    // 再点已选中的行：仍停在当前行，请求不重发。
    const calls = bridge.mobileExportGet.mock.calls.length;
    fireEvent.click(row(page, "Hiddify"));
    expect(row(page, "Hiddify").getAttribute("aria-selected")).toBe("true");
    expect(bridge.mobileExportGet).toHaveBeenCalledTimes(calls);
  });

  it("方向键在列表内换行，焦点跟着走", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    const list = within(page).getByRole("tablist", { name: "客户端列表" });

    fireEvent.keyDown(list, { key: "ArrowDown" });
    expect(row(page, "Clash Mi").getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(row(page, "Clash Mi"));

    fireEvent.keyDown(list, { key: "End" });
    expect(row(page, "我的 App 不在列表里").getAttribute("aria-selected")).toBe(
      "true",
    );

    fireEvent.keyDown(list, { key: "Home" });
    expect(row(page, "veyl-cli").getAttribute("aria-selected")).toBe("true");

    // 第一行再按 ↑ 循环到最后一行；最后一行再按 ↓ 循环回第一行。
    fireEvent.keyDown(list, { key: "ArrowUp" });
    expect(row(page, "我的 App 不在列表里").getAttribute("aria-selected")).toBe(
      "true",
    );
    fireEvent.keyDown(list, { key: "ArrowDown" });
    expect(row(page, "veyl-cli").getAttribute("aria-selected")).toBe("true");
  });

  it("左右方向键不换行：列表始终竖排，选中与焦点都不动", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    const list = within(page).getByRole("tablist", { name: "客户端列表" });
    expect(within(page).getAllByRole("tab")).toHaveLength(9);

    const selected = row(page, "veyl-cli");
    selected.focus();
    // 返回 true：没被 preventDefault，按键不被吞掉。
    expect(fireEvent.keyDown(list, { key: "ArrowRight" })).toBe(true);
    expect(row(page, "veyl-cli").getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(selected);

    expect(fireEvent.keyDown(list, { key: "ArrowLeft" })).toBe(true);
    expect(row(page, "veyl-cli").getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(selected);
  });

  it("Shadowrocket 用带规则的专用配置：二维码与复制目标都是它", async () => {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: vi.fn(async () => {}) },
    });
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "Shadowrocket"));
    await waitFor(() =>
      expect(
        within(page).getByRole("img", { name: "导入二维码" }).getAttribute(
          "src",
        ),
      ).toBe(SHADOWROCKET_QR),
    );

    fireEvent.click(within(page).getByRole("button", { name: "复制链接" }));
    expect(navigator.clipboard.writeText).toHaveBeenCalledWith(
      SHADOWROCKET_URL,
    );
  });

  it("veyl-cli：只有复制链接与官网下载入口，没有二维码与下载步骤", async () => {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: vi.fn(async () => {}) },
    });
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "veyl-cli"));
    // 这一步不再有标题，说明句自己交代怎么用；说明句只在 ok 状态渲染，等加载完成。
    expect(
      await within(page).findByText("把链接粘贴到 veyl-cli 即可导入。"),
    ).toBeTruthy();
    expect(
      within(page).queryByRole("img", { name: "导入二维码" }),
    ).toBeNull();
    expect(page.querySelector(".mobile-export__platform")).toBeNull();

    // 官方下载只在官网站点维护：应用只给一个指向下载区的入口，不分平台与版本。
    const download = await within(page).findByRole("link", {
      name: /去官网下载/,
    });
    expect(download.getAttribute("href")).toBe(
      "https://veyl.dessage.org/#download",
    );
    // 下载入口是标题行右侧的从属项，不占动作行。
    expect(download.closest(".mobile-export__app-head")).not.toBeNull();
    fireEvent.click(download);
    expect(bridge.openExternal).toHaveBeenCalledWith(
      "https://veyl.dessage.org/#download",
    );

    const copy = await within(page).findByRole("button", {
      name: "复制链接",
    });
    fireEvent.click(copy);
    expect(navigator.clipboard.writeText).toHaveBeenCalledWith(SINGBOX_URL);
    // 两条安全文案合并成一组小字，先链接后文件，排在右列动作行之后。
    const security = page.querySelector(
      ".mobile-export__security",
    ) as HTMLElement;
    expect(
      Array.from(security.querySelectorAll("p")).map((p) => p.textContent),
    ).toEqual([
      "链接相当于密码，别转发。",
      "文件含节点密码，导入后请删除。",
    ]);
    expect(security.closest(".mobile-export__side")).not.toBeNull();
    expect(security.previousElementSibling).toBe(
      security.closest(".mobile-export__side")?.querySelector(
        ".mobile-export__actions",
      ),
    );
  });

  it("site_url 为空（旧二进制 + 前端热更新）时不渲染官网下载入口", async () => {
    const bridge = makeBridge(async () => ({ ...OK, site_url: "" }));
    const { page } = setup(bridge);

    fireEvent.click(row(page, "veyl-cli"));
    await within(page).findByRole("button", { name: "复制链接" });
    expect(
      within(page).queryByRole("link", { name: /去官网下载/ }),
    ).toBeNull();
  });

  it("veyl-cli 导出配置文件：选路径、写入并提示成功", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "veyl-cli"));
    const exportButton = await within(page).findByRole("button", {
      name: "导出配置文件",
    });
    fireEvent.click(exportButton);

    expect(bridge.pickProfileSavePath).toHaveBeenCalled();
    await within(page).findByText("已保存配置文件。");
    expect(bridge.mobileExportSaveFile).toHaveBeenCalledWith(
      "/tmp/veyl-profile.json",
    );
  });

  it("veyl-cli 导出取消：不调用保存命令，也不提示成功", async () => {
    const bridge = makeBridge(async () => OK);
    bridge.pickProfileSavePath.mockResolvedValueOnce(null);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "veyl-cli"));
    const exportButton = await within(page).findByRole("button", {
      name: "导出配置文件",
    });
    fireEvent.click(exportButton);

    await waitFor(() => expect(bridge.pickProfileSavePath).toHaveBeenCalled());
    expect(bridge.mobileExportSaveFile).not.toHaveBeenCalled();
    expect(within(page).queryByText("已保存配置文件。")).toBeNull();
  });

  it("veyl-cli 导出失败：原位提示，不假装成功", async () => {
    const bridge = makeBridge(async () => OK);
    bridge.mobileExportSaveFile.mockRejectedValueOnce(new Error("disk full"));
    const { page } = setup(bridge);

    fireEvent.click(row(page, "veyl-cli"));
    const exportButton = await within(page).findByRole("button", {
      name: "导出配置文件",
    });
    fireEvent.click(exportButton);

    await within(page).findByText("没能保存文件，再试一次。");
    expect(within(page).queryByText("已保存配置文件。")).toBeNull();
  });

  it("veyl-cli 导出时登录失效：切回登录态，不冒充写盘失败", async () => {
    const bridge = makeBridge(async () => OK);
    bridge.mobileExportSaveFile.mockResolvedValueOnce({
      state: "login_required",
    });
    const { page } = setup(bridge);

    fireEvent.click(row(page, "veyl-cli"));
    fireEvent.click(
      await within(page).findByRole("button", { name: "导出配置文件" }),
    );

    expect(await within(page).findByText("先登录。")).toBeTruthy();
    expect(within(page).queryByText("没能保存文件，再试一次。")).toBeNull();
  });

  it("veyl-cli 导出时没有就绪服务器：切回无节点说明", async () => {
    const bridge = makeBridge(async () => OK);
    bridge.mobileExportSaveFile.mockResolvedValueOnce({
      state: "no_ready_server",
    });
    const { page } = setup(bridge);

    fireEvent.click(row(page, "veyl-cli"));
    fireEvent.click(
      await within(page).findByRole("button", { name: "导出配置文件" }),
    );

    expect(
      await within(page).findByText("还没有可用的服务器节点"),
    ).toBeTruthy();
  });

  it("veyl-cli 保存对话框打开期间按钮禁用，不能叠开第二个", async () => {
    const bridge = makeBridge(async () => OK);
    let release: (path: string | null) => void = () => {};
    bridge.pickProfileSavePath.mockImplementationOnce(
      () =>
        new Promise<string | null>((resolve) => {
          release = resolve;
        }),
    );
    const { page } = setup(bridge);

    fireEvent.click(row(page, "veyl-cli"));
    fireEvent.click(
      await within(page).findByRole("button", { name: "导出配置文件" }),
    );

    const busy = within(page).getByRole("button", { name: "正在导出…" });
    expect((busy as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(busy);
    expect(bridge.pickProfileSavePath).toHaveBeenCalledTimes(1);
    release(null);
  });

  it("veyl-cli 行在没有导出能力时不出导出按钮", async () => {
    const bridge = makeBridge(async () => OK);
    const raw = bridge as unknown as Record<string, unknown>;
    delete raw.pickProfileSavePath;
    delete raw.mobileExportSaveFile;
    const { page } = setup(bridge);

    fireEvent.click(row(page, "veyl-cli"));
    expect(
      within(page).queryByRole("button", { name: "导出配置文件" }),
    ).toBeNull();
  });

  it("标题行：App 名在左、下载入口在右；手机 / 混合 / 纯桌面三种面板形态", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    // 手机形态：保持「用 X 扫码导入」，有 200 码。
    for (const name of ["sing-box", "Shadowrocket", "Clash Meta for Android"]) {
      fireEvent.click(row(page, name));
      const titles = page.querySelectorAll(".mobile-export__step-title");
      expect(titles).toHaveLength(1);
      expect(titles[0]?.textContent).toContain(`用 ${name} 扫码导入`);
      expect(
        await within(page).findByRole("img", { name: "导入二维码" }),
      ).toBeTruthy();
    }

    // 混合形态：中性标题 + 电脑/手机说明 + 200 码。
    for (const name of ["Clash Mi", "FlClash", "Hiddify"]) {
      fireEvent.click(row(page, name));
      const titles = page.querySelectorAll(".mobile-export__step-title");
      expect(titles).toHaveLength(1);
      expect(titles[0]?.textContent).toBe(`用 ${name} 导入`);
      expect(
        within(page).getByText(
          `手机上用 ${name} 扫码；另一台电脑上，在 ${name} 里粘贴这条链接。`,
        ),
      ).toBeTruthy();
      const img = await within(page).findByRole("img", {
        name: "导入二维码",
      });
      expect(img.getAttribute("width")).toBe("200");
    }

    // 纯桌面形态：没有二维码，标题与说明都指向粘贴链接。
    fireEvent.click(row(page, "Clash Verge Rev"));
    const titles = page.querySelectorAll(".mobile-export__step-title");
    expect(titles).toHaveLength(1);
    expect(titles[0]?.textContent).toBe("在 Clash Verge Rev 里粘贴链接");
    expect(
      within(page).getByText(
        "在另一台电脑上打开 Clash Verge Rev，到「配置」或「订阅」里粘贴这条链接。",
      ),
    ).toBeTruthy();
    expect(
      within(page).queryByRole("img", { name: "导入二维码" }),
    ).toBeNull();
    expect(page.querySelector(".mobile-export__qr")).toBeNull();
    expect(
      within(page).getByRole("button", { name: "复制链接" }),
    ).toBeTruthy();
    expect(
      within(page).getByRole("button", { name: "重新生成" }),
    ).toBeTruthy();
  });

  it("九行 meta、可访问名与推荐徽标：不覆盖 aria-label", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    const metas = Array.from(
      page.querySelectorAll(".mobile-export__app-meta"),
    ).map((node) => node.textContent);
    expect(metas).toEqual([
      "Windows / macOS",
      "电脑 + 手机",
      "Windows / macOS / Linux",
      "电脑 + 手机",
      "电脑 + 手机",
      "iPhone（需大陆以外 Apple 账号）/ Android",
      "iOS",
      "仅 Android",
    ]);
    for (const name of APP_NAMES.filter((item) => item !== "我的 App 不在列表里")) {
      const tab = row(page, name);
      expect(tab.getAttribute("aria-label")).toBeNull();
    }
    expect(row(page, "Clash Mi").textContent).toContain("电脑 + 手机");
    expect(row(page, "Clash Verge Rev").textContent).toContain(
      "Windows / macOS / Linux",
    );
    // 只有 veyl-cli 带推荐徽标。
    expect(page.querySelectorAll(".mobile-export__badge")).toHaveLength(1);
    expect(row(page, "veyl-cli").textContent).toContain("推荐");
  });

  it("导入块：200 导入码 + 复制 / 重新生成，安全句在码正下方", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "sing-box"));
    const img = await within(page).findByRole("img", {
      name: "导入二维码",
    });
    expect(img.getAttribute("alt")).toBe("导入二维码");
    expect(img.getAttribute("width")).toBe("200");
    expect(img.getAttribute("height")).toBe("200");
    expect(
      within(page).getByRole("button", { name: "复制链接" }),
    ).toBeTruthy();
    expect(
      within(page).getByRole("button", { name: "重新生成" }),
    ).toBeTruthy();
    // 复制链接是这一页唯一的主按钮：底色沿用 btn--primary（导出页开着时左栏 CTA 已隐藏）。
    expect(
      within(page).getByRole("button", { name: "复制链接" }).className,
    ).toContain("btn--primary");

    const step = img.closest(".mobile-export__step") as HTMLElement;
    const security = step.querySelector(".mobile-export__security");
    expect(security?.textContent).toBe("链接相当于密码，别转发。");
    // 安全段在右列里面，紧排在动作行（sing-box 中间隔着桌面版说明）之后。
    const side = step.querySelector(".mobile-export__side");
    expect(side?.contains(security as Node)).toBe(true);
    const desktopNote = step.querySelector(".mobile-export__desktop-note");
    expect(desktopNote?.previousElementSibling).toBe(
      side?.querySelector(".mobile-export__actions"),
    );
    expect(security?.previousElementSibling).toBe(desktopNote);
  });

  it("下载卡每个平台一个码：iPhone 与 Android 各一张，各自带链接", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "sing-box"));
    await within(page).findByRole("img", { name: "导入二维码" });
    const card = openDownload(page);

    await waitFor(() =>
      expect(card.querySelectorAll(".mobile-export__platform")).toHaveLength(2),
    );
    expect(
      within(card).getByRole("link", { name: /iPhone/ }).getAttribute("href"),
    ).toBe(CLIENT_PLATFORMS.singbox[0].url);
    expect(
      within(card).getByRole("link", { name: /Android/ }).getAttribute("href"),
    ).toBe(CLIENT_PLATFORMS.singbox[1].url);
    // 每张卡里只有一个码，且都是下载码，不是导入码。
    expect(card.querySelectorAll(".mobile-export__download-qr")).toHaveLength(2);
  });

  it("只有一个平台的客户端只出一张码", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "Shadowrocket"));
    await within(page).findByRole("img", { name: "导入二维码" });
    const card = openDownload(page);
    await waitFor(() =>
      expect(card.querySelectorAll(".mobile-export__platform")).toHaveLength(1),
    );
    expect(within(card).getByRole("link", { name: /iPhone/ })).toBeTruthy();
    expect(within(card).queryByRole("link", { name: /Android/ })).toBeNull();
  });

  it("下载码 120、白卡同尺寸：码本身可扫，卡只留静区", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "Clash Meta for Android"));
    await within(page).findByRole("img", { name: "导入二维码" });
    const card = openDownload(page);
    await waitFor(() =>
      expect(
        card
          .querySelector<HTMLImageElement>(".mobile-export__download-qr-img")
          ?.getAttribute("src"),
      ).toBe(CLIENT_QR),
    );
    const img = card.querySelector<HTMLImageElement>(
      ".mobile-export__download-qr-img",
    );
    expect(img?.getAttribute("alt")).toBe("");
    expect(img?.getAttribute("aria-hidden")).toBe("true");
    expect(img?.getAttribute("width")).toBe("120");
    expect(img?.getAttribute("height")).toBe("120");
    expect(card.querySelector(".mobile-export__download-qr")).toBeTruthy();

    const link = within(card).getByRole("link", { name: /Android/ });
    await waitFor(() =>
      expect(link.getAttribute("href")).toBe(CMFA_ANDROID),
    );
    fireEvent.click(link);
    expect(bridge.openExternal).toHaveBeenCalledWith(CMFA_ANDROID);
  });

  it("下载卡：悬停打开，移开 150ms 后才收起", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    fireEvent.click(row(page, "sing-box"));
    await within(page).findByRole("img", { name: "导入二维码" });

    const wrap = page.querySelector(".mobile-export__download") as HTMLElement;
    const trigger = within(page).getByRole("button", {
      name: "还没有 App？先下载",
    });
    expect(page.querySelector(".mobile-export__download-card")).toBeNull();
    expect(trigger.hasAttribute("aria-controls")).toBe(false);
    vi.useFakeTimers();
    try {
      // React 的 onMouseEnter/Leave 由 mouseover/mouseout 合成，所以这里发的是这两个。
      fireEvent.mouseOver(wrap);
      const card = page.querySelector(
        ".mobile-export__download-card",
      ) as HTMLElement;
      expect(card).toBeTruthy();
      expect(trigger.getAttribute("aria-controls")).toBe(card.id);
      expect(document.getElementById(card.id)).toBe(card);
      fireEvent.mouseOut(wrap);
      await act(async () => {
        vi.advanceTimersByTime(149);
      });
      expect(page.querySelector(".mobile-export__download-card")).toBeTruthy();
      await act(async () => {
        vi.advanceTimersByTime(1);
      });
      expect(page.querySelector(".mobile-export__download-card")).toBeNull();
      expect(trigger.hasAttribute("aria-controls")).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("下载卡：悬停移出后移进卡片，超过 150ms 仍保持打开且链接可点", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    fireEvent.click(row(page, "Clash Verge Rev"));
    await within(page).findByRole("button", { name: "复制链接" });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    const wrap = page.querySelector(".mobile-export__download") as HTMLElement;
    vi.useFakeTimers();
    try {
      fireEvent.mouseOver(wrap);
      // 经过触发项与卡片之间的 8px 空隙：先 mouseOut wrapper，再进入卡片内链接。
      fireEvent.mouseOut(wrap);
      const card = page.querySelector(
        ".mobile-export__download-card",
      ) as HTMLElement;
      expect(card).toBeTruthy();
      const link = within(card).getByRole("link", { name: /Windows/ });
      fireEvent.mouseOver(link);
      await act(async () => {
        vi.advanceTimersByTime(200);
      });
      expect(card.isConnected).toBe(true);
      expect(page.querySelector(".mobile-export__download-card")).toBe(card);
      fireEvent.click(link);
      expect(bridge.openExternal).toHaveBeenCalledWith(
        "https://github.com/clash-verge-rev/clash-verge-rev/releases/latest",
      );
    } finally {
      vi.useRealTimers();
    }
  });

  it("下载卡：卸载时清掉悬停关闭定时器", async () => {
    const bridge = makeBridge(async () => OK);
    const { page, unmount } = setup(bridge);
    fireEvent.click(row(page, "sing-box"));
    await within(page).findByRole("img", { name: "导入二维码" });

    const wrap = page.querySelector(".mobile-export__download") as HTMLElement;
    vi.useFakeTimers();
    try {
      fireEvent.mouseOver(wrap);
      fireEvent.mouseOut(wrap);
      const clearSpy = vi.spyOn(window, "clearTimeout");
      unmount();
      expect(clearSpy).toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("下载卡：点击钉住后移开不关；点卡片外或 Esc 关闭，页面不离开", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    fireEvent.click(row(page, "sing-box"));
    await within(page).findByRole("img", { name: "导入二维码" });

    const wrap = page.querySelector(".mobile-export__download") as HTMLElement;
    const trigger = within(page).getByRole("button", {
      name: "还没有 App？先下载",
    });
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(trigger.hasAttribute("aria-controls")).toBe(false);

    fireEvent.click(trigger);
    expect(trigger.getAttribute("aria-expanded")).toBe("true");
    const pinnedCard = page.querySelector(
      ".mobile-export__download-card",
    ) as HTMLElement;
    expect(pinnedCard.id).toBe("mobile-export-download-card");
    expect(trigger.getAttribute("aria-controls")).toBe(pinnedCard.id);
    expect(document.getElementById(pinnedCard.id)).toBe(pinnedCard);
    fireEvent.mouseOut(wrap);
    // 点击是钉住：鼠标移开仍然开着。
    expect(page.querySelector(".mobile-export__download-card")).toBeTruthy();

    // 点卡片与触发项之外收起。
    fireEvent.pointerDown(
      page.querySelector(".mobile-export__attribution") as HTMLElement,
    );
    expect(page.querySelector(".mobile-export__download-card")).toBeNull();
    expect(trigger.hasAttribute("aria-controls")).toBe(false);

    // Esc 只收卡片，页面不离开。
    fireEvent.click(trigger);
    expect(page.querySelector(".mobile-export__download-card")).toBeTruthy();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(page.querySelector(".mobile-export__download-card")).toBeNull();
    expect(trigger.hasAttribute("aria-controls")).toBe(false);
    expect(page.isConnected).toBe(true);
  });

  it("下载卡关闭：Esc 把焦点还给触发按钮，点外部仅在焦点原在卡内时归还", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    fireEvent.click(row(page, "sing-box"));
    await within(page).findByRole("img", { name: "导入二维码" });
    const trigger = within(page).getByRole("button", {
      name: "还没有 App？先下载",
    });
    const title = page.querySelector<HTMLElement>(
      ".mobile-export__title",
    ) as HTMLElement;

    fireEvent.click(trigger);
    let card = page.querySelector(
      ".mobile-export__download-card",
    ) as HTMLElement;
    within(card).getByRole("link", { name: /iPhone/ }).focus();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(page.querySelector(".mobile-export__download-card")).toBeNull();
    expect(document.activeElement).toBe(trigger);

    // 点外部收起时，焦点原本在卡内：归还给触发按钮。
    fireEvent.click(trigger);
    card = page.querySelector(
      ".mobile-export__download-card",
    ) as HTMLElement;
    within(card).getByRole("link", { name: /iPhone/ }).focus();
    fireEvent.pointerDown(
      page.querySelector(".mobile-export__attribution") as HTMLElement,
    );
    expect(page.querySelector(".mobile-export__download-card")).toBeNull();
    expect(document.activeElement).toBe(trigger);

    // 焦点原本不在下载容器内：收起卡片不抢用户新点击控件的焦点。
    title.focus();
    fireEvent.click(trigger);
    expect(page.querySelector(".mobile-export__download-card")).toBeTruthy();
    expect(document.activeElement).toBe(title);
    fireEvent.pointerDown(
      page.querySelector(".mobile-export__attribution") as HTMLElement,
    );
    expect(page.querySelector(".mobile-export__download-card")).toBeNull();
    expect(document.activeElement).toBe(title);
  });

  it("页头：没有返回按钮，只有问 AI；归属句在内容末尾", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    await waitFor(() =>
      expect(page.querySelector(".mobile-export__panel")).not.toBeNull(),
    );

    const topbar = page.querySelector<HTMLElement>(".mobile-export__topbar");
    expect(topbar).toBeTruthy();
    const topbarButtons = within(topbar as HTMLElement).getAllByRole("button");
    expect(topbarButtons).toHaveLength(1);
    expect(topbarButtons[0]?.textContent).toBe("不会操作？问 AI");
    expect(
      within(topbar as HTMLElement).queryByRole("button", {
        name: "返回我的服务器",
      }),
    ).toBeNull();
    expect(page.querySelector(".mobile-export__back")).toBeNull();

    const inner = page.querySelector<HTMLElement>(".mobile-export__inner");
    expect(page.firstElementChild).toBe(inner);
    // 卡片外只剩问 AI 那一行：导航在卡片上方，标题到归属句都在卡片里。
    const surface = inner?.querySelector<HTMLElement>(".mobile-export__surface");
    expect(inner?.firstElementChild).toBe(topbar);
    expect(inner?.lastElementChild).toBe(surface);
    const attribution = surface?.querySelector<HTMLElement>(
      ".mobile-export__attribution",
    );
    expect(attribution?.textContent).toContain(
      "列表里的第三方 App 不是我们开发的，Veyl 只提供节点。",
    );
    expect(surface?.lastElementChild).toBe(attribution);
  });

  it("veyl-cli 带推荐标签：纯文本、只有一行、不可聚焦", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    const badges = page.querySelectorAll(".mobile-export__badge");
    expect(badges).toHaveLength(1);
    expect(row(page, "veyl-cli").contains(badges[0] as Node)).toBe(true);
    const badge = badges[0] as HTMLElement;
    expect(badge.tagName).toBe("SPAN");
    expect(badge.getAttribute("role")).toBeNull();
    expect(badge.getAttribute("tabindex")).toBeNull();
    const focusables = Array.from(
      page.querySelectorAll<HTMLElement>('a[href], button:not([disabled])'),
    );
    expect(focusables).not.toContain(badge);
  });

  it("兜底行：双复制按钮（主 / 次）+ 重新生成，无码无下载入口", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "我的 App 不在列表里"));
    const panel = page.querySelector<HTMLElement>(
      ".mobile-export__panel",
    ) as HTMLElement;
    expect(panel.textContent).toContain("在你的 App 里粘贴链接");
    // 兜底项没有 trailing：标题行只有 h2，标题不会被推到右端。
    const head = panel.querySelector(".mobile-export__app-head");
    expect(head?.children).toHaveLength(1);
    expect(head?.firstElementChild?.tagName).toBe("H2");

    // 说明与按钮都在节点读出来之后：和其余几行同一个加载节奏。
    const singboxCopy = await within(panel).findByRole("button", {
      name: "复制 sing-box 链接",
    });
    const clashCopy = within(panel).getByRole("button", {
      name: "复制 Clash / Mihomo 链接",
    });
    const rotate = within(panel).getByRole("button", { name: "重新生成" });
    expect(panel.textContent).toContain(
      "节点是同一份，换 App 或设备不会丢。支持 sing-box 的 App 复制第一条链接，Clash / Mihomo 系的 App 复制第二条；读不了就从上面挑一个。",
    );
    expect(singboxCopy.className).toContain("btn--primary");
    expect(clashCopy.className).toContain("btn--ghost");

    // DOM 顺序：复制 sing-box 链接 → 复制 Clash / Mihomo 链接 → 重新生成。
    const order = Array.from(
      panel.querySelectorAll<HTMLElement>("button:not([disabled])"),
    );
    expect(order.indexOf(singboxCopy)).toBeLessThan(order.indexOf(clashCopy));
    expect(order.indexOf(clashCopy)).toBeLessThan(order.indexOf(rotate));

    // 两个按钮各自独立的复制反馈：点一个不清另一个。
    fireEvent.click(singboxCopy);
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(SINGBOX_URL));
    expect(await within(panel).findByRole("button", { name: "已复制" })).toBe(
      singboxCopy,
    );
    expect(
      within(panel).getByRole("button", { name: "复制 Clash / Mihomo 链接" }),
    ).toBe(clashCopy);

    fireEvent.click(clashCopy);
    await waitFor(() =>
      expect(writeText).toHaveBeenLastCalledWith(CLASH_URL),
    );
    expect(
      await within(panel).findAllByRole("button", { name: "已复制" }),
    ).toHaveLength(2);

    // 切行再切回：两个按钮的状态都清空。
    fireEvent.click(row(page, "veyl-cli"));
    fireEvent.click(row(page, "我的 App 不在列表里"));
    expect(
      await within(page).findByRole("button", { name: "复制 sing-box 链接" }),
    ).toBeTruthy();
    expect(
      within(page).getByRole("button", { name: "复制 Clash / Mihomo 链接" }),
    ).toBeTruthy();

    // 点重新生成（打开确认前）也清空复制反馈；只有一个确认浮层。
    fireEvent.click(
      within(page).getByRole("button", { name: "复制 sing-box 链接" }),
    );
    await within(page).findByRole("button", { name: "已复制" });
    fireEvent.click(
      within(page).getByRole("button", { name: "重新生成" }),
    );
    expect(
      within(page).getByRole("button", { name: "复制 sing-box 链接" }),
    ).toBeTruthy();
    expect(
      within(page).getAllByRole("button", { name: "重新生成" }),
    ).toHaveLength(1); // 确认浮层打开时图标按钮让位

    // 兜底行没有码、没有下载入口。
    expect(within(panel).queryByRole("img")).toBeNull();
    expect(panel.querySelector(".mobile-export__platform")).toBeNull();
    expect(bridge.mobileClientsQr).toHaveBeenCalledTimes(0);
  });

  it("兜底行：成功 1500ms / 失败 2000ms 只清自己；卸载清定时器", async () => {
    const writeText = vi
      .fn()
      .mockResolvedValueOnce(undefined)
      .mockRejectedValueOnce(new Error("denied"));
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    try {
      const bridge = makeBridge(async () => OK);
      const { page, unmount } = setup(bridge);
      fireEvent.click(row(page, "我的 App 不在列表里"));
      const primary = await within(page).findByRole("button", {
        name: "复制 sing-box 链接",
      });
      const ghost = within(page).getByRole("button", {
        name: "复制 Clash / Mihomo 链接",
      });
      vi.useFakeTimers();

      fireEvent.click(primary);
      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(
        within(page).getByRole("button", { name: "已复制" }),
      ).toBe(primary);

      // 1000ms 后点第二个（失败），再走 600ms：primary 到 1500ms 先复原，
      // ghost 的失败态（2000ms）还在。
      await act(async () => {
        vi.advanceTimersByTime(1000);
      });
      fireEvent.click(ghost);
      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(
        within(page).getByRole("button", { name: "复制失败" }),
      ).toBe(ghost);
      await act(async () => {
        vi.advanceTimersByTime(600);
      });
      expect(
        within(page).getByRole("button", { name: "复制 sing-box 链接" }),
      ).toBe(primary);
      expect(
        within(page).getByRole("button", { name: "复制失败" }),
      ).toBe(ghost);

      // 再走 1400ms（到 t=3000ms）：ghost 的失败态在 2000ms 后自己复原。
      await act(async () => {
        vi.advanceTimersByTime(1400);
      });
      expect(
        within(page).getByRole("button", { name: "复制 Clash / Mihomo 链接" }),
      ).toBe(ghost);

      // 卸载时清理还在跑的定时器（再点一次，立刻卸载）。
      fireEvent.click(ghost);
      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
      });
      const clearSpy = vi.spyOn(window, "clearTimeout");
      unmount();
      expect(clearSpy).toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("兜底行：切行 / 打开重新生成确认清掉复制反馈定时器", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    const other = row(page, "我的 App 不在列表里");
    fireEvent.click(other);
    const primary = await within(page).findByRole("button", {
      name: "复制 sing-box 链接",
    });
    vi.useFakeTimers();
    try {
      fireEvent.click(primary);
      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(
        within(page).getByRole("button", { name: "已复制" }),
      ).toBe(primary);
      const clearSpy = vi.spyOn(window, "clearTimeout");
      fireEvent.click(row(page, "veyl-cli"));
      expect(clearSpy).toHaveBeenCalled();

      clearSpy.mockClear();
      fireEvent.click(other);
      const again = within(page).getByRole("button", {
        name: "复制 sing-box 链接",
      });
      fireEvent.click(again);
      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(
        within(page).getByRole("button", { name: "已复制" }),
      ).toBe(again);
      fireEvent.click(
        within(page).getByRole("button", { name: "重新生成" }),
      );
      expect(clearSpy).toHaveBeenCalled();
      expect(
        within(page).getByRole("button", { name: "复制 sing-box 链接" }),
      ).toBe(again);
    } finally {
      vi.useRealTimers();
    }
  });

  it("兜底行：在途复制在切行或打开重新生成确认后作废", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    const other = row(page, "我的 App 不在列表里");
    fireEvent.click(other);
    const primary = await within(page).findByRole("button", {
      name: "复制 sing-box 链接",
    });

    let resolveCopy!: () => void;
    writeText.mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          resolveCopy = resolve;
        }),
    );
    fireEvent.click(primary);
    const timeoutSpy = vi.spyOn(window, "setTimeout");
    fireEvent.click(row(page, "veyl-cli"));
    resolveCopy();
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(
      timeoutSpy.mock.calls.filter(
        ([, delay]) => delay === 1500 || delay === 2000,
      ),
    ).toHaveLength(0);
    timeoutSpy.mockRestore();

    fireEvent.click(other);
    const again = within(page).getByRole("button", {
      name: "复制 sing-box 链接",
    });
    let resolveSecond!: () => void;
    writeText.mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          resolveSecond = resolve;
        }),
    );
    fireEvent.click(again);
    fireEvent.click(within(page).getByRole("button", { name: "重新生成" }));
    resolveSecond();
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(
      within(page).getByRole("button", { name: "复制 sing-box 链接" }),
    ).toBe(again);
    expect(within(page).queryByRole("button", { name: "已复制" })).toBeNull();
  });

  it("兜底行：重新生成后两条链接都换成新值", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const newSingbox = `${SINGBOX_URL}?v=2`;
    const newClash = `${CLASH_URL}?v=2`;
    const rotated: MobileExportData = {
      ...OK,
      formats: OK.formats.map((entry) =>
        entry.format === "singbox"
          ? { ...entry, url: newSingbox }
          : entry.format === "clash"
            ? { ...entry, url: newClash }
            : entry,
      ),
    };
    const bridge = makeBridge(async () => OK, async () => rotated);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "我的 App 不在列表里"));
    await within(page).findByRole("button", { name: "复制 sing-box 链接" });
    fireEvent.click(within(page).getByRole("button", { name: "重新生成" }));
    fireEvent.click(within(page).getByRole("button", { name: "重新生成" }));

    expect(
      await within(page).findByText(
        "已重新生成；所有设备上的旧配置下次更新时失效。",
      ),
    ).toBeTruthy();
    fireEvent.click(
      within(page).getByRole("button", { name: "复制 sing-box 链接" }),
    );
    await waitFor(() => expect(writeText).toHaveBeenLastCalledWith(newSingbox));
    fireEvent.click(
      within(page).getByRole("button", { name: "复制 Clash / Mihomo 链接" }),
    );
    await waitFor(() => expect(writeText).toHaveBeenLastCalledWith(newClash));
  });

  it("格式词不出现在任何可见文本、alt、title、aria-label 里", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    const allowed = [
      "Clash Meta for Android",
      "Clash Verge Rev",
      "Clash Mi",
      "FlClash",
      "复制 Clash / Mihomo 链接",
      "「配置」或「订阅」",
      "Clash / Mihomo 系的 App",
    ];
    const forbidden = ["格式", "ss://", "YAML"];

    const check = () => {
      let text = readableText(page);
      // 允许产品名与设计稿规定的新按钮文案出现；其余地方不出现实现词与令牌。
      for (const phrase of allowed) text = text.split(phrase).join("");
      for (const word of [...forbidden, "Clash", "Mihomo", "订阅"]) {
        expect(text).not.toContain(word);
      }
      expect(text).not.toContain("secret-token");
      expect(text).not.toContain("https://");
    };

    check();
    for (const name of APP_NAMES) {
      fireEvent.click(row(page, name));
      check();
    }
  });

  it("无浮层时 Esc 不退出页面；就地确认开着时只取消确认", async () => {
    const bridge = makeBridge(async () => OK);
    const { page, onGoServers, onLogin, onAskAi } = setup(bridge);

    fireEvent.click(row(page, "Hiddify"));
    expect(page.querySelectorAll(".mobile-export__panel")).toHaveLength(1);

    fireEvent.keyDown(window, { key: "Escape" });
    expect(page.isConnected).toBe(true);
    expect(screen.getByRole("main", { name: "在其它设备上使用" })).toBe(page);
    expect(onGoServers).not.toHaveBeenCalled();
    expect(onLogin).not.toHaveBeenCalled();
    expect(onAskAi).not.toHaveBeenCalled();

    // 重新生成的就地确认不是一层弹层：Esc 只收确认，页面不离开。
    fireEvent.click(
      await within(page).findByRole("button", { name: "重新生成" }),
    );
    expect(
      within(page).getByRole("button", { name: "取消" }),
    ).toBeTruthy();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(within(page).queryByRole("button", { name: "取消" })).toBeNull();
    expect(page.isConnected).toBe(true);
    expect(onGoServers).not.toHaveBeenCalled();
  });

  it("焦点在页面外（右栏 / 弹层）或无浮层时 Esc 都不退出", async () => {
    const bridge = makeBridge(async () => OK);
    const { page, onGoServers, onLogin, onAskAi } = setup(bridge);
    await waitFor(() =>
      expect(page.querySelector(".mobile-export__panel")).not.toBeNull(),
    );

    // 右栏输入框：没挂浮层，Esc 不做事。
    const composer = document.createElement("textarea");
    document.body.appendChild(composer);
    composer.focus();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(page.isConnected).toBe(true);

    // 弹层打开、焦点落在 body：同样不处理，避免一次关两层。
    const layer = document.createElement("div");
    layer.setAttribute("role", "dialog");
    document.body.appendChild(layer);
    (document.activeElement as HTMLElement | null)?.blur();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(page.isConnected).toBe(true);

    layer.remove();
    composer.remove();
    // 焦点回到页面里：没有浮层时 Esc 仍不退出。
    page.querySelector<HTMLElement>(".mobile-export__title")?.focus();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(page.isConnected).toBe(true);
    expect(screen.getByRole("main", { name: "在其它设备上使用" })).toBe(page);
    expect(onGoServers).not.toHaveBeenCalled();
    expect(onLogin).not.toHaveBeenCalled();
    expect(onAskAi).not.toHaveBeenCalled();
  });

  it("切换 App 不重发导出数据，切回时不丢已取到的下载码", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    fireEvent.click(row(page, "sing-box"));
    await within(page).findByRole("img", { name: "导入二维码" });
    // 等 sing-box 的下载码真的取到，再切走。
    const card = openDownload(page);
    await waitFor(() =>
      expect(
        card.querySelectorAll(".mobile-export__download-qr-img"),
      ).toHaveLength(2),
    );
    expect(bridge.mobileExportGet).toHaveBeenCalledTimes(1);

    fireEvent.click(row(page, "Clash Meta for Android"));
    await within(page).findByRole("img", { name: "导入二维码" });
    // 换行把上一行的下载卡收起来，不留在版面上。
    expect(page.querySelector(".mobile-export__download-card")).toBeNull();
    fireEvent.click(row(page, "Shadowrocket"));
    await within(page).findByRole("img", { name: "导入二维码" });
    expect(bridge.mobileExportGet).toHaveBeenCalledTimes(1);

    fireEvent.click(row(page, "sing-box"));
    await within(page).findByRole("img", { name: "导入二维码" });
    expect(
      bridge.mobileClientsQr.mock.calls.filter(([id]) => id === "singbox"),
    ).toHaveLength(1);
    expect(bridge.mobileExportGet).toHaveBeenCalledTimes(1);
  });

  it("未登录：行仍可切换，面板给登录入口，下载块照常", async () => {
    const bridge = makeBridge(async () => ({ state: "login_required" }));
    const { page, onLogin } = setup(bridge);

    fireEvent.click(row(page, "sing-box"));
    expect(await within(page).findByText("先登录。")).toBeTruthy();
    expect(
      within(page).getByText("登录后可以把自己的节点导入其它设备。"),
    ).toBeTruthy();
    expect(within(page).queryByRole("img", { name: "导入二维码" })).toBeNull();
    expect(
      within(page).queryByRole("button", { name: /复制/ }),
    ).toBeNull();
    // 没有码就不留码位：整行给登录引导，不空出 200px。
    expect(page.querySelector(".mobile-export__qr")).toBeNull();
    expect(
      page.querySelector(".mobile-export__import--link"),
    ).toBeTruthy();
    // 下载与登录态无关：入口在标题行里，点开就有两个平台的链接。
    const card = openDownload(page);
    expect(within(card).getByRole("link", { name: /iPhone/ })).toBeTruthy();
    expect(within(card).getByRole("link", { name: /Android/ })).toBeTruthy();

    fireEvent.click(within(page).getByRole("button", { name: "登录" }));
    expect(onLogin).toHaveBeenCalled();
  });

  it("没有可用付费服务器：导入块给通用空态与 ghost「新建节点」，下载入口照常", async () => {
    const bridge = makeBridge(async () => ({ state: "no_ready_server" }));
    const { page, onGoServers } = setup(bridge);

    fireEvent.click(row(page, "Hiddify"));
    expect(
      await within(page).findByText("还没有可用的服务器节点"),
    ).toBeTruthy();
    expect(
      within(page).getByText(
        "免费和试用节点不能导出到其它设备。新建一台服务器后，就能用二维码或链接把它装到手机或另一台电脑。",
      ),
    ).toBeTruthy();
    expect(within(page).queryByText(/用 Hiddify/)).toBeNull();
    expect(page.querySelector(".mobile-export__empty")).toBeTruthy();
    expect(page.querySelector(".mobile-export__empty-title")?.textContent).toBe(
      "还没有可用的服务器节点",
    );
    expect(page.querySelector(".mobile-export__step")).toBeNull();
    // 下载与服务器状态无关：入口在标题行里，点开就有链接。
    expect(
      within(page).getByRole("button", { name: "还没有 App？先下载" }),
    ).toBeTruthy();
    const card = openDownload(page);
    expect(within(card).getByRole("link", { name: /iPhone/ })).toBeTruthy();
    // 导入块不出现空码位、骨架、复制或重新生成。
    expect(page.querySelector(".mobile-export__qr")).toBeNull();
    expect(page.querySelector(".mobile-export__qr-skeleton")).toBeNull();
    expect(
      within(page).queryByRole("img", { name: "导入二维码" }),
    ).toBeNull();
    expect(
      within(page).queryByRole("button", { name: /复制/ }),
    ).toBeNull();
    expect(
      within(page).queryByRole("button", { name: "重新生成" }),
    ).toBeNull();

    fireEvent.click(
      within(page).getByRole("button", { name: "新建节点" }),
    );
    expect(onGoServers).toHaveBeenCalled();
  });

  it("空态 none：主按钮「新建节点」走 onNewNode，不走 onGoServers", async () => {
    const bridge = makeBridge(async () => ({ state: "no_ready_server" }));
    const onNewNode = vi.fn();
    const { page, onGoServers } = setup(bridge, {
      noReadyReason: "none",
      onNewNode,
    });

    fireEvent.click(row(page, "Hiddify"));
    expect(
      await within(page).findByText("还没有可用的服务器节点"),
    ).toBeTruthy();
    expect(
      within(page).getByText(
        "新建一台服务器后，就能用二维码或链接把它装到手机或另一台电脑。",
      ),
    ).toBeTruthy();
    const btn = within(page).getByRole("button", { name: "新建节点" });
    expect(btn.className).toContain("btn--primary");
    fireEvent.click(btn);
    expect(onNewNode).toHaveBeenCalledTimes(1);
    expect(onGoServers).not.toHaveBeenCalled();
  });

  it("空态 provisioning：说明正在建机，ghost「查看服务器」回列表，不出现新建节点", async () => {
    const bridge = makeBridge(async () => ({ state: "no_ready_server" }));
    const onNewNode = vi.fn();
    const { page, onGoServers } = setup(bridge, {
      noReadyReason: "provisioning",
      onNewNode,
    });

    fireEvent.click(row(page, "Hiddify"));
    expect(
      await within(page).findByText("服务器正在建机"),
    ).toBeTruthy();
    expect(
      within(page).getByText(
        "建好后这里会给出链接和二维码。可以先去服务器列表看进度。",
      ),
    ).toBeTruthy();
    expect(
      within(page).queryByRole("button", { name: "新建节点" }),
    ).toBeNull();
    const btn = within(page).getByRole("button", { name: "查看服务器" });
    expect(btn.className).toContain("btn--ghost");
    fireEvent.click(btn);
    expect(onGoServers).toHaveBeenCalledTimes(1);
    expect(onNewNode).not.toHaveBeenCalled();
  });

  it("空态缺省按 unavailable：ghost「新建节点」走 onNewNode", async () => {
    const bridge = makeBridge(async () => ({ state: "no_ready_server" }));
    const onNewNode = vi.fn();
    const { page } = setup(bridge, { onNewNode });

    fireEvent.click(row(page, "Hiddify"));
    expect(
      await within(page).findByText("还没有可用的服务器节点"),
    ).toBeTruthy();
    const btn = within(page).getByRole("button", { name: "新建节点" });
    expect(btn.className).toContain("btn--ghost");
    expect(btn.className).not.toContain("btn--primary");
    fireEvent.click(btn);
    expect(onNewNode).toHaveBeenCalledTimes(1);
  });

  it("空态切 tab 仍显示通用空态，不出现 app 专属扫码标题，归属句仍在", async () => {
    const bridge = makeBridge(async () => ({ state: "no_ready_server" }));
    const { page } = setup(bridge);

    fireEvent.click(row(page, "Hiddify"));
    expect(
      await within(page).findByText("还没有可用的服务器节点"),
    ).toBeTruthy();

    fireEvent.click(row(page, "veyl-cli"));
    expect(
      within(page).getByText("还没有可用的服务器节点"),
    ).toBeTruthy();
    expect(within(page).queryByText(/扫码导入/)).toBeNull();
    expect(
      within(page).getByText(
        "列表里的第三方 App 不是我们开发的，Veyl 只提供节点。",
      ),
    ).toBeTruthy();

    fireEvent.click(row(page, "我的 App 不在列表里"));
    expect(
      within(page).getByText("还没有可用的服务器节点"),
    ).toBeTruthy();
    expect(within(page).queryByText(/扫码导入/)).toBeNull();
    expect(within(page).queryByRole("img", { name: "导入二维码" })).toBeNull();
    expect(page.querySelector(".mobile-export__qr")).toBeNull();
  });

  it("该行读取中：160 骨架 + 播报", async () => {
    let resolve!: (value: MobileExportData) => void;
    const bridge = makeBridge(
      () =>
        new Promise<MobileExportData>((done) => {
          resolve = done;
        }),
    );
    const { page } = setup(bridge);

    fireEvent.click(row(page, "sing-box"));
    expect(page.querySelector(".mobile-export__qr")?.getAttribute("aria-busy")).toBe(
      "true",
    );
    expect(within(page).getByText("正在读取节点…")).toBeTruthy();

    resolve(OK);
    expect(
      await within(page).findByRole("img", { name: "导入二维码" }),
    ).toBeTruthy();
  });

  it("某行失败不影响其他行：只该行显示重试", async () => {
    const onlySingbox: MobileExportData = {
      state: "ok",
      node_count: 1,
      created_at: 1,
      site_url: "https://veyl.dessage.org",
      formats: [
        { format: "singbox", url: SINGBOX_URL, qr_data_url: SINGBOX_QR },
      ],
    };
    const bridge = makeBridge(async () => onlySingbox);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "Shadowrocket"));
    expect(
      await within(page).findByText("暂时生成不了。"),
    ).toBeTruthy();
    expect(within(page).getByRole("button", { name: "重试" })).toBeTruthy();
    // 生成不了也不留码位：重试按钮整行铺开。
    expect(page.querySelector(".mobile-export__qr")).toBeNull();
    expect(page.querySelector(".mobile-export__import--link")).toBeTruthy();
    // 下载与生成结果无关：入口在，点开有该平台的链接。
    const card = openDownload(page);
    expect(within(card).getByRole("link", { name: /iPhone/ })).toBeTruthy();

    fireEvent.click(row(page, "Hiddify"));
    expect(
      await within(page).findByRole("img", { name: "导入二维码" }),
    ).toBeTruthy();
  });

  it("全局失败：给重试，再成功就显示二维码", async () => {
    const get = vi
      .fn<() => Promise<MobileExportData>>()
      .mockRejectedValueOnce({ code: "TIMEOUT", message: "超时" })
      .mockResolvedValueOnce(OK);
    const bridge = makeBridge(get);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "sing-box"));
    expect(
      await within(page).findByText("暂时生成不了。"),
    ).toBeTruthy();
    fireEvent.click(within(page).getByRole("button", { name: "重试" }));
    expect(
      await within(page).findByRole("img", { name: "导入二维码" }),
    ).toBeTruthy();
  });

  it("Tab 顺序：问 AI → 列表 → 详情里的下载入口 / 复制 / 重新生成", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    fireEvent.click(row(page, "sing-box"));
    await within(page).findByRole("img", { name: "导入二维码" });
    // 下载链接要等卡片展开才在 DOM 里。
    openDownload(page);

    const focusables = Array.from(
      page.querySelectorAll<HTMLElement>('a[href], button:not([disabled])'),
    );
    expect(focusables[0]?.textContent).toBe("不会操作？问 AI");
    expect(
      focusables.some((node) => node.textContent?.includes("返回我的服务器")),
    ).toBe(false);
    // 列表只有一个可 Tab 进去的位置：选中行。
    expect(row(page, "sing-box").getAttribute("tabindex")).toBe("0");
    expect(row(page, "veyl-cli").getAttribute("tabindex")).toBe("-1");

    const index = (needle: HTMLElement) => focusables.indexOf(needle);
    const trigger = within(page).getByRole("button", {
      name: "还没有 App？先下载",
    });
    const copy = within(page).getByRole("button", { name: "复制链接" });
    const rotate = within(page).getByRole("button", { name: "重新生成" });
    const downloadIos = within(page).getByRole("link", { name: /iPhone/ });
    const downloadAndroid = within(page).getByRole("link", {
      name: /Android/,
    });
    expect(index(row(page, "sing-box"))).toBe(6);
    // 下载入口在标题行里，排在正文的复制 / 重新生成之前。
    expect(index(trigger)).toBe(10);
    expect(index(downloadIos)).toBe(11);
    expect(index(downloadAndroid)).toBe(12);
    expect(index(copy)).toBe(13);
    expect(index(rotate)).toBe(14);
  });

  it("兜底行 Tab 顺序：复制 sing-box 链接 → 复制 Clash / Mihomo 链接 → 重新生成", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    fireEvent.click(row(page, "我的 App 不在列表里"));
    await within(page).findByRole("button", { name: "复制 sing-box 链接" });
    const focusables = Array.from(
      page.querySelectorAll<HTMLElement>('a[href], button:not([disabled])'),
    );
    const primary = within(page).getByRole("button", {
      name: "复制 sing-box 链接",
    });
    const ghost = within(page).getByRole("button", {
      name: "复制 Clash / Mihomo 链接",
    });
    const rotate = within(page).getByRole("button", { name: "重新生成" });
    expect(focusables.indexOf(primary)).toBeLessThan(
      focusables.indexOf(ghost),
    );
    expect(focusables.indexOf(ghost)).toBeLessThan(
      focusables.indexOf(rotate),
    );
  });

  it("页头问 AI：点击交给 App", async () => {
    const bridge = makeBridge(async () => OK);
    const { page, onAskAi } = setup(bridge);
    await waitFor(() => expect(bridge.mobileExportGet).toHaveBeenCalled());

    fireEvent.click(
      within(page).getByRole("button", { name: "不会操作？问 AI" }),
    );
    expect(onAskAi).toHaveBeenCalledTimes(1);
    expect(onAskAi).toHaveBeenCalledWith("ok");
  });

  it("页头问 AI：未登录时带上登录态", async () => {
    const bridge = makeBridge(async () => ({ state: "login_required" }));
    const { page, onAskAi } = setup(bridge);
    fireEvent.click(row(page, "sing-box"));
    await waitFor(() => expect(within(page).getByText("先登录。")).toBeTruthy());

    fireEvent.click(
      within(page).getByRole("button", { name: "不会操作？问 AI" }),
    );
    expect(onAskAi).toHaveBeenCalledWith("login_required");
  });

  it("页头问 AI：没有可导出的服务器时带上该状态", async () => {
    const bridge = makeBridge(async () => ({ state: "no_ready_server" }));
    const { page, onAskAi } = setup(bridge);
    fireEvent.click(row(page, "Hiddify"));
    await waitFor(() =>
      expect(
        within(page).getByText("还没有可用的服务器节点"),
      ).toBeTruthy(),
    );

    fireEvent.click(
      within(page).getByRole("button", { name: "不会操作？问 AI" }),
    );
    expect(onAskAi).toHaveBeenCalledWith("no_ready_server");
  });

  it("页头问 AI：生成失败时带上错误态", async () => {
    const get = vi
      .fn<() => Promise<MobileExportData>>()
      .mockRejectedValue({ code: "TIMEOUT", message: "超时" });
    const bridge = makeBridge(get);
    const { page, onAskAi } = setup(bridge);
    fireEvent.click(row(page, "sing-box"));
    await waitFor(() =>
      expect(within(page).getByText("暂时生成不了。")).toBeTruthy(),
    );

    fireEvent.click(
      within(page).getByRole("button", { name: "不会操作？问 AI" }),
    );
    expect(onAskAi).toHaveBeenCalledWith("error");
  });

  it("复制成功：同一位置变「已复制」", async () => {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: vi.fn(async () => {}) },
    });
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "sing-box"));
    fireEvent.click(
      await within(page).findByRole("button", { name: "复制链接" }),
    );

    expect(await within(page).findByText("已复制")).toBeTruthy();
    expect(navigator.clipboard.writeText).toHaveBeenCalledWith(SINGBOX_URL);
  });

  it("复制失败：原位提示，且不让令牌留在 DOM 里", async () => {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: vi.fn(async () => {
          throw new Error("denied");
        }),
      },
    });
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "sing-box"));
    fireEvent.click(
      await within(page).findByRole("button", { name: "复制链接" }),
    );

    expect(await within(page).findByText("复制失败")).toBeTruthy();
    expect(document.querySelector("textarea")).toBeNull();
    expect(document.body.textContent).not.toContain("secret-token");
  });

  it("单复制：在途结果不落到新行，切行 / 打开重新生成清掉反馈定时器", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    fireEvent.click(row(page, "sing-box"));
    const copy = await within(page).findByRole("button", {
      name: "复制链接",
    });

    let resolveCopy!: () => void;
    writeText.mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          resolveCopy = resolve;
        }),
    );
    fireEvent.click(copy);
    fireEvent.click(row(page, "Shadowrocket"));
    resolveCopy();
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(
      within(page).getByRole("button", { name: "复制链接" }),
    ).toBeTruthy();
    expect(within(page).queryByRole("button", { name: "已复制" })).toBeNull();

    fireEvent.click(within(page).getByRole("button", { name: "复制链接" }));
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(within(page).getByRole("button", { name: "已复制" })).toBeTruthy();
    const clearSpy = vi.spyOn(window, "clearTimeout");
    fireEvent.click(row(page, "sing-box"));
    expect(clearSpy).toHaveBeenCalled();
    clearSpy.mockRestore();

    fireEvent.click(within(page).getByRole("button", { name: "复制链接" }));
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(within(page).getByRole("button", { name: "已复制" })).toBeTruthy();
    const clearRotateSpy = vi.spyOn(window, "clearTimeout");
    fireEvent.click(within(page).getByRole("button", { name: "重新生成" }));
    expect(clearRotateSpy).toHaveBeenCalled();
  });

  it("重新生成：就地确认，初始焦点在取消，Esc 只取消确认", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "sing-box"));
    fireEvent.click(
      await within(page).findByRole("button", { name: "重新生成" }),
    );
    expect(
      within(page).getByText(
        "重新生成后，所有设备上的旧配置下次更新时失效。",
      ),
    ).toBeTruthy();
    const cancel = within(page).getByRole("button", { name: "取消" });
    expect(document.activeElement).toBe(cancel);
    const confirm = within(page).getByRole("button", { name: "重新生成" });
    expect(confirm.className).toContain("btn--danger-ghost");

    fireEvent.keyDown(window, { key: "Escape" });
    expect(within(page).queryByRole("button", { name: "取消" })).toBeNull();
    expect(page.querySelectorAll(".mobile-export__panel")).toHaveLength(1);
    expect(page.isConnected).toBe(true);
    expect(bridge.mobileExportRotate).not.toHaveBeenCalled();
  });

  it("确认重新生成：调用命令并说明作用域是「所有设备」", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "sing-box"));
    fireEvent.click(
      await within(page).findByRole("button", { name: "重新生成" }),
    );
    fireEvent.click(within(page).getByRole("button", { name: "重新生成" }));

    await waitFor(() =>
      expect(bridge.mobileExportRotate).toHaveBeenCalledTimes(1),
    );
    expect(
      await within(page).findByText(
        "已重新生成；所有设备上的旧配置下次更新时失效。",
      ),
    ).toBeTruthy();
  });

  it("确认重新生成时清掉确认浮层期间的单复制状态与定时器", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "sing-box"));
    await within(page).findByRole("button", { name: "复制链接" });
    fireEvent.click(within(page).getByRole("button", { name: "重新生成" }));
    fireEvent.click(within(page).getByRole("button", { name: "复制链接" }));
    await within(page).findByRole("button", { name: "已复制" });

    const clearSpy = vi.spyOn(window, "clearTimeout");
    fireEvent.click(within(page).getByRole("button", { name: "重新生成" }));
    expect(clearSpy).toHaveBeenCalled();
    expect(
      await within(page).findByText(
        "已重新生成；所有设备上的旧配置下次更新时失效。",
      ),
    ).toBeTruthy();
    expect(within(page).getByRole("button", { name: "复制链接" })).toBeTruthy();
    expect(within(page).queryByRole("button", { name: "已复制" })).toBeNull();
  });

  it("重新生成失败：旧码还在，只提示这次没成功", async () => {
    const bridge = makeBridge(async () => OK, async () => {
      throw { code: "TIMEOUT", message: "超时" };
    });
    const { page } = setup(bridge);

    fireEvent.click(row(page, "sing-box"));
    fireEvent.click(
      await within(page).findByRole("button", { name: "重新生成" }),
    );
    fireEvent.click(within(page).getByRole("button", { name: "重新生成" }));

    expect(
      await within(page).findByText("没能重新生成。旧链接还在，稍后再试。"),
    ).toBeTruthy();
    expect(
      within(page).getByRole("img", { name: "导入二维码" }).getAttribute(
        "src",
      ),
    ).toBe(SINGBOX_QR);
  });

  it("客户端兜底 URL 与 bridge 返回一致，防止两边常量漂移", async () => {
    // 载入失败时面板只能用组件里的兜底 URL；它必须与 Host / mock 的固定映射相同。
    const reference = new MockAgentBridge();
    const bridge = makeBridge(
      async () => OK,
      async () => OK,
      async () => {
        throw { code: "TIMEOUT", message: "超时" };
      },
    );
    const { page } = setup(bridge);

    const labelByPlatform: Record<MobilePlatform, RegExp> = {
      windows: /Windows/,
      macos: /macOS/,
      linux: /Linux/,
      ios: /iPhone/,
      android: /Android/,
    };
    for (const [name, id] of [
      ["Clash Mi", "clashmi"],
      ["Clash Verge Rev", "clashverge"],
      ["FlClash", "flclash"],
      ["Hiddify", "hiddify"],
      ["sing-box", "singbox"],
      ["Shadowrocket", "shadowrocket"],
      ["Clash Meta for Android", "cmfa"],
    ] as const) {
      fireEvent.click(row(page, name));
      await within(page).findByRole("button", { name: "复制链接" });
      const card = openDownload(page);
      const expected = await reference.mobileClientsQr?.(id);
      for (const entry of expected?.platforms ?? []) {
        const link = await within(card).findByRole("link", {
          name: labelByPlatform[entry.platform],
        });
        expect(link.getAttribute("href")).toBe(entry.url);
      }
    }
  });
});

describe("桌面版导出：面板形态、下载卡与兜底双链接", () => {
  it("混合行与纯桌面行复制对应格式：Clash 系用 clash，Hiddify 用 singbox", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    for (const [name, qr, url] of [
      ["Clash Mi", CLASH_QR, CLASH_URL],
      ["FlClash", CLASH_QR, CLASH_URL],
      ["Clash Verge Rev", null, CLASH_URL],
      ["Hiddify", SINGBOX_QR, SINGBOX_URL],
    ] as const) {
      fireEvent.click(row(page, name));
      const copy = await within(page).findByRole("button", {
        name: "复制链接",
      });
      if (qr) {
        const img = await within(page).findByRole("img", {
          name: "导入二维码",
        });
        expect(img.getAttribute("src")).toBe(qr);
      } else {
        expect(within(page).queryByRole("img")).toBeNull();
      }
      fireEvent.click(copy);
      await waitFor(() => expect(writeText).toHaveBeenLastCalledWith(url));
    }
  });

  it("混合行 loading：保留 200 骨架与操作标题；纯桌面行 loading 无骨架、无操作标题", async () => {
    let resolve!: (value: MobileExportData) => void;
    const bridge = makeBridge(
      () =>
        new Promise<MobileExportData>((done) => {
          resolve = done;
        }),
    );
    const { page } = setup(bridge);

    fireEvent.click(row(page, "Clash Mi"));
    expect(page.querySelector(".mobile-export__qr-skeleton")).toBeTruthy();
    expect(within(page).getByText("用 Clash Mi 导入")).toBeTruthy();

    fireEvent.click(row(page, "Clash Verge Rev"));
    expect(page.querySelector(".mobile-export__qr-skeleton")).toBeNull();
    expect(page.querySelector(".mobile-export__qr")).toBeNull();
    expect(within(page).getByText("正在读取节点…")).toBeTruthy();
    expect(within(page).queryByText("在 Clash Verge Rev 里粘贴链接")).toBeNull();

    resolve(OK);
    expect(
      await within(page).findByText("在 Clash Verge Rev 里粘贴链接"),
    ).toBeTruthy();
    expect(
      within(page).queryByRole("img", { name: "导入二维码" }),
    ).toBeNull();
  });

  it("纯桌面行未登录 / 缺少 clash 格式：只显示状态文案", async () => {
    const loginBridge = makeBridge(async () => ({ state: "login_required" }));
    const first = setup(loginBridge);
    fireEvent.click(row(first.page, "Clash Verge Rev"));
    expect(await within(first.page).findByText("先登录。")).toBeTruthy();
    expect(first.page.querySelector(".mobile-export__desktop-note")).toBeNull();
    expect(
      within(first.page).queryByText("在 Clash Verge Rev 里粘贴链接"),
    ).toBeNull();
    expect(first.page.querySelector(".mobile-export__qr")).toBeNull();
    cleanup();

    const onlySingbox: MobileExportData = {
      ...OK,
      formats: OK.formats.filter((entry) => entry.format !== "clash"),
    };
    const missingBridge = makeBridge(async () => onlySingbox);
    const second = setup(missingBridge);
    fireEvent.click(row(second.page, "Clash Verge Rev"));
    expect(
      await within(second.page).findByText("暂时生成不了。"),
    ).toBeTruthy();
    expect(second.page.querySelector(".mobile-export__qr")).toBeNull();
    expect(
      within(second.page).queryByText("在 Clash Verge Rev 里粘贴链接"),
    ).toBeNull();
  });

  it("sing-box 行：ok 时在安全说明之前显示桌面实验性说明与链接", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    fireEvent.click(row(page, "sing-box"));
    await within(page).findByRole("img", { name: "导入二维码" });

    const notes = page.querySelectorAll(".mobile-export__desktop-note");
    expect(notes).toHaveLength(1);
    const desktopNote = notes[0] as HTMLElement;
    expect(desktopNote.textContent).toContain(
      "sing-box 官方桌面版还在实验阶段。",
    );
    const link = within(desktopNote).getByRole("link", {
      name: /查看桌面版/,
    });
    expect(link.getAttribute("href")).toBe(
      "https://github.com/SagerNet/sing-box/releases/latest",
    );
    expect(link.getAttribute("rel")).toBe("noreferrer");
    expect(link.getAttribute("target")).toBeNull();
    fireEvent.click(link);
    expect(bridge.openExternal).toHaveBeenCalledWith(
      "https://github.com/SagerNet/sing-box/releases/latest",
    );
    const security = page.querySelector(".mobile-export__security");
    expect(desktopNote.nextElementSibling).toBe(security);
  });

  it("sing-box 桌面说明：loading / 登录 / 缺少 singbox 格式 / 空态都不出现", async () => {
    let resolve!: (value: MobileExportData) => void;
    const loadingBridge = makeBridge(
      () =>
        new Promise<MobileExportData>((done) => {
          resolve = done;
        }),
    );
    const loading = setup(loadingBridge);
    fireEvent.click(row(loading.page, "sing-box"));
    expect(within(loading.page).getByText("正在读取节点…")).toBeTruthy();
    expect(loading.page.querySelector(".mobile-export__desktop-note")).toBeNull();
    resolve(OK);
    cleanup();

    const loginBridge = makeBridge(async () => ({ state: "login_required" }));
    const login = setup(loginBridge);
    fireEvent.click(row(login.page, "sing-box"));
    expect(await within(login.page).findByText("先登录。")).toBeTruthy();
    expect(login.page.querySelector(".mobile-export__desktop-note")).toBeNull();
    cleanup();

    const onlyClash: MobileExportData = {
      ...OK,
      formats: OK.formats.filter((entry) => entry.format !== "singbox"),
    };
    const missing = setup(makeBridge(async () => onlyClash));
    fireEvent.click(row(missing.page, "sing-box"));
    expect(
      await within(missing.page).findByText("暂时生成不了。"),
    ).toBeTruthy();
    expect(missing.page.querySelector(".mobile-export__desktop-note")).toBeNull();
    cleanup();

    const empty = setup(
      makeBridge(async () => ({ state: "no_ready_server" })),
    );
    fireEvent.click(row(empty.page, "sing-box"));
    expect(
      await within(empty.page).findByText("还没有可用的服务器节点"),
    ).toBeTruthy();
    expect(empty.page.querySelector(".mobile-export__desktop-note")).toBeNull();
  });

  it("混合下载卡：上半电脑链接列表、分隔线、下半手机码列；外链 rel=noreferrer", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    fireEvent.click(row(page, "Clash Mi"));
    await within(page).findByRole("button", { name: "复制链接" });
    const card = openDownload(page);
    await waitFor(() =>
      expect(card.querySelectorAll(".mobile-export__download-qr")).toHaveLength(2),
    );

    expect(card.className).toContain("mobile-export__download-card--mixed");
    const groups = card.querySelectorAll<HTMLElement>(
      ".mobile-export__download-group",
    );
    expect(groups).toHaveLength(2);
    expect(
      groups[0].classList.contains("mobile-export__download-group--computer"),
    ).toBe(true);
    expect(
      groups[1].classList.contains("mobile-export__download-group--phone"),
    ).toBe(true);
    const groupTitles = Array.from(
      card.querySelectorAll(".mobile-export__download-group-title"),
    ).map((node) => node.textContent);
    expect(groupTitles).toEqual(["电脑", "手机"]);
    const divider = card.querySelector(".mobile-export__download-divider");
    expect(divider).toBeTruthy();
    expect(groups[0].nextElementSibling).toBe(divider);
    expect(divider?.nextElementSibling).toBe(groups[1]);

    const computerLinks = Array.from(
      groups[0].querySelectorAll<HTMLAnchorElement>(
        "a.mobile-export__desktop-link",
      ),
    );
    expect(computerLinks).toHaveLength(3);
    expect(computerLinks.map((link) => link.getAttribute("href"))).toEqual([
      CLIENT_PLATFORMS.clashmi[0].url,
      CLIENT_PLATFORMS.clashmi[1].url,
      CLIENT_PLATFORMS.clashmi[2].url,
    ]);
    expect(
      within(groups[0]).getByRole("link", { name: /Windows/ }),
    ).toBeTruthy();
    expect(
      within(groups[0]).getByRole("link", { name: /macOS/ }),
    ).toBeTruthy();
    expect(
      within(groups[0]).getByRole("link", { name: /Linux/ }),
    ).toBeTruthy();
    expect(groups[0].querySelector("img")).toBeNull();
    expect(
      within(groups[1]).getByRole("link", { name: /iPhone/ }).getAttribute(
        "href",
      ),
    ).toBe(CLIENT_PLATFORMS.clashmi[3].url);
    expect(
      within(groups[1]).getByRole("link", { name: /Android/ }).getAttribute(
        "href",
      ),
    ).toBe(CLIENT_PLATFORMS.clashmi[4].url);

    for (const link of Array.from(card.querySelectorAll("a"))) {
      expect(link.getAttribute("rel")).toBe("noreferrer");
      expect(link.getAttribute("target")).toBeNull();
    }
  });

  it("纯桌面下载卡：三行文字链接，无二维码、无分组标题", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    fireEvent.click(row(page, "Clash Verge Rev"));
    await within(page).findByRole("button", { name: "复制链接" });
    const card = openDownload(page);
    await waitFor(() =>
      expect(card.querySelectorAll(".mobile-export__desktop-link")).toHaveLength(
        3,
      ),
    );
    expect(card.className).toContain("mobile-export__download-card--desktop");
    expect(card.querySelector(".mobile-export__download-qr")).toBeNull();
    expect(card.querySelector("img")).toBeNull();
    expect(card.querySelector(".mobile-export__download-group-title")).toBeNull();
    const links = Array.from(
      card.querySelectorAll<HTMLAnchorElement>("a.mobile-export__desktop-link"),
    );
    for (const link of links) {
      expect(link.getAttribute("href")).toBe(
        "https://github.com/clash-verge-rev/clash-verge-rev/releases/latest",
      );
      expect(link.getAttribute("rel")).toBe("noreferrer");
    }
    expect(
      within(card).getByRole("link", { name: /Windows/ }),
    ).toBeTruthy();
    expect(within(card).getByRole("link", { name: /macOS/ })).toBeTruthy();
    expect(within(card).getByRole("link", { name: /Linux/ })).toBeTruthy();
  });

  it("纯手机下载卡没有分组标题（现有形态不变）", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    fireEvent.click(row(page, "sing-box"));
    await within(page).findByRole("img", { name: "导入二维码" });
    const card = openDownload(page);
    await waitFor(() =>
      expect(card.querySelectorAll(".mobile-export__platform")).toHaveLength(2),
    );
    expect(card.querySelector(".mobile-export__download-group-title")).toBeNull();
    expect(card.className).toContain("mobile-export__download-card--phone");
  });

  it("下载卡按 platform 逐项合并：旧 Host 缺桌面仍补兜底；Host 覆盖同平台；桌面平台不出码", async () => {
    const bridge = makeBridge(
      async () => OK,
      async () => OK,
      async (client) => {
        if (client === "hiddify") {
          return {
            platforms: [
              {
                platform: "windows",
                url: "",
                qr_data_url: CLIENT_QR,
              },
              {
                platform: "ios",
                url: CLIENT_PLATFORMS.hiddify[3].url,
                qr_data_url: CLIENT_QR,
              },
              {
                platform: "android",
                url: CLIENT_PLATFORMS.hiddify[4].url,
                qr_data_url: CLIENT_QR,
              },
            ],
          };
        }
        if (client === "clashmi") {
          return {
            platforms: [
              {
                platform: "windows",
                url: "https://example.test/clashmi-windows",
                qr_data_url: CLIENT_QR,
              },
              {
                platform: "ios",
                url: CLIENT_PLATFORMS.clashmi[3].url,
                qr_data_url: CLIENT_QR,
              },
            ],
          };
        }
        return { platforms: [] };
      },
    );
    const { page } = setup(bridge);

    // Host 回空串链接与误回码：Windows 链接回退兜底、码被过滤；未返回的 macOS / Linux 也补兜底。
    fireEvent.click(row(page, "Hiddify"));
    await within(page).findByRole("button", { name: "复制链接" });
    const hiddifyCard = openDownload(page);
    await waitFor(() =>
      expect(
        hiddifyCard.querySelectorAll(".mobile-export__download-qr"),
      ).toHaveLength(2),
    );
    expect(
      within(hiddifyCard)
        .getByRole("link", { name: /Windows/ })
        .getAttribute("href"),
    ).toBe(CLIENT_PLATFORMS.hiddify[0].url);
    expect(
      within(hiddifyCard)
        .getByRole("link", { name: /macOS/ })
        .getAttribute("href"),
    ).toBe(CLIENT_PLATFORMS.hiddify[1].url);
    expect(
      within(hiddifyCard)
        .getByRole("link", { name: /Linux/ })
        .getAttribute("href"),
    ).toBe(CLIENT_PLATFORMS.hiddify[2].url);
    expect(
      within(hiddifyCard)
        .getByRole("link", { name: /Android/ })
        .getAttribute("href"),
    ).toBe(CLIENT_PLATFORMS.hiddify[4].url);

    // Clash Mi：Host 覆盖 windows 链接但故意给了码——仍按平台判定为桌面，不出码；
    // 未返回的 macOS / Linux / android 用兜底链接补齐。
    fireEvent.click(row(page, "Clash Mi"));
    await waitFor(() =>
      expect(
        page.querySelectorAll(".mobile-export__desktop-links").length,
      ).toBe(0),
    );
    const miCard = openDownload(page);
    await waitFor(() =>
      expect(
        miCard.querySelectorAll(".mobile-export__download-qr"),
      ).toHaveLength(1),
    );
    expect(
      within(miCard).getByRole("link", { name: /Windows/ }).getAttribute("href"),
    ).toBe("https://example.test/clashmi-windows");
    expect(
      within(miCard).getByRole("link", { name: /macOS/ }).getAttribute("href"),
    ).toBe(CLIENT_PLATFORMS.clashmi[1].url);
    expect(
      within(miCard).getByRole("link", { name: /Android/ }).getAttribute("href"),
    ).toBe(CLIENT_PLATFORMS.clashmi[4].url);
    // 只有 ios 有码；desktop 与未返回码的 android 都不出码。
    const platformWithImg = Array.from(
      miCard.querySelectorAll(".mobile-export__platform"),
    ).filter((node) => node.querySelector("img") !== null);
    expect(platformWithImg).toHaveLength(1);
    expect(platformWithImg[0].textContent).toContain("iPhone");
  });

  it("窄版列表可滚动时切行把选中行滚入视野，宽版不触发", async () => {
    const bridge = makeBridge(async () => OK);
    let scrolledTarget: unknown = null;
    const scrollSpy = vi.fn(function (this: unknown) {
      scrolledTarget = this;
    });
    const original = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = scrollSpy;
    try {
      const { page } = setup(bridge);
      const list = within(page).getByRole("tablist", { name: "客户端列表" });
      fireEvent.click(row(page, "Clash Verge Rev"));
      expect(scrollSpy).not.toHaveBeenCalled();

      Object.defineProperty(list, "scrollHeight", {
        configurable: true,
        value: 432,
      });
      Object.defineProperty(list, "clientHeight", {
        configurable: true,
        value: 240,
      });
      fireEvent.click(row(page, "FlClash"));
      expect(scrollSpy).toHaveBeenCalledWith({ block: "nearest" });
      expect(scrolledTarget).toBe(row(page, "FlClash"));
    } finally {
      if (original) {
        HTMLElement.prototype.scrollIntoView = original;
      } else {
        delete (HTMLElement.prototype as { scrollIntoView?: unknown })
          .scrollIntoView;
      }
    }
  });
});
