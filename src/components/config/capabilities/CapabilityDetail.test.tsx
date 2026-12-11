import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import CapabilityDetail, { ManageItem, ManageNote, orderedBlocks, type DetailBlock } from "./CapabilityDetail";

const blocks: DetailBlock[] = [
    { id: "related", title: "相关", content: <p>同类</p> },
    { id: "settings", title: "设置", content: null },
    { id: "intro", title: "简介", content: <p>用途</p> },
    { id: "usage", title: "使用情况", count: 2, content: <p>两个助手</p> },
    { id: "includes", title: "包含", content: false },
];

describe("CapabilityDetail", () => {
    it("keeps the fixed block order and drops empty blocks", () => {
        expect(orderedBlocks(blocks).map((block) => block.id)).toEqual(["intro", "usage", "related"]);
    });

    it("renders header, blocks, info and manage cards", () => {
        const onBack = vi.fn();
        const onDelete = vi.fn();
        const { container } = render(<CapabilityDetail icon={<span />} name="PDF" tagline="读写 PDF" meta="技能 · AIPP Skills" onBack={onBack}
            actions={<button type="button">已安装</button>} blocks={blocks} info={[["版本", "1.0"]]}
            manage={<><ManageItem onClick={onDelete} danger>删除</ManageItem><ManageNote>本地技能没有更新</ManageNote></>} />);
        expect(screen.getByRole("heading", { name: "PDF" })).toBeTruthy();
        expect([...container.querySelectorAll("[data-block]")].map((node) => node.getAttribute("data-block"))).toEqual(["intro", "usage", "related"]);
        expect(screen.getByText("2")).toBeTruthy();
        expect(screen.getByText("1.0")).toBeTruthy();
        fireEvent.click(screen.getByRole("button", { name: "删除" }));
        expect(onDelete).toHaveBeenCalled();
        fireEvent.click(screen.getByRole("button", { name: "返回" }));
        expect(onBack).toHaveBeenCalled();
    });
});
