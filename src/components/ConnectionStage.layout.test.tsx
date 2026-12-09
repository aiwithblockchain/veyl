/** @vitest-environment jsdom */
// @ts-expect-error 测试跑在 Node 里；项目 tsconfig 只带浏览器类型（vite/client），没有 @types/node。
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

/**
 * jsdom 不加载样式表，版式只能从源文件断言：
 * 节点区自己滚动，滚动条会把节点卡挤得比上方 Hero 窄一条滚动条。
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

describe("连接舞台：节点区滚动条不吃版心", () => {
  it("滚动条实占宽度只写一处，全局滚动条引用它", () => {
    expectDecls(":root", "--scrollbar-w: 10px");
    expectDecls(
      "::-webkit-scrollbar",
      "width: var(--scrollbar-w)",
      "height: var(--scrollbar-w)",
    );
  });

  it("节点区滚动条常驻、向右借同一条宽：有无滚动条都和 Hero 同宽", () => {
    // 不能用 scrollbar-gutter: stable —— WebKit（App 的 WKWebView）不为自定义滚动条留位，
    // 只在 Chromium 生效；那样短列表（默认的「我的服务器」）会窄/宽差一条滚动条。
    expectDecls(
      ".stage-content",
      "overflow-y: scroll",
      "margin-right: calc(var(--scrollbar-w) * -1)",
    );
  });
});

describe("自定义节点组：添加节点 / 添加订阅用主题红", () => {
  it("两处动作给 --link、hover 深一档；基类本身仍是灰", () => {
    expectDecls(".stage-group-head__action--add", "color: var(--link)");
    expectDecls(
      ".stage-group-head__action--add:hover:not(:disabled)",
      "color: var(--link-hover)",
    );
    // 修饰类只加在「添加节点 / 添加订阅」上：同组的「刷新」与免费组的「关闭」仍走基类的灰。
    expectDecls(".stage-group-head__action", "color: var(--ink-3)");
  });
});
