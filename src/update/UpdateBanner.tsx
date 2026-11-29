import { useT } from "../i18n";

interface Props {
  /** 新版本号；后端没给时退回不带版本号的文案。 */
  version: string | null;
  onInstall: () => void;
  onLater: () => void;
}

/**
 * 连接页顶部的非模态提示条：只在下载完成（ready）后出现。
 * 非模态、不抢焦点；「稍后」只收起这一条，设置按钮的圆点保留。
 */
export function UpdateBanner({ version, onInstall, onLater }: Props) {
  const t = useT();
  return (
    <section className="update-bar" role="status" aria-live="polite">
      <div className="update-bar__text">
        <p className="update-bar__title">
          {version
            ? t("update.readyTitle", { version })
            : t("update.readyTitleNoVersion")}
        </p>
        <p className="update-bar__note">{t("update.restartNote")}</p>
      </div>
      <div className="update-bar__actions">
        <button type="button" className="update-bar__install" onClick={onInstall}>
          {t("update.install")}
        </button>
        <button type="button" className="btn btn--link" onClick={onLater}>
          {t("update.later")}
        </button>
      </div>
    </section>
  );
}
