/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  AgentBridge,
  MobileClientId,
  MobileClientsQrData,
  MobileExportData,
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
  Array<{ platform: "ios" | "android"; url: string }>
> = {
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
  hiddify: [
    {
      platform: "ios",
      url: "https://apps.apple.com/us/app/hiddify-proxy-vpn/id6596777532",
    },
    {
      platform: "android",
      url: "https://github.com/hiddify/hiddify-app/releases/latest/download/Hiddify-Android-universal.apk",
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

const APP_NAMES = [
  "veyl-cli",
  "sing-box",
  "Shadowrocket",
  "Clash Meta for Android",
  "Hiddify",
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
      qr_data_url: CLIENT_QR,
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
  const onBack = vi.fn();
  const onLogin = vi.fn();
  const onGoServers = vi.fn();
  const onAskAi = vi.fn();
  render(
    <MobileExport
      bridge={bridge}
      onBack={onBack}
      onLogin={onLogin}
      onGoServers={onGoServers}
      noReadyReason={props.noReadyReason}
      onNewNode={props.onNewNode}
      onAskAi={onAskAi}
    />,
  );
  const page = screen.getByRole("main", { name: "在其它设备上使用" });
  return { page, onBack, onLogin, onGoServers, onAskAi };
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
        onBack={vi.fn()}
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
        onBack={vi.fn()}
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
  it("默认选中 veyl-cli：六行顺序、引导句与归属句", async () => {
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
    expect(row(page, "sing-box").getAttribute("aria-selected")).toBe(
      "true",
    );
    expect(document.activeElement).toBe(row(page, "sing-box"));

    fireEvent.keyDown(list, { key: "End" });
    expect(row(page, "我的 App 不在列表里").getAttribute("aria-selected")).toBe(
      "true",
    );

    fireEvent.keyDown(list, { key: "Home" });
    expect(row(page, "veyl-cli").getAttribute("aria-selected")).toBe("true");

    fireEvent.keyDown(list, { key: "ArrowUp" });
    expect(row(page, "我的 App 不在列表里").getAttribute("aria-selected")).toBe(
      "true",
    );
  });

  it("左右方向键不换行：列表始终竖排，选中与焦点都不动", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    const list = within(page).getByRole("tablist", { name: "客户端列表" });
    expect(within(page).getAllByRole("tab")).toHaveLength(6);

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

  it("标题行：App 名在左、下载入口在右；正文只剩导入一块", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);

    fireEvent.click(row(page, "sing-box"));
    const head = page.querySelector(".mobile-export__app-head") as HTMLElement;
    expect(head.querySelector(".mobile-export__app-title")?.textContent).toBe(
      "sing-box",
    );
    expect(
      within(head).getByRole("button", { name: "还没有 App？先下载" }),
    ).toBeTruthy();

    // 下载不再是正文里的一块：详情只剩导入这一块。
    const titles = page.querySelectorAll(".mobile-export__step-title");
    expect(titles).toHaveLength(1);
    expect(titles[0]?.textContent).toContain("用 sing-box 扫码导入");

    for (const name of [
      "Shadowrocket",
      "Clash Meta for Android",
      "Hiddify",
    ]) {
      fireEvent.click(row(page, name));
      const next = page.querySelectorAll(".mobile-export__step-title");
      expect(next[0]?.textContent).toContain(`用 ${name} 扫码导入`);
    }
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
    // 安全段在右列里面，紧排在动作行之后。
    const side = step.querySelector(".mobile-export__side");
    expect(side?.contains(security as Node)).toBe(true);
    expect(security?.previousElementSibling).toBe(
      side?.querySelector(".mobile-export__actions"),
    );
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

  it("下载卡：悬停打开、移开收起", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    fireEvent.click(row(page, "sing-box"));
    await within(page).findByRole("img", { name: "导入二维码" });

    const wrap = page.querySelector(".mobile-export__download") as HTMLElement;
    expect(page.querySelector(".mobile-export__download-card")).toBeNull();
    // React 的 onMouseEnter/Leave 由 mouseover/mouseout 合成，所以这里发的是这两个。
    fireEvent.mouseOver(wrap);
    expect(page.querySelector(".mobile-export__download-card")).toBeTruthy();
    fireEvent.mouseOut(wrap);
    expect(page.querySelector(".mobile-export__download-card")).toBeNull();
  });

  it("下载卡：点击钉住后移开不关；点卡片外或 Esc 关闭，Esc 不离开页面", async () => {
    const bridge = makeBridge(async () => OK);
    const { page, onBack } = setup(bridge);
    fireEvent.click(row(page, "sing-box"));
    await within(page).findByRole("img", { name: "导入二维码" });

    const wrap = page.querySelector(".mobile-export__download") as HTMLElement;
    const trigger = within(page).getByRole("button", {
      name: "还没有 App？先下载",
    });
    expect(trigger.getAttribute("aria-expanded")).toBe("false");

    fireEvent.click(trigger);
    expect(trigger.getAttribute("aria-expanded")).toBe("true");
    fireEvent.mouseOut(wrap);
    // 点击是钉住：鼠标移开仍然开着。
    expect(page.querySelector(".mobile-export__download-card")).toBeTruthy();

    // 点卡片与触发项之外收起。
    fireEvent.pointerDown(
      page.querySelector(".mobile-export__attribution") as HTMLElement,
    );
    expect(page.querySelector(".mobile-export__download-card")).toBeNull();

    // Esc 只收卡片，不退回上一页。
    fireEvent.click(trigger);
    expect(page.querySelector(".mobile-export__download-card")).toBeTruthy();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(page.querySelector(".mobile-export__download-card")).toBeNull();
    expect(onBack).not.toHaveBeenCalled();
  });

  it("页头：返回带服务器名，问 AI 在右上；归属句在内容末尾", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    await waitFor(() =>
      expect(page.querySelector(".mobile-export__panel")).not.toBeNull(),
    );

    const topbar = page.querySelector<HTMLElement>(".mobile-export__topbar");
    expect(topbar).toBeTruthy();
    expect(
      within(topbar as HTMLElement).getByRole("button", {
        name: "返回我的服务器",
      }),
    ).toBeTruthy();
    expect(
      within(topbar as HTMLElement).getByRole("button", {
        name: "不会操作？问 AI",
      }),
    ).toBeTruthy();

    const inner = page.querySelector<HTMLElement>(".mobile-export__inner");
    expect(page.firstElementChild).toBe(inner);
    // 卡片外只剩返回 / 问 AI 那一行：导航在卡片上方，标题到归属句都在卡片里。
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

  it("兜底行：给复制链接与重新生成，但没有码，也没有下载入口", async () => {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: vi.fn(async () => {}) },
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
    const copy = await within(panel).findByRole("button", { name: "复制链接" });
    expect(panel.textContent).toContain(
      "节点是同一份，换 App 或设备不会丢。",
    );

    // 不知道对方用哪个 App，就给推荐路径那一份链接（与 sing-box、veyl-cli 同源）。
    fireEvent.click(copy);
    expect(navigator.clipboard.writeText).toHaveBeenCalledWith(SINGBOX_URL);
    expect(
      within(panel).getByRole("button", { name: "重新生成" }),
    ).toBeTruthy();

    // 认不了这一份的回上面挑一个：这里不给码，也不给下载入口。
    expect(within(panel).queryByRole("img")).toBeNull();
    expect(within(panel).queryByRole("link")).toBeNull();
    expect(panel.querySelector(".mobile-export__platform")).toBeNull();
    // 兜底行不取下载码：默认是 veyl-cli，本来就不会请求下载码。
    expect(bridge.mobileClientsQr).toHaveBeenCalledTimes(0);
  });

  it("格式词不出现在任何可见文本、alt、title、aria-label 里", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    const forbidden = ["格式", "Clash", "ss://", "Mihomo", "订阅", "分流", "YAML"];

    const check = () => {
      const text = readableText(page);
      for (const word of forbidden) expect(text).not.toContain(word);
      expect(text).not.toContain("secret-token");
      expect(text).not.toContain("https://");
    };

    check();
    for (const name of APP_NAMES) {
      fireEvent.click(row(page, name));
      check();
    }
  });

  it("Esc 调 onBack；就地确认开着时只取消确认", async () => {
    const bridge = makeBridge(async () => OK);
    const { page, onBack } = setup(bridge);

    fireEvent.click(row(page, "Hiddify"));
    expect(page.querySelectorAll(".mobile-export__panel")).toHaveLength(1);

    fireEvent.keyDown(window, { key: "Escape" });
    expect(onBack).toHaveBeenCalledTimes(1);

    // 重新生成的就地确认不是一层弹层：Esc 只收确认，页面不离开。
    fireEvent.click(
      await within(page).findByRole("button", { name: "重新生成" }),
    );
    expect(
      within(page).getByRole("button", { name: "取消" }),
    ).toBeTruthy();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(within(page).queryByRole("button", { name: "取消" })).toBeNull();
    expect(onBack).toHaveBeenCalledTimes(1);
  });

  it("焦点在页面外（右栏 / 弹层）时 Esc 不退页", async () => {
    const bridge = makeBridge(async () => OK);
    const { page, onBack } = setup(bridge);
    await waitFor(() =>
      expect(page.querySelector(".mobile-export__panel")).not.toBeNull(),
    );

    // 右栏输入框：焦点不在页面里，Esc 留给它所在的那一层。
    const composer = document.createElement("textarea");
    document.body.appendChild(composer);
    composer.focus();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onBack).not.toHaveBeenCalled();

    // 弹层打开、焦点落在 body：同样不处理，避免一次关两层。
    const layer = document.createElement("div");
    layer.setAttribute("role", "dialog");
    document.body.appendChild(layer);
    (document.activeElement as HTMLElement | null)?.blur();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onBack).not.toHaveBeenCalled();

    layer.remove();
    composer.remove();
    // 焦点回到页面里：Esc 正常退回上一页。
    page.querySelector<HTMLElement>(".mobile-export__title")?.focus();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onBack).toHaveBeenCalledTimes(1);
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
    expect(within(page).queryByText(/用 Hiddify 扫码导入/)).toBeNull();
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
        "建好后这里会生成二维码。可以先去服务器列表看进度。",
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

  it("Tab 顺序：返回 → 问 AI → 列表 → 详情里的下载入口 / 复制 / 重新生成", async () => {
    const bridge = makeBridge(async () => OK);
    const { page } = setup(bridge);
    fireEvent.click(row(page, "sing-box"));
    await within(page).findByRole("img", { name: "导入二维码" });
    // 下载链接要等卡片展开才在 DOM 里。
    openDownload(page);

    const focusables = Array.from(
      page.querySelectorAll<HTMLElement>('a[href], button:not([disabled])'),
    );
    expect(focusables[0]?.textContent).toBe("‹返回我的服务器");
    expect(focusables[1]?.textContent).toBe("不会操作？问 AI");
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
    expect(index(row(page, "sing-box"))).toBe(3);
    // 下载入口在标题行里，排在正文的复制 / 重新生成之前。
    expect(index(trigger)).toBe(8);
    expect(index(downloadIos)).toBe(9);
    expect(index(downloadAndroid)).toBe(10);
    expect(index(copy)).toBe(11);
    expect(index(rotate)).toBe(12);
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

  it("重新生成：就地确认，初始焦点在取消，Esc 只取消确认", async () => {
    const bridge = makeBridge(async () => OK);
    const { page, onBack } = setup(bridge);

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
    expect(onBack).not.toHaveBeenCalled();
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

    for (const [name, id] of [
      ["sing-box", "singbox"],
      ["Shadowrocket", "shadowrocket"],
      ["Clash Meta for Android", "cmfa"],
      ["Hiddify", "hiddify"],
    ] as const) {
      fireEvent.click(row(page, name));
      await within(page).findByRole("img", { name: "导入二维码" });
      const card = openDownload(page);
      const expected = await reference.mobileClientsQr?.(id);
      for (const entry of expected?.platforms ?? []) {
        const link = await within(card).findByRole("link", {
          name: new RegExp(entry.platform === "ios" ? "iPhone" : "Android"),
        });
        expect(link.getAttribute("href")).toBe(entry.url);
      }
    }
  });
});
