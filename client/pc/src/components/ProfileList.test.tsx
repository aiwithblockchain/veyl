import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Profile } from "../api";
import { ProfileList, syncLabel } from "./ProfileList";

function profile(overrides: Partial<Profile>): Profile {
  return {
    id: "p1",
    name: "配置一",
    source: { kind: "subscription", host: "vpn.example.com" },
    node_count: 3,
    last_synced_at: 1_763_000_000_000,
    sync_state: "ok",
    sync_error: null,
    created_at: 1_763_000_000_000,
    kernel_check: "passed",
    connect_mode: "tun",
    traffic_scope: "smart",
    ...overrides,
  };
}

function renderList(
  props: Partial<React.ComponentProps<typeof ProfileList>> = {},
) {
  return render(
    <ProfileList
      profiles={[]}
      activeId={null}
      onSelect={() => {}}
      onImport={() => {}}
      onRefresh={async () => {}}
      onRename={() => {}}
      onEdit={() => {}}
      onDelete={() => {}}
      busy={false}
      settingsActive={false}
      onOpenSettings={() => {}}
      {...props}
    />,
  );
}

describe("配置列表", () => {
  it("空列表给一句能看懂的空态", () => {
    renderList();
    expect(screen.getByText("还没有配置")).toBeTruthy();
  });

  it("每行显示名称、同步状态与同步时间", () => {
    renderList({ profiles: [profile({})], activeId: "p1" });
    expect(screen.getByText("配置一")).toBeTruthy();
    const row = screen.getByRole("button", { name: "配置一" });
    expect(row.textContent).toMatch(/已同步 · \d{4}-\d{2}-\d{2} \d{2}:\d{2}/);
    expect(row.getAttribute("aria-current")).toBe("true");
  });

  /// 失败时行里的时刻是上一次成功的时刻，标签点明它，免得读成失败时间。
  it("同步失败的配置：时间前标出是上次成功", () => {
    renderList({
      profiles: [profile({ sync_state: "failed", sync_error: "连不上订阅服务器" })],
      activeId: "p1",
    });
    const row = screen.getByRole("button", { name: "配置一" });
    expect(row.textContent).toMatch(
      /上次同步失败 · 上次成功 \d{4}-\d{2}-\d{2} \d{2}:\d{2}/,
    );
  });

  it("链接失效的配置：时间同样标出是上次成功", () => {
    renderList({
      profiles: [profile({ sync_state: "unauthorized" })],
      activeId: "p1",
    });
    const row = screen.getByRole("button", { name: "配置一" });
    expect(row.textContent).toMatch(/链接已失效 · 上次成功 /);
  });

  it("同名配置多带一个创建时间来区分", () => {
    const fileProfile = (id: string, name: string, created: number) =>
      profile({
        id,
        name,
        source: { kind: "file", path: `profiles/${id}/raw.json`, name: "a.json" },
        sync_state: "never",
        last_synced_at: null,
        created_at: created,
      });
    renderList({
      profiles: [
        fileProfile("p1", "同名", 1_763_000_000_000),
        fileProfile("p2", "同名", 1_763_100_000_000),
        profile({ id: "p3", name: "独一份" }),
      ],
      activeId: "p1",
    });

    const rows = screen.getAllByRole("button", { name: "同名" });
    expect(rows).toHaveLength(2);
    // 两行同名：创建时间顶在最前面，两行因此不一样。
    expect(rows[0].textContent).toMatch(/同名建于 \d{2}-\d{2} \d{2}:\d{2} · 配置文件不参与同步/);
    expect(rows[1].textContent).toMatch(/同名建于 \d{2}-\d{2} \d{2}:\d{2} · 配置文件不参与同步/);
    expect(rows[0].textContent).not.toBe(rows[1].textContent);
    // 名字不重复的那条不带创建时间，行保持原来那么短。
    expect(screen.getByRole("button", { name: "独一份" }).textContent).toMatch(
      /独一份已同步/,
    );
  });

  it("本地文件没有刷新入口", () => {
    renderList({
      profiles: [
        profile({
          source: { kind: "file", path: "profiles/p1/raw.json", name: "a.json" },
          sync_state: "never",
          last_synced_at: null,
        }),
      ],
      activeId: "p1",
    });
    expect(screen.queryByRole("button", { name: /刷新/ })).toBeNull();
  });

  it("点刷新把这条配置交给后端", () => {
    const onRefresh = vi.fn(async () => {});
    renderList({ profiles: [profile({})], activeId: "p1", onRefresh });
    fireEvent.click(screen.getByRole("button", { name: "刷新 配置一" }));
    expect(onRefresh).toHaveBeenCalledWith("p1");
  });

  it("刷新中图标转圈，结束恢复", async () => {
    let finish!: () => void;
    const onRefresh = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          finish = resolve;
        }),
    );
    renderList({ profiles: [profile({})], activeId: "p1", onRefresh });
    const button = screen.getByRole("button", { name: "刷新 配置一" });

    fireEvent.click(button);
    await waitFor(() => expect(button.className).toContain("is-spinning"));
    expect(button.getAttribute("aria-busy")).toBe("true");
    expect((button as HTMLButtonElement).disabled).toBe(true);

    finish();
    await waitFor(() => expect(button.className).not.toContain("is-spinning"));
  });

  it("点击一行会把它选为当前", () => {
    const onSelect = vi.fn();
    renderList({
      profiles: [profile({ id: "p2", name: "配置二" })],
      onSelect,
    });
    fireEvent.click(screen.getByRole("button", { name: "配置二" }));
    expect(onSelect).toHaveBeenCalledWith("p2");
  });

  it("双击名称就地改名，回车交给后端", () => {
    const onRename = vi.fn();
    renderList({ profiles: [profile({})], activeId: "p1", onRename });

    fireEvent.doubleClick(screen.getByText("配置一"));
    const input = screen.getByLabelText("配置名称") as HTMLInputElement;
    expect(input.value).toBe("配置一");

    fireEvent.change(input, { target: { value: "新名字" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onRename).toHaveBeenCalledWith("p1", "新名字");
  });

  it("更多菜单里的重命名进入编辑", () => {
    renderList({ profiles: [profile({})], activeId: "p1" });
    fireEvent.click(screen.getByRole("button", { name: "更多操作 配置一" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "重命名" }));
    expect(screen.getByLabelText("配置名称")).toBeTruthy();
  });

  it("更多菜单里的编辑信息在重命名与删除之间，点它交给上层", () => {
    const onEdit = vi.fn();
    renderList({ profiles: [profile({})], activeId: "p1", onEdit });

    fireEvent.click(screen.getByRole("button", { name: "更多操作 配置一" }));
    const items = screen
      .getAllByRole("menuitem")
      .map((item) => item.textContent);
    expect(items).toEqual(["重命名", "编辑信息", "删除"]);

    fireEvent.click(screen.getByRole("menuitem", { name: "编辑信息" }));
    expect(onEdit).toHaveBeenCalledWith("p1");
    // 点了菜单项就收起菜单，不留一个悬在行上的浮层。
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("本地文件没有编辑信息这一项", () => {
    renderList({
      profiles: [
        profile({
          source: { kind: "file", path: "profiles/p1/raw.json", name: "a.json" },
          sync_state: "never",
          last_synced_at: null,
        }),
      ],
      activeId: "p1",
    });
    fireEvent.click(screen.getByRole("button", { name: "更多操作 配置一" }));
    expect(
      screen
        .getAllByRole("menuitem")
        .map((item) => item.textContent),
    ).toEqual(["重命名", "删除"]);
  });

  it("删除要先确认，并且写清后果", () => {
    const onDelete = vi.fn();
    renderList({ profiles: [profile({})], activeId: "p1", onDelete });

    fireEvent.click(screen.getByRole("button", { name: "更多操作 配置一" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "删除" }));
    const confirm = screen.getByRole("group", { name: "确认删除 配置一" });
    expect(confirm.textContent).toContain("本机副本");
    expect(onDelete).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "确认删除" }));
    expect(onDelete).toHaveBeenCalledWith("p1");
  });

  it("按 Esc 放弃改名，失焦也不会偷偷保存", () => {
    const onRename = vi.fn();
    renderList({ profiles: [profile({})], activeId: "p1", onRename });

    fireEvent.doubleClick(screen.getByText("配置一"));
    const input = screen.getByLabelText("配置名称");
    fireEvent.change(input, { target: { value: "改了一半" } });
    fireEvent.keyDown(input, { key: "Escape" });
    fireEvent.blur(input);
    expect(onRename).not.toHaveBeenCalled();
  });

  it("取消删除不会触发回调", () => {
    const onDelete = vi.fn();
    renderList({ profiles: [profile({})], activeId: "p1", onDelete });

    fireEvent.click(screen.getByRole("button", { name: "更多操作 配置一" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "删除" }));
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(onDelete).not.toHaveBeenCalled();
    expect(screen.queryByRole("group", { name: "确认删除 配置一" })).toBeNull();
  });

  it("同步状态各有自己的文案", () => {
    expect(syncLabel("ok")).toBe("已同步");
    expect(syncLabel("failed")).toBe("上次同步失败");
    expect(syncLabel("unauthorized")).toBe("链接已失效");
    expect(syncLabel("never")).toBe("配置文件不参与同步");
  });

  it("左栏底部有设置入口", () => {
    const onOpenSettings = vi.fn();
    renderList({ onOpenSettings });
    fireEvent.click(screen.getByRole("button", { name: "设置" }));
    expect(onOpenSettings).toHaveBeenCalled();
  });

  // jsdom 没有排版：行的位置和浮层高度都得喂进去，才量得出浮层贴在哪。
  describe("浮层贴在行上，不占行位置", () => {
    const ROW_WIDTH = 208;
    const LAYER_HEIGHT = 110;
    let row: { top: number; bottom: number };

    beforeEach(() => {
      row = { top: 100, bottom: 140 };
      vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(
        function (this: Element) {
          return {
            top: row.top,
            bottom: row.bottom,
            left: 16,
            right: 16 + ROW_WIDTH,
            width: ROW_WIDTH,
            height: row.bottom - row.top,
            x: 16,
            y: row.top,
            toJSON: () => ({}),
          } as DOMRect;
        },
      );
      vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(
        LAYER_HEIGHT,
      );
    });

    afterEach(() => {
      vi.restoreAllMocks();
    });

    function renderTwo() {
      renderList({
        profiles: [
          profile({ id: "p1", name: "配置一" }),
          profile({ id: "p2", name: "配置二" }),
        ],
        activeId: "p1",
      });
    }

    function openMenu() {
      renderTwo();
      fireEvent.click(screen.getByRole("button", { name: "更多操作 配置一" }));
      return screen.getByRole("menu");
    }

    function openConfirm() {
      openMenu();
      fireEvent.click(screen.getByRole("menuitem", { name: "删除" }));
      return screen.getByRole("group", { name: "确认删除 配置一" });
    }

    it("更多菜单贴着行的下方，宽度与行对齐", () => {
      const menu = openMenu();
      expect(menu.style.top).toBe("144px");
      expect(menu.style.left).toBe("16px");
      expect(menu.style.width).toBe("208px");
    });

    it("下方放不下就翻到行的上方", () => {
      row = { top: 700, bottom: 740 };
      const menu = openMenu();
      expect(menu.style.top).toBe("586px");
    });

    it("列表一滚就收起，不留一个停在别行上的浮层", () => {
      openMenu();
      fireEvent.scroll(window);
      expect(screen.queryByRole("menu")).toBeNull();
    });

    it("删除确认同样浮在行下方，不把后面的行推下去", () => {
      const confirm = openConfirm();
      expect(confirm.style.top).toBe("144px");
      expect(confirm.style.left).toBe("16px");
      expect(confirm.style.width).toBe("208px");
    });

    it("两个浮层共用一个位置：开别行的菜单就收起确认", () => {
      openConfirm();
      fireEvent.click(screen.getByRole("button", { name: "更多操作 配置二" }));
      expect(screen.queryByRole("group", { name: "确认删除 配置一" })).toBeNull();
      expect(screen.getByRole("menu")).toBeTruthy();
    });

    it("点浮层外收起删除确认", () => {
      openConfirm();
      fireEvent.mouseDown(document.body);
      expect(screen.queryByRole("group", { name: "确认删除 配置一" })).toBeNull();
    });
  });
});
