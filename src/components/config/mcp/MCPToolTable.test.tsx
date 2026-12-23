import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import MCPToolTable from "./MCPToolTable";

const tools = [
    { id: 1, server_id: 7, tool_name: "search_docs", tool_description: "搜索文档", is_enabled: true, is_auto_run: true,
        parameters: JSON.stringify({ properties: { keyword: { type: "string", description: "查询关键词" } } }) },
    { id: 2, server_id: 7, tool_name: "save", tool_description: "保存文档", is_enabled: false, is_auto_run: false, parameters: null },
];
const props = { tools, busy: false, truncateText: (s: string) => s, onUpdate: async () => {} };

describe("MCPToolTable", () => {
    it("combines search and status filters without applying bulk actions to hidden tools", () => {
        const onSetAll = vi.fn();
        render(<MCPToolTable {...props} onSetAll={onSetAll} />);
        const search = screen.getByRole("searchbox");
        fireEvent.change(search, { target: { value: "DOCS" } });
        expect(screen.queryByText("save")).toBeNull();
        expect(screen.queryByText("全部关闭")).toBeNull();
        fireEvent.click(screen.getByText("已停用"));
        expect(screen.getByText("没有符合条件的工具")).toBeVisible();
        fireEvent.change(search, { target: { value: "保存" } });
        expect(screen.getByText("save")).toBeVisible();
        fireEvent.change(search, { target: { value: "搜索" } });
        fireEvent.click(screen.getByText("清除筛选"));
        expect(search).toHaveValue("");
        fireEvent.click(screen.getByText("全部关闭"));
        expect(onSetAll).toHaveBeenCalledWith(false);
    });

    it("reveals parameters on demand and preserves the other switch on each update", async () => {
        const onUpdate = vi.fn().mockResolvedValue(undefined);
        render(<MCPToolTable {...props} onUpdate={onUpdate} />);
        expect(screen.queryByText("查询关键词")).toBeNull();
        fireEvent.click(screen.getByText("search_docs"));
        expect(screen.getByText("查询关键词")).toBeVisible();
        fireEvent.click(screen.getByRole("switch", { name: "启用 search_docs" }));
        expect(onUpdate).toHaveBeenCalledWith(1, false, true);
        const auto = screen.getByRole("switch", { name: "自动运行 search_docs" });
        await waitFor(() => expect(auto).toBeEnabled());
        fireEvent.click(auto);
        expect(onUpdate).toHaveBeenLastCalledWith(1, true, false);
        await waitFor(() => expect(auto).toBeEnabled());
    });

    it("keeps the grouped Office switch separate and skips bulk actions for builtins", () => {
        render(<MCPToolTable {...props} officeServerId={8} tools={[tools[0], { ...tools[1], server_id: 8 }]} />);
        expect(screen.getByRole("switch", { name: "启用 save" })).toBeVisible();
        expect(screen.queryByRole("switch", { name: "自动运行 save" })).toBeNull();
        expect(screen.queryByText("全部开启")).toBeNull();
    });
});
