import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import { ConfigSheet } from "./components/ConfigSheet";
import { HomePage } from "./components/HomePage";
import type { PrimaryAction } from "./components/HeroCard";
import { ImportDialog } from "./components/ImportDialog";
import { Snackbar, type SnackbarMessage } from "./components/Snackbar";
import { TopBar } from "./components/TopBar";
import { useConnection } from "./api/useConnection";
import { useProfiles } from "./api/useProfiles";
import { zh } from "./i18n/zh";
import type { ImportResult, TrafficScope } from "./types";

type Route = "home" | "settings";

type PingState = { ok: boolean; text: string };

const ROUTE_KEY = "veylRoute";

function routeFromHistory(): Route {
  const state = window.history.state as Record<string, unknown> | null;
  return state?.[ROUTE_KEY] === "settings" ? "settings" : "home";
}

export default function App() {
  const [route, setRoute] = useState<Route>(() => routeFromHistory());
  const [configOpen, setConfigOpen] = useState(false);
  const [importOpen, setImportOpen] = useState(false);
  const [snackbar, setSnackbar] = useState<SnackbarMessage | null>(null);
  const [ping, setPing] = useState<PingState | null>(null);
  const [tunnel, setTunnel] = useState<PingState | null>(null);
  const [scope, setScope] = useState<TrafficScope>("smart");

  const profilesState = useProfiles();
  const activeProfile =
    profilesState.profiles.find(
      (profile) => profile.id === profilesState.activeId,
    ) ?? null;

  const reloadProfiles = useCallback(() => {
    void profilesState.reload();
  }, [profilesState.reload]);
  const ignoreNotice = useCallback(() => {}, []);
  const conn = useConnection(activeProfile, {
    onProfilesChanged: reloadProfiles,
    onNotice: ignoreNotice,
  });

  // 分段控件目前只记本机偏好；持久化到 profile 需要后端命令（A1-9 接）。
  useEffect(() => {
    setScope(activeProfile?.traffic_scope ?? "smart");
  }, [activeProfile?.id, activeProfile?.traffic_scope]);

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

  const openConfig = useCallback(() => {
    setConfigOpen(true);
  }, []);

  const closeConfig = useCallback(() => {
    setConfigOpen(false);
  }, []);

  const openNodes = useCallback(() => {
    // 节点抽屉在 A1-7 接入。
  }, []);

  const importProfile = useCallback(() => {
    setImportOpen(true);
  }, []);

  const closeImport = useCallback(() => {
    setImportOpen(false);
  }, []);

  const dismissSnackbar = useCallback(() => {
    setSnackbar(null);
  }, []);

  const handleImported = useCallback(
    (result: ImportResult) => {
      setImportOpen(false);
      setConfigOpen(false);
      // 导入已落库；同名时提示「新增」，不要说成替换。
      const duplicated = profilesState.profiles.some(
        (profile) => profile.name === result.profile.name,
      );
      const message = duplicated
        ? zh.importSheet.successReplacement(result.profile.name)
        : zh.importSheet.success(result.profile.name);
      setSnackbar({
        id: Date.now(),
        text: result.selectError
          ? `${message} ${result.selectError.message}`
          : message,
      });
    },
    [profilesState.profiles],
  );

  const handleScopeChange = useCallback((next: TrafficScope) => {
    setScope(next);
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

  const primary: PrimaryAction | null = (() => {
    if (!activeProfile) return null;
    if (conn.statusLoading) {
      return {
        label: zh.common.connectionLoading,
        onClick: () => {},
        disabled: true,
      };
    }
    if (conn.switching) {
      return {
        label: zh.status.switching,
        onClick: () => {},
        disabled: true,
      };
    }
    switch (conn.connection.state) {
      case "connected":
        return {
          label: zh.android.disconnect,
          onClick: () => {
            void conn.disconnect();
          },
          disabled: profilesState.busy,
        };
      case "connecting":
        return {
          label: zh.status.connecting,
          onClick: () => {},
          disabled: true,
        };
      case "disconnecting":
        return {
          label: zh.status.disconnecting,
          onClick: () => {},
          disabled: true,
        };
      case "failed":
        return {
          label: zh.android.retry,
          onClick: () => {
            void conn.connect(activeProfile.id);
          },
          disabled: profilesState.busy || activeProfile.node_count === 0,
        };
      default:
        return {
          label: zh.android.connect,
          onClick: () => {
            void conn.connect(activeProfile.id);
          },
          disabled: profilesState.busy || activeProfile.node_count === 0,
        };
    }
  })();

  const liveProfileId =
    conn.connection.state === "idle" || conn.connection.state === "failed"
      ? null
      : conn.connection.profileId;
  const liveBusy =
    conn.connection.state === "connecting" ||
    conn.connection.state === "disconnecting";

  return (
    <div className="app" data-route={route}>
      {route === "home" ? (
        <>
          <TopBar
            configName={activeProfile?.name}
            loading={profilesState.loading && !activeProfile}
            onOpenConfig={openConfig}
            onOpenSettings={openSettings}
          />
          <HomePage
            profile={activeProfile}
            profilesLoading={profilesState.loading}
            loadError={profilesState.loadError}
            connection={conn.connection}
            statusLoading={conn.statusLoading}
            switching={conn.switching}
            requestError={conn.requestError}
            nodesLoading={conn.nodesLoading}
            selectedNode={conn.selectedNode}
            latency={null}
            scope={scope}
            primary={primary}
            onImport={importProfile}
            onReload={reloadProfiles}
            onOpenNodes={openNodes}
            onScopeChange={handleScopeChange}
            onDismissError={conn.dismissError}
          />
        </>
      ) : (
        <>
          <TopBar title={zh.settings.title} onBack={closeSettings} />
          <main className="screen">
            <section className="card">
              <h1 className="screen__title">{zh.settings.title}</h1>
              <p className="screen__body">{zh.settings.pending}</p>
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

      {configOpen ? (
        <ConfigSheet
          profiles={profilesState.profiles}
          activeId={profilesState.activeId}
          busy={profilesState.busy}
          refreshingId={profilesState.refreshingId}
          disabled={importOpen}
          liveBusy={liveBusy}
          loadError={profilesState.loadError}
          actionError={profilesState.actionError}
          liveProfileId={liveProfileId}
          onSelect={profilesState.selectProfile}
          onRemove={profilesState.removeProfile}
          onRename={profilesState.renameProfile}
          onRefresh={profilesState.refreshProfile}
          onReload={reloadProfiles}
          onClearError={profilesState.clearActionError}
          onImport={importProfile}
          onClose={closeConfig}
          onDisconnect={conn.disconnect}
        />
      ) : null}

      {importOpen ? (
        <ImportDialog
          onClose={closeImport}
          onImported={handleImported}
          importUrl={profilesState.importUrl}
        />
      ) : null}

      <Snackbar message={snackbar} onDismiss={dismissSnackbar} />
    </div>
  );
}
