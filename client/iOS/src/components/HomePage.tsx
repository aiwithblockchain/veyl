import { zh } from "../i18n/zh";
import type {
  CommandError,
  ConnectionSnapshot,
  Profile,
  SpeedEntry,
  TunnelNode,
} from "../types";
import type { FastestNode } from "../utils/speed";
import { ConfigBar } from "./ConfigBar";
import { ConnectionScreen } from "./ConnectionScreen";
import { ErrorNote } from "./ErrorNote";
import { NodeCard } from "./NodeCard";
import logoUrl from "../assets/logo.png";

export type PrimaryAction = {
  label: string;
  onClick: () => void;
  disabled: boolean;
};

type Props = {
  activeProfile: Profile | null;
  connection: ConnectionSnapshot;
  connectedProfile: Profile | null;
  switching: boolean;
  statusLoading: boolean;
  selectedNode: TunnelNode | null;
  latency: SpeedEntry | null;
  lastTestedAt: number | null;
  fastest: FastestNode | null;
  canTest: boolean;
  speedRunning: boolean;
  nodesLoading: boolean;
  nodeDisabled: boolean;
  primary: PrimaryAction;
  refreshing: boolean;
  profileBusy: boolean;
  loadingProfiles: boolean;
  hasProfiles: boolean;
  loadError: CommandError | null;
  actionError: CommandError | null;
  requestError: CommandError | null;
  nodesError: CommandError | null;
  snapshotErrorVisible: boolean;
  onReload: () => void;
  onRefreshConfig: () => void;
  onOpenPicker: () => void;
  onOpenNodes: () => void;
  onTestNode: (id: string) => void;
  onSwitchFastest: () => void;
  onDismissFastest: () => void;
  onDismissActionError: () => void;
  onDismissRequestError: () => void;
  onRetryNodes: () => void;
  onDismissNodesError: () => void;
};

export function HomePage({
  activeProfile,
  connection,
  connectedProfile,
  switching,
  statusLoading,
  selectedNode,
  latency,
  lastTestedAt,
  fastest,
  canTest,
  speedRunning,
  nodesLoading,
  nodeDisabled,
  primary,
  refreshing,
  profileBusy,
  loadingProfiles,
  hasProfiles,
  loadError,
  actionError,
  requestError,
  nodesError,
  snapshotErrorVisible,
  onReload,
  onRefreshConfig,
  onOpenPicker,
  onOpenNodes,
  onTestNode,
  onSwitchFastest,
  onDismissFastest,
  onDismissActionError,
  onDismissRequestError,
  onRetryNodes,
  onDismissNodesError,
}: Props) {
  return (
    <div className="page home">
      <header className="brandbar">
        <span className="brandbar__brand">
          <img className="brandbar__logo" src={logoUrl} alt="" />
          {zh.appName}
        </span>
      </header>
      {activeProfile ? (
        <ConfigBar
          profile={activeProfile}
          loading={loadingProfiles}
          busy={profileBusy}
          refreshing={refreshing}
          onRefresh={onRefreshConfig}
          onOpenPicker={onOpenPicker}
        />
      ) : null}

      {loadError && hasProfiles ? (
        <ErrorNote
          error={loadError}
          actions={
            <button
              type="button"
              className="btn btn--ghost notice__action"
              onClick={onReload}
            >
              {zh.actions.reload}
            </button>
          }
        />
      ) : null}
      {actionError ? (
        <ErrorNote
          error={actionError}
          actions={
            <button
              type="button"
              className="btn btn--ghost notice__action"
              onClick={onDismissActionError}
            >
              {zh.actions.dismiss}
            </button>
          }
        />
      ) : null}
      {requestError && !snapshotErrorVisible ? (
        <ErrorNote
          error={requestError}
          actions={
            <button
              type="button"
              className="btn btn--ghost notice__action"
              onClick={onDismissRequestError}
            >
              {zh.actions.dismiss}
            </button>
          }
        />
      ) : null}
      {nodesError ? (
        <ErrorNote
          error={nodesError}
          actions={
            <>
              <button
                type="button"
                className="btn btn--ghost notice__action"
                onClick={onRetryNodes}
              >
                {zh.actions.retry}
              </button>
              <button
                type="button"
                className="btn btn--ghost notice__action"
                onClick={onDismissNodesError}
              >
                {zh.actions.dismiss}
              </button>
            </>
          }
        />
      ) : null}

      {loadingProfiles && !activeProfile ? (
        <p className="page__loading">{zh.common.loading}</p>
      ) : !activeProfile ? (
        <section className="hero hero--empty">
          <h2 className="empty__title">
            {loadError ? zh.profiles.loadFailedTitle : zh.profiles.emptyTitle}
          </h2>
          {loadError ? <ErrorNote error={loadError} /> : null}
          <button
            type="button"
            className="btn btn--primary hero__primary"
            onClick={primary.onClick}
            disabled={primary.disabled}
          >
            {primary.label}
          </button>
        </section>
      ) : statusLoading ? (
        <section className="hero hero--empty">
          <p className="hero__note">{zh.common.connectionLoading}</p>
          <button
            type="button"
            className="btn btn--primary hero__primary"
            onClick={primary.onClick}
            disabled={primary.disabled}
          >
            {primary.label}
          </button>
        </section>
      ) : (
        <ConnectionScreen
          profile={activeProfile}
          connection={connection}
          connectedProfile={connectedProfile}
          switching={switching}
          primaryLabel={primary.label}
          onPrimary={primary.onClick}
          primaryDisabled={primary.disabled}
          onOpenNodes={onOpenNodes}
          nodeDisabled={nodeDisabled}
          latency={latency}
          canTest={canTest}
          speedRunning={speedRunning}
          onTest={() => {
            if (selectedNode) onTestNode(selectedNode.id);
          }}
          fastest={fastest}
          onSwitchFastest={onSwitchFastest}
          onDismissFastest={onDismissFastest}
        />
      )}

      {activeProfile ? (
        <>
          {connection.state === "connected" &&
          connection.profileId === activeProfile.id ? null : (
            <NodeCard
              node={selectedNode}
              nodeCount={activeProfile.node_count}
              loading={nodesLoading}
              disabled={nodeDisabled}
              connectedElsewhere={
                connection.state === "connected" &&
                connection.profileId !== activeProfile.id
              }
              latency={latency}
              lastTestedAt={lastTestedAt}
              onOpen={onOpenNodes}
            />
          )}
        </>
      ) : null}
    </div>
  );
}
