import { useEffect } from "react";

export type SnackbarMessage = {
  /** 用来区分「同文案的新消息」：变化时重新计时。 */
  id: number;
  text: string;
  actionLabel?: string;
  onAction?: () => void;
};

type Props = {
  message: SnackbarMessage | null;
  onDismiss: () => void;
};

/** 底部提示条：4s 自动消失；文案较长时延长到 6s。新消息替换旧消息。 */
export function Snackbar({ message, onDismiss }: Props) {
  useEffect(() => {
    if (!message) return;
    const duration = message.text.length > 20 ? 6000 : 4000;
    const timer = window.setTimeout(onDismiss, duration);
    return () => window.clearTimeout(timer);
  }, [message, onDismiss]);

  if (!message) return null;

  return (
    <div className="snackbar" role="status" aria-live="polite">
      <span className="snackbar__text">{message.text}</span>
      {message.actionLabel && message.onAction ? (
        <button
          type="button"
          className="snackbar__action"
          onClick={() => {
            message.onAction?.();
            onDismiss();
          }}
        >
          {message.actionLabel}
        </button>
      ) : null}
    </div>
  );
}
