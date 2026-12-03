/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ToolCall } from "../state/chatStore";
import { ToolCallCard } from "./ToolCallCard";

afterEach(cleanup);

function call(overrides: Partial<ToolCall> = {}): ToolCall {
  return {
    id: "call_1",
    tool: "VpnConnect",
    action: "连接 seed-jp-01",
    permissionLevel: "execute",
    source: "agent",
    state: "ok",
    nextActions: [],
    startedAt: 1000,
    ...overrides,
  };
}

function renderCard(overrides: Partial<ToolCall> = {}) {
  const onNextAction = vi.fn();
  render(<ToolCallCard call={call(overrides)} onNextAction={onNextAction} />);
  return { onNextAction };
}

describe("ToolCallCard：默认一行", () => {
  it("只显示用户文案，不显示工具名、action 与 JSON", () => {
    renderCard({
      display: { facts: [], changed: "none" },
      result: "已连接到 东京 01，出口 IP 203.0.113.7。",
      argsPreview: { node_id: "seed-jp-01" },
    });

    expect(screen.getByText("已连接")).toBeTruthy();
    expect(screen.queryByText("VpnConnect")).toBeNull();
    expect(screen.queryByText("连接 seed-jp-01")).toBeNull();
    expect(screen.queryByText(/seed-jp-01/)).toBeNull();
  });

  it("后端没有 display 时用静态完成文案", () => {
    renderCard({ tool: "RuntimeStatus", state: "ok" });
    expect(screen.getByText("已查看连接状态")).toBeTruthy();
  });

  it("进行中只显示当前一句", () => {
    renderCard({ tool: "RuntimeStatus", state: "running" });
    expect(screen.getByText("正在检查连接状态")).toBeTruthy();
    expect(screen.queryByText(/完成|失败/)).toBeNull();
  });

  it("未映射工具进行中、完成、失败都有用户兜底", () => {
    const { unmount } = render(
      <ToolCallCard call={call({ tool: "FooBar", state: "running" })} onNextAction={vi.fn()} />,
    );
    expect(screen.getByText("正在处理…")).toBeTruthy();
    unmount();

    const done = render(
      <ToolCallCard call={call({ tool: "FooBar", state: "ok" })} onNextAction={vi.fn()} />,
    );
    expect(screen.getByText("已完成", { selector: ".tool-line__text" })).toBeTruthy();
    expect(screen.queryByText("FooBar")).toBeNull();
    done.unmount();

    render(<ToolCallCard call={call({ tool: "FooBar", state: "error" })} onNextAction={vi.fn()} />);
    expect(screen.getByText("没成功")).toBeTruthy();
    expect(screen.queryByText("FooBar")).toBeNull();
  });

  it("用时不足 3 秒不显示，≥3 秒显示一位小数", () => {
    const short = render(
      <ToolCallCard call={call({ durationMs: 2999 })} onNextAction={vi.fn()} />,
    );
    expect(screen.queryByText(/用时/)).toBeNull();
    short.unmount();

    render(<ToolCallCard call={call({ durationMs: 3200 })} onNextAction={vi.fn()} />);
    expect(screen.getByText("用时 3.2 秒")).toBeTruthy();
  });
});

describe("ToolCallCard：展开详情", () => {
  it("按配置、节点、出口、延迟、用时排序，来源仅 UI 发起时显示", () => {
    renderCard({
      source: "ui",
      durationMs: 800,
      display: {
        facts: [
          { label: "配置", value: "公司" },
          { label: "节点", value: "东京 01" },
          { label: "出口", value: "203.0.113.7" },
          { label: "延迟", value: "42 毫秒" },
        ],
        changed: null,
      },
    });

    fireEvent.click(screen.getByRole("button", { name: /已连接/ }));

    expect(screen.getByText("公司")).toBeTruthy();
    expect(screen.getByText("东京 01")).toBeTruthy();
    expect(screen.getByText("203.0.113.7")).toBeTruthy();
    expect(screen.getByText("42 毫秒")).toBeTruthy();
    expect(screen.getByText("800 毫秒")).toBeTruthy();
    expect(screen.getByText("从设置页发起")).toBeTruthy();
  });

  it("对话发起时不显示来源", () => {
    renderCard({ source: "agent", display: { facts: [], changed: null } });
    fireEvent.click(screen.getByRole("button", { name: /已连接/ }));
    expect(screen.queryByText("从设置页发起")).toBeNull();
  });

  it("技术细节隐藏原始工具名与参数，点开后才出现", () => {
    renderCard({
      display: { facts: [], changed: null },
      argsPreview: { node_name: "东京 01" },
      result: "已连接到 东京 01。",
      errorCode: null,
    });

    fireEvent.click(screen.getByRole("button", { name: /已连接/ }));
    expect(screen.queryByText("VpnConnect")).toBeNull();
    expect(screen.queryByText(/node_name/)).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "技术细节" }));
    expect(screen.getByText("VpnConnect")).toBeTruthy();
    expect(screen.getByText(/"node_name"/)).toBeTruthy();
    expect(screen.getByText("已连接到 东京 01。")).toBeTruthy();
  });

  it("有技术数据时才出现技术细节按钮", () => {
    renderCard({
      durationMs: 800,
      result: undefined,
      argsPreview: undefined,
      errorCode: null,
      display: { facts: [], changed: null },
    });
    fireEvent.click(screen.getByRole("button", { name: /已连接/ }));
    expect(screen.queryByRole("button", { name: "技术细节" })).toBeNull();
  });

  it("next_actions 只在展开后出现，点击交给调用方", () => {
    const { onNextAction } = renderCard({
      state: "error",
      display: { facts: [], changed: "none" },
      nextActions: [{ label: "查看当前配置", tool: "ConfigDetail", args: {} }],
    });

    expect(screen.queryByRole("button", { name: "查看当前配置" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /没能连上/ }));
    const action = screen.getByRole("button", { name: "查看当前配置" });
    fireEvent.click(action);
    expect(onNextAction).toHaveBeenCalledWith(
      expect.objectContaining({ label: "查看当前配置" }),
    );
  });
});

describe("ToolCallCard：失败", () => {
  it("展开固定三行，错误码只在技术细节里", () => {
    renderCard({
      state: "error",
      errorCode: "NODE_UNREACHABLE",
      result: "节点 东京 01 连接超时。",
      display: { facts: [], changed: "none" },
      nextActions: [{ label: "查看当前配置", tool: "ConfigDetail", args: {} }],
    });

    expect(screen.getAllByText("没能连上").length).toBeGreaterThan(0);
    fireEvent.click(screen.getByRole("button", { name: /没能连上/ }));

    expect(screen.getByText("发生了什么")).toBeTruthy();
    expect(screen.getByText("有没有改动")).toBeTruthy();
    expect(screen.getByText("现在能做什么")).toBeTruthy();
    expect(screen.getByText("没有改动任何设置")).toBeTruthy();
    expect(screen.getByText("查看当前配置", { selector: "dd" })).toBeTruthy();
    expect(screen.queryByText("NODE_UNREACHABLE")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "技术细节" }));
    expect(screen.getByText("NODE_UNREACHABLE")).toBeTruthy();
  });

  it("changed 为 restored 时说明已恢复原样", () => {
    renderCard({
      tool: "NetRepair",
      state: "error",
      display: { facts: [], changed: "restored" },
    });
    fireEvent.click(screen.getByRole("button", { name: /没能恢复网络/ }));
    expect(screen.getByText("已经恢复原样")).toBeTruthy();
  });

  it("只读工具没有 changed 时固定没有改动", () => {
    renderCard({
      tool: "RuntimeStatus",
      state: "error",
      display: { facts: [], changed: null },
    });
    fireEvent.click(screen.getByRole("button", { name: /读不到连接状态/ }));
    expect(screen.getByText("没有改动任何设置")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "复制诊断信息" })).toBeNull();
  });

  it("改动不确定时只说明诊断日志里有记录，不塞复制按钮", () => {
    renderCard({
      state: "error",
      errorCode: "INTERNAL",
      result: "写入失败",
      argsPreview: { config_name: "公司" },
      display: { facts: [], changed: null },
    });

    fireEvent.click(screen.getByRole("button", { name: /没能连上/ }));
    expect(screen.getByText("不确定，诊断日志里有记录")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "复制诊断信息" })).toBeNull();
  });
});

describe("ToolCallCard：display.actions", () => {
  const reportCall = () =>
    call({
      tool: "IssueReport",
      display: {
        facts: [],
        changed: "none",
        actions: [
          { kind: "reveal_report_dir", reportId: "rpt-1" },
          { kind: "compose_report_mail", reportId: "rpt-1" },
        ],
      },
    });

  it("两个按钮在折叠态就露出，点击直接交给调用方", async () => {
    const onDisplayAction = vi.fn(async () => ({}));
    const { container } = render(
      <ToolCallCard
        call={reportCall()}
        onNextAction={vi.fn()}
        onDisplayAction={onDisplayAction}
      />,
    );

    const reveal = screen.getByRole("button", { name: "在文件夹中显示" });
    expect(reveal.closest(".tool-line__head")).not.toBeNull();
    expect(container.querySelector(".tool-line__body")).toBeNull();

    fireEvent.click(reveal);
    await waitFor(() =>
      expect(onDisplayAction).toHaveBeenCalledWith({
        kind: "reveal_report_dir",
        reportId: "rpt-1",
      }),
    );
    expect(screen.getByRole("button", { name: "打开发送邮件" })).toBeTruthy();
  });

  it("open_helper_guide：不需要 reportId，点击把动作交给调用方", async () => {
    const onDisplayAction = vi.fn(async () => ({}));
    render(
      <ToolCallCard
        call={call({
          tool: "ConfigSetMode",
          display: {
            facts: [],
            changed: null,
            actions: [{ kind: "open_helper_guide" }],
          },
        })}
        onNextAction={vi.fn()}
        onDisplayAction={onDisplayAction}
      />,
    );

    const button = screen.getByRole("button", { name: "去允许后台助手" });
    expect((button as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(button);
    await waitFor(() =>
      expect(onDisplayAction).toHaveBeenCalledWith({
        kind: "open_helper_guide",
      }),
    );
  });

  it("动作失败时就地提示，只调用一次", async () => {
    const onDisplayAction = vi.fn(async () => ({
      message: "没找到这个报告，可能已被删除；请重新生成一次。",
    }));
    render(
      <ToolCallCard
        call={reportCall()}
        onNextAction={vi.fn()}
        onDisplayAction={onDisplayAction}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "打开发送邮件" }));

    expect(
      await screen.findByText("没找到这个报告，可能已被删除；请重新生成一次。"),
    ).toBeTruthy();
    expect(onDisplayAction).toHaveBeenCalledTimes(1);
  });

  it("copy_only：提示 + 复制正文 + 打开文件夹，复制不重试命令", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const onDisplayAction = vi.fn(async () => ({
      message: "没有打开邮件客户端。可以复制正文，或先打开报告文件夹。",
      copyBody: "# 问题报告\n正文",
    }));
    render(
      <ToolCallCard
        call={reportCall()}
        onNextAction={vi.fn()}
        onDisplayAction={onDisplayAction}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "打开发送邮件" }));
    expect(await screen.findByText(/没有打开邮件客户端/)).toBeTruthy();
    expect(onDisplayAction).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: "复制正文" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("# 问题报告\n正文"));
    expect(await screen.findByText("正文已复制，可以粘贴到邮件里。")).toBeTruthy();
    expect(onDisplayAction).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: "在文件夹中显示" }));
    await waitFor(() =>
      expect(onDisplayAction).toHaveBeenLastCalledWith({
        kind: "reveal_report_dir",
        reportId: "rpt-1",
      }),
    );
  });
});

describe("ToolCallCard：诊断卡的接管范围", () => {
  const coverageAction = {
    label: "切到全部接管",
    tool: "ConfigSetMode",
    args: { mode: "tun" },
  };

  const diagCall = (overrides: Partial<ToolCall> = {}) =>
    call({
      tool: "DiagRun",
      state: "ok",
      display: {
        facts: [{ label: "接管范围", value: "不覆盖浏览器 HTTP/3" }],
        changed: "none",
      },
      nextActions: [coverageAction],
      ...overrides,
    });

  it("覆盖失败时展开可见事实行与「切到全部接管」", () => {
    renderCard(diagCall());

    expect(screen.queryByText("不覆盖浏览器 HTTP/3")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /诊断已完成/ }));
    expect(screen.queryByText(/诊断完成，发现/)).toBeNull();

    expect(screen.getByText("接管范围")).toBeTruthy();
    expect(screen.getByText("不覆盖浏览器 HTTP/3")).toBeTruthy();
    const action = screen.getByRole("button", { name: "切到全部接管" });
    expect(action.textContent).toBe("切到全部接管");
    expect(action.textContent).not.toMatch(/tun|system_proxy|HTTP\/3/i);
  });

  it("点击「切到全部接管」把动作与参数原样交给调用方", () => {
    const { onNextAction } = renderCard(diagCall());
    fireEvent.click(screen.getByRole("button", { name: /诊断已完成/ }));
    fireEvent.click(screen.getByRole("button", { name: "切到全部接管" }));

    expect(onNextAction).toHaveBeenCalledTimes(1);
    const sent = onNextAction.mock.calls[0][0] as {
      label: string;
      tool: string;
      args: Record<string, unknown>;
    };
    expect(sent).toEqual(coverageAction);
    expect(sent.label).toBe("切到全部接管");
    // 这条 JSON 会原样拼进用户消息，参数形状必须稳定。
    expect(JSON.stringify(sent.args)).toBe('{"mode":"tun"}');
  });

  it("全部通过没有动作时只显示事实，不出现切换按钮", () => {
    renderCard(
      diagCall({
        display: {
          facts: [{ label: "接管范围", value: "接管全部流量" }],
          changed: "none",
        },
        nextActions: [],
      }),
    );

    fireEvent.click(screen.getByRole("button", { name: /诊断已完成/ }));
    expect(screen.getByText("接管全部流量")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "切到全部接管" })).toBeNull();
  });
});
