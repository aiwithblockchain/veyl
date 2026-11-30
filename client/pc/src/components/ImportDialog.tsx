import { useRef, useState, type KeyboardEvent } from "react";

import { toCommandError, type CommandError, type Profile } from "../api";
import { ErrorNote } from "./ErrorNote";

type Props = {
  onClose: () => void;
  onImported: (profile: Profile) => void;
  importUrl: (url: string) => Promise<Profile>;
  pickFile: () => Promise<string | null>;
  importFile: (path: string) => Promise<Profile>;
};

export function ImportDialog({
  onClose,
  onImported,
  importUrl,
  pickFile,
  importFile,
}: Props) {
  const [link, setLink] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);
  const dialogRef = useRef<HTMLDivElement>(null);

  // Tab 只在弹层内循环；Esc 关闭。焦点不跑到后面的配置列表上。
  const onDialogKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape") {
      if (!busy) {
        event.preventDefault();
        onClose();
      }
      return;
    }
    if (event.key !== "Tab") return;
    const focusable = dialogRef.current?.querySelectorAll<HTMLElement>(
      'button:not([disabled]), input:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])',
    );
    if (!focusable || focusable.length === 0) return;
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  };

  const submit = async () => {
    if (busy || link.trim() === "") return;
    setBusy(true);
    setError(null);
    try {
      const profile = await importUrl(link);
      onImported(profile);
    } catch (failure) {
      setError(await toCommandError(failure));
    } finally {
      setBusy(false);
    }
  };

  const chooseFile = async () => {
    if (busy) return;
    setError(null);
    try {
      const path = await pickFile();
      if (!path) return;
      setBusy(true);
      const profile = await importFile(path);
      onImported(profile);
    } catch (failure) {
      setError(await toCommandError(failure));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="overlay"
      role="presentation"
      onMouseDown={(event) => {
        // 只在遮罩本身上按下才关；在输入框里拖选、在按钮上拖动都不会命中。
        if (event.target === event.currentTarget && !busy) onClose();
      }}
    >
      <div
        className="dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="import-title"
        aria-describedby="import-body"
        ref={dialogRef}
        onKeyDown={onDialogKeyDown}
      >
        <h2 className="dialog__title" id="import-title">
          导入配置
        </h2>
        <p className="dialog__body" id="import-body">
          粘贴桌面端给出的订阅链接。链接里带令牌，导入后只保存在本机的密钥里。
        </p>

        <ErrorNote error={error} />

        <form
          onSubmit={(event) => {
            event.preventDefault();
            void submit();
          }}
        >
          <div className="field">
            <label className="field__label" htmlFor="subscription-link">
              订阅链接
            </label>
            <input
              id="subscription-link"
              className="field__input num"
              type="text"
              autoFocus
              spellCheck={false}
              autoComplete="off"
              placeholder="https://veyl:…@主机/v1/mobile/profile"
              value={link}
              onChange={(event) => setLink(event.target.value)}
            />
          </div>

          <div className="dialog__actions">
            <button
              type="button"
              className="link"
              onClick={() => void chooseFile()}
              disabled={busy}
            >
              从文件导入…
            </button>
            <div className="dialog__actions-right">
              <button
                type="button"
                className="btn btn--ghost"
                onClick={onClose}
                disabled={busy}
              >
                取消
              </button>
              <button
                type="submit"
                className="btn btn--primary"
                disabled={busy || link.trim() === ""}
              >
                {busy ? "导入中…" : "导入"}
              </button>
            </div>
          </div>
        </form>
      </div>
    </div>
  );
}
