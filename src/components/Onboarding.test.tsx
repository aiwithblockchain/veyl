/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentBridge, DeepSeekKeyState } from "../agent/bridge";
import { setLanguage } from "../i18n";
import { Onboarding } from "./Onboarding";

afterEach(() => {
  cleanup();
  setLanguage("zh");
});

function stubMatchMedia(matches: boolean): () => void {
  const original = window.matchMedia;
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: vi.fn((query: string) => ({
      matches,
      media: query,
      onchange: null,
      addListener: vi.fn(),
      removeListener: vi.fn(),
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      dispatchEvent: vi.fn(),
    })),
  });
  return () => {
    if (original) {
      Object.defineProperty(window, "matchMedia", {
        configurable: true,
        writable: true,
        value: original,
      });
    } else {
      delete (window as unknown as Record<string, unknown>).matchMedia;
    }
  };
}

function makeBridge(): AgentBridge {
  return {
    mode: "mock",
    subscribe: vi.fn(() => () => {}),
    getDeepSeekKey: vi.fn(async () => ({
      masked: null,
      verified: false,
      validation: "unverified" as const,
    })),
    saveDeepSeekKey: vi.fn(
      async (): Promise<DeepSeekKeyState> => ({
        masked: "sk-****abcd",
        verified: true,
        validation: "ok" as const,
      }),
    ),
  } as unknown as AgentBridge;
}

describe("Onboarding 原生表单与输入法", () => {
  it("Key 表单：组合态回车被拦，普通回车不拦", () => {
    render(<Onboarding bridge={makeBridge()} onDone={() => {}} onSkip={() => {}} />);
    const input = screen.getByLabelText("DeepSeek API Key");

    expect(fireEvent.keyDown(input, { key: "Enter", keyCode: 229 })).toBe(false);
    expect(fireEvent.keyDown(input, { key: "Enter" })).toBe(true);
  });

  it("自定义服务商表单：同样", () => {
    render(<Onboarding bridge={makeBridge()} onDone={() => {}} onSkip={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: /使用其他 AI 服务/ }));
    const input = screen.getByLabelText("Base URL");

    expect(fireEvent.keyDown(input, { key: "Enter", keyCode: 229 })).toBe(false);
    expect(fireEvent.keyDown(input, { key: "Enter" })).toBe(true);
  });

  it("「我懂网络，不用 AI」触发 onSkip，不触发 onDone", () => {
    const onDone = vi.fn();
    const onSkip = vi.fn();
    render(
      <Onboarding bridge={makeBridge()} onDone={onDone} onSkip={onSkip} />,
    );

    fireEvent.click(screen.getByRole("button", { name: "我懂网络，不用 AI" }));

    expect(onSkip).toHaveBeenCalledTimes(1);
    expect(onDone).not.toHaveBeenCalled();
  });

  it("默认态说明在链接之后、跳过之前；自定义表单不加说明", () => {
    render(<Onboarding bridge={makeBridge()} onDone={() => {}} onSkip={() => {}} />);

    const hint = screen.getByText("不配置 AI 也能连接、切换节点、建服务器。");
    const divider = hint.previousElementSibling;
    expect(divider?.classList.contains("first-run__divider")).toBe(true);
    expect(divider?.getAttribute("aria-hidden")).toBe("true");
    expect(
      divider?.previousElementSibling?.classList.contains("first-run__links"),
    ).toBe(true);
    expect(hint.nextElementSibling?.classList.contains("first-run__skip")).toBe(
      true,
    );

    const skip = screen.getByRole("button", { name: "我懂网络，不用 AI" });
    expect(skip.closest(".first-run__links")).toBeNull();
    expect(skip.closest(".first-run__skip")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: /使用其他 AI 服务/ }));
    expect(
      screen.queryByText("不配置 AI 也能连接、切换节点、建服务器。"),
    ).toBeNull();
  });

  it("连接中的三点由真实请求决定，不会按固定时长自行结束", async () => {
    vi.useFakeTimers();
    let release: (state: DeepSeekKeyState) => void = () => {};
    const bridge = makeBridge();
    bridge.saveDeepSeekKey = vi.fn(
      () =>
        new Promise<DeepSeekKeyState>((resolve) => {
          release = resolve;
        }),
    );
    const onDone = vi.fn();
    render(<Onboarding bridge={bridge} onDone={onDone} onSkip={() => {}} />);

    fireEvent.change(screen.getByLabelText("DeepSeek API Key"), {
      target: { value: "sk-abcdefghijklmnopqrstuvwxyz" }, // check-secrets:allow 测试夹具：假令牌
    });
    fireEvent.click(screen.getByRole("button", { name: "保存并验证" }));

    const dots = () => document.querySelectorAll(".first-run__dots span");
    expect(dots()).toHaveLength(3);
    expect(screen.getByRole("button", { name: "校验中" })).toBeTruthy();

    // 时钟推进不会让等待态结束：它绑定的是请求，不是装饰循环。
    act(() => {
      vi.advanceTimersByTime(10_000);
    });
    expect(dots()).toHaveLength(3);
    expect(onDone).not.toHaveBeenCalled();

    await act(async () => {
      release({ masked: "sk-****wxyz", verified: true, validation: "ok" });
    });
    expect(onDone).toHaveBeenCalledTimes(1);
    expect(dots()).toHaveLength(0);
    vi.useRealTimers();
  });

  it("偏好减少动态：切换表单立即生效，不进入淡出态", () => {
    const restore = stubMatchMedia(true);
    try {
      render(<Onboarding bridge={makeBridge()} onDone={() => {}} onSkip={() => {}} />);
      fireEvent.click(screen.getByRole("button", { name: "使用其他 AI 服务" }));
      expect(
        screen.getByRole("button", { name: "← 使用 DeepSeek Key" }),
      ).toBeTruthy();
      expect(
        document
          .querySelector(".first-run__switcher")
          ?.classList.contains("is-fading"),
      ).toBe(false);
    } finally {
      restore();
    }
  });

  it("未减少动态：切换先淡出 160ms，再换表单并清掉淡出态", () => {
    vi.useFakeTimers();
    const restore = stubMatchMedia(false);
    try {
      render(<Onboarding bridge={makeBridge()} onDone={() => {}} onSkip={() => {}} />);
      const switcher = () => document.querySelector(".first-run__switcher");

      fireEvent.click(screen.getByRole("button", { name: "使用其他 AI 服务" }));
      expect(switcher()?.classList.contains("is-fading")).toBe(true);
      expect(
        screen.queryByRole("button", { name: "← 使用 DeepSeek Key" }),
      ).toBeNull();

      act(() => {
        vi.advanceTimersByTime(160);
      });
      expect(
        screen.getByRole("button", { name: "← 使用 DeepSeek Key" }),
      ).toBeTruthy();
      expect(switcher()?.classList.contains("is-fading")).toBe(true);

      act(() => {
        vi.advanceTimersByTime(20);
      });
      expect(switcher()?.classList.contains("is-fading")).toBe(false);
    } finally {
      restore();
      vi.useRealTimers();
    }
  });

  it("展开其他 AI 服务：Key 输入框收起，只留一个保存按钮", () => {
    render(<Onboarding bridge={makeBridge()} onDone={() => {}} onSkip={() => {}} />);

    fireEvent.click(screen.getByRole("button", { name: /使用其他 AI 服务/ }));

    expect(screen.queryByLabelText("DeepSeek API Key")).toBeNull();
    expect(screen.queryByRole("button", { name: /获取 Key/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /我懂网络/ })).toBeNull();
    expect(screen.getAllByRole("button", { name: "保存并验证" })).toHaveLength(1);

    fireEvent.click(screen.getByRole("button", { name: /使用 DeepSeek Key/ }));

    const input = screen.getByLabelText("DeepSeek API Key");
    expect(input).toBeTruthy();
    expect(screen.getByRole("button", { name: "保存并验证" })).toBeTruthy();
    expect(document.activeElement).toBe(input);
  });

  it("连接中显示三点，成功后交回 App", async () => {
    let release: (value: DeepSeekKeyState) => void = () => {};
    const bridge = makeBridge();
    bridge.saveDeepSeekKey = vi.fn(
      () =>
        new Promise<DeepSeekKeyState>((resolve) => {
          release = resolve;
        }),
    );
    const onDone = vi.fn();
    render(<Onboarding bridge={bridge} onDone={onDone} onSkip={() => {}} />);

    fireEvent.change(screen.getByLabelText("DeepSeek API Key"), {
      target: { value: "sk-test-123456" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存并验证" }));

    expect(screen.getByRole("button", { name: "校验中" })).toBeTruthy();
    expect(document.querySelectorAll(".first-run__dots span")).toHaveLength(3);

    release({ masked: "sk-****abcd", verified: true, validation: "ok" });
    await waitFor(() => expect(onDone).toHaveBeenCalled());
  });

  it("Key 格式不对：就地报错且不清空输入", () => {
    render(<Onboarding bridge={makeBridge()} onDone={() => {}} onSkip={() => {}} />);
    const input = screen.getByLabelText("DeepSeek API Key");

    fireEvent.change(input, { target: { value: "not-a-key" } });
    fireEvent.click(screen.getByRole("button", { name: "保存并验证" }));

    const error = screen.getByRole("alert");
    expect(error.textContent).toContain("sk- 开头");
    expect(input.getAttribute("aria-invalid")).toBe("true");
    expect(input.getAttribute("aria-describedby")).toBe(error.id);
    expect((input as HTMLInputElement).value).toBe("not-a-key");
  });

  it("服务商保存了但没成为当前 AI：停在首屏并保留表单", async () => {
    const bridge = makeBridge();
    const provider = {
      providerId: "prv_1",
      name: "my-model",
      protocol: "openai" as const,
      baseUrl: "https://api.example.com",
      model: "my-model",
      hasKey: true,
      isActive: false,
      isBuiltin: false,
    };
    bridge.llmProviderTest = vi.fn(async () => ({ ok: true, latencyMs: 120 }));
    bridge.llmProviderSave = vi.fn(async () => ({ ...provider }));
    bridge.llmProviderActivate = vi.fn(async () => {
      throw { code: "INTERNAL", message: "activate 没成功" };
    });
    bridge.llmProviderList = vi.fn(async () => ({
      providers: [{ ...provider }],
      activeProviderId: null,
    }));

    const onDone = vi.fn();
    render(<Onboarding bridge={bridge} onDone={onDone} onSkip={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: /使用其他 AI 服务/ }));
    fireEvent.change(screen.getByLabelText("Base URL"), {
      target: { value: "https://api.example.com" },
    });
    fireEvent.change(screen.getByLabelText("模型"), {
      target: { value: "my-model" },
    });
    fireEvent.change(screen.getByLabelText("API Key"), {
      target: { value: "sk-1234567890" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存并验证" }));

    const error = await screen.findByRole("alert");
    expect(error.textContent).toBe("已保存，但没能启用这个 AI 服务。请重试。");
    expect(error.id).toBe("first-run-custom-error");
    expect(document.activeElement).toBe(error);
    const baseUrl = screen.getByLabelText("Base URL") as HTMLInputElement;
    const model = screen.getByLabelText("模型") as HTMLInputElement;
    const apiKey = screen.getByLabelText("API Key") as HTMLInputElement;
    expect(baseUrl.getAttribute("aria-invalid")).toBeNull();
    expect(baseUrl.getAttribute("aria-describedby")).toBe("first-run-base-url-hint");
    expect(model.getAttribute("aria-invalid")).toBeNull();
    expect(model.getAttribute("aria-describedby")).toBe("first-run-model-hint");
    expect(apiKey.getAttribute("aria-invalid")).toBeNull();
    expect(apiKey.getAttribute("aria-describedby")).toBe("first-run-provider-key-hint");
    expect(onDone).not.toHaveBeenCalled();
    expect((screen.getByLabelText("模型") as HTMLInputElement).value).toBe(
      "my-model",
    );
    expect((screen.getByLabelText("API Key") as HTMLInputElement).value).toBe(
      "sk-1234567890",
    );
  });

  it("服务商测试失败：通用错误不误标任何字段", async () => {
    const bridge = makeBridge();
    bridge.llmProviderTest = vi.fn(async () => ({
      ok: false,
      latencyMs: null,
      error: "Key 无效或模型不存在。",
    }));
    const onDone = vi.fn();
    render(<Onboarding bridge={bridge} onDone={onDone} onSkip={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: /使用其他 AI 服务/ }));
    const baseUrl = screen.getByLabelText("Base URL") as HTMLInputElement;
    const model = screen.getByLabelText("模型") as HTMLInputElement;
    const apiKey = screen.getByLabelText("API Key") as HTMLInputElement;
    fireEvent.change(baseUrl, { target: { value: "https://api.example.com" } });
    fireEvent.change(model, { target: { value: "my-model" } });
    fireEvent.change(apiKey, { target: { value: "sk-123456" } });
    fireEvent.click(screen.getByRole("button", { name: "保存并验证" }));

    const error = await screen.findByRole("alert");
    expect(error.textContent).toBe("Key 无效或模型不存在。");
    expect(error.id).toBe("first-run-custom-error");
    expect(document.activeElement).toBe(error);
    expect(baseUrl.getAttribute("aria-invalid")).toBeNull();
    expect(baseUrl.getAttribute("aria-describedby")).toBe("first-run-base-url-hint");
    expect(model.getAttribute("aria-invalid")).toBeNull();
    expect(model.getAttribute("aria-describedby")).toBe("first-run-model-hint");
    expect(apiKey.getAttribute("aria-invalid")).toBeNull();
    expect(apiKey.getAttribute("aria-describedby")).toBe("first-run-provider-key-hint");
    expect(onDone).not.toHaveBeenCalled();
  });

  it("本机端点无 Key：保存后复核通过并交回 App", async () => {
    const bridge = makeBridge();
    const provider = {
      providerId: "prv_local",
      name: "llama",
      protocol: "openai" as const,
      baseUrl: "http://127.0.0.1:11434",
      model: "llama",
      hasKey: false,
      isActive: true,
      isBuiltin: false,
    };
    bridge.llmProviderTest = vi.fn(async () => ({ ok: true, latencyMs: 80 }));
    bridge.llmProviderSave = vi.fn(async () => ({ ...provider }));
    bridge.llmProviderActivate = vi.fn(async () => {});
    bridge.llmProviderList = vi.fn(async () => ({
      providers: [{ ...provider }],
      activeProviderId: "prv_local",
    }));

    const onDone = vi.fn();
    render(<Onboarding bridge={bridge} onDone={onDone} onSkip={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: /使用其他 AI 服务/ }));
    fireEvent.change(screen.getByLabelText("Base URL"), {
      target: { value: "http://127.0.0.1:11434" },
    });
    fireEvent.change(screen.getByLabelText("模型"), {
      target: { value: "llama" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存并验证" }));

    await waitFor(() => expect(onDone).toHaveBeenCalled());
    expect(screen.queryByRole("alert")).toBeNull();
  });
});

describe("Onboarding 文案、地标与字段错误关联", () => {
  it("根节点是 main，标题和字段标签随语言切换", () => {
    render(<Onboarding bridge={makeBridge()} onDone={() => {}} onSkip={() => {}} />);
    const main = screen.getByRole("main");
    expect(main.tagName).toBe("MAIN");
    expect(main.classList.contains("first-run")).toBe(true);
    expect(document.querySelectorAll("main")).toHaveLength(1);
    expect(
      screen.getByRole("heading", { level: 1, name: "Veyl，让线路一直通。" }),
    ).toBeTruthy();
    expect(screen.getByLabelText("DeepSeek API Key")).toBeTruthy();

    act(() => setLanguage("en"));
    expect(
      screen.getByRole("heading", { level: 1, name: "Veyl keeps your line open." }),
    ).toBeTruthy();
    expect(screen.getByLabelText("DeepSeek API Key")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /Use another AI service/ }));
    expect(screen.getByLabelText("Base URL")).toBeTruthy();
    expect(screen.getByLabelText("Model")).toBeTruthy();
    expect(screen.getByLabelText("API Key")).toBeTruthy();

    act(() => setLanguage("zh"));
    expect(
      screen.getByRole("heading", { level: 1, name: "Veyl，让线路一直通。" }),
    ).toBeTruthy();
    expect(screen.getByLabelText("Base URL")).toBeTruthy();
    expect(screen.getByRole("group", { name: "接口类型" })).toBeTruthy();
    expect(screen.getByLabelText("模型")).toBeTruthy();
    expect(screen.getByLabelText("API Key")).toBeTruthy();
  });

  it("Base URL 校验失败：关联 Base URL 字段，焦点落到错误摘要", () => {
    render(<Onboarding bridge={makeBridge()} onDone={() => {}} onSkip={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: /使用其他 AI 服务/ }));
    const baseUrl = screen.getByLabelText("Base URL") as HTMLInputElement;
    const model = screen.getByLabelText("模型") as HTMLInputElement;
    const apiKey = screen.getByLabelText("API Key") as HTMLInputElement;

    expect(baseUrl.getAttribute("aria-invalid")).toBeNull();
    expect(
      document.getElementById(baseUrl.getAttribute("aria-describedby") ?? "")?.textContent,
    ).toBe("http 只允许本机地址。");
    expect(model.getAttribute("aria-invalid")).toBeNull();
    expect(apiKey.getAttribute("aria-invalid")).toBeNull();

    fireEvent.change(baseUrl, { target: { value: "ftp://example.com" } });
    fireEvent.change(model, { target: { value: "my-model" } });
    fireEvent.change(apiKey, { target: { value: "sk-123456" } });
    fireEvent.click(screen.getByRole("button", { name: "保存并验证" }));

    const error = screen.getByRole("alert");
    expect(error.textContent).toBe("Base URL 必须以 http:// 或 https:// 开头");
    expect(error.id).toBe("first-run-custom-error");
    expect(document.activeElement).toBe(error);
    expect(baseUrl.getAttribute("aria-invalid")).toBe("true");
    const ids = (baseUrl.getAttribute("aria-describedby") ?? "").split(/\s+/);
    expect(ids).toContain(error.id);
    expect(ids).toContain("first-run-base-url-hint");
    expect(model.getAttribute("aria-invalid")).toBeNull();
    expect(model.getAttribute("aria-describedby")).toBe("first-run-model-hint");
    expect(apiKey.getAttribute("aria-invalid")).toBeNull();
    expect(apiKey.getAttribute("aria-describedby")).toBe("first-run-provider-key-hint");
  });

  it("模型校验失败：错误摘要关联到模型字段", () => {
    render(<Onboarding bridge={makeBridge()} onDone={() => {}} onSkip={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: /使用其他 AI 服务/ }));
    const baseUrl = screen.getByLabelText("Base URL") as HTMLInputElement;
    const model = screen.getByLabelText("模型") as HTMLInputElement;
    const apiKey = screen.getByLabelText("API Key") as HTMLInputElement;
    fireEvent.change(baseUrl, { target: { value: "https://api.example.com" } });
    fireEvent.change(apiKey, { target: { value: "sk-123456" } });
    const submit = screen.getByRole("button", { name: "保存并验证" });
    expect((submit as HTMLButtonElement).disabled).toBe(true);

    fireEvent.submit(submit.closest("form") as HTMLFormElement);

    const error = screen.getByRole("alert");
    expect(error.textContent).toBe("模型不能为空");
    expect(document.activeElement).toBe(error);
    expect(model.getAttribute("aria-invalid")).toBe("true");
    const ids = (model.getAttribute("aria-describedby") ?? "").split(/\s+/);
    expect(ids).toContain(error.id);
    expect(ids).toContain("first-run-model-hint");
    expect(baseUrl.getAttribute("aria-invalid")).toBeNull();
    expect(apiKey.getAttribute("aria-invalid")).toBeNull();
  });

  it("API Key 校验失败：错误摘要关联到 API Key 字段", () => {
    render(<Onboarding bridge={makeBridge()} onDone={() => {}} onSkip={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: /使用其他 AI 服务/ }));
    const baseUrl = screen.getByLabelText("Base URL") as HTMLInputElement;
    const model = screen.getByLabelText("模型") as HTMLInputElement;
    const apiKey = screen.getByLabelText("API Key") as HTMLInputElement;
    fireEvent.change(baseUrl, { target: { value: "https://api.example.com" } });
    fireEvent.change(model, { target: { value: "my-model" } });
    const submit = screen.getByRole("button", { name: "保存并验证" });
    expect((submit as HTMLButtonElement).disabled).toBe(true);

    fireEvent.submit(submit.closest("form") as HTMLFormElement);

    const error = screen.getByRole("alert");
    expect(error.textContent).toBe("请填写 API Key；只有本机端点可以免 Key");
    expect(document.activeElement).toBe(error);
    expect(apiKey.getAttribute("aria-invalid")).toBe("true");
    const ids = (apiKey.getAttribute("aria-describedby") ?? "").split(/\s+/);
    expect(ids).toContain(error.id);
    expect(ids).toContain("first-run-provider-key-hint");
    expect(baseUrl.getAttribute("aria-invalid")).toBeNull();
    expect(model.getAttribute("aria-invalid")).toBeNull();
  });
});
