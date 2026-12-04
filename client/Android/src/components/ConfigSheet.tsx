import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
} from "react";

import { ErrorNote } from "./ErrorNote";
import { syncLabel, zh } from "../i18n/zh";
import type { CommandError, Profile } from "../types";
import { useKeyboardInset } from "../utils/useKeyboardInset";

type Props = {
  profiles: Profile[];
  activeId: string | null;
  busy: boolean;
  refreshingId: string | null;
  /** 导入对话框打开时，抽屉整体不可交互。 */
  disabled?: boolean;
  /** 连接正在建立 / 断开：此时删除要等 op lock，先禁用。 */
  liveBusy: boolean;
  loadError: CommandError | null;
  actionError: CommandError | null;
  /** 正在连接 / 已连接的配置；删除前要先断开。 */
  liveProfileId: string | null;
  onSelect: (id: string) => Promise<boolean>;
  onRemove: (id: string) => Promise<boolean>;
  onRename: (id: string, name: string) => Promise<boolean>;
  onRefresh: (id: string) => Promise<boolean>;
  onReload: () => void;
  onClearError: () => void;
  onImport: () => void;
  onClose: () => void;
  onDisconnect: () => Promise<boolean>;
};

type MenuAnchor = {
  top: number;
  bottom: number;
  left: number;
  right: number;
};

export function ConfigSheet({
  profiles,
  activeId,
  busy,
  refreshingId,
  disabled = false,
  liveBusy,
  loadError,
  actionError,
  liveProfileId,
  onSelect,
  onRemove,
  onRename,
  onRefresh,
  onReload,
  onClearError,
  onImport,
  onClose,
  onDisconnect,
}: Props) {
  const [menuFor, setMenuFor] = useState<Profile | null>(null);
  const [menuAnchor, setMenuAnchor] = useState<MenuAnchor | null>(null);
  const [menuStyle, setMenuStyle] = useState<CSSProperties>({
    visibility: "hidden",
  });
  const menuRef = useRef<HTMLDivElement | null>(null);
  const [renaming, setRenaming] = useState<Profile | null>(null);
  const [confirming, setConfirming] = useState<Profile | null>(null);

  // 点菜单外部或另一行的 ⋯ 时收起。
  useEffect(() => {
    if (!menuFor) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Element)) {
        setMenuFor(null);
        return;
      }
      if (
        target.closest(".config-row__menu") ||
        target.closest(".config-row__more")
      ) {
        return;
      }
      setMenuFor(null);
    };
    document.addEventListener("pointerdown", onPointerDown);
    return () => document.removeEventListener("pointerdown", onPointerDown);
  }, [menuFor]);

  // sheet body 会裁剪绝对定位菜单；用 fixed 渲染并贴按钮右下方，空间不够时上翻。
  useLayoutEffect(() => {
    if (!menuFor || !menuAnchor || !menuRef.current) return;
    const menu = menuRef.current;
    const width = menu.offsetWidth;
    const height = menu.offsetHeight;
    const gap = 4;
    const margin = 8;
    let top = menuAnchor.bottom + gap;
    if (top + height > window.innerHeight - margin) {
      top = Math.max(margin, menuAnchor.top - gap - height);
    }
    const left = Math.min(
      Math.max(margin, menuAnchor.right - width),
      window.innerWidth - margin - width,
    );
    setMenuStyle({ top, left, visibility: "visible" });
  }, [menuFor, menuAnchor]);

  // 滚动 / 旋转时锚点会失效，直接收起比追着走更稳。
  useEffect(() => {
    if (!menuFor) return;
    const close = () => setMenuFor(null);
    window.addEventListener("scroll", close, true);
    window.addEventListener("resize", close);
    return () => {
      window.removeEventListener("scroll", close, true);
      window.removeEventListener("resize", close);
    };
  }, [menuFor]);

  // 导入页拉起时兜底收起菜单，避免它留在新一层下面。
  useEffect(() => {
    if (disabled) setMenuFor(null);
  }, [disabled]);

  const toggleMenu = (profile: Profile, button: HTMLElement) => {
    if (menuFor?.id === profile.id) {
      setMenuFor(null);
      return;
    }
    const rect = button.getBoundingClientRect();
    setMenuAnchor({
      top: rect.top,
      bottom: rect.bottom,
      left: rect.left,
      right: rect.right,
    });
    setMenuStyle({ visibility: "hidden" });
    setMenuFor(profile);
  };

  const startRename = (profile: Profile) => {
    setMenuFor(null);
    onClearError();
    setRenaming(profile);
  };

  // 对话框 / 导入页在上层时，抽屉内容对读屏与指针都不可达。
  const modalInert = disabled || renaming !== null || confirming !== null;

  return (
    <>
      <div className="modal" role="presentation" inert={modalInert}>
        <div
          className="modal__backdrop"
          aria-hidden="true"
          onClick={onClose}
        />
        <section
          className="sheet"
          role="dialog"
          aria-modal="true"
          aria-labelledby="config-sheet-title"
        >
          <header className="sheet__head">
            <h2 className="sheet__title" id="config-sheet-title">
              {zh.settings.configSection}
            </h2>
            <button
              type="button"
              className="icon-button"
              aria-label={zh.actions.close}
              onClick={onClose}
            >
              <CloseIcon />
            </button>
          </header>

          <div className="sheet__body">
            {loadError ? (
              <ErrorNote
                error={loadError}
                actions={
                  <button
                    type="button"
                    className="btn btn--ghost error-note__action"
                    onClick={onReload}
                  >
                    {zh.actions.reload}
                  </button>
                }
              />
            ) : null}

            {actionError && !renaming && !confirming ? (
              <ErrorNote
                error={actionError}
                actions={
                  <>
                    <button
                      type="button"
                      className="btn btn--ghost error-note__action"
                      onClick={onReload}
                    >
                      {zh.actions.reload}
                    </button>
                    <button
                      type="button"
                      className="btn btn--ghost error-note__action"
                      onClick={onClearError}
                    >
                      {zh.actions.close}
                    </button>
                  </>
                }
              />
            ) : null}

            {profiles.length === 0 ? (
              <p className="screen__body">{zh.profiles.emptyBody}</p>
            ) : (
              <ul className="config-list">
                {profiles.map((profile) => {
                  const active = profile.id === activeId;
                  const refreshing = profile.id === refreshingId;
                  return (
                    <li key={profile.id} className="config-list__item">
                      <div
                        className={`config-row${active ? " is-active" : ""}`}
                      >
                        <button
                          type="button"
                          className="config-row__main"
                          aria-current={active ? "true" : undefined}
                          disabled={busy}
                          onClick={() => {
                            void onSelect(profile.id);
                          }}
                        >
                          <span
                            className={`config-row__radio${
                              active ? " is-on" : ""
                            }`}
                            aria-hidden="true"
                          />
                          <span className="config-row__text">
                            <span className="config-row__name">
                              {profile.name}
                            </span>
                            <span className="config-row__meta">
                              {zh.profiles.meta(profile.node_count)} ·{" "}
                              {syncLabel(profile.sync_state)}
                            </span>
                          </span>
                        </button>

                        {refreshing ? (
                          <span
                            className="btn__spinner config-row__spinner"
                            role="status"
                            aria-label={zh.common.processing}
                          />
                        ) : null}

                        <button
                          type="button"
                          className="icon-button config-row__more"
                          aria-label={zh.profiles.moreAria(profile.name)}
                          aria-expanded={menuFor?.id === profile.id}
                          disabled={busy || refreshing}
                          onClick={(event) => {
                            toggleMenu(profile, event.currentTarget);
                          }}
                        >
                          <MoreIcon />
                        </button>
                      </div>
                    </li>
                  );
                })}
              </ul>
            )}
          </div>

          <footer className="sheet__foot">
            <button
              type="button"
              className="btn btn--ghost btn--block"
              onClick={onImport}
            >
              {zh.android.importSubscription}
            </button>
          </footer>
        </section>
      </div>

      {menuFor ? (
        <div
          ref={menuRef}
          className="config-row__menu"
          style={menuStyle}
        >
          <button
            type="button"
            className="config-row__menu-item"
            disabled={busy}
            onClick={() => startRename(menuFor)}
          >
            {zh.actions.rename}
          </button>
          <button
            type="button"
            className="config-row__menu-item is-danger"
            disabled={
              busy || (menuFor.id === liveProfileId && liveBusy)
            }
            aria-label={
              menuFor.id === liveProfileId && liveBusy
                ? `${zh.actions.delete}：${zh.profiles.deleteBusyHint}`
                : undefined
            }
            onClick={() => {
              setMenuFor(null);
              onClearError();
              setConfirming(menuFor);
            }}
          >
            {zh.actions.delete}
          </button>
          <button
            type="button"
            className="config-row__menu-item"
            disabled={busy || refreshingId !== null}
            onClick={() => {
              setMenuFor(null);
              void onRefresh(menuFor.id);
            }}
          >
            {zh.profiles.refresh}
          </button>
        </div>
      ) : null}

      {renaming ? (
        <RenameDialog
          profile={renaming}
          busy={busy}
          error={actionError}
          onCancel={() => {
            onClearError();
            setRenaming(null);
          }}
          onSave={onRename}
          onSaved={() => setRenaming(null)}
        />
      ) : null}

      {confirming ? (
        <DeleteDialog
          live={confirming.id === liveProfileId}
          busy={busy}
          error={actionError}
          onCancel={() => setConfirming(null)}
          onConfirm={async () => {
            const profile = confirming;
            if (profile.id === liveProfileId) {
              const disconnected = await onDisconnect();
              if (!disconnected) {
                // hero 已报断连错误；收起抽屉让用户看到。
                setConfirming(null);
                onClose();
                return;
              }
            }
            const removed = await onRemove(profile.id);
            if (removed) setConfirming(null);
          }}
        />
      ) : null}
    </>
  );
}

type RenameProps = {
  profile: Profile;
  busy: boolean;
  error: CommandError | null;
  onCancel: () => void;
  onSave: (id: string, name: string) => Promise<boolean>;
  onSaved: () => void;
};

export function RenameDialog({
  profile,
  busy,
  error,
  onCancel,
  onSave,
  onSaved,
}: RenameProps) {
  const [draft, setDraft] = useState(profile.name);
  const [lift, setLift] = useState(0);
  const panelRef = useRef<HTMLFormElement | null>(null);
  const name = draft.trim();
  const keyboardInset = useKeyboardInset();

  // 只在面板本来会被键盘盖住时抬；已经放得下就不加 padding。
  useEffect(() => {
    const height = panelRef.current?.offsetHeight ?? 0;
    const wouldOverlap =
      keyboardInset > 0 &&
      height > 0 &&
      (window.innerHeight + height) / 2 >
        window.innerHeight - keyboardInset;
    setLift(wouldOverlap ? keyboardInset : 0);
  }, [keyboardInset]);

  return (
    <div
      className="dialog dialog--keyboard"
      style={{ paddingBottom: lift > 0 ? lift + 16 : undefined }}
      role="presentation"
    >
      <div
        className="dialog__backdrop"
        aria-hidden="true"
        onClick={() => {
          if (!busy) onCancel();
        }}
      />
      <form
        ref={panelRef}
        className="dialog__panel"
        role="dialog"
        aria-modal="true"
        aria-labelledby="rename-title"
        onSubmit={(event) => {
          event.preventDefault();
          if (name === "" || busy) return;
          void onSave(profile.id, name).then((saved) => {
            if (saved) onSaved();
          });
        }}
      >
        <h2 className="dialog__title" id="rename-title">
          {zh.actions.rename}
        </h2>
        <div className="field">
          <label className="field__label" htmlFor="rename-input">
            {zh.profiles.nameLabel}
          </label>
          <input
            id="rename-input"
            className="field__input"
            type="text"
            autoFocus
            autoComplete="off"
            value={draft}
            onChange={(event) => setDraft(event.target.value)}
          />
        </div>
        {error ? <ErrorNote error={error} /> : null}
        <div className="dialog__actions">
          <button
            type="button"
            className="btn btn--ghost"
            onClick={onCancel}
            disabled={busy}
          >
            {zh.actions.cancel}
          </button>
          <button
            type="submit"
            className="btn btn--primary"
            disabled={busy || name === ""}
          >
            {zh.actions.rename}
          </button>
        </div>
      </form>
    </div>
  );
}

type DeleteProps = {
  live: boolean;
  busy: boolean;
  error: CommandError | null;
  onCancel: () => void;
  onConfirm: () => Promise<void>;
};

export function DeleteDialog({
  live,
  busy,
  error,
  onCancel,
  onConfirm,
}: DeleteProps) {
  const [deleting, setDeleting] = useState(false);
  const pending = busy || deleting;

  return (
    <div className="dialog" role="presentation">
      <div
        className="dialog__backdrop"
        aria-hidden="true"
        onClick={() => {
          if (!pending) onCancel();
        }}
      />
      <div
        className="dialog__panel"
        role="dialog"
        aria-modal="true"
        aria-labelledby="delete-title"
      >
        <h2 className="dialog__title" id="delete-title">
          {zh.actions.confirmDelete}
        </h2>
        <p className="dialog__text">
          {live ? zh.profiles.deleteConfirmConnected : zh.profiles.deleteConfirm}
        </p>
        {error ? <ErrorNote error={error} /> : null}
        <div className="dialog__actions">
          <button
            type="button"
            className="btn btn--ghost"
            onClick={onCancel}
            disabled={pending}
          >
            {zh.actions.cancel}
          </button>
          <button
            type="button"
            className="btn btn--danger"
            disabled={pending}
            aria-busy={pending}
            onClick={() => {
              setDeleting(true);
              void onConfirm().finally(() => setDeleting(false));
            }}
          >
            {pending ? (
              <span className="btn__spinner" aria-hidden="true" />
            ) : null}
            {zh.actions.confirmDelete}
          </button>
        </div>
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

function MoreIcon() {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
      <path
        fill="currentColor"
        d="M12 8a2 2 0 1 0 0-4 2 2 0 0 0 0 4zm0 2a2 2 0 1 0 0 4 2 2 0 0 0 0-4zm0 6a2 2 0 1 0 0 4 2 2 0 0 0 0-4z"
      />
    </svg>
  );
}
