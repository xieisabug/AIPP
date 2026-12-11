import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ButlerMemory } from "@/data/ButlerMemory";
import ButlerMemoryPanel from "./ButlerMemoryPanel";

const api = vi.hoisted(() => ({
    listButlerMemories: vi.fn(), updateButlerMemory: vi.fn(), deleteButlerMemory: vi.fn(),
    getButlerMemorySource: vi.fn(), onButlerMemoryChanged: vi.fn(), undoProactiveMemory: vi.fn(),
    listMemoryTidyLogs: vi.fn(), undoMemoryTidyLog: vi.fn(), runMemoryTidy: vi.fn(),
}));
vi.mock("@/services/butlerMemoryService", () => api);
vi.mock("./proactiveApi", () => ({
    undoProactiveMemory: api.undoProactiveMemory,
    listMemoryTidyLogs: api.listMemoryTidyLogs,
    undoMemoryTidyLog: api.undoMemoryTidyLog,
    runMemoryTidy: api.runMemoryTidy,
}));

function memory(patch: Partial<ButlerMemory>): ButlerMemory {
    return {
        id: 1, content: "用户希望回答先给结论", scope_type: "assistant", scope_id: 2, author_assistant_id: 2,
        source_message_id: 11, source_group_id: null, source_group_seq: null, revision: 1,
        created_at: Date.UTC(2026, 10, 9), updated_at: Date.UTC(2026, 10, 9), ...patch,
    };
}

const own = memory({});
const shared = memory({ id: 2, content: "所有回答使用中文", scope_type: "global", scope_id: null, revision: 3 });

beforeEach(() => {
    api.listButlerMemories.mockResolvedValue([own, shared]);
    api.onButlerMemoryChanged.mockResolvedValue(() => {});
    api.listMemoryTidyLogs.mockResolvedValue([]);
    api.runMemoryTidy.mockResolvedValue("已整理 1 条冗余记忆");
    api.undoMemoryTidyLog.mockResolvedValue(undefined);
});

afterEach(() => {
    cleanup();
    vi.clearAllMocks();
});

const item = (text: string) => screen.getByText(text).closest("li") as HTMLElement;

describe("ButlerMemoryPanel", () => {
    it("should label proactive memories and undo only the version being displayed", async () => {
        api.listButlerMemories.mockResolvedValueOnce([{...own,origin:"proactive",revision:7}]);
        render(<ButlerMemoryPanel conversationId={20} scope="assistant" />);
        expect(await screen.findByText("管家整理")).toBeInTheDocument();
        fireEvent.click(screen.getByRole("button",{name:"撤销这次整理"}));
        await waitFor(()=>expect(api.undoProactiveMemory).toHaveBeenCalledWith(own.id,7));
    });
    it("should group own and global memories when loaded for a conversation", async () => {
        render(<ButlerMemoryPanel conversationId={20} scope="assistant" />);
        expect(await screen.findByText("用户希望回答先给结论")).toBeInTheDocument();
        expect(api.listButlerMemories).toHaveBeenCalledWith(20);
        expect(within(screen.getByRole("region", { name: "该助手的记忆" })).getByText("用户希望回答先给结论")).toBeInTheDocument();
        expect(within(screen.getByRole("region", { name: "全局记忆" })).getByText("所有回答使用中文")).toBeInTheDocument();
    });

    it("should save an edit with the revision it was read at", async () => {
        api.updateButlerMemory.mockResolvedValue({ ...shared, content: "回答使用简体中文", revision: 4 });
        render(<ButlerMemoryPanel conversationId={20} scope="assistant" />);
        await screen.findByText("所有回答使用中文");
        fireEvent.click(within(item("所有回答使用中文")).getByRole("button", { name: "修改记忆 #2" }));
        fireEvent.change(screen.getByLabelText("编辑记忆 #2"), { target: { value: " 回答使用简体中文 " } });
        fireEvent.click(screen.getByRole("button", { name: "保存" }));
        await waitFor(() => expect(api.updateButlerMemory).toHaveBeenCalledWith(2, "回答使用简体中文", 3));
        await waitFor(() => expect(screen.queryByLabelText("编辑记忆 #2")).not.toBeInTheDocument());
        expect(api.listButlerMemories).toHaveBeenCalledTimes(2);
    });

    it("should count characters like the backend when the draft contains emoji", async () => {
        render(<ButlerMemoryPanel conversationId={20} scope="assistant" />);
        await screen.findByText("所有回答使用中文");
        fireEvent.click(within(item("所有回答使用中文")).getByRole("button", { name: "修改记忆 #2" }));
        const editor = screen.getByLabelText("编辑记忆 #2");
        // 300 个 emoji 是 600 个 UTF-16 单元，但后端按字符算正好 300 字，可以保存。
        fireEvent.change(editor, { target: { value: "👍".repeat(300) } });
        expect(screen.getByText("300 / 300")).toBeInTheDocument();
        expect(screen.getByRole("button", { name: "保存" })).toBeEnabled();
        fireEvent.change(editor, { target: { value: "👍".repeat(301) } });
        expect(screen.getByText("301 / 300")).toBeInTheDocument();
        expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
    });

    it("should delete only after confirmation and show the underlying error when it fails", async () => {
        api.deleteButlerMemory.mockRejectedValue("记忆 #1 已被修改（当前版本 2），请重新读取后再操作");
        render(<ButlerMemoryPanel conversationId={20} scope="assistant" />);
        await screen.findByText("用户希望回答先给结论");
        fireEvent.click(within(item("用户希望回答先给结论")).getByRole("button", { name: "删除记忆 #1" }));
        expect(api.deleteButlerMemory).not.toHaveBeenCalled();
        fireEvent.click(screen.getByRole("button", { name: "确认删除" }));
        await waitFor(() => expect(api.deleteButlerMemory).toHaveBeenCalledWith(1, 1));
        expect(await screen.findByRole("alert")).toHaveTextContent("删除记忆 #1 失败：记忆 #1 已被修改");
    });

    it("should show where a memory came from and when the source was deleted", async () => {
        api.getButlerMemorySource.mockResolvedValueOnce({ status: "available", label: "与小A的私聊", text: "记住，回答先给结论", truncated: false })
            .mockResolvedValueOnce({ status: "deleted", label: null, text: null, truncated: false });
        render(<ButlerMemoryPanel conversationId={20} scope="assistant" />);
        await screen.findByText("用户希望回答先给结论");
        fireEvent.click(within(item("用户希望回答先给结论")).getByRole("button", { name: "查看来源" }));
        expect(await screen.findByText("记住，回答先给结论")).toBeInTheDocument();
        expect(screen.getByText("来源：与小A的私聊")).toBeInTheDocument();
        fireEvent.click(within(item("所有回答使用中文")).getByRole("button", { name: "查看来源" }));
        expect(await screen.findByText("原消息已删除，记忆仍然保留")).toBeInTheDocument();
    });

    it("should explain a load failure with the conversation id", async () => {
        api.listButlerMemories.mockRejectedValue("会话 #40 不是管家会话，没有长期记忆");
        render(<ButlerMemoryPanel conversationId={40} scope="assistant" />);
        expect(await screen.findByRole("alert")).toHaveTextContent("读取记忆失败（会话 40）：会话 #40 不是管家会话");
    });

    it("should show a single empty state when there are no memories in a group", async () => {
        api.listButlerMemories.mockResolvedValue([]);
        render(<ButlerMemoryPanel conversationId={50} scope="group" />);
        expect(await screen.findByText("还没有记忆")).toBeInTheDocument();
        expect(screen.getByText(/大家记住/, { selector: "p.max-w-xs" })).toBeInTheDocument();
        expect(screen.queryByRole("region")).not.toBeInTheDocument();
    });

    it("should display multiple linked sources when a merged memory has multiple provenance messages", async () => {
        api.getButlerMemorySource.mockResolvedValueOnce({
            status: "available",
            label: "私聊 A",
            text: "第一条原话",
            truncated: false,
            sources: [
                { status: "available", label: "私聊 A", text: "第一条原话", truncated: false },
                { status: "available", label: "私聊 B", text: "第二条原话", truncated: false },
            ],
        });
        render(<ButlerMemoryPanel conversationId={20} scope="assistant" />);
        await screen.findByText("用户希望回答先给结论");
        fireEvent.click(within(item("用户希望回答先给结论")).getByRole("button", { name: "查看来源" }));
        expect(await screen.findByText("来源 1：私聊 A")).toBeInTheDocument();
        expect(screen.getByText("第一条原话")).toBeInTheDocument();
        expect(screen.getByText("来源 2：私聊 B")).toBeInTheDocument();
        expect(screen.getByText("第二条原话")).toBeInTheDocument();
    });

    it("should trigger manual memory tidy and allow undoing a tidy log entry", async () => {
        api.listMemoryTidyLogs.mockResolvedValue([
            {
                id: 9,
                scope_type: "assistant",
                scope_id: 2,
                action: "forget",
                reason: "临时日程已过期",
                before_contents: ["周三下午开会"],
                after_content: null,
                created_at: Date.UTC(2026, 11, 11),
                undone_at: null,
                can_undo: true,
            },
        ]);
        render(<ButlerMemoryPanel conversationId={20} assistantId={2} scope="assistant" />);
        await screen.findByText("用户希望回答先给结论");

        fireEvent.click(screen.getByRole("button", { name: "整理记忆" }));
        await waitFor(() => expect(api.runMemoryTidy).toHaveBeenCalledWith("assistant", 2));
        expect(await screen.findByRole("status")).toHaveTextContent("已整理 1 条冗余记忆");

        fireEvent.click(screen.getByRole("button", { name: "整理记录" }));
        expect(await screen.findByText("原因：临时日程已过期")).toBeInTheDocument();
        fireEvent.click(screen.getByRole("button", { name: "撤销" }));
        await waitFor(() => expect(api.undoMemoryTidyLog).toHaveBeenCalledWith(9));
    });
});
