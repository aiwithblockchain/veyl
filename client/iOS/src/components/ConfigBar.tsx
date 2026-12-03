import { zh, syncLabel } from "../i18n/zh";
import { formatSyncTime } from "../utils/time";
import type { Profile } from "../types";
import { ChevronDown, RefreshIcon } from "./icons";

type Props = {
  profile: Profile | null;
  loading: boolean;
  busy: boolean;
  refreshing: boolean;
  onRefresh: () => void;
  onOpenPicker: () => void;
};

export function ConfigBar({
  profile,
  loading,
  busy,
  refreshing,
  onRefresh,
  onOpenPicker,
}: Props) {
  const loadingEmpty = loading && !profile;
  return (
    <div className="configbar">
      <button
        type="button"
        className={`configbar__refresh${refreshing ? " is-spinning" : ""}`}
        aria-label={zh.home.refreshAria}
        title={zh.home.refreshAria}
        disabled={
          !profile ||
          loading ||
          busy ||
          profile.sync_state === "unauthorized"
        }
        onClick={onRefresh}
      >
        <RefreshIcon />
      </button>
      <button
        type="button"
        className="configbar__select"
        aria-haspopup="dialog"
        disabled={loadingEmpty}
        onClick={onOpenPicker}
      >
        <span className="configbar__text">
          <span className="configbar__name">
            {loadingEmpty
              ? zh.common.loading
              : (profile?.name ?? zh.home.configFallback)}
          </span>
          <span className="configbar__meta">
            {profile
              ? profile.sync_state === "ok"
                ? zh.settings.lastSync(
                    formatSyncTime(profile.last_synced_at),
                  )
                : syncLabel(profile.sync_state)
              : loadingEmpty
                ? ""
                : zh.settings.selectConfig}
          </span>
        </span>
        <ChevronDown />
      </button>
    </div>
  );
}
