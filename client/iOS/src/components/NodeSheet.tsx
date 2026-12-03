import { zh } from "../i18n/zh";
import { speedLabel, speedTone } from "../utils/speed";
import type {
  CommandError,
  SpeedEntry,
  SpeedProgress,
  TunnelNode,
} from "../types";
import { ErrorNote } from "./ErrorNote";
import { Sheet } from "./Sheet";

type Props = {
  nodes: TunnelNode[];
  selectedId: string | null;
  /** 隧道连接的正是当前查看的配置，切换会重启隧道。 */
  willReconnect: boolean;
  loading: boolean;
  disabled: boolean;
  error: CommandError | null;
  speed: Record<string, SpeedEntry>;
  speedRunning: boolean;
  speedProgress: SpeedProgress | null;
  speedNotice: string | null;
  canTest: boolean;
  onRetry: () => void;
  onSelect: (id: string) => void;
  onTestAll: () => void;
  onTestOne: (id: string) => void;
  onCancelTest: () => void;
  onClose: () => void;
};

export function NodeSheet({
  nodes,
  selectedId,
  willReconnect,
  loading,
  disabled,
  error,
  speed,
  speedRunning,
  speedProgress,
  speedNotice,
  canTest,
  onRetry,
  onSelect,
  onTestAll,
  onTestOne,
  onCancelTest,
  onClose,
}: Props) {
  const testAllDisabled =
    !canTest ||
    nodes.length === 0 ||
    speedRunning ||
    loading ||
    disabled;
  const speedActions = speedProgress ? (
    <>
      <span className="node-speed__progress" role="status">
        {zh.speed.progress(speedProgress.done, speedProgress.total)}
      </span>
      <button
        type="button"
        className="btn btn--ghost node-speed__cancel"
        onClick={onCancelTest}
      >
        {zh.speed.cancel}
      </button>
    </>
  ) : (
    <button
      type="button"
      className="btn btn--ghost node-speed__all"
      disabled={testAllDisabled}
      onClick={onTestAll}
    >
      {canTest ? zh.speed.testAll : zh.speed.needConnection}
    </button>
  );

  return (
    <Sheet title={zh.nodes.title} onClose={onClose} actions={speedActions}>
      {error ? (
        <ErrorNote
          error={error}
          actions={
            <button
              type="button"
              className="btn btn--ghost notice__action"
              onClick={onRetry}
            >
              {zh.actions.retry}
            </button>
          }
        />
      ) : loading ? (
        <p className="sheet__lead">{zh.nodes.loading}</p>
      ) : nodes.length === 0 ? (
        <p className="sheet__lead">{zh.nodes.empty}</p>
      ) : (
        <>
          <p className="sheet__lead">
            {speedNotice ??
              (canTest
                ? willReconnect
                  ? zh.nodes.connectedHint
                  : zh.nodes.pickHint
                : zh.speed.needConnection)}
          </p>
          <ul className="node-list">
            {nodes.map((node) => {
              const current = node.id === selectedId;
              const entry = speed[node.id];
              const label = speedLabel(entry);
              const tone = speedTone(entry);
              // 不可测时：没结果的延迟位直接写「连接后可测速」，已测结果保留展示。
              const blockedHint = !canTest && (!entry || entry.state === "untested");
              const latencyDisabled = speedRunning || disabled;
              const errorText = entry?.error?.message ?? "";
              const showError =
                errorText !== "" && errorText !== zh.speed.failed;
              return (
                <li key={node.id}>
                  <div
                    className={`node-option${
                      current ? " is-current" : ""
                    }`}
                  >
                    <button
                      type="button"
                      className="node-option__main"
                      disabled={disabled || speedRunning}
                      onClick={() => {
                        onSelect(node.id);
                        onClose();
                      }}
                    >
                      <span
                        className={`node-option__dot${
                          current ? " is-on" : ""
                        }`}
                        aria-hidden="true"
                      />
                      <span className="node-option__name">{node.name}</span>
                      {current ? (
                        <span className="node-option__check">
                          {zh.profiles.current}
                        </span>
                      ) : null}
                    </button>
                    <button
                      type="button"
                      className={`node-option__latency${tone}${
                        entry?.state === "ok" ? " num" : ""
                      }${blockedHint ? " is-blocked" : ""}`}
                      disabled={latencyDisabled}
                      title={
                        canTest
                          ? zh.speed.latencyAria(node.name)
                          : zh.speed.needConnection
                      }
                      onClick={() => onTestOne(node.id)}
                    >
                      {blockedHint ? zh.speed.needConnection : label}
                    </button>
                  </div>
                  {showError ? (
                    <p className="node-option__error">{errorText}</p>
                  ) : null}
                </li>
              );
            })}
          </ul>
        </>
      )}
    </Sheet>
  );
}
