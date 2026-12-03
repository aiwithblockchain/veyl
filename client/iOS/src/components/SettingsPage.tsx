import { zh } from "../i18n/zh";
import { formatSyncTime } from "../utils/time";
import type { CommandError, Profile } from "../types";
import { ErrorNote } from "./ErrorNote";
import { PlusIcon, RefreshIcon } from "./icons";
import { ProfileManager } from "./ProfileManager";
import logoUrl from "../assets/logo.png";

type Props = {
  profiles: Profile[];
  activeId: string | null;
  activeProfile: Profile | null;
  liveProfileId: string | null;
  connectedToActive: boolean;
  busy: boolean;
  refreshing: boolean;
  actionError: CommandError | null;
  requestError: CommandError | null;
  loading: boolean;
  loadError: CommandError | null;
  version: string;
  onReload: () => void;
  onSelect: (id: string) => void;
  onRemove: (id: string) => void;
  onRename: (id: string, name: string) => void;
  onRefresh: (id: string) => Promise<boolean>;
  onImport: () => void;
  onImportNewLink: () => void;
  onDismissError: () => void;
  onDismissRequestError: () => void;
  onNotice: (text: string) => void;
};

export function SettingsPage({
  profiles,
  activeId,
  activeProfile,
  liveProfileId,
  connectedToActive,
  busy,
  refreshing,
  actionError,
  requestError,
  loading,
  loadError,
  version,
  onReload,
  onSelect,
  onRemove,
  onRename,
  onRefresh,
  onImport,
  onImportNewLink,
  onDismissError,
  onDismissRequestError,
  onNotice,
}: Props) {
  const refreshActive = () => {
    if (!activeId) return;
    void onRefresh(activeId).then((ok) => {
      if (ok) {
        onNotice(
          connectedToActive
            ? zh.profiles.refreshLiveHint
            : zh.settings.refreshed,
        );
      }
    });
  };

  return (
    <div className="page settings">
      <header className="page__head">
        <h1 className="page__title">{zh.settings.title}</h1>
      </header>

      {loadError && profiles.length > 0 ? (
        <ErrorNote
          error={loadError}
          actions={
            <button
              type="button"
              className="btn btn--ghost notice__action"
              onClick={onReload}
            >
              {zh.actions.reload}
            </button>
          }
        />
      ) : null}

      {requestError ? (
        <ErrorNote
          error={requestError}
          actions={
            <button
              type="button"
              className="btn btn--ghost notice__action"
              onClick={onDismissRequestError}
            >
              {zh.actions.dismiss}
            </button>
          }
        />
      ) : null}

      <section className="section">
        <div className="section__head">
          <h2 className="section__title">{zh.settings.configSection}</h2>
          <div className="section__actions">
            <button
              type="button"
              className={`btn settings__refresh${
                refreshing ? " is-spinning" : ""
              }`}
              aria-label={zh.settings.refreshAria}
              title={zh.settings.refreshAria}
              disabled={
                !activeId ||
                busy ||
                activeProfile?.sync_state === "unauthorized"
              }
              onClick={refreshActive}
            >
              <RefreshIcon />
              <span>{zh.actions.refresh}</span>
            </button>
            <button
              type="button"
              className="btn btn--icon"
              aria-label={zh.profiles.importAria}
              title={zh.profiles.importAria}
              disabled={busy}
              onClick={onImport}
            >
              <PlusIcon />
            </button>
          </div>
        </div>
        <div className="settings__sync">
          {activeProfile ? (
            <p>
              {zh.settings.lastSync(
                formatSyncTime(activeProfile.last_synced_at),
              )}
            </p>
          ) : null}
          <p>{zh.settings.autoRefresh}</p>
        </div>
        <div className="settings__list-card">
          {loading && profiles.length === 0 ? (
            <p className="page__loading">{zh.common.loading}</p>
          ) : loadError && profiles.length === 0 ? (
            <div className="empty">
              <h2 className="empty__title">
                {zh.profiles.loadFailedTitle}
              </h2>
              <ErrorNote error={loadError} />
              <button
                type="button"
                className="btn btn--primary"
                onClick={onReload}
              >
                {zh.actions.reload}
              </button>
            </div>
          ) : (
            <ProfileManager
              profiles={profiles}
              activeId={activeId}
              liveProfileId={liveProfileId}
              busy={busy}
              error={actionError}
              onSelect={onSelect}
              onRemove={onRemove}
              onRename={onRename}
              onRefresh={onRefresh}
              onImport={onImport}
              onImportNewLink={onImportNewLink}
              onDismissError={onDismissError}
            />
          )}
        </div>
      </section>

      <section className="section">
        <div className="section__head">
          <h2 className="section__title">{zh.settings.about}</h2>
        </div>
        <div className="settings__about">
          <img className="settings__logo" src={logoUrl} alt="" />
          <div className="settings__about-text">
            <p className="settings__about-name">{zh.appName}</p>
            <p className="settings__about-meta">
              版本 {version} · {zh.settings.aboutBody}
            </p>
          </div>
        </div>
      </section>
    </div>
  );
}
