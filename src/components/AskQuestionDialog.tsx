import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type {
  ConfigSetModeConfirmData,
  CoreUpgradeConfirmData,
  IssueSubmitConfirmData,
  PendingQuestion,
} from "../agent/bridge";
import { isConfirmQuestionKind } from "../agent/bridge";
import type { ConfigConnectMode } from "../agent/protocol";
import { errorText } from "../i18n/errorText";
import { formatByteSize, upgradeEffectText } from "../format";
import { useFocusTrap } from "../ui/focus";
import { t as translate, useT } from "../i18n";
import { IconClose } from "./icons";
import { IssueSubmitDetails } from "./AskQuestionCard";

const UNKNOWN_CONFIRM: CoreUpgradeConfirmData = {
  currentVersion: null,
  targetVersion: null,
  size: null,
  restartRequired: false,
};

const UNKNOWN_SET_MODE: ConfigSetModeConfirmData = {
  configId: null,
  mode: null,
  previousMode: null,
  willDisconnect: false,
};

const UNKNOWN_ISSUE_SUBMIT: IssueSubmitConfirmData = {
  title: null,
  summary: null,
  expected: null,
  actual: null,
  repro: null,
  platform: null,
  appVersion: null,
  steps: [],
};

function connectModeLabel(mode: ConfigConnectMode | null): string {
  if (mode === "tun") return translate("dialog.mode.allApps");
  if (mode === "system_proxy") return translate("dialog.mode.proxy");
  return translate("dialog.mode.unknown");
}

/**
 * 正常 Host 的四种确认卡选项固定为中文「取消」（不随界面语言变化）。
 * 兼容常见英文取消词做防御性兜底：找不到取消项时不能误把焦点放在确认上，
 * 也不能回传不在 options 里的伪造值（契约只认 options 原文或空串跳过）。
 */
const CANCEL_OPTION_PATTERN =
  /取消|暂不|稍后|不升|不更新|不用|以后|^\s*(cancel|no|not now|later|skip|keep|close|dismiss|don'?t)\b/i;

interface Props {
  question: PendingQuestion | null;
  onAnswer: (answer: string) => Promise<unknown>;
  /** 后端 15 分钟超时后已自动作废：前端直接收起，不再调用回答命令。 */
  onExpire: () => void;
  /** 当前是否有连接在跑；决定升级确认卡的生效时机文案。 */
  connected?: boolean;
}

/**
 * 装包授权用的居中模态：必须挡住别处操作，所以保留焦点陷阱。
 * 普通提问改为消息流里的内联卡片，不再走这里。
 */
export function AskQuestionDialog({ question, onAnswer, onExpire, connected = false }: Props) {
  const t = useT();
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const confirmRef = useRef<HTMLButtonElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const submittingRef = useRef(false);
  const expireRef = useRef(onExpire);
  expireRef.current = onExpire;
  useFocusTrap(Boolean(question && isConfirmQuestionKind(question.kind)), dialogRef);

  const isUpgrade = question?.kind === "core_upgrade_confirm";
  const isSetMode = question?.kind === "config_set_mode_confirm";
  const isRotate = question?.kind === "node_rotate_confirm";
  const isIssueSubmit = question?.kind === "issue_submit_confirm";
  const blocking = isUpgrade || isSetMode || isRotate || isIssueSubmit;

  const confirm = isUpgrade
    ? question?.upgradeConfirm ?? UNKNOWN_CONFIRM
    : null;
  const setMode = isSetMode
    ? question?.configSetModeConfirm ?? UNKNOWN_SET_MODE
    : null;
  const issueSubmit = isIssueSubmit
    ? question?.issueSubmitConfirm ?? UNKNOWN_ISSUE_SUBMIT
    : null;
  const options = question?.options ?? [];
  const cancelOption = options.find((option) =>
    CANCEL_OPTION_PATTERN.test(option),
  );
  // Host 没给可识别的取消项时，跳过一律回空串（契约：空串 = 跳过）。
  const cancelAnswer = cancelOption ?? "";
  /** 通用确认卡（如更换连接密码）：确认回传就是「不是取消」的那个选项原文。 */
  const confirmAnswer =
    options.find((option) => option !== cancelOption) ?? "确认";
  // 界面文案固定；回传值仍用 Host 给的选项原文，避免后端按字面量匹配失败。
  const upgradeAnswer =
    options.find(
      (option) => /升级|更新/.test(option) && !/不升|不更新|取消|暂不|稍后|不用/.test(option),
    ) ??
    options.find((option) => /升级|更新/.test(option)) ??
    options.find((option) => option !== cancelOption) ??
    "升级";
  const switchAnswer =
    options.find((option) => option === "切换") ??
    options.find((option) => /切换/.test(option)) ??
    options.find((option) => option !== cancelOption) ??
    "切换";

  // 后端 15 分钟后静默回空串；倒计时只读后端给的 expires_at。
  // 回答或 request end 会把 question 置空，cleanup 会清掉这个定时器。
  useEffect(() => {
    if (!question || !blocking) return;
    const remaining = question.expiresAt - Date.now();
    if (remaining <= 0) {
      expireRef.current();
      return;
    }
    const timer = window.setTimeout(() => expireRef.current(), remaining);
    return () => window.clearTimeout(timer);
  }, [question?.questionId, question?.expiresAt, question?.kind]);

  useLayoutEffect(() => {
    if (!question || !blocking) return;
    submittingRef.current = false;
    setSubmitting(false);
    setError(null);
    // Host 的 default_index 决定默认焦点；没给或指到取消时就落在「取消」。
    // 找不到可识别的取消项（cancelIndex = -1）时也固定落在取消，避免默认焦点落到确认项。
    // 问题墙上报会公开内容，无论 Host 怎么给，默认焦点都固定在「取消」。
    const cancelIndex =
      cancelOption === undefined ? -1 : options.indexOf(cancelOption);
    const focusCancel =
      question.kind === "issue_submit_confirm" ||
      cancelIndex === -1 ||
      question.defaultIndex === null ||
      question.defaultIndex === undefined ||
      question.defaultIndex === cancelIndex;
    (focusCancel ? cancelRef.current : confirmRef.current)?.focus();
  }, [question?.questionId, question?.kind]);

  const answer = useCallback(
    async (value: string) => {
      if (submittingRef.current) return;
      submittingRef.current = true;
      setSubmitting(true);
      setError(null);
      try {
        await onAnswer(value);
      } catch (failure) {
        setError(errorText(failure, t("ask.error.answer")));
        submittingRef.current = false;
        setSubmitting(false);
      }
    },
    [onAnswer, t],
  );

  const skip = useCallback(() => {
    if (!submittingRef.current) void answer(cancelAnswer);
  }, [answer, cancelAnswer]);

  useEffect(() => {
    if (!question || !blocking) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") skip();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [question?.questionId, question?.kind, skip]);

  if (!question || !blocking) return null;

  return (
    <div
      className="ask-question-backdrop"
      onMouseDown={() => {
        if (!submittingRef.current) void answer("");
      }}
    >
      <div
        ref={dialogRef}
        className="ask-question"
        role="dialog"
        aria-modal="true"
        aria-labelledby="ask-question-title"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <header className="ask-question__head">
          <h2 id="ask-question-title" className="ask-question__title">
            {isUpgrade
              ? t("dialog.upgrade.title")
              : isSetMode
                ? t("dialog.setMode.title")
                : isIssueSubmit
                  ? t("dialog.issueSubmit.title")
                  : t("dialog.nodeRotate.title")}
          </h2>
          <button
            type="button"
            className="ask-question__close"
            aria-label={t("common.close")}
            disabled={submitting}
            onClick={skip}
          >
            <IconClose size={14} />
          </button>
        </header>

        {isUpgrade ? (
          <dl className="core-confirm">
            <div className="core-confirm__row">
              <dt>{t("dialog.version")}</dt>
              <dd>
                {t("dialog.currentToTarget", {
                  current: confirm?.currentVersion ?? t("dialog.unknown"),
                  target: confirm?.targetVersion ?? t("dialog.unknown"),
                })}
              </dd>
            </div>
            <div className="core-confirm__row">
              <dt>{t("dialog.downloadSize")}</dt>
              <dd>{formatByteSize(confirm?.size ?? null) ?? t("dialog.sizeUnknown")}</dd>
            </div>
            <div className="core-confirm__row">
              <dt>{t("dialog.source")}</dt>
              <dd>{t("dialog.official")}</dd>
            </div>
            <div className="core-confirm__row">
              <dt>{t("dialog.effect")}</dt>
              <dd>{upgradeEffectText(confirm?.restartRequired ?? false, connected)}</dd>
            </div>
          </dl>
        ) : isSetMode ? (
          <dl className="core-confirm">
            <div className="core-confirm__row">
              <dt>{t("dialog.targetMode")}</dt>
              <dd>{connectModeLabel(setMode?.mode ?? null)}</dd>
            </div>
            <div className="core-confirm__row">
              <dt>{t("dialog.impact")}</dt>
              <dd>{t("dialog.impactText")}</dd>
            </div>
          </dl>
        ) : isIssueSubmit ? (
          <IssueSubmitDetails details={issueSubmit ?? UNKNOWN_ISSUE_SUBMIT} />
        ) : (
          <p className="ask-question__body">{t("dialog.nodeRotate.body")}</p>
        )}

        <div className="core-confirm__actions">
          <button
            ref={confirmRef}
            type="button"
            className="btn btn--ghost"
            disabled={submitting}
            onClick={() =>
              void answer(
                isUpgrade ? upgradeAnswer : isSetMode ? switchAnswer : confirmAnswer,
              )
            }
          >
            {isUpgrade
              ? t("dialog.upgrade")
              : isSetMode
                ? t("dialog.switch")
                : isIssueSubmit
                  ? t("dialog.issueSubmit.submit")
                  : t("dialog.nodeRotate.confirm")}
          </button>
          <button
            ref={cancelRef}
            type="button"
            className="btn btn--primary"
            disabled={submitting}
            onClick={() => void answer(cancelAnswer)}
          >
            {t("common.cancel")}
          </button>
        </div>

        {error ? (
          <p className="ask-question__error" role="alert">
            {error}
          </p>
        ) : null}
      </div>
    </div>
  );
}
