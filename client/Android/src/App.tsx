import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

type Route = "home" | "settings";

type PingState = { ok: boolean; text: string };

const ROUTE_KEY = "veylRoute";

function routeFromHistory(): Route {
  const state = window.history.state as Record<string, unknown> | null;
  return state?.[ROUTE_KEY] === "settings" ? "settings" : "home";
}

export default function App() {
  const [route, setRoute] = useState<Route>(() => routeFromHistory());
  const [ping, setPing] = useState<PingState | null>(null);
  const [tunnel, setTunnel] = useState<PingState | null>(null);

  // 浏览器用 history 模拟 Android 返回键；真机由 Kotlin 转发返回事件（A1 后续接入）。
  useEffect(() => {
    const onPopState = () => setRoute(routeFromHistory());
    window.addEventListener("popstate", onPopState);
    return () => window.removeEventListener("popstate", onPopState);
  }, []);

  const openSettings = useCallback(() => {
    window.history.pushState({ [ROUTE_KEY]: "settings" }, "");
    setRoute("settings");
  }, []);

  const closeSettings = useCallback(() => {
    const state = window.history.state as Record<string, unknown> | null;
    if (state?.[ROUTE_KEY] === "settings") {
      window.history.back();
      return;
    }
    setRoute("home");
  }, []);

  const handlePing = useCallback(async () => {
    try {
      const pong = await invoke<string>("plugin:veyl-tunnel|ping");
      setPing({ ok: true, text: pong });
    } catch (failure) {
      setPing({ ok: false, text: String(failure) });
    }
  }, []);

  const runTunnelCommand = useCallback(async (command: string) => {
    try {
      const result = await invoke<string>(`plugin:veyl-tunnel|${command}`);
      setTunnel({ ok: true, text: result });
    } catch (failure) {
      setTunnel({ ok: false, text: String(failure) });
    }
  }, []);

  const startTunnel = useCallback(async () => {
    try {
      const result = await invoke<string>("plugin:veyl-tunnel|dev_start");
      setTunnel({ ok: true, text: result });
      // dev_start 是异步的：轮询几次把 RUNNING/FAILED 带回来。
      for (let attempt = 0; attempt < 6; attempt += 1) {
        await new Promise<void>((resolve) => setTimeout(resolve, 700));
        const status = await invoke<{ state: string; lastError: string }>(
          "plugin:veyl-tunnel|dev_status",
        );
        if (status.state === "RUNNING") {
          setTunnel({ ok: true, text: "running" });
          return;
        }
        if (status.state === "FAILED") {
          setTunnel({ ok: false, text: status.lastError || "启动失败" });
          return;
        }
      }
      setTunnel({ ok: true, text: "starting（暂未确认，看 logcat）" });
    } catch (failure) {
      setTunnel({ ok: false, text: String(failure) });
    }
  }, []);

  return (
    <div className="app" data-route={route}>
      {route === "home" ? (
        <>
          <TopBar subtitle="还没有配置" onOpenSettings={openSettings} />
          <main className="screen">
            <section className="card">
              <p className="eyebrow">A1-4 · UI 基础</p>
              <h1 className="screen__title">界面骨架已就绪</h1>
              <p className="screen__body">
                顶栏、导航与基础样式已接好；主页 hero、配置与节点抽屉在
                A1-5～A1-7 接入。
              </p>
            </section>
          </main>
        </>
      ) : (
        <>
          <TopBar title="设置" onBack={closeSettings} />
          <main className="screen">
            <section className="card">
              <h1 className="screen__title">设置</h1>
              <p className="screen__body">
                配置管理、通知权限与关于将在 A1-6 接入。
              </p>
            </section>
            <section className="card">
              <p className="eyebrow">调试</p>
              <p className="screen__body">
                仅供 A0 真机验证插件通道；正式界面不保留。
              </p>
              <button
                type="button"
                className="btn btn--ghost"
                onClick={() => void handlePing()}
              >
                插件 ping
              </button>
              {ping ? (
                <p
                  className={`code-note${ping.ok ? "" : " code-note--error"}`}
                  role="status"
                >
                  {ping.ok ? `Kotlin: ${ping.text}` : `错误：${ping.text}`}
                </p>
              ) : null}
              <p className="screen__body">
                A0 连接测试：读取 files/
                {`veyl-dev-profile.json`}，建立 TUN。临时入口，A1 删除。
              </p>
              <div>
                <button
                  type="button"
                  className="btn btn--primary btn--block"
                  onClick={() => void startTunnel()}
                >
                  A0 连接测试
                </button>
                <button
                  type="button"
                  className="btn btn--ghost btn--block"
                  onClick={() => void runTunnelCommand("dev_stop")}
                >
                  断开
                </button>
              </div>
              {tunnel ? (
                <p
                  className={`code-note${tunnel.ok ? "" : " code-note--error"}`}
                  role="status"
                >
                  {tunnel.ok ? `隧道：${tunnel.text}` : `错误：${tunnel.text}`}
                </p>
              ) : null}
            </section>
          </main>
        </>
      )}
    </div>
  );
}

type TopBarProps = {
  title?: string;
  subtitle?: string;
  onBack?: () => void;
  onOpenSettings?: () => void;
};

function TopBar({ title, subtitle, onBack, onOpenSettings }: TopBarProps) {
  return (
    <header className="topbar">
      <div className="topbar__lead">
        {onBack ? (
          <button
            type="button"
            className="icon-button"
            aria-label="返回"
            onClick={onBack}
          >
            <BackIcon />
          </button>
        ) : null}
        <div className="topbar__titles">
          {onBack ? (
            <span className="topbar__title">{title}</span>
          ) : (
            <span className="topbar__brand">veyl</span>
          )}
          {subtitle ? (
            <span className="topbar__subtitle">{subtitle}</span>
          ) : null}
        </div>
      </div>
      {onOpenSettings ? (
        <button
          type="button"
          className="icon-button"
          aria-label="设置"
          onClick={onOpenSettings}
        >
          <SettingsIcon />
        </button>
      ) : (
        <span className="topbar__spacer" />
      )}
    </header>
  );
}

function BackIcon() {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
      <path
        fill="currentColor"
        d="M15.41 7.41 14 6l-6 6 6 6 1.41-1.41L10.83 12z"
      />
    </svg>
  );
}

function SettingsIcon() {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
      <path
        fill="currentColor"
        d="M19.43 12.98c.04-.32.07-.64.07-.98s-.03-.66-.07-.98l2.11-1.65a.5.5 0 0 0 .12-.64l-2-3.46a.5.5 0 0 0-.61-.22l-2.49 1c-.52-.4-1.08-.73-1.69-.98l-.38-2.65A.5.5 0 0 0 14 2h-4a.5.5 0 0 0-.49.42l-.38 2.65c-.61.25-1.17.59-1.69.98l-2.49-1a.5.5 0 0 0-.61.22l-2 3.46a.5.5 0 0 0 .12.64l2.11 1.65c-.04.32-.07.65-.07.98s.03.66.07.98l-2.11 1.65a.5.5 0 0 0-.12.64l2 3.46c.14.24.44.34.61.22l2.49-1c.52.4 1.08.73 1.69.98l.38 2.65c.04.24.25.42.49.42h4c.25 0 .46-.18.49-.42l.38-2.65c.61-.25 1.17-.59 1.69-.98l2.49 1c.17.12.47.02.61-.22l2-3.46a.5.5 0 0 0-.12-.64l-2.11-1.65zM12 15.5A3.5 3.5 0 1 1 12 8.5a3.5 3.5 0 0 1 0 7z"
      />
    </svg>
  );
}
