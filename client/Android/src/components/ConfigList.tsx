import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
} from "react";

import { createPortal } from "react-dom";

import { ErrorNote } from "./ErrorNote";
import { syncLabel, zh } from "../i18n/zh";
import { useKeyboardLift } from "../utils/useKeyboardInset";
import type { CommandError, Profile } from "../types";

type Props = {
  profiles: Profile[];
  activeId: string | null;
  busy: boolean;
  refreshingId: string | null;
  /** 导入对话框打开时整块不可交互。 */
  disabled?: boolean;
  /** 连接正在建立 / 断开：此时删除要等 op lock，先禁用。 */
  liveBusy: boolean;
  /** 正在连接 / 已连接的配置；删除前要先断开。 */
  liveProfileId: string | null;
  loadError: CommandError | null;
  actionError: CommandError | null;
  /** 设置页用它给断开失败一个落点；抽屉没有这个通道。 */
  connectionError?: CommandError | null;
  onSelect: (id: string) => Promise<boolean>;
  onRemove: (id: string) => Promise<boolean>;
  onRename: (id: string, name: string) => Promise<boolean>;
  onRefresh: (id: string) => Promise<boolean>;
  onReload: () => void;
  onClearError: () => void;
  onClearConnectionError?: () => void;
  onDisconnect: () => Promise<boolean>;
  /** 改名 / 删除对话框打开时通知外层给底层内容加 inert。 */
  onOverlayChange?: (open: boolean) => void;
  /** live 配置断开失败：抽屉要收起让 hero 的错误可见；缺省则留在对话框里。 */
  onDisconnectFailed?: () => void;
};

type MenuAnchor = {
  top: number;
  bottom: number;
  left: number;
  right: number;
};

/** 紧凑时间：今天只给时刻，当年给「MM-DD HH:mm」，跨年带年份避免歧义。 */
function compactSyncTime(millis: number): string {
  const date = new Date(millis);
  const now = new Date();
  const pad = (value: number) => String(value).padStart(2, "0");
  const time = `${pad(date.getHours())}:${pad(date.getMinutes())}`;
  const sameYear = date.getFullYear() === now.getFullYear();
  if (
    sameYear &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate()
  ) {
    return zh.settings.syncToday(time);
  }
  const day = `${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
  return sameYear ? `${day} ${time}` : `${date.getFullYear()}-${day} ${time}`;
}

/** 同步状态行：有 sync_error 时显示具体原因（401/403/429/网络）。 */
function syncLine(profile: Profile): string {
  if (profile.sync_error) {
    return profile.sync_state === "failed"
      ? `${zh.settings.syncFailed} · ${profile.sync_error}`
      : profile.sync_error;
  }
  if (profile.sync_state === "never") return syncLabel("never");
  if (profile.sync_state === "unauthorized") {
    return syncLabel("unauthorized");
  }
  if (profile.last_synced_at === null) return zh.settings.neverSynced;
  return compactSyncTime(profile.last_synced_at);
}

/** 配置抽屉与设置页共用的配置列表：行、溢出菜单、改名 / 删除对话框。 */
export function ConfigList({
  profiles,
  activeId,
  busy,
  refreshingId,
  disabled = false,
  liveBusy,
  liveProfileId,
  loadError,
  actionError,
  connectionError = null,
  onSelect,
  onRemove,
  onRename,
  onRefresh,
  onReload,
  onClearError,
  onClearConnectionError,
  onDisconnect,
  onOverlayChange,
  onDisconnectFailed,
}: Props) {
  const [menuFor, setMenuFor] = useState<Profile | null>(null);
  const [menuAnchor, setMenuAnchor] = useState<MenuAnchor | null>(null);
  const [menuStyle, setMenuStyle] = useState<CSSProperties>({
    visibility: "hidden",
  });
  const menuRef = useRef<HTMLDivElement | null>(null);
  // Escape 关闭后把焦点还给打开菜单的 ⋯。
  const menuTriggerRef = useRef<HTMLElement | null>(null);
  const [renaming, setRenaming] = useState<Profile | null>(null);
  const [confirming, setConfirming] = useState<Profile | null>(null);
  const overlayOpen = renaming !== null || confirming !== null;

  useEffect(() => {
    onOverlayChange?.(overlayOpen);
  }, [overlayOpen, onOverlayChange]);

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

  // 滚动容器会裁剪绝对定位菜单；用 fixed 渲染并贴按钮，空间不够时上翻。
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

  // 菜单在 body 层、位于 aria-modal 之外，读写焦点是进入它的唯一通道：
  // 可见后把焦点放到第一项。
  useLayoutEffect(() => {
    if (!menuFor || menuStyle.visibility !== "visible") return;
    menuRef.current
      ?.querySelector<HTMLElement>('[role="menuitem"]:not(:disabled)')
      ?.focus();
  }, [menuFor, menuStyle]);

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

  const closeMenu = (restoreFocus = false) => {
    setMenuFor(null);
    if (!restoreFocus) return;
    const trigger = menuTriggerRef.current;
    if (trigger?.isConnected) trigger.focus();
  };

  const onMenuKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      closeMenu(true);
      return;
    }
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const items = Array.from(
      menuRef.current?.querySelectorAll<HTMLElement>(
        '[role="menuitem"]:not(:disabled)',
      ) ?? [],
    );
    if (items.length === 0) return;
    const current = items.indexOf(document.activeElement as HTMLElement);
    const step = event.key === "ArrowDown" ? 1 : -1;
    const next =
      current === -1
        ? step === 1
          ? 0
          : items.length - 1
        : (current + step + items.length) % items.length;
    items[next].focus();
  };

  const toggleMenu = (profile: Profile, button: HTMLElement) => {
    if (menuFor?.id === profile.id) {
      setMenuFor(null);
      return;
    }
    menuTriggerRef.current = button;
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

  const startDelete = (profile: Profile) => {
    setMenuFor(null);
    onClearError();
    onClearConnectionError?.();
    setConfirming(profile);
  };

  return (
    <>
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

      {actionError && !overlayOpen ? (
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
              <li key={profile.id}>
                <div className={`config-row${active ? " is-active" : ""}`}>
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
                      <span className="config-row__name">{profile.name}</span>
                      <span className="config-row__meta">
                        {zh.profiles.meta(profile.node_count)} ·{" "}
                        {syncLine(profile)}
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
                    aria-haspopup="menu"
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

      {/* 菜单与对话框挂到 body：外层 inert 才不会把对话框自己也禁掉，
          fixed 定位也不会被滚动容器或抽屉动画的 transform 拦住。 */}
      {createPortal(
        <>
          {menuFor ? (
            <div
              ref={menuRef}
              className="config-row__menu"
              style={menuStyle}
              role="menu"
              aria-label={zh.profiles.moreAria(menuFor.name)}
              onKeyDown={onMenuKeyDown}
            >
              <button
                type="button"
                role="menuitem"
                className="config-row__menu-item"
                disabled={busy}
                onClick={() => startRename(menuFor)}
              >
                {zh.actions.rename}
              </button>
              <button
                type="button"
                role="menuitem"
                className="config-row__menu-item is-danger"
                disabled={busy || (menuFor.id === liveProfileId && liveBusy)}
                aria-label={
                  menuFor.id === liveProfileId && liveBusy
                    ? `${zh.actions.delete}：${zh.profiles.deleteBusyHint}`
                    : undefined
                }
                onClick={() => startDelete(menuFor)}
              >
                {zh.actions.delete}
              </button>
              <button
                type="button"
                role="menuitem"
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
              error={actionError ?? connectionError}
              onCancel={() => setConfirming(null)}
              onConfirm={async () => {
                const profile = confirming;
                if (profile.id === liveProfileId) {
                  const disconnected = await onDisconnect();
                  if (!disconnected) {
                    if (onDisconnectFailed) {
                      setConfirming(null);
                      onDisconnectFailed();
                    }
                    return;
                  }
                }
                const removed = await onRemove(profile.id);
                if (removed) setConfirming(null);
              }}
            />
          ) : null}
        </>,
        document.body,
      )}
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

function RenameDialog({
  profile,
  busy,
  error,
  onCancel,
  onSave,
  onSaved,
}: RenameProps) {
  const [draft, setDraft] = useState(profile.name);
  const panelRef = useRef<HTMLFormElement | null>(null);
  const name = draft.trim();

  // 只在面板本来会被键盘盖住时抬；错误条等让面板变高后由 ResizeObserver 重算。
  const lift = useKeyboardLift(panelRef, (inset) => {
    if (inset === 0) return 0;
    const height = panelRef.current?.offsetHeight ?? 0;
    const wouldOverlap =
      height > 0 &&
      (window.innerHeight + height) / 2 > window.innerHeight - inset;
    return wouldOverlap ? inset : 0;
  });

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

function DeleteDialog({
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
