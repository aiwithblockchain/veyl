/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MyServerLoginTicket } from "../agent/bridge";
import { MyServerLogin } from "./MyServerLogin";

type StartFn = (email: string) => Promise<MyServerLoginTicket>;
type VerifyFn = (email: string, code: string) => Promise<unknown>;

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

    const code = await within(dialog).findByLabelText("验证码");
    expect(code).toBeTruthy();
    expect(
      within(dialog).getByText(/验证码已发送，请查收邮箱/),
    ).toBeTruthy();
    expect(code.getAttribute("aria-invalid")).toBeNull();
    expect(
      document.getElementById(code.getAttribute("aria-describedby") ?? "")?.textContent,
    ).toContain("验证码已发送，请查收邮箱。");
    expect(within(dialog).queryByText("刚发过验证码。")).toBeNull();
    expect(within(dialog).queryByRole("alert")).toBeNull();
    const resend = within(dialog).getByRole("button", { name: "42 秒后可重发" });
    expect((resend as HTMLButtonElement).disabled).toBe(true);
  });

  it("登录弹层没有邀请码入口", () => {
    const { dialog } = setup(vi.fn<StartFn>());
    // 文本入口、输入框、指向邀请码容器的 aria-controls / id 都不该存在。
    expect(within(dialog).queryByRole("button", { name: "有邀请码？" })).toBeNull();
    expect(within(dialog).queryByText("有邀请码？")).toBeNull();
    expect(within(dialog).queryByLabelText("邀请码")).toBeNull();
    expect(dialog.querySelector("[aria-controls='myservers-login-referral']")).toBeNull();
    expect(dialog.querySelector("#myservers-login-referral")).toBeNull();
  });

  it("初始焦点在邮箱输入框，Tab/Shift+Tab 在弹窗内循环", () => {
    render(
      <MyServerLogin
        onStart={vi.fn<StartFn>()}
        onVerify={vi.fn<VerifyFn>()}
        onCancel={vi.fn()}
      />,
    );
    const dialog = screen.getByRole("dialog", { name: "登录我的服务器" });
    const email = within(dialog).getByLabelText("邮箱");
    const close = within(dialog).getByRole("button", { name: "关闭" });
    const send = within(dialog).getByRole("button", { name: "发送验证码" });
    expect(document.activeElement).toBe(email);

    send.focus();
    fireEvent.keyDown(document, { key: "Tab" });
    expect(document.activeElement).toBe(close);
    expect(dialog.contains(document.activeElement)).toBe(true);

    fireEvent.keyDown(document, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(send);
    expect(dialog.contains(document.activeElement)).toBe(true);
  });

  it("发码进入验证码步骤后焦点在验证码输入框，退回后焦点回邮箱", async () => {
    const onStart = vi.fn<StartFn>().mockResolvedValue({
      sent: true,
      cooldown_seconds: 60,
    });
    const { dialog } = setup(onStart);

    fireEvent.click(within(dialog).getByRole("button", { name: "发送验证码" }));
    const code = await within(dialog).findByLabelText("验证码");
    expect(document.activeElement).toBe(code);

    fireEvent.click(within(dialog).getByRole("button", { name: "换一个邮箱" }));
    expect(document.activeElement).toBe(within(dialog).getByLabelText("邮箱"));
  });

  it("Esc 关闭并归还焦点；组合态 Esc 不调用 onCancel", () => {
    const opener = document.createElement("button");
    opener.textContent = "打开登录";
    document.body.appendChild(opener);
    opener.focus();
    const onCancel = vi.fn();
    const { unmount } = render(
      <MyServerLogin
        onStart={vi.fn<StartFn>()}
        onVerify={vi.fn<VerifyFn>()}
        onCancel={onCancel}
      />,
    );
    try {
      const dialog = screen.getByRole("dialog", { name: "登录我的服务器" });
      expect(document.activeElement).toBe(
        within(dialog).getByLabelText("邮箱"),
      );

      fireEvent.keyDown(window, { key: "Escape", keyCode: 229 });
      expect(onCancel).not.toHaveBeenCalled();

      fireEvent.keyDown(window, { key: "Escape" });
      expect(onCancel).toHaveBeenCalledTimes(1);

      unmount();
      expect(document.activeElement).toBe(opener);
    } finally {
      opener.remove();
    }
  });

  it("busy 时 Esc 不关闭", async () => {
    let release!: (ticket: MyServerLoginTicket) => void;
    const onStart: StartFn = () =>
      new Promise<MyServerLoginTicket>((resolve) => {
        release = resolve;
      });
    const { dialog, onCancel } = setup(onStart);
    fireEvent.click(within(dialog).getByRole("button", { name: "发送验证码" }));
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onCancel).not.toHaveBeenCalled();
    await act(async () => {
      release({ sent: true, cooldown_seconds: 60 });
    });
  });

  it("验证码提交只带邮箱和码", async () => {
    const onStart = vi.fn<StartFn>().mockResolvedValue({ sent: true, cooldown_seconds: 60 });
    const onVerify = vi.fn<VerifyFn>().mockResolvedValue(undefined);
    const { dialog } = setup(onStart, onVerify);

    fireEvent.click(within(dialog).getByRole("button", { name: "发送验证码" }));
    fireEvent.change(await within(dialog).findByLabelText("验证码"), {
      target: { value: "123456" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "登录" }));

    await waitFor(() => expect(onVerify).toHaveBeenCalledWith("me@example.com", "123456"));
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

describe("登录字段错误关联", () => {
  it("无错误时输入框不标 aria-invalid，aria-describedby 指向当前提示", async () => {
    const onStart = vi.fn<StartFn>().mockResolvedValue({ sent: true, cooldown_seconds: 60 });
    const { dialog } = setup(onStart);

    const email = within(dialog).getByLabelText("邮箱");
    expect(email.getAttribute("aria-invalid")).toBeNull();
    const emailHint = document.getElementById(email.getAttribute("aria-describedby") ?? "");
    expect(emailHint?.textContent).toBe("发一个 6 位验证码到这个邮箱。");

    fireEvent.click(within(dialog).getByRole("button", { name: "发送验证码" }));
    const code = await within(dialog).findByLabelText("验证码");
    expect(code.getAttribute("aria-invalid")).toBeNull();
    const codeHint = document.getElementById(code.getAttribute("aria-describedby") ?? "");
    expect(codeHint?.textContent).toBe("验证码已发到 me@example.com。");
  });

  it("邮箱提交失败时关联邮箱错误，进入验证码步骤后不沿用", async () => {
    const onStart = vi.fn<StartFn>().mockResolvedValue({ sent: true, cooldown_seconds: 60 });
    const { dialog } = setup(onStart);
    const email = within(dialog).getByLabelText("邮箱");

    fireEvent.change(email, { target: { value: "not-an-email" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "发送验证码" }));

    expect(email.getAttribute("aria-invalid")).toBe("true");
    const error = within(dialog).getByRole("alert");
    expect(error.textContent).toBe("邮箱格式不对。");
    expect(error.id).toBeTruthy();
    const describedIds = (email.getAttribute("aria-describedby") ?? "").split(/\s+/);
    expect(describedIds).toContain(error.id);
    expect(
      describedIds.map((id) => document.getElementById(id)?.textContent),
    ).toContain("检查一下地址，再点「发送验证码」。");
    expect(onStart).not.toHaveBeenCalled();

    fireEvent.change(email, { target: { value: "me@example.com" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "发送验证码" }));
    const code = await within(dialog).findByLabelText("验证码");
    expect(code.getAttribute("aria-invalid")).toBeNull();
    expect(code.getAttribute("aria-describedby")).not.toContain(error.id);
    expect(
      document.getElementById(code.getAttribute("aria-describedby") ?? "")?.textContent,
    ).toBe("验证码已发到 me@example.com。");
  });

  it("验证码提交失败时关联验证码错误，重试和换邮箱后状态复位", async () => {
    const onStart = vi.fn<StartFn>().mockResolvedValue({ sent: true, cooldown_seconds: 60 });
    const onVerify = vi
      .fn<VerifyFn>()
      .mockRejectedValueOnce({
        code: "PRECONDITION_FAILED",
        message: "验证码不对。",
        details: { reason: "code_invalid", attempts_remaining: 4 },
        retryable: false,
      })
      .mockResolvedValueOnce(undefined);
    const { dialog } = setup(onStart, onVerify);

    fireEvent.click(within(dialog).getByRole("button", { name: "发送验证码" }));
    const code = await within(dialog).findByLabelText("验证码");
    fireEvent.change(code, { target: { value: "123456" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "登录" }));

    const error = await within(dialog).findByRole("alert");
    expect(error.textContent).toBe("验证码不对。");
    expect(error.id).toBeTruthy();
    expect(code.getAttribute("aria-invalid")).toBe("true");
    const describedIds = (code.getAttribute("aria-describedby") ?? "").split(/\s+/);
    expect(describedIds).toContain(error.id);
    expect(
      describedIds.map((id) => document.getElementById(id)?.textContent),
    ).toContain("还可以试 4 次。");

    fireEvent.change(code, { target: { value: "654321" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "登录" }));
    await waitFor(() => expect(onVerify).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(within(dialog).queryByRole("alert")).toBeNull());
    expect(code.getAttribute("aria-invalid")).toBeNull();
    expect(code.getAttribute("aria-describedby")).not.toContain(error.id);
    expect(
      document.getElementById(code.getAttribute("aria-describedby") ?? "")?.textContent,
    ).toBe("验证码已发到 me@example.com。");
    await waitFor(() =>
      expect(within(dialog).getByRole("button", { name: "登录" })).toBeTruthy(),
    );

    fireEvent.click(within(dialog).getByRole("button", { name: "换一个邮箱" }));
    const email = within(dialog).getByLabelText("邮箱");
    expect(email.getAttribute("aria-invalid")).toBeNull();
    expect(email.getAttribute("aria-describedby")).not.toContain(error.id);
    expect(
      document.getElementById(email.getAttribute("aria-describedby") ?? "")?.textContent,
    ).toBe("发一个 6 位验证码到这个邮箱。");
  });
});
