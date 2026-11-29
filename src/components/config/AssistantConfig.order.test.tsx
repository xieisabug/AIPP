import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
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
    mockInvokeHandler("get_assistants", () => assistants);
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

it("should synchronize both open lists while preserving group slots, filtered assistants and selection", async () => {
    const { save, changeShape } = setup(1440);
    const list = await screen.findByRole("navigation", { name: "助手列表" });
    const butler = screen.getByRole("navigation", { name: "管家联系人" });
    const first = within(list).getByRole("button", { name: "写作" });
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

it.each([390, 1000])("should keep sorting and detail navigation accessible at %ipx", async width => {
    setup(width);
    if (width === 1000) fireEvent.click(await screen.findByRole("button", { name: /^选择助手/ }));
    const list = await screen.findByRole("navigation", { name: "助手列表" });
    const handle = within(list).getByRole("button", { name: "调整顺序：翻译" });
    await waitFor(() => expect(handle).toBeEnabled());
    fireEvent.keyDown(handle, { key: "ArrowUp" });
    expect(orderIn(list)).toEqual(["assistant:2", "assistant:1", "assistant:3"]);
    fireEvent.click(within(list).getByRole("button", { name: "翻译" }));
    expect(await screen.findByText("配置 翻译")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: width === 1000 ? /^选择助手/ : "返回列表" }));
    const reopened = await screen.findByRole("navigation", { name: "助手列表" });
    await waitFor(() => expect(orderIn(reopened)[0]).toBe("assistant:2"));
});
