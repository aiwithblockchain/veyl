import { zh, syncLabel } from "../i18n/zh";
import { formatAgo } from "../utils/time";
import type { Profile } from "../types";

type Props = {
  profile: Profile;
  refreshing: boolean;
  disabled: boolean;
  onRefresh: () => void;
  onOpenPicker: () => void;
};

/** 主页配置条：显示当前配置名，点名字切换配置，右侧直接刷新这份配置。 */
export function ConfigBar({
  profile,
  refreshing,
  disabled,
  onRefresh,
  onOpenPicker,
}: Props) {
  return (
    <section className="config-bar" aria-label={zh.home.configLabel}>
      <button
        type="button"
        className="config-bar__main"
        aria-haspopup="dialog"
        aria-label={zh.home.configAria(profile.name)}
        onClick={onOpenPicker}
      >
        <span className="config-bar__text">
          <span className="config-bar__name">{profile.name}</span>
          <span className="config-bar__meta">
            {profile.sync_state === "ok" &&
            profile.last_synced_at !== null
              ? zh.home.lastSync(formatAgo(profile.last_synced_at))
              : syncLabel(profile.sync_state)}
          </span>
        </span>
        <ChevronDown />
      </button>

      <button
        type="button"
        className="btn btn--ghost config-bar__refresh"
        aria-busy={refreshing}
        disabled={disabled}
        onClick={onRefresh}
      >
        {refreshing ? zh.profiles.refreshing : zh.profiles.refresh}
      </button>
    </section>
  );
}

function ChevronDown() {
  return (
    <svg
      className="config-bar__chevron"
      viewBox="0 0 24 24"
      aria-hidden="true"
      focusable="false"
    >
      <path
        fill="currentColor"
        d="M7.41 8.59 12 13.17l4.59-4.58L18 10l-6 6-6-6z"
      />
    </svg>
  );
}
