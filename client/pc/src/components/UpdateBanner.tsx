import { useState, type ReactNode } from "react";

import { useAppUpdate } from "../useAppUpdate";

/**
 * Windows 上安装器接管进程并在装完后重新拉起应用；macOS 装完需要用户
 * 手动重新打开，所以按钮与说明按平台分文案。
 */
const IS_WINDOWS = /Windows/i.test(navigator.userAgent);

/**
 * 内容区顶部的更新条：新版本下载中 / 就绪 / 已安装待重启 / 失败时出现。
 *
 * 连接首页与设置页都要看得见——更新不该只藏在设置里（2026-12-18 反馈）。
 * 「稍后」只把当前版本的提示收起来，重启应用或出现新版本后重新提示。
 */
export function UpdateBanner() {
  const { update, updateStatus, updateError, checkForUpdate, installUpdate } =
    useAppUpdate();
  const [dismissedVersion, setDismissedVersion] = useState<string | null>(null);
  const version = update?.version ?? "";

  if (updateStatus === "idle" || updateStatus === "checking") return null;
  if (updateStatus === "ready" && version && dismissedVersion === version) {
    return null;
  }

  let title: string;
  let detail: string | null = null;
  let actions: ReactNode = null;

  switch (updateStatus) {
    case "downloading":
      title = version ? `正在下载新版本 v${version}` : "正在下载新版本";
      detail =
        typeof update?.percent === "number"
          ? `${Math.round(update.percent)}%`
          : null;
      break;
    case "ready":
      title = version ? `新版本 v${version} 已就绪` : "新版本已就绪";
      detail = IS_WINDOWS
        ? "安装后会退出并重新启动应用。"
        : "安装完成后重新打开应用即可生效。";
      actions = (
        <>
          <button
            type="button"
            className="btn"
            onClick={() => void installUpdate()}
          >
            {IS_WINDOWS ? "安装并重启" : "安装更新"}
          </button>
          <button
            type="button"
            className="btn btn--ghost"
            onClick={() => setDismissedVersion(version)}
          >
            稍后
          </button>
        </>
      );
      break;
    case "installing":
      title = version ? `正在安装 v${version}…` : "正在安装…";
      break;
    case "restart_required":
      title = version ? `已安装 v${version}` : "已安装新版本";
      detail = "重新打开应用后生效。";
      break;
    case "error":
      title = "更新失败";
      detail = update?.error || updateError || "检查更新失败。";
      actions = (
        <button
          type="button"
          className="btn"
          onClick={() => void checkForUpdate()}
        >
          重新检查
        </button>
      );
      break;
    default:
      return null;
  }

  return (
    <section
      className={`update-bar${updateStatus === "error" ? " update-bar--error" : ""}`}
      aria-label="应用更新"
      aria-live="polite"
    >
      <div className="update-bar__text">
        <span className="update-bar__title">{title}</span>
        {detail ? <span className="update-bar__detail">{detail}</span> : null}
      </div>
      {actions ? <div className="update-bar__actions">{actions}</div> : null}
    </section>
  );
}
