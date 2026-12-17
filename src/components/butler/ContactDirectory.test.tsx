import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { emit } from "@tauri-apps/api/event";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { ContextMenu, ContextMenuContent, ContextMenuTrigger } from "@/components/ui/context-menu";
import ContactDirectory from "./ContactDirectory";
import type { ContactFolder } from "./useContactFolders";

let saved: { folders: ContactFolder[]; stars: string[] };
beforeEach(() => {
    const storage = new Map<string, string>();
    vi.stubGlobal("localStorage", { getItem: (key: string) => storage.get(key) ?? null,
        setItem: (key: string, value: string) => storage.set(key, value), removeItem: (key: string) => storage.delete(key) });
    saved = { folders: [], stars: [] };
    mockInvokeHandler("get_butler_contact_order", () => []);
    mockInvokeHandler("get_butler_contact_folders", () => saved);
    mockInvokeHandler("save_butler_contact_folders", args => {
        expect(args?.expected).toEqual(saved);
        saved = args?.folders as typeof saved;
    });
});
const rows = ["assistant:1", "assistant:2", "group:1"].map((id, index) => ({
    id, label: ["开发", "测试", "研发群"][index], unread: false, working: index === 0, pending: false,
    render: () => <button>{id}</button>,
}));
const directory = <nav><ContactDirectory rows={rows} onCreateGroup={vi.fn()} renderAddAssistant={() => null}/></nav>;
async function createFolder(name: string, member?: string) {
    const create = screen.getByRole("button", { name: "新建分组" });
    expect(create.textContent).toBe("");
    await waitFor(() => expect(create).toBeEnabled());
    fireEvent.click(create);
    fireEvent.change(screen.getByLabelText("分组名称"), { target: { value: name } });
    if (member) fireEvent.click(screen.getByRole("checkbox", { name: member }));
    fireEvent.click(screen.getByRole("button", { name: member ? "创建并移入" : "创建" }));
    await waitFor(() => expect(saved.folders[0]?.name).toBe(name));
}
function drag(label: string, target: () => Element) {
    const handle = screen.getByRole("button", { name: "调整顺序：" + label });
    Object.assign(handle, { setPointerCapture: vi.fn(), hasPointerCapture: () => true });
    fireEvent.pointerDown(handle, { button: 0, isPrimary: true, pointerId: 5 });
    const hit = vi.spyOn(document, "elementFromPoint").mockReturnValue(target());
    try {
        fireEvent.pointerMove(handle, { pointerId: 5 });
        fireEvent.pointerUp(handle, { pointerId: 5 });
    } finally { hit.mockRestore(); }
}

it("should put a contact into a collapsed folder and drag it out even when no loose contacts remain", async () => {
    const view = render(directory);
    await createFolder("研发", "开发");
    const folder = screen.getByRole("button", { name: "研发" });
    expect(folder).toHaveTextContent("1/1");
    fireEvent.click(folder);
    drag("测试", () => folder);
    await waitFor(() => expect(saved.folders[0].members).toEqual(["assistant:1", "assistant:2"]));
    expect(folder).toHaveAttribute("aria-expanded", "true");
    expect(folder).toHaveTextContent("1/2");
    drag("开发", () => screen.getByText("移出分组"));
    await waitFor(() => expect(saved.folders[0].members).toEqual(["assistant:2"]));
    fireEvent.click(folder);
    view.unmount();
    render(directory);
    expect(await screen.findByText("assistant:1")).toBeVisible();
    expect(screen.queryByText("assistant:2")).toBeNull();
    expect(screen.queryByText("未分组")).toBeNull();
});

it("should isolate the tabs, move across folders and restore favorite shortcuts after sync", async () => {
    render(directory);
    await createFolder("项目甲", "开发");
    await createFolder("项目乙");
    drag("开发", () => screen.getByRole("button", { name: "项目乙" }));
    await waitFor(() => expect(saved.folders.map(f => f.members)).toEqual([["assistant:1"], []]));
    fireEvent.click(screen.getByRole("button", { name: "群聊" }));
    await createFolder("讨论", "研发群");
    expect(saved.folders[0].members).toEqual(["group:1"]);
    expect(screen.queryByRole("button", { name: "项目甲" })).toBeNull();
    saved = { ...saved, stars: ["group:1"] };
    await act(() => emit("feature_config_changed", {}));
    fireEvent.click(await screen.findByRole("button", { name: "特别关心" }));
    expect(screen.getAllByText("group:1")).toHaveLength(2);
});

it("should let the context menu receive clicks without starting a row drag", async () => {
    const contact = { ...rows[0], render: (menu: React.ReactNode) => <ContextMenu>
        <ContextMenuTrigger>开发</ContextMenuTrigger>
        <ContextMenuContent>{menu}</ContextMenuContent>
    </ContextMenu> };
    render(<nav><ContactDirectory rows={[contact]} onCreateGroup={vi.fn()} renderAddAssistant={() => null}/></nav>);
    fireEvent.contextMenu(await screen.findByText("开发"));
    const star = await screen.findByText("设为特别关心");
    const capture = vi.fn();
    const wrapper = screen.getByText("开发").closest("[data-butler-sort-id]")!.firstElementChild!;
    Object.assign(wrapper, { setPointerCapture: capture });
    fireEvent.pointerDown(star, { pointerType: "mouse", pointerId: 1, button: 0, isPrimary: true });
    expect(capture).not.toHaveBeenCalled();
    fireEvent.click(star);
    await waitFor(() => expect(saved.stars).toEqual(["assistant:1"]));
});

it("should reorder folders independently and prevent duplicate names", async () => {
    render(directory);
    await createFolder("产品", "开发");
    await createFolder("研发", "测试");
    fireEvent.keyDown(screen.getByRole("button", { name: "调整顺序：研发" }), { key: "ArrowDown" });
    await waitFor(() => expect(saved.folders.map(f => f.name)).toEqual(["产品", "研发"]));
    expect(saved.folders[0].members).toEqual(["assistant:1"]);
    fireEvent.click(screen.getByRole("button", { name: "新建分组" }));
    fireEvent.change(screen.getByLabelText("分组名称"), { target: { value: " 研发 " } });
    expect(screen.getByRole("alert")).toHaveTextContent("分组名称已使用");
    expect(screen.getByRole("button", { name: "创建" })).toBeDisabled();
});
