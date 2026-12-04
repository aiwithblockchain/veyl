import { useEffect, useState } from "react";

import { ErrorNote } from "./ErrorNote";
import { SpeedBadge } from "./SpeedBadge";
import { zh } from "../i18n/zh";
import { formatAgo } from "../utils/time";
import type {
  CommandError,
  SpeedEntry,
  SpeedProgress,
  TunnelNode,
} from "../types";

type Props = {
  nodes: TunnelNode[];
  selectedId: string | null;
  loading: boolean;
  switching: boolean;
  canTest: boolean;
  nodesError: CommandError | null;
  switchError: CommandError | null;
  speed: Record<string, SpeedEntry>;
  speedRunning: boolean;
  speedProgress: SpeedProgress | null;
  speedNotice: string | null;
  lastTestedAt: number | null;
  onSwitch: (tag: string) => Promise<void>;
  onRetryNodes: () => void;
  onDismissSwitchError: () => void;
  onTestAll: () => void;
  onTestOne: (tag: string) => void;
  onCancelTest: () => void;
  onSync: () => void;
  onClose: () => void;
};

export function NodeSheet({
  nodes,
  selectedId,
  loading,
  switching,
  canTest,
  nodesError,
  switchError,
  speed,
  speedRunning,
  speedProgress,
  speedNotice,
  lastTestedAt,
  onSwitch,
  onRetryNodes,
  onDismissSwitchError,
  onTestAll,
  onTestOne,
  onCancelTest,
  onSync,
  onClose,
}: Props) {
  const [pendingTag, setPendingTag] = useState<string | null>(null);
  // 取消测速放到独立位置，并延迟启用，避免连点「全部测速」误取消。
  const [cancelArmed, setCancelArmed] = useState(false);
  const busy = switching || pendingTag !== null;

  useEffect(() => {
    if (!speedRunning) {
      setCancelArmed(false);
      return;
    }
    const timer = window.setTimeout(() => setCancelArmed(true), 300);
    return () => window.clearTimeout(timer);
  }, [speedRunning]);

  // 每次打开抽屉从宿主内存缓存回填一次。
  useEffect(() => {
    onSync();
  }, [onSync]);

  const selectNode = async (tag: string) => {
    if (busy || speedRunning || loading) return;
    setPendingTag(tag);
    try {
      await onSwitch(tag);
    } finally {
      setPendingTag(null);
    }
  };

  const testAllDisabled =
    !canTest || loading || nodes.length === 0 || speedRunning || busy;

  return (
    <div className="modal" role="presentation">
      <div className="modal__backdrop" aria-hidden="true" onClick={onClose} />
      <section
        className="sheet"
        role="dialog"
        aria-modal="true"
        aria-labelledby="node-sheet-title"
      >
        <header className="sheet__head">
          <h2 className="sheet__title" id="node-sheet-title">
            {zh.nodes.title}
          </h2>
          <div className="sheet__head-actions">
            <button
              type="button"
              className="btn btn--ghost node-speed__action"
              disabled={testAllDisabled}
              aria-busy={speedRunning}
              onClick={onTestAll}
            >
              {speedRunning ? (
                <>
                  <span className="btn__spinner" aria-hidden="true" />
                  {speedProgress
                    ? zh.speed.runningProgress(
                        speedProgress.done,
                        speedProgress.total,
                      )
                    : zh.speed.testing}
                </>
              ) : (
                zh.speed.testAll
              )}
            </button>
            <button
              type="button"
              className="icon-button"
              aria-label={zh.actions.close}
              onClick={onClose}
            >
              <CloseIcon />
            </button>
          </div>
        </header>

        <div className="sheet__body sheet__body--inset">
          {nodesError ? (
            <ErrorNote
              error={nodesError}
              actions={
                <button
                  type="button"
                  className="btn btn--ghost error-note__action"
                  onClick={onRetryNodes}
                >
                  {zh.actions.retry}
                </button>
              }
            />
          ) : null}

          {switchError ? (
            <ErrorNote
              error={switchError}
              actions={
                <button
                  type="button"
                  className="btn btn--ghost error-note__action"
                  onClick={onDismissSwitchError}
                >
                  {zh.actions.close}
                </button>
              }
            />
          ) : null}

          {loading && nodes.length === 0 ? (
            <p className="sheet__note">{zh.nodes.loading}</p>
          ) : nodes.length === 0 ? (
            nodesError ? null : (
              <p className="sheet__note">{zh.nodes.empty}</p>
            )
          ) : (
            <>
              {speedNotice ? (
                <p className="sheet__note">{speedNotice}</p>
              ) : null}
              {!canTest ? (
                <p className="sheet__note">{zh.speed.connectToTest}</p>
              ) : null}
              {!canTest && lastTestedAt !== null ? (
                <p className="sheet__note">
                  {zh.speed.lastTestedAgo(formatAgo(lastTestedAt))}
                </p>
              ) : null}
              {speedRunning ? (
                <button
                  type="button"
                  className="btn btn--ghost btn--block"
                  disabled={!cancelArmed}
                  onClick={onCancelTest}
                >
                  {zh.speed.cancelTest}
                </button>
              ) : null}

              <ul className="node-list">
                {nodes.map((node) => {
                  const current = node.id === selectedId;
                  const entry = speed[node.id];
                  const tested =
                    entry !== undefined &&
                    entry.state !== "untested" &&
                    entry.state !== "testing";
                  return (
                    <li key={node.id}>
                      <div
                        className={`node-row${current ? " is-current" : ""}`}
                      >
                        <button
                          type="button"
                          className="node-row__main"
                          aria-current={current ? "true" : undefined}
                          disabled={busy || speedRunning || loading}
                          onClick={() => {
                            void selectNode(node.id);
                          }}
                        >
                          <span className="node-row__check" aria-hidden="true">
                            {current ? <CheckIcon /> : null}
                          </span>
                          <span className="node-row__name">{node.name}</span>
                          {pendingTag === node.id ? (
                            <span
                              className="btn__spinner node-row__spinner"
                              role="status"
                              aria-label={zh.common.processing}
                            />
                          ) : (
                            <SpeedBadge entry={entry} cached={!canTest} />
                          )}
                        </button>
                        <button
                          type="button"
                          className="node-row__test"
                          aria-label={zh.speed.testAria(node.name, tested)}
                          disabled={
                            !canTest ||
                            busy ||
                            speedRunning ||
                            loading
                          }
                          onClick={() => onTestOne(node.id)}
                        >
                          {entry?.state === "testing" ? (
                            <span
                              className="btn__spinner"
                              aria-hidden="true"
                            />
                          ) : tested ? (
                            zh.speed.retest
                          ) : (
                            zh.speed.test
                          )}
                        </button>
                      </div>
                    </li>
                  );
                })}
              </ul>
            </>
          )}
        </div>
      </section>
    </div>
  );
}

function CheckIcon() {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
      <path
        fill="currentColor"
        d="M9 16.17 4.83 12l-1.42 1.41L9 19 21 7l-1.41-1.41z"
      />
    </svg>
  );
}

function CloseIcon() {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
      <path
        fill="currentColor"
        d="M19 6.41 17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z"
      />
    </svg>
  );
}
