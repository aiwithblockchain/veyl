import { zh } from "../i18n/zh";
import { fastestNode, speedLabel, speedTone } from "../utils/speed";
import { formatAgo } from "../utils/time";
import type {
  CommandError,
  SpeedEntry,
  SpeedProgress,
  TunnelNode,
} from "../types";
import { ErrorNote } from "./ErrorNote";
import { GaugeIcon } from "./icons";
import { Sheet } from "./Sheet";

type Props = {
  nodes: TunnelNode[];
  selectedId: string | null;
  loading: boolean;
  disabled: boolean;
  error: CommandError | null;
  speed: Record<string, SpeedEntry>;
  speedRunning: boolean;
  speedProgress: SpeedProgress | null;
  speedNotice: string | null;
  lastTestedAt: number | null;
  canTest: boolean;
  onRetry: () => void;
  onSelect: (id: string, name: string) => void;
  onSwitch: (id: string, name: string) => void;
  onTestAll: () => void;
  onTestOne: (id: string) => void;
  onCancelTest: () => void;
  onClose: () => void;
};

export function NodeSheet({
  nodes,
  selectedId,
  loading,
  disabled,
  error,
  speed,
  speedRunning,
  speedProgress,
  speedNotice,
  lastTestedAt,
  canTest,
  onRetry,
  onSelect,
  onSwitch,
  onTestAll,
  onTestOne,
  onCancelTest,
  onClose,
}: Props) {
  const switchDisabled = !canTest || disabled || speedRunning;
  const fastest = fastestNode(nodes, speed);
  const showFastest =
    nodes.length > 1 &&
    fastest !== null &&
    fastest.node.id !== selectedId;
  const testAllDisabled =
    !canTest ||
    nodes.length === 0 ||
    speedRunning ||
    loading ||
    disabled;
  const speedActions = speedProgress ? (
    <button
      type="button"
      className="btn btn--ghost node-speed__cancel"
      onClick={onCancelTest}
    >
      {zh.speed.progress(speedProgress.done, speedProgress.total)}
      {" · "}
      {zh.speed.cancel}
    </button>
  ) : (
    <button
      type="button"
      className="btn btn--ghost node-speed__all"
      disabled={testAllDisabled}
      onClick={onTestAll}
    >
      {zh.speed.testAll}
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
          {speedNotice !== null || !canTest ? (
            <p className="sheet__lead">
              {speedNotice ?? zh.speed.autoTestHintOff}
            </p>
          ) : null}
          {!canTest && lastTestedAt !== null ? (
            <p className="sheet__lead sheet__lead--sub">
              {zh.speed.lastTestedAgo(formatAgo(lastTestedAt))}
            </p>
          ) : null}
          {showFastest && fastest ? (
            <button
              type="button"
              className="speed-banner"
              disabled={switchDisabled}
              onClick={() => {
                onSwitch(fastest.node.id, fastest.node.name);
                onClose();
              }}
            >
              {zh.speed.fastest(fastest.node.name)}
            </button>
          ) : null}
          <ul className="node-list">
            {nodes.map((node) => {
              const current = node.id === selectedId;
              const entry = speed[node.id];
              const label = speedLabel(entry);
              const tone = speedTone(entry);
              const tested =
                entry !== undefined &&
                entry.state !== "untested" &&
                entry.state !== "testing";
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
                        onSelect(node.id, node.name);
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
                      <span
                        className={`node-option__latency${tone}${
                          entry?.state === "ok" ? " num" : ""
                        }`}
                      >
                        {label}
                      </span>
                    </button>
                    <button
                      type="button"
                      className="node-option__test"
                      aria-label={zh.speed.testAria(node.name, tested)}
                      title={zh.speed.testAria(node.name, tested)}
                      disabled={!canTest || speedRunning || disabled}
                      onClick={() => onTestOne(node.id)}
                    >
                      <GaugeIcon />
                      <span>{tested ? zh.speed.retest : zh.speed.test}</span>
                    </button>
                  </div>
                </li>
              );
            })}
          </ul>
        </>
      )}
    </Sheet>
  );
}
