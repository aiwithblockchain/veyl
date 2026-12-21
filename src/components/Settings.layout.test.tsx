/** @vitest-environment jsdom */
// @ts-expect-error 测试跑在 Node 里；项目 tsconfig 只带浏览器类型（vite/client），没有 @types/node。
import { readFileSync } from "node:fs";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentBridge, LlmProvider } from "../agent/bridge";
import { emptyRuntimeView } from "../agent/bridge";
import { Settings } from "./Settings";

afterEach(cleanup);

/**
 * jsdom 不加载样式表，尺寸类规则只能从源文件断言；
 * 这里只钉住本轮评审明确给出的值，避免以后被顺手改回去。
 */
const css = readFileSync("src/styles/app.css", "utf8");

function rule(selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const match = new RegExp(`(?:^|\\n)${escaped}\\s*\\{([^}]*)\\}`).exec(css);
  expect(match, `缺少规则 ${selector}`).not.toBeNull();
  return match![1];
}

function expectDecls(selector: string, ...decls: string[]) {
  const body = rule(selector);
  for (const decl of decls) expect(body).toContain(decl);
}

describe("设置三页的布局规则", () => {
  it("只保留一层内边距：pane 归零，section 给 20/24", () => {
    expectDecls(".settings-pane", "padding: 0");
    expectDecls(".settings-section", "padding: 20px 24px");
    // 内容列宽度由这两层决定；弹层右侧另留 4，给滚动条让位。
    expectDecls(".settings-body", "padding-right: 4px");
  });

  it("滚动条内收 4、宽 12、4px 透明边、槽位常驻", () => {
    expectDecls(".settings-pane", "scrollbar-gutter: stable");
    expectDecls(".settings-pane::-webkit-scrollbar", "width: 12px");
    expectDecls(
      ".settings-pane::-webkit-scrollbar-thumb",
      "border: 4px solid transparent",
      "background-clip: padding-box",
    );
  });

  it("设置行统一三列网格：标签 | 短状态 | 动作第一行，说明整行；按钮不折行", () => {
    expectDecls(
      ".settings-row",
      "display: grid",
      "grid-template-columns: auto minmax(0, 1fr) auto",
      "row-gap: 4px",
      // 12 内边距 + 4 外边距 = 行与行之间 16。
      "margin-bottom: 4px",
      "padding-bottom: 12px",
    );
    expectDecls(".settings-row__main", "display: contents");
    expectDecls(".settings-row__label", "grid-column: 1", "grid-row: 1", "font-weight: 500");
    expectDecls(
      ".settings-row__value",
      "grid-column: 1 / -1",
      "overflow-wrap: anywhere",
      "line-height: 1.5",
      "font-size: 13px",
    );
    // 只在必要时断行：不能再按任意字符拦腰截断英文单词。
    expect(rule(".settings-row__value")).not.toContain("word-break: break-all");
    expect(css).toMatch(
      /\.settings-row > \.btn,[\s\S]*?grid-column: 3;[\s\S]*?white-space: nowrap;/,
    );
    expectDecls(".settings-row__btn--wide", "min-width: 96px");
  });

  it("短状态贴在标签行右端，警告与失败独立成块", () => {
    expect(css).toMatch(
      /\.settings-row > \.tun-helper > \.tun-helper__status,[\s\S]*?grid-column: 2;[\s\S]*?text-align: right;/,
    );
    expect(css).toMatch(
      /\.settings-row > \.tun-helper > \.tun-helper__status\.is-error,[\s\S]*?grid-column: 1 \/ -1;[\s\S]*?margin-top: 4px;/,
    );
    expect(css).toMatch(
      /\.settings-row > \.settings-row__status,[\s\S]*?grid-column: 2;[\s\S]*?grid-row: 1;/,
    );
    expect(css).toMatch(
      /\.settings-row > \.settings-row__status,[\s\S]*?font-size: 13px;[\s\S]*?color: var\(--ink-3\);/,
    );
    // 没有动作的行：状态跨到末列，贴齐内容右缘；窄容器回退后不再生效。
    expect(css).toMatch(
      /@container \(min-width: 420px\) \{[\s\S]*?\.settings-row:not\(:has\([^)]*\)\)[\s\S]*?grid-column: 2 \/ -1;/,
    );
  });

  it("分组标题比行标签更小更重；组内最后一行不留线", () => {
    expectDecls(
      ".settings-subhead",
      "font-size: 13px",
      "font-weight: 600",
      "color: var(--ink-2)",
      "letter-spacing: 0.02em",
    );
    expectDecls(".settings-group__note", "font-size: 12px", "color: var(--ink-3)");
    expect(css).toMatch(
      /\.settings-group > \.settings-row:last-child,[\s\S]*?border-bottom: 0;/,
    );
    // AI 页的服务商行不是组容器，单独列出；否则发丝线会重新出现。
    expect(css).toMatch(
      /\.settings-providers > \.settings-row:last-of-type[\s\S]*?border-bottom: 0;/,
    );
    expectDecls(".settings-footer-note", "border-top: 1px solid var(--hair)", "font-size: 12px");
  });

  it("窄内容（<420）时动作落到说明下方并左对齐", () => {
    expect(css).toContain("@container (max-width: 419px)");
    expect(css).toMatch(
      /@container \(max-width: 419px\) \{[\s\S]*?grid-template-columns: minmax\(0, 1fr\);[\s\S]*?justify-self: start;/,
    );
    expectDecls(".settings-pane", "container-type: inline-size");
  });

  it("咨询 AI 并排：设置按视口缩窄，900–1200 宽两块完整落在视口内", () => {
    const backdrop = rule(".settings-backdrop.is-consulting");
    expect(backdrop).toContain("justify-content: flex-start");
    expect(backdrop).toContain("padding-left: 48px");
    expect(backdrop).toContain("gap: 24px");

    expectDecls(
      ".settings-backdrop.is-consulting .modal--settings",
      "flex: none",
      "width: min(560px, calc(100vw - 476px))",
    );
    // 助手固定 380 不被 flex 挤压；高度与各自滚动行为沿用基础规则。
    expectDecls(".settings-assistant", "flex: none", "width: 380px");
    // 900 宽时内容列约 200：语言三档允许折行，避免设置列内部横向滚动。
    expectDecls(
      ".settings-backdrop.is-consulting .settings-seg--language",
      "max-width: 100%",
      "flex-wrap: wrap",
    );
    expectDecls(
      ".modal--settings",
      "height: 560px",
      "max-height: calc(100vh - 48px)",
      "overflow: hidden",
    );
    expectDecls(
      ".settings-assistant",
      "height: 560px",
      "max-height: calc(100vh - 48px)",
      "overflow: hidden",
    );

    // 总宽 = 左 48 + 设置宽 + gap 24 + 助手 380 + 右 24 ≤ 视口。
    const settingsWidth = (viewport: number) => Math.min(560, viewport - 476);
    for (const viewport of [900, 1024, 1035, 1036, 1059, 1060, 1200]) {
      const total = 48 + settingsWidth(viewport) + 24 + 380 + 24;
      expect(total, `视口 ${viewport}`).toBeLessThanOrEqual(viewport);
    }
    expect(settingsWidth(900)).toBe(424);
    expect(settingsWidth(1035)).toBe(559);
    expect(settingsWidth(1036)).toBe(560);
  });

  it("语言三档复用 settings-seg，按钮最小宽 72", () => {
    expectDecls(".settings-seg", "display: inline-flex", "flex: 0 0 auto");
    expectDecls(".settings-seg button", "height: 32px", "white-space: nowrap");
    expectDecls(".settings-seg--language button", "min-width: 72px");
  });

  it("重置网络危险卡：独立卡片、正文 13、按钮右下", () => {
    expectDecls(
      ".danger-zone",
      "border-radius: var(--r-md)",
      "border: 1px solid var(--hair-strong)",
      "padding: 16px",
      "margin: 4px 0",
    );
    expectDecls(".danger-zone .settings-row__value", "font-size: 13px", "color: var(--ink-2)");
    expectDecls(".danger-zone > .btn", "align-self: flex-end");
  });

  it("AI 卡选中态是左侧竖条；动作行 12/500、gap 16、删除靠右", () => {
    const active = rule(".provider-item.is-active");
    expect(active).toContain("box-shadow: inset 2px 0 0 var(--link)");
    expect(active).not.toContain("--signal-line");
    expectDecls(".provider-item__badge", "border: 0", "font-weight: 500");
    expectDecls(".provider-item__actions", "gap: 16px");
    expectDecls(".provider-item__btn", "font-size: 12px", "padding: 6px 0");
    expectDecls(
      ".provider-item__btn--danger",
      "margin-left: auto",
      "color: var(--err-text)",
    );
  });
});

function makeBridge(providers: LlmProvider[] = []): AgentBridge {
  return {
    mode: "mock",
    subscribe: vi.fn(() => () => {}),
    coreInfo: vi.fn(async () => ({
      bundledVersion: "1.14.4",
      activeVersion: "1.14.4",
      activeSource: "bundled" as const,
      restartRequired: false,
    })),
    tunHelperInfo: vi.fn(async () => ({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "not_running" as const,
      needsAdminRestart: false,
    })),
    coreCheckUpdates: vi.fn(async () => ({
      network: "ok" as const,
      candidates: [],
      cached: false,
    })),
    getDeepSeekKey: vi.fn(async () => ({
      masked: null,
      verified: false,
      validation: "unverified",
    })),
    llmProviderList: vi.fn(async () => ({
      providers,
      activeProviderId: providers.find((provider) => provider.isActive)?.providerId ?? null,
    })),
    getAppVersion: vi.fn(async () => "0.1.0"),
    defaultProfileRefresh: vi.fn(),
    defaultProfileStatus: vi.fn(),
    issueReportPreference: vi.fn(async (includeDomains?: boolean) => ({
      includeDomains: includeDomains ?? false,
    })),
  } as unknown as AgentBridge;
}

const PROVIDERS: LlmProvider[] = [
  {
    providerId: "deepseek",
    name: "DeepSeek",
    protocol: "openai",
    baseUrl: "",
    model: "deepseek-flash",
    hasKey: true,
    isActive: true,
    isBuiltin: true,
  },
  {
    providerId: "custom",
    name: "我的服务",
    protocol: "openai",
    baseUrl: "https://api.example.com",
    model: "gpt-4o",
    hasKey: true,
    isActive: false,
    isBuiltin: false,
  },
];

function renderSection(
  bridge: AgentBridge,
  section: "ai" | "network" | "advanced",
) {
  return render(
    <Settings
      open
      bridge={bridge}
      runtime={emptyRuntimeView()}
      defaultProfile={null}
      onClose={() => {}}
      onRestartOnboarding={() => {}}
      onOpenLogs={() => {}}
      onRestoreNetwork={() => {}}
      onReportProblem={() => {}}
      onAskAi={() => {}}
      initialSection={section}
    />,
  );
}

describe("设置三页的 DOM 结构", () => {
  it("只有一层内容列：settings-pane 里直接是 settings-section", () => {
    const { container } = renderSection(makeBridge(), "advanced");
    const pane = container.querySelector(".settings-pane");
    expect(pane).not.toBeNull();
    expect(pane?.querySelector(".settings-section")).not.toBeNull();
    expect(container.querySelectorAll(".settings-section")).toHaveLength(1);
  });

  it("日志行：说明走 settings-row__main，动作按钮是行内直接子元素", () => {
    const { container } = renderSection(makeBridge(), "advanced");
    const row = screen
      .getByText("打开日志", { selector: ".settings-row__label" })
      .closest(".settings-row") as HTMLElement;
    expect(row).not.toBeNull();
    expect(row.querySelector(".settings-row__main")).not.toBeNull();
    const action = Array.from(row.children).find((child) =>
      child.classList.contains("btn"),
    );
    expect(action?.textContent).toBe("打开日志目录");
    expect(container.querySelector(".settings-row > .settings-row__main")).not.toBeNull();
  });

  it("复制诊断信息行同样是说明整行 + 右侧按钮", () => {
    renderSection(makeBridge(), "advanced");
    const row = screen
      .getByText("复制诊断信息", { selector: ".settings-row__label" })
      .closest(".settings-row") as HTMLElement;
    expect(row.querySelector(".settings-row__main")).not.toBeNull();
    const aside = Array.from(row.children).find((child) =>
      child.classList.contains("settings-row__aside"),
    );
    expect(aside?.querySelector("button")?.textContent).toBe("复制诊断信息");
  });

  it("生成问题报告：文案不变，带最小宽类", () => {
    renderSection(makeBridge(), "advanced");
    const button = screen.getByRole("button", { name: "生成问题报告" });
    expect(button.className).toContain("settings-row__btn--wide");
    expect(button.className).toContain("btn");
  });

  it("危险卡：按钮是卡片内的直接子元素（右下定位的前提）", () => {
    const { container } = renderSection(makeBridge(), "advanced");
    const zone = container.querySelector(".danger-zone");
    expect(zone).not.toBeNull();
    const button = Array.from(zone?.children ?? []).find((child) =>
      child.classList.contains("btn"),
    );
    expect(button?.textContent).toBe("重置网络");
  });

  it("AI 卡：选中的卡只有一个 is-active，使用中是纯文字、内置仍是灰 chip", async () => {
    const { container } = renderSection(makeBridge(PROVIDERS), "ai");
    await screen.findByText("我的服务");

    const cards = Array.from(container.querySelectorAll(".provider-item"));
    expect(cards).toHaveLength(2);
    expect(cards.filter((card) => card.classList.contains("is-active"))).toHaveLength(1);

    const active = cards[0] as HTMLElement;
    const badge = active.querySelector(".provider-item__badge");
    expect(badge?.textContent).toBe("使用中");
    const tag = active.querySelector(".provider-item__tag");
    expect(tag?.textContent).toBe("内置");

    // 模块化的删除动作：文本按钮 + 危险色，不再是描边按钮。
    const deletes = screen.getAllByRole("button", { name: "删除" });
    expect(deletes).toHaveLength(2);
    expect(deletes[1].className).toContain("provider-item__btn--danger");
    expect(deletes[1].className).not.toContain("btn--danger-ghost");
    expect((deletes[0] as HTMLButtonElement).disabled).toBe(true);
  });
});
