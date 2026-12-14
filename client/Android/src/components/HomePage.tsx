import { ConfigBar } from "./ConfigBar";
import { ErrorNote } from "./ErrorNote";
import { HeroCard, type PrimaryAction } from "./HeroCard";
import { NodeCard } from "./NodeCard";
import { zh } from "../i18n/zh";
import type {
  CommandError,
  ConnectionSnapshot,
  Profile,
  SpeedEntry,
  TrafficScope,
  TunnelNode,
} from "../types";

type Props = {
  profile: Profile | null;
  profilesLoading: boolean;
  profilesBusy: boolean;
  loadError: CommandError | null;
  actionError: CommandError | null;
  connection: ConnectionSnapshot;
  statusLoading: boolean;
  switching: boolean;
  requestError: CommandError | null;
  nodesLoading: boolean;
  selectedNode: TunnelNode | null;
  latency: SpeedEntry | null;
  scope: TrafficScope;
  primary: PrimaryAction | null;
  /** 当前配置正在刷新：配置条上的刷新按钮转圈并禁用。 */
  profileRefreshing: boolean;
  onImport: () => void;
  onReload: () => void;
  onRefreshProfile: () => void;
  onOpenConfig: () => void;
  onOpenNodes: () => void;
  onScopeChange: (scope: TrafficScope) => void;
  onDismissError: () => void;
  onClearActionError: () => void;
};

export function HomePage({
  profile,
  profilesLoading,
  profilesBusy,
  loadError,
  actionError,
  connection,
  statusLoading,
  switching,
  requestError,
  nodesLoading,
  selectedNode,
  latency,
  scope,
  primary,
  profileRefreshing,
  onImport,
  onReload,
  onRefreshProfile,
  onOpenConfig,
  onOpenNodes,
  onScopeChange,
  onDismissError,
  onClearActionError,
}: Props) {
  if (profilesLoading && !profile) {
    return (
      <main className="screen">
        <section className="card">
          <p className="screen__body">{zh.common.loading}</p>
        </section>
      </main>
    );
  }

  if (!profile) {
    return (
      <main className="screen">
        {loadError ? (
          <ErrorNote
            error={loadError}
            actions={
              <button
                type="button"
                className="btn btn--ghost error-note__action"
                onClick={onReload}
              >
                {zh.actions.reload}
              </button>
            }
          />
        ) : (
          <section className="card empty">
            <h1 className="screen__title">{zh.profiles.emptyTitle}</h1>
            <p className="screen__body">{zh.profiles.emptyBody}</p>
            <button
              type="button"
              className="btn btn--primary btn--block"
              onClick={onImport}
            >
              {zh.android.importSubscription}
            </button>
          </section>
        )}
      </main>
    );
  }

  // 401 与 403 都落 sync_state=unauthorized；靠 sync_error 固定短语区分（core 常量）。
  const accountBlocked = profile.sync_error?.includes("停用") ?? false;
  const syncFailure: CommandError | null =
    profile.sync_state === "unauthorized"
      ? {
          code: "PROFILE_UNAUTHORIZED",
          message: profile.sync_error ?? zh.profiles.sync.unauthorized,
          reason: zh.home.unauthorizedReason,
          hint: accountBlocked
            ? zh.home.accountBlockedHint
            : zh.home.unauthorizedHint,
        }
      : null;
  // 已连接时节点集是连接时冻结的，不能被零节点卡替换。
  const zeroNodes =
    connection.state !== "connected" && profile.node_count === 0;
  // 列表 / 配置读取失败的 reload 不动声色，就地补一条；刷新错误优先。
  const bannerError = actionError ?? loadError;

  return (
    <main className="screen">
      <ConfigBar
        profile={profile}
        refreshing={profileRefreshing}
        disabled={
          profilesBusy ||
          profileRefreshing ||
          profile.sync_state === "unauthorized"
        }
        onRefresh={onRefreshProfile}
        onOpenPicker={onOpenConfig}
      />

      {bannerError ? (
        <ErrorNote
          error={bannerError}
          actions={
            <>
              <button
                type="button"
                className="btn btn--ghost error-note__action"
                onClick={onReload}
              >
                {zh.actions.reload}
              </button>
              {actionError ? (
                <button
                  type="button"
                  className="btn btn--ghost error-note__action"
                  onClick={onClearActionError}
                >
                  {zh.actions.close}
                </button>
              ) : null}
            </>
          }
        />
      ) : null}

      <HeroCard
        connection={connection}
        statusLoading={statusLoading}
        switching={switching}
        requestError={requestError}
        scope={scope}
        primary={
          primary ?? {
            label: zh.android.connect,
            onClick: () => {},
            disabled: true,
          }
        }
        onScopeChange={onScopeChange}
        onSwapNode={onOpenNodes}
        onDismissError={onDismissError}
      />

      {syncFailure ? (
        <ErrorNote
          error={syncFailure}
          actions={
            accountBlocked ? undefined : (
              <button
                type="button"
                className="btn btn--ghost error-note__action"
                onClick={onImport}
              >
                {zh.profiles.reimport}
              </button>
            )
          }
        />
      ) : null}

      {zeroNodes ? (
        <>
          <section className="card empty">
            <h2 className="screen__title">{zh.android.nodeNone}</h2>
            <p className="screen__body">{zh.home.zeroNodesHint}</p>
            <div className="empty__actions">
              <button
                type="button"
                className="btn btn--ghost"
                disabled={profilesBusy}
                onClick={onRefreshProfile}
              >
                {zh.profiles.refresh}
              </button>
              <button
                type="button"
                className="btn btn--ghost"
                onClick={onImport}
              >
                {zh.profiles.reimport}
              </button>
            </div>
          </section>
        </>
      ) : (
        <NodeCard
          node={selectedNode}
          nodeCount={profile.node_count}
          latency={latency}
          latencyLive={
            connection.state === "connected" &&
            connection.profileId === profile.id
          }
          loading={nodesLoading}
          disabled={switching || statusLoading}
          onOpenNodes={onOpenNodes}
        />
      )}
    </main>
  );
}
