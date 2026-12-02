import { useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import type { MyServerTopup, MyServerWallet } from "../agent/bridge";
import { toBridgeError } from "../agent/errors";
import { errorText } from "../i18n/errorText";
import { formatUsdCents } from "../myservers/labels";
import { copyText } from "../ui/clipboard";
import { t, useT } from "../i18n";

interface Props {
  wallet: MyServerWallet | null;
  onTopUp: (
    denominationCents: number,
    referralCode?: string,
  ) => Promise<MyServerTopup>;
  /** 收银台已在外部浏览器打开：App 安排回焦时补刷余额；面板留在原地显示等待态。 */
  onCheckoutOpened: () => void;
  /** 外层充值区是否展开：收起后再展开回到「选择」态。 */
  open?: boolean;
  /** 可选的额外一步（邀请码），渲染在档位之前；状态与提交都由调用方管。 */
  invite?: ReactNode;
  /** 邀请码第一步：非空时整块替换「选择金额」档位区；何时显示由调用方管。 */
  inviteStep?: ReactNode;
  /** 充值面板里的邀请码可选字段；只有显式传 true 才显示（缺省隐藏）。 */
  inviteAvailable?: boolean;
}

/** 已在收银台打开、等余额变大的一单。 */
interface Checkout {
  cents: number;
  /** 打开收银台那一刻的余额；之后余额变大即视为到账。 */
  baselineCents: number | null;
}

function topupError(error: unknown): string {
  const problem = toBridgeError(error);
  const reason = typeof problem.details?.reason === "string" ? problem.details.reason : "";
  if (reason === "invalid_denomination") {
    return t("topup.invalidDenomination");
  }
  if (reason === "checkout_unavailable") {
    return t("topup.checkoutUnavailable");
  }
  if (reason === "auth_required" || reason === "token_invalid") {
    return t("topup.authRequired");
  }
  if (reason === "channel_not_allowed") {
    return t("topup.channelNotAllowed");
  }
  if (reason === "topup_rate_limited") {
    return t("topup.rateLimited");
  }
  if (problem.code === "TIMEOUT" || problem.code === "NETWORK") {
    return t("topup.network");
  }
  return errorText(error, t("topup.failed"));
}

/** 快捷档是整美元：显示 $6 而不是 $6.00；非整额才退回两位小数。 */
function wholeDollar(cents: number): string {
  return cents % 100 === 0 ? `$${cents / 100}` : formatUsdCents(cents);
}

/** 充值面板：选择 → 提交中 → 等待付款 → 已到账；失败回原地给原因与重试。 */
export function MyServerTopUp({
  wallet,
  onTopUp,
  onCheckoutOpened,
  open = true,
  invite,
  inviteStep,
  inviteAvailable,
}: Props) {
  const tr = useT();
  const [busyCents, setBusyCents] = useState<number | null>(null);
  const [customOpen, setCustomOpen] = useState(false);
  const [custom, setCustom] = useState("");
  /** 失焦或点过提交后才报格式错：输入过程中不打断。 */
  const [touched, setTouched] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [checkout, setCheckout] = useState<Checkout | null>(null);
  /** 等待态「改金额」：等网格重新出现再把焦点放进去，别掉到 body。 */
  const [returnToGrid, setReturnToGrid] = useState(false);
  const [failure, setFailure] = useState<{
    message: string;
    url: string | null;
    cents: number;
  } | null>(null);
  const [copied, setCopied] = useState(false);
  /** 邀请码可选字段：码只在内存里，收起面板即丢。 */
  const [referralOpen, setReferralOpen] = useState(false);
  const [referralCode, setReferralCode] = useState("");
  const [referralInvalid, setReferralInvalid] = useState(false);
  const busyRef = useRef(false);
  const openRef = useRef(open);
  const customInputRef = useRef<HTMLInputElement>(null);
  const gridRef = useRef<HTMLDivElement>(null);
  const waitingRef = useRef<HTMLDivElement>(null);
  const paidRef = useRef<HTMLParagraphElement>(null);

  const balanceCents =
    typeof wallet?.balance_cents === "number" ? wallet.balance_cents : null;
  const paid =
    checkout !== null &&
    checkout.baselineCents !== null &&
    balanceCents !== null &&
    balanceCents > checkout.baselineCents;
  const waiting = checkout !== null && !paid;

  useEffect(() => {
    if (customOpen) customInputRef.current?.focus();
  }, [customOpen]);

  useEffect(() => {
    openRef.current = open;
  }, [open]);

  useEffect(() => {
    if (waiting) waitingRef.current?.focus();
  }, [waiting]);

  useEffect(() => {
    if (paid) paidRef.current?.focus();
  }, [paid]);

  useEffect(() => {
    if (returnToGrid && checkout === null) {
      gridRef.current?.focus();
      setReturnToGrid(false);
    }
  }, [returnToGrid, checkout]);

  // 收起（或重新展开）都回到「选择」：已到账确认不跨次保留。
  useEffect(() => {
    setCheckout(null);
    setNotice(null);
    setFailure(null);
    setCustomOpen(false);
    setCustom("");
    setTouched(false);
    setReferralOpen(false);
    setReferralCode("");
    setReferralInvalid(false);
  }, [open]);

  const start = async (cents: number, referralCodeArg?: string) => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusyCents(cents);
    setNotice(null);
    setFailure(null);
    setReferralInvalid(false);
    try {
      const code = referralCodeArg?.trim() ?? "";
      const result = code ? await onTopUp(cents, code) : await onTopUp(cents);
      // 收起后到达的响应整体丢弃：别把等待态写回已收起的面板。
      if (!openRef.current) return;
      if (result.checkout_url) {
        // 面板不关：换成就地等待，余额由 App 在窗口回焦时补刷。
        setCheckout({
          cents: result.denomination_cents,
          baselineCents: wallet?.balance_cents ?? null,
        });
        onCheckoutOpened();
        return;
      }
      // 直接到账：离开等待态回到选择（原有 notice 路径）。
      setCheckout(null);
      setNotice(
        tr("topup.charged", {
          amount: formatUsdCents(result.denomination_cents),
        }),
      );
    } catch (err) {
      if (!openRef.current) return;
      const problem = toBridgeError(err);
      const details = problem.details;
      if (
        problem.code === "INVALID_ARGUMENT" &&
        details?.reason === "referral_code_invalid"
      ) {
        // 码错不关面板、不清输入：去掉码就能直接再点一次。
        setCheckout(null);
        setReferralOpen(true);
        setReferralInvalid(true);
        return;
      }
      const raw = details?.checkout_url;
      const url = typeof raw === "string" && raw.startsWith("https://") ? raw : null;
      // 重开失败也回选择态，网格留着可重选，焦点落回网格。
      setCheckout(null);
      setReturnToGrid(true);
      setFailure({
        message: topupError(err),
        url,
        cents,
      });
    } finally {
      busyRef.current = false;
      setBusyCents(null);
    }
  };

  const busy = busyCents !== null;
  const denominations = wallet?.denominations_cents ?? [];
  const minCents = wallet?.min_topup_cents ?? 600;
  const maxCents = wallet?.max_topup_cents ?? 50000;
  const customDollars = /^\d+$/.test(custom) ? Number(custom) : Number.NaN;
  const customCents = Number.isSafeInteger(customDollars)
    ? customDollars * 100
    : Number.NaN;
  const customValid =
    Number.isSafeInteger(customCents) && customCents >= minCents && customCents <= maxCents;
  const showInvalid = touched && custom.trim() !== "" && !customValid;
  const customSubmitLabel = customValid
    ? tr("topup.custom.submit", { amount: wholeDollar(customCents) })
    : tr("topup.submit");

  return (
    <div className="myservers-topup">
      {inviteStep ? null : invite}
      {checkout && paid ? (
        <p
          ref={paidRef}
          className="myservers-topup__paid"
          role="status"
          tabIndex={-1}
        >
          <span className="myservers-topup__dot" aria-hidden="true" />
          {tr("topup.paid", {
            amount: wholeDollar(checkout.cents),
            balance: formatUsdCents(balanceCents ?? 0),
          })}
        </p>
      ) : checkout ? (
        <div
          ref={waitingRef}
          className="myservers-topup__wait"
          role="status"
          tabIndex={-1}
        >
          <div className="myservers-topup__wait-head">
            <span className="myservers-topup__wait-title">
              {tr("topup.waiting.title")}
            </span>
            <span className="myservers-topup__wait-amt num">
              {wholeDollar(checkout.cents)}
            </span>
          </div>
          <p className="myservers-topup__wait-note">
            {tr("topup.waiting.note")}
          </p>
          <div className="myservers-topup__wait-actions">
            <button
              type="button"
              className="btn btn--ghost myservers-topup__reopen"
              aria-disabled={busy || undefined}
              aria-busy={busy || undefined}
              onClick={() => {
                if (!busy) void start(checkout.cents);
              }}
            >
              {tr("topup.reopenCheckout")}
            </button>
            <button
              type="button"
              className="myservers-topup__change"
              disabled={busy}
              onClick={() => {
                setCheckout(null);
                setReturnToGrid(true);
              }}
            >
              {tr("topup.waiting.changeAmount")}
            </button>
          </div>
        </div>
      ) : inviteStep ? (
        inviteStep
      ) : (
        <>
          <div ref={gridRef} className="myservers-topup__grid" tabIndex={-1}>
            {denominations.map((cents) => (
              <button
                key={cents}
                type="button"
                className="myservers-topup__denom num"
                disabled={busy}
                aria-busy={busyCents === cents || undefined}
                onClick={() => void start(cents, referralCode)}
              >
                {wholeDollar(cents)}
              </button>
            ))}
            <button
              type="button"
              className={`myservers-topup__denom${customOpen ? " is-open" : ""}`}
              aria-expanded={customOpen}
              aria-controls={customOpen ? "myservers-topup-custom" : undefined}
              disabled={busy || wallet === null}
              onClick={() => setCustomOpen((value) => !value)}
            >
              {tr("topup.other")}
            </button>
          </div>

          {/* 「其他」才展开输入框；收起时整块不占位。 */}
          {customOpen ? (
            <div className="myservers-topup__custom" id="myservers-topup-custom">
              <label className="sr-only" htmlFor="myservers-topup-custom-input">
                {tr("topup.custom.label")}
              </label>
              <div className="myservers-topup__custom-row">
                <input
                  id="myservers-topup-custom-input"
                  ref={customInputRef}
                  className="myservers-topup__input num"
                  type="text"
                  inputMode="numeric"
                  autoComplete="off"
                  placeholder={tr("topup.custom.placeholder")}
                  value={custom}
                  disabled={busy}
                  aria-invalid={showInvalid || undefined}
                  aria-describedby="myservers-topup-custom-hint"
                  onChange={(event) => {
                    setCustom(event.target.value);
                    setTouched(false);
                  }}
                  onBlur={() => setTouched(true)}
                />
                <button
                  type="button"
                  className="btn btn--primary myservers-topup__submit"
                  disabled={busy || wallet === null || custom.trim() === ""}
                  aria-busy={busyCents === customCents || undefined}
                  onClick={() => {
                    setTouched(true);
                    if (customValid) void start(customCents, referralCode);
                  }}
                >
                  {customSubmitLabel}
                </button>
              </div>
            </div>
          ) : null}

          {/* 邀请码可选字段：默认收起，码只随本次提交带走。 */}
          {inviteAvailable === true ? (
            <>
              <button
                type="button"
                className="settings-link"
                aria-expanded={referralOpen}
                aria-controls={
                  referralOpen ? "myservers-topup-referral" : undefined
                }
                onClick={() => setReferralOpen((value) => !value)}
              >
                {tr("referral.code.toggle")}
              </button>
              {referralOpen ? (
                <div
                  id="myservers-topup-referral"
                  className="myservers-topup__custom"
                >
                  <div className="settings-input">
                    <input
                      type="text"
                      value={referralCode}
                      maxLength={32}
                      autoComplete="off"
                      spellCheck={false}
                      placeholder={tr("referral.code.placeholder")}
                      aria-label={tr("referral.code.label")}
                      readOnly={busy}
                      onChange={(event) => {
                        setReferralCode(event.target.value);
                        setReferralInvalid(false);
                      }}
                    />
                  </div>
                  <p className="settings-note">{tr("referral.code.hint")}</p>
                  {referralInvalid ? (
                    <p
                      className="settings-note settings-feedback--error"
                      role="alert"
                    >
                      {tr("referral.code.invalid")}
                    </p>
                  ) : null}
                </div>
              ) : null}
            </>
          ) : null}

          <p
            id="myservers-topup-custom-hint"
            className={showInvalid ? "myservers__error" : "myservers-topup__hint"}
            role={showInvalid ? "alert" : undefined}
          >
            {showInvalid
              ? tr("topup.custom.invalid", {
                  min: wholeDollar(minCents),
                  max: wholeDollar(maxCents),
                })
              : tr("topup.custom.hint", {
                  min: wholeDollar(minCents),
                  max: wholeDollar(maxCents),
                })}
          </p>

          {wallet && denominations.length === 0 ? (
            <p className="myservers-topup__hint">{tr("topup.none")}</p>
          ) : null}

          {failure ? (
            <>
              <p className="myservers__error" role="alert">
                {failure.message}
              </p>
              {failure.url ? (
                <>
                  <code className="myservers-topup__link">{failure.url}</code>
                  <div className="myservers__login-actions">
                    <button
                      type="button"
                      className="btn btn--ghost"
                      onClick={() => void start(failure.cents)}
                    >
                      {tr("topup.reopenCheckout")}
                    </button>
                    <button
                      type="button"
                      className="btn btn--ghost"
                      onClick={() => {
                        void copyText(failure.url ?? "").then((ok) => {
                          setCopied(ok);
                          window.setTimeout(() => setCopied(false), 1500);
                        });
                      }}
                    >
                      {copied ? tr("chat.copy.copied") : tr("topup.copyLink")}
                    </button>
                  </div>
                </>
              ) : (
                <div className="myservers__login-actions">
                  <button
                    type="button"
                    className="btn btn--ghost"
                    onClick={() => void start(failure.cents)}
                  >
                    {tr("topup.retry")}
                  </button>
                </div>
              )}
            </>
          ) : null}

          {notice ? (
            <p className="myservers__hint" role="status">
              {notice}
            </p>
          ) : null}
        </>
      )}
    </div>
  );
}
