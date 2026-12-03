/** @vitest-environment jsdom */
// @ts-expect-error 测试跑在 Node 里；项目 tsconfig 只带浏览器类型（vite/client），没有 @types/node。
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

/**
 * jsdom 不加载样式表，版式只能从源文件断言；
 * 这里钉住 §22 给出的页面数值，避免以后被顺手改回去。
 */
const css = readFileSync("src/styles/app.css", "utf8");

function rule(selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const match = new RegExp(`(?:^|\\n)${escaped}\\s*\\{([^}]*)\\}`).exec(css);
  expect(match, `缺少规则 ${selector}`).not.toBeNull();
  return match![1];
}

function hasRule(selector: string): boolean {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(`(?:^|\\n)${escaped}\\s*\\{`).test(css);
}

function expectDecls(selector: string, ...decls: string[]) {
  const body = rule(selector);
  for (const decl of decls) expect(body).toContain(decl);
}

describe("在其它设备上使用：中间页版式", () => {
  it("页面自己滚动，留白 32/40，内容最大宽 960", () => {
    expectDecls(
      ".mobile-export",
      "overflow-y: auto",
      "padding: 32px 40px 40px",
    );
    expectDecls(".mobile-export__inner", "width: min(960px, 100%)");
    expectDecls(".mobile-export__layout", "margin-top: 28px");
  });

  it("页头：标题 22/600，返回与问 AI 分居两端", () => {
    expectDecls(
      ".mobile-export__topbar",
      "display: flex",
      "justify-content: space-between",
    );
    expectDecls(".mobile-export__title", "font-size: 22px", "font-weight: 600");
  });

  it("两栏：左 240 固定，间距 32，右列自适应最小 420", () => {
    expectDecls(
      ".mobile-export__layout",
      "display: flex",
      "flex-wrap: wrap",
      "gap: 32px",
    );
    expectDecls(
      ".mobile-export__apps",
      "flex: 0 0 240px",
      "flex-direction: column",
    );
    expectDecls(
      ".mobile-export__panel",
      "flex: 1 1 420px",
      "min-width: 0",
    );
    expectDecls(".mobile-export__app-title", "font-size: 20px", "font-weight: 600");
  });

  it("左列行高 48；选中态用 --card 底 + 左 2px --focus", () => {
    expectDecls(".mobile-export__app-row", "min-height: 48px");
    expectDecls(
      ".mobile-export__app-row.is-active",
      "background: var(--card)",
      "box-shadow: inset 2px 0 var(--focus)",
    );
  });

  it("两码：导入 200、下载 120，白卡无内边距、圆角 10、图铺满", () => {
    expectDecls(".mobile-export__qr", "width: 200px", "height: 200px");
    expectDecls(
      ".mobile-export__download-qr",
      "width: 120px",
      "height: 120px",
    );
    const cards = rule(".mobile-export__download-qr,\n.mobile-export__qr");
    expect(cards).toContain("border: 1px solid var(--hair)");
    expect(cards).toContain("border-radius: 10px");
    expect(cards).toContain("background: #ffffff");
    expect(cards).not.toContain("padding");
    expectDecls(
      ".mobile-export__download-qr-img,\n.mobile-export__qr-img",
      "width: 100%",
      "height: 100%",
    );
  });

  it("① 每个平台一张卡并排；安全句在码下 10、宽 200", () => {
    expectDecls(".mobile-export__platforms", "gap: 24px", "margin-top: 12px");
    expectDecls(
      ".mobile-export__platform",
      "flex-direction: column",
      "align-items: center",
    );
    expectDecls(
      ".mobile-export__security",
      "width: 200px",
      "margin: 10px 0 0",
      "font-size: 13px",
    );
    // 旧 WebKit 不支持容器查询时的兜底：导入块自己会折行，不横向溢出。
    expectDecls(".mobile-export__import", "flex-wrap: wrap");
  });

  it("按容器宽度重排：≤725 列表整行两列，<520 导入竖排", () => {
    expectDecls(".mobile-export__layout", "container-type: inline-size");

    const wide = /@container \(max-width: 725px\) \{([\s\S]*?)\n\}/.exec(css);
    expect(wide).not.toBeNull();
    expect(wide![1]).toContain(".mobile-export__apps");
    expect(wide![1]).toContain("flex-basis: 100%");
    expect(wide![1]).toContain(
      "grid-template-columns: repeat(2, minmax(0, 1fr))",
    );
    expect(wide![1]).toContain("min-height: 44px");

    const narrow = /@container \(max-width: 519px\) \{([\s\S]*?)\n\}/.exec(css);
    expect(narrow).not.toBeNull();
    expect(narrow![1]).toContain(".mobile-export__import");
    expect(narrow![1]).toContain("flex-direction: column");

    // 视口版导入竖排已迁进容器查询。
    expect(css).not.toContain("@media (max-width: 560px)");
  });

  it("窄窗口只把页面留白收到 28", () => {
    const narrow = /@media \(max-width: 760px\) \{([\s\S]*?)\n\}/.exec(css);
    expect(narrow).not.toBeNull();
    expect(narrow![1]).toContain(".mobile-export {");
    expect(narrow![1]).toContain("padding: 28px");
    expect(narrow![1]).not.toContain("flex-basis");
  });

  it("弹层专用规则已经删掉", () => {
    for (const gone of [
      ".modal.mobile-export",
      ".mobile-export .modal__head",
      ".mobile-export__scroll",
      ".mobile-export__body",
      ".mobile-export__fade",
      ".mobile-export__chevron",
      ".mobile-export__footer",
    ]) {
      expect(hasRule(gone), `仍残留 ${gone}`).toBe(false);
    }
  });
});
