import { useEffect, useState } from "react";

import { ErrorNote } from "./ErrorNote";
import { zh } from "../i18n/zh";
import { formatUptime } from "../utils/time";
import type {
  CommandError,
  ConnectionPhase,
  ConnectionSnapshot,
  TrafficScope,
} from "../types";

export type PrimaryAction = {
  label: string;
  onClick: () => void;
  disabled: boolean;
};

type Props = {
  connection: ConnectionSnapshot;
  statusLoading: boolean;
  switching: boolean;
  requestError: CommandError | null;
  scope: TrafficScope;
  primary: PrimaryAction;
  onScopeChange: (scope: TrafficScope) => void;
  onSwapNode: () => void;
  onDismissError: () => void;
};

function useUptime(connection: ConnectionSnapshot): number {
  const connected = connection.state === "connected";
  const since = connected ? connection.since : null;
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    if (!connected || !since) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [connected, since]);

  if (!connected || !since) return 0;
  const startedAt = Date.parse(since);
  if (Number.isNaN(startedAt)) return 0;
  return Math.max(0, Math.floor((now - startedAt) / 1000));
}

function toneOf(state: ConnectionPhase): string {
  if (state === "connected") return "is-ok";
  if (state === "connecting" || state === "disconnecting") return "is-working";
  if (state === "failed") return "is-failed";
  return "is-idle";
}

function statusWordOf(state: ConnectionPhase): string {
  switch (state) {
    case "connected":
      return zh.status.connected;
    case "connecting":
      return zh.status.connecting;
    case "disconnecting":
      return zh.status.disconnecting;
    case "failed":
      return zh.status.failed;
    default:
      return zh.status.idle;
  }
}

function visibleError(
  connection: ConnectionSnapshot,
  requestError: CommandError | null,
): CommandError | null {
  if (requestError) return requestError;
  if (connection.state === "failed") {
    return (
      connection.error ?? {
        code: "INTERNAL",
        message: zh.status.failed,
        reason: "",
        hint: "",
      }
    );
  }
  // stop 失败会先报命令错误、再推一个带 error 的 idle；不要藏起来。
  if (connection.state === "idle") return connection.error;
  return null;
}

export function HeroCard({
  connection,
  statusLoading,
  switching,
  requestError,
  scope,
  primary,
  onScopeChange,
  onSwapNode,
  onDismissError,
}: Props) {
  const uptime = useUptime(connection);
  const error = visibleError(connection, requestError);
  const connected = connection.state === "connected";
  const statusWord = statusLoading
    ? zh.common.connectionLoading
    : statusWordOf(connection.state);
  const tone = toneOf(connection.state);
  const busy =
    !statusLoading &&
    (connection.state === "connecting" ||
      connection.state === "disconnecting" ||
      switching);
  // failed 态的关闭按钮清掉 requestError 后仍会露出快照 error，看起来没生效。
  const canDismissError =
    requestError !== null && connection.state !== "failed";
  const showErrorActions =
    canDismissError || connection.state === "failed";

  const note = statusLoading
    ? null
    : switching
      ? zh.android.switching
      : connection.state === "connecting"
        ? connection.substate === "requesting_permission"
          ? `${zh.status.requestingPermission} ${zh.android.permissionNote}`
          : connection.substate === "starting_service"
            ? zh.android.startingService
            : zh.hero.connectingNote
        : null;

  return (
    <section className="card hero" aria-label={zh.hero.label}>
      <div className="hero__head">
        <div className="hero__status" role="status" aria-live="polite">
          <span className={`hero__dot ${tone}`} aria-hidden="true" />
          <span className="hero__label">{statusWord}</span>
        </div>
        {connected && !statusLoading ? (
          <span className="hero__timer" aria-label={zh.hero.duration}>
            {formatUptime(uptime)}
          </span>
        ) : null}
      </div>

      {note ? <p className="hero__note">{note}</p> : null}

      <div className="segmented" role="group" aria-label={zh.android.scopeLabel}>
        <button
          type="button"
          className={`segmented__item${scope === "smart" ? " is-active" : ""}`}
          aria-pressed={scope === "smart"}
          onClick={() => onScopeChange("smart")}
        >
          {zh.android.scopeSmart}
        </button>
        <button
          type="button"
          className={`segmented__item${scope === "global" ? " is-active" : ""}`}
          aria-pressed={scope === "global"}
          onClick={() => onScopeChange("global")}
        >
          {zh.android.scopeGlobal}
        </button>
      </div>

      {error ? (
        <ErrorNote
          error={error}
          actions={
            showErrorActions ? (
              <>
                {canDismissError ? (
                  <button
                    type="button"
                    className="btn btn--ghost error-note__action"
                    onClick={onDismissError}
                  >
                    {zh.actions.close}
                  </button>
                ) : null}
                {connection.state === "failed" ? (
                  <button
                    type="button"
                    className="btn btn--ghost error-note__action"
                    onClick={onSwapNode}
                  >
                    {zh.android.swapNode}
                  </button>
                ) : null}
              </>
            ) : null
          }
        />
      ) : null}

      <button
        type="button"
        className="btn btn--primary btn--block hero__primary"
        onClick={primary.onClick}
        disabled={primary.disabled}
        aria-busy={busy}
      >
        {busy ? <span className="btn__spinner" aria-hidden="true" /> : null}
        {primary.label}
      </button>

      {connected && connection.error?.code === "switch_failed" ? (
        <p className="hero__note" role="status">
          {zh.connection.switchRecovered}
        </p>
      ) : null}
    </section>
  );
}
