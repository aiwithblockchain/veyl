import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import type { CommandError, Profile } from "../api";
import { ImportDialog } from "./ImportDialog";

const profile: Profile = {
  id: "p1",
  name: "vpn.example.com",
  source: { kind: "subscription", host: "vpn.example.com" },
  node_count: 3,
  last_synced_at: 1_763_000_000_000,
  sync_state: "ok",
  sync_error: null,
  created_at: 1_763_000_000_000,
  kernel_check: "passed",
  connect_mode: "tun",
  traffic_scope: "smart",
};

const link = `https://veyl:mp_${"a".repeat(43)}@vpn.example.com/v1/mobile/profile`;

function setup(overrides?: {
  importUrl?: (url: string) => Promise<Profile>;
  pickFile?: () => Promise<string | null>;
  findDuplicateUrl?: (url: string) => Promise<Profile | null>;
  findDuplicate?: (path: string) => Promise<Profile | null>;
  importFile?: (path: string) => Promise<Profile>;
  onClose?: () => void;
}) {
  const onImported = vi.fn();
  const onClose = vi.fn(overrides?.onClose ?? (() => {}));
  const importUrl = vi.fn(overrides?.importUrl ?? (async () => profile));
  const pickFile = vi.fn(overrides?.pickFile ?? (async () => null));
  const findDuplicateUrl = vi.fn(
    overrides?.findDuplicateUrl ?? (async () => null),
  );
  const findDuplicate = vi.fn(overrides?.findDuplicate ?? (async () => null));
  const importFile = vi.fn(overrides?.importFile ?? (async () => profile));
  render(
    <ImportDialog
      onClose={onClose}
      onImported={onImported}
      importUrl={importUrl}
      pickFile={pickFile}
      findDuplicateUrl={findDuplicateUrl}
      findDuplicate={findDuplicate}
      importFile={importFile}
    />,
  );
  return {
    onImported,
    onClose,
    importUrl,
    pickFile,
    findDuplicateUrl,
    findDuplicate,
    importFile,
  };
}

describe("导入弹层", () => {
  it("链接为空时不能提交", () => {
    setup();
    const submit = screen.getByRole("button", { name: "导入" }) as HTMLButtonElement;
    expect(submit.disabled).toBe(true);
  });

  it("粘贴链接后按导入，把原文交给后端", async () => {
    const { importUrl, onImported } = setup();
    fireEvent.change(screen.getByLabelText("订阅链接"), {
      target: { value: link },
    });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));

    await waitFor(() => expect(importUrl).toHaveBeenCalledWith(link));
    await waitFor(() => expect(onImported).toHaveBeenCalledWith(profile));
  });

  it("失败时按三段式显示：发生了什么、为什么、现在做什么", async () => {
    const failure: CommandError = {
      code: "UNAUTHORIZED",
      message: "订阅链接已失效",
      reason: "主客户端重新生成过令牌",
      hint: "回主客户端重新生成并复制新链接。",
    };
    setup({ importUrl: async () => Promise.reject(failure) });

    fireEvent.change(screen.getByLabelText("订阅链接"), {
      target: { value: link },
    });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("订阅链接已失效");
    expect(alert.textContent).toContain("主客户端重新生成过令牌");
    expect(alert.textContent).toContain("回主客户端重新生成并复制新链接");
  });

  it("从文件导入走原生选择器，没选就什么都不做", async () => {
    const { pickFile, importFile } = setup({ pickFile: async () => null });
    fireEvent.click(screen.getByRole("button", { name: "从文件导入…" }));
    await waitFor(() => expect(pickFile).toHaveBeenCalled());
    expect(importFile).not.toHaveBeenCalled();
  });

  it("选中文件后交给后端并带上路径", async () => {
    const { importFile, onImported } = setup({
      pickFile: async () => "/tmp/profile.json",
    });
    fireEvent.click(screen.getByRole("button", { name: "从文件导入…" }));
    await waitFor(() =>
      expect(importFile).toHaveBeenCalledWith("/tmp/profile.json"),
    );
    await waitFor(() => expect(onImported).toHaveBeenCalled());
  });

  it("按 Esc 关闭弹层", () => {
    const { onClose } = setup();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(onClose).toHaveBeenCalled();
  });

  it("选中的文件已经导入过时先问一句，不直接导", async () => {
    const { importFile, onImported } = setup({
      pickFile: async () => "/tmp/profile.json",
      findDuplicate: async () => profile,
    });
    fireEvent.click(screen.getByRole("button", { name: "从文件导入…" }));

    const confirm = await screen.findByRole("group", {
      name: "确认重复导入 vpn.example.com",
    });
    expect(confirm.textContent).toContain("多出一条一样的配置");
    expect(importFile).not.toHaveBeenCalled();
    expect(onImported).not.toHaveBeenCalled();
  });

  it("确认后仍然导入这一份", async () => {
    const { importFile, onImported } = setup({
      pickFile: async () => "/tmp/profile.json",
      findDuplicate: async () => profile,
    });
    fireEvent.click(screen.getByRole("button", { name: "从文件导入…" }));
    fireEvent.click(await screen.findByRole("button", { name: "仍然导入" }));

    await waitFor(() =>
      expect(importFile).toHaveBeenCalledWith("/tmp/profile.json"),
    );
    await waitFor(() => expect(onImported).toHaveBeenCalledWith(profile));
  });

  it("取消重复导入，回到原来的表单", async () => {
    const { importFile } = setup({
      pickFile: async () => "/tmp/profile.json",
      findDuplicate: async () => profile,
    });
    fireEvent.click(screen.getByRole("button", { name: "从文件导入…" }));
    // 表单自己也有一个「取消」，要等确认块出来再点它那个。
    const confirm = await screen.findByRole("group", {
      name: "确认重复导入 vpn.example.com",
    });
    fireEvent.click(within(confirm).getByRole("button", { name: "取消" }));

    expect(importFile).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "导入" })).toBeTruthy();
  });

  it("内容不同的文件直接导入，不打断", async () => {
    const { importFile } = setup({
      pickFile: async () => "/tmp/other.json",
      findDuplicate: async () => null,
    });
    fireEvent.click(screen.getByRole("button", { name: "从文件导入…" }));

    await waitFor(() =>
      expect(importFile).toHaveBeenCalledWith("/tmp/other.json"),
    );
    expect(screen.queryByRole("button", { name: "仍然导入" })).toBeNull();
  });

  it("链接已经导入过时先问一句，连拉取都不发生", async () => {
    const { importUrl, onImported } = setup({
      findDuplicateUrl: async () => profile,
    });
    fireEvent.change(screen.getByLabelText("订阅链接"), {
      target: { value: link },
    });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));

    const confirm = await screen.findByRole("group", {
      name: "确认重复导入 vpn.example.com",
    });
    expect(confirm.textContent).toContain("两条都会各自刷新");
    expect(screen.getByText(/这个链接和已经导入的/)).toBeTruthy();
    expect(importUrl).not.toHaveBeenCalled();
    expect(onImported).not.toHaveBeenCalled();
  });

  it("确认后仍然导入这条链接", async () => {
    const { importUrl, onImported } = setup({
      findDuplicateUrl: async () => profile,
    });
    fireEvent.change(screen.getByLabelText("订阅链接"), {
      target: { value: link },
    });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));
    fireEvent.click(await screen.findByRole("button", { name: "仍然导入" }));

    await waitFor(() => expect(importUrl).toHaveBeenCalledWith(link));
    await waitFor(() => expect(onImported).toHaveBeenCalledWith(profile));
  });
});
