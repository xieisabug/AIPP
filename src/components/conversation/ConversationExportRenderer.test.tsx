import { act } from "react";
import { describe, expect, it } from "vitest";
import { renderSingleMessageExportContent } from "./ConversationExportRenderer";

describe("export image rendering", () => {
    it("should preserve embedded raster images while rejecting script URLs", async () => {
        const container = document.createElement("div");
        const png = "data:image/png;base64,iVBORw0KGgo=";
        let root: ReturnType<typeof renderSingleMessageExportContent> | undefined;
        await act(async () => {
            root = renderSingleMessageExportContent(
                container,
                `![embedded](${png})\n\n[unsafe](javascript:alert%281%29)`,
                "user",
            );
        });
        expect(container.querySelector("img")?.getAttribute("src")).toBe(png);
        expect(container.querySelector("a")?.getAttribute("href")).not.toContain("javascript:");
        await act(async () => {
            root?.unmount();
        });
    });

    it("should preserve borders, padding, and themed header fill on right-aligned GFM table columns", async () => {
        const container = document.createElement("div");
        const markdown = [
            "截至 2026 年 12 月 2 日，参考 [苹果官方功耗表](https://support.apple.com/mac-mini)。",
            "",
            "| 型号 | 开机闲置 | 最大功耗 | 连续闲置 30 天 |",
            "| :--- | ---: | ---: | ---: |",
            "| M6 | 4 W | 70 W | 约 2.9 度电 |",
        ].join("\n");

        let root: ReturnType<typeof renderSingleMessageExportContent> | undefined;
        await act(async () => {
            root = renderSingleMessageExportContent(container, markdown, "response");
        });

        // Standard response bubble should not show the redundant "回复" badge
        expect(container.textContent).not.toContain("回复");

        // Link should use real MarkdownLink styling with inline SVG icon
        const link = container.querySelector("a.aipp-markdown-link");
        expect(link).not.toBeNull();
        expect(link?.querySelector("svg")).not.toBeNull();

        // Right-aligned table headers and cells must retain border, padding, and header background
        const headers = Array.from(container.querySelectorAll("th"));
        expect(headers).toHaveLength(4);
        const rightHeader = headers[3];
        expect(rightHeader.style.textAlign).toBe("right");
        expect(rightHeader.style.padding).toBe("8px 12px");
        expect(rightHeader.style.border).toContain("1px solid");
        expect(rightHeader.style.backgroundColor).toBeTruthy();

        const cells = Array.from(container.querySelectorAll("td"));
        const rightCell = cells[3];
        expect(rightCell.style.textAlign).toBe("right");
        expect(rightCell.style.padding).toBe("8px 12px");
        expect(rightCell.style.border).toContain("1px solid");

        await act(async () => {
            root?.unmount();
        });
    });
});
