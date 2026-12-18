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
    id, label: ["开发", "测试", "研发群"][index], unread: false, pending: false,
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
    expect(screen.getByRole("button", { name })).toHaveAttribute("aria-expanded", "false");
}
function drag(id: string, target: () => Element) {
    const contact = screen.getByRole("button", { name: id });
    const list = contact.closest("[data-sort-list]")!;
    Object.assign(contact, { setPointerCapture: vi.fn() });
    Object.assign(list, { setPointerCapture: vi.fn() });
    fireEvent.pointerDown(contact, { pointerType: "mouse", button: 0, isPrimary: true, pointerId: 5 });
    fireEvent.pointerMove(contact, { pointerId: 5, clientY: 10 });
    const hit = vi.spyOn(document, "elementFromPoint").mockReturnValue(target());
    try {
        fireEvent.pointerMove(list, { pointerId: 5, clientY: 15 });
        fireEvent.pointerUp(list, { pointerId: 5, clientY: 15 });
    } finally { hit.mockRestore(); }
}

it("previews row sorting without a handle, cancels on Escape and saves only on drop", async () => {
    const save = vi.fn();
    mockInvokeHandler("save_butler_contact_order", save);
    render(directory);
    const contact = await screen.findByRole("button", { name: "assistant:2" });
    expect(screen.queryByRole("button", { name: /^调整顺序/ })).toBeNull();
    const list = contact.closest("[data-sort-list]")!;
    const order = () => Array.from(list.querySelectorAll<HTMLElement>("[data-butler-sort-id]"), row => row.dataset.butlerSortId);
    Object.assign(contact, { setPointerCapture: vi.fn() });
    Object.assign(list, { setPointerCapture: vi.fn() });
    const target = screen.getByText("assistant:1");
    const hit = vi.spyOn(document, "elementFromPoint").mockReturnValue(target);
    try {
        for (const cancel of [true, false]) {
            fireEvent.pointerDown(contact, { pointerType: "mouse", button: 0, isPrimary: true, pointerId: 6, clientY: 60 });
            fireEvent.pointerMove(contact, { pointerId: 6, clientY: 58 });
            expect(document.querySelector("[data-contact-drag-preview]")).toBeNull();
            fireEvent.pointerMove(contact, { pointerId: 6, clientY: 0 });
            expect(document.querySelector("[data-contact-drag-preview]")).toHaveTextContent("assistant:2");
            expect(order()).toEqual(["assistant:2", "assistant:1"]);
            expect(save).not.toHaveBeenCalled();
            if (cancel) fireEvent.keyDown(window, { key: "Escape" });
            fireEvent.pointerUp(list, { pointerId: 6, clientY: 0 });
            expect(document.querySelector("[data-contact-drag-preview]")).toBeNull();
            if (cancel) expect(order()).toEqual(["assistant:1", "assistant:2"]);
        }
        await waitFor(() => expect(save).toHaveBeenCalledWith({ order: ["assistant:2", "assistant:1", "group:1"] }));
        expect(save).toHaveBeenCalledTimes(1);
    } finally { hit.mockRestore(); }
});

it("should fade in a collapsed folder at full height without revealing members or counts", async () => {
    const contacts = [{ ...rows[0], unread: true, pending: true }, rows[1]];
    render(<ContactDirectory rows={contacts} onCreateGroup={vi.fn()} renderAddAssistant={() => null}/>);
    const create = screen.getByRole("button", { name: "新建分组" });
    await waitFor(() => expect(create).toBeEnabled());
    expect(await screen.findByText("assistant:1")).toBeInTheDocument();
    fireEvent.click(create);
    fireEvent.change(screen.getByLabelText("分组名称"), { target: { value: "研发" } });
    fireEvent.click(screen.getByRole("checkbox", { name: "开发" }));
    fireEvent.click(screen.getByRole("button", { name: "创建并移入" }));

    const folder = screen.getByRole("button", { name: "研发" });
    expect(folder).toHaveAttribute("aria-expanded", "false");
    expect(folder).toHaveTextContent(/^研发$/);
    expect(folder.querySelector('[aria-label="待处理"]')).toBeInTheDocument();
    expect(folder.querySelector('[aria-label="未读"]')).toBeInTheDocument();
    const row = folder.closest<HTMLElement>("[data-butler-sort-id]")!;
    expect(row.style.height).not.toBe("0px");
    expect(row.style.opacity).toBe("0");
    expect(screen.queryByText("assistant:1")).toBeNull();
    await waitFor(() => expect(saved.folders[0].name).toBe("研发"));
    fireEvent.click(folder);
    expect(await screen.findByText("assistant:1")).toBeInTheDocument();
});

it("should put a contact into a collapsed folder and drag it out even when no loose contacts remain", async () => {
    const view = render(directory);
    await createFolder("研发", "开发");
    const folder = screen.getByRole("button", { name: "研发" });
    drag("assistant:2", () => folder);
    await waitFor(() => expect(saved.folders[0].members).toEqual(["assistant:1", "assistant:2"]));
    expect(folder).toHaveAttribute("aria-expanded", "true");
    expect(folder).toHaveTextContent(/^研发$/);
    drag("assistant:1", () => screen.getByText("移出分组"));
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
    fireEvent.click(screen.getByRole("button", { name: "项目甲" }));
    drag("assistant:1", () => screen.getByRole("button", { name: "项目乙" }));
    await waitFor(() => expect(saved.folders.map(f => f.members)).toEqual([["assistant:1"], []]));
    fireEvent.click(screen.getByRole("button", { name: "群聊" }));
    await createFolder("讨论", "研发群");
    fireEvent.click(screen.getByRole("button", { name: "讨论" }));
    expect(saved.folders[0].members).toEqual(["group:1"]);
    expect(screen.queryByRole("button", { name: "项目甲" })).toBeNull();
    saved = { ...saved, stars: ["group:1"] };
    await act(() => emit("feature_config_changed", {}));
    fireEvent.click(await screen.findByRole("button", { name: "特别关心" }));
    expect(screen.getAllByText("group:1")).toHaveLength(2);
});

function renderContactMenu() {
    const contact = { ...rows[0], render: (menu: React.ReactNode) => <ContextMenu>
        <ContextMenuTrigger>开发</ContextMenuTrigger>
        <ContextMenuContent>{menu}</ContextMenuContent>
    </ContextMenu> };
    render(<nav><ContactDirectory rows={[contact]} onCreateGroup={vi.fn()} renderAddAssistant={() => null}/></nav>);
}

it.each([false, true])("separates new folder only when move options exist (has folders: %s)", async hasFolders => {
    if (hasFolders) saved.folders.push({ id: "dev", kind: "assistant", name: "开发组", members: [] });
    renderContactMenu();
    fireEvent.contextMenu(await screen.findByText("开发"));
    fireEvent.keyDown(await screen.findByText("移动到"), { key: "ArrowRight" });
    const create = await screen.findByRole("menuitem", { name: "新建分组" });
    if (hasFolders) {
        expect(create.previousElementSibling).toHaveAttribute("role", "separator");
        expect(create.previousElementSibling?.previousElementSibling).toHaveTextContent("开发组");
    } else {
        expect(create.previousElementSibling).toBeNull();
    }
});

it("should let the context menu receive clicks without starting a row drag", async () => {
    renderContactMenu();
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
    fireEvent.keyDown(screen.getByRole("button", { name: "研发" }), { key: "ArrowDown", altKey: true });
    await waitFor(() => expect(saved.folders.map(f => f.name)).toEqual(["产品", "研发"]));
    expect(saved.folders[0].members).toEqual(["assistant:1"]);
    fireEvent.click(screen.getByRole("button", { name: "新建分组" }));
    fireEvent.change(screen.getByLabelText("分组名称"), { target: { value: " 研发 " } });
    expect(screen.getByRole("alert")).toHaveTextContent("分组名称已使用");
    expect(screen.getByRole("button", { name: "创建" })).toBeDisabled();
});
