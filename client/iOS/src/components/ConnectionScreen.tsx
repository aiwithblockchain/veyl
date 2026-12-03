import { zh } from "../i18n/zh";
import { formatUptime, useUptime } from "../hooks/useUptime";
import type {
  CommandError,
  ConnectionPhase,
  ConnectionSnapshot,
  Profile,
  SpeedEntry,
} from "../types";
import { speedActionLabel } from "../utils/speed";
import type { FastestNode } from "../utils/speed";
import { ErrorNote } from "./ErrorNote";
import { ChevronDown, CloseIcon, GaugeIcon } from "./icons";

type Props = {
  profile: Profile;
  connection: ConnectionSnapshot;
  /** 当前连着的配置；与 profile 不同时 hero 要写清「当前连接：X」。 */
  connectedProfile: Profile | null;
  switching: boolean;
  primaryLabel: string;
  onPrimary: () => void;
  primaryDisabled: boolean;
  onOpenNodes: () => void;
  nodeDisabled: boolean;
  latency: SpeedEntry | null;
  canTest: boolean;
  speedRunning: boolean;
  onTest: () => void;
  fastest: FastestNode | null;
  onSwitchFastest: () => void;
  onDismissFastest: () => void;
};

function toneOf(state: ConnectionPhase): string {
  if (state === "connected") return "ok";
  if (state === "connecting" || state === "disconnecting") return "connecting";
  if (state === "failed") return "failed";
  return "never";
}

function errorOf(connection: ConnectionSnapshot): CommandError | null {
  // idle 也可能带 stop 失败的错误：不要把它藏起来。
  if (connection.state !== "failed" && connection.state !== "idle") {
    return null;
  }
  if (connection.error) return connection.error;
  if (connection.state === "failed") {
    return {
      code: "INTERNAL",
      message: zh.status.failed,
      reason: "",
      hint: "",
    };
  }
  return null;
}

export function ConnectionScreen({
  profile,
  connection,
  connectedProfile,
  switching,
  primaryLabel,
  onPrimary,
  primaryDisabled,
  onOpenNodes,
  nodeDisabled,
  latency,
  canTest,
  speedRunning,
  onTest,
  fastest,
  onSwitchFastest,
  onDismissFastest,
}: Props) {
  const uptime = useUptime(connection);
  const state = connection.state;
  const error = errorOf(connection);
  const liveNode = connection.node;

  const statusWord = switching
    ? zh.status.switching
    : zh.status[state];

  const connectingNote =
    connection.substate === "requesting_permission"
      ? `${zh.status.requestingPermission} ${zh.hero.permissionNote}`
      : connection.substate === "installing_profile"
        ? `${zh.status.installingProfile} ${zh.hero.installNote}`
        : zh.hero.connectingNote;

  return (
    <div className="home__main">
      <section className="hero" aria-label={zh.hero.label}>
        {state === "connected" && !switching ? (
          <div className="hero__live">
            <div className="hero__statusline" role="status">
              <span className="dot dot--ok" aria-hidden="true" />
              <span className="hero__label">{zh.status.connected}</span>
            </div>
            <div className="hero__timer num" aria-label={zh.hero.duration}>
              {formatUptime(uptime)}
            </div>
            <div className="hero__nodes">
              {liveNode ? (
                connectedProfile?.id === profile.id ? (
                  <button
                    type="button"
                    className="hero__node hero__node--button"
                    onClick={onOpenNodes}
                    disabled={nodeDisabled}
                    aria-label={zh.home.nodeSwitchAria(liveNode)}
                  >
                    <span className="hero__node-name">
                      <span>{liveNode}</span>
                      <ChevronDown />
                    </span>
                    <span className="hero__node-switch">
                      {zh.home.switchNode}
                    </span>
                  </button>
                ) : (
                  <p className="hero__node hero__node--text">{liveNode}</p>
                )
              ) : null}
              {fastest ? (
                <div className="hero__fastest-row">
                  <button
                    type="button"
                    className="hero__fastest"
                    disabled={speedRunning}
                    onClick={onSwitchFastest}
                  >
                    {zh.speed.fasterSwitch(fastest.node.name)}
                  </button>
                  <button
                    type="button"
                    className="btn btn--icon hero__fastest-ignore"
                    aria-label={zh.speed.ignore}
                    title={zh.speed.ignore}
                    onClick={onDismissFastest}
                  >
                    <CloseIcon />
                  </button>
                </div>
              ) : null}
            </div>
            {connectedProfile && connectedProfile.id !== profile.id ? (
              <p className="hero__other">
                {zh.hero.otherConnection(connectedProfile.name)}
              </p>
            ) : null}
            {canTest ? (
              <button
                type="button"
                className="hero__speed"
                disabled={speedRunning}
                onClick={onTest}
              >
                <GaugeIcon />
                <span>{speedActionLabel(latency)}</span>
              </button>
            ) : null}
          </div>
        ) : (
          <div className="hero__live">
            <div className="hero__statusline" role="status">
              <span
                className={`dot dot--${
                  switching ? "connecting" : toneOf(state)
                }`}
                aria-hidden="true"
              />
              <span className="hero__word">{statusWord}</span>
            </div>
            {switching ? (
              <p className="hero__note">{zh.hero.switchNote}</p>
            ) : state === "connecting" ? (
              <p className="hero__note">{connectingNote}</p>
            ) : null}
          </div>
        )}

        <button
          type="button"
          className="btn btn--primary hero__primary"
          onClick={onPrimary}
          disabled={primaryDisabled}
        >
          {primaryLabel}
        </button>
      </section>

      {error ? <ErrorNote error={error} /> : null}
    </div>
  );
}
