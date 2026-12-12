import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { afterEach, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import ButlerSortableList from "@/components/butler/ButlerSortableList";
import { defaultAppearance } from "@/components/butler/butlerAppearance";
import AssistantConfig from "./AssistantConfig";

vi.mock("./AddAssistantDialog", () => ({ default: () => null }));
vi.mock("./assistant/AssistantDialogs", () => ({ AssistantDialogs: () => null }));
vi.mock("./assistant/AssistantFormRenderer", () => ({
    AssistantFormRenderer: ({ currentAssistant }: { currentAssistant: { assistant: { name: string } } }) =>
        <div>配置 {currentAssistant.assistant.name}</div>,
}));

const names = ["写作", "翻译", "写代码"];
const assistants = names.map((name, index) => ({ id: index + 1, name, assistant_type: 0 }));
const initial = ["assistant:1", "group:4", "assistant:2", "assistant:3"];
function setup(width: number) {
    vi.stubGlobal("innerWidth", width);
    let order = initial;
    let shape = "aipp";
    mockInvokeHandler("get_assistants", () => order
        .filter(id => id.startsWith("assistant:"))
        .map(id => assistants[Number(id.split(":")[1]) - 1]));
    mockInvokeHandler("get_assistant", args => ({
        assistant: assistants[Number(args?.assistantId) - 1], model: [], prompts: [], model_configs: [], prompt_params: [],
    }));
    mockInvokeHandler("get_all_feature_config", () => [{
        feature_code: "butler_appearance", key: "butler_appearance_1", value: JSON.stringify({ ...defaultAppearance, shape }),
    }]);
    mockInvokeHandler("get_butler_contact_order", () => order);
    const save = vi.fn(async args => {
        const visible = (args.order as string[]).values();
        order = args.assistantsOnly ? order.map(id => id.startsWith("group:") ? id : visible.next().value!) : args.order;
        await emit("feature_config_changed");
        await emit("assistant_order_changed");
    });
    mockInvokeHandler("save_butler_contact_order", save);
    render(<>
        <AssistantConfig pluginList={[]} navigateTo={() => {}} />
        <nav aria-label="管家联系人"><ButlerSortableList rows={initial.map(id => ({ id, label: id, content: id }))} /></nav>
    </>);
    return { save, changeShape: () => { shape = "blossom"; } };
}

function orderIn(list: HTMLElement) {
    return Array.from(list.querySelectorAll<HTMLElement>("[data-butler-sort-id]"), row => row.dataset.butlerSortId);
}

afterEach(() => { clearAllMockHandlers(); vi.unstubAllGlobals(); });

it("shows controls immediately and lets the user switch before the first detail arrives", async () => {
    vi.stubGlobal("innerWidth", 1440);
    let finishList!: (items: typeof assistants) => void;
    let finishFirst!: () => void;
    mockInvokeHandler("get_assistants", () => new Promise<typeof assistants>(resolve => { finishList = resolve; }));
    mockInvokeHandler("get_assistant", args => {
        const detail = {
            assistant: assistants[Number(args?.assistantId) - 1], model: [], prompts: [], model_configs: [], prompt_params: [],
        };
        if (args?.assistantId === 3) return new Promise(resolve => { finishFirst = () => resolve(detail); });
        return detail;
    });
    render(<AssistantConfig pluginList={[]} navigateTo={() => {}} />);
    const list = screen.getByRole("navigation", { name: "助手列表" });
    const search = within(list).getByRole("searchbox");
    expect(within(list).getByRole("button", { name: "添加助手" })).toBeEnabled();
    expect(within(list).getByRole("button", { name: "导入助手" })).toBeEnabled();
    expect(screen.queryByText("还没有配置助手")).toBeNull();
    fireEvent.change(search, { target: { value: "写" } });
    await waitFor(() => expect(finishList).toBeDefined());
    await act(async () => finishList([assistants[2], assistants[1], assistants[0]]));
    expect(orderIn(list)).toEqual(["assistant:3", "assistant:1"]);
    expect(within(list).getByRole("button", { name: "写代码" })).toHaveAttribute("aria-current", "true");
    expect(screen.queryByText("配置 写代码")).toBeNull();
    fireEvent.click(within(list).getByRole("button", { name: "写作" }));
    expect(await screen.findByText("配置 写作")).toBeVisible();
    await act(async () => finishFirst());
    expect(screen.getByText("配置 写作")).toBeVisible();
    expect(search).toHaveValue("写");
});

it("shares a hover read with selection and invalidates recent details on assistant changes", async () => {
    vi.stubGlobal("innerWidth", 1440);
    mockInvokeHandler("get_assistants", () => assistants);
    let finish!: () => void;
    const read = vi.fn((args?: Record<string, unknown>) => {
        const assistant = assistants[Number(args?.assistantId) - 1];
        const result = { assistant, model: [], prompts: [], model_configs: [], prompt_params: [] };
        if (assistant.id === 2 && !finish) {
            return new Promise(resolve => { finish = () => resolve(result); });
        }
        return result;
    });
    mockInvokeHandler("get_assistant", read);
    render(<AssistantConfig pluginList={[]} navigateTo={() => {}} />);
    await screen.findByText("配置 写作");
    const second = screen.getByRole("button", { name: "翻译" });
    fireEvent.mouseEnter(second);
    await waitFor(() => expect(finish).toBeDefined());
    expect(screen.getByText("配置 写作")).toBeVisible();
    fireEvent.click(second);
    await act(async () => finish());
    expect(await screen.findByText("配置 翻译")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "写作" }));
    await screen.findByText("配置 写作");
    expect(read).toHaveBeenCalledTimes(2);

    await act(async () => emit("assistant_list_changed"));
    await waitFor(() => expect(read).toHaveBeenCalledTimes(3));
    fireEvent.click(second);
    await screen.findByText("配置 翻译");
    expect(read).toHaveBeenCalledTimes(4);
});

it("allows retrying failed list and detail requests without showing an empty state", async () => {
    vi.stubGlobal("innerWidth", 1440);
    mockInvokeHandler("get_assistants", vi.fn().mockRejectedValueOnce(new Error("列表失败")).mockResolvedValue(assistants));
    mockInvokeHandler("get_assistant", vi.fn().mockRejectedValueOnce(new Error("详情失败")).mockResolvedValue({
        assistant: assistants[0], model: [], prompts: [], model_configs: [], prompt_params: [],
    }));
    render(<AssistantConfig pluginList={[]} navigateTo={() => {}} />);
    fireEvent.click(await screen.findByRole("button", { name: "重新加载助手列表" }));
    expect(screen.queryByText("还没有配置助手")).toBeNull();
    fireEvent.click(await screen.findByRole("button", { name: "重试" }));
    expect(await screen.findByText("配置 写作")).toBeVisible();
});

it("renders the saved order and selects its first assistant without a second order request", async () => {
    vi.stubGlobal("innerWidth", 1440);
    const loadOrder = vi.fn(() => []);
    mockInvokeHandler("get_butler_contact_order", loadOrder);
    let ordered = [assistants[2], assistants[0], assistants[1]];
    mockInvokeHandler("get_assistants", () => ordered);
    mockInvokeHandler("get_assistant", args => ({
        assistant: assistants[Number(args?.assistantId) - 1], model: [], prompts: [], model_configs: [], prompt_params: [],
    }));
    render(<AssistantConfig pluginList={[]} navigateTo={() => {}} />);
    const list = await screen.findByRole("navigation", { name: "助手列表" });
    await waitFor(() => expect(orderIn(list)).toEqual(["assistant:3", "assistant:1", "assistant:2"]));
    expect(await screen.findByText("配置 写代码")).toBeVisible();
    expect(loadOrder).not.toHaveBeenCalled();

    ordered = assistants;
    await emit("assistant_order_changed");
    await waitFor(() => expect(orderIn(list)).toEqual(["assistant:1", "assistant:2", "assistant:3"]));
    expect(screen.getByText("配置 写代码")).toBeVisible();
});

it("should synchronize both open lists while preserving group slots, filtered assistants and selection", async () => {
    const { save, changeShape } = setup(1440);
    const list = await screen.findByRole("navigation", { name: "助手列表" });
    const butler = screen.getByRole("navigation", { name: "管家联系人" });
    const first = await within(list).findByRole("button", { name: "写作" });
    await waitFor(() => expect(first.querySelector("[data-avatar-shape]")).toHaveAttribute("data-avatar-shape", "aipp"));
    expect(first.querySelector("[data-avatar-shape]")).toHaveStyle({ width: "32px", height: "32px" });
    expect(within(list).getByRole("button", { name: "翻译" }).querySelector("[data-avatar-shape]")).toHaveAttribute("data-avatar-shape", "pebble");
    const search = within(list).getByRole("searchbox");
    fireEvent.change(search, { target: { value: "写" } });
    fireEvent.keyDown(within(list).getByRole("button", { name: "调整顺序：写代码" }), { key: "ArrowUp" });
    await waitFor(() => expect(save).toHaveBeenCalledWith({ assistantsOnly: true, order: ["assistant:3", "assistant:2", "assistant:1"] }));
    await waitFor(() => expect(orderIn(butler)).toEqual(["assistant:3", "group:4", "assistant:2", "assistant:1"]));
    fireEvent.change(search, { target: { value: "" } });
    changeShape();
    fireEvent.keyDown(within(butler).getByRole("button", { name: "调整顺序：assistant:1" }), { key: "ArrowUp" });
    await waitFor(() => expect(orderIn(list)).toEqual(["assistant:3", "assistant:1", "assistant:2"]));
    expect(first.querySelector("[data-avatar-shape]")).toHaveAttribute("data-avatar-shape", "blossom");
    expect(screen.getByText("配置 写作")).toBeVisible();
});

it("restores the saved order when a move fails without changing the selection", async () => {
    const { save } = setup(1440);
    save.mockRejectedValueOnce(new Error("保存失败"));
    const list = await screen.findByRole("navigation", { name: "助手列表" });
    fireEvent.keyDown(await within(list).findByRole("button", { name: "调整顺序：翻译" }), { key: "ArrowUp" });
    expect(orderIn(list)[0]).toBe("assistant:2");
    await waitFor(() => expect(orderIn(list)[0]).toBe("assistant:1"));
    expect(screen.getByText("配置 写作")).toBeVisible();
});

it.each([390, 1000])("keeps the new order when reopening the list before saving finishes at %ipx", async width => {
    const { save } = setup(width);
    let finish!: () => void;
    save.mockImplementationOnce(() => new Promise<void>(resolve => { finish = resolve; }));
    if (width === 1000) fireEvent.click(await screen.findByRole("button", { name: /^选择助手/ }));
    const list = await screen.findByRole("navigation", { name: "助手列表" });
    const handle = await within(list).findByRole("button", { name: "调整顺序：翻译" });
    await waitFor(() => expect(handle).toBeEnabled());
    fireEvent.keyDown(handle, { key: "ArrowUp" });
    expect(orderIn(list)).toEqual(["assistant:2", "assistant:1", "assistant:3"]);
    fireEvent.click(within(list).getByRole("button", { name: "翻译" }));
    expect(await screen.findByText("配置 翻译")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: width === 1000 ? /^选择助手/ : "返回列表" }));
    const reopened = await screen.findByRole("navigation", { name: "助手列表" });
    expect(orderIn(reopened)[0]).toBe("assistant:2");
    finish();
});
