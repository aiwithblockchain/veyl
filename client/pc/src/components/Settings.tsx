import { useCallback, useEffect, useState } from "react";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";

import {
  settingsApi,
  toCommandError,
  type CommandError,
  type ConnectionSnapshot,
  type LogFile,
  type LogSource,
  type SettingsInfo,
} from "../api";
import { ErrorNote } from "./ErrorNote";

const SOURCE_LABEL: Record<LogSource, string> = {
  app: "应用日志",
  helper: "助手日志",
  singbox: "Sing-box 日志",
};

const HELPER_LABEL: Record<SettingsInfo["helper_status"], string> = {
  enabled: "已就绪",
  requires_approval: "等待你在「系统设置 › 通用 › 登录项与扩展」里批准",
  not_registered: "还没有安装，第一次连接时会安装",
  not_found: "找不到随包助手，请重新安装完整安装包",
  unsupported: "这个平台还不支持接管全部流量",
};

function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

function formatTime(millis: number): string {
  if (!millis) return "";
  const date = new Date(millis);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(
    date.getMinutes(),
  )}`;
}

type Props = {
  /** 从「查看日志」进来时预先选中内核那一份；平时不替用户挑。 */
  focusLogs?: boolean;
  /**
   * 当前连接快照。本机代理地址由它带进来：Proxy 模式连上之前端口还没定，
   * 所以这一段只在连上、且拿到了地址时出现。
   */
  connection?: ConnectionSnapshot | null;
};

export function Settings({ focusLogs = false, connection = null }: Props) {
  const [info, setInfo] = useState<SettingsInfo | null>(null);
  const [logs, setLogs] = useState<LogFile[]>([]);
  const [selected, setSelected] = useState<LogFile | null>(null);
  const [tail, setTail] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);
  /** 刚复制过：按钮上给两秒回执，免得用户不确定按到没有。 */
  const [copied, setCopied] = useState(false);

  const loadLogs = useCallback(async (prefer?: LogSource) => {
    try {
      const files = await settingsApi.logs();
      setLogs(files);
      // 不自动替用户挑一份：内核日志里有节点服务器地址和连接目标，进设置页就把它
      // 贴出来不合适。只有「查看日志」那条路（prefer）才预先选中。
      const wanted = prefer
        ? files.find((file) => file.source === prefer) ?? null
        : null;
      setSelected(wanted);
      setTail(wanted ? await settingsApi.tail(wanted.source, wanted.name) : []);
      setError(null);
    } catch (failure) {
      setError(await toCommandError(failure));
    }
  }, []);

  useEffect(() => {
    settingsApi
      .get()
      .then(setInfo)
      .catch(async (failure) => setError(await toCommandError(failure)));
  }, []);

  useEffect(() => {
    void loadLogs(focusLogs ? "singbox" : undefined);
  }, [focusLogs, loadLogs]);

  const toggleAutostart = async (enabled: boolean) => {
    setBusy(true);
    setError(null);
    try {
      await settingsApi.setAutostart(enabled);
      setInfo((current) => (current ? { ...current, autostart: enabled } : current));
      // 开关是这页自己的动作，日志跟着刷新一次，别让用户再去点「刷新」。
      void loadLogs(selected?.source);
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
      void loadLogs(selected?.source);
    } catch (failure) {
      setError(await toCommandError(failure));
    } finally {
      setBusy(false);
    }
  };

  const pick = async (file: LogFile) => {
    setSelected(file);
    try {
      setTail(await settingsApi.tail(file.source, file.name));
      setError(null);
    } catch (failure) {
      setTail([]);
      setError(await toCommandError(failure));
    }
  };

  const openFolder = async (source: LogSource) => {
    try {
      await settingsApi.openLogFolder(source);
    } catch (failure) {
      setError(await toCommandError(failure));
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

  return (
    <section className="settings" aria-label="设置">
      <h1 className="settings__title">设置</h1>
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
            <div>
              <div className="settings__label">本机代理地址</div>
              <p className="settings__note">
                系统代理已经指向这里；不认系统代理的工具（部分命令行程序）
                要手动填这个地址。
              </p>
            </div>
            <div className="settings__value-row">
              <span className="settings__value num">
                {connection.proxy_endpoint}
              </span>
              <button
                type="button"
                className="btn"
                onClick={() => void copyProxyAddress()}
              >
                {copied ? "已复制" : "复制"}
              </button>
            </div>
          </div>
        </div>
      ) : null}

      <div className="settings__section">
        <div className="settings__section-head">
          <h2 className="settings__heading">日志</h2>
          <div className="settings__head-actions">
            <button
              type="button"
              className="btn"
              onClick={() => void loadLogs(selected?.source)}
            >
              刷新
            </button>
            <button
              type="button"
              className="btn"
              disabled={!selected}
              onClick={() => selected && void openFolder(selected.source)}
            >
              打开日志文件夹
            </button>
          </div>
        </div>

        {logs.length === 0 ? (
          <p className="settings__note">还没有日志。连接一次之后这里会有记录。</p>
        ) : (
          <>
            <ul className="logs__list" aria-label="日志文件">
              {logs.map((file) => (
                <li key={`${file.source}/${file.name}`}>
                  <button
                    type="button"
                    className="logs__row"
                    aria-current={selected?.name === file.name && selected?.source === file.source}
                    onClick={() => void pick(file)}
                  >
                    <span className="logs__name num">{file.name}</span>
                    <span className="logs__meta">
                      {SOURCE_LABEL[file.source]} · {formatSize(file.size)} ·{" "}
                      {formatTime(file.modified)}
                    </span>
                  </button>
                </li>
              ))}
            </ul>
            {selected && selected.source !== "app" ? (
              <p className="settings__note">
                助手与内核日志会记录节点服务器地址和连接目标，只用于本机排障；
                发给别人前先确认。
              </p>
            ) : null}
            {selected ? (
              <pre className="logs__view num" aria-label="日志内容">
                {tail.length ? tail.join("\n") : "（这个文件是空的）"}
              </pre>
            ) : (
              <p className="settings__note">选一份日志看内容。</p>
            )}
          </>
        )}
      </div>

      <div className="settings__section settings__section--divided">
        <h2 className="settings__heading">关于</h2>
        <dl className="about">
          <div className="about__row">
            <dt>版本</dt>
            <dd className="num">{info?.version ?? "—"}</dd>
          </div>
          <div className="about__row">
            <dt>标识</dt>
            <dd className="num">{info?.identifier ?? "—"}</dd>
          </div>
          <div className="about__row">
            <dt>数据目录</dt>
            <dd className="num">{info?.data_dir ?? "—"}</dd>
          </div>
          <div className="about__row">
            <dt>后台助手</dt>
            <dd>{info ? HELPER_LABEL[info.helper_status] : "—"}</dd>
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
