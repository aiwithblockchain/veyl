import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import { ConfigSheet } from "./components/ConfigSheet";
import { HomePage } from "./components/HomePage";
import type { PrimaryAction } from "./components/HeroCard";
import { ImportDialog } from "./components/ImportDialog";
import { NodeSheet } from "./components/NodeSheet";
import { SettingsPage } from "./components/SettingsPage";
import { Snackbar, type SnackbarMessage } from "./components/Snackbar";
import { TopBar } from "./components/TopBar";
import { useConnection } from "./api/useConnection";
import { useProfiles } from "./api/useProfiles";
import { useSpeedTest } from "./api/useSpeedTest";
import { zh } from "./i18n/zh";
import {
  readRefreshIntervalHours,
  writeRefreshIntervalHours,
  type RefreshIntervalHours,
} from "./settings/refreshInterval";
import type { CommandError, ImportResult, TrafficScope } from "./types";

type Route = "home" | "settings";

const ROUTE_KEY = "veylRoute";

function routeFromHistory(): Route {
  const state = window.history.state as Record<string, unknown> | null;
  return state?.[ROUTE_KEY] === "settings" ? "settings" : "home";
}

export default function App() {
  const [route, setRoute] = useState<Route>(() => routeFromHistory());
  const [configOpen, setConfigOpen] = useState(false);
  const [importOpen, setImportOpen] = useState(false);
  const [nodesOpen, setNodesOpen] = useState(false);
  const [nodeSwitchError, setNodeSwitchError] =
    useState<CommandError | null>(null);
  const [snackbar, setSnackbar] = useState<SnackbarMessage | null>(null);
  const [scope, setScope] = useState<TrafficScope>("smart");
  const [refreshIntervalHours, setRefreshIntervalHours] = useState(
    readRefreshIntervalHours,
  );

  const profilesState = useProfiles();
  const activeProfile =
    profilesState.profiles.find(
      (profile) => profile.id === profilesState.activeId,
    ) ?? null;

  const reloadProfiles = useCallback(() => {
    void profilesState.reload();
  }, [profilesState.reload]);
  const showSnackbar = useCallback((text: string) => {
    setSnackbar({ id: Date.now(), text });
  }, []);
  const conn = useConnection(activeProfile, {
    onProfilesChanged: reloadProfiles,
    onNotice: showSnackbar,
  });

  const canTest =
    conn.connection.state === "connected" &&
    activeProfile !== null &&
    conn.connection.profileId === activeProfile.id &&
    conn.nodes.length > 0;
  const speed = useSpeedTest(
    activeProfile,
    conn.nodes,
    conn.nodesLoading,
    canTest,
    conn.connection.since,
  );

  // 分段控件目前只记本机偏好；持久化到 profile 需要后端命令（A1-9 接）。
  useEffect(() => {
    setScope(activeProfile?.traffic_scope ?? "smart");
  }, [activeProfile?.id, activeProfile?.traffic_scope]);

  // 打开 App 与回前台时各检查一次：距上次同步超过设定间隔才自动刷新；不做轮询。
  const autoAttemptRef = useRef<string | null>(null);
  useEffect(() => {
    const maybeRefresh = () => {
      if (document.visibilityState !== "visible" || !activeProfile) return;
      if (
        activeProfile.sync_state === "unauthorized" ||
        activeProfile.sync_state === "never"
      ) {
        return;
      }
      const last = activeProfile.last_synced_at ?? 0;
      if (Date.now() - last < refreshIntervalHours * 60 * 60 * 1000) return;
      const key = `${activeProfile.id}:${last}`;
      if (autoAttemptRef.current === key) return;
      autoAttemptRef.current = key;
      void profilesState.autoRefresh(activeProfile.id);
    };
    maybeRefresh();
    const onVisibility = () => {
      if (document.visibilityState === "visible") {
        autoAttemptRef.current = null;
        maybeRefresh();
      }
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [
    activeProfile?.id,
    activeProfile?.last_synced_at,
    activeProfile?.sync_state,
    profilesState.autoRefresh,
    refreshIntervalHours,
  ]);

  // 回前台对账：连接态由 useConnection 自己重拉；这里补一次配置列表，
  // 让 App 被系统回收期间落下的变更（节点数、同步状态）在回前台时收敛。
  // 5s 内再次可见（拉通知栏、分屏切换）不重复打后端。
  const lastReconcileRef = useRef(0);
  useEffect(() => {
    const onVisible = () => {
      if (document.visibilityState !== "visible") return;
      const now = Date.now();
      if (now - lastReconcileRef.current < 5000) return;
      lastReconcileRef.current = now;
      void profilesState.reload();
    };
    document.addEventListener("visibilitychange", onVisible);
    return () =>
      document.removeEventListener("visibilitychange", onVisible);
  }, [profilesState.reload]);

  // 连接成功后查一次通知权限：被拒不拦截连接，只在本会话提示一次。
  const notificationCheckedRef = useRef(false);
  useEffect(() => {
    if (conn.connection.state !== "connected") return;
    if (notificationCheckedRef.current) return;
    notificationCheckedRef.current = true;
    invoke<{ status: "granted" | "denied" | "unsupported" | "unknown" }>(
      "notification_permission",
    )
      .then((result) => {
        if (result.status === "denied") {
          showSnackbar(zh.home.notificationDenied);
        }
      })
      .catch(() => {
        // 命令不可用（桌面 dev）或系统不提供该权限：不打扰。
      });
  }, [conn.connection.state, showSnackbar]);

  const refreshActiveProfile = useCallback(() => {
    if (activeProfile) void profilesState.refreshProfile(activeProfile.id);
  }, [activeProfile, profilesState.refreshProfile]);

  const changeRefreshInterval = useCallback((hours: RefreshIntervalHours) => {
    setRefreshIntervalHours(hours);
    writeRefreshIntervalHours(hours);
  }, []);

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
    conn.dismissError();
    setNodeSwitchError(null);
    setNodesOpen(true);
  }, [conn.dismissError]);

  const closeNodes = useCallback(() => {
    setNodesOpen(false);
    setNodeSwitchError(null);
  }, []);

  // 抽屉打开期间切换失败会写进 connection 的 requestError，就地显示。
  useEffect(() => {
    if (nodesOpen && conn.requestError) {
      setNodeSwitchError(conn.requestError);
    }
  }, [nodesOpen, conn.requestError]);

  const switchNodeFromSheet = useCallback(
    async (tag: string) => {
      setNodeSwitchError(null);
      const outcome = await conn.switchNode(tag);
      if (outcome === "failed" || outcome === "recovered") return;
      const node = conn.nodes.find((item) => item.id === tag);
      const name = node?.name ?? tag;
      showSnackbar(
        outcome === "selected"
          ? zh.connection.selected(name)
          : zh.connection.switched(name),
      );
    },
    [conn.switchNode, conn.nodes, showSnackbar],
  );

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
          <TopBar onOpenSettings={openSettings} />
          <HomePage
            profile={activeProfile}
            profilesLoading={profilesState.loading}
            profilesBusy={profilesState.busy}
            loadError={profilesState.loadError}
            actionError={profilesState.actionError}
            connection={conn.connection}
            statusLoading={conn.statusLoading}
            switching={conn.switching}
            requestError={conn.requestError}
            nodesLoading={conn.nodesLoading}
            selectedNode={conn.selectedNode}
            latency={
              conn.selectedNode
                ? (speed.results[conn.selectedNode.id] ?? null)
                : null
            }
            scope={scope}
            primary={primary}
            profileRefreshing={
              activeProfile !== null &&
              profilesState.refreshingId === activeProfile.id
            }
            onImport={importProfile}
            onReload={reloadProfiles}
            onRefreshProfile={refreshActiveProfile}
            onOpenConfig={openConfig}
            onOpenNodes={openNodes}
            onScopeChange={handleScopeChange}
            onDismissError={conn.dismissError}
            onClearActionError={profilesState.clearActionError}
          />
        </>
      ) : (
        <>
          <TopBar title={zh.settings.title} onBack={closeSettings} />
          <SettingsPage
            profiles={profilesState.profiles}
            activeId={profilesState.activeId}
            busy={profilesState.busy}
            refreshingId={profilesState.refreshingId}
            disabled={importOpen}
            liveProfileId={liveProfileId}
            liveBusy={liveBusy}
            loadError={profilesState.loadError}
            actionError={profilesState.actionError}
            connectionError={conn.requestError}
            onSelect={profilesState.selectProfile}
            onRemove={profilesState.removeProfile}
            onRename={profilesState.renameProfile}
            onRefresh={profilesState.refreshProfile}
            onReload={reloadProfiles}
            onClearError={profilesState.clearActionError}
            onClearConnectionError={conn.dismissError}
            onImport={importProfile}
            onDisconnect={conn.disconnect}
            refreshIntervalHours={refreshIntervalHours}
            onRefreshIntervalChange={changeRefreshInterval}
          />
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

      {nodesOpen ? (
        <NodeSheet
          nodes={conn.nodes}
          selectedId={conn.selectedNode?.id ?? null}
          loading={conn.nodesLoading}
          switching={conn.switching}
          canTest={canTest}
          nodesError={conn.nodesError}
          switchError={nodeSwitchError}
          speed={speed.results}
          speedRunning={speed.running}
          speedNotice={speed.notice}
          lastTestedAt={speed.lastTestedAt}
          onSwitch={switchNodeFromSheet}
          onRetryNodes={conn.reloadNodes}
          onDismissSwitchError={() => setNodeSwitchError(null)}
          onTestAll={speed.testAll}
          onTestOne={speed.testOne}
          onSync={speed.syncFromHost}
          onClose={closeNodes}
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
