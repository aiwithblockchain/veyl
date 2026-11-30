/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentBridge, SyncIntervalMinutes } from "../agent/bridge";
import { emptyRuntimeView } from "../agent/bridge";
import { setLanguage } from "../i18n";
import { Settings } from "./Settings";

afterEach(cleanup);

function makeBridge(): AgentBridge {
  return {
    mode: "mock",
    subscribe: vi.fn(() => () => {}),
    coreInfo: vi.fn(async () => ({
      bundledVersion: "1.14.4",
      activeVersion: "1.14.4",
      activeSource: "bundled" as const,
      restartRequired: false,
    })),
    tunHelperInfo: vi.fn(async () => ({
      runningBuild: null,
      helperVersion: null,
      expectedBuild: "2026.11.1",
      stale: false,
      state: "not_running" as const,
      needsAdminRestart: false,
    })),
    llmProviderList: vi.fn(async () => ({
      providers: [],
      activeProviderId: null,
    })),
    getAppVersion: vi.fn(async () => "0.1.0"),
  } as unknown as AgentBridge;
}

interface SyncProps {
  syncInterval?: SyncIntervalMinutes;
  onSyncIntervalChange?: (minutes: SyncIntervalMinutes) => void;
  onSyncNow?: () => void;
  syncBusy?: boolean;
  syncResult?: "ok" | "error" | null;
  syncResultAt?: number | null;
  syncIntervalUnsaved?: boolean;
  lastSyncedAt?: number | null;
  syncErrorText?: string | null;
}

function settingsElement({
  syncInterval = 360 as SyncIntervalMinutes,
  onSyncIntervalChange,
  onSyncNow,
  syncBusy = false,
  syncResult = null,
  syncResultAt = null,
  syncIntervalUnsaved = false,
  lastSyncedAt = null,
  syncErrorText = null,
}: SyncProps = {}) {
  return (
    <Settings
      open
      bridge={makeBridge()}
      runtime={emptyRuntimeView()}
      defaultProfile={null}
      configId="cfg_1"
      onClose={() => {}}
      onRestartOnboarding={() => {}}
      onOpenLogs={() => {}}
      onRestoreNetwork={() => {}}
      onAskAi={() => {}}
      initialSection="network"
      syncInterval={syncInterval}
      onSyncIntervalChange={onSyncIntervalChange}
      onSyncNow={onSyncNow}
      syncBusy={syncBusy}
      syncResult={syncResult}
      syncResultAt={syncResultAt}
      syncIntervalUnsaved={syncIntervalUnsaved}
      lastSyncedAt={lastSyncedAt}
      syncErrorText={syncErrorText}
    />
  );
}

function renderSettings(props: SyncProps = {}) {
  return render(settingsElement(props));
}

/** 刷新行的状态文字：与「未保存」等左栏说明区分，只取右侧那一格。 */
function syncStatus(): string {
  const row = screen.getByText("节点刷新").closest(".settings-row");
  return row
    ? (row.querySelector(".settings-row__aside .settings-row__value")?.textContent ??
        "")
    : "";
}

describe("设置 › 节点刷新", () => {
  it("渲染行、六个间隔档位与立即刷新按钮", () => {
    renderSettings({ onSyncIntervalChange: () => {}, onSyncNow: () => {} });

    expect(screen.getByText("节点刷新")).toBeTruthy();
    const select = screen.getByLabelText("刷新间隔") as HTMLSelectElement;
    expect(select.value).toBe("360");
    expect(
      Array.from(select.options).map((option) => option.textContent),
    ).toEqual(["手动", "2 小时", "4 小时", "6 小时", "10 小时", "24 小时"]);
    expect(screen.getByRole("button", { name: "立即刷新" })).toBeTruthy();
  });

  it("切换间隔只回调新值", () => {
    const onSyncIntervalChange = vi.fn();
    renderSettings({ onSyncIntervalChange, onSyncNow: () => {} });

    fireEvent.change(screen.getByLabelText("刷新间隔"), {
      target: { value: "120" },
    });

    expect(onSyncIntervalChange).toHaveBeenCalledTimes(1);
    expect(onSyncIntervalChange).toHaveBeenCalledWith(120);
  });

  it("刷新中只按钮写「刷新中…」，值槽不显示时间", () => {
    renderSettings({
      onSyncIntervalChange: () => {},
      onSyncNow: () => {},
      syncBusy: true,
    });

    expect(syncStatus()).toBe("");
    expect(
      (screen.getByRole("button", { name: "刷新中…" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
  });

  it("刷新中不覆盖已有的成功时间", () => {
    renderSettings({
      onSyncIntervalChange: () => {},
      onSyncNow: () => {},
      syncBusy: true,
      lastSyncedAt: Date.now(),
    });

    expect(syncStatus()).toBe("刚刚刷新");
    expect(
      (screen.getByRole("button", { name: "刷新中…" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
  });

  it("点「立即刷新」触发 onSyncNow", () => {
    const onSyncNow = vi.fn();
    renderSettings({ onSyncIntervalChange: () => {}, onSyncNow });

    fireEvent.click(screen.getByRole("button", { name: "立即刷新" }));

    expect(onSyncNow).toHaveBeenCalledTimes(1);
  });

  it("未登录也不禁用：种子与公开节点不依赖登录", () => {
    const onSyncNow = vi.fn();
    renderSettings({ onSyncIntervalChange: () => {}, onSyncNow });

    const button = screen.getByRole("button", {
      name: "立即刷新",
    }) as HTMLButtonElement;
    expect(button.disabled).toBe(false);
    fireEvent.click(button);
    expect(onSyncNow).toHaveBeenCalledTimes(1);
  });

  it("刷新成功：时间推进后显示「刚刚刷新」", () => {
    const onSyncNow = vi.fn();
    const { rerender } = renderSettings({
      onSyncIntervalChange: () => {},
      onSyncNow,
    });

    fireEvent.click(screen.getByRole("button", { name: "立即刷新" }));
    rerender(
      settingsElement({ onSyncIntervalChange: () => {}, onSyncNow, syncBusy: true }),
    );
    expect(syncStatus()).toBe("");

    rerender(
      settingsElement({
        onSyncIntervalChange: () => {},
        onSyncNow,
        lastSyncedAt: Date.now(),
        syncResult: "ok",
        syncResultAt: Date.now(),
      }),
    );
    expect(syncStatus()).toBe("刚刚刷新");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("刷新失败：一行说清哪类失败，成功后清掉", () => {
    const onSyncNow = vi.fn();
    const { rerender } = renderSettings({
      onSyncIntervalChange: () => {},
      onSyncNow,
    });

    fireEvent.click(screen.getByRole("button", { name: "立即刷新" }));
    rerender(
      settingsElement({
        onSyncIntervalChange: () => {},
        onSyncNow,
        syncResult: "error",
        syncResultAt: Date.now(),
        syncErrorText: "公开节点刷新失败，稍后再试",
      }),
    );

    expect(screen.getByRole("alert").textContent).toBe(
      "公开节点刷新失败，稍后再试",
    );
    expect(syncStatus()).toBe("");

    rerender(
      settingsElement({
        onSyncIntervalChange: () => {},
        onSyncNow,
        lastSyncedAt: Date.now(),
        syncResult: "ok",
        syncResultAt: Date.now(),
      }),
    );
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("没有具体原因时退回通用失败文案", () => {
    renderSettings({
      onSyncIntervalChange: () => {},
      onSyncNow: () => {},
      syncResult: "error",
      syncResultAt: Date.now(),
    });

    expect(screen.getByRole("alert").textContent).toBe("刷新失败，稍后再试");
  });

  it("间隔写库失败时行内标「未保存」", () => {
    renderSettings({
      onSyncIntervalChange: () => {},
      onSyncNow: () => {},
      syncIntervalUnsaved: true,
    });

    expect(screen.getByText("未保存")).toBeTruthy();
  });

  it("没有失败标记时不显示「未保存」", () => {
    renderSettings({ onSyncIntervalChange: () => {}, onSyncNow: () => {} });

    expect(screen.queryByText("未保存")).toBeNull();
  });

  it("从未成功过：值槽不显示时间", () => {
    renderSettings({
      onSyncIntervalChange: () => {},
      onSyncNow: () => {},
      lastSyncedAt: null,
    });

    expect(syncStatus()).toBe("");
  });

  it("有过成功刷新时显示两位时分（跟随应用语言）", () => {
    setLanguage("zh");
    const at = new Date(2026, 10, 22, 9, 5).getTime();
    renderSettings({
      onSyncIntervalChange: () => {},
      onSyncNow: () => {},
      lastSyncedAt: at,
    });

    const expected = new Date(at).toLocaleTimeString("zh-CN", {
      hour: "2-digit",
      minute: "2-digit",
    });
    expect(screen.getByText(`最近刷新 ${expected}`)).toBeTruthy();
  });
});
