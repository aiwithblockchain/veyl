import { useEffect, useRef, useState } from "react";
import { useT } from "../i18n";
import { useFocusTrap } from "../ui/focus";
import { IconClose } from "./icons";

interface Props {
  open: boolean;
  busy?: boolean;
  error?: "invalid" | "tooMany" | null;
  onSkip: () => void;
  onSubmit: (code: string) => void;
  onClose: () => void;
  /** 输入框内容变化：让父层清掉旧错误。 */
  onCodeChange?: () => void;
}

/** 下单时补填邀请码的小对话框：回车或主按钮提交，跳过直接支付。 */
export function InvitePromptDialog({
  open,
  busy = false,
  error = null,
  onSkip,
  onSubmit,
  onClose,
  onCodeChange,
}: Props) {
  const t = useT();
  const dialogRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const [code, setCode] = useState("");
  useFocusTrap(open, dialogRef);

  // 排队在 trap 之后：Trap 先把焦点移入，这里再落到输入框上。
  useEffect(() => {
    if (!open) return;
    inputRef.current?.focus();
    setCode("");
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      // 提交中不许关：错误需要地方显示。
      if (event.key === "Escape" && !busy) onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, busy, onClose]);

  if (!open) return null;

  const trimmed = code.trim();
  const submit = () => {
    if (busy || trimmed === "") return;
    onSubmit(trimmed);
  };

  return (
    <div
      className="modal-backdrop modal-backdrop--top"
      onMouseDown={() => {
        if (!busy) onClose();
      }}
    >
      <div
        ref={dialogRef}
        className="modal modal--confirm invite-prompt"
        role="dialog"
        aria-modal="true"
        aria-labelledby="invite-prompt-title"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <header className="modal__head">
          <h2 id="invite-prompt-title" className="modal__title">
            {t("referral.dialog.title")}
          </h2>
          <button
            type="button"
            className="modal__close"
            onClick={onClose}
            disabled={busy}
            aria-label={t("common.close")}
          >
            <IconClose size={14} />
          </button>
        </header>
        <p className="confirm__text">{t("referral.dialog.hint")}</p>
        <form
          className="invite-prompt__form"
          onSubmit={(event) => {
            event.preventDefault();
            submit();
          }}
        >
          <label className="invite-prompt__field">
            <span className="invite-prompt__label">
              {t("referral.code.label")}
            </span>
            <input
              ref={inputRef}
              className="invite-prompt__input"
              type="text"
              value={code}
              maxLength={32}
              autoComplete="off"
              spellCheck={false}
              placeholder={t("referral.code.placeholder")}
              readOnly={busy}
              onChange={(event) => {
                setCode(event.target.value);
                onCodeChange?.();
              }}
            />
          </label>
          {error ? (
            <p className="invite-prompt__error" role="alert">
              {error === "invalid"
                ? t("referral.dialog.invalid")
                : t("referral.dialog.tooMany")}
            </p>
          ) : null}
          <div className="invite-prompt__actions">
            <button
              type="button"
              className="btn btn--ghost"
              disabled={busy}
              onClick={onSkip}
            >
              {t("referral.dialog.skip")}
            </button>
            <button
              type="submit"
              className="btn btn--primary"
              disabled={busy || trimmed === ""}
              aria-busy={busy || undefined}
            >
              {t("referral.dialog.submit")}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
