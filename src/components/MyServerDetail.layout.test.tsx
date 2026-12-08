/** @vitest-environment jsdom */
// @ts-expect-error 测试跑在 Node 里；项目 tsconfig 只带浏览器类型（vite/client），没有 @types/node。
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

/**
 * jsdom 不加载样式表，版式只能从源文件断言：
 * 事实区的复制按钮只剩图标，宽度、居中与状态色全靠样式撑 —— 组件里没有文字兜底。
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

describe("服务器详情：就地复制按钮只剩图标", () => {
  it("方按钮：内边距让给宽度，图标居中", () => {
    expectDecls(
      ".copy-btn--icon",
      "justify-content: center",
      "gap: 0",
      "width: 26px",
      "padding: 0",
    );
  });

  it("与所在行的其它按钮同高（.copy-btn 的 26px）", () => {
    expectDecls(".copy-btn", "height: 26px");
  });

  it("成功转绿、失败转红，描边跟着图标走", () => {
    expectDecls(
      '.copy-btn--icon[data-state="copied"]',
      "border-color: currentColor",
      "color: var(--green)",
    );
    expectDecls(
      '.copy-btn--icon[data-state="failed"]',
      "border-color: currentColor",
      "color: var(--red)",
    );
  });
});
