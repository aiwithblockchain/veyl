/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import App from "./App";
import { getAgentBridge } from "./agent";

const bridge = getAgentBridge();
const UPDATE_FLAG = "veyl.mock.update";

beforeAll(async () => {
  await bridge.saveDeepSeekKey("sk-" + "abcdefghijklmnopqrstuvwxyz0123");
});

afterAll(() => {
  localStorage.removeItem(UPDATE_FLAG);
});

afterEach(() => {
  cleanup();
  localStorage.clear();
});

/** 连一个展示得出来的连接舞台：没有配置时中间是两选一，走不到 hero。 */
function seedConfig() {
  const config = {
    config_id: "cfg_update",
    name: "免费节点",
    connect_mode: "tun",
    routing_mode: "direct",
    node_count: 1,
    listen_port: null,
    is_active: true,
    current_node_id: "n1",
    created_at: 0,
    updated_at: 0,
    last_used_at: null,
    nodes: [
      {
        node_id: "n1",
        name: "东京 01",
        server: "203.0.113.1",
        port: 8388,
        method: "aes-256-gcm",
        protocol: "shadowsocks",
        source: "seed",
        created_at: 0,
      },
    ],
    dns: { mode: "auto", local: [], remote: [] },
    tun_excludes: [],
    layout: null,
    layout_revision: null,
  };
  localStorage.setItem(
    "veyl.configs.mock.v1",
    JSON.stringify({ configs: [config], activeId: config.config_id }),
  );
}

function settingsDot(container: HTMLElement): Element | null {
  return container.querySelector(
    '.activity__foot button[aria-label="设置"] .activity__dot',
  );
}

async function renderApp(): Promise<HTMLElement> {
  const { container } = render(<App />);
  await waitFor(() => expect(container.querySelector(".app")).not.toBeNull());
  return container;
}

describe("自动升级的界面提示", () => {
  it("下载完成前完全静默：没有圆点，也没有提示条", async () => {
    seedConfig();
    const container = await renderApp();

    await waitFor(() =>
      expect(container.querySelector(".stage-hero")).not.toBeNull(),
    );
    expect(settingsDot(container)).toBeNull();
    expect(container.querySelector(".update-bar")).toBeNull();
  });

  it("就绪后：连接页出提示条，设置按钮出圆点", async () => {
    seedConfig();
    localStorage.setItem(UPDATE_FLAG, "ready");
    const container = await renderApp();

    expect(await screen.findByText("新版本 v1.2.0 已就绪")).toBeTruthy();
    expect(screen.getByText("重启会断开当前连接。")).toBeTruthy();
    await waitFor(() => expect(settingsDot(container)).not.toBeNull());
  });

  it("点「稍后」只收起提示条，圆点保留", async () => {
    seedConfig();
    localStorage.setItem(UPDATE_FLAG, "ready");
    const container = await renderApp();

    await screen.findByText("新版本 v1.2.0 已就绪");
    fireEvent.click(screen.getByRole("button", { name: "稍后" }));

    await waitFor(() =>
      expect(container.querySelector(".update-bar")).toBeNull(),
    );
    expect(settingsDot(container)).not.toBeNull();
  });

  it("启动时正在安装：首帧给一行「正在完成更新…」，不进主界面", async () => {
    seedConfig();
    localStorage.setItem(UPDATE_FLAG, "installing");
    render(<App />);

    expect(await screen.findByText("正在完成更新…")).toBeTruthy();
    expect(document.querySelector(".app")).toBeNull();
  });

  it("设置 › 高级 › 版本行：已就绪时给「重启并更新」，不做「跳过这个版本」", async () => {
    seedConfig();
    localStorage.setItem(UPDATE_FLAG, "ready");
    await renderApp();

    fireEvent.click(screen.getByRole("button", { name: "设置" }));
    const dialog = await screen.findByRole("dialog", { name: "设置" });
    fireEvent.click(within(dialog).getByRole("tab", { name: "高级" }));

    expect(await within(dialog).findByText("新版本已就绪")).toBeTruthy();
    expect(
      within(dialog).getByRole("button", { name: "重启并更新" }),
    ).toBeTruthy();
    expect(within(dialog).queryByText(/跳过/)).toBeNull();
  });
});
