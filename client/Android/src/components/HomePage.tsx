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
  loadError: CommandError | null;
  connection: ConnectionSnapshot;
  statusLoading: boolean;
  switching: boolean;
  requestError: CommandError | null;
  nodesLoading: boolean;
  selectedNode: TunnelNode | null;
  latency: SpeedEntry | null;
  scope: TrafficScope;
  primary: PrimaryAction | null;
  onImport: () => void;
  onReload: () => void;
  onOpenNodes: () => void;
  onScopeChange: (scope: TrafficScope) => void;
  onDismissError: () => void;
};

export function HomePage({
  profile,
  profilesLoading,
  loadError,
  connection,
  statusLoading,
  switching,
  requestError,
  nodesLoading,
  selectedNode,
  latency,
  scope,
  primary,
  onImport,
  onReload,
  onOpenNodes,
  onScopeChange,
  onDismissError,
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

  return (
    <main className="screen">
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
      <NodeCard
        node={selectedNode}
        nodeCount={profile.node_count}
        latency={latency}
        loading={nodesLoading}
        disabled={switching || statusLoading}
        onOpenNodes={onOpenNodes}
      />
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
      ) : null}
    </main>
  );
}
