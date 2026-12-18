/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PendingQuestion } from "../agent/bridge";
import { AskQuestionCard, QuestionAwayLine } from "./AskQuestionCard";
import { setLanguage } from "../i18n";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  setLanguage("zh");
});

function question(overrides: Partial<PendingQuestion> = {}): PendingQuestion {
  return {
    questionId: "q_1",
    sessionId: "s_1",
    requestId: "r_1",
    question: "你主要用它做什么？",
    options: ["浏览网页", "桌面软件"],
    createdAt: Date.now(),
    expiresAt: Date.now() + 300_000,
    kind: null,
    upgradeConfirm: null,
    ...overrides,
  };
}

describe("AskQuestionCard", () => {
  it("内联展示问题、选项与倒计时，不是模态", () => {
    render(
      <AskQuestionCard question={question()} onAnswer={vi.fn(async () => {})} onExpire={() => {}} />,
    );

    expect(screen.getByText("你主要用它做什么？")).toBeTruthy();
    expect(screen.getByRole("button", { name: "浏览网页" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "桌面软件" })).toBeTruthy();
    expect(screen.getByText("剩 5:00")).toBeTruthy();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("出现时是可命名 region，并用 polite status 播报问题且不抢焦点", () => {
    const { rerender } = render(
      <AskQuestionCard question={question()} onAnswer={vi.fn(async () => {})} onExpire={() => {}} />,
    );

    const region = screen.getByRole("region", { name: "需要你的回答" });
    expect(region.classList.contains("ask-card")).toBe(true);
    // 卡片内部倒计时不继承到消息流 live 公告。
    expect(region.getAttribute("aria-live")).toBe("off");
    const live = screen.getByRole("status");
    expect(live.getAttribute("aria-live")).toBe("polite");
    expect(live.getAttribute("aria-atomic")).toBe("true");
    expect(live.textContent).toBe("需要你的回答 你主要用它做什么？");
    expect(document.activeElement).toBe(document.body);

    rerender(
      <AskQuestionCard
        question={question({ questionId: "q_2", question: "换一个问题？" })}
        onAnswer={vi.fn(async () => {})}
        onExpire={() => {}}
      />,
    );
    expect(screen.getByRole("status").textContent).toBe("需要你的回答 换一个问题？");
  });

  it("外层已统一播报时不再嵌入 status，过期卡不播报待回答", () => {
    const { rerender } = render(
      <AskQuestionCard
        question={question()}
        announce={false}
        onAnswer={vi.fn(async () => {})}
        onExpire={() => {}}
      />,
    );
    expect(screen.getByRole("region", { name: "需要你的回答" })).toBeTruthy();
    expect(screen.queryByRole("status")).toBeNull();

    rerender(
      <AskQuestionCard
        question={question({ expiresAt: Date.now() - 1 })}
        expired
        announce={false}
        onAnswer={vi.fn(async () => {})}
        onExpire={() => {}}
      />,
    );
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("独立使用时先挂空 status 再填字，过期后清空", () => {
    const expiredView = render(
      <AskQuestionCard
        question={question({ expiresAt: Date.now() - 1 })}
        expired
        onAnswer={vi.fn(async () => {})}
        onExpire={() => {}}
      />,
    );
    expect(screen.getByRole("status").textContent).toBe("");
    expiredView.unmount();

    render(
      <AskQuestionCard question={question()} onAnswer={vi.fn(async () => {})} onExpire={() => {}} />,
    );
    expect(screen.getByRole("status").textContent).toBe(
      "需要你的回答 你主要用它做什么？",
    );
  });

  it("英文界面点「解释」回传英文固定串", async () => {
    setLanguage("en");
    const onAnswer = vi.fn(async () => {});
    render(
      <AskQuestionCard question={question()} onAnswer={onAnswer} onExpire={() => {}} />,
    );

    fireEvent.click(
      screen.getByRole("button", { name: "Explain what this setting means" }),
    );

    await waitFor(() =>
      expect(onAnswer).toHaveBeenCalledWith("Explain what this setting means"),
    );
  });

  it("点选项按选项原文回答", async () => {
    const onAnswer = vi.fn(async () => {});
    render(<AskQuestionCard question={question()} onAnswer={onAnswer} onExpire={() => {}} />);

    fireEvent.click(screen.getByRole("button", { name: "桌面软件" }));

    await waitFor(() => expect(onAnswer).toHaveBeenCalledWith("桌面软件"));
  });

  it("倒计时每秒递减，到点只触发一次超时收起", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-11-07T00:00:00Z"));
    const onExpire = vi.fn();
    render(
      <AskQuestionCard
        question={question({ expiresAt: Date.now() + 3_000 })}
        onAnswer={vi.fn(async () => {})}
        onExpire={onExpire}
      />,
    );

    expect(screen.getByText("剩 0:03")).toBeTruthy();
    act(() => {
      vi.advanceTimersByTime(1_000);
    });
    expect(screen.getByText("剩 0:02")).toBeTruthy();

    act(() => {
      vi.advanceTimersByTime(5_000);
    });
    expect(onExpire).toHaveBeenCalledTimes(1);
    // 到点后卡片原地转为「已过期」，选项禁用。
    expect(screen.getByText("这个问题已过期。")).toBeTruthy();
    expect(
      (screen.getByRole("button", { name: "浏览网页" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
  });

  it("回答失败时在卡片里说明，选项仍可再点", async () => {
    const onAnswer = vi.fn(async () => {
      throw { code: "INTERNAL", message: "回答没送到" };
    });
    render(<AskQuestionCard question={question()} onAnswer={onAnswer} onExpire={() => {}} />);

    expect(screen.queryByRole("alert")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "浏览网页" }));

    // 文案按错误码查表，不再显示后端 message。
    const alert = await screen.findByRole("alert");
    expect(alert.className).toBe("ask-card__error");
    expect(alert.textContent).toBe("回答失败，请重试");
    expect(alert.getAttribute("aria-live")).toBe("assertive");
    expect(alert.getAttribute("aria-atomic")).toBe("true");
    expect(screen.queryByText("回答没送到")).toBeNull();
    expect(
      (screen.getByRole("button", { name: "浏览网页" }) as HTMLButtonElement).disabled,
    ).toBe(false);
  });

  it("提交中禁用选项，避免重复回答", () => {
    const onAnswer = vi.fn(() => new Promise<void>(() => {}));
    render(<AskQuestionCard question={question()} onAnswer={onAnswer} onExpire={() => {}} />);

    fireEvent.click(screen.getByRole("button", { name: "浏览网页" }));

    expect(onAnswer).toHaveBeenCalledTimes(1);
    expect(
      (screen.getByRole("button", { name: "浏览网页" }) as HTMLButtonElement).disabled,
    ).toBe(true);
  });

  it("没有选项时提示直接在下面说", () => {
    render(
      <AskQuestionCard
        question={question({ options: [] })}
        onAnswer={vi.fn(async () => {})}
        onExpire={() => {}}
      />,
    );

    expect(screen.getByText("直接在下面说你的想法。")).toBeTruthy();
  });

  it("有选项时有「解释这个设置的含义」入口", () => {
    render(
      <AskQuestionCard question={question()} onAnswer={vi.fn(async () => {})} onExpire={() => {}} />,
    );

    expect(screen.getByRole("button", { name: "解释这个设置的含义" })).toBeTruthy();
  });

  it("没有选项时不出现解释入口", () => {
    render(
      <AskQuestionCard
        question={question({ options: [] })}
        onAnswer={vi.fn(async () => {})}
        onExpire={() => {}}
      />,
    );

    expect(screen.queryByRole("button", { name: "解释这个设置的含义" })).toBeNull();
  });

  it("选项里只有解释文案时按无选项处理", () => {
    render(
      <AskQuestionCard
        question={question({ options: ["解释这个设置的含义"] })}
        onAnswer={vi.fn(async () => {})}
        onExpire={() => {}}
      />,
    );

    expect(screen.getByText("直接在下面说你的想法。")).toBeTruthy();
    expect(document.querySelector(".ask-card__explain")).toBeNull();
    expect(document.querySelector(".ask-card__option")).toBeNull();
  });

  it("确认卡不出现解释入口，选项照常渲染", () => {
    render(
      <AskQuestionCard
        question={question({ options: ["创建", "取消"] })}
        onAnswer={vi.fn(async () => {})}
        onExpire={() => {}}
      />,
    );

    expect(screen.queryByRole("button", { name: "解释这个设置的含义" })).toBeNull();
    expect(screen.getByRole("button", { name: "创建" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "取消" })).toBeTruthy();
  });

  it("「关闭」类确认卡同样不出现解释入口", () => {
    render(
      <AskQuestionCard
        question={question({ options: ["升级", "关闭"] })}
        onAnswer={vi.fn(async () => {})}
        onExpire={() => {}}
      />,
    );

    expect(screen.queryByRole("button", { name: "解释这个设置的含义" })).toBeNull();
    expect(screen.getByRole("button", { name: "升级" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "关闭" })).toBeTruthy();
  });

  it("普通两选项设置卡仍有解释入口", () => {
    render(
      <AskQuestionCard
        question={question({ options: ["浏览器上网页", "桌面软件也要用"] })}
        onAnswer={vi.fn(async () => {})}
        onExpire={() => {}}
      />,
    );

    expect(screen.getByRole("button", { name: "解释这个设置的含义" })).toBeTruthy();
  });

  it("尾随空格的解释文案同样被过滤", () => {
    render(
      <AskQuestionCard
        question={question({ options: ["解释这个设置的含义 "] })}
        onAnswer={vi.fn(async () => {})}
        onExpire={() => {}}
      />,
    );

    expect(screen.getByText("直接在下面说你的想法。")).toBeTruthy();
    expect(document.querySelector(".ask-card__explain")).toBeNull();
    expect(document.querySelector(".ask-card__option")).toBeNull();
  });

  it("点解释说逐字回传约定值", async () => {
    const onAnswer = vi.fn(async () => {});
    render(<AskQuestionCard question={question()} onAnswer={onAnswer} onExpire={() => {}} />);

    fireEvent.click(screen.getByRole("button", { name: "解释这个设置的含义" }));

    await waitFor(() => expect(onAnswer).toHaveBeenCalledWith("解释这个设置的含义"));
  });

  it("submitting 期间解释行不可点", () => {
    const onAnswer = vi.fn(() => new Promise<void>(() => {}));
    render(<AskQuestionCard question={question()} onAnswer={onAnswer} onExpire={() => {}} />);

    fireEvent.click(screen.getByRole("button", { name: "解释这个设置的含义" }));

    expect(onAnswer).toHaveBeenCalledTimes(1);
    expect(
      (screen.getByRole("button", { name: "解释这个设置的含义" }) as HTMLButtonElement).disabled,
    ).toBe(true);
  });

  it("换下一题后解释行恢复可用", () => {
    const onAnswer = vi.fn(() => new Promise<void>(() => {}));
    const { rerender } = render(
      <AskQuestionCard question={question()} onAnswer={onAnswer} onExpire={() => {}} />,
    );
    fireEvent.click(screen.getByRole("button", { name: "解释这个设置的含义" }));
    const explain = screen.getByRole("button", { name: "解释这个设置的含义" });
    expect((explain as HTMLButtonElement).disabled).toBe(true);

    rerender(
      <AskQuestionCard
        question={question({ questionId: "q_2" })}
        onAnswer={onAnswer}
        onExpire={() => {}}
      />,
    );

    expect(
      (screen.getByRole("button", { name: "解释这个设置的含义" }) as HTMLButtonElement).disabled,
    ).toBe(false);
  });

  it("解释行在选项容器之外", () => {
    render(
      <AskQuestionCard question={question()} onAnswer={vi.fn(async () => {})} onExpire={() => {}} />,
    );

    expect(
      screen.getByRole("button", { name: "解释这个设置的含义" }).closest(".ask-card__options"),
    ).toBeNull();
  });

  it("模型把解释文案写进选项时只留一个，选项区不含它", () => {
    const onAnswer = vi.fn(async () => {});
    render(
      <AskQuestionCard
        question={question({ options: ["浏览网页", "解释这个设置的含义", "桌面软件"] })}
        onAnswer={onAnswer}
        onExpire={() => {}}
      />,
    );

    expect(
      screen.getAllByRole("button", { name: "解释这个设置的含义" }),
    ).toHaveLength(1);
    const optionLabels = Array.from(
      document.querySelectorAll(".ask-card__options .ask-card__option"),
    ).map((option) => option.textContent);
    expect(optionLabels).toEqual(["浏览网页", "桌面软件"]);
  });

  it("跳过回传空串，只结束这一问", async () => {
    const onAnswer = vi.fn(async () => {});
    render(<AskQuestionCard question={question()} onAnswer={onAnswer} onExpire={() => {}} />);

    fireEvent.click(screen.getByRole("button", { name: "跳过" }));

    await waitFor(() => expect(onAnswer).toHaveBeenCalledWith(""));
  });

  it("过期后卡片留在原位：显示已过期，选项禁用，不能再答", () => {
    const onAnswer = vi.fn(async () => {});
    render(
      <AskQuestionCard
        question={question({ expiresAt: Date.now() - 1 })}
        expired
        onAnswer={onAnswer}
        onExpire={() => {}}
      />,
    );

    expect(screen.getByText("这个问题已过期。")).toBeTruthy();
    const option = screen.getByRole("button", { name: "浏览网页" });
    expect((option as HTMLButtonElement).disabled).toBe(true);
    expect(screen.queryByRole("button", { name: "跳过" })).toBeNull();
    expect(screen.queryByRole("button", { name: "解释这个设置的含义" })).toBeNull();
    fireEvent.click(option);
    expect(onAnswer).not.toHaveBeenCalled();
  });

  it("问题墙确认卡只展示要公开的字段，不出现原始 JSON", () => {
    render(
      <AskQuestionCard
        question={question({
          kind: "issue_submit_confirm",
          options: ["上报", "取消"],
          issueSubmitConfirm: {
            title: "重置端口超时",
            summary: "连通正常，重置时没有返回。",
            expected: "自动重连并恢复",
            actual: "停在正在重置",
            repro: "连续两次触发",
            platform: "macos",
            appVersion: "1.0.0",
            steps: [
              {
                step: "rotate",
                ok: false,
                durationMs: 90000,
                reason: "agent_timeout",
              },
            ],
          },
        })}
        onAnswer={vi.fn(async () => {})}
        onExpire={() => {}}
      />,
    );

    expect(screen.getByText("重置端口超时")).toBeTruthy();
    expect(screen.getByText("连通正常，重置时没有返回。")).toBeTruthy();
    expect(screen.getByText("自动重连并恢复")).toBeTruthy();
    expect(screen.getByText("停在正在重置")).toBeTruthy();
    expect(screen.getByText("连续两次触发")).toBeTruthy();
    expect(screen.getByText(/macOS · 1\.0\.0/)).toBeTruthy();
    expect(screen.getByText(/更换连接密码 · 未通过 · 90\.0 秒/)).toBeTruthy();
    expect(screen.getByText(/会上报版本、平台、诊断步骤/)).toBeTruthy();
    expect(screen.queryByText(/"steps"/)).toBeNull();
    // 内部错误码不上界面：只显示「未通过」，不把 agent_timeout 这类码念给用户。
    expect(document.body.textContent).not.toContain("agent_timeout");
    expect(screen.queryByRole("button", { name: "解释这个设置的含义" })).toBeNull();
  });
});

describe("离屏折叠行", () => {
  it("未过期：整行可点，点它回到发起页", () => {
    const onReturn = vi.fn();
    render(
      <QuestionAwayLine
        away={{
          text: "有一个问题在连接页等你回答",
          expiresAt: Date.now() + 60_000,
        }}
        onReturn={onReturn}
      />,
    );

    fireEvent.click(
      screen.getByRole("button", { name: "有一个问题在连接页等你回答" }),
    );
    expect(onReturn).toHaveBeenCalledTimes(1);
  });

  it("到期后只剩只读一句，不再提供返回", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-11-07T00:00:00Z"));
    render(
      <QuestionAwayLine
        away={{
          text: "有一个问题在连接页等你回答",
          expiresAt: Date.now() + 2_000,
        }}
      />,
    );

    expect(
      screen.getByRole("button", { name: "有一个问题在连接页等你回答" }),
    ).toBeTruthy();
    act(() => {
      vi.advanceTimersByTime(3_000);
    });
    expect(
      screen.queryByRole("button", { name: "有一个问题在连接页等你回答" }),
    ).toBeNull();
    expect(screen.getByText("这个问题已过期。")).toBeTruthy();
  });
});
