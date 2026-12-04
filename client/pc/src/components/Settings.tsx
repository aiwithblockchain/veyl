import { useEffect, useRef, useState, type ReactNode } from "react";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";

import {
  settingsApi,
  toCommandError,
  type CommandError,
  type ConnectionSnapshot,
  type SettingsInfo,
} from "../api";
import {
  appUpdateApi,
  applyAppUpdateEvent,
  EMPTY_UPDATE_SNAPSHOT,
  subscribeAppUpdate,
  type AppUpdateSnapshot,
} from "../update";
import { ErrorNote } from "./ErrorNote";

type Props = {
  /**
   * 回配置页。设置页是独立屏幕，只有一个出口，所以这里是必填项——左栏没有
   * 配置行可点（还没有任何配置）时，点行回首页那条路根本不存在。
   */
  onBack: () => void;
  /**
   * 当前连接快照。本机代理地址由它带进来：Proxy 模式连上之前端口还没定，
   * 所以这一段只在连上、且拿到了地址时出现。
   */
  connection?: ConnectionSnapshot | null;
};

/** 复制图标：两个叠放的圆角方框，线宽与节点卡图标动作对齐。 */
function CopyIcon() {
  return (
    <svg
      viewBox="0 0 24 24"
      width="16"
      height="16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      <rect width="14" height="14" x="8" y="8" rx="2" ry="2" />
      <path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2" />
    </svg>
  );
}

/** 复制成功的回执：对勾。 */
function CheckIcon() {
  return (
    <svg
      viewBox="0 0 24 24"
      width="16"
      height="16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      <path d="M20 6 9 17l-5-5" />
    </svg>
  );
}

/** 安装等操作的失败文案；UPDATE_NOT_READY 是契约里的守卫错误码，翻成人话。 */
async function updateFailureText(failure: unknown): Promise<string> {
  const error = await toCommandError(failure);
  if (error.message === "UPDATE_NOT_READY") {
    return "更新包还没准备好。重新检查一次再安装。";
  }
  return error.message || "未知错误。";
}

export function Settings({ onBack, connection = null }: Props) {
  const [info, setInfo] = useState<SettingsInfo | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);
  /** 刚复制过：按钮上给两秒回执，免得用户不确定按到没有。 */
  const [copied, setCopied] = useState(false);
  /** 自动更新快照；还没读到时为 null，版本行按 idle 显示。 */
  const [update, setUpdate] = useState<AppUpdateSnapshot | null>(null);
  /** 一次性错误（安装失败等）；快照里的 error 只属于「检查」失败。 */
  const [updateError, setUpdateError] = useState<string | null>(null);
  /** 已收到的事件计数：快照响应返回时比对，期间有新事件就丢弃这份旧快照。 */
  const updateEventSeq = useRef(0);
  const updateStatus = update?.status ?? "idle";

  /** 读一次后端快照；请求期间收到过新事件则丢弃这份旧快照并返回 null。 */
  const syncFromStatus = async (): Promise<AppUpdateSnapshot | null> => {
    const seq = updateEventSeq.current;
    let snapshot: AppUpdateSnapshot;
    try {
      snapshot = await appUpdateApi.status();
    } catch {
      return null;
    }
    return updateEventSeq.current === seq ? snapshot : null;
  };

  useEffect(() => {
    settingsApi
      .get()
      .then(setInfo)
      .catch(async (failure) => setError(await toCommandError(failure)));
  }, []);

  useEffect(() => {
    let disposed = false;
    const unsubscribe = subscribeAppUpdate((event) => {
      updateEventSeq.current += 1;
      if (event.type === "ready" || event.type === "restart_required") {
        setUpdateError(null);
      }
      setUpdate((current) => applyAppUpdateEvent(current, event));
    });
    const seq = updateEventSeq.current;
    appUpdateApi
      .status()
      .then((snapshot) => {
        // 只在还没有任何状态（事件或用户操作）时落初始快照，免得旧快照盖掉新事件。
        if (disposed || updateEventSeq.current !== seq) return;
        setUpdate((current) => current ?? snapshot);
      })
      .catch(() => {
        // 读不到更新状态不打扰设置页：这一行退回「只显示版本 + 检查更新」。
      });
    return () => {
      disposed = true;
      unsubscribe();
    };
  }, []);

  // 后端自动检查无更新、静默下载失败时不发事件：停在 checking / downloading 时
  // 挂 1 秒轮询，用快照把界面带回真实状态；状态一旦离开这两个态，effect 清理
  // 自动停表（事件把状态推进后同样会停）。
  useEffect(() => {
    if (updateStatus !== "checking" && updateStatus !== "downloading") return;
    const timer = window.setInterval(() => {
      void syncFromStatus().then((snapshot) => {
        if (snapshot) setUpdate(snapshot);
      });
    }, 1000);
    return () => window.clearInterval(timer);
    // syncFromStatus 只读写 ref 与命令封装，随 updateStatus 每轮重建没有额外状态。
  }, [updateStatus]);

  const checkForUpdate = async () => {
    setUpdateError(null);
    setUpdate((current) => ({
      ...(current ?? EMPTY_UPDATE_SNAPSHOT),
      status: "checking",
      error: null,
    }));
    const seq = updateEventSeq.current;
    try {
      const snapshot = await appUpdateApi.check(true);
      // 检查命令返回前可能已有进度 / 失败事件落地：那时以事件为准，丢弃旧快照。
      if (updateEventSeq.current === seq) setUpdate(snapshot);
    } catch (failure) {
      const message = await updateFailureText(failure);
      if (updateEventSeq.current === seq) {
        setUpdate((current) => ({
          ...(current ?? EMPTY_UPDATE_SNAPSHOT),
          status: "error",
          error: message,
        }));
      }
    }
  };

  const installUpdate = async () => {
    if (!update || update.status !== "ready") return;
    setUpdateError(null);
    setUpdate({ ...update, status: "installing" });
    try {
      await appUpdateApi.install();
      // 能走到这里只有 macOS：包已装好但进程仍是旧版本，后端转 restart_required；
      // restart-required 事件可能先到，序号守卫保证不拿旧快照盖掉它。
      // Windows 上安装器接管进程退出，根本走不到这一行。
      const snapshot = await syncFromStatus();
      if (snapshot) setUpdate(snapshot);
    } catch (failure) {
      // 安装器没起来：后端把状态退回 ready，错误单独说，按钮留着可直接重试。
      setUpdateError(await updateFailureText(failure));
      const seq = updateEventSeq.current;
      try {
        const snapshot = await appUpdateApi.status();
        if (updateEventSeq.current === seq) setUpdate(snapshot);
      } catch {
        // 快照也读不到：仅当没有事件改写状态时，把「安装中」退回 ready 让用户重试。
        setUpdate((current) =>
          current && current.status === "installing"
            ? { ...current, status: "ready" }
            : current,
        );
      }
    }
  };

  const toggleAutostart = async (enabled: boolean) => {
    setBusy(true);
    setError(null);
    try {
      await settingsApi.setAutostart(enabled);
      setInfo((current) => (current ? { ...current, autostart: enabled } : current));
    } catch (failure) {
      setError(await toCommandError(failure));
    } finally {
      setBusy(false);
    }
  };

  const toggleAutoConnect = async (enabled: boolean) => {
    setBusy(true);
    setError(null);
    try {
      await settingsApi.setAutoConnect(enabled);
      setInfo((current) =>
        current ? { ...current, auto_connect: enabled } : current,
      );
    } catch (failure) {
      setError(await toCommandError(failure));
    } finally {
      setBusy(false);
    }
  };

  const copyProxyAddress = async () => {
    const address = connection?.proxy_endpoint;
    if (!address) return;
    try {
      await writeText(address);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 2000);
    } catch (failure) {
      setError(await toCommandError(failure));
    }
  };

  /**
   * 版本行的文案与操作。状态文案的唯一出处在设置页（界面规范 §7），这里集中给。
   */
  const currentVersion = update?.currentVersion || info?.version;
  let updateNote: string;
  let updateNoteError = false;
  let updateAction: ReactNode = null;

  switch (updateStatus) {
    case "checking":
      updateNote = "正在检查新版本…";
      updateAction = (
        <button type="button" className="btn" disabled>
          检查中…
        </button>
      );
      break;
    case "downloading":
      updateNote =
        update?.percent == null
          ? "正在下载新版本…"
          : `下载中 ${update.percent}%`;
      break;
    case "ready":
      if (updateError) {
        updateNote = updateError;
        updateNoteError = true;
      } else {
        updateNote = update?.version
          ? `发现新版本 v${update.version}`
          : "发现新版本，安装包已下载完成";
      }
      // 有错误时同时给「重新检查」：UPDATE_NOT_READY 的文案指向它，不能只留「安装」。
      updateAction = (
        <>
          {updateError ? (
            <button
              type="button"
              className="btn"
              onClick={() => void checkForUpdate()}
            >
              重新检查
            </button>
          ) : null}
          <button
            type="button"
            className="btn"
            onClick={() => void installUpdate()}
          >
            安装
          </button>
        </>
      );
      break;
    case "installing":
      updateNote = "正在安装…";
      break;
    case "restart_required":
      updateNote = update?.version
        ? `已安装 v${update.version}，请重新打开应用。`
        : "已安装新版本，请重新打开应用。";
      break;
    case "error":
      updateNote = update?.error || updateError || "检查更新失败。";
      updateNoteError = true;
      updateAction = (
        <button
          type="button"
          className="btn"
          onClick={() => void checkForUpdate()}
        >
          重新检查
        </button>
      );
      break;
    case "idle":
    default:
      updateNote = "检查到新版本会自动下载，就绪后在这里提示安装。";
      updateAction = (
        <button
          type="button"
          className="btn"
          onClick={() => void checkForUpdate()}
        >
          检查更新
        </button>
      );
      break;
  }

  return (
    <section className="settings" aria-label="设置">
      <div className="settings__head">
        <button
          type="button"
          className="settings__back"
          onClick={onBack}
          aria-label="返回配置"
        >
          <span aria-hidden="true">←</span>
          配置
        </button>
        <h1 className="settings__title">设置</h1>
      </div>
      <ErrorNote error={error} />

      <div className="settings__section">
        <h2 className="settings__heading">启动</h2>
        <div className="settings__row">
          <div>
            <div className="settings__label">开机自启</div>
            <p className="settings__note">
              登录后自动打开 veyl-cli，保持在菜单栏；不连接任何节点。
              若在「系统设置 › 通用 › 登录项与扩展」里关掉它，这里的开关不会跟着变。
            </p>
          </div>
          <label className="switch">
            <input
              type="checkbox"
              role="switch"
              aria-label="开机自启"
              checked={info?.autostart ?? false}
              disabled={busy || !info}
              onChange={(event) => void toggleAutostart(event.target.checked)}
            />
            <span className="switch__track" aria-hidden />
          </label>
        </div>
        <div className="settings__row">
          <div>
            <div className="settings__label">启动时自动连接</div>
            <p className="settings__note">
              打开应用后自动连上当前选中的配置；和开机自启一起打开时，登录后就是连接状态。
            </p>
          </div>
          <label className="switch">
            <input
              type="checkbox"
              role="switch"
              aria-label="启动时自动连接"
              checked={info?.auto_connect ?? false}
              disabled={busy || !info}
              onChange={(event) => void toggleAutoConnect(event.target.checked)}
            />
            <span className="switch__track" aria-hidden />
          </label>
        </div>
      </div>

      {connection?.proxy_endpoint ? (
        <div className="settings__section">
          <h2 className="settings__heading">连接</h2>
          <div className="settings__row">
            <div className="settings__label">本机代理地址</div>
            <div className="settings__value-row">
              <span className="settings__value num">
                {connection.proxy_endpoint}
              </span>
              <button
                type="button"
                className="btn btn--icon"
                onClick={() => void copyProxyAddress()}
                aria-label={copied ? "已复制" : "复制"}
                title={copied ? "已复制" : "复制"}
              >
                {copied ? <CheckIcon /> : <CopyIcon />}
              </button>
            </div>
          </div>
        </div>
      ) : null}

      <div className="settings__section">
        <h2 className="settings__heading">关于</h2>
        <div className="settings__row">
          <div>
            <div className="settings__label">版本</div>
            <p
              className={`settings__note${updateNoteError ? " is-error" : ""}`}
            >
              {updateNote}
            </p>
            {updateStatus === "downloading" ? (
              <div
                className={`update-progress${update?.percent == null ? " is-indeterminate" : ""}`}
                role="progressbar"
                aria-label="下载进度"
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={update?.percent ?? undefined}
              >
                <div
                  className="update-progress__fill"
                  style={
                    update?.percent == null
                      ? undefined
                      : { width: `${update.percent}%` }
                  }
                />
              </div>
            ) : null}
          </div>
          <div className="settings__value-row">
            <span className="settings__value num">{currentVersion ?? "—"}</span>
            {updateAction}
          </div>
        </div>
        <dl className="about">
          <div className="about__row">
            <dt>标识</dt>
            <dd className="num">{info?.identifier ?? "—"}</dd>
          </div>
        </dl>
        {info?.helper_status === "requires_approval" ? (
          <button
            type="button"
            className="btn"
            onClick={() => void settingsApi.openLoginItems()}
          >
            打开登录项设置
          </button>
        ) : null}
      </div>
    </section>
  );
}
