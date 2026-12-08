import { useRef, useState, type KeyboardEvent } from "react";

import { toCommandError, type CommandError, type Profile } from "../api";
import { ErrorNote } from "./ErrorNote";

type Props = {
  profile: Profile;
  /** 交给后端换上这条链接；成功返回换好的那条配置。 */
  save: (id: string, url: string) => Promise<Profile>;
  /** 这条链接已经属于另一条配置时返回那一条，否则 null。 */
  findDuplicateUrl: (url: string) => Promise<Profile | null>;
  onSaved: (profile: Profile) => void;
  onClose: () => void;
};

/**
 * 「编辑信息」：在原来这条配置上换掉订阅链接。
 *
 * 令牌轮换之后旧链接失效，用户手里只有一条新链接；照着导入再导一遍只会多出一条
 * 各刷各的配置。这里换链接，名称、接管方式与流量范围都留在原地。
 *
 * **不回显现有链接**——链接连同令牌只存在系统密钥存储里，界面上一律只出现主机名。
 */
export function EditProfileDialog({
  profile,
  save,
  findDuplicateUrl,
  onSaved,
  onClose,
}: Props) {
  const [link, setLink] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);
  /** 这条链接已经属于另一条配置：先说一句，确认了才写。 */
  const [pending, setPending] = useState<Profile | null>(null);
  const dialogRef = useRef<HTMLDivElement>(null);

  const host = profile.source.kind === "subscription" ? profile.source.host : "";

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
      if (existing && existing.id !== profile.id) {
        setPending(existing);
        return;
      }
      onSaved(await save(profile.id, link));
    } catch (failure) {
      setError(await toCommandError(failure));
    } finally {
      setBusy(false);
    }
  };

  /** 用户看过提示后仍然要写这一条。 */
  const saveAnyway = async () => {
    if (!pending || busy) return;
    setBusy(true);
    setError(null);
    try {
      onSaved(await save(profile.id, link));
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
        aria-labelledby="edit-profile-title"
        aria-describedby="edit-profile-body"
        ref={dialogRef}
        onKeyDown={onDialogKeyDown}
      >
        <h2 className="dialog__title" id="edit-profile-title">
          编辑配置信息
        </h2>
        <p className="dialog__body" id="edit-profile-body">
          {pending
            ? `这个链接和已经导入的《${pending.name}》是同一个订阅。`
            : `这套配置的来源是 ${host}。粘贴主客户端重新生成的链接，名称、接管方式与流量范围都会保留；保存后会按新链接重新拉取一次节点。`}
        </p>

        <ErrorNote error={error} />

        {pending ? (
          <div
            className="dialog__confirm"
            role="group"
            aria-label={`确认重复链接 ${pending.name}`}
          >
            <span className="dialog__confirm-text">
              再保存一次，两条配置会各自刷新同一份订阅。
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
                onClick={() => void saveAnyway()}
                disabled={busy}
              >
                {busy ? "保存中…" : "仍然保存"}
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
              <label className="field__label" htmlFor="edit-subscription-link">
                订阅链接
              </label>
              <input
                id="edit-subscription-link"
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

            <div className="dialog__actions dialog__actions--end">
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
                {busy ? "保存中…" : "保存"}
              </button>
            </div>
          </form>
        )}
      </div>
    </div>
  );
}
