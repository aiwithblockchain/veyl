import { useRef, useState, type KeyboardEvent } from "react";

import { toCommandError, type CommandError, type Profile } from "../api";
import { ErrorNote } from "./ErrorNote";

type Props = {
  onClose: () => void;
  onImported: (profile: Profile) => void;
  importUrl: (url: string) => Promise<Profile>;
  pickFile: () => Promise<string | null>;
  /** 这条链接已经导入过时返回那条配置，否则 null。 */
  findDuplicateUrl: (url: string) => Promise<Profile | null>;
  /** 选中的文件和已经导入过的那份一样时返回那条配置，否则 null。 */
  findDuplicate: (path: string) => Promise<Profile | null>;
  importFile: (path: string) => Promise<Profile>;
};

/** 查重命中的那一次导入：留着重新执行它所需的一切。 */
type Pending =
  | { kind: "url"; url: string; existing: Profile }
  | { kind: "file"; path: string; existing: Profile };

/** 命中重复时那句说明，按来源分。 */
function duplicateNotice(pending: Pending): string {
  return pending.kind === "file"
    ? `这份文件和已经导入的《${pending.existing.name}》是同一份内容。`
    : `这个链接和已经导入的《${pending.existing.name}》是同一个订阅。`;
}

export function ImportDialog({
  onClose,
  onImported,
  importUrl,
  pickFile,
  findDuplicateUrl,
  findDuplicate,
  importFile,
}: Props) {
  const [link, setLink] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);
  /** 命中了重复：先问一句，确认了才导。 */
  const [pending, setPending] = useState<Pending | null>(null);
  const dialogRef = useRef<HTMLDivElement>(null);

  // Esc 与点击遮罩先退掉这一步询问，再退整个弹层。
  const dismiss = () => {
    if (pending) setPending(null);
    else onClose();
  };

  // Tab 只在弹层内循环；Esc 关闭。焦点不跑到后面的配置列表上。
  const onDialogKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape") {
      if (!busy) {
        event.preventDefault();
        dismiss();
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
    setPending(null);
    try {
      const existing = await findDuplicateUrl(link);
      if (existing) {
        setPending({ kind: "url", url: link, existing });
        return;
      }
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
    setPending(null);
    try {
      const path = await pickFile();
      if (!path) return;
      setBusy(true);
      const existing = await findDuplicate(path);
      if (existing) {
        setPending({ kind: "file", path, existing });
        return;
      }
      const profile = await importFile(path);
      onImported(profile);
    } catch (failure) {
      setError(await toCommandError(failure));
    } finally {
      setBusy(false);
    }
  };

  /** 用户看过提示后仍然要导这一份。 */
  const importAnyway = async () => {
    if (!pending || busy) return;
    setBusy(true);
    setError(null);
    try {
      const profile =
        pending.kind === "file"
          ? await importFile(pending.path)
          : await importUrl(pending.url);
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
        if (event.target === event.currentTarget && !busy) dismiss();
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
          {pending
            ? duplicateNotice(pending)
            : "粘贴主客户端给出的订阅链接。链接里带令牌，导入后只保存在本机的密钥里。"}
        </p>

        <ErrorNote error={error} />

        {pending ? (
          <div
            className="dialog__confirm"
            role="group"
            aria-label={`确认重复导入 ${pending.existing.name}`}
          >
            <span className="dialog__confirm-text">
              {pending.kind === "file"
                ? "再导一份，左栏会多出一条一样的配置。"
                : "再导一份，左栏会多出一条一样的配置，两条都会各自刷新。"}
            </span>
            <div className="dialog__confirm-actions">
              <button
                type="button"
                className="btn btn--ghost"
                onClick={dismiss}
                disabled={busy}
              >
                取消
              </button>
              <button
                type="button"
                className="btn btn--primary"
                onClick={() => void importAnyway()}
                disabled={busy}
              >
                {busy ? "导入中…" : "仍然导入"}
              </button>
            </div>
          </div>
        ) : (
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
        )}
      </div>
    </div>
  );
}
