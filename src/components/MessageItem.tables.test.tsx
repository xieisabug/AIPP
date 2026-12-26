import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { expect, it, vi } from "vitest";
import { AntiLeakageProvider } from "@/contexts/AntiLeakageContext";
import type { Message } from "@/data/Conversation";
import MessageItem from "./MessageItem";

vi.mock("@/hooks/use-platform", () => ({ useIsMobilePlatform: () => false, usePlatform: () => "macos" }));
vi.mock("@/hooks/useDisplayConfig", () => ({ useDisplayConfig: () => ({ isUserMessageMarkdownEnabled: true }) }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: vi.fn() }));

const table = [
    "| 检查项 | 当前状态 | 结果与说明 |",
    "| --- | --- | --- |",
    `| **管理能力** | 已具备 | ${"可查看助手、模型提供商和工具配置。".repeat(15)} |`,
].join("\n");

function chat(content: string, mergedMode: boolean, streaming = false) {
    const message: Message = {
        id: 1,
        conversation_id: 1,
        message_type: "response",
        content,
        attachment_list: [],
        llm_model_id: null,
        created_time: new Date(),
        start_time: new Date(),
        finish_time: new Date(),
        token_count: 0,
        input_token_count: 0,
        output_token_count: 0,
        regenerate: null,
    };
    return (
        <AntiLeakageProvider enabled={false}>
            <MessageItem message={message} mergedMode={mergedMode}
                streamEvent={streaming ? { message_id: 1, message_type: "response", content, is_done: false } : undefined} />
        </AntiLeakageProvider>
    );
}

it("should retain the selected snapshot when a streaming table becomes a closed block", async () => {
    const view = render(chat(table, true, true));
    fireEvent.click(screen.getByRole("button", { name: "全屏预览表格" }));
    const dialog = await screen.findByRole("dialog");
    fireEvent.pointerDown(within(dialog).getByRole("gridcell", { name: "已具备" }), { button: 0 });
    view.rerender(chat(table + "\n| 第二项 | 新增 | 新的说明 |\n\n继续输出", true, true));
    expect(dialog).toBeVisible();
    expect(within(dialog).queryByText("第二项")).toBeNull();
    expect(within(dialog).getByRole("gridcell", { name: "已具备" })).toHaveAttribute("aria-selected", "true");
});

it.each([false, true])("should isolate each desktop chat table when mergedMode is %s", (mergedMode) => {
    render(chat(`${table}\n\n其他检查\n\n${table}`, mergedMode));
    const tables = screen.getAllByRole("table");
    expect(tables).toHaveLength(2);
    for (const element of tables) {
        expect(element.parentElement).toHaveClass("aipp-markdown-table-scroll", "aipp-chat-table");
        expect(element.parentElement).toHaveAttribute("data-no-action-toggle");
        expect(within(element).getByRole("columnheader", { name: "当前状态" })).toBeVisible();
        expect(within(element).getByRole("cell", { name: "已具备" })).toBeVisible();
    }
    expect(tables[0].parentElement).not.toBe(tables[1].parentElement);
    expect(screen.getByText("其他检查").closest(".aipp-markdown-table-scroll")).toBeNull();
});

it.each([false, true])("should preview only the chosen table and restore focus when mergedMode is %s", async mergedMode => {
    const content = `${table}\n\n## 清单\n\n| 编号 | 备注 |\n| --- | --- |\n| 001 | **待办** |\n| 002 | 完成 |`;
    const view = render(chat(content, mergedMode));
    const trigger = screen.getAllByRole("button", { name: "全屏预览表格" })[1];
    fireEvent.click(trigger);
    const dialog = await screen.findByRole("dialog", { name: "清单" });
    const preview = within(dialog);
    expect(preview.getByRole("grid")).toHaveAttribute("aria-readonly", "true");
    expect(preview.getAllByRole("gridcell")).toHaveLength(6);
    expect(preview.queryByText("检查项")).toBeNull();
    expect(dialog.querySelector('[contenteditable="true"]')).toBeNull();
    view.rerender(chat(content.replace("待办", "已修改"), mergedMode));
    expect(preview.getByRole("gridcell", { name: "待办" })).toBeVisible();

    const input = preview.getByRole("textbox", { name: "查找表格内容" });
    fireEvent.keyDown(dialog, { key: "f", metaKey: true });
    expect(input).toHaveFocus();
    fireEvent.change(input, { target: { value: "002" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(preview.getByRole("gridcell", { name: "002" })).toHaveAttribute("aria-selected", "true");
    fireEvent.pointerDown(preview.getByRole("gridcell", { name: "待办" }), { button: 0, shiftKey: true });
    fireEvent.click(preview.getByRole("button", { name: "复制选区" }));
    expect(writeText).toHaveBeenCalledWith("001\t待办\n002\t完成");
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(trigger).toHaveFocus());
    expect(screen.queryByRole("dialog")).toBeNull();
});
