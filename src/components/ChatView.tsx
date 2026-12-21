import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { NextAction } from "../agent/protocol";
import type { PendingQuestion } from "../agent/bridge";
import { isConfirmQuestionKind } from "../agent/bridge";
import type { Session } from "../state/chatStore";
import { AskQuestionCard, QuestionAwayLine } from "./AskQuestionCard";
import { Composer } from "./Composer";
import { MessageItem } from "./MessageItem";
import type { DisplayActionOutcome } from "./ToolCallCard";
import type { ToolDisplayAction } from "./toolDisplay";
import { useT } from "../i18n";

const NEAR_BOTTOM_PX = 120;

interface Props {
  session: Session;
  onSend: (text: string) => void | boolean | Promise<void | boolean>;
  /** 有提问待回答时，输入框发送走这里，不走 onSend（那条会被单飞挡掉）。 */
  onAnswerFromComposer?: (text: string) => void | boolean | Promise<void | boolean>;
  onAnswerQuestion?: (answer: string) => void | boolean | Promise<void | boolean>;
  onQuestionExpired?: () => void;
  question?: PendingQuestion | null;
  /** 提问不属于当前屏幕：折叠成一行只读提示。 */
  questionAway?: { text: string; expiresAt: number } | null;
  /** 提问已过期：选项禁用，不再接受回答。 */
  questionExpired?: boolean;
  onReturnToQuestion?: () => void;
  onStop: () => void;
  onNextAction: (action: NextAction) => void;
  /** 工具卡里的报告动作：直接调命令，不发消息。 */
  onDisplayAction?: (action: ToolDisplayAction) => Promise<DisplayActionOutcome>;
  hasKey: boolean;
  onConfigureKey: () => void;
  /** 递增这个值会把焦点移到消息流（空态点预制问题后）。 */
  focusMessagesSignal?: number;
  /** 输入框草稿由上层持有，重挂载不丢。 */
  composerDraft?: string;
  onComposerDraftChange?: (text: string) => void;
}

export function ChatView({
  session,
  onSend,
  onAnswerFromComposer,
  onAnswerQuestion,
  onQuestionExpired,
  question = null,
  questionAway = null,
  questionExpired = false,
  onReturnToQuestion,
  onStop,
  onNextAction,
  onDisplayAction,
  hasKey,
  onConfigureKey,
  focusMessagesSignal = 0,
  composerDraft,
  onComposerDraftChange,
}: Props) {
  const t = useT();
  const scrollRef = useRef<HTMLDivElement>(null);
  const jumpButtonRef = useRef<HTMLButtonElement>(null);
  const jumpHadFocusRef = useRef(false);
  const pinnedRef = useRef(true);
  const [atBottom, setAtBottom] = useState(true);
  const [hasNewBelow, setHasNewBelow] = useState(false);
  const [renderedSessionId, setRenderedSessionId] = useState(session.id);
  const streaming = session.activeRequestId !== null || session.requesting;
  const [announcement, setAnnouncement] = useState("");
  const prevStreamingRef = useRef(streaming);
  const prevSessionIdRef = useRef(session.id);
  const prevQuestionIdRef = useRef<string | null>(null);
  // 切换会话时在渲染期同步重置滚动状态，避免首帧沿用上一会话的 atBottom/hasNewBelow
  // 而闪现回底按钮，或把旧滚动位置带进新会话。
  if (renderedSessionId !== session.id) {
    setRenderedSessionId(session.id);
    setAtBottom(true);
    setHasNewBelow(false);
    setAnnouncement("");
  }
  if (prevSessionIdRef.current !== session.id) {
    prevSessionIdRef.current = session.id;
    prevStreamingRef.current = streaming;
    pinnedRef.current = true;
  }
  const inlineQuestion =
    question && !isConfirmQuestionKind(question.kind) ? question : null;
  const canAnswer = Boolean(inlineQuestion) && !questionExpired;

  // 完成公告先于提问公告执行：同一提交里新问题优先于「已完成」。
  useEffect(() => {
    const wasStreaming = prevStreamingRef.current;
    prevStreamingRef.current = streaming;
    if (streaming) {
      if (!wasStreaming) {
        const completedText = t("chat.status.completed");
        setAnnouncement((current) =>
          current === completedText ? "" : current,
        );
      }
      return;
    }
    if (!wasStreaming) return;
    // 只有 reducer 明确标记 completed 才播报；取消/拒绝/失败都不补播。
    if (session.requestOutcome !== "completed" || canAnswer) return;
    setAnnouncement(t("chat.status.completed"));
  }, [canAnswer, session.requestOutcome, streaming, t]);

  useEffect(() => {
    const questionId = inlineQuestion?.questionId ?? null;
    const previous = prevQuestionIdRef.current;
    prevQuestionIdRef.current = questionId;
    if (!questionId || questionExpired) {
      if (previous !== null) {
        setAnnouncement((current) =>
          current.startsWith(t("ask.cardAria")) ? "" : current,
        );
      }
      return;
    }
    if (questionId !== previous) {
      setAnnouncement(
        `${t("ask.cardAria")} ${inlineQuestion?.question ?? ""}`.trim(),
      );
    }
  }, [inlineQuestion?.questionId, inlineQuestion?.question, questionExpired, t]);

  useLayoutEffect(() => {
    if (!focusMessagesSignal) return;
    scrollRef.current?.focus({ preventScroll: true });
  }, [focusMessagesSignal]);

  useLayoutEffect(() => {
    const node = scrollRef.current;
    if (!node) return;
    if (pinnedRef.current) {
      node.scrollTop = node.scrollHeight;
      return;
    }
    setHasNewBelow(true);
  }, [session.id, session.messages, session.toolCalls, inlineQuestion?.questionId]);

  const jumpToLatest = () => {
    const node = scrollRef.current;
    if (!node) return;
    pinnedRef.current = true;
    setAtBottom(true);
    setHasNewBelow(false);
    node.scrollTop = node.scrollHeight;
    // 按钮会随状态消失；键盘触发时把焦点留在消息区，不落回 body。
    node.focus({ preventScroll: true });
  };

  const showJumpToLatest = !atBottom && (streaming || hasNewBelow);

  // 回底按钮因回到底部、流结束或切换会话而自动隐藏时，若焦点还在按钮上，
  // 卸载后浏览器会把焦点丢到 body；在按钮消失前把焦点交还对话滚动区。
  useLayoutEffect(() => {
    if (!showJumpToLatest) return;
    const button = jumpButtonRef.current;
    return () => {
      const active = document.activeElement;
      if (
        active === button ||
        (jumpHadFocusRef.current && active === document.body)
      ) {
        scrollRef.current?.focus({ preventScroll: true });
      }
      jumpHadFocusRef.current = false;
    };
  }, [showJumpToLatest]);
  const answerFromComposer = onAnswerFromComposer ?? onAnswerQuestion ?? onSend;

  return (
    <div className="chat">
      {session.report ? (
        <p className="chat__disclosure">
          {t("chat.reportDisclosure")}
        </p>
      ) : null}
      {/* 在滚动区与忙碌 log 之外，流式结束和提问出现都能稳定播报。 */}
      <p className="sr-only" role="status" aria-live="polite" aria-atomic="true">
        {announcement}
      </p>
      <div
        className="chat__scroll"
        ref={scrollRef}
        role="region"
        aria-label={t("chat.logAria")}
        tabIndex={-1}
        onScroll={(event) => {
          const node = event.currentTarget;
          const near =
            node.scrollHeight - node.scrollTop - node.clientHeight <
            NEAR_BOTTOM_PX;
          pinnedRef.current = near;
          setAtBottom(near);
          if (near) setHasNewBelow(false);
        }}
      >
        {/* 提问待答时不能被 busy 压住：卡片的错误 alert/公告需要立即读出。 */}
        <div
          className="chat__list"
          role="log"
          aria-live="polite"
          aria-relevant="additions text"
          aria-busy={(streaming && !canAnswer) || undefined}
        >
          {session.messages.map((message) => (
            <MessageItem
              key={message.id}
              message={message}
              toolCalls={session.toolCalls}
              onNextAction={onNextAction}
              onDisplayAction={onDisplayAction}
            />
          ))}
          {inlineQuestion ? (
            <AskQuestionCard
              question={inlineQuestion}
              expired={questionExpired}
              announce={false}
              onAnswer={onAnswerQuestion ?? (async () => undefined)}
              onExpire={onQuestionExpired ?? (() => undefined)}
            />
          ) : questionAway ? (
            <QuestionAwayLine away={questionAway} onReturn={onReturnToQuestion} />
          ) : null}
        </div>
      </div>

      {showJumpToLatest ? (
        <div className="chat__jump-row">
          <button
            ref={jumpButtonRef}
            type="button"
            className="chat__jump"
            onFocus={() => {
              jumpHadFocusRef.current = true;
            }}
            onBlur={() => {
              jumpHadFocusRef.current = false;
            }}
            onClick={jumpToLatest}
          >
            {t("chat.jumpToLatest")}
          </button>
        </div>
      ) : null}

      <Composer
        streaming={streaming}
        questionPending={canAnswer}
        statusText={canAnswer ? null : session.status?.text ?? null}
        onSend={canAnswer ? answerFromComposer : onSend}
        onStop={onStop}
        disabled={!hasKey}
        onConfigure={onConfigureKey}
        value={composerDraft}
        onValueChange={onComposerDraftChange}
      />
    </div>
  );
}
