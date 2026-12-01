/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MyServerLoginTicket } from "../agent/bridge";
import { MyServerLogin } from "./MyServerLogin";

type StartFn = (email: string) => Promise<MyServerLoginTicket>;
type VerifyFn = (email: string, code: string, referralCode?: string) => Promise<unknown>;

function setup(onStart: StartFn, onVerify: VerifyFn = vi.fn(async () => undefined)) {
  const onCancel = vi.fn();
  render(<MyServerLogin onStart={onStart} onVerify={onVerify} onCancel={onCancel} />);
  const dialog = screen.getByRole("dialog", { name: "登录我的服务器" });
  fireEvent.change(within(dialog).getByLabelText("邮箱"), {
    target: { value: "me@example.com" },
  });
  return { dialog, onCancel };
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("登录弹窗", () => {
  it("发码遇到 email_cooldown：直接进入验证码步骤并倒计时", async () => {
    const onStart = vi.fn<StartFn>().mockRejectedValue({
      code: "RATE_LIMITED",
      message: "发码太频繁。",
      details: { reason: "email_cooldown", retry_after_seconds: 42 },
      retryable: true,
    });
    const { dialog } = setup(onStart);

    fireEvent.click(within(dialog).getByRole("button", { name: "发送验证码" }));

    expect(await within(dialog).findByLabelText("验证码")).toBeTruthy();
    expect(
      within(dialog).getByText(/验证码已发送，请查收邮箱/),
    ).toBeTruthy();
    expect(within(dialog).queryByText("刚发过验证码。")).toBeNull();
    expect(within(dialog).queryByRole("alert")).toBeNull();
    const resend = within(dialog).getByRole("button", { name: "42 秒后可重发" });
    expect((resend as HTMLButtonElement).disabled).toBe(true);
  });

  it("邀请码默认收起：点「有邀请码？」才出现输入框", () => {
    const { dialog } = setup(vi.fn<StartFn>());
    expect(within(dialog).queryByLabelText("邀请码")).toBeNull();

    const toggle = within(dialog).getByRole("button", { name: "有邀请码？" });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle);

    expect(within(dialog).getByLabelText("邀请码")).toBeTruthy();
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
  });

  it("展开后焦点落到邀请码输入框，按钮改为收起", () => {
    const { dialog } = setup(vi.fn<StartFn>());
    const emailInput = within(dialog).getByLabelText("邮箱");
    emailInput.focus();

    fireEvent.click(within(dialog).getByRole("button", { name: "有邀请码？" }));

    const input = within(dialog).getByLabelText("邀请码");
    expect(document.activeElement).toBe(input);
    // 状态要看得出来：展开后同一个按钮变成「收起邀请码」。
    expect(within(dialog).getByRole("button", { name: "收起邀请码" })).toBeTruthy();
    expect(within(dialog).queryByRole("button", { name: "有邀请码？" })).toBeNull();
  });

  it("邮箱说明紧跟邮箱框，邀请码提示不夹在中间", () => {
    const { dialog } = setup(vi.fn<StartFn>());
    fireEvent.click(within(dialog).getByRole("button", { name: "有邀请码？" }));

    const emailInput = within(dialog).getByLabelText("邮箱");
    const emailHint = within(dialog).getByText("发一个 6 位验证码到这个邮箱。");
    const referralHint = within(dialog).getByText(/各得首充金额的 10%/);
    const referralInput = within(dialog).getByLabelText("邀请码");

    // 邮箱提示在邮箱框与邀请码入口之间；邀请码提示在邀请码框之后。
    expect(
      emailInput.compareDocumentPosition(emailHint) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(
      emailHint.compareDocumentPosition(referralInput) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(
      referralInput.compareDocumentPosition(referralHint) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
  });

  it("邀请码只随验证码提交，不随发码提交；切步骤再退回仍保留", async () => {
    const onStart = vi.fn<StartFn>().mockResolvedValue({ sent: true, cooldown_seconds: 60 });
    const onVerify = vi.fn<VerifyFn>().mockResolvedValue(undefined);
    const { dialog } = setup(onStart, onVerify);

    fireEvent.click(within(dialog).getByRole("button", { name: "有邀请码？" }));
    fireEvent.change(within(dialog).getByLabelText("邀请码"), {
      target: { value: " ref_abc234de " },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "发送验证码" }));
    await waitFor(() => expect(onStart).toHaveBeenCalledWith("me@example.com"));

    fireEvent.change(await within(dialog).findByLabelText("验证码"), {
      target: { value: "123456" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "登录" }));
    await waitFor(() =>
      expect(onVerify).toHaveBeenCalledWith("me@example.com", "123456", "ref_abc234de"),
    );

    fireEvent.click(within(dialog).getByRole("button", { name: "换一个邮箱" }));
    await waitFor(() => {
      const input = within(dialog).getByLabelText("邀请码") as HTMLInputElement;
      expect(input.value).toBe(" ref_abc234de ");
    });
  });

  it("不填邀请码时验证码照常提交", async () => {
    const onStart = vi.fn<StartFn>().mockResolvedValue({ sent: true, cooldown_seconds: 60 });
    const onVerify = vi.fn<VerifyFn>().mockResolvedValue(undefined);
    const { dialog } = setup(onStart, onVerify);

    fireEvent.click(within(dialog).getByRole("button", { name: "发送验证码" }));
    fireEvent.change(await within(dialog).findByLabelText("验证码"), {
      target: { value: "123456" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "登录" }));

    await waitFor(() =>
      expect(onVerify).toHaveBeenCalledWith("me@example.com", "123456", undefined),
    );
  });

  it("code_expired：留在验证码步骤，提示重新发送", async () => {
    const onStart = vi.fn<StartFn>().mockResolvedValue({ sent: true, cooldown_seconds: 60 });
    const onVerify = vi.fn<VerifyFn>().mockRejectedValue({
      code: "PRECONDITION_FAILED",
      message: "验证码过期了。",
      details: { reason: "code_expired" },
      retryable: false,
    });
    const { dialog } = setup(onStart, onVerify);

    fireEvent.click(within(dialog).getByRole("button", { name: "发送验证码" }));
    fireEvent.change(await within(dialog).findByLabelText("验证码"), {
      target: { value: "123456" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "登录" }));

    expect(await within(dialog).findByText(/验证码已过期，重新发送/)).toBeTruthy();
    expect(within(dialog).getByLabelText("验证码")).toBeTruthy();
    expect(within(dialog).queryByLabelText("邮箱")).toBeNull();
    expect(within(dialog).getByRole("button", { name: /后可重发/ })).toBeTruthy();
  });

  it("退回邮箱步骤后倒数继续，归零后可再次发送", async () => {
    vi.useFakeTimers();
    try {
      const onStart = vi.fn<StartFn>().mockResolvedValue({
        sent: true,
        cooldown_seconds: 19,
      });
      const { dialog } = setup(onStart);

      await act(async () => {
        fireEvent.click(
          within(dialog).getByRole("button", { name: "发送验证码" }),
        );
      });
      expect(within(dialog).getByLabelText("验证码")).toBeTruthy();

      // 退回邮箱步骤：倒数不该冻住。
      fireEvent.click(
        within(dialog).getByRole("button", { name: "换一个邮箱" }),
      );
      expect(
        within(dialog).getByRole("button", { name: "19 秒后可重发" }),
      ).toBeTruthy();

      act(() => {
        vi.advanceTimersByTime(1000);
      });
      expect(
        within(dialog).getByRole("button", { name: "18 秒后可重发" }),
      ).toBeTruthy();

      // 每一拍更新一次状态，链上的新定时器才会继续排进来。
      for (let i = 0; i < 18; i += 1) {
        act(() => {
          vi.advanceTimersByTime(1000);
        });
      }
      const send = within(dialog).getByRole("button", { name: "发送验证码" });
      expect((send as HTMLButtonElement).disabled).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("设备身份对不上", () => {
  it("诚实说明需要重新注册，并提供入口；成功后提示再点一次登录", async () => {
    const onStart = vi.fn<StartFn>().mockResolvedValue({ sent: true, cooldown_seconds: 60 });
    const onVerify = vi.fn<VerifyFn>().mockRejectedValue({
      code: "PRECONDITION_FAILED",
      message: "设备对不上。",
      details: { reason: "device_mismatch" },
      retryable: false,
    });
    const onReRegister = vi.fn(async () => true);
    render(
      <MyServerLogin
        onStart={onStart}
        onVerify={onVerify}
        onReRegister={onReRegister}
        onCancel={vi.fn()}
      />,
    );

    fireEvent.change(screen.getByLabelText("邮箱"), {
      target: { value: "me@example.com" },
    });
    fireEvent.click(screen.getByRole("button", { name: "发送验证码" }));
    fireEvent.change(await screen.findByLabelText("验证码"), {
      target: { value: "123456" },
    });
    fireEvent.click(screen.getByRole("button", { name: "登录" }));

    expect(await screen.findByText("这台设备的身份对不上。")).toBeTruthy();
    expect(
      screen.getByText("需要重新注册设备；账户和服务器都还在。"),
    ).toBeTruthy();
    expect(screen.queryByText(/稍后再点「登录」/)).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "重新注册设备" }));
    await waitFor(() => expect(onReRegister).toHaveBeenCalledTimes(1));
    expect(
      await screen.findByText(/设备已重新注册，再点一次「登录」/),
    ).toBeTruthy();
  });

  it("重新注册失败时如实回报，不说成功", async () => {
    const onStart = vi.fn<StartFn>().mockResolvedValue({ sent: true, cooldown_seconds: 60 });
    const onVerify = vi.fn<VerifyFn>().mockRejectedValue({
      code: "PRECONDITION_FAILED",
      message: "设备对不上。",
      details: { reason: "device_mismatch" },
      retryable: false,
    });
    const onReRegister = vi.fn(async () => false);
    render(
      <MyServerLogin
        onStart={onStart}
        onVerify={onVerify}
        onReRegister={onReRegister}
        onCancel={vi.fn()}
      />,
    );

    fireEvent.change(screen.getByLabelText("邮箱"), {
      target: { value: "me@example.com" },
    });
    fireEvent.click(screen.getByRole("button", { name: "发送验证码" }));
    fireEvent.change(await screen.findByLabelText("验证码"), {
      target: { value: "123456" },
    });
    fireEvent.click(screen.getByRole("button", { name: "登录" }));
    await screen.findByText("这台设备的身份对不上。");

    fireEvent.click(screen.getByRole("button", { name: "重新注册设备" }));
    expect(await screen.findByText("没能重新注册设备。")).toBeTruthy();
    expect(screen.queryByText(/设备已重新注册/)).toBeNull();
  });
});

describe("设备被停用", () => {
  it("说明重新登录会重新注册，并给「重新注册设备」入口", async () => {
    const onStart = vi.fn<StartFn>().mockResolvedValue({ sent: true, cooldown_seconds: 60 });
    const onVerify = vi.fn<VerifyFn>().mockRejectedValue({
      code: "PERMISSION_DENIED",
      message: "这台设备已被停用",
      details: { reason: "device_revoked" },
      retryable: false,
    });
    const onReRegister = vi.fn(async () => true);
    render(
      <MyServerLogin
        onStart={onStart}
        onVerify={onVerify}
        onReRegister={onReRegister}
        onCancel={vi.fn()}
      />,
    );

    fireEvent.change(screen.getByLabelText("邮箱"), {
      target: { value: "me@example.com" },
    });
    fireEvent.click(screen.getByRole("button", { name: "发送验证码" }));
    fireEvent.change(await screen.findByLabelText("验证码"), {
      target: { value: "123456" },
    });
    fireEvent.click(screen.getByRole("button", { name: "登录" }));

    expect(
      await screen.findByText("这台设备已被停用。"),
    ).toBeTruthy();
    expect(screen.getByRole("button", { name: "重新注册设备" })).toBeTruthy();
    expect(screen.queryByText(/稍后再试/)).toBeNull();
    expect(screen.queryByText(/换一台设备/)).toBeNull();
  });
});
