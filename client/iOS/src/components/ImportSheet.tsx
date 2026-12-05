import { useRef, useState } from "react";

import { toCommandError } from "../api/profileApi";
import { zh } from "../i18n/zh";
import type { CommandError, ImportResult } from "../types";
import { ErrorNote } from "./ErrorNote";
import { Sheet } from "./Sheet";

type Props = {
  onClose: () => void;
  onImported: (result: ImportResult) => void;
  importUrl: (url: string) => Promise<ImportResult>;
};

export function ImportSheet({ onClose, onImported, importUrl }: Props) {
  const [link, setLink] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);
  // 双击提交时 state 还没刷新，用 ref 挡住第二次。
  const submitting = useRef(false);

  const submit = async () => {
    if (submitting.current || link.trim() === "") return;
    submitting.current = true;
    setBusy(true);
    setError(null);
    try {
      const result = await importUrl(link);
      onImported(result);
    } catch (failure) {
      setError(toCommandError(failure));
    } finally {
      submitting.current = false;
      setBusy(false);
    }
  };

  return (
    <Sheet title={zh.importSheet.title} onClose={onClose} closeDisabled={busy}>
      <p className="sheet__lead">{zh.importSheet.body}</p>
      <p className="import-hint">{zh.importSheet.veylOnly}</p>

      <ErrorNote error={error} />

      <form
        className="import-form"
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        <div className="field">
          <label className="field__label" htmlFor="subscription-link">
            {zh.importSheet.label}
          </label>
          <input
            id="subscription-link"
            className="field__input num"
            type="text"
            inputMode="url"
            autoFocus
            spellCheck={false}
            autoComplete="off"
            autoCapitalize="none"
            autoCorrect="off"
            placeholder={zh.importSheet.placeholder}
            value={link}
            onChange={(event) => setLink(event.target.value)}
            onFocus={(event) => {
              const input = event.currentTarget;
              // 键盘弹起后把输入框留在可见区域，避免整页被顶走。
              window.setTimeout(() => {
                input.scrollIntoView({
                  block: "nearest",
                  behavior: "smooth",
                });
              }, 120);
            }}
          />
        </div>

        <button
          type="submit"
          className="btn btn--primary"
          disabled={busy || link.trim() === ""}
          aria-busy={busy}
        >
          {busy ? zh.actions.importing : zh.actions.import}
        </button>
      </form>
    </Sheet>
  );
}
