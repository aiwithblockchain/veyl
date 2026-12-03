import { zh } from "../i18n/zh";
import { formatUptime, useUptime } from "../hooks/useUptime";
import type {
  CommandError,
  ConnectionPhase,
  ConnectionSnapshot,
  Profile,
} from "../types";
import { ErrorNote } from "./ErrorNote";
import { ChevronDown } from "./icons";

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
}: Props) {
  const uptime = useUptime(connection);
  const state = connection.state;
  const error = errorOf(connection);
  const liveNode = connection.node;

  const statusWord = switching
    ? zh.status.switching
    : state === "connecting" && connection.substate === "requesting_permission"
      ? zh.status.requestingPermission
      : state === "connecting" && connection.substate === "installing_profile"
        ? zh.status.installingProfile
        : zh.status[state];

  return (
    <div className="home__main">
      <section className="hero" aria-label={zh.hero.label}>
        {state === "connected" && !switching ? (
          <div className="hero__live">
            <div className="hero__statusline" role="status">
              <span className="dot dot--ok" aria-hidden="true" />
              <span className="hero__label">{zh.status.connected}</span>
            </div>
            {liveNode ? (
              connectedProfile?.id === profile.id ? (
                <button
                  type="button"
                  className="hero__node hero__node--button"
                  onClick={onOpenNodes}
                  disabled={nodeDisabled}
                  aria-label={`${zh.home.nodeCaption}：${liveNode}`}
                >
                  <span>{liveNode}</span>
                  <ChevronDown />
                </button>
              ) : (
                <p className="hero__node">{liveNode}</p>
              )
            ) : null}
            {connectedProfile && connectedProfile.id !== profile.id ? (
              <p className="hero__other">
                {zh.hero.otherConnection(connectedProfile.name)}
              </p>
            ) : null}
            <div className="hero__timer num" aria-label={zh.hero.duration}>
              {formatUptime(uptime)}
            </div>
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
            ) : state === "connecting" &&
              connection.substate === "requesting_permission" ? (
              <p className="hero__note">{zh.hero.permissionNote}</p>
            ) : state === "connecting" &&
              connection.substate === "installing_profile" ? (
              <p className="hero__note">{zh.hero.installNote}</p>
            ) : state === "connecting" ? (
              <p className="hero__note">{zh.hero.connectingNote}</p>
            ) : state === "idle" ? (
              error ? null : (
                <p className="hero__note">
                  {profile.node_count === 0
                    ? zh.nodes.empty
                    : zh.hero.offlineNote}
                </p>
              )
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

      {error ? (
        <>
          <ErrorNote error={error} />
          {connection.state === "failed" ? (
            <p className="failed__note">{zh.failed.retryNote}</p>
          ) : null}
        </>
      ) : null}
    </div>
  );
}
