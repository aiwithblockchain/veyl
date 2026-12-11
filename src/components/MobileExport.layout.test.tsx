/** @vitest-environment jsdom */
// @ts-expect-error 测试跑在 Node 里；项目 tsconfig 只带浏览器类型（vite/client），没有 @types/node。
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

/**
 * jsdom 不加载样式表，版式只能从源文件断言；
 * 这里钉住 §22 给出的页面数值，避免以后被顺手改回去。
 *
 * 读入后统一换行：Windows 工作区（core.autocrlf）里是多行选择器 `,\r\n`，
 * 而下面的断言按 `\n` 拼多行选择器；不归一化的话同一份文件在 Windows 上必挂。
 */
const css = readFileSync("src/styles/app.css", "utf8").replace(/\r\n/g, "\n");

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
    expectDecls(".mobile-export__inner", "width: min(860px, 100%)");
    expectDecls(".mobile-export__layout", "margin-top: 28px");
  });

  it("内容卡片：描边取开关安静态同一个色，容器查询挂在卡片上", () => {
    const surface = rule(".mobile-export__surface");
    expect(surface).toContain("border: 1px solid var(--line-strong)");
    expect(surface).toContain("border-radius: var(--r-md)");
    expect(surface).toContain("background: var(--card)");
    // 页脚（归属句）下方的内边距收到 16，与它上方分割线下的 padding-top 同值。
    expect(surface).toContain("padding: 28px 28px 16px");
    // 容器查询必须量卡片的内容盒：挂在外层会被卡片内边距骗宽，两栏换排点就偏了。
    expect(surface).toContain("container-type: inline-size");
    expect(rule(".mobile-export__inner")).not.toContain("container-type");
    // 返回 / 问 AI 在卡片外，靠同值横向内边距与卡片内容对齐成一条左边界。
    expectDecls(".mobile-export__topbar", "padding: 0 28px");
  });

  it("归属句上方一条分割线，与上面的内容分开", () => {
    expectDecls(
      ".mobile-export__attribution",
      "border-top: 1px solid var(--hair)",
      "padding-top: 16px",
    );
  });

  it("复制链接只在自己上方留 4：上面已有侧栏间距与标题的兄弟外边距", () => {
    expectDecls(".mobile-export__actions", "margin-top: 4px");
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
    // 两栏等高居中：右栏比左栏矮时别吊在顶上。
    expect(layout).toContain("align-items: center");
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
    // 没有码时码位整个不渲染，所以不再有「透明占位」那条规则。
    expect(hasRule(".mobile-export__qr.is-empty")).toBe(false);
  });

  it("① 每个平台一张卡并排；安全句在右列动作行下方，不再单独对齐码宽", () => {
    expectDecls(".mobile-export__platforms", "gap: 24px");
    expectDecls(
      ".mobile-export__platform",
      "flex-direction: column",
      "align-items: center",
    );
    // 父级 .mobile-export__side 已有 8px gap：外边距留在 0，不能叠加。
    expectDecls(".mobile-export__security", "margin: 0", "font-size: 13px");
    // 两条文案（链接 / 文件）是一组小字，行距收紧。
    expectDecls(".mobile-export__security p", "margin: 0");
    expectDecls(".mobile-export__security p + p", "margin-top: 2px");
    // 导入块不靠 flex-wrap 折行：窄时由右列容器查询改成竖排。
    expect(rule(".mobile-export__import")).not.toContain("flex-wrap");
    // 码 200 定高、说明更矮：说明相对码垂直居中，不顶在上边。
    expectDecls(".mobile-export__import", "align-items: center");
  });

  it("下载入口：标题行右侧的触发项，卡片悬停 / 点击才出现", () => {
    expectDecls(
      ".mobile-export__app-head",
      "display: flex",
      "justify-content: space-between",
      "margin-bottom: 16px",
    );
    // 卡片是触发项的兄弟（同一盒子），鼠标移进去不算离开，才点得到下载链接。
    expectDecls(".mobile-export__download", "position: relative");
    expectDecls(
      ".mobile-export__download-card",
      "position: absolute",
      "right: 0",
      "border: 1px solid var(--line-strong)",
      "background: var(--card)",
    );
  });

  it("右列窄于 320：下载卡的码竖排，卡片跟着收窄", () => {
    // 容器查询用「区块开头 → 下一个 @media」切片：按第一个 } 抓会漏掉区块里的第二条规则。
    const start = css.indexOf("@container (max-width: 320px)");
    expect(start, "缺少窄容器查询").toBeGreaterThan(-1);
    const seg = css.slice(start, css.indexOf("@media (max-width: 760px)"));
    expect(seg).toContain(".mobile-export__download-card {");
    expect(seg).toContain("padding: 12px");
    expect(seg).toContain(".mobile-export__platforms {");
    expect(seg).toContain("flex-direction: column");
    expect(seg).toContain("gap: 16px");
  });

  it("内容 ≤459 回退：整宽竖列表 + 详情上下排；右列 <520 导入竖排", () => {
    const fallback = [
      ...css.matchAll(/@container \(max-width: 459px\) \{([\s\S]*?)\n\}/g),
    ].map((match) => match[1]);
    expect(fallback).toHaveLength(1);
    const list = fallback[0];

    expect(list).toContain(".mobile-export__layout {");
    expect(list).toContain("display: block");
    // 回退不再把选项压成 chip：列表沿用基础竖排样式。
    expect(list).not.toContain(".mobile-export__apps");
    expect(list).not.toContain(".mobile-export__app-row");
    expect(list).not.toContain("flex-wrap");
    expect(list).toContain(".mobile-export__panel {");
    expect(list).toContain("margin-top: 20px");
    // 竖列表外观：48px 行高 + 行间分隔线，选中左竖条也在基础规则里。
    expectDecls(
      ".mobile-export__apps",
      "display: flex",
      "flex-direction: column",
      "border: 1px solid var(--hair)",
      "border-radius: var(--r-md)",
    );
    expectDecls(".mobile-export__app-row", "min-height: 48px");
    expectDecls(
      ".mobile-export__app-row + .mobile-export__app-row",
      "border-top: 1px solid var(--hair)",
    );

    const narrow = [
      ...css.matchAll(/@container \(max-width: 519px\) \{([\s\S]*?)\n\}/g),
    ].map((match) => match[1]);
    expect(narrow).toHaveLength(1);
    const panel = narrow[0];

    expect(panel).toContain(".mobile-export__import {");
    expect(panel).toContain("flex-direction: column");
    // 460–519 时右栏只有约 232–291px：标题行可折行，右侧入口让位不撑宽。
    expect(panel).toContain(".mobile-export__app-head {");
    expect(panel).toContain("flex-wrap: wrap");
    expect(panel).toContain("row-gap: 4px");
    expect(panel).toContain(
      ".mobile-export__app-head > :not(.mobile-export__app-title) {",
    );
    // 没有 trailing 的标题行（兜底项）不能被推开。
    expect(panel).not.toContain(":last-child");
    expect(panel).toContain("margin-left: auto");
    expect(panel).toContain(".mobile-export__link,");
    expect(panel).toContain(".mobile-export__download {");
    expect(panel).toContain("flex-shrink: 1");
    expect(panel).toContain("min-width: 0");
    // 右栏宽度块不碰列表：选择器布局只在 459 回退块里处理。
    expect(panel).not.toContain(".mobile-export__apps");
    expect(panel).not.toContain(".mobile-export__app-row");
    // 竖排后栏距变成码与说明之间的竖向间距：24 太散，收到 12。
    expect(panel).toContain("gap: 12px");
    expect(panel).toContain("min-width: 0");
    expect(panel).toContain("width: min(200px, 100%)");
    // 竖排下码居中，说明与按钮跟着走同一条中心线；没有码的行（--link）保持左对齐。
    expect(panel).toContain(
      ".mobile-export__import:not(.mobile-export__import--link) .mobile-export__side {",
    );
    expect(panel).toContain("text-align: center");
    expect(panel).toContain("justify-content: center");
    // 安全段已在右列内，不再需要跟导入块并列的相邻选择器。
    expect(panel).not.toContain(".mobile-export__security");
    // 复制链接与码共一条中轴：两侧等宽 1fr 把它挤到正中，右边那组排第三列不参与居中。
    expect(panel).toContain("grid-template-columns: 1fr auto 1fr");
    expect(panel).toContain(".mobile-export__action-beside {");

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
