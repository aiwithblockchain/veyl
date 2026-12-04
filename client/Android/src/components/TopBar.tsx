import { zh } from "../i18n/zh";

type Props = {
  title?: string;
  configName?: string;
  loading?: boolean;
  onBack?: () => void;
  onOpenConfig?: () => void;
  onOpenSettings?: () => void;
};

export function TopBar({
  title,
  configName,
  loading = false,
  onBack,
  onOpenConfig,
  onOpenSettings,
}: Props) {
  const page = onBack !== undefined;
  const name = loading
    ? ""
    : configName?.trim()
      ? configName
      : zh.home.configFallback;
  const configLabel = name ? zh.home.configAria(name) : zh.home.configEmptyAria;

  return (
    <header className="topbar">
      <div className="topbar__lead">
        {page ? (
          <button
            type="button"
            className="icon-button"
            aria-label={zh.actions.back}
            onClick={onBack}
          >
            <BackIcon />
          </button>
        ) : null}

        {page ? (
          <div className="topbar__titles">
            <span className="topbar__title">{title}</span>
          </div>
        ) : onOpenConfig ? (
          <button
            type="button"
            className="topbar__config"
            aria-label={configLabel}
            onClick={onOpenConfig}
          >
            <span className="topbar__brand">{zh.appName}</span>
            <span className="topbar__subtitle">{name}</span>
          </button>
        ) : (
          <div className="topbar__titles">
            <span className="topbar__brand">{zh.appName}</span>
            <span className="topbar__subtitle">{name}</span>
          </div>
        )}
      </div>

      {onOpenSettings ? (
        <button
          type="button"
          className="icon-button"
          aria-label={zh.settings.title}
          onClick={onOpenSettings}
        >
          <SettingsIcon />
        </button>
      ) : (
        <span className="topbar__spacer" />
      )}
    </header>
  );
}

function BackIcon() {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
      <path
        fill="currentColor"
        d="M15.41 7.41 14 6l-6 6 6 6 1.41-1.41L10.83 12z"
      />
    </svg>
  );
}

function SettingsIcon() {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
      <path
        fill="currentColor"
        d="M19.43 12.98c.04-.32.07-.64.07-.98s-.03-.66-.07-.98l2.11-1.65a.5.5 0 0 0 .12-.64l-2-3.46a.5.5 0 0 0-.61-.22l-2.49 1c-.52-.4-1.08-.73-1.69-.98l-.38-2.65A.5.5 0 0 0 14 2h-4a.5.5 0 0 0-.49.42l-.38 2.65c-.61.25-1.17.59-1.69.98l-2.49-1a.5.5 0 0 0-.61.22l-2 3.46a.5.5 0 0 0 .12.64l2.11 1.65c-.04.32-.07.65-.07.98s.03.66.07.98l-2.11 1.65a.5.5 0 0 0-.12.64l2 3.46c.14.24.44.34.61.22l2.49-1c.52.4 1.08.73 1.69.98l.38 2.65c.04.24.25.42.49.42h4c.25 0 .46-.18.49-.42l.38-2.65c.61-.25 1.17-.59 1.69-.98l2.49 1c.17.12.47.02.61-.22l2-3.46a.5.5 0 0 0-.12-.64l-2.11-1.65zM12 15.5A3.5 3.5 0 1 1 12 8.5a3.5 3.5 0 0 1 0 7z"
      />
    </svg>
  );
}
