import { useEffect, useState } from "react";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";

import {
  settingsApi,
  toCommandError,
  type CommandError,
  type ConnectionSnapshot,
  type SettingsInfo,
} from "../api";
import { ErrorNote } from "./ErrorNote";

const HELPER_LABEL: Record<SettingsInfo["helper_status"], string> = {
  enabled: "已就绪",
  requires_approval: "等待你在「系统设置 › 通用 › 登录项与扩展」里批准",
  not_registered: "还没有安装，第一次连接时会安装",
  not_found: "找不到随包助手，请重新安装完整安装包",
  unsupported: "这个平台还不支持接管全部流量",
};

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

export function Settings({ onBack, connection = null }: Props) {
  const [info, setInfo] = useState<SettingsInfo | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<CommandError | null>(null);
  /** 刚复制过：按钮上给两秒回执，免得用户不确定按到没有。 */
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    settingsApi
      .get()
      .then(setInfo)
      .catch(async (failure) => setError(await toCommandError(failure)));
  }, []);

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
