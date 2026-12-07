import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getVersion } from "@tauri-apps/api/app";

import { ConfigList } from "./ConfigList";
import { zh } from "../i18n/zh";
import {
  REFRESH_INTERVAL_HOURS,
  type RefreshIntervalHours,
} from "../settings/refreshInterval";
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
  refreshIntervalHours: RefreshIntervalHours;
  onRefreshIntervalChange: (hours: RefreshIntervalHours) => void;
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
  refreshIntervalHours,
  onRefreshIntervalChange,
}: Props) {
  const [notification, setNotification] =
    useState<NotificationState | null>(null);
  const [version, setVersion] = useState<string | null>(null);
  const [openSettingsFailed, setOpenSettingsFailed] = useState(false);
  const [privacyFailed, setPrivacyFailed] = useState(false);
  const [overlayOpen, setOverlayOpen] = useState(false);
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

  const openPrivacyPolicy = () => {
    setPrivacyFailed(false);
    void invoke("open_privacy_policy").catch(() => {
      setPrivacyFailed(true);
    });
  };

  const notificationValue = (() => {
    if (notification === "granted") return zh.settings.notificationOn;
    if (notification === "unsupported") {
      return zh.settings.notificationNoPermission;
    }
    if (notification === "unknown") return zh.settings.notificationUnknown;
    return zh.settings.notificationLoading;
  })();

  return (
    <main
      className="screen"
      inert={disabled || overlayOpen}
    >
      <section className="card settings-group">
        <p className="eyebrow">{zh.settings.configSection}</p>

        <ConfigList
          profiles={profiles}
          activeId={activeId}
          busy={busy}
          refreshingId={refreshingId}
          disabled={disabled}
          liveBusy={liveBusy}
          liveProfileId={liveProfileId}
          loadError={loadError}
          actionError={actionError}
          connectionError={connectionError}
          onSelect={onSelect}
          onRemove={onRemove}
          onRename={onRename}
          onRefresh={onRefresh}
          onReload={onReload}
          onClearError={onClearError}
          onClearConnectionError={onClearConnectionError}
          onDisconnect={onDisconnect}
          onOverlayChange={setOverlayOpen}
        />

        <div className="settings-row settings-row--stack">
          <div className="settings-row__text">
            <span className="settings-row__title">
              {zh.settings.autoRefreshTitle}
            </span>
            <p className="settings-row__desc">
              {zh.settings.autoRefreshBody}
            </p>
          </div>
          <select
            className="settings-select"
            aria-label={zh.settings.autoRefreshTitle}
            value={refreshIntervalHours}
            onChange={(event) =>
              onRefreshIntervalChange(
                Number(event.target.value) as RefreshIntervalHours,
              )
            }
          >
            {REFRESH_INTERVAL_HOURS.map((hours) => (
              <option key={hours} value={hours}>
                {zh.settings.refreshEvery(hours)}
              </option>
            ))}
          </select>
        </div>

        <button
          type="button"
          className="btn btn--ghost btn--block settings-import"
          onClick={onImport}
        >
          {zh.android.importSubscription}
        </button>
      </section>

      <section className="card settings-group">
        <div className="settings-row">
          <div className="settings-row__text">
            <span className="settings-row__title">
              {zh.settings.notificationTitle}
            </span>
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
              {zh.settings.notificationOff}
            </button>
          ) : (
            <span className="settings-row__value">{notificationValue}</span>
          )}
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
          <span className="settings-row__value">{version || "—"}</span>
        </div>
        <div className="settings-row">
          <div className="settings-row__text">
            <span className="settings-row__title">
              {zh.settings.licenseTitle}
            </span>
          </div>
          <span className="settings-row__value">{zh.settings.license}</span>
        </div>
        <div className="settings-row">
          <div className="settings-row__text">
            <span className="settings-row__title">
              {zh.settings.privacyTitle}
            </span>
            {privacyFailed ? (
              <p className="settings-row__desc settings-row__desc--error">
                {zh.settings.openPrivacyFailed}
              </p>
            ) : null}
          </div>
          <button
            type="button"
            className="btn btn--ghost"
            onClick={openPrivacyPolicy}
          >
            {zh.settings.privacyOpen}
          </button>
        </div>
      </section>
    </main>
  );
}
