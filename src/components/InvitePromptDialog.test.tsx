/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ComponentProps } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { InvitePromptDialog } from "./InvitePromptDialog";

afterEach(cleanup);

function renderDialog(over: Partial<ComponentProps<typeof InvitePromptDialog>> = {}) {
  const props: ComponentProps<typeof InvitePromptDialog> = {
    open: true,
    onSkip: vi.fn(),
    onSubmit: vi.fn(),
    onClose: vi.fn(),
    ...over,
  };
  return { props, view: render(<InvitePromptDialog {...props} />) };
}

describe("邀请码小对话框", () => {
  it("打开时渲染标题、说明、输入框与两个按钮", () => {
    renderDialog();
    expect(
      screen.getByRole("dialog", { name: "有好友的邀请码吗？" }),
    ).toBeTruthy();
    expect(
      screen.getByText("付款成功后，你的余额会多 $0.30（够最低档用 1 天）。"),
    ).toBeTruthy();
    expect(screen.getByRole("textbox", { name: "邀请码" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "跳过，直接支付" })).toBeTruthy();
    expect(
      screen.getByRole("button", { name: "使用邀请码并支付" }),
    ).toBeTruthy();
  });

  it("打开时焦点在输入框", () => {
    renderDialog();
    expect(document.activeElement).toBe(
      screen.getByRole("textbox", { name: "邀请码" }),
    );
  });

  it("输入为空时提交禁用；回车提交会 trim 后回调", () => {
    const { props } = renderDialog();
    const submit = screen.getByRole("button", {
      name: "使用邀请码并支付",
    }) as HTMLButtonElement;
    expect(submit.disabled).toBe(true);

    const input = screen.getByRole("textbox", { name: "邀请码" });
    fireEvent.change(input, { target: { value: " ref_x " } });
    expect(submit.disabled).toBe(false);

    fireEvent.submit(input.closest("form") as HTMLFormElement);
    expect(props.onSubmit).toHaveBeenCalledWith("ref_x");
  });

  it("busy 时提交禁用并标 aria-busy，输入框只读，跳过也禁用", () => {
    const { props, view } = renderDialog({ busy: true });
    fireEvent.change(screen.getByRole("textbox", { name: "邀请码" }), {
      target: { value: "ref_x" },
    });
    const submit = screen.getByRole("button", {
      name: "使用邀请码并支付",
    }) as HTMLButtonElement;
    expect(submit.disabled).toBe(true);
    expect(submit.getAttribute("aria-busy")).toBe("true");
    expect(
      (screen.getByRole("textbox", { name: "邀请码" }) as HTMLInputElement)
        .readOnly,
    ).toBe(true);
    expect(
      (screen.getByRole("button", { name: "跳过，直接支付" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
    expect(
      (
        screen.getByRole("checkbox", { name: "下次不再提醒" }) as HTMLInputElement
      ).disabled,
    ).toBe(true);

    // 提交中不许关：Esc、背景点击、关闭按钮都无效。
    const close = screen.getByRole("button", { name: "关闭" }) as HTMLButtonElement;
    expect(close.disabled).toBe(true);
    fireEvent.keyDown(window, { key: "Escape" });
    fireEvent.mouseDown(view.container.querySelector(".modal-backdrop") as HTMLElement);
    expect(props.onClose).not.toHaveBeenCalled();
  });

  it("错误在输入框下方以 alert 显示", () => {
    renderDialog({ error: "invalid" });
    expect(screen.getByRole("alert").textContent).toBe("邀请码无效，请检查后重试。");
  });

  it("限流错误显示对应文案", () => {
    renderDialog({ error: "tooMany" });
    expect(screen.getByRole("alert").textContent).toBe("操作太频繁，稍后再试。");
  });

  it("Escape 触发 onClose", () => {
    const { props } = renderDialog();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(props.onClose).toHaveBeenCalledTimes(1);
  });

  it("点跳过触发 onSkip，默认不带「不再提醒」", () => {
    const { props } = renderDialog();
    fireEvent.click(screen.getByRole("button", { name: "跳过，直接支付" }));
    expect(props.onSkip).toHaveBeenCalledWith(false);
  });

  it("勾上「下次不再提醒」再跳过，onSkip 带上 true；重开恢复未勾选", () => {
    const { props, view } = renderDialog();
    const never = screen.getByRole("checkbox", {
      name: "下次不再提醒",
    }) as HTMLInputElement;
    expect(never.checked).toBe(false);

    fireEvent.click(never);
    fireEvent.click(screen.getByRole("button", { name: "跳过，直接支付" }));
    expect(props.onSkip).toHaveBeenCalledWith(true);

    // 关掉再开：记忆由父层决定，弹层自己的勾选回到默认。
    view.rerender(<InvitePromptDialog {...props} open={false} />);
    view.rerender(<InvitePromptDialog {...props} open />);
    expect(
      (
        screen.getByRole("checkbox", {
          name: "下次不再提醒",
        }) as HTMLInputElement
      ).checked,
    ).toBe(false);
  });
});
