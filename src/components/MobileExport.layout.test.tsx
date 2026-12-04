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
  it("页面自己滚动，留白 32/40，内容最大宽 860", () => {
    expectDecls(
      ".mobile-export",
      "overflow-y: auto",
      "padding: 32px 40px 40px",
    );
    expectDecls(
      ".mobile-export__inner",
      "width: min(860px, 100%)",
      "container-type: inline-size",
    );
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

  it("两栏：grid 左 minmax(168,200)、右吃满剩余，不用 flex", () => {
    const layout = rule(".mobile-export__layout");
    expect(layout).toContain("display: grid");
    expect(layout).toContain(
      "grid-template-columns: minmax(168px, 200px) minmax(0, 1fr)",
    );
    expect(layout).toContain("column-gap: 28px");
    expect(layout).toContain("align-items: start");
    expect(layout).not.toContain("flex");

    const apps = rule(".mobile-export__apps");
    expect(apps).toContain("display: flex");
    expect(apps).toContain("flex-direction: column");
    expect(apps).toContain("gap: 0");
    expect(apps).toContain("border: 1px solid var(--hair)");
    expect(apps).toContain("border-radius: var(--r-md)");
    expect(apps).toContain("overflow: hidden");
    expect(apps).not.toContain("flex-basis");
    expect(apps).not.toContain("min-width");

    expectDecls(
      ".mobile-export__panel",
      "min-width: 0",
      "container-type: inline-size",
    );
    // 两栏边界由左列描边盒承担：详情列不再画第二条竖线。
    expect(rule(".mobile-export__panel")).not.toContain("border-left");
    expect(rule(".mobile-export__panel")).not.toContain("padding-left");
    expect(rule(".mobile-export__panel")).not.toContain("flex:");
    expectDecls(".mobile-export__app-title", "font-size: 20px", "font-weight: 600");
  });

  it("左列行高 48；行与行有分隔线；选中态用 --card 底 + 左 2px --focus", () => {
    expectDecls(".mobile-export__app-row", "min-height: 48px", "border-radius: 0");
    expectDecls(
      ".mobile-export__app-row + .mobile-export__app-row",
      "border-top: 1px solid var(--hair)",
    );
    expectDecls(
      ".mobile-export__app-row.is-active",
      "background: var(--card)",
      "box-shadow: inset 2px 0 var(--focus)",
    );
  });

  it("详情里的两步之间有分隔线", () => {
    expectDecls(
      ".mobile-export__step + .mobile-export__step",
      "margin-top: 24px",
      "padding-top: 24px",
      "border-top: 1px solid var(--hair)",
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
    // 导入块不靠 flex-wrap 折行：窄时由右列容器查询改成竖排。
    expect(rule(".mobile-export__import")).not.toContain("flex-wrap");
  });

  it("内容 ≤519 回退：可换行 chip 行 + 整宽详情；右列 <520 导入竖排", () => {
    const blocks = [
      ...css.matchAll(/@container \(max-width: 519px\) \{([\s\S]*?)\n\}/g),
    ].map((match) => match[1]);
    expect(blocks).toHaveLength(2);
    const [list, panel] = blocks;

    expect(list).toContain(".mobile-export__layout {");
    expect(list).toContain("display: block");
    expect(list).toContain("flex-direction: row");
    expect(list).toContain("flex-wrap: wrap");
    expect(list).toContain("gap: 8px");
    // 可换行，不做横向滚动（滚动条会让人看不出还有更多）。
    expect(list).not.toContain("overflow-x");
    expect(list).toContain(".mobile-export__app-meta {");
    expect(list).toContain("display: none");
    expect(list).toContain("margin-top: 20px");

    expect(panel).toContain(".mobile-export__import {");
    expect(panel).toContain("flex-direction: column");
    expect(panel).toContain("min-width: 0");
    expect(panel).toContain("width: min(200px, 100%)");

    // 旧的 725 / 699 两列网格、419 单列回退与视口版导入竖排都不存在。
    // 只看导出页段落：其它区块允许有自己的容器查询（如设置页 419）。
    const exportStart = css.indexOf("\n.mobile-export {");
    const exportEnd = css.indexOf("/* ---------- 节点诊断面板");
    expect(exportStart).toBeGreaterThan(-1);
    // 结束标记必须真的在开始之后：注释改名时 indexOf 得到 -1，slice(start, -1) 会静默截错段落。
    expect(exportEnd).toBeGreaterThan(exportStart);
    const exportCss = css.slice(exportStart, exportEnd);
    expect(exportCss.length).toBeGreaterThan(0);
    expect(exportCss).not.toContain("@container (max-width: 725px)");
    expect(exportCss).not.toContain("@container (max-width: 699px)");
    expect(exportCss).not.toContain("@container (max-width: 419px)");
    expect(exportCss).not.toContain("@media (max-width: 560px)");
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
