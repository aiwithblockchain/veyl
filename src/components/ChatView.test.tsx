/** @vitest-environment jsdom */
import { useLayoutEffect, useRef } from "react";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PendingQuestion } from "../agent/bridge";
import { AGENT_EVENTS, CONTRACT_VERSION } from "../agent/protocol";
import type { ChatMessage, Session } from "../state/chatStore";
import { chatReducer, createInitialState } from "../state/chatStore";
import { ChatView } from "./ChatView";

afterEach(cleanup);

function session(overrides: Partial<Session> = {}): Session {
  return {
    id: "s_1",
    title: "测试",
    createdAt: Date.now(),
    updatedAt: Date.now(),
    messages: [{ id: "m1", role: "user", text: "帮我配一下", at: Date.now() }],
    toolCalls: {},
    status: { text: "正在回复", phase: "thinking" },
    activeRequestId: "r_1",
    requesting: false,
    historyLoaded: true,
    ...overrides,
  };
}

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

function textarea(): HTMLTextAreaElement {
  return screen.getByRole("textbox") as HTMLTextAreaElement;
}

describe("消息流 live region 与完成播报", () => {
  function streamingMessage(streaming: boolean, content: string): ChatMessage {
    return {
      id: "m2",
      role: "assistant",
      requestId: "r_1",
      items: content ? [{ kind: "text", id: "t2", content }] : [],
      streaming,
      at: 1,
    };
  }

  function view(
    sessionValue: Session,
    questionValue: PendingQuestion | null = null,
    questionExpired = false,
  ) {
    return (
      <ChatView
        session={sessionValue}
        question={questionValue}
        questionExpired={questionExpired}
        onSend={vi.fn()}
        onStop={vi.fn()}
        onNextAction={vi.fn()}
        hasKey
        onConfigureKey={vi.fn()}
      />
    );
  }

  function liveSession(
    streaming: boolean,
    content: string,
    requestOutcome: Session["requestOutcome"] = streaming ? null : "completed",
  ): Session {
    return session({
      messages: [
        { id: "m1", role: "user", text: "你好", at: 0 },
        streamingMessage(streaming, content),
      ],
      status: null,
      activeRequestId: streaming ? "r_1" : null,
      requesting: false,
      requestOutcome,
    });
  }

  it("消息列表是 polite log：流式时 aria-busy，完成后解除并播报已完成", () => {
    const { rerender } = render(view(liveSession(true, "部分")));
    const log = screen.getByRole("log");
    expect(log.classList.contains("chat__list")).toBe(true);
    expect(log.getAttribute("aria-live")).toBe("polite");
    expect(log.getAttribute("aria-relevant")).toBe("additions text");
    expect(log.getAttribute("aria-busy")).toBe("true");
    expect(screen.getByRole("status").textContent).toBe("");

    // 流式增量只更新文字，容器保持 busy，不逐个 token 播报。
    rerender(view(liveSession(true, "部分内容更多")));
    expect(screen.getByRole("log").getAttribute("aria-busy")).toBe("true");
    expect(screen.getByRole("status").textContent).toBe("");

    rerender(view(liveSession(false, "最终回答")));
    expect(screen.getByRole("log").getAttribute("aria-busy")).toBeNull();
    expect(screen.getByRole("status").textContent).toBe("已完成");
  });

  it("取消或失败追加 system 行时不补播已完成", () => {
    const failed = session({
      messages: [
        { id: "m1", role: "user", text: "你好", at: 0 },
        streamingMessage(false, ""),
        { id: "m3", role: "system", level: "error", text: "本轮请求失败", at: 2 },
      ],
      status: null,
      activeRequestId: null,
      requesting: false,
      requestOutcome: "failed",
    });
    const { rerender } = render(view(liveSession(true, "部分")));
    rerender(view(failed));
    expect(screen.getByRole("status").textContent).toBe("");
  });

  it("request_end 成功才标记 completed 并播报已完成", () => {
    let state = chatReducer(createInitialState(), { type: "new_session" });
    const sessionId = state.activeSessionId;
    state = chatReducer(state, {
      type: "send_user_message",
      sessionId,
      text: "帮我看看",
      localRequestId: "local_ok",
    });
    state = chatReducer(state, {
      type: "request_started",
      sessionId,
      requestId: "req_ok",
      localRequestId: "local_ok",
    });
    const streamingSession = state.sessions[0];
    state = chatReducer(state, {
      type: "agent_event",
      event: {
        name: AGENT_EVENTS.requestEnd,
        payload: {
          contract_version: CONTRACT_VERSION,
          request_id: "req_ok",
          assistant_message_id: "asst_ok",
          result: "success",
          final_text: "好了",
          error: null,
          usage: null,
          duration_ms: 10,
          emitted_at: "",
        },
      },
    });
    const completed = state.sessions[0];
    expect(completed.requestOutcome).toBe("completed");

    const { rerender } = render(view(streamingSession));
    rerender(view(completed));
    expect(screen.getByRole("status").textContent).toBe("已完成");
  });

  it("本地取消（request_cancelled_locally）不误播已完成", () => {
    let state = chatReducer(createInitialState(), { type: "new_session" });
    const sessionId = state.activeSessionId;
    state = chatReducer(state, {
      type: "send_user_message",
      sessionId,
      text: "连到日本",
      localRequestId: "local_cancel",
    });
    state = chatReducer(state, {
      type: "request_started",
      sessionId,
      requestId: "req_cancel",
      localRequestId: "local_cancel",
    });
    const streamingSession = state.sessions[0];
    state = chatReducer(state, {
      type: "request_cancelled_locally",
      sessionId,
      requestId: "req_cancel",
    });
    const cancelled = state.sessions[0];
    expect(cancelled.requestOutcome).toBe("cancelled");

    const { rerender } = render(view(streamingSession));
    expect(screen.getByRole("log").getAttribute("aria-busy")).toBe("true");
    rerender(view(cancelled));
    expect(screen.getByRole("log").getAttribute("aria-busy")).toBeNull();
    expect(screen.getByRole("status").textContent).toBe("");
  });

  it("BUSY 拒绝（send_rejected）不误播已完成", () => {
    let state = chatReducer(createInitialState(), { type: "new_session" });
    const sessionId = state.activeSessionId;
    state = chatReducer(state, {
      type: "append_user_message",
      sessionId,
      text: "上一条",
    });
    state = chatReducer(state, {
      type: "send_user_message",
      sessionId,
      text: "这次",
      localRequestId: "local_reject",
    });
    const streamingSession = state.sessions[0];
    state = chatReducer(state, {
      type: "send_rejected",
      sessionId,
      localRequestId: "local_reject",
    });
    const rejected = state.sessions[0];
    expect(rejected.requestOutcome).toBe("rejected");

    const { rerender } = render(view(streamingSession));
    expect(screen.getByRole("log").getAttribute("aria-busy")).toBe("true");
    rerender(view(rejected));
    expect(screen.getByRole("status").textContent).toBe("");
  });

  it("新一轮流式开始时清掉旧完成公告，结束后再次播报", () => {
    const { rerender } = render(view(liveSession(true, "第一轮")));
    rerender(view(liveSession(false, "第一轮完成")));
    expect(screen.getByRole("status").textContent).toBe("已完成");

    rerender(view(liveSession(true, "第二轮")));
    expect(screen.getByRole("status").textContent).toBe("");
    rerender(view(liveSession(false, "第二轮完成")));
    expect(screen.getByRole("status").textContent).toBe("已完成");
  });

  it("结束时有待答提问：保留提问公告，不覆盖成已完成", () => {
    const { rerender } = render(view(liveSession(true, "请稍等")));
    rerender(view(liveSession(true, "请稍等"), question()));
    expect(screen.getByRole("status").textContent).toBe(
      "需要你的回答 你主要用它做什么？",
    );

    rerender(view(liveSession(false, "请稍等"), question()));
    expect(screen.getByRole("status").textContent).toBe(
      "需要你的回答 你主要用它做什么？",
    );
  });

  it("内联提问出现时不抢输入框焦点，在忙碌 log 外统一播报问题", () => {
    const { rerender } = render(view(liveSession(true, "请稍等")));
    const input = textarea();
    input.focus();
    expect(document.activeElement).toBe(input);
    expect(screen.getByRole("status").textContent).toBe("");
    expect(screen.getByRole("log").getAttribute("aria-busy")).toBe("true");

    rerender(view(liveSession(true, "请稍等"), question()));
    expect(document.activeElement).toBe(input);
    expect(screen.getByRole("status").textContent).toBe(
      "需要你的回答 你主要用它做什么？",
    );
    expect(screen.getByRole("region", { name: "需要你的回答" })).toBeTruthy();
    expect(screen.getAllByRole("status")).toHaveLength(1);
    // 提问待答时解除 busy，错误 alert 与问题公告不被压住。
    expect(screen.getByRole("log").getAttribute("aria-busy")).toBeNull();

    rerender(view(liveSession(true, "请稍等"), null));
    expect(screen.getByRole("status").textContent).toBe("");
    expect(screen.getByRole("log").getAttribute("aria-busy")).toBe("true");
  });

  it("内联提问过期后流式 log 仍保持 aria-busy", () => {
    const { rerender } = render(view(liveSession(true, "请稍等"), question()));
    expect(screen.getByRole("log").getAttribute("aria-busy")).toBeNull();

    rerender(view(liveSession(true, "请稍等"), question(), true));
    expect(screen.getByRole("log").getAttribute("aria-busy")).toBe("true");
  });

  it("消息滚动区有可读名称，回底按钮可键盘聚焦且不抢输入框焦点", () => {
    const { container } = render(view(liveSession(true, "部分")));
    const scroll = container.querySelector(".chat__scroll") as HTMLDivElement;
    expect(screen.getByRole("region", { name: "对话消息" })).toBe(scroll);
    const log = screen.getByRole("log");
    expect(log.classList.contains("chat__list")).toBe(true);
    // 名称只留在外层 region，log 不再重复同一个 aria-label。
    expect(log.getAttribute("aria-label")).toBeNull();

    Object.defineProperty(scroll, "scrollHeight", {
      configurable: true,
      value: 1200,
    });
    Object.defineProperty(scroll, "clientHeight", {
      configurable: true,
      value: 400,
    });

    // 贴在底部：流式进行中也不显示回底提示。
    scroll.scrollTop = 800;
    fireEvent.scroll(scroll);
    expect(screen.queryByRole("button", { name: "有新内容 ↓" })).toBeNull();

    // 上滚看旧消息：流式中出现提示，焦点仍留在输入框。
    const input = textarea();
    input.focus();
    scroll.scrollTop = 0;
    fireEvent.scroll(scroll);
    const jump = screen.getByRole("button", { name: "有新内容 ↓" });
    expect(jump.getAttribute("type")).toBe("button");
    expect(jump.closest(".chat__scroll")).toBeNull();
    expect(jump.closest(".chat__jump-row")).not.toBeNull();
    expect(document.activeElement).toBe(input);

    // 键盘聚焦并触发：滚回底部、按钮消失、焦点落在消息区而非 body。
    jump.focus();
    expect(document.activeElement).toBe(jump);
    fireEvent.click(jump);
    expect(scroll.scrollTop).toBe(1200);
    expect(screen.queryByRole("button", { name: "有新内容 ↓" })).toBeNull();
    expect(document.activeElement).toBe(scroll);
  });

  it("回底后恢复自动跟随，普通新内容到达也会提示", () => {
    const { container, rerender } = render(view(liveSession(false, "第一轮")));
    const scroll = container.querySelector(".chat__scroll") as HTMLDivElement;
    Object.defineProperty(scroll, "scrollHeight", {
      configurable: true,
      value: 1200,
    });
    Object.defineProperty(scroll, "clientHeight", {
      configurable: true,
      value: 400,
    });

    scroll.scrollTop = 0;
    fireEvent.scroll(scroll);
    expect(screen.queryByRole("button", { name: "有新内容 ↓" })).toBeNull();

    // 上滚期间新内容到达：即使已不在流式，也出现回底提示。
    rerender(view(liveSession(false, "第一轮完成")));
    const jump = screen.getByRole("button", { name: "有新内容 ↓" });
    fireEvent.click(jump);
    expect(scroll.scrollTop).toBe(1200);
    expect(screen.queryByRole("button", { name: "有新内容 ↓" })).toBeNull();

    // 已恢复贴底：下一批内容自动滚到底。
    Object.defineProperty(scroll, "scrollHeight", {
      configurable: true,
      value: 1500,
    });
    scroll.scrollTop = 0;
    rerender(view(liveSession(false, "第二轮完成")));
    expect(scroll.scrollTop).toBe(1500);
    expect(screen.queryByRole("button", { name: "有新内容 ↓" })).toBeNull();
  });

  it("回底按钮因流式结束自动隐藏时，持焦则焦点回到对话滚动区", () => {
    const streamingSession = liveSession(true, "部分");
    const { container, rerender } = render(view(streamingSession));
    const scroll = container.querySelector(".chat__scroll") as HTMLDivElement;
    Object.defineProperty(scroll, "scrollHeight", {
      configurable: true,
      value: 1200,
    });
    Object.defineProperty(scroll, "clientHeight", {
      configurable: true,
      value: 400,
    });

    scroll.scrollTop = 0;
    fireEvent.scroll(scroll);
    const jump = screen.getByRole("button", { name: "有新内容 ↓" });
    jump.focus();
    expect(document.activeElement).toBe(jump);

    // 流式自然结束（消息数组不变）：按钮自动隐藏，焦点交还消息滚动区而非 body。
    rerender(
      view({
        ...streamingSession,
        status: null,
        activeRequestId: null,
        requesting: false,
        requestOutcome: "completed",
      }),
    );
    expect(screen.queryByRole("button", { name: "有新内容 ↓" })).toBeNull();
    expect(document.activeElement).toBe(scroll);
  });

  it("回底按钮因滚回底部自动隐藏时，持焦则焦点回到对话滚动区", () => {
    const { container } = render(view(liveSession(true, "部分")));
    const scroll = container.querySelector(".chat__scroll") as HTMLDivElement;
    Object.defineProperty(scroll, "scrollHeight", {
      configurable: true,
      value: 1200,
    });
    Object.defineProperty(scroll, "clientHeight", {
      configurable: true,
      value: 400,
    });

    scroll.scrollTop = 0;
    fireEvent.scroll(scroll);
    const jump = screen.getByRole("button", { name: "有新内容 ↓" });
    jump.focus();
    expect(document.activeElement).toBe(jump);

    scroll.scrollTop = 800;
    fireEvent.scroll(scroll);
    expect(screen.queryByRole("button", { name: "有新内容 ↓" })).toBeNull();
    expect(document.activeElement).toBe(scroll);
  });

  it("切换会话：首帧即隐藏回底按钮并将滚动位置落到新会话底部", () => {
    function FrameProbe({
      value,
      onFrame,
    }: {
      value: Session;
      onFrame: (frame: { jump: boolean; scrollTop: number }) => void;
    }) {
      const ref = useRef<HTMLDivElement>(null);
      useLayoutEffect(() => {
        const scroll = ref.current?.querySelector(
          ".chat__scroll",
        ) as HTMLDivElement | null;
        onFrame({
          jump: ref.current?.querySelector(".chat__jump") !== null,
          scrollTop: scroll?.scrollTop ?? -1,
        });
      });
      return (
        <div ref={ref}>
          <ChatView
            session={value}
            onSend={vi.fn()}
            onStop={vi.fn()}
            onNextAction={vi.fn()}
            hasKey
            onConfigureKey={vi.fn()}
          />
        </div>
      );
    }

    const frames: Array<{ jump: boolean; scrollTop: number }> = [];
    const first = liveSession(false, "第一轮完成");
    const { container, rerender } = render(
      <FrameProbe value={first} onFrame={(frame) => frames.push(frame)} />,
    );
    const scroll = container.querySelector(".chat__scroll") as HTMLDivElement;
    Object.defineProperty(scroll, "scrollHeight", {
      configurable: true,
      value: 1200,
    });
    Object.defineProperty(scroll, "clientHeight", {
      configurable: true,
      value: 400,
    });
    scroll.scrollTop = 800;
    fireEvent.scroll(scroll);
    scroll.scrollTop = 0;
    fireEvent.scroll(scroll);

    // 非流式会话上滚后新内容到达：回底按钮出现（hasNewBelow = true）。
    rerender(
      <FrameProbe
        value={{
          ...first,
          messages: [
            ...first.messages,
            { id: "m3", role: "user", text: "新内容", at: 3 },
          ],
        }}
        onFrame={(frame) => frames.push(frame)}
      />,
    );
    expect(screen.getByRole("button", { name: "有新内容 ↓" })).toBeTruthy();

    Object.defineProperty(scroll, "scrollHeight", {
      configurable: true,
      value: 2000,
    });
    const second = session({
      id: "s_2",
      messages: [{ id: "b1", role: "user", text: "另一个会话", at: 0 }],
      status: null,
      activeRequestId: null,
      requesting: false,
    });
    frames.length = 0;
    rerender(
      <FrameProbe value={second} onFrame={(frame) => frames.push(frame)} />,
    );
    // 首个 layout 提交（首帧）就已是新会话状态：无回底按钮、贴底。
    expect(frames[0]).toEqual({ jump: false, scrollTop: 2000 });

    // 旧 hasNewBelow 已清零：新会话滚到顶（非流式）不会冒出回底按钮。
    scroll.scrollTop = 0;
    fireEvent.scroll(scroll);
    expect(screen.queryByRole("button", { name: "有新内容 ↓" })).toBeNull();
  });
});

describe("ChatView 的提问卡片", () => {
  it("普通提问渲染在消息流末尾，输入框保持可用", () => {
    render(
      <ChatView
        session={session()}
        question={question()}
        onSend={vi.fn()}
        onAnswerQuestion={vi.fn(async () => {})}
        onAnswerFromComposer={vi.fn()}
        onQuestionExpired={vi.fn()}
        onStop={vi.fn()}
        onNextAction={vi.fn()}
        hasKey
        onConfigureKey={vi.fn()}
      />,
    );

    expect(screen.getByText("你主要用它做什么？")).toBeTruthy();
    expect(
      screen.getAllByRole("button").some((button) => button.textContent === "发送"),
    ).toBe(true);
    expect(screen.queryByRole("button", { name: "等待回复" })).toBeNull();
    expect(textarea().disabled).toBe(false);
    expect(
      screen.getByText("回答上面的问题，也可以直接说你的想法"),
    ).toBeTruthy();
  });

  it("输入框发送交给回答路径，不走普通的 onSend", () => {
    const onSend = vi.fn();
    const onAnswerFromComposer = vi.fn(() => true);
    render(
      <ChatView
        session={session()}
        question={question()}
        onSend={onSend}
        onAnswerQuestion={vi.fn(async () => {})}
        onAnswerFromComposer={onAnswerFromComposer}
        onQuestionExpired={vi.fn()}
        onStop={vi.fn()}
        onNextAction={vi.fn()}
        hasKey
        onConfigureKey={vi.fn()}
      />,
    );

    fireEvent.change(textarea(), { target: { value: "桌面软件" } });
    fireEvent.keyDown(textarea(), { key: "Enter" });

    expect(onAnswerFromComposer).toHaveBeenCalledWith("桌面软件");
    expect(onSend).not.toHaveBeenCalled();
  });

  it("升级确认不渲染内联卡片，仍走居中模态", () => {
    render(
      <ChatView
        session={session()}
        question={question({ kind: "core_upgrade_confirm", question: "要更新吗？" })}
        onSend={vi.fn()}
        onAnswerQuestion={vi.fn(async () => {})}
        onAnswerFromComposer={vi.fn()}
        onQuestionExpired={vi.fn()}
        onStop={vi.fn()}
        onNextAction={vi.fn()}
        hasKey
        onConfigureKey={vi.fn()}
      />,
    );

    expect(screen.queryByText("要更新吗？")).toBeNull();
    expect(screen.getByRole("button", { name: "等待回复" })).toBeTruthy();
  });
});

describe("问题报告会话的隐私披露", () => {
  const DISCLOSURE =
    "报告只保存在你的电脑上；生成时，脱敏后的日志会发给你配置的 AI 服务。要不要把它发出去，由你决定。";

  it("报告会话顶部固定这句披露，逐字一致", () => {
    const { container } = render(
      <ChatView
        session={session({ report: true })}
        onSend={vi.fn()}
        onStop={vi.fn()}
        onNextAction={vi.fn()}
        hasKey
        onConfigureKey={vi.fn()}
      />,
    );

    const banner = container.querySelector(".chat__disclosure");
    expect(banner?.textContent).toBe(DISCLOSURE);
    // 在滚动区外：不随消息滚走。
    expect(container.querySelector(".chat__scroll .chat__disclosure")).toBeNull();
  });

  it("普通会话没有这句披露", () => {
    const { container } = render(
      <ChatView
        session={session()}
        onSend={vi.fn()}
        onStop={vi.fn()}
        onNextAction={vi.fn()}
        hasKey
        onConfigureKey={vi.fn()}
      />,
    );
    expect(container.querySelector(".chat__disclosure")).toBeNull();
  });

  it("从历史恢复的报告会话同样显示披露", () => {
    const state = chatReducer(createInitialState(), {
      type: "hydrate_history",
      history: {
        sessions: [{ id: "s_rep", title: "问题报告", created_at: "2026-11-12T08:00:00.000Z" }],
        activeSessionId: "s_rep",
        messages: [
          {
            id: "m1",
            role: "assistant",
            content: "已收集现场材料",
            created_at: "2026-11-12T08:00:01.000Z",
            tool: { tool: "IssueReport" },
          },
        ],
      },
    });
    const restored = state.sessions[0];
    const { container } = render(
      <ChatView
        session={restored}
        onSend={vi.fn()}
        onStop={vi.fn()}
        onNextAction={vi.fn()}
        hasKey
        onConfigureKey={vi.fn()}
      />,
    );
    expect(container.querySelector(".chat__disclosure")?.textContent).toBe(DISCLOSURE);
  });
});
