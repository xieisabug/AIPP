import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import MobileTurnSheet from "./MobileTurnSheet";

describe("MobileTurnSheet", () => {
    const sampleTurns = Array.from({ length: 15 }, (_, index) => ({
        id: 100 + index,
        preview: `第 ${index + 1} 个提问：测试轮次内容 ${index + 1}`,
    }));

    it("should render all turns and invoke onSelect when choosing a turn", () => {
        const onOpenChange = vi.fn();
        const onSelect = vi.fn();
        render(
            <MobileTurnSheet
                open={true}
                onOpenChange={onOpenChange}
                turns={sampleTurns}
                activeTurnId={102}
                onSelect={onSelect}
            />,
        );

        expect(screen.getByText("对话轮次（共 15 轮）")).toBeTruthy();
        const items = screen.getAllByRole("listitem");
        expect(items).toHaveLength(15);
        expect(items[2].getAttribute("aria-current")).toBe("true");

        fireEvent.click(items[10]);
        expect(onOpenChange).toHaveBeenCalledWith(false);
        expect(onSelect).toHaveBeenCalledWith(110);
    });

    it("should filter long conversation turns by keyword or turn number", () => {
        render(
            <MobileTurnSheet
                open={true}
                onOpenChange={vi.fn()}
                turns={sampleTurns}
                activeTurnId={null}
                onSelect={vi.fn()}
            />,
        );

        const searchInput = screen.getByLabelText("筛选轮次");
        fireEvent.change(searchInput, { target: { value: "内容 14" } });
        const items = screen.getAllByRole("listitem");
        expect(items).toHaveLength(1);
        expect(items[0].textContent).toContain("内容 14");
    });
});
