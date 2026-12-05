import { zh } from "../i18n/zh";
import { REFRESH_INTERVAL_OPTIONS } from "../settings/refreshInterval";
import type { CommandError, Profile } from "../types";
import { ErrorNote } from "./ErrorNote";
import { ChevronDown, PlusIcon } from "./icons";
import { ProfileManager } from "./ProfileManager";
import appIconUrl from "../assets/app-icon.png";

type Props = {
  profiles: Profile[];
  activeId: string | null;
  liveProfileId: string | null;
  busy: boolean;
  refreshingId: string | null;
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
  refreshIntervalMinutes: number;
  onRefreshIntervalChange: (minutes: number) => void;
};

export function SettingsPage({
  profiles,
  activeId,
  liveProfileId,
  busy,
  refreshingId,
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
  refreshIntervalMinutes,
  onRefreshIntervalChange,
}: Props) {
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
        </div>
        <div className="settings__refresh">
          <label className="settings__refresh-label" htmlFor="refresh-interval">
            {zh.settings.autoRefreshLabel}
          </label>
          <span className="settings__refresh-picker">
            <select
              id="refresh-interval"
              className="settings__refresh-select"
              value={refreshIntervalMinutes}
              onChange={(event) =>
                onRefreshIntervalChange(Number(event.target.value))
              }
            >
              {REFRESH_INTERVAL_OPTIONS.map((minutes) => (
                <option key={minutes} value={minutes}>
                  {zh.settings.refreshInterval(minutes)}
                </option>
              ))}
            </select>
            <ChevronDown />
          </span>
        </div>
        <div className="settings__sync">
          <p>{zh.settings.autoRefreshHint}</p>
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
              refreshingId={refreshingId}
              error={actionError}
              onSelect={onSelect}
              onRemove={onRemove}
              onRename={onRename}
              onRefresh={onRefresh}
              onImportNewLink={onImportNewLink}
              onDismissError={onDismissError}
            />
          )}
        </div>
        <button
          type="button"
          className="btn settings__import"
          disabled={busy}
          onClick={onImport}
        >
          <PlusIcon />
          <span>{zh.settings.importNew}</span>
        </button>
      </section>

      <section className="section">
        <div className="section__head">
          <h2 className="section__title">{zh.settings.about}</h2>
        </div>
        <div className="settings__about">
          <img className="settings__logo" src={appIconUrl} alt="" />
          <div className="settings__about-text">
            <p className="settings__about-name">{zh.appName}</p>
            <p className="settings__about-meta">版本 {version}</p>
          </div>
        </div>
      </section>
    </div>
  );
}
