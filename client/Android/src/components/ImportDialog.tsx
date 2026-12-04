import { useEffect, useRef, useState } from "react";
import { readText } from "@tauri-apps/plugin-clipboard-manager";

import { checkLinkShape, toCommandError } from "../api/profileApi";
import { ErrorNote } from "./ErrorNote";
import { zh } from "../i18n/zh";
import type { CommandError, ImportResult } from "../types";
import { useKeyboardInset } from "../utils/useKeyboardInset";

type Props = {
  onClose: () => void;
  onImported: (result: ImportResult) => void;
  importUrl: (url: string) => Promise<ImportResult>;
};

export function ImportDialog({ onClose, onImported, importUrl }: Props) {
  const [link, setLink] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);
  const [pasteNotice, setPasteNotice] = useState<
    "empty" | "failed" | null
  >(null);
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const formRef = useRef<HTMLFormElement | null>(null);
  const keyboardInset = useKeyboardInset();
  const [lift, setLift] = useState(0);
  // 双击提交时 state 还没刷新，用 ref 挡住第二次。
  const submitting = useRef(false);

  // 全屏页自己滚动：内容底边会落到键盘下面时给 body 补 padding，按钮才滚得上来。
  useEffect(() => {
    if (keyboardInset === 0) {
      setLift(0);
      return;
    }
    const body = bodyRef.current;
    const form = formRef.current;
    if (!body || !form) return;
    const visibleBottom = window.innerHeight - keyboardInset;
    const overflowing = body.scrollHeight > body.clientHeight;
    setLift(
      overflowing || form.getBoundingClientRect().bottom > visibleBottom
        ? keyboardInset
        : 0,
    );
  }, [keyboardInset]);

  const canSubmit = link.trim() !== "" && !busy;

  const submit = async () => {
    if (submitting.current || !canSubmit) return;
    submitting.current = true;
    setBusy(true);
    setError(null);
    try {
      checkLinkShape(link);
      const result = await importUrl(link);
      onImported(result);
    } catch (failure) {
      setError(toCommandError(failure));
    } finally {
      submitting.current = false;
      setBusy(false);
    }
  };

  const paste = async () => {
    setPasteNotice(null);
    try {
      const text = await readText();
      if (text.trim() === "") {
        setPasteNotice("empty");
        return;
      }
      setLink(text.trim());
    } catch {
      setPasteNotice("failed");
    }
  };

  return (
    <div
      className="fullscreen"
      role="dialog"
      aria-modal="true"
      aria-labelledby="import-title"
    >
      <header className="fullscreen__head">
        <h1 className="fullscreen__title" id="import-title">
          {zh.android.importSubscription}
        </h1>
        <button
          type="button"
          className="icon-button"
          aria-label={zh.actions.close}
          onClick={onClose}
          disabled={busy}
        >
          <CloseIcon />
        </button>
      </header>

      <div
        ref={bodyRef}
        className="fullscreen__body"
        style={{ paddingBottom: lift > 0 ? lift + 16 : undefined }}
      >
        <p className="screen__body">{zh.importSheet.body}</p>

        {error ? <ErrorNote error={error} /> : null}

        <form
          ref={formRef}
          className="import-form"
          onSubmit={(event) => {
            event.preventDefault();
            void submit();
          }}
        >
          <div className="field">
            <div className="field__head">
              <label className="field__label" htmlFor="import-link">
                {zh.importSheet.label}
              </label>
              <button
                type="button"
                className="btn btn--ghost"
                onClick={() => void paste()}
                disabled={busy}
              >
                {zh.importSheet.paste}
              </button>
            </div>
            <textarea
              id="import-link"
              className="field__input field__input--area"
              rows={4}
              inputMode="url"
              autoFocus
              spellCheck={false}
              autoComplete="off"
              autoCapitalize="none"
              autoCorrect="off"
              placeholder={zh.importSheet.placeholder}
              value={link}
              onChange={(event) => {
                setLink(event.target.value);
                setPasteNotice(null);
              }}
            />
            {pasteNotice ? (
              <p className="screen__body" role="status">
                {pasteNotice === "empty"
                  ? zh.importSheet.pasteEmpty
                  : zh.importSheet.pasteFailed}
              </p>
            ) : null}
          </div>

          <button
            type="submit"
            className="btn btn--primary btn--block"
            disabled={!canSubmit}
            aria-busy={busy}
          >
            {busy ? (
              <span className="btn__spinner" aria-hidden="true" />
            ) : null}
            {busy ? zh.actions.importing : zh.actions.import}
          </button>
        </form>
      </div>
    </div>
  );
}

function CloseIcon() {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
      <path
        fill="currentColor"
        d="M19 6.41 17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z"
      />
    </svg>
  );
}
