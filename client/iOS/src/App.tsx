import { useEffect, useRef, useState } from "react";

import { useConnection } from "./api/useConnection";
import { useProfiles } from "./api/useProfiles";
import { useSpeedTest } from "./api/useSpeedTest";
import { ConfigPickerSheet } from "./components/ConfigPickerSheet";
import {
  DataNotice,
  readDataNoticeAcknowledged,
  writeDataNoticeAcknowledged,
} from "./components/DataNotice";
import { HomePage } from "./components/HomePage";
import { ImportSheet } from "./components/ImportSheet";
import { NodeSheet } from "./components/NodeSheet";
import { SettingsPage } from "./components/SettingsPage";
import { TabBar, type Tab } from "./components/TabBar";
import { useVisualViewport } from "./hooks/useVisualViewport";
import { zh } from "./i18n/zh";
import {
  readRefreshIntervalMinutes,
  writeRefreshIntervalMinutes,
} from "./settings/refreshInterval";
import type { ImportResult } from "./types";
import { fastestNode } from "./utils/speed";
import pkg from "../package.json";

type SheetKind = "config" | "import" | "nodes" | null;

export default function App() {
  useVisualViewport();
  const profilesState = useProfiles();
  const [tab, setTab] = useState<Tab>("home");
  const [sheet, setSheet] = useState<SheetKind>(null);
  const [toast, setToast] = useState<string | null>(null);
  const [importFromUnauthorized, setImportFromUnauthorized] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [fastestDismissed, setFastestDismissed] = useState(false);
  const [refreshIntervalMinutes, setRefreshIntervalMinutes] = useState(
    readRefreshIntervalMinutes,
  );
  const [noticeAccepted, setNoticeAccepted] = useState(
    readDataNoticeAcknowledged,
  );
  const autoAttemptRef = useRef<string | null>(null);
  const switchInFlightRef = useRef(false);

  const changeRefreshInterval = (minutes: number) => {
    setRefreshIntervalMinutes(writeRefreshIntervalMinutes(minutes));
  };

  const activeProfile =
    profilesState.profiles.find(
      (profile) => profile.id === profilesState.activeId,
    ) ?? null;

  const conn = useConnection(activeProfile, {
    onProfilesChanged: () => {
      void profilesState.reload();
    },
    onNotice: (text) => setToast(text),
  });
  const connection = conn.connection;

  useEffect(() => {
    if (!toast) return;
    const timer = window.setTimeout(() => setToast(null), 2400);
    return () => window.clearTimeout(timer);
  }, [toast]);

  // 重连或换节点后，「更快」提示重新出现。
  useEffect(() => {
    setFastestDismissed(false);
  }, [connection.since, conn.selectedId]);

  // 打开 App 或回到前台时检查一次；不轮询，后台不刷新。
  useEffect(() => {
    const intervalMs = refreshIntervalMinutes * 60_000;
    const maybeRefresh = () => {
      if (!noticeAccepted) return;
      if (document.visibilityState !== "visible" || !activeProfile) return;
      if (
        activeProfile.sync_state === "unauthorized" ||
        activeProfile.sync_state === "never"
      ) {
        return;
      }
      const last = activeProfile.last_synced_at ?? 0;
      if (Date.now() - last < intervalMs) return;
      const key = `${activeProfile.id}:${last}`;
      if (autoAttemptRef.current === key) return;
      autoAttemptRef.current = key;
      void profilesState.autoRefresh(activeProfile.id);
    };
    maybeRefresh();
    const onVisibility = () => {
      if (!noticeAccepted) return;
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
    refreshIntervalMinutes,
    noticeAccepted,
  ]);

  const openImport = () => {
    setImportFromUnauthorized(false);
    setSheet("import");
  };

  const openImportNewLink = () => {
    setImportFromUnauthorized(true);
    setSheet("import");
  };

  const handleImported = (result: ImportResult) => {
    const replacing = importFromUnauthorized;
    setSheet(null);
    setImportFromUnauthorized(false);
    setToast(
      replacing
        ? zh.importSheet.successReplacement(result.profile.name)
        : zh.importSheet.success(result.profile.name),
    );
    if (result.selectError) profilesState.reportError(result.selectError);
  };

  const liveProfileId =
    connection.state === "connecting" ||
    connection.state === "connected" ||
    connection.state === "disconnecting"
      ? connection.profileId
      : null;
  const connectedProfile = liveProfileId
    ? (profilesState.profiles.find(
        (profile) => profile.id === liveProfileId,
      ) ?? null)
    : null;
  const connected = connection.state === "connected";
  const connectedToActive =
    connected && connection.profileId === activeProfile?.id;
  const speed = useSpeedTest(
    activeProfile,
    conn.nodes,
    conn.nodesLoading,
    noticeAccepted && connectedToActive,
    connection.since,
  );
  const openNodes = () => {
    setSheet("nodes");
    void speed.syncFromHost();
  };
  const handleSwitch = async (id: string, name: string) => {
    if (id === conn.selectedId || switchInFlightRef.current) return;
    switchInFlightRef.current = true;
    try {
      const outcome = await conn.switchNode(id);
      if (outcome === "hot" && connectedToActive) {
        setToast(zh.connection.switched(name));
      }
    } finally {
      switchInFlightRef.current = false;
    }
  };
  const activeLatency =
    conn.selectedId !== null ? (speed.results[conn.selectedId] ?? null) : null;
  const fastestCandidate = fastestNode(conn.nodes, speed.results);
  const fastest =
    !fastestDismissed &&
    connectedToActive &&
    conn.nodes.length > 1 &&
    fastestCandidate !== null &&
    fastestCandidate.node.id !== conn.selectedId
      ? fastestCandidate
      : null;
  const connectionBusy =
    conn.switching ||
    connection.state === "connecting" ||
    connection.state === "disconnecting";
  const snapshotErrorVisible =
    connection.error !== null &&
    (connection.state === "failed" || connection.state === "idle");

  const handleRemove = async (id: string) => {
    setDeleting(true);
    try {
      if (liveProfileId === id) {
        // 删当前连接中的配置：先断开，后端拒绝就停下并显示原因。
        const ok = await conn.disconnect();
        if (!ok) return;
      }
      const removed = await profilesState.removeProfile(id);
      if (removed) speed.forgetProfile(id);
    } finally {
      setDeleting(false);
    }
  };

  const manualRefresh = async () => {
    const id = activeProfile?.id;
    if (!id) return;
    const ok = await profilesState.refreshProfile(id);
    if (ok) {
      setToast(
        connection.state === "connected" && connection.profileId === id
          ? zh.profiles.refreshLiveHint
          : zh.settings.refreshed,
      );
    }
  };

  const primary = (() => {
    if (!activeProfile) {
      if (profilesState.loadError && profilesState.profiles.length === 0) {
        return {
          label: zh.actions.reload,
          onClick: () => void profilesState.reload(),
          disabled: false,
        };
      }
      return {
        label: zh.actions.importSubscription,
        onClick: openImport,
        disabled: false,
      };
    }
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
    if (connection.state === "connected") {
      return {
        label: zh.actions.disconnect,
        onClick: () => void conn.disconnect(),
        disabled: false,
      };
    }
    if (connection.state === "connecting") {
      return {
        label: zh.status.connecting,
        onClick: () => {},
        disabled: true,
      };
    }
    if (connection.state === "disconnecting") {
      return {
        label: zh.status.disconnecting,
        onClick: () => {},
        disabled: true,
      };
    }
    return {
      label:
        connection.state === "failed"
          ? zh.actions.retry
          : zh.actions.connect,
      onClick: () => void conn.connect(activeProfile.id),
      disabled: profilesState.busy || activeProfile.node_count === 0,
    };
  })();

  if (!noticeAccepted) {
    return (
      <div className="app">
        <DataNotice
          onAccept={() => {
            try {
              writeDataNoticeAcknowledged();
            } catch {
              // 写失败也要进入主界面，不能永久卡在说明页。
            }
            setNoticeAccepted(true);
          }}
        />
      </div>
    );
  }

  return (
    <div className="app">
      {tab === "home" ? (
        <HomePage
          activeProfile={activeProfile}
          connection={connection}
          connectedProfile={connectedProfile}
          switching={conn.switching}
          statusLoading={conn.statusLoading}
          selectedNode={conn.selectedNode}
          latency={activeLatency}
          fastest={fastest}
          canTest={connectedToActive}
          speedRunning={speed.running}
          nodesLoading={conn.nodesLoading}
          nodeDisabled={connectionBusy}
          primary={primary}
          refreshing={
            activeProfile !== null &&
            profilesState.refreshingId === activeProfile.id
          }
          profileBusy={profilesState.busy}
          loadingProfiles={profilesState.loading}
          hasProfiles={profilesState.profiles.length > 0}
          loadError={profilesState.loadError}
          actionError={profilesState.actionError}
          requestError={conn.requestError}
          nodesError={conn.nodesError}
          snapshotErrorVisible={snapshotErrorVisible}
          onReload={() => void profilesState.reload()}
          onRefreshConfig={() => void manualRefresh()}
          onOpenPicker={() => setSheet("config")}
          onOpenNodes={openNodes}
          onTestNode={(id) => void speed.testOne(id)}
          onSwitchFastest={() => {
            if (fastest) void handleSwitch(fastest.node.id, fastest.node.name);
          }}
          onDismissFastest={() => setFastestDismissed(true)}
          onDismissActionError={profilesState.clearActionError}
          onDismissRequestError={conn.clearRequestError}
          onRetryNodes={conn.reloadNodes}
          onDismissNodesError={conn.clearNodesError}
        />
      ) : (
        <SettingsPage
          profiles={profilesState.profiles}
          activeId={profilesState.activeId}
          liveProfileId={liveProfileId}
          busy={profilesState.busy || deleting || connectionBusy}
          refreshingId={profilesState.refreshingId}
          actionError={profilesState.actionError}
          requestError={conn.requestError}
          loading={profilesState.loading}
          loadError={profilesState.loadError}
          version={pkg.version}
          onReload={() => void profilesState.reload()}
          onSelect={profilesState.selectProfile}
          onRemove={(id) => {
            void handleRemove(id);
          }}
          onRename={profilesState.renameProfile}
          onRefresh={profilesState.refreshProfile}
          onImport={openImport}
          onImportNewLink={openImportNewLink}
          onDismissError={profilesState.clearActionError}
          onDismissRequestError={conn.clearRequestError}
          refreshIntervalMinutes={refreshIntervalMinutes}
          onRefreshIntervalChange={changeRefreshInterval}
        />
      )}

      <TabBar
        tab={tab}
        onChange={(next) => {
          setTab(next);
          setSheet(null);
        }}
      />

      {sheet === "config" ? (
        <ConfigPickerSheet
          profiles={profilesState.profiles}
          activeId={profilesState.activeId}
          busy={profilesState.busy}
          onSelect={profilesState.selectProfile}
          onManage={() => {
            setSheet(null);
            setTab("settings");
          }}
          onImport={openImport}
          onClose={() => setSheet(null)}
        />
      ) : null}

      {sheet === "import" ? (
        <ImportSheet
          onClose={() => {
            setSheet(null);
            setImportFromUnauthorized(false);
          }}
          onImported={handleImported}
          importUrl={profilesState.importUrl}
        />
      ) : null}

      {sheet === "nodes" && activeProfile ? (
        <NodeSheet
          nodes={conn.nodes}
          selectedId={conn.selectedId}
          loading={conn.nodesLoading}
          disabled={connectionBusy}
          error={conn.nodesError}
          speed={speed.results}
          speedRunning={speed.running}
          speedProgress={speed.progress}
          speedNotice={speed.notice}
          lastTestedAt={speed.lastTestedAt}
          canTest={connectedToActive}
          onRetry={conn.reloadNodes}
          onTestAll={() => void speed.testAll()}
          onTestOne={(id) => void speed.testOne(id)}
          onCancelTest={speed.cancel}
          onSelect={(id, name) => void handleSwitch(id, name)}
          onSwitch={(id, name) => void handleSwitch(id, name)}
          onClose={() => setSheet(null)}
        />
      ) : null}

      {toast ? (
        <div className="toast" role="status">
          {toast}
        </div>
      ) : null}
    </div>
  );
}
