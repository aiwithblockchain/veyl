import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import type { AgentBridge, MyServer, MyServerState } from "../agent/bridge";
import { toBridgeError } from "../agent/errors";
import { ServerProgress } from "./ServerProgress";
import { IconCheck, IconClose, IconCopy, IconPencil } from "./icons";
import {
  billingNoticeText,
  formatUsdCents,
  isProvisioning,
  isServerNodeReady,
  serverBillingText,
  serverTombstoneText,
  serverDetailState,
  serverTone,
} from "../myservers/labels";
import { isTombstone } from "../myservers/tombstones";
import {
  formatTrafficGib,
  formatTrafficReset,
  trafficTomorrowBytes,
} from "./traffic";
import {
  rotateFailureReason,
  rotateNodeCredentials,
  scheduleCredentialRefresh,
} from "../myservers/rotateCredentials";
import { copyText } from "../ui/clipboard";
import { useFocusTrap } from "../ui/focus";
import { t, useLanguage, useT } from "../i18n";
import type { Language, MessageKey } from "../i18n";
import { errorText as describeError, failureText } from "../i18n/errorText";

interface Props {
  bridge: AgentBridge;
  server: MyServer;
  /** 地区显示名（来自目录）；目录读不到时退回 slug。 */
  regionLabel: string;
  /** 身份不可用：只读，不提供任何改动机器的操作。 */
  readOnly?: boolean;
  /** 打开充值：就绪后扣费失败（余额不够）时给「去充值」。 */
  onTopUp?: () => void;
  /** 失败时把结构化失败交给 AI。 */
  onAiLocate?: (serverId: string) => void;
  /** 再建一台：打开 client 舞台的新建节点。 */
  onCreateAnother: () => void;
  onChanged: () => void;
  /** 更换超时后凭据刷新成功：让新端口进到 VPN 配置。 */
  onCredentialsRefreshed: () => void;
  /** 重建成功：选中 newServerId，详情继续显示安装进度。 */
  onRebuilt: (serverId: string, state: MyServerState) => void;
  /** 销毁后收起详情。 */
  onGone: () => void;
  /** 停机删除的墓碑：删掉本地节点并把这一行收起来。 */
  onForget: (serverId: string, nodeId: string) => Promise<void>;
  /** 改名成功：用返回的完整对象更新列表与详情，不二次拉取。 */
  onRenamed?: (server: MyServer) => void;
}

/** 服务端允许对 destroying 再发一次销毁；界面等这么久才放开重试入口。 */
export const DESTROY_RETRY_MS = 60_000;

/** 更换连接密码的确认弹窗：这么久没有交互就收回。 */
export const ROTATE_CONFIRM_MS = 8_000;

function errorText(error: unknown): string {
  const problem = toBridgeError(error);
  const tail = problem.retryable
    ? t("detail.error.noChangeRetry")
    : t("detail.error.noChange");
  return `${describeError(problem, t("detail.error.incomplete"))}${tail}`;
}

/** 本地日 + 时分，与账单弹层同一套 Intl 口径；按语言各缓存一份。 */
const CREATED_FORMATTERS: Record<Language, Intl.DateTimeFormat> = {
  zh: new Intl.DateTimeFormat("zh-CN", {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  }),
  en: new Intl.DateTimeFormat("en-US", {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  }),
};

function formatCreatedAt(iso: string, language: Language): string | null {
  const at = Date.parse(iso);
  return Number.isFinite(at) ? CREATED_FORMATTERS[language].format(at) : null;
}

/** 检查升级的就地反馈：一次只落一条，换服务器时收回。 */
type UpgradePhase =
  | { kind: "idle" }
  | { kind: "running" }
  | { kind: "latest"; version: string }
  | { kind: "upgraded"; version: string }
  | { kind: "failed"; messageKey: MessageKey };

/** 失败文案按后端 reason 选；不认识的码一律走兜底，不把原文抛给用户。 */
function upgradeFailureKey(error: unknown): MessageKey {
  const reason = toBridgeError(error).details?.reason;
  switch (reason) {
    case "agent_unreachable":
      return "detail.upgradeFailed.unreachable";
    case "agent_timeout":
      return "detail.upgradeFailed.timeout";
    case "agent_token_unavailable":
      // 控制面没给出门票：这不是节点的问题，别把用户引去查节点。
      return "detail.upgradeFailed.controlPlane";
    case "agent_token_rejected":
    case "agent_not_registered":
    case "agent_key_missing":
    case "not_ready":
      return "detail.upgradeFailed.unavailable";
    case "agent_busy":
      return "detail.upgradeFailed.busy";
    case "agent_tool_failed":
      return "detail.upgradeFailed.node";
    default:
      return "detail.upgradeFailed.generic";
  }
}

/** 危险操作的确认弹窗骨架：标题、正文、取消 / 确认。焦点与 Esc 交给调用方。 */
interface DangerConfirmDialogProps {
  /** 标题与正文的 id：弹窗靠它们做 aria-labelledby / aria-describedby。 */
  titleId: string;
  describedById: string;
  title: string;
  busy: boolean;
  confirmLabel: string;
  /** 在途时确认按钮上的字。 */
  busyLabel: string;
  /** 不可逆的操作（销毁、删除）按危险按钮上色。 */
  danger?: boolean;
  /** 指针与键盘活动续命：更换密码的收回倒计时用。 */
  onActivity?: () => void;
  onActivityMove?: () => void;
  dialogRef: RefObject<HTMLDivElement | null>;
  cancelRef: RefObject<HTMLButtonElement | null>;
  onCancel: () => void;
  onConfirm: () => void;
  children: ReactNode;
}

function DangerConfirmDialog({
  titleId,
  describedById,
  title,
  busy,
  confirmLabel,
  busyLabel,
  danger = false,
  onActivity,
  onActivityMove,
  dialogRef,
  cancelRef,
  onCancel,
  onConfirm,
  children,
}: DangerConfirmDialogProps) {
  const tr = useT();
  return (
    <div
      className="modal-backdrop"
      onMouseDown={() => {
        // 命令在途时遮罩也关不掉。
        if (!busy) onCancel();
      }}
    >
      <div
        ref={dialogRef}
        className="modal modal--confirm"
        role="alertdialog"
        aria-modal="true"
        aria-busy={busy || undefined}
        aria-labelledby={titleId}
        aria-describedby={describedById}
        onMouseDown={(event) => event.stopPropagation()}
        onPointerDown={onActivity}
        onPointerMove={onActivityMove}
        onKeyDown={onActivity}
      >
        <header className="modal__head">
          <h2 id={titleId} className="modal__title">
            {title}
          </h2>
          <button
            type="button"
            className="modal__close"
            disabled={busy}
            onClick={onCancel}
            aria-label={tr("common.close")}
          >
            <IconClose size={14} />
          </button>
        </header>
        {children}
        <div className="confirm__actions">
          <button
            ref={cancelRef}
            type="button"
            className="btn btn--ghost"
            disabled={busy}
            onClick={onCancel}
          >
            {tr("common.cancel")}
          </button>
          <button
            type="button"
            className={`btn ${danger ? "btn--danger-ghost" : "btn--ghost"}`}
            disabled={busy}
            aria-busy={busy || undefined}
            onClick={onConfirm}
          >
            {busy ? busyLabel : confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}

/** 服务器详情：事实 + 底部操作行（销毁在左，主按钮在右）。 */
export function MyServerDetail({
  bridge,
  server,
  regionLabel,
  readOnly = false,
  onTopUp,
  onAiLocate,
  onCreateAnother,
  onChanged,
  onCredentialsRefreshed,
  onRebuilt,
  onGone,
  onForget,
  onRenamed,
}: Props) {
  const tr = useT();
  const language = useLanguage();
  const createdAt = formatCreatedAt(server.created_at, language);
  /** 销毁确认（非墓碑分支）与墓碑「删除」各一份确认态：两条分支互斥，各自的弹窗自己管。 */
  const [destroyConfirming, setDestroyConfirming] = useState(false);
  const destroyDialogRef = useRef<HTMLDivElement>(null);
  const destroyCancelRef = useRef<HTMLButtonElement>(null);
  const [deleteConfirming, setDeleteConfirming] = useState(false);
  const deleteDialogRef = useRef<HTMLDivElement>(null);
  const deleteCancelRef = useRef<HTMLButtonElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [destroyRetryAllowed, setDestroyRetryAllowed] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const [nameDraft, setNameDraft] = useState("");
  const [renameError, setRenameError] = useState<string | null>(null);
  const [savingName, setSavingName] = useState(false);
  const nameInputRef = useRef<HTMLInputElement>(null);
  const renameButtonRef = useRef<HTMLButtonElement>(null);
  const focusRenameAfterSave = useRef(false);
  const [ipCopy, setIpCopy] = useState<"idle" | "copied" | "failed">("idle");
  const ipCopyTimer = useRef(0);
  /** 更换连接密码：就地确认 → 结果文案，不走整块错误态。 */
  const [rotatePhase, setRotatePhase] = useState<
    "idle" | "confirming" | "ok" | "stale" | "failed" | "timeout"
  >("idle");
  const rotateCancelRef = useRef<HTMLButtonElement>(null);
  const rotateDialogRef = useRef<HTMLDivElement>(null);
  const rotateButtonRef = useRef<HTMLButtonElement>(null);
  const restoreRotateFocus = useRef(false);
  const busyRef = useRef(busy);
  busyRef.current = busy;
  const rotateTimer = useRef(0);
  const lastRotateArm = useRef(0);
  const serverIdRef = useRef(server.server_id);
  serverIdRef.current = server.server_id;
  /** sing-box 升级：与更换密码同一条通道，结果只落在事实区下方。 */
  const [upgradePhase, setUpgradePhase] = useState<UpgradePhase>({ kind: "idle" });
  const upgradeButtonRef = useRef<HTMLButtonElement>(null);
  const restoreUpgradeFocus = useRef(false);

  // 换一台服务器：复位复制结果，别把上一台的话带过来。
  useEffect(() => {
    setIpCopy("idle");
    return () => window.clearTimeout(ipCopyTimer.current);
  }, [server.server_id]);

  const copyIp = async () => {
    const targetId = server.server_id;
    const copied = await copyText((server.ip ?? "").trim());
    // 复制在途时换了服务器：结果属于上一台，不能落到新面板上。
    if (targetId !== serverIdRef.current) return;
    setIpCopy(copied ? "copied" : "failed");
    window.clearTimeout(ipCopyTimer.current);
    ipCopyTimer.current = window.setTimeout(() => setIpCopy("idle"), 1500);
  };

  useLayoutEffect(() => {
    if (renaming) {
      nameInputRef.current?.focus();
      nameInputRef.current?.select();
      return;
    }
    if (focusRenameAfterSave.current) {
      focusRenameAfterSave.current = false;
      renameButtonRef.current?.focus();
    }
  }, [renaming]);

  const validateName = (raw: string): string | null => {
    if (raw.length === 0) return tr("detail.name.empty");
    const trimmed = raw.trim();
    if (trimmed.length === 0) return tr("detail.name.spaces");
    if (Array.from(trimmed).length > 24) return tr("detail.name.tooLong");
    return null;
  };

  const startRename = () => {
    setNameDraft(server.name);
    setRenameError(null);
    setRenaming(true);
  };

  const cancelRename = () => {
    setRenaming(false);
    setRenameError(null);
    focusRenameAfterSave.current = true;
  };

  const submitRename = async () => {
    if (savingName) return;
    const problem = validateName(nameDraft);
    if (problem) {
      setRenameError(problem);
      return;
    }
    const next = nameDraft.trim();
    if (next === server.name) {
      setRenaming(false);
      focusRenameAfterSave.current = true;
      return;
    }
    setSavingName(true);
    setRenameError(null);
    try {
      const updated = await bridge.myServerRename(server.server_id, next);
      onRenamed?.(updated);
      focusRenameAfterSave.current = true;
      setRenaming(false);
    } catch (err) {
      setRenameError(errorText(err));
      // 保存中不 disabled（浏览器会把焦点踢走），失败后显式把焦点送回输入框。
      nameInputRef.current?.focus();
      nameInputRef.current?.select();
    } finally {
      setSavingName(false);
    }
  };

  const rebuild = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const result = await bridge.myServerRebuild(server.server_id, true);
      onRebuilt(result.newServerId, result.state);
    } catch (err) {
      setError(errorText(err));
      setBusy(false);
    }
  };

  const destroy = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await bridge.myServerDestroy(server.server_id, true);
      onChanged();
      onGone();
    } catch (err) {
      setError(errorText(err));
      setBusy(false);
    }
  };

  const destroying = server.state === "destroying";

  /** 只有建好的机器、桥接里有这条命令时才给入口；未桥接就整颗不渲染。 */
  const canRotate =
    !readOnly &&
    (server.state === "healthy" || server.state === "active") &&
    (server.node_id ?? "").trim() !== "" &&
    typeof bridge.nodeRotateCredentials === "function";

  const submitRotate = async () => {
    if (busy) return;
    const targetId = server.server_id;
    setBusy(true);
    try {
      const result = await rotateNodeCredentials(bridge, server.server_id);
      // 请求在途时换了服务器：结果属于上一台，不能落到新面板上。
      if (serverIdRef.current !== targetId) return;
      restoreRotateFocus.current = true;
      setRotatePhase(result.refreshed ? "ok" : "stale");
      onChanged();
    } catch (error) {
      // 超时可能是节点仍在换、控制面还没同步：30 秒后主动刷一次凭据（不重试轮换）。
      // 面板切走也要调度：它修的是全局状态。
      const timedOut = rotateFailureReason(error) === "agent_timeout";
      if (timedOut) {
        scheduleCredentialRefresh(
          bridge,
          targetId,
          onCredentialsRefreshed,
          () => {
            // 第一次（30 秒）刷新无论成败都解锁，回到可重试状态，不能永久卡死。
            if (serverIdRef.current === targetId) setRotatePhase("failed");
          },
        );
      }
      if (serverIdRef.current !== targetId) return;
      restoreRotateFocus.current = true;
      setRotatePhase(timedOut ? "timeout" : "failed");
    } finally {
      // 同样要守卫：别把新面板上正在跑的操作解锁。
      if (serverIdRef.current === targetId) setBusy(false);
    }
  };

  // 入口不再可用（状态变了、桥接没了）：收回可能留着的确认态，别继续吞 Esc。
  useEffect(() => {
    if (!canRotate) setRotatePhase("idle");
  }, [canRotate]);

  /** 与更换密码同一前提：建好的机器、有控制面节点 id、Host 接了这条命令。 */
  const canUpgrade =
    !readOnly &&
    (server.state === "healthy" || server.state === "active") &&
    (server.node_id ?? "").trim() !== "" &&
    typeof bridge.nodeUpgradeSingbox === "function";

  /** 检查升级：按钮本身就是确认；进行中锁住操作，结果就地显示，不弹窗不跳页。 */
  const runUpgrade = async () => {
    const upgrade = bridge.nodeUpgradeSingbox;
    if (busy || !upgrade) return;
    const targetId = server.server_id;
    setUpgradePhase({ kind: "running" });
    setBusy(true);
    try {
      const result = await upgrade.call(bridge, server.server_id);
      // 请求在途时换了服务器：结果属于上一台，不能落到新面板上。
      if (serverIdRef.current !== targetId) return;
      // 契约里读不到已安装版本时给字符串 "unknown"（§7.35），不能当版本显示。
      const installed = result.installed.trim();
      const version =
        result.target.trim() ||
        (installed.toLowerCase() === "unknown" ? "" : installed) ||
        tr("detail.singboxUnknown");
      restoreUpgradeFocus.current = true;
      setUpgradePhase(
        result.upgraded
          ? { kind: "upgraded", version }
          : { kind: "latest", version },
      );
      // 控制面的版本列要等节点上报后才变：先就地显示 target，再回源一次。
      // 这里只借用 onRenamed 的「对象替换」（列表与详情都换成 Host 返回的完整对象），
      // 不触发任何改名副作用——入口只是回填，不要把它当成改名调用。
      if (onRenamed) {
        void bridge
          .myServerGet(server.server_id)
          .then((fresh) => {
            if (serverIdRef.current === targetId) onRenamed(fresh);
          })
          .catch(() => {
            // 回源失败不影响已经成功的升级；原地显示的 target 仍然有效。
          });
      } else {
        onChanged();
      }
    } catch (err) {
      if (serverIdRef.current !== targetId) return;
      restoreUpgradeFocus.current = true;
      setUpgradePhase({ kind: "failed", messageKey: upgradeFailureKey(err) });
    } finally {
      // 同样要守卫：别把新面板上正在跑的操作解锁。
      if (serverIdRef.current === targetId) setBusy(false);
    }
  };

  // 结果出来后把焦点送回入口（与轮换一致）；换服务器时由下面的复位收走。
  useLayoutEffect(() => {
    if (upgradePhase.kind === "running" || !restoreUpgradeFocus.current) return;
    restoreUpgradeFocus.current = false;
    upgradeButtonRef.current?.focus();
  }, [upgradePhase]);

  /** 确认态的收回倒计时：块内交互重新计时，请求在途时不收。 */
  const armRotateTimer = useCallback(() => {
    lastRotateArm.current = Date.now();
    window.clearTimeout(rotateTimer.current);
    rotateTimer.current = window.setTimeout(() => {
      if (busyRef.current) return;
      setRotatePhase("idle");
    }, ROTATE_CONFIRM_MS);
  }, []);

  /** 指针移动很密：1 秒内只续一次。 */
  const armRotateTimerThrottled = useCallback(() => {
    if (Date.now() - lastRotateArm.current < 1000) return;
    armRotateTimer();
  }, [armRotateTimer]);

  /** 更换密码的确认弹窗：入口消失（例如状态变了）就跟着收。 */
  const rotateConfirmOpen = rotatePhase === "confirming" && canRotate;

  // 确认态是弹窗：Tab 只在弹窗里循环；焦点归还仍由下面这段自己管（超时收回不动焦点）。
  useFocusTrap(rotateConfirmOpen, rotateDialogRef, false);

  // 确认态：默认聚焦「取消」，Esc 取消，8 秒无交互自动收回（弹窗内交互续时）。
  useLayoutEffect(() => {
    if (rotatePhase !== "confirming") return;
    rotateCancelRef.current?.focus();
    armRotateTimer();
    const onKeyDown = (event: KeyboardEvent) => {
      // 重命名输入框已经处理过 Esc：这里不再叠加一次。
      if (event.defaultPrevented) return;
      if (event.key !== "Escape") return;
      // 请求在途时取消按钮已禁用，键盘也不能撤掉确认块。
      if (busyRef.current) return;
      event.preventDefault();
      restoreRotateFocus.current = true;
      setRotatePhase("idle");
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.clearTimeout(rotateTimer.current);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [rotatePhase, armRotateTimer]);

  // 确认块卸载后把焦点送回入口；超时收回不动焦点（用户可能已经在别处操作）。
  useLayoutEffect(() => {
    if (rotatePhase === "confirming" || !restoreRotateFocus.current) return;
    restoreRotateFocus.current = false;
    rotateButtonRef.current?.focus();
  }, [rotatePhase]);

  /** 停机删除的墓碑：删本地节点，调用方同时把这一行收起。 */
  const forget = async () => {
    if (busy || !server.local_node_id) return;
    setBusy(true);
    try {
      await onForget(server.server_id, server.local_node_id);
    } catch (err) {
      setError(errorText(err));
      setBusy(false);
    }
  };

  useEffect(() => {
    setBusy(false);
    setDestroyConfirming(false);
    setDeleteConfirming(false);
    setError(null);
    setRenaming(false);
    setRenameError(null);
    setNameDraft("");
    setRotatePhase("idle");
    restoreUpgradeFocus.current = false;
    setUpgradePhase({ kind: "idle" });
  }, [server.server_id]);

  useEffect(() => {
    if (!destroying) {
      setDestroyRetryAllowed(false);
      return;
    }
    const timer = window.setTimeout(
      () => setDestroyRetryAllowed(true),
      DESTROY_RETRY_MS,
    );
    return () => window.clearTimeout(timer);
  }, [destroying, server.server_id]);

  const locked = readOnly || busy || (destroying && !destroyRetryAllowed);

  /**
   * 三处确认都是弹窗，可见性各按自己那颗入口按钮的条件算。
   * 墓碑行的「删除」与「销毁」的确认态分开存，两条分支互斥、不会互相点亮。
   */
  const destroyEntryVisible =
    !isTombstone(server) &&
    server.state !== "gone" &&
    !isProvisioning(server.state) &&
    (!destroying || destroyRetryAllowed);
  const destroyConfirmOpen = destroyConfirming && destroyEntryVisible;
  const deleteConfirmOpen = deleteConfirming && isTombstone(server);

  useFocusTrap(destroyConfirmOpen, destroyDialogRef);
  useFocusTrap(deleteConfirmOpen, deleteDialogRef);

  // 焦点陷阱先把焦点移入，这里再落到「取消」：不可逆的操作默认停在安全的那一侧。
  useLayoutEffect(() => {
    if (!destroyConfirmOpen) return;
    destroyCancelRef.current?.focus();
  }, [destroyConfirmOpen]);
  useLayoutEffect(() => {
    if (!deleteConfirmOpen) return;
    deleteCancelRef.current?.focus();
  }, [deleteConfirmOpen]);

  // Esc 取消；请求在途时不撤（此时取消按钮也已禁用）。
  useEffect(() => {
    if (!destroyConfirmOpen) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (event.key !== "Escape") return;
      if (busyRef.current) return;
      event.preventDefault();
      setDestroyConfirming(false);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [destroyConfirmOpen]);
  useEffect(() => {
    if (!deleteConfirmOpen) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (event.key !== "Escape") return;
      if (busyRef.current) return;
      event.preventDefault();
      setDeleteConfirming(false);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [deleteConfirmOpen]);

  // 停机删除的墓碑：只有一句说明和一个删除入口，不提供续费 / 重建 / 恢复。
  if (isTombstone(server)) {
    const tone = serverTone(server);
    return (
      <div className="myservers__detail">
        <div className="myservers__block">
          <div className="myservers__detail-head">
            <div className="myservers__detail-heading">
              <h2 className="myservers__detail-name">{server.name}</h2>
            </div>
            <span className={`myservers__state is-${tone}`}>
              <span className={`led is-${tone}`} aria-hidden />
              {serverDetailState(server)}
            </span>
          </div>

          <p className="myservers__billing is-expired" role="status">
            {server.traffic_state === "unpaid" ||
            server.failure?.code === "traffic_overage"
              ? tr("detail.trafficUnpaid")
              : serverTombstoneText()}
          </p>

          {/* 删除弹窗开着时，失败原因落在弹窗里，面板上不再重复一次。 */}
          {error && !deleteConfirmOpen ? (
            <p className="myservers__error" role="alert">
              {error}
            </p>
          ) : null}
        </div>

        <div className="myservers__footer">
          <div className="myservers__danger">
            <button
              type="button"
              className="btn btn--danger-ghost"
              disabled={locked || !server.local_node_id}
              title={
                server.local_node_id ? undefined : tr("detail.noLocalNode")
              }
              onClick={() => setDeleteConfirming(true)}
            >
              {tr("detail.delete")}
            </button>
          </div>
        </div>

        {/* 销毁不可逆：删除这台也要走弹窗，和详情页的销毁同一套。 */}
        {deleteConfirmOpen ? (
          <DangerConfirmDialog
            titleId="delete-server-title"
            describedById="delete-server-desc"
            title={tr("detail.deleteTitle")}
            busy={busy}
            danger
            confirmLabel={tr("detail.confirmDelete")}
            busyLabel={tr("detail.deleting")}
            dialogRef={deleteDialogRef}
            cancelRef={deleteCancelRef}
            onCancel={() => setDeleteConfirming(false)}
            onConfirm={() => void forget()}
          >
            <p id="delete-server-desc" className="confirm__text">
              {tr("detail.delete.body")}
            </p>
            {error ? (
              <p className="confirm__error" role="alert">
                {error}
              </p>
            ) : null}
          </DangerConfirmDialog>
        ) : null}
      </div>
    );
  }

  const primary = isProvisioning(server.state)
    ? null
    : server.state === "error"
      ? { label: tr("detail.primary.rebuild"), disabled: locked, onClick: onCreateAnother }
      : server.state === "gone"
        ? { label: tr("detail.primary.rebuy"), disabled: locked, onClick: onCreateAnother }
        : null;

  /** 没建成的机器不存在「本期有效至」：费用行只说退款结论。 */
  const failed = server.state === "error";
  // 停机中 / 已销毁：对象已不在，事实区只留地区；危险块也不再有销毁。
  const halted = destroying || server.state === "gone";
  /** 流量超支停机：状态点按琥珀，即便后端没把它标成 destroyed。 */
  const headTone =
    server.traffic_state === "unpaid" ? "warn" : serverTone(server);
  /** 已销毁（墓碑）与停机中不渲染流量行，由墓碑文案承担。 */
  const showTraffic = !failed && !halted && server.state !== "destroyed";
  /** 单台只说「这台用了多少」：额度、剩余与扣费判据都在账号级。 */
  const trafficText =
    server.traffic_state === "unpaid"
      ? tr("detail.trafficUnpaid")
      : server.traffic_limit_bytes === 0
        ? tr("detail.trafficUnknown", {
            used: formatTrafficGib(server.traffic_used_bytes),
          })
        : tr("detail.trafficUsed", {
            used: formatTrafficGib(server.traffic_used_bytes),
          });
  const trafficReset = formatTrafficReset(server.traffic_reset_at, language);
  /** 这台明天还会加多少额度；封顶（或额度为 0）时是 0，销毁说明整句不出现。 */
  const tomorrowBytes = trafficTomorrowBytes(server);
  /** 欠费 / 停用：右侧给「去充值」主按钮，销毁仍在左；停机/已销毁与失败态不掺和。 */
  const deficient =
    (server.billing_state === "past_due" || server.billing_state === "expired") &&
    // 云服务商侧已删除的机器不会再结算，充值也救不回来。
    server.provider_gone !== true &&
    !halted &&
    !failed;
  // 就绪后进度块整块抽走（ServerProgress 返回 null）：事实区会随之上移，接受这点位移。
  const ready = server.state === "healthy" || server.state === "active";
  /** 升级成功后先用返回的 target 就地显示：控制面的版本列要等节点上报才更新。 */
  const shownVersion =
    upgradePhase.kind === "latest" || upgradePhase.kind === "upgraded"
      ? upgradePhase.version
      : (server.singbox_version ?? "").trim() ||
        tr("detail.singboxUnknown");
  const chargedCents = server.charged_cents;
  const refundedCents = server.refunded_cents;
  /** 就绪后扣费时余额不够：机器没开通，这笔根本没扣。 */
  const settleFailed =
    server.state === "error" && server.failure?.code === "settle_insufficient";
  // 结算失败：主按钮是去充值，重新建一台降为次按钮，且不再给 AI 定位。
  const settleTopUp = settleFailed && onTopUp !== undefined && !readOnly;
  const failedBilling = settleFailed
    ? tr("detail.billing.noCharge")
    : chargedCents === undefined || refundedCents === undefined
      ? tr("detail.billing.unavailable")
      : refundedCents > 0
        ? tr("detail.billing.refunded", { amount: formatUsdCents(refundedCents) })
        : chargedCents === 0
          ? tr("detail.billing.noCharge")
          : tr("detail.billing.chargedPending", {
              amount: formatUsdCents(chargedCents),
            });

  return (
    <div className="myservers__detail">
      <div className="myservers__block">
        <div className="myservers__detail-head">
          <div className="myservers__detail-heading">
            {renaming ? (
              <div className="myservers__rename-box">
                <input
                  ref={nameInputRef}
                  className={`myservers__rename-input${
                    savingName ? " is-saving" : ""
                  }`}
                  aria-label={tr("detail.renameAria")}
                  aria-invalid={renameError ? true : undefined}
                  aria-describedby={renameError ? "server-name-error" : undefined}
                  value={nameDraft}
                  readOnly={savingName}
                  aria-busy={savingName || undefined}
                  onChange={(event) => {
                    setNameDraft(event.target.value);
                    if (renameError) setRenameError(null);
                  }}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      const native = event.nativeEvent as KeyboardEvent;
                      if (native.isComposing || native.keyCode === 229) return;
                      event.preventDefault();
                      void submitRename();
                    } else if (event.key === "Escape") {
                      event.preventDefault();
                      cancelRename();
                    }
                  }}
                />
                {renameError ? (
                  <p
                    id="server-name-error"
                    className="myservers__rename-error"
                    role="alert"
                  >
                    {renameError}
                  </p>
                ) : null}
              </div>
            ) : (
              <h2 className="myservers__detail-name">{server.name}</h2>
            )}
            {!renaming && !readOnly && !destroying && server.state !== "gone" ? (
              <button
                ref={renameButtonRef}
                type="button"
                className="myservers__rename"
                aria-label={tr("detail.rename", { name: server.name })}
                onClick={startRename}
              >
                <IconPencil size={14} />
              </button>
            ) : null}
          </div>
          <span className={`myservers__state is-${headTone}`}>
            <span className={`led is-${headTone}`} aria-hidden />
            {serverDetailState(server)}
          </span>
        </div>

        {isProvisioning(server.state) || ready ? (
          <ServerProgress server={server} />
        ) : null}

        {server.billing_state === "past_due" || server.billing_state === "expired" ? (
          server.provider_gone === true ? null : (
            <p
              className={`myservers__billing ${
                server.billing_state === "expired" ? "is-expired" : ""
              }`}
              role="status"
            >
              {billingNoticeText(server)}
            </p>
          )
        ) : null}

        {server.provider_gone === true && server.state !== "destroyed" ? (
          <p className="myservers__billing" role="status">
            {tr("detail.providerGone")}
          </p>
        ) : null}

        {server.failure ? (
          <div className="myservers__failure" role="alert">
            <p>
              {settleFailed
                ? tr("detail.settleFailed")
                : failureText(server.failure, t("error.failure.generic"))}
            </p>
          </div>
        ) : null}

        {/* 销毁弹窗开着时，失败原因落在弹窗里，面板上不再重复一次。 */}
        {error && !destroyConfirmOpen ? (
          <p className="myservers__error" role="alert">
            {error}
          </p>
        ) : null}
      </div>

      <div className="myservers__facts-wrap">
        <dl className="myservers__facts">
          <div>
            <dt>{tr("detail.region")}</dt>
            <dd>{regionLabel}</dd>
          </div>
          {ready && (server.ip ?? "").trim() !== "" ? (
            <div>
              <dt>IP</dt>
              <dd className="myservers__ip">
                <span className="num">{server.ip}</span>
                <button
                  type="button"
                  className="copy-btn copy-btn--icon"
                  data-state={ipCopy}
                  onClick={() => void copyIp()}
                  aria-label={tr("detail.copyIp")}
                  title={
                    ipCopy === "copied"
                      ? tr("chat.copy.copied")
                      : ipCopy === "failed"
                        ? tr("chat.copy.failed")
                        : tr("detail.copyIp")
                  }
                >
                  {ipCopy === "copied" ? (
                    <IconCheck size={14} />
                  ) : (
                    <IconCopy size={14} />
                  )}
                </button>
                <span className="sr-only" role="status">
                  {ipCopy === "copied"
                    ? tr("chat.copy.copied")
                    : ipCopy === "failed"
                      ? tr("chat.copy.failed")
                      : ""}
                </span>
              </dd>
            </div>
          ) : null}
          {ready ? (
            <div>
              <dt>sing-box</dt>
              <dd className="myservers__ip">
                <span className="num">{shownVersion}</span>
                {canUpgrade ? (
                  <button
                    ref={upgradeButtonRef}
                    type="button"
                    className="copy-btn"
                    disabled={locked || upgradePhase.kind === "running"}
                    aria-busy={
                      upgradePhase.kind === "running" || undefined
                    }
                    onClick={() => void runUpgrade()}
                  >
                    {upgradePhase.kind === "running"
                      ? tr("detail.upgradeChecking")
                      : tr("detail.upgradeCheck")}
                  </button>
                ) : null}
              </dd>
            </div>
          ) : null}
          {isServerNodeReady(server) ? (
            <div>
              <dt>{tr("detail.node")}</dt>
              <dd>{tr("detail.nodeReady")}</dd>
            </div>
          ) : null}
          {failed || (ready && server.billing_state !== "pending") ? (
            <div>
              <dt>{tr("detail.cost")}</dt>
              <dd className="num">
                {failed ? failedBilling : serverBillingText(server)}
              </dd>
            </div>
          ) : null}
          {showTraffic ? (
            <div>
              <dt>{tr("detail.traffic")}</dt>
              <dd className="myservers__traffic">
                {trafficText}
                {trafficReset ? (
                  <>
                    {" "}
                    <span className="myservers__traffic-reset">
                      {tr("detail.trafficResetAt", { date: trafficReset })}
                    </span>
                  </>
                ) : null}
              </dd>
            </div>
          ) : null}
          {createdAt ? (
            <div>
              <dt>{tr("detail.createdAt")}</dt>
              <dd className="num">{createdAt}</dd>
            </div>
          ) : null}
        </dl>
        {canUpgrade && upgradePhase.kind === "running" ? (
          <p className="myservers__hint" role="status">
            {tr("detail.upgradeRunningHint")}
          </p>
        ) : null}
        {canUpgrade && upgradePhase.kind === "latest" ? (
          <p className="myservers__hint" role="status">
            {tr("detail.upgradeLatest", { version: upgradePhase.version })}
          </p>
        ) : null}
        {canUpgrade && upgradePhase.kind === "upgraded" ? (
          <p className="myservers__hint" role="status">
            {tr("detail.upgradeDone", { version: upgradePhase.version })}
          </p>
        ) : null}
        {canUpgrade && upgradePhase.kind === "failed" ? (
          <p className="myservers__error" role="alert">
            {tr(upgradePhase.messageKey)}
          </p>
        ) : null}
      </div>

      {/* 重建端点当前不可用（rebuild_not_supported）：入口先隐藏，保留实现等后端。 */}
      {void rebuild}

      <div className="myservers__footer">
        <div className="myservers__danger">
          {/* 危险操作都要确认，三处确认都走弹窗：这里只留入口。 */}
          {/* 已销毁：对象已不存在，不给「销毁」；右侧仍可「重新购买」。 */}
          {server.state === "gone" ? null : /* 创建中：只留进度块，不给销毁入口。 */
          isProvisioning(server.state) ? null : destroying && !destroyRetryAllowed ? (
            <p className="myservers__hint" role="status">
              {tr("detail.destroying")}
            </p>
          ) : (
            <div className="myservers__actions">
              {canRotate ? (
                <button
                  ref={rotateButtonRef}
                  type="button"
                  className="btn btn--ghost"
                  disabled={locked || rotatePhase === "timeout"}
                  onClick={() => setRotatePhase("confirming")}
                >
                  {tr("detail.rotate")}
                </button>
              ) : null}
              <button
                type="button"
                className="btn btn--danger-ghost"
                disabled={locked}
                onClick={() => {
                  setDestroyConfirming(true);
                }}
              >
                {destroying ? tr("detail.retryDestroy") : tr("detail.destroy")}
              </button>
            </div>
          )}
          {canRotate && rotatePhase === "ok" ? (
            <p className="myservers__hint" role="status">
              {tr("detail.rotateDone")}
            </p>
          ) : null}
          {canRotate && rotatePhase === "stale" ? (
            <p className="myservers__hint" role="status">
              {tr("detail.rotateRefreshFailed")}
            </p>
          ) : null}
          {canRotate && rotatePhase === "timeout" ? (
            <p className="myservers__error" role="alert">
              {tr("detail.rotateTimeout")}
            </p>
          ) : null}
          {canRotate && rotatePhase === "failed" ? (
            <p className="myservers__error" role="alert">
              {tr("detail.rotateFailed")}
            </p>
          ) : null}
        </div>
        {/* 右侧动作组：次按钮挨主按钮左侧；没有主按钮时整组不出现，销毁仍靠左。 */}
        <div className="myservers__actions">
          {settleTopUp ? (
            <>
              <button
                type="button"
                className="btn btn--ghost"
                disabled={locked}
                onClick={onCreateAnother}
              >
                {tr("detail.primary.rebuild")}
              </button>
              <button
                type="button"
                className="btn btn--primary myservers__primary"
                onClick={onTopUp}
              >
                {tr("detail.topUp")}
              </button>
            </>
          ) : (
            <>
              {deficient && onTopUp && !readOnly ? (
                <button
                  type="button"
                  className="btn btn--primary myservers__primary"
                  onClick={onTopUp}
                >
                  {tr("detail.topUp")}
                </button>
              ) : null}
              {server.failure && onAiLocate ? (
                <button
                  type="button"
                  className="btn btn--ghost"
                  onClick={() => onAiLocate(server.server_id)}
                >
                  {tr("controls.aiLocate")}
                </button>
              ) : null}
              {primary ? (
                <button
                  type="button"
                  className="btn btn--primary myservers__primary"
                  disabled={primary.disabled}
                  onClick={primary.onClick}
                >
                  {primary.label}
                </button>
              ) : null}
            </>
          )}
        </div>
      </div>

      {/* 销毁不可逆：弹窗里确认，遮罩与 Esc 同样取消，请求在途时都关不掉。 */}
      {destroyConfirmOpen ? (
        <DangerConfirmDialog
          titleId="destroy-server-title"
          describedById="destroy-server-desc"
          title={tr("detail.destroyTitle")}
          busy={busy}
          danger
          confirmLabel={tr("detail.confirmDestroy")}
          busyLabel={tr("detail.destroying")}
          dialogRef={destroyDialogRef}
          cancelRef={destroyCancelRef}
          onCancel={() => setDestroyConfirming(false)}
          onConfirm={() => void destroy()}
        >
          <p id="destroy-server-desc" className="confirm__text">
            {tr("detail.destroyConfirm")}
          </p>
          {tomorrowBytes > 0 ? (
            <p className="confirm__text">
              {tr("detail.destroyTraffic", {
                amount: formatTrafficGib(tomorrowBytes),
              })}
            </p>
          ) : null}
          {error ? (
            <p className="confirm__error" role="alert">
              {error}
            </p>
          ) : null}
        </DangerConfirmDialog>
      ) : null}

      {/* 更换密码不销毁机器，但还是不可逆：同样弹窗确认；入口本身是次按钮。 */}
      {rotateConfirmOpen ? (
        <DangerConfirmDialog
          titleId="rotate-node-title"
          describedById="rotate-node-desc"
          title={tr("detail.rotate")}
          busy={busy}
          confirmLabel={tr("detail.confirmRotate")}
          busyLabel={tr("detail.rotating")}
          onActivity={armRotateTimer}
          onActivityMove={armRotateTimerThrottled}
          dialogRef={rotateDialogRef}
          cancelRef={rotateCancelRef}
          onCancel={() => {
            restoreRotateFocus.current = true;
            setRotatePhase("idle");
          }}
          onConfirm={() => void submitRotate()}
        >
          <p id="rotate-node-desc" className="confirm__text">
            {tr("detail.rotateConfirm")}
          </p>
        </DangerConfirmDialog>
      ) : null}
    </div>
  );
}
