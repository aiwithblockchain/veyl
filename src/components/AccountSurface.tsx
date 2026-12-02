import { useEffect, useRef, useState } from "react";
import type {
  AgentBridge,
  MyServerAccount,
  MyServerTopup,
  MyServerWallet,
  TrafficPool,
} from "../agent/bridge";
import type { WalletTrigger } from "../myservers/useMyServers";
import { toBridgeError } from "../agent/errors";
import { getLanguage, t, useT } from "../i18n";
import { formatUsdCents } from "../myservers/labels";
import { copyText } from "../ui/clipboard";
import { useFocusTrap } from "../ui/focus";
import { BillingLedgerTable } from "./BillingLedgerTable";
import {
  formatDailyBoundaryTime,
  formatTrafficGib,
  formatTrafficGibValue,
  formatTrafficPercent,
  formatTrafficReset,
  trafficMeterWidths,
  trafficPoolTomorrowBytes,
} from "./traffic";
import { MyServerTopUp } from "./MyServerTopUp";
import { IconClose } from "./icons";

const GIB = 1024 ** 3;

/** 邀请码首屏「本会话已处理」标记：按账户存 sessionStorage，跨卸载重开不重复拦。 */
function inviteStepStorageKey(accountId: string): string {
  return `veyl.referral.inviteStep.${accountId}`;
}

function readInviteStepDone(accountId: string | null | undefined): boolean {
  if (!accountId) return false;
  try {
    return window.sessionStorage.getItem(inviteStepStorageKey(accountId)) === "1";
  } catch {
    return false;
  }
}

function markInviteStepDone(accountId: string | null | undefined): void {
  if (!accountId) return;
  try {
    window.sessionStorage.setItem(inviteStepStorageKey(accountId), "1");
  } catch {
    // 无 sessionStorage 时只影响本实例的重拦，不阻塞流程。
  }
}

function clearInviteStepDone(accountId: string | null | undefined): void {
  if (!accountId) return;
  try {
    window.sessionStorage.removeItem(inviteStepStorageKey(accountId));
  } catch {
    // 同上。
  }
}

/** 脏值不往下传：一台 NaN 不能让整段上限消失。 */
function safeBytes(value: number): number {
  return Number.isFinite(value) ? Math.max(0, value) : 0;
}

/** 只把数字送进 mono（含小数）；标签、单位与括号保持正文。 */
function withMonoDigits(text: string) {
  return text
    .split(/(\d+(?:\.\d+)?)/)
    .filter(Boolean)
    .map((part, index) =>
      /^\d+(?:\.\d+)?$/.test(part) ? (
        <span key={index} className="num">
          {part}
        </span>
      ) : (
        <span key={index}>{part}</span>
      ),
    );
}

export type AccountPoint = { row: string | null; nonce: number };

interface Props {
  open: boolean;
  bridge: AgentBridge;
  account?: MyServerAccount | null;
  wallet?: MyServerWallet | null;
  walletLoading?: boolean;
  /** 已有值时的刷新在途：余额行入口写「刷新中」，旧值不动。 */
  walletRefreshing?: boolean;
  walletError?: string | null;
  /** 刷新失败但手上还有旧值：显示旧值并注明「显示的是上次的余额」。 */
  walletStale?: boolean;
  /** 打开账户时触发一次刷新（30 秒节流在 refreshWallet 里）；失败重试也走这里。 */
  onRefreshWallet?: (trigger: WalletTrigger) => void;
  /** 余额行的「刷新」：强制刷新，不受 30 秒门禁限制。 */
  onForceRefresh?: () => void;
  /** 就地充值：建单成功后收银台已在外部浏览器打开。 */
  onTopUp?: (denominationCents: number) => Promise<MyServerTopup>;
  /** 收银台已在外部浏览器打开：面板留在原地显示等待态，App 只安排回焦时补刷余额。 */
  onCheckoutOpened?: () => void;
  onLogin?: () => void;
  identityProblem?: "lost" | "device_revoked" | "account_blocked" | null;
  onReRegister?: () => Promise<boolean>;
  onSwitchAccount?: () => Promise<boolean>;
  onLogout?: () => Promise<{ ok: boolean; message?: string }>;
  onClose: () => void;
  /** 更上层弹层（AI 告警）打开时让出焦点陷阱与 Esc。 */
  trapPaused?: boolean;
  /** AI 指路：滚到对应行并高亮 2 秒。 */
  point?: AccountPoint | null;
}

export function AccountSurface({
  open,
  bridge,
  account = null,
  wallet = null,
  walletLoading = false,
  walletRefreshing = false,
  walletError = null,
  walletStale = false,
  onRefreshWallet,
  onForceRefresh,
  onTopUp,
  onCheckoutOpened,
  onLogin,
  identityProblem = null,
  onReRegister,
  onSwitchAccount,
  onLogout,
  onClose,
  trapPaused = false,
  point = null,
}: Props) {
  const tr = useT();
  const dialogRef = useRef<HTMLDivElement>(null);
  const [copy, setCopy] = useState<"idle" | "ok" | "error">("idle");
  const copyTimerRef = useRef<number | null>(null);
  const [referralCopy, setReferralCopy] = useState<"idle" | "ok" | "error">("idle");
  const referralCopyTimerRef = useRef<number | null>(null);
  /** 补绑邀请码：默认收起，结果就地一行；换账户时整组状态作废。 */
  const [bindOpen, setBindOpen] = useState(false);
  const [bindCode, setBindCode] = useState("");
  const [bindBusy, setBindBusy] = useState(false);
  const [bindResult, setBindResult] = useState<
    "idle" | "bound" | "invalid" | "not_eligible" | "tooMany" | "failed"
  >("idle");
  /** 首次充值的邀请码一步：本会话里跳过或绑过就不再出现；换账户 / 登出重置。 */
  const [inviteStepDone, setInviteStepDone] = useState(() =>
    readInviteStepDone(account?.account_id),
  );
  const bindEpochRef = useRef(0);
  const [loggingOut, setLoggingOut] = useState(false);
  const [logoutError, setLogoutError] = useState<string | null>(null);
  const [reRegistering, setReRegistering] = useState(false);
  const [switching, setSwitching] = useState(false);
  const [recoverError, setRecoverError] = useState<string | null>(null);
  const [pointedRow, setPointedRow] = useState<string | null>(null);
  const pointTimerRef = useRef<number | null>(null);
  /** 充值档位默认收起；主按钮在余额行，展开后才出现。 */
  const [topupOpen, setTopupOpen] = useState(false);
  const topupRef = useRef<HTMLDivElement>(null);
  const topupButtonRef = useRef<HTMLButtonElement>(null);
  const inviteInputRef = useRef<HTMLInputElement>(null);

  const refreshWalletRef = useRef(onRefreshWallet);
  refreshWalletRef.current = onRefreshWallet;
  // 打开弹层就刷新一次余额；未登录不发请求。
  useEffect(() => {
    if (!open || account?.logged_in !== true) return;
    refreshWalletRef.current?.("open_settings");
  }, [open, account?.logged_in]);

  /**
   * 账号池只认控制面下发的 `traffic_pool`：列表不含已销毁 / 已 dismiss 的行，
   * 对 `servers[]` 求和会少算、显示「没超」而实际已扣钱。
   */
  const [traffic, setTraffic] = useState<{
    pool: TrafficPool;
    resetAt: string;
    /** 明天账号会新增的额度；逐台增量之和，不是账号余额。 */
    tomorrowBytes: number;
    /** 计费中机器的月额度合计（上限）；计量条轨道取 max(上限 + 冻结, 已累计)。 */
    capBytes: number;
    /** 轨道总宽：在跑机器的上限 + 已销毁机器冻结下来的额度。 */
    trackBytes: number;
  } | null>(null);
  /** 「额度怎么算的」：推导数字只进折叠区，默认收起。 */
  const [helpOpen, setHelpOpen] = useState(false);
  /** 每天在扣的合计与台数：余额下面的那句「每天约 X · N 台服务器」。 */
  const [daily, setDaily] = useState<{
    cents: number;
    count: number;
  } | null>(null);
  useEffect(() => {
    if (!open || account?.logged_in !== true) {
      setTraffic(null);
      setDaily(null);
      return;
    }
    if (typeof bridge.myServerList !== "function") return;
    let cancelled = false;
    bridge
      .myServerList()
      .then((list) => {
        if (cancelled) return;
        const billable = list.servers.filter(
          (server) =>
            // 余额不足停机销毁的行 billing_state 还是 active，只有 state 变成
            // destroyed；不排除会让台数比金额多，出现「每天约 $0.00 · 1 台服务器」。
            server.state !== "destroyed" &&
            // DO 侧已失联的机器（state 仍是 active）不再扣费、额度也冻结，
            // 把它算进来会虚增上限与每日增量，见下方 capBytes / tomorrowBytes。
            !server.provider_gone &&
            (server.billing_state === "active" ||
              server.billing_state === "past_due"),
        );
        setDaily({
          cents: billable.reduce(
            (sum, server) => sum + server.daily_price_cents,
            0,
          ),
          count: billable.length,
        });
        // 后一次结果没有 pool：清掉旧值，别让上一个账号/上一次的汇总留着。
        if (!list.traffic_pool) {
          setTraffic(null);
          return;
        }
        // 重置时刻是账号级同一个 UTC 月界，取任意一台非空值即可；列表可能为空。
        const resetAt =
          list.servers.find((server) => server.traffic_reset_at !== "")
            ?.traffic_reset_at ?? "";
        // 已累计含已销毁机器冻结的额度；只按在跑机器的上限画轨道，
        // 会让浅灰「本月还长得到的」恒为 0。轨道 = 在跑上限 + 冻结部分。
        const liveReleasedBytes = billable.reduce(
          (sum, server) => sum + safeBytes(server.traffic_limit_bytes),
          0,
        );
        const capBytes = billable.reduce(
          (sum, server) => sum + safeBytes(server.transfer_gib) * GIB,
          0,
        );
        const frozenBytes = Math.max(
          0,
          list.traffic_pool.limitBytes - liveReleasedBytes,
        );
        setTraffic({
          pool: list.traffic_pool,
          resetAt,
          tomorrowBytes: trafficPoolTomorrowBytes(billable),
          capBytes,
          trackBytes: Math.max(
            capBytes + frozenBytes,
            list.traffic_pool.limitBytes,
          ),
        });
      })
      .catch(() => {
        // 旧控制面 / 读取失败：流量整行不渲染，余额下退回固定说明，不在弹层里报错。
        if (!cancelled) {
          setTraffic(null);
          setDaily(null);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [open, account?.logged_in, account?.account_id, bridge]);

  useFocusTrap(open && !trapPaused, dialogRef);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (trapPaused || event.key !== "Escape") return;
      // 充值展开时 Esc 只收面板；再按一次才关账户层。
      if (topupOpen) {
        event.preventDefault();
        setTopupOpen(false);
        topupButtonRef.current?.focus();
        return;
      }
      onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, trapPaused, onClose, topupOpen]);

  const showInviteStep =
    wallet?.referral_invite_step === true &&
    !walletStale &&
    !walletError &&
    !inviteStepDone;

  // 展开后焦点进第一个档位；首屏是邀请码步骤时进输入框。
  // 收起由 Esc 或主按钮负责送回。
  useEffect(() => {
    if (!topupOpen) return;
    if (showInviteStep) {
      inviteInputRef.current?.focus();
      return;
    }
    topupRef.current?.querySelector<HTMLButtonElement>("button")?.focus();
  }, [topupOpen, showInviteStep]);

  // 钱包清空（登出 / 从没读到）：展开区随之不渲染，按钮不再报 aria-expanded=true。
  useEffect(() => {
    if (wallet === null) setTopupOpen(false);
  }, [wallet]);

  // 换账户 / 登出：补绑表单与上一次的结果不带到下一个账户。
  useEffect(() => {
    bindEpochRef.current += 1;
    setBindOpen(false);
    setBindCode("");
    setBindResult("idle");
    setBindBusy(false);
    setInviteStepDone(readInviteStepDone(account?.account_id));
  }, [account?.account_id]);

  // AI 指路：滚到目标块并高亮 2 秒。
  useEffect(() => {
    if (!open || !point?.row) return;
    const row = point.row;
    if (row === "account.topup") setTopupOpen(true);
    const target =
      dialogRef.current?.querySelector<HTMLElement>(`[data-point="${row}"]`) ?? null;
    if (!target) return;
    target.scrollIntoView?.({ block: "center" });
    setPointedRow(row);
    if (pointTimerRef.current) window.clearTimeout(pointTimerRef.current);
    pointTimerRef.current = window.setTimeout(() => {
      pointTimerRef.current = null;
      setPointedRow(null);
    }, 2000);
  }, [open, point?.nonce, point?.row]);

  useEffect(
    () => () => {
      if (pointTimerRef.current) window.clearTimeout(pointTimerRef.current);
      if (copyTimerRef.current) window.clearTimeout(copyTimerRef.current);
      if (referralCopyTimerRef.current) window.clearTimeout(referralCopyTimerRef.current);
    },
    [],
  );

  const copyEmail = () => {
    const email = account?.email;
    if (!email) return;
    void copyText(email).then((ok) => {
      setCopy(ok ? "ok" : "error");
      if (copyTimerRef.current) window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = window.setTimeout(() => {
        copyTimerRef.current = null;
        setCopy("idle");
      }, 1500);
    });
  };

  const copyReferralCode = () => {
    const value = wallet?.referral_code;
    if (!value) return;
    void copyText(value).then((ok) => {
      setReferralCopy(ok ? "ok" : "error");
      if (referralCopyTimerRef.current) window.clearTimeout(referralCopyTimerRef.current);
      referralCopyTimerRef.current = window.setTimeout(() => {
        referralCopyTimerRef.current = null;
        setReferralCopy("idle");
      }, 2000);
    });
  };

  const submitReferralBind = async () => {
    const code = bindCode.trim();
    if (bindBusy || !code) return;
    const epoch = bindEpochRef.current;
    setBindBusy(true);
    setBindResult("idle");
    try {
      const { status } = await bridge.myServerReferralBind(code);
      if (bindEpochRef.current !== epoch) return;
      if (status === "bound") {
        setBindResult("bound");
        setBindCode("");
        setBindOpen(false);
        // 首屏步骤绑成功后直接进金额页。
        markInviteStepDone(account?.account_id);
        setInviteStepDone(true);
        // 入口由 referral_bindable 驱动：刷新后它自然消失。
        onForceRefresh?.();
        return;
      }
      if (status === "not_eligible") {
        // 这个账号已经不能绑了，入口也该消失。
        setBindResult("not_eligible");
        onForceRefresh?.();
        return;
      }
      setBindResult(status === "invalid" ? "invalid" : "failed");
    } catch (error) {
      if (bindEpochRef.current !== epoch) return;
      const problem = toBridgeError(error);
      setBindResult(
        problem.code === "RATE_LIMITED" &&
          problem.details?.reason === "bind_rate_limited"
          ? "tooMany"
          : "failed",
      );
    } finally {
      if (bindEpochRef.current === epoch) setBindBusy(false);
    }
  };

  const canBindReferral =
    !walletError && !walletStale && wallet?.referral_bindable === true;

  const bindFeedbackText = (result: Exclude<typeof bindResult, "idle">) =>
    result === "bound"
      ? tr("referral.bind.bound")
      : result === "invalid"
        ? tr("referral.bind.invalid")
        : result === "not_eligible"
          ? tr("referral.bind.notEligible")
          : result === "tooMany"
            ? tr("referral.bind.tooMany")
            : tr("referral.bind.failed");

  // 首屏步骤与金额页补绑入口共用同一套输入与提交状态；首屏用主按钮。
  const renderBindControls = (primary: boolean) => (
    <>
      <input
        ref={inviteInputRef}
        type="text"
        value={bindCode}
        maxLength={32}
        autoComplete="off"
        spellCheck={false}
        placeholder={tr("referral.bind.placeholder")}
        aria-label={tr("referral.bind.label")}
        readOnly={bindBusy}
        onChange={(event) => {
          setBindCode(event.target.value);
          setBindResult("idle");
        }}
      />
      <button
        type="button"
        className={`btn ${primary ? "btn--primary" : "btn--ghost"}`}
        disabled={bindBusy || bindCode.trim() === ""}
        aria-busy={bindBusy || undefined}
        onClick={() => void submitReferralBind()}
      >
        {tr("referral.bind.submit")}
      </button>
    </>
  );

  const bindFeedback =
    bindResult !== "idle" ? (
      <p
        className={`settings-note ${
          bindResult === "bound"
            ? "settings-feedback--ok"
            : "settings-feedback--error"
        }`}
        role={bindResult === "bound" ? "status" : "alert"}
      >
        {bindFeedbackText(bindResult)}
      </p>
    ) : null;

  // 金额页的安静入口：已绑成功只留结果行；失败仍保留入口与输入框以便改正。
  const bindEntry =
    canBindReferral && bindResult !== "bound" ? (
      <>
        <button
          type="button"
          className="settings-link"
          aria-expanded={bindOpen}
          aria-controls="account-referral-bind"
          onClick={() => setBindOpen((value) => !value)}
        >
          {tr("referral.bind.toggle")}
        </button>
        {bindOpen ? (
          <div
            id="account-referral-bind"
            className="settings-input account-surface__referral-row"
          >
            {renderBindControls(false)}
          </div>
        ) : null}
      </>
    ) : null;

  // 邀请码一步放进充值面板顶部；结果行常驻，付款后面板切到等待态也还能看到「已绑定」。
  const inviteNode =
    bindEntry || bindFeedback ? (
      <div className="account-surface__topup-invite">
        {bindEntry}
        {bindFeedback}
      </div>
    ) : null;

  // 首屏步骤：整块替换档位网格；跳过或绑成功即进入金额页。
  const inviteStepNode = showInviteStep ? (
    <div className="account-surface__topup-invite">
      <p className="settings-row__label">{tr("referral.invite.title")}</p>
      <p className="settings-note">{tr("referral.invite.hint")}</p>
      <div className="settings-input account-surface__referral-row">
        {renderBindControls(true)}
      </div>
      {bindFeedback}
      <button
        type="button"
        className="settings-link"
        disabled={bindBusy}
        onClick={() => {
          // 跳过就让上一次的失败结果作废；输入码保留，之后还能改。
          setBindResult("idle");
          markInviteStepDone(account?.account_id);
          setInviteStepDone(true);
        }}
      >
        {tr("referral.invite.skip")}
      </button>
    </div>
  ) : null;

  const blockedIdentity =
    identityProblem === "device_revoked" || identityProblem === "account_blocked";
  const recovery =
    identityProblem === "lost"
      ? {
          kind: "register" as const,
          text: t("account.identity.lost"),
          label: t("account.identity.lostLabel"),
        }
      : identityProblem === "device_revoked"
        ? {
            kind: "logout" as const,
            text: t("account.identity.revoked"),
            label: t("account.identity.revokedLabel"),
          }
        : identityProblem === "account_blocked"
          ? {
              kind: "switch" as const,
              text: t("account.identity.blocked"),
              label: t("account.identity.blockedLabel"),
            }
          : null;
  const identityBusy = loggingOut || switching || reRegistering;

  const logout = async () => {
    if (loggingOut || !onLogout) return;
    setLoggingOut(true);
    setLogoutError(null);
    const result = await onLogout();
    setLoggingOut(false);
    if (result.ok) {
      clearInviteStepDone(account?.account_id);
      onClose();
      return;
    }
    setLogoutError(result.message ?? t("account.logoutFailed"));
  };

  const recoverIdentity = async () => {
    if (!recovery || identityBusy) return;
    if (recovery.kind === "logout") {
      await logout();
      return;
    }
    const run = recovery.kind === "switch" ? onSwitchAccount : onReRegister;
    if (!run) return;
    const setBusy = recovery.kind === "switch" ? setSwitching : setReRegistering;
    setBusy(true);
    setRecoverError(null);
    const ok = await run();
    setBusy(false);
    if (!ok) setRecoverError(t("account.recoverFailed"));
  };

  if (!open) return null;

  const trafficOver =
    traffic !== null && traffic.pool.limitBytes > 0
      ? Math.max(0, traffic.pool.usedBytes - traffic.pool.limitBytes)
      : 0;
  /** 三态只看账号池；80% 用整数比较，浮点会把恰好 80% 判成 ok。 */
  const trafficState =
    traffic === null || traffic.pool.limitBytes === 0
      ? "unknown"
      : trafficOver > 0
        ? "over"
        : traffic.pool.usedBytes * 5 >= traffic.pool.limitBytes * 4
          ? "near"
          : "ok";
  const trafficReset =
    traffic && traffic.resetAt !== ""
      ? formatTrafficReset(traffic.resetAt, getLanguage())
      : null;
  /** 周期边界时刻（UTC 零点 = 本地 08:00）：重置行与折叠区的三条规则共用。 */
  const boundaryTime = formatDailyBoundaryTime(getLanguage());
  /** 一级只回答「还能用多少」：已释放 − 已用，下限 0；超额与额度未知都不给。 */
  const trafficRemaining =
    traffic !== null &&
    traffic.pool.limitBytes > 0 &&
    Number.isFinite(traffic.pool.usedBytes)
      ? Math.max(0, traffic.pool.limitBytes - traffic.pool.usedBytes)
      : null;
  const trafficUsedText =
    traffic !== null ? formatTrafficGib(traffic.pool.usedBytes) : "";
  /** 有服务器才给动态估算；读不到列表就退回固定说明。日价优先用控制面下发的。 */
  const dailyLabel =
    daily !== null && daily.count > 0
      ? [
          tr("account.daily", {
            amount: formatUsdCents(wallet?.daily_cents ?? daily.cents),
            count: daily.count,
          }),
          // null / 缺字段 = 控制面没算（没有在跑的机器或旧 Host），整段不出现。
          wallet?.remaining_days != null
            ? tr("account.remainingDays", { days: wallet.remaining_days })
            : null,
        ]
          .filter((part): part is string => part !== null)
          .join(" · ")
      : null;
  /** 三段条：深色=已用、中灰=已累计未用，其余是轨道；超额时深色铺满。 */
  const trafficMeter =
    traffic !== null
      ? trafficMeterWidths(
          traffic.pool.usedBytes,
          traffic.pool.limitBytes,
          traffic.trackBytes,
        )
      : { usedPercent: 0, accruedPercent: 0 };
  const trafficUsedWidth = `${Math.min(100, Math.max(0, trafficMeter.usedPercent)).toFixed(2)}%`;
  const trafficAccruedWidth = `${Math.min(100, Math.max(0, trafficMeter.accruedPercent)).toFixed(2)}%`;
  /** 百分比 = 已用 ÷ 已累计；已累计为 0 或值不可用时都不显示。 */
  const trafficPercentValue =
    traffic !== null && traffic.pool.limitBytes > 0
      ? formatTrafficPercent(traffic.pool.usedBytes, traffic.pool.limitBytes)
      : null;
  const trafficPercent =
    trafficPercentValue && trafficPercentValue !== "—"
      ? `${trafficPercentValue}%`
      : null;

  const pointAttrs = (row: string) => ({
    "data-point": row,
    "data-pointed": pointedRow === row ? "true" : undefined,
  });

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div
        ref={dialogRef}
        className="modal account-surface"
        role="dialog"
        aria-modal="true"
        aria-labelledby="account-surface-title"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <header className="modal__head">
          <h2 id="account-surface-title" className="modal__title">
            {tr("controls.account")}
          </h2>
          <button
            type="button"
            className="modal__close"
            onClick={onClose}
            aria-label={tr("common.close")}
          >
            <IconClose size={14} />
          </button>
        </header>

        <div className="account-surface__body">
          {recovery ? (
            <div className="account-surface__recovery">
              <p className="settings-note">{recovery.text}</p>
              {recoverError ? (
                <p className="settings-feedback settings-feedback--error" role="alert">
                  {recoverError}
                </p>
              ) : null}
              {logoutError && recovery.kind !== "register" ? (
                <p className="settings-feedback settings-feedback--error" role="alert">
                  {logoutError}{" "}
                  <button
                    type="button"
                    className="settings-link"
                    disabled={loggingOut}
                    onClick={() => void logout()}
                  >
                    {tr("account.retry")}
                  </button>
                </p>
              ) : null}
              <div className="settings-actions">
                <button
                  type="button"
                  className="btn btn--primary"
                  disabled={
                    identityBusy ||
                    !(recovery.kind === "logout"
                      ? onLogout
                      : recovery.kind === "switch"
                        ? onSwitchAccount
                        : onReRegister)
                  }
                  aria-busy={
                    (recovery.kind === "logout"
                      ? loggingOut
                      : recovery.kind === "switch"
                        ? switching
                        : reRegistering) || undefined
                  }
                  onClick={() => void recoverIdentity()}
                >
                  {recovery.kind === "logout"
                    ? loggingOut
                      ? tr("account.loggingOut")
                      : recovery.label
                    : recovery.kind === "switch"
                      ? switching
                        ? tr("account.switching")
                        : recovery.label
                      : reRegistering
                        ? tr("account.working")
                        : recovery.label}
                </button>
                {recovery.kind === "switch" ? (
                  <button
                    type="button"
                    className="btn btn--danger-ghost"
                    disabled={identityBusy || !onLogout}
                    aria-busy={loggingOut || undefined}
                    onClick={() => void logout()}
                  >
                    {loggingOut ? tr("account.loggingOut") : tr("account.logoutDevice")}
                  </button>
                ) : null}
              </div>
            </div>
          ) : null}

          {account?.logged_in ? (
            <>
              {blockedIdentity ? null : (
                <>
                  <div
                    className="account-surface__balance"
                    {...pointAttrs("account.balance")}
                  >
                    <div className="account-surface__balance-main">
                      <div className="account-surface__balance-head">
                        <span className="account-surface__label">
                          {tr("settings.account.balance")}
                        </span>
                        {walletError ? null : (
                          <button
                            type="button"
                            className="settings-link"
                            onClick={onForceRefresh}
                            disabled={!onForceRefresh || walletRefreshing}
                          >
                            {walletRefreshing
                              ? tr("settings.account.refreshing")
                              : tr("settings.account.refresh")}
                          </button>
                        )}
                      </div>
                      {walletError ? (
                        <p className="account-surface__error">
                          {tr("account.walletError")}
                          <button
                            type="button"
                            className="settings-link"
                            onClick={() => onRefreshWallet?.("retry")}
                            disabled={!onRefreshWallet}
                          >
                            {tr("account.retry")}
                          </button>
                        </p>
                      ) : (
                        <div className="account-surface__amount num">
                          {walletLoading
                            ? tr("settings.account.loading")
                            : wallet
                              ? formatUsdCents(wallet.balance_cents)
                              : "—"}
                        </div>
                      )}
                      <p className="account-surface__daily">
                        {dailyLabel ?? tr("settings.account.billingNote")}
                      </p>
                      {walletStale && wallet && !walletError ? (
                        <p className="settings-note">{tr("account.stale")}</p>
                      ) : null}
                    </div>
                    {onTopUp ? (
                      <button
                        ref={topupButtonRef}
                        type="button"
                        className={`btn ${topupOpen ? "btn--ghost" : "btn--primary"}`}
                        aria-expanded={topupOpen}
                        aria-controls={
                          wallet !== null ? "account-topup" : undefined
                        }
                        disabled={wallet === null}
                        onClick={() => setTopupOpen((value) => !value)}
                      >
                        {topupOpen
                          ? tr("account.topUp.collapse")
                          : tr("account.topUp")}
                      </button>
                    ) : null}
                  </div>

                  {/* 充值档位默认收起：首次点「充值」才展开，内容常驻以便收动画。
                      钱包还没读到时不渲染：没有档位与范围，展开只会是一块空壳。 */}
                  {onTopUp && wallet !== null ? (
                    <div
                      ref={topupRef}
                      id="account-topup"
                      className={`account-surface__reveal account-surface__topup${
                        topupOpen ? " is-open" : ""
                      }`}
                      {...pointAttrs("account.topup")}
                      inert={!topupOpen}
                      aria-hidden={!topupOpen || undefined}
                    >
                      <div className="account-surface__reveal-inner">
                        <div className="account-surface__topup-body">
                          <MyServerTopUp
                            wallet={wallet}
                            open={topupOpen}
                            invite={inviteNode}
                            inviteStep={inviteStepNode}
                            onTopUp={onTopUp}
                            onCheckoutOpened={() => onCheckoutOpened?.()}
                          />
                        </div>
                      </div>
                    </div>
                  ) : null}

                  {!walletError && !walletStale && wallet?.referral_code && !showInviteStep ? (
                    <>
                      <div className="account-surface__hair" aria-hidden="true" />
                      <div className="account-surface__referral">
                        <div className="account-surface__balance-head">
                          <span className="account-surface__label">
                            {tr("referral.own.title")}
                          </span>
                        </div>
                        <div className="account-surface__referral-row">
                          <span
                            className={`account-surface__referral-code num${
                              referralCopy === "error" ? " is-selectable" : ""
                            }`}
                          >
                            {wallet.referral_code}
                          </span>
                          <button
                            type="button"
                            className="settings-link"
                            aria-label={tr("referral.copyAria")}
                            onClick={copyReferralCode}
                          >
                            <span role="status">
                              {referralCopy === "ok"
                                ? tr("referral.copied")
                                : referralCopy === "error"
                                  ? tr("referral.copyFailed")
                                  : tr("referral.copy")}
                            </span>
                          </button>
                        </div>
                        <p className="settings-note">{tr("referral.own.hint")}</p>
                      </div>
                    </>
                  ) : null}
                </>
              )}

              {blockedIdentity ? null : traffic ? (
                <>
                  <div className="account-surface__hair" aria-hidden="true" />
                  <div
                    className="account-surface__traffic-block"
                    {...pointAttrs("account.traffic")}
                  >
                    <div className="account-surface__traffic-head">
                      <span className="account-surface__traffic-meta">
                        {tr("account.traffic.title")}
                        {trafficReset
                          ? ` · ${tr("account.traffic.reset", {
                              date: trafficReset,
                              time: boundaryTime,
                            })}`
                          : ""}
                      </span>
                      {trafficPercent ? (
                        <span
                          className={`account-surface__traffic-pct num${
                            trafficState === "ok" ? "" : " is-warn"
                          }`}
                        >
                          {trafficPercent}
                        </span>
                      ) : null}
                    </div>
                    {trafficState === "unknown" ? null : (
                      <div
                        className="account-surface__traffic-bar"
                        aria-hidden="true"
                      >
                        {traffic.pool.usedBytes > 0 ? (
                          <span
                            className={`account-surface__traffic-used${
                              trafficState === "ok" ? "" : " is-warn"
                            }`}
                            style={{ width: trafficUsedWidth }}
                          />
                        ) : null}
                        {trafficMeter.accruedPercent > 0 ? (
                          <span
                            className="account-surface__traffic-accrued"
                            style={{ width: trafficAccruedWidth }}
                          />
                        ) : null}
                      </div>
                    )}
                    <p className="account-surface__traffic-line">
                      <span className="account-surface__traffic-figures">
                        {withMonoDigits(
                          trafficState !== "over" &&
                            trafficRemaining !== null
                            ? `${tr("account.traffic.used", {
                                used: trafficUsedText,
                              })} · ${tr("account.traffic.remaining", {
                                remaining:
                                  formatTrafficGib(trafficRemaining),
                              })}`
                            : tr("account.traffic.used", {
                                used: trafficUsedText,
                              }),
                        )}
                      </span>
                      {trafficState === "unknown" ? (
                        <span className="account-surface__traffic-note">
                          {tr("account.traffic.unknown")}
                        </span>
                      ) : trafficState === "over" ? (
                        <span className="account-surface__traffic-over">
                          {tr("account.traffic.over", {
                            over: formatTrafficGib(trafficOver),
                          })}
                        </span>
                      ) : null}
                    </p>

                    {trafficState !== "over" && traffic.tomorrowBytes > 0 ? (
                      <p className="account-surface__traffic-daily">
                        {withMonoDigits(
                          tr("account.traffic.rate", {
                            time: boundaryTime,
                            amount: formatTrafficGibValue(
                              traffic.tomorrowBytes,
                            ),
                          }),
                        )}
                      </p>
                    ) : null}

                    <button
                      type="button"
                      className="account-surface__traffic-help"
                      aria-expanded={helpOpen}
                      aria-controls="account-traffic-help"
                      onClick={() => setHelpOpen((value) => !value)}
                    >
                      {tr("account.traffic.help")}
                      <span
                        className="account-surface__traffic-help-mark"
                        aria-hidden="true"
                      >
                        {helpOpen ? "▾" : "▸"}
                      </span>
                    </button>
                    <div
                      id="account-traffic-help"
                      className={`account-surface__reveal account-surface__traffic-help-reveal${
                        helpOpen ? " is-open" : ""
                      }`}
                      inert={!helpOpen}
                      aria-hidden={!helpOpen || undefined}
                    >
                      <div className="account-surface__reveal-inner">
                        <ul className="account-surface__traffic-help-list">
                          <li>
                            {traffic.tomorrowBytes > 0
                              ? tr("account.traffic.help.daily", {
                                  time: boundaryTime,
                                  amount: formatTrafficGibValue(
                                    traffic.tomorrowBytes,
                                  ),
                                })
                              : (daily?.count ?? 0) > 0
                                ? tr("account.traffic.help.dailyDone")
                                : tr("account.traffic.help.dailyQuiet", {
                                    time: boundaryTime,
                                  })}
                          </li>
                          <li>
                            {traffic.trackBytes > 0
                              ? tr("account.traffic.help.frozen", {
                                  cap: formatTrafficGibValue(
                                    traffic.trackBytes,
                                  ),
                                })
                              : tr("account.traffic.help.frozenNoCap")}
                          </li>
                          <li>
                            {tr("account.traffic.help.reset", {
                              time: boundaryTime,
                            })}
                          </li>
                        </ul>
                      </div>
                    </div>
                  </div>
                </>
              ) : null}

              {blockedIdentity ? null : (
                <>
                  <div className="account-surface__hair" aria-hidden="true" />
                  <div
                    className="account-surface__bills-block"
                    {...pointAttrs("account.bills")}
                  >
                    <BillingLedgerTable bridge={bridge} language={getLanguage()} />
                  </div>
                </>
              )}
            </>
          ) : (
            <div className="account-surface__signed-out" {...pointAttrs("account.login")}>
              <div>
                <div className="account-surface__label">
                  {tr("settings.account.signedOut")}
                </div>
                <p className="settings-note">{tr("settings.account.signedOutNote")}</p>
              </div>
              <button
                type="button"
                className="btn btn--primary"
                onClick={onLogin}
                disabled={!onLogin}
              >
                {tr("serversPage.login")}
              </button>
            </div>
          )}
        </div>

        {/* 邮箱与退出登录同在最底：不随正文滚走，也不画线。 */}
        {account?.logged_in ? (
          <footer className="account-surface__footer">
            {logoutError && !blockedIdentity ? (
              <p className="account-surface__footer-error" role="alert">
                {logoutError}{" "}
                <button
                  type="button"
                  className="settings-link"
                  disabled={loggingOut}
                  onClick={() => void logout()}
                >
                  {tr("account.retry")}
                </button>
              </p>
            ) : null}
            <div className="account-surface__footer-row">
              <div
                className="account-surface__who"
                {...pointAttrs("account.login")}
              >
                <span
                  className="account-surface__email"
                  title={account.email ?? undefined}
                >
                  {account.email ?? tr("settings.account.signedIn")}
                </span>
                {account.email ? (
                  <>
                    <span
                      className="account-surface__who-sep"
                      aria-hidden="true"
                    >
                      ·
                    </span>
                    <button
                      type="button"
                      className="account-surface__copy"
                      onClick={copyEmail}
                    >
                      {copy === "ok"
                        ? tr("chat.copy.copied")
                        : copy === "error"
                          ? tr("chat.copy.failed")
                          : tr("detail.copy")}
                    </button>
                  </>
                ) : null}
              </div>
              {blockedIdentity ? null : (
                <button
                  type="button"
                  className="account-surface__logout"
                  disabled={loggingOut || !onLogout}
                  aria-busy={loggingOut || undefined}
                  onClick={() => void logout()}
                >
                  {loggingOut ? tr("account.loggingOut") : tr("account.logout")}
                </button>
              )}
            </div>
          </footer>
        ) : null}
      </div>
    </div>
  );
}
