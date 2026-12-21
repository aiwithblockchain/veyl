import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type {
  AgentBridge,
  LlmProtocol,
  LlmProviderInput,
} from "../agent/bridge";
import { isHttpUrl, isLocalEndpoint } from "../agent/bridge";
import { providerUsable } from "../config/onboarding";
import { describeKeyError, describeProviderError } from "./Settings";
import { isComposingEvent } from "../ui/ime";
import { useT } from "../i18n";
import logoUrl from "../assets/logo.png";

const PLATFORM_URL = "https://platform.deepseek.com/";
const BASE_URL_HINT_ID = "first-run-base-url-hint";
const MODEL_HINT_ID = "first-run-model-hint";
const API_KEY_HINT_ID = "first-run-provider-key-hint";
const CUSTOM_ERROR_ID = "first-run-custom-error";

type CustomErrorField = "baseUrl" | "model" | "apiKey";

interface Props {
  bridge: AgentBridge;
  /** 首启成功：App 负责打开右栏并刷新 AI 状态。 */
  onDone: () => void;
  /** 用户选择不用 AI：App 负责写跳过标记并进主界面。 */
  onSkip: () => void;
}

interface CustomForm {
  protocol: LlmProtocol;
  baseUrl: string;
  model: string;
  apiKey: string;
}

const EMPTY_CUSTOM: CustomForm = {
  protocol: "openai",
  baseUrl: "",
  model: "",
  apiKey: "",
};

function VerifyingDots() {
  const t = useT();
  return (
    <>
      <span className="sr-only">{t("onboarding.verifying")}</span>
      <span className="first-run__dots" aria-hidden="true">
        <span />
        <span />
        <span />
      </span>
    </>
  );
}

function prefersReducedMotion(): boolean {
  if (
    typeof window === "undefined" ||
    typeof window.matchMedia !== "function"
  ) {
    return true;
  }
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export function Onboarding({ bridge, onDone, onSkip }: Props) {
  const t = useT();
  const [value, setValue] = useState("");
  const [saving, setSaving] = useState<"key" | "provider" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [customOpen, setCustomOpen] = useState(false);
  const [custom, setCustom] = useState<CustomForm>(EMPTY_CUSTOM);
  const [customError, setCustomError] = useState<string | null>(null);
  const [customErrorField, setCustomErrorField] = useState<CustomErrorField | null>(null);
  const [customErrorSeq, setCustomErrorSeq] = useState(0);
  const [fading, setFading] = useState(false);
  const keyInputRef = useRef<HTMLInputElement>(null);
  const customErrorRef = useRef<HTMLParagraphElement>(null);
  const focusKeyOnReturn = useRef(false);

  useEffect(() => {
    // 读一次已保存的 Key 状态；Host 版本不支持时静默，不阻塞首屏。
    void bridge.getDeepSeekKey().catch(() => {});
  }, [bridge]);

  useLayoutEffect(() => {
    if (!customOpen && focusKeyOnReturn.current) {
      focusKeyOnReturn.current = false;
      keyInputRef.current?.focus();
    }
  }, [customOpen]);

  useLayoutEffect(() => {
    if (customErrorSeq === 0) return;
    customErrorRef.current?.focus();
  }, [customErrorSeq]);

  const showCustomError = (message: string, field: CustomErrorField | null) => {
    setCustomError(message);
    setCustomErrorField(field);
    setCustomErrorSeq((seq) => seq + 1);
  };

  const clearCustomError = () => {
    setCustomError(null);
    setCustomErrorField(null);
  };

  const saveKey = async () => {
    const key = value.trim();
    if (!key || saving) return;
    if (!key.startsWith("sk-")) {
      setError(t("onboarding.error.keyPrefix"));
      return;
    }

    setSaving("key");
    setError(null);
    try {
      await bridge.saveDeepSeekKey(key);
      setValue("");
      onDone();
    } catch (saveError) {
      setError(describeKeyError(saveError));
    } finally {
      setSaving(null);
    }
  };

  const openPlatform = async () => {
    setError(null);
    clearCustomError();
    try {
      await bridge.openExternal(PLATFORM_URL);
    } catch {
      const message = t("onboarding.error.openBrowser", { url: PLATFORM_URL });
      if (customOpen) showCustomError(message, null);
      else setError(message);
    }
  };

  const switchMode = (next: boolean) => {
    if (next === customOpen || fading) return;
    clearCustomError();
    setError(null);
    if (!next) focusKeyOnReturn.current = true;
    if (prefersReducedMotion()) {
      setCustomOpen(next);
      setFading(false);
      return;
    }
    setFading(true);
    window.setTimeout(() => {
      setCustomOpen(next);
      // 不用 requestAnimationFrame：窗口被遮挡时它会停，界面会卡在透明态。
      window.setTimeout(() => setFading(false), 20);
    }, 160);
  };

  const customReady =
    custom.baseUrl.trim() !== "" &&
    custom.model.trim() !== "" &&
    (custom.apiKey.trim() !== "" || isLocalEndpoint(custom.baseUrl));

  const buildProviderInput = ():
    | { ok: true; input: LlmProviderInput }
    | { ok: false; message: string; field: CustomErrorField } => {
    const model = custom.model.trim();
    if (!model) {
      return { ok: false, message: t("onboarding.error.modelRequired"), field: "model" };
    }

    const baseUrl = custom.baseUrl.trim();
    if (!isHttpUrl(baseUrl)) {
      return { ok: false, message: t("onboarding.error.baseUrlScheme"), field: "baseUrl" };
    }
    if (baseUrl.toLowerCase().startsWith("http://") && !isLocalEndpoint(baseUrl)) {
      return { ok: false, message: t("onboarding.error.httpLocalOnly"), field: "baseUrl" };
    }

    const apiKey = custom.apiKey.trim();
    if (!apiKey && !isLocalEndpoint(baseUrl)) {
      return { ok: false, message: t("onboarding.error.apiKeyRequired"), field: "apiKey" };
    }

    return {
      ok: true,
      input: {
        name: model,
        protocol: custom.protocol,
        baseUrl,
        model,
        apiKey,
      },
    };
  };

  const saveProvider = async () => {
    if (saving) return;
    const validation = buildProviderInput();
    if (!validation.ok) {
      showCustomError(validation.message, validation.field);
      return;
    }
    const input = validation.input;

    setSaving("provider");
    clearCustomError();
    try {
      const result = await bridge.llmProviderTest(input);
      if (!result.ok) {
        showCustomError(result.error || t("onboarding.error.providerTest"), null);
        return;
      }
      const saved = await bridge.llmProviderSave(input);
      try {
        await bridge.llmProviderActivate(saved.providerId);
      } catch {
        // activate 不一定成功；保存后还要用列表复核当前 AI。
      }

      let activeId: string | null = null;
      let savedUsable = false;
      try {
        const list = await bridge.llmProviderList();
        activeId = list.activeProviderId;
        const listed = list.providers.find(
          (provider) => provider.providerId === saved.providerId,
        );
        savedUsable = listed ? providerUsable(listed) : false;
      } catch {
        // 读不到列表就按「没能确认当前 AI」处理，停在首屏。
      }

      if (activeId !== saved.providerId || !savedUsable) {
        showCustomError(t("onboarding.error.notActivated"), null);
        return;
      }
      onDone();
    } catch (saveError) {
      showCustomError(describeProviderError(saveError), null);
    } finally {
      setSaving(null);
    }
  };

  const baseUrlInvalid = customError !== null && customErrorField === "baseUrl";
  const modelInvalid = customError !== null && customErrorField === "model";
  const apiKeyInvalid = customError !== null && customErrorField === "apiKey";

  return (
    <main className="first-run">
      <div className="first-run__shell">
        <div className="first-run__brand">
          <img src={logoUrl} alt="" width={48} height={48} />
        </div>
        <h1 className="first-run__title">{t("onboarding.title")}</h1>

        <div className={`first-run__switcher ${fading ? "is-fading" : ""}`}>
          {customOpen ? (
            <form
              className="first-run__custom"
              aria-busy={saving === "provider"}
              onSubmit={(event) => {
                event.preventDefault();
                void saveProvider();
              }}
              onKeyDown={(event) => {
                if (isComposingEvent(event)) event.preventDefault();
              }}
            >
              <button
                type="button"
                className="first-run__back"
                onClick={() => switchMode(false)}
              >
                {t("onboarding.backToKey")}
              </button>

              <div className="first-run__custom-head">
                <h2 className="first-run__custom-title">{t("onboarding.customTitle")}</h2>
                <p className="first-run__custom-sub">{t("onboarding.customSub")}</p>
              </div>

              <div className="first-run__field">
                <span className="first-run__label" id="first-run-protocol-label">
                  {t("onboarding.protocolLabel")}
                </span>
                <div
                  className="first-run__segmented"
                  role="group"
                  aria-labelledby="first-run-protocol-label"
                >
                  <button
                    type="button"
                    className={custom.protocol === "openai" ? "is-selected" : ""}
                    aria-pressed={custom.protocol === "openai"}
                    onClick={() =>
                      setCustom((form) => ({ ...form, protocol: "openai" }))
                    }
                  >
                    {t("onboarding.protocolOpenai")}
                  </button>
                  <button
                    type="button"
                    className={
                      custom.protocol === "anthropic" ? "is-selected" : ""
                    }
                    aria-pressed={custom.protocol === "anthropic"}
                    onClick={() =>
                      setCustom((form) => ({ ...form, protocol: "anthropic" }))
                    }
                  >
                    {t("onboarding.protocolAnthropic")}
                  </button>
                </div>
              </div>

              <div className="first-run__field">
                <label className="first-run__label" htmlFor="first-run-base-url">
                  {t("onboarding.baseUrlLabel")}
                </label>
                <input
                  id="first-run-base-url"
                  className="first-run__input"
                  type="text"
                  inputMode="url"
                  value={custom.baseUrl}
                  placeholder="https://api.example.com"
                  autoComplete="off"
                  spellCheck={false}
                  aria-invalid={baseUrlInvalid ? true : undefined}
                  aria-describedby={
                    baseUrlInvalid
                      ? `${CUSTOM_ERROR_ID} ${BASE_URL_HINT_ID}`
                      : BASE_URL_HINT_ID
                  }
                  onChange={(event) =>
                    setCustom((form) => ({
                      ...form,
                      baseUrl: event.target.value,
                    }))
                  }
                />
                <p id={BASE_URL_HINT_ID} className="first-run__hint">
                  {t("onboarding.baseUrlHint")}
                </p>
              </div>

              <div className="first-run__field">
                <label className="first-run__label" htmlFor="first-run-model">
                  {t("onboarding.modelLabel")}
                </label>
                <input
                  id="first-run-model"
                  className="first-run__input"
                  type="text"
                  value={custom.model}
                  placeholder={t("onboarding.modelPlaceholder")}
                  autoComplete="off"
                  spellCheck={false}
                  aria-invalid={modelInvalid ? true : undefined}
                  aria-describedby={
                    modelInvalid ? `${CUSTOM_ERROR_ID} ${MODEL_HINT_ID}` : MODEL_HINT_ID
                  }
                  onChange={(event) =>
                    setCustom((form) => ({ ...form, model: event.target.value }))
                  }
                />
                <p id={MODEL_HINT_ID} className="first-run__hint">
                  {t("onboarding.modelHint")}
                </p>
              </div>

              <div className="first-run__field">
                <label
                  className="first-run__label"
                  htmlFor="first-run-provider-key"
                >
                  {t("onboarding.apiKeyLabel")}
                </label>
                <input
                  id="first-run-provider-key"
                  className="first-run__input"
                  type="password"
                  value={custom.apiKey}
                  placeholder="sk-…"
                  autoComplete="off"
                  spellCheck={false}
                  aria-invalid={apiKeyInvalid ? true : undefined}
                  aria-describedby={
                    apiKeyInvalid
                      ? `${CUSTOM_ERROR_ID} ${API_KEY_HINT_ID}`
                      : API_KEY_HINT_ID
                  }
                  onChange={(event) =>
                    setCustom((form) => ({
                      ...form,
                      apiKey: event.target.value,
                    }))
                  }
                />
                <p id={API_KEY_HINT_ID} className="first-run__hint">
                  {t("onboarding.keyHint")}
                </p>
              </div>

              {customError ? (
                <p
                  id={CUSTOM_ERROR_ID}
                  ref={customErrorRef}
                  className="first-run__error"
                  role="alert"
                  tabIndex={-1}
                >
                  {customError}
                </p>
              ) : null}

              <button
                type="submit"
                className={`first-run__submit ${
                  saving === "provider" ? "is-verifying" : ""
                }`}
                disabled={saving !== null || !customReady}
              >
                {saving === "provider" ? (
                  <VerifyingDots />
                ) : (
                  t("onboarding.connect")
                )}
              </button>
            </form>
          ) : (
            <>
              <form
                className="first-run__form"
                aria-busy={saving === "key"}
                onSubmit={(event) => {
                  event.preventDefault();
                  void saveKey();
                }}
                onKeyDown={(event) => {
                  // 组合期间不让表单隐式提交（WebKit 会把组合态回车当提交）。
                  if (isComposingEvent(event)) event.preventDefault();
                }}
              >
                <div className="first-run__field">
                  <label
                    className="first-run__label"
                    htmlFor="first-run-deepseek-key"
                  >
                    {t("onboarding.deepseekKeyLabel")}
                  </label>
                  <input
                    id="first-run-deepseek-key"
                    ref={keyInputRef}
                    className="first-run__input"
                    type="password"
                    value={value}
                    placeholder="sk-…"
                    autoComplete="off"
                    spellCheck={false}
                    autoFocus
                    aria-invalid={error ? true : undefined}
                    aria-describedby={error ? "first-run-key-error" : undefined}
                    onChange={(event) => {
                      setValue(event.target.value);
                      if (error) setError(null);
                    }}
                  />
                </div>
                {error ? (
                  <p
                    id="first-run-key-error"
                    className="first-run__error"
                    role="alert"
                  >
                    {error}
                  </p>
                ) : null}
                <button
                  type="submit"
                  className={`first-run__submit ${
                    saving === "key" ? "is-verifying" : ""
                  }`}
                  disabled={saving !== null || value.trim().length === 0}
                >
                  {saving === "key" ? <VerifyingDots /> : t("onboarding.connect")}
                </button>
              </form>

              <div className="first-run__links">
                <button
                  type="button"
                  className="first-run__link"
                  onClick={() => void openPlatform()}
                >
                  {t("onboarding.getKey")} <span aria-hidden>↗</span>
                </button>
                <button
                  type="button"
                  className="first-run__link"
                  onClick={() => switchMode(true)}
                >
                  {t("onboarding.useOtherAi")}
                </button>
              </div>

              <div className="first-run__divider" aria-hidden />

              <p className="first-run__hint">
                {t("onboarding.aiOptionalHint")}
              </p>

              <div className="first-run__skip">
                <button type="button" onClick={onSkip}>
                  {t("onboarding.skip")}
                </button>
              </div>
            </>
          )}
        </div>
      </div>
    </main>
  );
}
