import { useT } from "../i18n";
import type { AppUpdateController } from "./types";

/**
 * 设置 › 高级 › 版本行右侧：状态文字 + 动作。
 * 下载进度只在这里出现（下载完成前界面其它地方完全静默）。
 */
export function UpdateSettingsRow({ update }: { update: AppUpdateController }) {
  const t = useT();
  const { snapshot } = update;

  if (snapshot.status === "downloading") {
    const percent =
      snapshot.percent !== null ? Math.round(snapshot.percent) : null;
    return (
      <span
        className="settings-update"
        role="progressbar"
        aria-label={t("settings.update.downloadingAria")}
        aria-valuemin={percent === null ? undefined : 0}
        aria-valuemax={percent === null ? undefined : 100}
        aria-valuenow={percent ?? undefined}
        aria-valuetext={
          percent === null
            ? t("settings.update.downloadingAria")
            : `${percent}%`
        }
      >
        <span className="settings-update__bar" aria-hidden>
          <span
            className={`settings-update__fill${
              percent === null ? " is-indeterminate" : ""
            }`}
            style={percent === null ? undefined : { width: `${percent}%` }}
          />
        </span>
        {percent === null
          ? t("settings.update.downloadingAria")
          : t("settings.update.downloading", { percent })}
      </span>
    );
  }

  if (snapshot.status === "installing") {
    return (
      <span className="settings-update" aria-live="polite">
        {t("update.installing")}
      </span>
    );
  }

  if (snapshot.status === "ready") {
    return (
      <span className="settings-update">
        <span className="settings-update__state">{t("settings.update.ready")}</span>
        <button
          type="button"
          className="btn btn--ghost"
          onClick={update.install}
        >
          {t("update.install")}
        </button>
      </span>
    );
  }

  return (
    <button
      type="button"
      className="btn btn--ghost"
      disabled={snapshot.status === "checking"}
      onClick={() => update.check(true)}
    >
      {snapshot.status === "checking"
        ? t("settings.update.checking")
        : t("settings.update.check")}
    </button>
  );
}
