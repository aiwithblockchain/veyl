import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

import { zh, syncLabel } from "../i18n/zh";
import { formatSyncTime } from "../utils/time";
import type { CommandError, Profile } from "../types";
import { ErrorNote } from "./ErrorNote";
import { MoreIcon, RefreshIcon } from "./icons";

type Props = {
  profiles: Profile[];
  activeId: string | null;
  /** 正在连接 / 已连接的配置；删除确认要额外说明会断开。 */
  liveProfileId: string | null;
  busy: boolean;
  /** 正在刷新的配置；与主页配置栏共用同一状态。 */
  refreshingId: string | null;
  error: CommandError | null;
  onSelect: (id: string) => void;
  onRemove: (id: string) => void;
  onRename: (id: string, name: string) => void;
  onRefresh: (id: string) => Promise<boolean>;
  onImportNewLink: () => void;
  onDismissError: () => void;
};

/** 同名配置靠创建时间区分（I-2）。 */
function duplicatedNames(profiles: Profile[]): Set<string> {
  const counts = new Map<string, number>();
  for (const profile of profiles) {
    counts.set(profile.name, (counts.get(profile.name) ?? 0) + 1);
  }
  return new Set(
    [...counts].filter(([, count]) => count > 1).map(([name]) => name),
  );
}

function formatCreatedAt(millis: number): string {
  const date = new Date(millis);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(
    date.getDate(),
  )} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/** 设置页里的配置管理：选中、重命名、刷新、删除、导入。 */
export function ProfileManager({
  profiles,
  activeId,
  liveProfileId,
  busy,
  refreshingId,
  error,
  onSelect,
  onRemove,
  onRename,
  onRefresh,
  onImportNewLink,
  onDismissError,
}: Props) {
  const [menuFor, setMenuFor] = useState<string | null>(null);
  const [confirmFor, setConfirmFor] = useState<string | null>(null);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const [notice, setNotice] = useState<string | null>(null);
  // Esc / Enter 之后可能还会来一次 blur；用它吞掉重复保存。
  const skipSave = useRef(false);
  const sheetRef = useRef<HTMLDivElement | null>(null);
  const confirmRef = useRef<HTMLDivElement | null>(null);
  const duplicated = duplicatedNames(profiles);
  const menuProfile = menuFor
    ? (profiles.find((profile) => profile.id === menuFor) ?? null)
    : null;
  const confirmProfile = confirmFor
    ? (profiles.find((profile) => profile.id === confirmFor) ?? null)
    : null;

  // 列表变化（刷新、外部删除）后，别让浮层停在已经不存在的配置上。
  useEffect(() => {
    if (menuFor && !profiles.some((profile) => profile.id === menuFor)) {
      setMenuFor(null);
    }
    if (confirmFor && !profiles.some((profile) => profile.id === confirmFor)) {
      setConfirmFor(null);
    }
  }, [profiles, menuFor, confirmFor]);

  // 浮层打开期间：Esc 关闭、锁住背后页面的滚动。
  useEffect(() => {
    if (!menuFor && !confirmFor) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setMenuFor(null);
        setConfirmFor(null);
      }
    };
    document.addEventListener("keydown", onKeyDown);
    const previousOverflow = document.body.style.overflow;
    document.body.style.overflow = "hidden";
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      document.body.style.overflow = previousOverflow;
    };
  }, [menuFor, confirmFor]);

  // 打开时把焦点放进浮层，键盘 / 读屏用户不会落在背后的列表上。
  useEffect(() => {
    if (!menuFor) return;
    const frame = window.requestAnimationFrame(() => {
      sheetRef.current?.querySelector<HTMLElement>("[role='menuitem']")?.focus();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [menuFor]);

  useEffect(() => {
    if (confirmFor) confirmRef.current?.focus();
  }, [confirmFor]);

  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), 2400);
    return () => window.clearTimeout(timer);
  }, [notice]);

  const startEditing = (profile: Profile) => {
    skipSave.current = false;
    setDraft(profile.name);
    setEditingId(profile.id);
    setMenuFor(null);
    setConfirmFor(null);
  };

  const cancelEditing = () => {
    skipSave.current = true;
    setEditingId(null);
  };

  const saveName = (profile: Profile) => {
    if (skipSave.current) {
      skipSave.current = false;
      return;
    }
    const name = draft.trim();
    // Enter 保存后输入框卸载，部分平台还会补一次 blur；标记吞掉它。
    skipSave.current = true;
    setEditingId(null);
    if (name === "" || name === profile.name) return;
    onRename(profile.id, name);
  };

  return (
    <div className="profile-manager">
      {error ? (
        <ErrorNote
          error={error}
          actions={
            <button
              type="button"
              className="btn btn--ghost notice__action"
              onClick={onDismissError}
            >
              {zh.actions.dismiss}
            </button>
          }
        />
      ) : null}
      {busy ? (
        <p className="profile-manager__busy" role="status">
          {zh.common.processing}
        </p>
      ) : null}
      {notice ? (
        <p className="profile-manager__notice" role="status">
          {notice}
        </p>
      ) : null}

      {profiles.length === 0 ? (
        <div className="settings__empty">
          <p className="settings__empty-title">{zh.profiles.emptyTitle}</p>
          <p className="settings__empty-body">{zh.profiles.emptyBody}</p>
        </div>
      ) : (
        <ul className="profile-list">
          {profiles.map((profile) => {
            const active = profile.id === activeId;
            const editing = editingId === profile.id;
            const unauthorized = profile.sync_state === "unauthorized";
            const meta = [
              zh.profiles.meta(profile.node_count),
              duplicated.has(profile.name)
                ? `创建于 ${formatCreatedAt(profile.created_at)}`
                : null,
            ]
              .filter(Boolean)
              .join(" · ");
            const syncLine = profile.sync_error
              ? profile.sync_state === "failed"
                ? `${syncLabel("failed")} · ${profile.sync_error}`
                : profile.sync_error
              : profile.sync_state === "never"
                ? syncLabel("never")
                : zh.settings.lastSync(
                    formatSyncTime(profile.last_synced_at),
                  );
            const statusClass = unauthorized
              ? " is-unauthorized"
              : profile.sync_error
                ? " is-warning"
                : "";
            return (
              <li key={profile.id}>
                <div className={`profile-row${active ? " is-active" : ""}`}>
                  {editing ? (
                    <div className="profile-row__main">
                      <input
                        className="profile-row__input"
                        aria-label={zh.profiles.nameLabel}
                        autoFocus
                        value={draft}
                        onChange={(event) => setDraft(event.target.value)}
                        onFocus={(event) =>
                          event.currentTarget.scrollIntoView({
                            block: "nearest",
                          })
                        }
                        onBlur={() => saveName(profile)}
                        onKeyDown={(event) => {
                          if (event.key === "Enter") {
                            event.preventDefault();
                            saveName(profile);
                          } else if (event.key === "Escape") {
                            event.preventDefault();
                            cancelEditing();
                          }
                        }}
                      />
                      <span className="profile-row__meta">{meta}</span>
                      <span className={`profile-row__status${statusClass}`}>
                        {syncLine}
                      </span>
                    </div>
                  ) : (
                    <button
                      type="button"
                      className="profile-row__main"
                      aria-current={active ? "true" : undefined}
                      disabled={busy}
                      onClick={() => onSelect(profile.id)}
                    >
                      <span className="profile-row__name">{profile.name}</span>
                      <span className="profile-row__meta">{meta}</span>
                      <span className={`profile-row__status${statusClass}`}>
                        {syncLine}
                      </span>
                    </button>
                  )}
                  <button
                    type="button"
                    className={`btn btn--icon profile-row__refresh${
                      refreshingId === profile.id ? " is-spinning" : ""
                    }`}
                    aria-label={zh.profiles.refreshAria(profile.name)}
                    title={zh.profiles.refreshAria(profile.name)}
                    aria-busy={refreshingId === profile.id}
                    disabled={
                      busy || unauthorized || refreshingId !== null
                    }
                    onClick={() => {
                      setNotice(null);
                      void onRefresh(profile.id).then((ok) => {
                        if (!ok) return;
                        setNotice(
                          profile.id === liveProfileId
                            ? zh.profiles.refreshLiveHint
                            : zh.settings.refreshed,
                        );
                      });
                    }}
                  >
                    <RefreshIcon />
                  </button>
                  <button
                    type="button"
                    className="btn btn--icon profile-row__more"
                    aria-label={zh.profiles.moreAria(profile.name)}
                    aria-haspopup="menu"
                    aria-expanded={menuFor === profile.id}
                    disabled={busy || editing}
                    onClick={() => {
                      setConfirmFor(null);
                      setMenuFor(menuFor === profile.id ? null : profile.id);
                    }}
                  >
                    <MoreIcon />
                  </button>
                </div>

                {unauthorized ? (
                  <button
                    type="button"
                    className="profile-row__reimport"
                    disabled={busy}
                    onClick={onImportNewLink}
                  >
                    {zh.profiles.reimport}
                  </button>
                ) : null}
              </li>
            );
          })}
        </ul>
      )}

      {/*
        iOS 操作习惯：菜单从底部浮起，遮罩隔开列表；点遮罩或「取消」关闭。
        浮层挂在列表外，展开时不会改变任何一行的高度。
        portal 到 body：`.page` 的滚动容器会裁剪 fixed 浮层，遮罩盖不住 tab bar。
      */}
      {createPortal(
        <>
          {menuProfile ? (
            <div
              className="overlay"
              role="presentation"
              onMouseDown={(event) => {
                if (event.target === event.currentTarget) setMenuFor(null);
              }}
            >
              <div
                ref={sheetRef}
                className="action-sheet"
                role="menu"
                aria-label={zh.profiles.moreAria(menuProfile.name)}
              >
                <div className="action-sheet__panel">
                  <p className="action-sheet__caption" role="presentation">
                    {menuProfile.name}
                  </p>
                  <button
                    type="button"
                    role="menuitem"
                    className="action-sheet__item"
                    disabled={busy}
                    onClick={() => startEditing(menuProfile)}
                  >
                    {zh.actions.rename}
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    className="action-sheet__item is-danger"
                    disabled={busy}
                    onClick={() => {
                      setMenuFor(null);
                      setConfirmFor(menuProfile.id);
                    }}
                  >
                    {zh.actions.delete}
                  </button>
                </div>
                <button
                  type="button"
                  role="menuitem"
                  className="action-sheet__cancel"
                  onClick={() => setMenuFor(null)}
                >
                  {zh.actions.cancel}
                </button>
              </div>
            </div>
          ) : null}

          {/* 删除确认：系统风格居中弹窗，点取消或遮罩返回列表。 */}
          {confirmProfile ? (
            <div
              className="overlay overlay--center"
              role="presentation"
              onMouseDown={(event) => {
                if (event.target === event.currentTarget) setConfirmFor(null);
              }}
            >
              <div
                ref={confirmRef}
                className="confirm-dialog"
                role="alertdialog"
                aria-modal="true"
                aria-labelledby="profile-delete-title"
                aria-describedby="profile-delete-body"
                tabIndex={-1}
              >
                <h2 className="confirm-dialog__title" id="profile-delete-title">
                  {zh.profiles.deleteTitle(confirmProfile.name)}
                </h2>
                <p className="confirm-dialog__body" id="profile-delete-body">
                  {confirmProfile.id === liveProfileId
                    ? zh.profiles.deleteConfirmConnected
                    : zh.profiles.deleteConfirm}
                </p>
                <div className="confirm-dialog__actions">
                  <button
                    type="button"
                    className="confirm-dialog__button"
                    disabled={busy}
                    onClick={() => setConfirmFor(null)}
                  >
                    {zh.actions.cancel}
                  </button>
                  <button
                    type="button"
                    className="confirm-dialog__button is-danger"
                    disabled={busy}
                    onClick={() => {
                      const id = confirmProfile.id;
                      setConfirmFor(null);
                      onRemove(id);
                    }}
                  >
                    {zh.actions.delete}
                  </button>
                </div>
              </div>
            </div>
          ) : null}
        </>,
        document.body,
      )}
    </div>
  );
}
