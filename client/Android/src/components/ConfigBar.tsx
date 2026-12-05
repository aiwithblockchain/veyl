import { zh } from "../i18n/zh";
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
        {profile.name}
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
