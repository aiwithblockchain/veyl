import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getVersion } from "@tauri-apps/api/app";

import { DeleteDialog, RenameDialog } from "./ConfigSheet";
import { ErrorNote } from "./ErrorNote";
import { syncLabel, zh } from "../i18n/zh";
import { formatSyncTime } from "../utils/time";
import type { CommandError, Profile } from "../types";

type NotificationState = "granted" | "denied" | "unsupported" | "unknown";

type Props = {
  profiles: Profile[];
  activeId: string | null;
  busy: boolean;
  refreshingId: string | null;
  disabled?: boolean;
  liveProfileId: string | null;
  liveBusy: boolean;
  loadError: CommandError | null;
  actionError: CommandError | null;
  connectionError: CommandError | null;
  onSelect: (id: string) => Promise<boolean>;
  onRemove: (id: string) => Promise<boolean>;
  onRename: (id: string, name: string) => Promise<boolean>;
  onRefresh: (id: string) => Promise<boolean>;
  onReload: () => void;
  onClearError: () => void;
  onClearConnectionError: () => void;
  onImport: () => void;
  onDisconnect: () => Promise<boolean>;
};

export function SettingsPage({
  profiles,
  activeId,
  busy,
  refreshingId,
  disabled = false,
  liveProfileId,
  liveBusy,
  loadError,
  actionError,
  connectionError,
  onSelect,
  onRemove,
  onRename,
  onRefresh,
  onReload,
  onClearError,
  onClearConnectionError,
  onImport,
  onDisconnect,
}: Props) {
  const [notification, setNotification] =
    useState<NotificationState | null>(null);
  const [version, setVersion] = useState<string | null>(null);
  const [menuFor, setMenuFor] = useState<string | null>(null);
  const [renaming, setRenaming] = useState<Profile | null>(null);
  const [confirming, setConfirming] = useState<Profile | null>(null);
  const [openSettingsFailed, setOpenSettingsFailed] = useState(false);
  // 记录最后一次请求；卸载或再次刷新时让旧响应作废。
  const notificationRequestRef = useRef(0);

  const refreshNotification = useCallback(() => {
    const request = notificationRequestRef.current + 1;
    notificationRequestRef.current = request;
    invoke<{ status: NotificationState }>("notification_permission")
      .then((result) => {
        if (notificationRequestRef.current !== request) return;
        setNotification(result.status);
        setOpenSettingsFailed(false);
      })
      .catch(() => {
        if (notificationRequestRef.current !== request) return;
        // 命令失败不等于系统无需授权，不能假装 unsupported。
        setNotification("unknown");
      });
  }, []);

  useEffect(() => {
    refreshNotification();

    const onVisible = () => {
      if (document.visibilityState === "visible") refreshNotification();
    };
    const onFocus = () => refreshNotification();
    document.addEventListener("visibilitychange", onVisible);
    window.addEventListener("focus", onFocus);
    return () => {
      notificationRequestRef.current += 1;
      document.removeEventListener("visibilitychange", onVisible);
      window.removeEventListener("focus", onFocus);
    };
  }, [refreshNotification]);

  useEffect(() => {
    let cancelled = false;
    getVersion()
      .then((value) => {
        if (!cancelled) setVersion(value);
      })
      .catch(() => {
        if (!cancelled) setVersion("");
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const openNotificationSettings = () => {
    setOpenSettingsFailed(false);
    void invoke("open_notification_settings").catch(() => {
      setOpenSettingsFailed(true);
    });
  };

  // 点动作面板外部收起；⋯ 与面板本身不算外部（另一行的 ⋯ 由点击切过去）。
  useEffect(() => {
    if (menuFor === null) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Element)) {
        setMenuFor(null);
        return;
      }
      if (
        target.closest(".settings-actions") ||
        target.closest(".config-row__more")
      ) {
        return;
      }
      setMenuFor(null);
    };
    document.addEventListener("pointerdown", onPointerDown);
    return () => document.removeEventListener("pointerdown", onPointerDown);
  }, [menuFor]);

  const startRename = (profile: Profile) => {
    setMenuFor(null);
    onClearError();
    setRenaming(profile);
  };

  const startDelete = (profile: Profile) => {
    setMenuFor(null);
    onClearError();
    onClearConnectionError();
    setConfirming(profile);
  };

  const notificationText = (() => {
    if (notification === "granted") return zh.settings.notificationGranted;
    if (notification === "denied") return zh.settings.notificationDenied;
    if (notification === "unsupported") {
      return zh.settings.notificationUnsupported;
    }
    if (notification === "unknown") return zh.settings.notificationUnknown;
    return zh.common.loading;
  })();

  return (
    <>
      <main
        className="screen"
        inert={disabled || renaming !== null || confirming !== null}
      >
        <section className="card settings-group">
          <p className="eyebrow">{zh.settings.configSection}</p>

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
            <p className="settings-row__desc">{zh.profiles.emptyBody}</p>
          ) : (
            <ul className="config-list">
              {profiles.map((profile) => {
                const active = profile.id === activeId;
                const refreshing = profile.id === refreshingId;
                const deletingBlocked =
                  profile.id === liveProfileId && liveBusy;
                // 401/429/网络失败都要在行里留下可读的落点。
                const syncLine = profile.sync_error
                  ? profile.sync_state === "failed"
                    ? `${syncLabel("failed")} · ${profile.sync_error}`
                    : profile.sync_error
                  : profile.sync_state === "never"
                    ? syncLabel("never")
                    : profile.sync_state === "unauthorized"
                      ? syncLabel("unauthorized")
                      : zh.settings.lastSync(
                          formatSyncTime(profile.last_synced_at),
                        );
                return (
                  <li key={profile.id}>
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
                            {syncLine}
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
                        aria-expanded={menuFor === profile.id}
                        disabled={busy || refreshing}
                        onClick={() => {
                          setMenuFor(
                            menuFor === profile.id ? null : profile.id,
                          );
                        }}
                      >
                        <MoreIcon />
                      </button>
                    </div>

                    {menuFor === profile.id ? (
                      <div className="settings-actions">
                        <button
                          type="button"
                          className="btn btn--ghost"
                          disabled={busy || refreshingId !== null}
                          onClick={() => {
                            setMenuFor(null);
                            void onRefresh(profile.id);
                          }}
                        >
                          {zh.profiles.refresh}
                        </button>
                        <button
                          type="button"
                          className="btn btn--ghost"
                          disabled={busy}
                          onClick={() => startRename(profile)}
                        >
                          {zh.actions.rename}
                        </button>
                        <button
                          type="button"
                          className="btn btn--danger"
                          disabled={busy || deletingBlocked}
                          aria-label={
                            deletingBlocked
                              ? `${zh.actions.delete}：${zh.profiles.deleteBusyHint}`
                              : undefined
                          }
                          onClick={() => startDelete(profile)}
                        >
                          {zh.actions.delete}
                        </button>
                      </div>
                    ) : null}
                  </li>
                );
              })}
            </ul>
          )}

          <button
            type="button"
            className="btn btn--ghost btn--block settings-import"
            onClick={onImport}
          >
            {zh.android.importSubscription}
          </button>
        </section>

        <section className="card settings-group">
          <p className="eyebrow">{zh.settings.notifications}</p>
          <div className="settings-row">
            <div className="settings-row__text">
              <span className="settings-row__title">
                {zh.settings.notificationTitle}
              </span>
              <p className="settings-row__desc">{notificationText}</p>
              {openSettingsFailed ? (
                <p className="settings-row__desc settings-row__desc--error">
                  {zh.settings.openSettingsFailed}
                </p>
              ) : null}
            </div>
            {notification === "denied" ? (
              <button
                type="button"
                className="btn btn--ghost"
                onClick={openNotificationSettings}
              >
                {zh.settings.openSystemSettings}
              </button>
            ) : null}
          </div>
        </section>

        <section className="card settings-group">
          <p className="eyebrow">{zh.settings.about}</p>
          <div className="settings-row">
            <div className="settings-row__text">
              <span className="settings-row__title">
                {zh.settings.versionTitle}
              </span>
            </div>
            <span className="settings-row__value">
              {version || "—"}
            </span>
          </div>
          <div className="settings-row">
            <div className="settings-row__text">
              <p className="settings-row__desc">{zh.settings.license}</p>
              <p className="settings-row__desc">{zh.settings.disclaimer}</p>
            </div>
          </div>
        </section>

        <section className="card settings-group">
          <p className="eyebrow">{zh.settings.alwaysOnTitle}</p>
          <p className="settings-row__desc">{zh.settings.alwaysOnBody}</p>
        </section>
      </main>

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
              // 失败时对话框保留，connectionError 会随状态更新显示出来。
              if (!disconnected) return;
            }
            const removed = await onRemove(profile.id);
            if (removed) setConfirming(null);
          }}
        />
      ) : null}
    </>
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
