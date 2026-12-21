/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentBridge } from "../agent/bridge";
import type { NodeSummary } from "../agent/protocol";
import nodesSource from "../../src-tauri/src/nodes.rs?raw";
import { NodeImportDialog } from "./NodeImportDialog";

afterEach(cleanup);

function makeBridge() {
  return {
    mode: "mock",
    nodeCreate: vi.fn(async (input) => ({
      node_id: "nd_1",
      name: input.name,
      server: input.server,
      port: input.port,
      method: input.method,
      protocol: "shadowsocks" as const,
      source: "manual" as const,
      created_at: 0,
    })),
    nodeUpdate: vi.fn(async () => ({
      updated: true,
      wasCurrent: false,
      disconnected: false,
      paramsChanged: true,
      rebuilt: false,
    })),
    nodePasswordGet: vi.fn(async () => ({ password: "saved-secret" })),
  } as unknown as AgentBridge;
}

function renderDialog(
  over: {
    bridge?: AgentBridge;
    editing?: NodeSummary | null;
  } = {},
) {
  const bridge = over.bridge ?? makeBridge();
  const onClose = vi.fn();
  const onNotice = vi.fn();
  const onSaved = vi.fn();
  const ui = (
    open: boolean,
    editing: NodeSummary | null = over.editing ?? null,
  ) => (
    <NodeImportDialog
      open={open}
      bridge={bridge}
      editing={editing}
      onSaved={onSaved}
      onClose={onClose}
      onNotice={onNotice}
    />
  );
  const view = render(ui(true));
  return {
    bridge,
    onClose,
    onNotice,
    onSaved,
    container: view.container,
    rerenderOpen: (open: boolean) => view.rerender(ui(open)),
    rerenderDialog: (open: boolean, editing: NodeSummary | null) =>
      view.rerender(ui(open, editing)),
  };
}

function openManual() {
  // 手动填写是唯一形态：字段一直可见，保留函数让调用点不必大改。
}

function fillManual(
  values: { name?: string; server?: string; port?: string; password?: string } = {},
) {
  const name = values.name ?? "东京 01";
  const server = values.server ?? "203.0.113.9";
  const port = values.port ?? "8388";
  const password = values.password ?? "secret";

  fireEvent.change(screen.getByRole("textbox", { name: "节点名" }), {
    target: { value: name },
  });
  fireEvent.change(screen.getByPlaceholderText("example.com 或 1.2.3.4"), {
    target: { value: server },
  });
  fireEvent.change(screen.getByPlaceholderText("8388"), {
    target: { value: port },
  });
  fireEvent.change(screen.getByPlaceholderText("连接密码"), {
    target: { value: password },
  });
}

describe("手动填写段", () => {
  it("四项信息齐全后调 node_create，省略 configId，成功后关闭并提示进池", async () => {
    const bridge = makeBridge();
    const { onClose, onNotice } = renderDialog({ bridge });

    openManual();
    fillManual({ name: " 东京 01 ", server: " 203.0.113.9 ", password: "secret" });
    fireEvent.change(screen.getByRole("combobox", { name: "加密方式" }), {
      target: { value: "chacha20-ietf-poly1305" },
    });
    fireEvent.click(screen.getByRole("button", { name: "添加节点" }));

    await waitFor(() =>
      expect(bridge.nodeCreate).toHaveBeenCalledWith({
        name: "东京 01",
        server: "203.0.113.9",
        port: 8388,
        method: "chacha20-ietf-poly1305",
        password: "secret",
      }),
    );
    expect(onNotice).toHaveBeenCalledWith({
      level: "info",
      text: "节点已加入节点池并绑定当前配置",
    });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("空提交逐字段报错，不发命令，焦点落在节点名", () => {
    const bridge = makeBridge();
    renderDialog({ bridge });

    openManual();
    fireEvent.click(screen.getByRole("button", { name: "添加节点" }));

    expect(screen.getByText("填一个节点名，方便在列表里认出它。")).toBeTruthy();
    expect(screen.getByText("填服务器的地址。")).toBeTruthy();
    expect(screen.getByText("端口要填 1–65535 之间的整数。")).toBeTruthy();
    expect(screen.getByText("填连接密码。")).toBeTruthy();
    expect(bridge.nodeCreate).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(
      screen.getByPlaceholderText("东京 01"),
    );
  });

  it("地址带协议、端口越界、密码过长都贴着字段报错", () => {
    const bridge = makeBridge();
    renderDialog({ bridge });

    openManual();
    fillManual({
      server: "https://203.0.113.9",
      port: "70000",
      password: "x".repeat(257),
    });
    fireEvent.click(screen.getByRole("button", { name: "添加节点" }));

    expect(
      screen.getByText("地址只填域名或 IP，不要带 https://。"),
    ).toBeTruthy();
    expect(screen.getByText("端口要填 1–65535 之间的整数。")).toBeTruthy();
    expect(screen.getByText("密码最多 256 个字符。")).toBeTruthy();
    expect(bridge.nodeCreate).not.toHaveBeenCalled();
  });

  it("地址粘成 host:port 时报错，提示端口填右侧端口栏", () => {
    const bridge = makeBridge();
    renderDialog({ bridge });

    openManual();
    fillManual({ server: "1.2.3.4:8388" });
    fireEvent.click(screen.getByRole("button", { name: "添加节点" }));

    expect(
      screen.getByText("地址里不要带端口，端口填在右边的端口栏。"),
    ).toBeTruthy();
    const field = screen.getByPlaceholderText("example.com 或 1.2.3.4");
    expect(field.getAttribute("aria-invalid")).toBe("true");
    expect(bridge.nodeCreate).not.toHaveBeenCalled();
  });

  it("裸 IPv6 地址照常通过", async () => {
    const bridge = makeBridge();
    renderDialog({ bridge });

    openManual();
    fillManual({ server: "2001:db8::1" });
    fireEvent.click(screen.getByRole("button", { name: "添加节点" }));

    await waitFor(() =>
      expect(bridge.nodeCreate).toHaveBeenCalledWith(
        expect.objectContaining({ server: "2001:db8::1" }),
      ),
    );
  });

  it("普通域名与 IPv4 地址不受影响", async () => {
    const bridge = makeBridge();
    renderDialog({ bridge });

    openManual();
    fillManual({ server: "example.com" });
    fireEvent.click(screen.getByRole("button", { name: "添加节点" }));

    await waitFor(() =>
      expect(bridge.nodeCreate).toHaveBeenCalledWith(
        expect.objectContaining({ server: "example.com" }),
      ),
    );
  });

  it("加密方式是白名单下拉，默认 aes-256-gcm；密码不回显", () => {
    renderDialog();
    openManual();

    const select = screen.getByRole("combobox", {
      name: "加密方式",
    }) as HTMLSelectElement;
    expect(select.value).toBe("aes-256-gcm");
    expect(select.options).toHaveLength(11);

    const password = screen.getByPlaceholderText("连接密码") as HTMLInputElement;
    expect(password.type).toBe("password");
  });

  it("后端返回 unsupported_method 时错误落在加密方式", async () => {
    const bridge = makeBridge();
    (bridge as unknown as { nodeCreate: ReturnType<typeof vi.fn> }).nodeCreate =
      vi.fn(async () => {
        throw {
          code: "INVALID_ARGUMENT",
          message: "unsupported",
          details: { reason: "unsupported_method" },
        };
      });
    renderDialog({ bridge });

    openManual();
    fillManual();
    fireEvent.click(screen.getByRole("button", { name: "添加节点" }));

    expect(
      await screen.findByText("不支持这种加密方式，换一个再试。"),
    ).toBeTruthy();
  });

});

describe("弹层关闭、提交态与重开", () => {
  it("Esc、遮罩与关闭按钮都能关闭；提交中一律不关", async () => {
    const { bridge, onClose, container, rerenderOpen } = renderDialog();

    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);

    fireEvent.mouseDown(container.querySelector(".modal-backdrop") as Element);
    expect(onClose).toHaveBeenCalledTimes(2);

    fireEvent.click(screen.getByRole("button", { name: "关闭" }));
    expect(onClose).toHaveBeenCalledTimes(3);

    let resolveCreate!: (value: unknown) => void;
    (bridge as unknown as { nodeCreate: ReturnType<typeof vi.fn> }).nodeCreate =
      vi.fn(
        () =>
          new Promise((resolve) => {
            resolveCreate = resolve;
          }),
      );
    rerenderOpen(false);
    rerenderOpen(true);
    openManual();
    fillManual();
    fireEvent.click(screen.getByRole("button", { name: "添加节点" }));

    const busyButton = (await screen.findByRole("button", {
      name: "正在添加…",
    })) as HTMLButtonElement;
    expect(busyButton.disabled).toBe(true);
    expect(busyButton.getAttribute("aria-busy")).toBe("true");
    expect(
      (screen.getByPlaceholderText("东京 01") as HTMLInputElement).disabled,
    ).toBe(true);
    expect(
      (screen.getByRole("button", { name: "取消" }) as HTMLButtonElement).disabled,
    ).toBe(true);

    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(3);

    resolveCreate({
      node_id: "nd_1",
      name: "东京 01",
      server: "203.0.113.9",
      port: 8388,
      method: "aes-256-gcm",
      protocol: "shadowsocks",
      source: "manual",
      created_at: 0,
    });
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(4));
  });

  it("重新打开清空表单", () => {
    const { rerenderOpen } = renderDialog();
    fillManual({ name: "保留我" });

    rerenderOpen(false);
    rerenderOpen(true);

    expect(
      (screen.getByPlaceholderText("东京 01") as HTMLInputElement).value,
    ).toBe("");
  });

  it("后端 INVALID_ARGUMENT 用设计指定文案，不用通用句", async () => {
    const bridge = makeBridge();
    (bridge as unknown as { nodeCreate: ReturnType<typeof vi.fn> }).nodeCreate =
      vi.fn(async () => {
        throw {
          code: "INVALID_ARGUMENT",
          message: "",
          details: { reason: "invalid_argument" },
        };
      });
    renderDialog({ bridge });

    openManual();
    fillManual();
    fireEvent.click(screen.getByRole("button", { name: "添加节点" }));

    expect(
      await screen.findByText("没有添加成功，检查地址后再试。"),
    ).toBeTruthy();
    expect(screen.queryByText("参数不对，检查后重试。")).toBeNull();
  });

  it("地址按 UTF-8 字节限长，超长单独报「多贴了内容」", () => {
    const bridge = makeBridge();
    renderDialog({ bridge });

    openManual();
    fillManual({ server: "例".repeat(86) });
    fireEvent.click(screen.getByRole("button", { name: "添加节点" }));

    expect(
      screen.getByText("地址最多 253 个字符，检查一下有没有多贴了内容。"),
    ).toBeTruthy();
    expect(bridge.nodeCreate).not.toHaveBeenCalled();
  });

  it("地址含空白或斜杠仍按格式错误报", () => {
    const bridge = makeBridge();
    renderDialog({ bridge });

    openManual();
    fillManual({ server: "203.0.113.9/32" });
    fireEvent.click(screen.getByRole("button", { name: "添加节点" }));

    expect(
      screen.getByText("地址只填域名或 IP，不要带 https://。"),
    ).toBeTruthy();
    expect(bridge.nodeCreate).not.toHaveBeenCalled();
  });

  it("手动段说明换成服务商后台口径", () => {
    renderDialog();
    openManual();

    expect(
      screen.getByText(
        "在服务商后台找到地址、端口、加密方式和密码；密码只保存在本机。",
      ),
    ).toBeTruthy();
    expect(screen.queryByText(/文件里的节点密码不要外传/)).toBeNull();
  });
});

describe("手动输入", () => {
  it("加密方式下拉与 Host 的 SUPPORTED_METHODS 逐项一致", () => {
    renderDialog();
    openManual();

    const select = screen.getByRole("combobox", {
      name: "加密方式",
    }) as HTMLSelectElement;
    const block =
      /pub const SUPPORTED_METHODS: &\[&str\] = &?\[([\s\S]*?)\];/.exec(
        nodesSource,
      )?.[1] ?? "";
    const host = [...block.matchAll(/"([^"]+)"/g)].map((match) => match[1]);

    expect(host.length).toBeGreaterThan(0);
    expect(Array.from(select.options).map((option) => option.value)).toEqual(host);
  });

  it("2022 加密方式填普通密码时贴着密码栏报错，不发命令", () => {
    const bridge = makeBridge();
    renderDialog({ bridge });

    openManual();
    fillManual({ password: "secret" });
    fireEvent.change(screen.getByRole("combobox", { name: "加密方式" }), {
      target: { value: "2022-blake3-aes-128-gcm" },
    });
    fireEvent.click(screen.getByRole("button", { name: "添加节点" }));

    expect(
      screen.getByText(
        "这个加密方式要填 base64 密钥：aes-128 为 16 字节，aes-256 与 chacha20 为 32 字节。",
      ),
    ).toBeTruthy();
    expect(bridge.nodeCreate).not.toHaveBeenCalled();
  });

  it("2022 加密方式填 16 字节 base64 密钥可以提交", async () => {
    const bridge = makeBridge();
    renderDialog({ bridge });

    openManual();
    fillManual({ password: btoa("0123456789abcdef") });
    fireEvent.change(screen.getByRole("combobox", { name: "加密方式" }), {
      target: { value: "2022-blake3-aes-128-gcm" },
    });
    fireEvent.click(screen.getByRole("button", { name: "添加节点" }));

    await waitFor(() =>
      expect(bridge.nodeCreate).toHaveBeenCalledWith(
        expect.objectContaining({
          method: "2022-blake3-aes-128-gcm",
          password: btoa("0123456789abcdef"),
        }),
      ),
    );
  });
});

describe("编辑态", () => {
  const MANUAL: NodeSummary = {
    node_id: "nd_1",
    name: "东京 01",
    server: "203.0.113.9",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "manual",
    created_at: 0,
  };
  const SUBSCRIBED: NodeSummary = {
    ...MANUAL,
    node_id: "nd_2",
    name: "订阅 01",
    source: "url",
  };

  it("标题改为编辑节点，隐藏导入分段，预填字段且密码留空", () => {
    renderDialog({ editing: MANUAL });

    expect(screen.getByRole("dialog", { name: "编辑节点" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "链接 / 订阅" })).toBeNull();
    expect(screen.queryByRole("button", { name: "从文件导入" })).toBeNull();
    expect(
      (screen.getByPlaceholderText("东京 01") as HTMLInputElement).value,
    ).toBe("东京 01");
    expect(
      (screen.getByPlaceholderText("example.com 或 1.2.3.4") as HTMLInputElement)
        .value,
    ).toBe("203.0.113.9");
    expect((screen.getByPlaceholderText("8388") as HTMLInputElement).value).toBe(
      "8388",
    );
    const password = screen.getByPlaceholderText(
      "不修改就留空",
    ) as HTMLInputElement;
    expect(password.value).toBe("");
  });

  it("手动节点保存：调 node_update，密码留空不传", async () => {
    const bridge = makeBridge();
    const { onNotice, onClose, onSaved } = renderDialog({ bridge, editing: MANUAL });

    fireEvent.change(screen.getByPlaceholderText("东京 01"), {
      target: { value: "东京 02" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() =>
      expect(bridge.nodeUpdate).toHaveBeenCalledWith({
        nodeId: "nd_1",
        name: "东京 02",
        server: "203.0.113.9",
        port: 8388,
        method: "aes-256-gcm",
      }),
    );
    expect(onNotice).toHaveBeenCalledWith({ level: "info", text: "已保存" });
    expect(onSaved).toHaveBeenCalledTimes(1);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("编辑时改到 2022 又不填密码：后端拒绝时错误落在密码栏", async () => {
    const bridge = makeBridge();
    (bridge as unknown as { nodeUpdate: ReturnType<typeof vi.fn> }).nodeUpdate =
      vi.fn(async () => {
        throw {
          code: "INVALID_ARGUMENT",
          message: "unsupported",
          details: { reason: "unsupported_method" },
        };
      });
    renderDialog({ bridge, editing: MANUAL });

    fireEvent.change(screen.getByRole("combobox", { name: "加密方式" }), {
      target: { value: "2022-blake3-aes-128-gcm" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    expect(
      await screen.findByText(
        "这个加密方式要填 base64 密钥：aes-128 为 16 字节，aes-256 与 chacha20 为 32 字节。",
      ),
    ).toBeTruthy();
  });

  it("订阅节点：连接参数四栏禁用，只改名能保存", async () => {
    const bridge = makeBridge();
    renderDialog({ bridge, editing: SUBSCRIBED });

    expect(
      (screen.getByPlaceholderText("example.com 或 1.2.3.4") as HTMLInputElement)
        .disabled,
    ).toBe(true);
    expect(
      (screen.getByPlaceholderText("8388") as HTMLInputElement).disabled,
    ).toBe(true);
    expect(
      (screen.getByRole("combobox", { name: "加密方式" }) as HTMLSelectElement)
        .disabled,
    ).toBe(true);
    expect(
      (screen.getByPlaceholderText("不修改就留空") as HTMLInputElement).disabled,
    ).toBe(true);

    fireEvent.change(screen.getByPlaceholderText("东京 01"), {
      target: { value: "我的订阅" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() =>
      expect(bridge.nodeUpdate).toHaveBeenCalledWith({
        nodeId: "nd_2",
        name: "我的订阅",
      }),
    );
  });

  it("改的是正在用的节点：提示已断开", async () => {
    const bridge = makeBridge();
    (bridge as unknown as { nodeUpdate: ReturnType<typeof vi.fn> }).nodeUpdate =
      vi.fn(async () => ({
        updated: true,
        wasCurrent: true,
        disconnected: true,
        paramsChanged: true,
        rebuilt: false,
      }));
    const { onNotice } = renderDialog({ bridge, editing: MANUAL });

    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() =>
      expect(onNotice).toHaveBeenCalledWith({
        level: "info",
        text: "已保存；已断开，重新连接后使用新设置",
      }),
    );
  });

  it("保存失败留在弹层并就地报错", async () => {
    const bridge = makeBridge();
    (bridge as unknown as { nodeUpdate: ReturnType<typeof vi.fn> }).nodeUpdate =
      vi.fn(async () => {
        throw {
          code: "CONFLICT",
          message: "已保存；这套配置正在切换连接，稍后重新连接即可用新设置",
          details: { reason: "switch_in_progress" },
        };
      });
    const { onClose } = renderDialog({ bridge, editing: MANUAL });

    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(onClose).not.toHaveBeenCalled();
  });
});

describe("编辑保存后的连接结果", () => {
  const NODE: NodeSummary = {
    node_id: "nd_1",
    name: "东京 01",
    server: "203.0.113.9",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "manual",
    created_at: 0,
  };

  it("重建失败：用错误样式给 Host 的文案，不报「已保存」", async () => {
    const bridge = makeBridge();
    (bridge as unknown as { nodeUpdate: ReturnType<typeof vi.fn> }).nodeUpdate =
      vi.fn(async () => ({
        updated: true,
        wasCurrent: false,
        disconnected: false,
        paramsChanged: true,
        rebuilt: false,
        rebuildStatus: "failed",
        message: "新设置这次没能应用，已回到原来的连接；重新连接后就会用它。",
      }));
    const { onNotice } = renderDialog({ bridge, editing: NODE });

    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() =>
      expect(onNotice).toHaveBeenCalledWith({
        level: "error",
        text: "新设置这次没能应用，已回到原来的连接；重新连接后就会用它。",
      }),
    );
  });

  it("重建成功：提示已用新设置重新连接", async () => {
    const bridge = makeBridge();
    (bridge as unknown as { nodeUpdate: ReturnType<typeof vi.fn> }).nodeUpdate =
      vi.fn(async () => ({
        updated: true,
        wasCurrent: false,
        disconnected: false,
        paramsChanged: true,
        rebuilt: true,
        rebuildStatus: "applied",
        message: null,
      }));
    const { onNotice } = renderDialog({ bridge, editing: NODE });

    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() =>
      expect(onNotice).toHaveBeenCalledWith({
        level: "info",
        text: "已保存；已用新设置重新连接",
      }),
    );
  });
});

describe("编辑手动节点查看密码", () => {
  const MANUAL: NodeSummary = {
    node_id: "nd_1",
    name: "东京 01",
    server: "203.0.113.9",
    port: 8388,
    method: "aes-256-gcm",
    protocol: "shadowsocks",
    source: "manual",
    created_at: 0,
  };
  const MANUAL_2: NodeSummary = {
    ...MANUAL,
    node_id: "nd_9",
    name: "东京 02",
  };
  const SUBSCRIBED: NodeSummary = {
    ...MANUAL,
    node_id: "nd_2",
    name: "订阅 01",
    source: "url",
  };

  function overrideNodePasswordGet(bridge: AgentBridge, mock: unknown) {
    (bridge as unknown as { nodePasswordGet: unknown }).nodePasswordGet = mock;
  }

  it("手动编辑态读取密码后展示只读区域并切为「隐藏密码」", async () => {
    const bridge = makeBridge();
    const nodePasswordGet = vi.fn(async () => ({ password: "revealed-secret" }));
    overrideNodePasswordGet(bridge, nodePasswordGet);
    renderDialog({ bridge, editing: MANUAL });

    const reveal = screen.getByRole("button", { name: "查看密码" });
    expect(reveal.getAttribute("aria-busy")).toBeNull();
    expect(reveal.getAttribute("aria-expanded")).toBe("false");
    expect(reveal.getAttribute("aria-controls")).toBeNull();
    expect(screen.queryByText("已保存的密码")).toBeNull();

    fireEvent.click(reveal);

    await waitFor(() =>
      expect(nodePasswordGet).toHaveBeenCalledWith({ nodeId: "nd_1" }),
    );
    const code = await screen.findByText("revealed-secret");
    expect(code.tagName).toBe("CODE");
    const region = code.closest("dl");
    expect(region).not.toBeNull();
    expect(region?.id).toBe("node-import-saved-password");
    expect(within(region as HTMLElement).getByText("已保存的密码").tagName).toBe(
      "DT",
    );
    expect(screen.getAllByText("已保存的密码")).toHaveLength(1);
    const hide = screen.getByRole("button", { name: "隐藏密码" });
    expect(hide.getAttribute("aria-expanded")).toBe("true");
    expect(hide.getAttribute("aria-controls")).toBe(region?.id);
    expect(document.getElementById(region?.id ?? "")).toBe(region);
    const passwordInput = screen.getByPlaceholderText(
      "不修改就留空",
    ) as HTMLInputElement;
    expect(passwordInput.value).toBe("");
    expect(passwordInput.type).toBe("password");
    expect(screen.queryByDisplayValue("revealed-secret")).toBeNull();
  });

  it("点「隐藏密码」立即移除只读区域并恢复「查看密码」", async () => {
    const bridge = makeBridge();
    overrideNodePasswordGet(
      bridge,
      vi.fn(async () => ({ password: "revealed-secret" })),
    );
    renderDialog({ bridge, editing: MANUAL });

    fireEvent.click(screen.getByRole("button", { name: "查看密码" }));
    await screen.findByText("revealed-secret");

    fireEvent.click(screen.getByRole("button", { name: "隐藏密码" }));

    expect(screen.queryByText("已保存的密码")).toBeNull();
    expect(screen.queryByText("revealed-secret")).toBeNull();
    const show = screen.getByRole("button", { name: "查看密码" });
    expect(show.getAttribute("aria-expanded")).toBe("false");
    expect(show.getAttribute("aria-controls")).toBeNull();
    expect(
      (screen.getByPlaceholderText("不修改就留空") as HTMLInputElement).value,
    ).toBe("");
  });

  it("新建态与订阅、owned 编辑态不显示查看密码", () => {
    renderDialog();
    expect(screen.queryByRole("button", { name: "查看密码" })).toBeNull();
    cleanup();

    renderDialog({ editing: SUBSCRIBED });
    expect(screen.queryByRole("button", { name: "查看密码" })).toBeNull();
    cleanup();

    renderDialog({
      editing: { ...MANUAL, node_id: "nd_3", source: "owned" },
    });
    expect(screen.queryByRole("button", { name: "查看密码" })).toBeNull();
  });

  it("读取失败显示本地化 alert，不泄露错误详情，可重试且不覆盖字段错误", async () => {
    const bridge = makeBridge();
    const nodePasswordGet = vi
      .fn()
      .mockRejectedValueOnce(new Error("boom-secret"))
      .mockResolvedValueOnce({ password: "second-try" });
    overrideNodePasswordGet(bridge, nodePasswordGet);
    renderDialog({ bridge, editing: MANUAL });

    const nameInput = screen.getByPlaceholderText("东京 01");
    fireEvent.change(nameInput, { target: { value: "" } });
    fireEvent.blur(nameInput);
    expect(
      screen.getByText("填一个节点名，方便在列表里认出它。"),
    ).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "查看密码" }));
    const error = await screen.findByText("没能读取密码，请重试。");
    expect(error.getAttribute("role")).toBe("alert");
    expect(screen.queryByText("已保存的密码")).toBeNull();
    expect(screen.queryByText("boom-secret")).toBeNull();
    expect(screen.queryByDisplayValue("second-try")).toBeNull();
    expect(
      screen.getByText("填一个节点名，方便在列表里认出它。"),
    ).toBeTruthy();

    const retry = screen.getByRole("button", {
      name: "查看密码",
    }) as HTMLButtonElement;
    expect(retry.disabled).toBe(false);
    fireEvent.click(retry);
    expect(await screen.findByText("second-try")).toBeTruthy();
    await waitFor(() =>
      expect(screen.queryByText("没能读取密码，请重试。")).toBeNull(),
    );
    expect(
      screen.getByText("填一个节点名，方便在列表里认出它。"),
    ).toBeTruthy();
  });

  it("展开密码不写入输入框，留空保存仍不带 password", async () => {
    const bridge = makeBridge();
    overrideNodePasswordGet(
      bridge,
      vi.fn(async () => ({ password: "stored-secret" })),
    );
    renderDialog({ bridge, editing: MANUAL });

    fireEvent.click(screen.getByRole("button", { name: "查看密码" }));
    expect(await screen.findByText("stored-secret")).toBeTruthy();

    const passwordInput = screen.getByPlaceholderText(
      "不修改就留空",
    ) as HTMLInputElement;
    expect(passwordInput.value).toBe("");
    fireEvent.change(passwordInput, { target: { value: "typed-secret" } });
    expect(passwordInput.value).toBe("typed-secret");
    expect(screen.getByText("stored-secret")).toBeTruthy();
    fireEvent.change(passwordInput, { target: { value: "" } });

    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() =>
      expect(bridge.nodeUpdate).toHaveBeenCalledWith({
        nodeId: "nd_1",
        name: "东京 01",
        server: "203.0.113.9",
        port: 8388,
        method: "aes-256-gcm",
      }),
    );
    const nodeUpdate = (
      bridge as unknown as { nodeUpdate: ReturnType<typeof vi.fn> }
    ).nodeUpdate;
    expect(nodeUpdate.mock.calls[0][0]).not.toHaveProperty("password");
  });

  it("切换节点或关闭重开不残留上一条密码展示", async () => {
    const bridge = makeBridge();
    const nodePasswordGet = vi
      .fn()
      .mockResolvedValueOnce({ password: "first-secret" })
      .mockResolvedValueOnce({ password: "second-secret" });
    overrideNodePasswordGet(bridge, nodePasswordGet);
    const { rerenderDialog } = renderDialog({ bridge, editing: MANUAL });

    fireEvent.click(screen.getByRole("button", { name: "查看密码" }));
    expect(await screen.findByText("first-secret")).toBeTruthy();
    expect(screen.getByRole("button", { name: "隐藏密码" })).toBeTruthy();

    rerenderDialog(true, MANUAL_2);
    expect(screen.queryByText("first-secret")).toBeNull();
    expect(screen.queryByText("已保存的密码")).toBeNull();
    const afterSwitch = screen.getByRole("button", { name: "查看密码" });
    expect(afterSwitch.getAttribute("aria-expanded")).toBe("false");
    expect(afterSwitch.getAttribute("aria-controls")).toBeNull();

    fireEvent.click(afterSwitch);
    expect(await screen.findByText("second-secret")).toBeTruthy();
    expect(nodePasswordGet).toHaveBeenLastCalledWith({ nodeId: "nd_9" });

    rerenderDialog(false, MANUAL_2);
    expect(screen.queryByRole("dialog")).toBeNull();
    rerenderDialog(true, MANUAL_2);
    expect(screen.queryByText("second-secret")).toBeNull();
    expect(screen.queryByText("已保存的密码")).toBeNull();
    const afterReopen = screen.getByRole("button", { name: "查看密码" });
    expect(afterReopen.getAttribute("aria-expanded")).toBe("false");
    expect(afterReopen.getAttribute("aria-controls")).toBeNull();
  });

  it("读取中禁用且防重复提交；切换节点重置加载态并丢弃旧响应", async () => {
    const bridge = makeBridge();
    let resolveFirst: (value: { password: string }) => void = () => {};
    const nodePasswordGet = vi
      .fn()
      .mockImplementationOnce(
        () =>
          new Promise<{ password: string }>((resolve) => {
            resolveFirst = resolve;
          }),
      )
      .mockResolvedValueOnce({ password: "fresh-secret" });
    overrideNodePasswordGet(bridge, nodePasswordGet);
    const { rerenderDialog } = renderDialog({ bridge, editing: MANUAL });

    const reveal = screen.getByRole("button", {
      name: "查看密码",
    }) as HTMLButtonElement;
    fireEvent.click(reveal);
    expect(reveal.disabled).toBe(true);
    expect(reveal.getAttribute("aria-busy")).toBe("true");
    expect(nodePasswordGet).toHaveBeenCalledTimes(1);
    fireEvent.click(reveal);
    expect(nodePasswordGet).toHaveBeenCalledTimes(1);

    rerenderDialog(true, MANUAL_2);
    const switchedReveal = screen.getByRole("button", {
      name: "查看密码",
    }) as HTMLButtonElement;
    expect(switchedReveal.disabled).toBe(false);
    expect(switchedReveal.getAttribute("aria-busy")).toBeNull();

    await act(async () => {
      resolveFirst({ password: "stale-secret" });
      await Promise.resolve();
    });
    expect(screen.queryByText("stale-secret")).toBeNull();
    expect(screen.queryByText("已保存的密码")).toBeNull();

    fireEvent.click(switchedReveal);
    expect(await screen.findByText("fresh-secret")).toBeTruthy();
    expect(nodePasswordGet).toHaveBeenLastCalledWith({ nodeId: "nd_9" });
    expect(nodePasswordGet).toHaveBeenCalledTimes(2);
  });

  it("读取失败的错误在切换节点或关闭重开后清除", async () => {
    const bridge = makeBridge();
    overrideNodePasswordGet(
      bridge,
      vi.fn(async () => {
        throw new Error("boom-secret");
      }),
    );
    const { rerenderDialog } = renderDialog({ bridge, editing: MANUAL });

    fireEvent.click(screen.getByRole("button", { name: "查看密码" }));
    expect(await screen.findByText("没能读取密码，请重试。")).toBeTruthy();

    rerenderDialog(true, MANUAL_2);
    expect(screen.queryByText("没能读取密码，请重试。")).toBeNull();
    expect(screen.getByRole("button", { name: "查看密码" })).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "查看密码" }));
    expect(await screen.findByText("没能读取密码，请重试。")).toBeTruthy();

    rerenderDialog(false, MANUAL_2);
    rerenderDialog(true, MANUAL_2);
    expect(screen.queryByText("没能读取密码，请重试。")).toBeNull();
    expect(screen.getByRole("button", { name: "查看密码" })).toBeTruthy();
  });
});
