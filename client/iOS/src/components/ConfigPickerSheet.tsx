import { zh, syncLabel } from "../i18n/zh";
import type { Profile } from "../types";
import { Sheet } from "./Sheet";

type Props = {
  profiles: Profile[];
  activeId: string | null;
  busy: boolean;
  onSelect: (id: string) => void;
  onManage: () => void;
  onImport: () => void;
  onClose: () => void;
};

/** 主页的配置下拉：只负责切换，管理动作在设置页。 */
export function ConfigPickerSheet({
  profiles,
  activeId,
  busy,
  onSelect,
  onManage,
  onImport,
  onClose,
}: Props) {
  return (
    <Sheet title={zh.settings.selectConfig} onClose={onClose}>
      {profiles.length === 0 ? (
        <div className="settings__empty">
          <p className="settings__empty-title">{zh.profiles.emptyTitle}</p>
          <p className="settings__empty-body">{zh.profiles.emptyBody}</p>
          <button
            type="button"
            className="btn btn--primary settings__empty-action"
            onClick={onImport}
          >
            {zh.actions.importSubscription}
          </button>
        </div>
      ) : (
        <ul className="picker-list">
          {profiles.map((profile) => {
            const active = profile.id === activeId;
            return (
              <li key={profile.id}>
                <button
                  type="button"
                  className={`picker-row${active ? " is-active" : ""}`}
                  aria-current={active ? "true" : undefined}
                  disabled={busy}
                  onClick={() => {
                    onSelect(profile.id);
                    onClose();
                  }}
                >
                  <span
                    className={`picker-row__dot${
                      active ? " is-on" : ""
                    }`}
                    aria-hidden="true"
                  />
                  <span className="picker-row__text">
                    <span className="picker-row__name">{profile.name}</span>
                    <span className="picker-row__meta">
                      {zh.profiles.meta(profile.node_count)} ·{" "}
                      {syncLabel(profile.sync_state)}
                    </span>
                  </span>
                  {active ? (
                    <span className="picker-row__current">
                      {zh.profiles.current}
                    </span>
                  ) : null}
                </button>
              </li>
            );
          })}
        </ul>
      )}

      <button
        type="button"
        className="btn btn--ghost picker__manage"
        onClick={onManage}
      >
        {zh.settings.manage}
      </button>
    </Sheet>
  );
}
