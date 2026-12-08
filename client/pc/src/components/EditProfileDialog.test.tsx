import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import type { CommandError, Profile } from "../api";
import { EditProfileDialog } from "./EditProfileDialog";

function profile(overrides: Partial<Profile> = {}): Profile {
  return {
    id: "p1",
    name: "我的订阅",
    source: { kind: "subscription", host: "vpn.example.com" },
    node_count: 3,
    last_synced_at: 1_763_000_000_000,
    sync_state: "unauthorized",
    sync_error: "链接已失效，回主客户端重新复制",
    created_at: 1_763_000_000_000,
    kernel_check: "passed",
    connect_mode: "tun",
    traffic_scope: "smart",
    ...overrides,
  };
}

const link = `https://veyl:mp_${"a".repeat(43)}@vpn.example.com/v1/mobile/profile`;

function setup(overrides?: {
  save?: (id: string, url: string) => Promise<Profile>;
  findDuplicateUrl?: (url: string) => Promise<Profile | null>;
  target?: Profile;
}) {
  const target = overrides?.target ?? profile();
  const onSaved = vi.fn();
  const onClose = vi.fn();
  const save = vi.fn(overrides?.save ?? (async () => target));
  const findDuplicateUrl = vi.fn(
    overrides?.findDuplicateUrl ?? (async () => null),
  );
  render(
    <EditProfileDialog
      profile={target}
      save={save}
      findDuplicateUrl={findDuplicateUrl}
      onSaved={onSaved}
      onClose={onClose}
    />,
  );
  return { onSaved, onClose, save, findDuplicateUrl };
}

/** 从输入框开始一次提交。 */
function typeLink(value = link) {
  fireEvent.change(screen.getByLabelText("订阅链接"), { target: { value } });
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
}

describe("编辑配置信息", () => {
  it("链接为空时保存不可点", () => {
    setup();
    const submit = screen.getByRole("button", { name: "保存" }) as HTMLButtonElement;
    expect(submit.disabled).toBe(true);
  });

  it("不回显现有链接，只说来源主机", () => {
    setup();
    // 链接带令牌，界面上不该出现；要说清改的是哪一条，只给主机名。
    const input = screen.getByLabelText("订阅链接") as HTMLInputElement;
    expect(input.value).toBe("");
    expect(screen.getByText(/这套配置的来源是 vpn\.example\.com/)).toBeTruthy();
    // 连省略形之外的痕迹都不能有：这条配置的链接（含令牌）根本不该进这个弹层。
    expect(screen.getByRole("dialog").textContent).not.toContain("mp_");
    // 保存要重拉一次节点，正文得说清，别让人以为只改个地址。
    expect(screen.getByRole("dialog").textContent).toContain("重新拉取一次节点");
  });

  it("粘贴链接后按保存，把原文交给后端并回调", async () => {
    const { save, onSaved } = setup({ target: profile({ name: "我的订阅" }) });
    typeLink();

    await waitFor(() => expect(save).toHaveBeenCalledWith("p1", link));
    await waitFor(() => expect(onSaved).toHaveBeenCalledWith(profile({ name: "我的订阅" })));
  });

  it("这条链接已经属于另一条配置时先问一句，不直接写", async () => {
    const { save, onSaved } = setup({
      findDuplicateUrl: async () => profile({ id: "p2", name: "公司订阅" }),
    });
    typeLink();

    const confirm = await screen.findByRole("group", {
      name: "确认重复链接 公司订阅",
    });
    expect(confirm.textContent).toContain("各自刷新同一份订阅");
    expect(screen.getByText(/这个链接和已经导入的《公司订阅》/)).toBeTruthy();
    expect(save).not.toHaveBeenCalled();
    expect(onSaved).not.toHaveBeenCalled();
  });

  it("确认后仍然写这一条", async () => {
    const { save, onSaved } = setup({
      findDuplicateUrl: async () => profile({ id: "p2", name: "公司订阅" }),
    });
    typeLink();
    fireEvent.click(await screen.findByRole("button", { name: "仍然保存" }));

    await waitFor(() => expect(save).toHaveBeenCalledWith("p1", link));
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
  });

  it("查重命中自己不算重复，直接写", async () => {
    const { save, findDuplicateUrl } = setup({
      findDuplicateUrl: async () => profile({ id: "p1" }),
    });
    typeLink();

    await waitFor(() => expect(save).toHaveBeenCalledWith("p1", link));
    expect(findDuplicateUrl).toHaveBeenCalledWith(link);
    expect(screen.queryByRole("button", { name: "仍然保存" })).toBeNull();
  });

  it("取消重复询问就回到表单，不写", async () => {
    const { save } = setup({
      findDuplicateUrl: async () => profile({ id: "p2", name: "公司订阅" }),
    });
    typeLink();
    const confirm = await screen.findByRole("group", {
      name: "确认重复链接 公司订阅",
    });
    fireEvent.click(within(confirm).getByRole("button", { name: "取消" }));

    expect(save).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "保存" })).toBeTruthy();
  });

  it("失败时留在弹层里按三段式说明", async () => {
    const failure: CommandError = {
      code: "UNAUTHORIZED",
      message: "订阅链接已失效",
      reason: "主客户端重新生成过令牌，旧链接不再有效",
      hint: "回主客户端重新生成并复制新链接。",
    };
    const { onClose } = setup({ save: async () => Promise.reject(failure) });
    typeLink();

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("订阅链接已失效");
    expect(alert.textContent).toContain("旧链接不再有效");
    expect(alert.textContent).toContain("重新生成并复制新链接");
    // 弹层不关：链接还是错的，人要继续改。
    expect(onClose).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog")).toBeTruthy();
  });

  it("保存中不响应 Esc 与点遮罩", async () => {
    const { onClose } = setup({
      save: () => new Promise<Profile>(() => {}),
    });
    typeLink();
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "保存中…" })).toBeTruthy(),
    );

    const dialog = screen.getByRole("dialog");
    fireEvent.keyDown(dialog, { key: "Escape" });
    fireEvent.mouseDown(dialog.parentElement as HTMLElement);
    expect(onClose).not.toHaveBeenCalled();
  });

  it("按 Esc 关闭弹层", () => {
    const { onClose } = setup();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(onClose).toHaveBeenCalled();
  });
});
