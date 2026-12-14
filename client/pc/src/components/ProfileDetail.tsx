import { useEffect, useRef, useState } from "react";

import type {
  ConnectMode,
  ConnectionSnapshot,
  NodeDelay,
  ProfileDetail as Detail,
  TrafficScope,
} from "../api";

type Props = {
  detail: Detail;
  busy: boolean;
  connection: ConnectionSnapshot | null;
  onConnect: () => void;
  onDisconnect: () => void;
  onSwitchNode: (tag: string) => void;
  onSetScope: (scope: TrafficScope) => void;
  onSetMode: (mode: ConnectMode) => void | Promise<boolean>;
  /** `silent` 为真时失败不弹错误条（自动测速用）。 */
  onTestNodes: (silent?: boolean) => Promise<NodeDelay[]>;
  /** 本次会话里已经自动测过的配置：进入详情页只自动跑一次。 */
  autoTested: { current: Set<string> };
  /** 授权引导弹层打开时，失败条让位给弹层：同一段话不出现两遍。 */
  guideOpen?: boolean;
};

const MODE_OPTIONS = [
  { value: "tun", label: "Tun 模式" },
  { value: "system_proxy", label: "Proxy 模式" },
] as const;

const SCOPE_OPTIONS = [
  { value: "smart", label: "智能" },
  { value: "global", label: "全局" },
] as const;

/** 10×10 展开箭头；展开时换成 ⌃，不做旋转动画（照主客户端）。 */
function Chevron({ open }: { open: boolean }) {
  return (
    <span className="chip__arrow" aria-hidden="true">
      <svg
        viewBox="0 0 10 10"
        width="10"
        height="10"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.4"
        strokeLinecap="round"
        strokeLinejoin="round"
      >
        <path d={open ? "M2.5 6.5 5 4l2.5 2.5" : "M2.5 3.5 5 6l2.5-2.5"} />
      </svg>
    </span>
  );
}

/** 测速入口的转速表（与主客户端同一套图形）。 */
function ProbeIcon() {
  return (
    <svg
      className="nodes__probe-icon"
      viewBox="-86 89 769 480"
      width="18"
      height="12"
      aria-hidden="true"
      focusable="false"
    >
      <g fill="currentColor">
        <path d="M-59.7,529.3c-14.6,0-27.3-12.7-27.3-27.3s12.7-27.3,27.3-27.3H-5.1c14.6,0,27.3,12.7,27.3,27.3s-12.7,27.3-27.3,27.3h-54.6ZM599.3,529.3c-14.6,0-27.3-12.7-27.3-27.3s12.7-27.3,27.3-27.3h54.6c14.6,0,27.3,12.7,27.3,27.3s-12.7,27.3-27.3,27.3h-54.6ZM31.3,247.1c-10.9-10.9-10.9-27.3,0-38.2,10.9-10.9,27.3-10.9,38.2,0l27.3,27.3c10.9,10.9,10.9,27.3,0,38.2-10.9,10.9-27.3,10.9-38.2,0l-27.3-27.3ZM524.7,208.9c10.9-10.9,27.3-10.9,38.2,0,10.9,10.9,10.9,27.3,0,38.2l-27.3,27.3c-10.9,10.9-27.3,10.9-38.2,0-10.9-10.9-10.9-27.3,0-38.2l27.3-27.3ZM269.8,147c0-14.6,12.7-27.3,27.3-27.3s27.3,12.7,27.3,27.3v54.6c0,14.6-12.7,27.3-27.3,27.3s-27.3-12.7-27.3-27.3v-54.6Z" />
        <path d="M-28.9,505.5c-1.1-10.8-1.6-21.7-1.6-32.6,0-182,145.6-329.5,327.7-329.5s329.5,147.5,329.5,329.5-.5,21.8-1.6,32.6h54.7c1-11.4,1.5-22.9,1.5-34.5-1.8-211.2-172.9-380.5-384.1-380.5S2.2,181.5-56.1,325.4c-24.4,58.4-33.5,120.1-28.4,180.1H-28.9Z" />
      </g>
      <path
        className="nodes__probe-needle"
        d="M318.1,427l-187.7-52.7c-10.1-2.8-20.9,1.4-26.3,10.3h0c-5.5,8.9-4.4,20.4,2.7,28.2l131.9,143.6c35.5,38.6,98,32.6,125.5-12.1h0c27.4-44.7,4.5-103.2-46-117.4Z"
      />
    </svg>
  );
}

/** 延迟读数：未测 / 测不通是文字，成功才是 mono 数字。 */
function delayText(delay: NodeDelay | undefined): { text: string; tone: string } {
  if (!delay || (delay.delay_ms == null && !delay.error)) {
    return { text: "未测", tone: " is-muted" };
  }
  if (delay.error) {
    return { text: "测不通", tone: " is-muted is-bad" };
  }
  return { text: `${delay.delay_ms} ms`, tone: "" };
}

function formatUptime(seconds: number): string {
  const pad = (value: number) => String(value).padStart(2, "0");
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  const rest = seconds % 60;
  return hours > 0
    ? `${hours}:${pad(minutes)}:${pad(rest)}`
    : `${pad(minutes)}:${pad(rest)}`;
}

/** 速率：字节/秒 → B/s / KB/s / MB/s。没有数据时给一条横线。 */
/**
 * 窗口是否真的在用户眼前。
 *
 * 登录自启时窗口是隐藏的，webview 虽然还在跑，但在没人看的时候起一次测速内核
 * 没有意义（还会占端口、跑网络）。等窗口露面再测。
 */
function usePageVisible(): boolean {
  const [visible, setVisible] = useState(
    () => document.visibilityState !== "hidden",
  );
  useEffect(() => {
    const onChange = () => setVisible(document.visibilityState !== "hidden");
    document.addEventListener("visibilitychange", onChange);
    return () => document.removeEventListener("visibilitychange", onChange);
  }, []);
  return visible;
}

function useUptime(snapshot: ConnectionSnapshot | null): number {
  const base = snapshot?.state === "connected" ? (snapshot.uptime_seconds ?? 0) : 0;
  const startedAt = useRef(Date.now());
  const [now, setNow] = useState(Date.now());

  useEffect(() => {
    startedAt.current = Date.now();
    setNow(Date.now());
    if (snapshot?.state !== "connected") return;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [snapshot?.state, snapshot?.uptime_seconds]);

  if (snapshot?.state !== "connected") return 0;
  return base + Math.floor((now - startedAt.current) / 1000);
}

export function ProfileDetail({
  detail,
  busy,
  connection,
  onConnect,
  onDisconnect,
  onSwitchNode,
  onSetScope,
  onSetMode,
  onTestNodes,
  autoTested,
  guideOpen = false,
}: Props) {
  const { profile, nodes, scope_supported } = detail;
  const [delays, setDelays] = useState<Record<string, NodeDelay>>({});
  const [testing, setTesting] = useState(false);
  const anyFailed = Object.values(delays).some((item) => item.error);

  const state = connection?.state ?? "idle";
  const connected = state === "connected";
  const connecting = state === "connecting";
  const disconnecting = state === "disconnecting";
  const uptime = useUptime(connection);
  const pageVisible = usePageVisible();
  // 换配置后，上一次的测速结果不再成立，清掉；断开连接不清——测速结果是缓存，
  // 断开后仍显示上次的读数，与主客户端一致。
  useEffect(() => {
    setDelays({});
  }, [profile.id]);

  const testAll = async (silent: boolean) => {
    setTesting(true);
    try {
      const results = await onTestNodes(silent);
      setDelays(Object.fromEntries(results.map((item) => [item.tag, item])));
    } catch {
      // 错误由 App 的错误条统一展示；自动测速的失败不打扰用户。
    } finally {
      setTesting(false);
    }
  };

  // 进入详情页自动测一次，与主客户端一致：每个配置在本次会话里只自动测一次。
  // 未连接时后端会用临时内核（probe）测，不需要先连接。
  useEffect(() => {
    if (!pageVisible) return;
    if (nodes.length === 0) return;
    if (busy || connecting || disconnecting || testing) return;
    if (autoTested.current.has(profile.id)) return;
    autoTested.current.add(profile.id);
    void testAll(true);
    // testAll 每次渲染都是新函数：靠 autoTested 守卫保证只跑一次。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pageVisible, profile.id, nodes.length, busy, connecting, disconnecting, testing]);
  // 快照里的 selected_node 只属于「当前连接/操作的那套配置」：连接的可能是
  // 另一套配置，这时用详情页带的记住节点兜底，避免高亮串配置。连接事件
  // 也可能晚于详情到达，selected_node 兜住重启后的第一次打开。
  const liveConfigId =
    connection && "config_id" in connection ? connection.config_id : null;
  const liveSelection =
    liveConfigId === null || liveConfigId === profile.id
      ? connection?.selected_node ?? null
      : null;
  const connectedNode =
    connection && connection.state === "connected" && connection.config_id === profile.id
      ? connection.node
      : null;
  const currentNode = liveSelection ?? detail.selected_node ?? connectedNode;

  const [openLayer, setOpenLayer] = useState<"mode" | "scope" | null>(null);
  // 切换接管方式的就地确认：切到 Tun 会接管全部软件，已连接时切换会短暂断开。
  const [pendingMode, setPendingMode] = useState<ConnectMode | null>(null);
  // 切换成功后的轻提示，文案与主客户端一致；1.5 秒后自己消失。
  const [modeNotice, setModeNotice] = useState<string | null>(null);
  const noticeTimer = useRef<number | null>(null);
  const quickRef = useRef<HTMLDivElement>(null);
  const confirmRef = useRef<HTMLDivElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const modeChipRef = useRef<HTMLButtonElement>(null);
  const scopeChipRef = useRef<HTMLButtonElement>(null);
  const confirming = pendingMode !== null;
  const controlsDisabled = busy || connecting || disconnecting || confirming;
  const modeLabel =
    MODE_OPTIONS.find((option) => option.value === profile.connect_mode)?.label ??
    profile.connect_mode;
  const scopeLabel =
    SCOPE_OPTIONS.find((option) => option.value === profile.traffic_scope)?.label ??
    profile.traffic_scope;

  // 点卡片外或按 Esc 收起选择层；Esc 把焦点还给对应的 chip。
  useEffect(() => {
    if (!openLayer) return;
    const onPointerDown = (event: MouseEvent) => {
      if (!quickRef.current?.contains(event.target as Node)) setOpenLayer(null);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      const chip =
        openLayer === "scope" ? scopeChipRef.current : modeChipRef.current;
      setOpenLayer(null);
      chip?.focus();
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [openLayer]);

  // 确认条：焦点先落在「取消」；Esc 或点条外都取消，取消不改模式。
  useEffect(() => {
    if (!pendingMode) return;
    cancelRef.current?.focus();
    const onPointerDown = (event: MouseEvent) => {
      const bar = confirmRef.current;
      if (bar && !bar.contains(event.target as Node)) setPendingMode(null);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      setPendingMode(null);
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [pendingMode]);

  useEffect(
    () => () => {
      if (noticeTimer.current !== null) window.clearTimeout(noticeTimer.current);
    },
    [],
  );

  /** 切换成功后的轻提示，文案与主客户端相同（`已切到 <模式>`）。 */
  const announceMode = (target: ConnectMode) => {
    if (noticeTimer.current !== null) window.clearTimeout(noticeTimer.current);
    const label =
      MODE_OPTIONS.find((option) => option.value === target)?.label ?? target;
    setModeNotice(`已切到 ${label}`);
    noticeTimer.current = window.setTimeout(() => setModeNotice(null), 1500);
  };

  /** 交给后端切模式；成功给一条轻提示，失败由 App 的错误条承担。 */
  const runModeSwitch = (target: ConnectMode) => {
    void (async () => {
      const ok = await onSetMode(target);
      if (ok) announceMode(target);
    })();
  };

  const selectOption = (layer: "mode" | "scope", value: string) => {
    setOpenLayer(null);
    (layer === "scope" ? scopeChipRef : modeChipRef).current?.focus();
    if (layer === "mode" && value !== profile.connect_mode) {
      const target = value as ConnectMode;
      // 切到 Tun 模式接管全部软件；已连接时切换会先断开再连。两者都先就地确认，
      // 未连接时切回 Proxy 不动当前连接，直接切。
      if (target === "tun" || connected) {
        setPendingMode(target);
        return;
      }
      runModeSwitch(target);
    }
    if (layer === "scope" && value !== profile.traffic_scope) {
      onSetScope(value as TrafficScope);
    }
  };

  const statusWord =
    state === "connected"
      ? "已连接"
      : state === "connecting"
        ? "连接中…"
        : state === "disconnecting"
          ? "断开中…"
          : state === "failed"
            ? "连接失败"
            : "未连接";

  const dotTone = connected
    ? "ok"
    : state === "failed"
      ? "failed"
      : state === "connecting"
        ? "connecting"
        : "never";

  const primary =
    connected
      ? { label: "断开 VPN", run: onDisconnect, disabled: busy || disconnecting }
      : connecting || disconnecting
        ? { label: connecting ? "连接中…" : "断开中…", run: () => {}, disabled: true }
        : {
            label: state === "failed" ? "重新连接" : "连接",
            run: onConnect,
            disabled: busy || profile.node_count === 0,
          };

  return (
    <section aria-label="配置详情">
      <div className="hero">
        <div className="hero__band">
          {connected ? (
            <>
              <span className="hero__label">
                <span className={`dot dot--${dotTone}`} aria-hidden />
                {statusWord}
              </span>
              {currentNode ? (
                <span className="hero__node">{currentNode}</span>
              ) : null}
              <span className="hero__timer num">{formatUptime(uptime)}</span>
            </>
          ) : (
            <span className="hero__word">
              <span className={`dot dot--${dotTone}`} aria-hidden />
              {statusWord}
            </span>
          )}
        </div>

        <button
          type="button"
          className="btn btn--primary"
          onClick={primary.run}
          disabled={primary.disabled}
        >
          {primary.label}
        </button>

        <div className="hero__quick" ref={quickRef}>
          <div className="hero__quick-row">
            <button
              ref={modeChipRef}
              type="button"
              className={`chip${openLayer === "mode" ? " is-open" : ""}`}
              aria-haspopup="listbox"
              aria-expanded={openLayer === "mode"}
              aria-label={`接管方式：${modeLabel}`}
              disabled={controlsDisabled}
              onClick={() => setOpenLayer(openLayer === "mode" ? null : "mode")}
            >
              {modeLabel}
              <Chevron open={openLayer === "mode"} />
            </button>

            {scope_supported ? (
              <button
                ref={scopeChipRef}
                type="button"
                className={`chip${openLayer === "scope" ? " is-open" : ""}`}
                aria-haspopup="listbox"
                aria-expanded={openLayer === "scope"}
                aria-label={`流量范围：${scopeLabel}`}
                disabled={controlsDisabled}
                onClick={() =>
                  setOpenLayer(openLayer === "scope" ? null : "scope")
                }
              >
                {scopeLabel}
                <Chevron open={openLayer === "scope"} />
              </button>
            ) : (
              <span className="hero__hint">这套配置没有可切换的分流规则</span>
            )}
          </div>

          {openLayer ? (
            <div
              className="chip-menu"
              role="listbox"
              aria-label={openLayer === "mode" ? "接管方式" : "流量范围"}
              onKeyDown={(event) => {
                if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
                event.preventDefault();
                const options = Array.from(
                  event.currentTarget.querySelectorAll<HTMLButtonElement>(
                    ".chip-menu__option",
                  ),
                );
                const index = options.indexOf(
                  document.activeElement as HTMLButtonElement,
                );
                const step = event.key === "ArrowDown" ? 1 : -1;
                const next = (index + step + options.length) % options.length;
                options[next]?.focus();
              }}
            >
              {(openLayer === "mode" ? MODE_OPTIONS : SCOPE_OPTIONS).map(
                (option) => {
                  const current =
                    openLayer === "mode"
                      ? profile.connect_mode
                      : profile.traffic_scope;
                  return (
                    <button
                      key={option.value}
                      type="button"
                      role="option"
                      aria-selected={option.value === current}
                      className="chip-menu__option"
                      onClick={() => selectOption(openLayer, option.value)}
                    >
                      {option.label}
                      {option.value === current ? (
                        <span className="chip-menu__check" aria-hidden>
                          ✓
                        </span>
                      ) : null}
                    </button>
                  );
                },
              )}
            </div>
          ) : null}

          {pendingMode ? (
            <div className="chip-confirm" ref={confirmRef}>
              <p className="chip-confirm__text">
                {pendingMode === "tun"
                  ? connected
                    ? "切到 Tun 模式？接管全部软件，会短暂断开当前连接。"
                    : "切到 Tun 模式？接管全部软件；首次使用需要系统授权。"
                  : "切回 Proxy 模式？会短暂断开当前连接。"}
              </p>
              <div className="chip-confirm__actions">
                <button
                  ref={cancelRef}
                  type="button"
                  className="chip-confirm__cancel"
                  onClick={() => setPendingMode(null)}
                >
                  取消
                </button>
                <button
                  type="button"
                  className="chip-confirm__go"
                  onClick={() => {
                    const target = pendingMode;
                    setPendingMode(null);
                    if (target) runModeSwitch(target);
                  }}
                >
                  继续
                </button>
              </div>
            </div>
          ) : null}

          {modeNotice ? (
            <p className="chip-notice" role="status">
              {modeNotice}
            </p>
          ) : null}
        </div>
      </div>

      {!guideOpen && state === "failed" && connection?.state === "failed" ? (
        <div className="notice notice--error" role="alert">
          <p>{connection.message}</p>
          {connection.reason ? <p>{connection.reason}</p> : null}
          {connection.hint ? <p>{connection.hint}</p> : null}
        </div>
      ) : null}

      {profile.sync_error ? (
        <div className="notice notice--error">
          <p>订阅没能更新</p>
          {/* 链接失效时刷新没有用，那句原因里已经带了该做的动作。 */}
          <p>
            {profile.sync_error}
            {profile.sync_state === "unauthorized"
              ? null
              : "，点左栏那行的刷新再试一次。"}
          </p>
        </div>
      ) : null}

      {profile.kernel_check === "unavailable" && profile.node_count > 0 ? (
        <p className="notice">
          这台机器上还没有随包内核，本次没有做内核校验；结构校验已通过。
        </p>
      ) : null}

      {profile.node_count === 0 ? (
        <p className="notice">
          这套配置里没有可用节点。回主客户端确认账户下还有服务器，然后刷新。
        </p>
      ) : (
        <div className="nodes">
          <section className="nodes__card" aria-label="节点">
            <header className="nodes__head">
              <div className="nodes__titlerow">
                <h2 className="nodes__title">节点</h2>
                <p className="nodes__sub">
                  {nodes.length} 个节点{connected ? " · 点一行即可切换" : ""}
                </p>
                <div className="nodes__actions">
                  <button
                    type="button"
                    className={`nodes__probe${
                      testing || anyFailed ? " is-text" : ""
                    }`}
                    onClick={() => void testAll(false)}
                    disabled={busy || connecting || disconnecting || testing}
                    aria-label="测速"
                    title="测速"
                  >
                    {testing ? (
                      "测速中…"
                    ) : anyFailed ? (
                      "再试一次"
                    ) : (
                      <ProbeIcon />
                    )}
                  </button>
                </div>
              </div>
            </header>
            <ul className="nodes__list">
              {nodes.map((node) => {
                const current = currentNode === node.tag;
                const delay = delays[node.tag];
                const { text, tone } = delayText(delay);
                return (
                  <li key={node.tag}>
                    <button
                      type="button"
                      className="nodes__row"
                      aria-current={current}
                      onClick={() => onSwitchNode(node.tag)}
                      disabled={busy || connecting || disconnecting}
                    >
                      <span className="nodes__name">{node.tag}</span>
                      <span
                        className={`nodes__ms num${tone}`}
                        title={delay?.error ?? undefined}
                      >
                        {text}
                      </span>
                    </button>
                  </li>
                );
              })}
            </ul>
          </section>
        </div>
      )}
    </section>
  );
}
