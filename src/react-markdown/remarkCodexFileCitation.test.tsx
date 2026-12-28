import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import UnifiedMarkdown from "@/components/UnifiedMarkdown";
import { useMarkdownConfig } from "@/hooks/useMarkdownConfig";
import { OPEN_OFFICE_PREVIEW_EVENT } from "@/utils/officeFile";
import {
    findCodexFileCitations,
    replaceCodexFileCitationsWithMarkdownLinks,
    resolveCitationHref,
} from "./remarkCodexFileCitation";

vi.mock("@tauri-apps/plugin-opener", () => ({
    openUrl: vi.fn().mockResolvedValue(undefined),
    openPath: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
    writeText: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("@/hooks/use-platform", () => ({ useIsMobilePlatform: () => false }));
vi.mock("@/components/RustCodeBlock", () => ({
    default: ({ children }: { children: string }) => <pre>{children}</pre>,
}));
vi.mock("@/components/common/LazyImage", () => ({ default: () => null }));

function ChatMarkdown({ text }: { text: string }) {
    const config = useMarkdownConfig({ conversationId: 12 });
    return <UnifiedMarkdown markdownConfig={config}>{text}</UnifiedMarkdown>;
}

describe("remarkCodexFileCitation", () => {
    beforeEach(() => {
        vi.clearAllMocks();
        vi.mocked(invoke).mockResolvedValue("preview-token");
    });

    it("should render workbook citation as clickable local file link with spreadsheet icon and Office preview", async () => {
        const preview = vi.fn();
        window.addEventListener(OPEN_OFFICE_PREVIEW_EVENT, preview, { once: true });

        render(
            <ChatMarkdown
                text='原始调研表：:codex-file-citation{path="C:/Users/admin/Downloads/AIPP 商店选品清单.xlsx" artifact_kind="workbook" purpose="source"}'
            />,
        );

        const link = screen.getByRole("link", { name: "AIPP 商店选品清单.xlsx" });
        expect(link).toHaveAttribute(
            "title",
            "C:/Users/admin/Downloads/AIPP 商店选品清单.xlsx（表格 · 来源）",
        );
        expect(link.querySelector("svg")).toHaveClass("lucide-file-spreadsheet");

        fireEvent.click(link);
        await waitFor(() => expect(preview).toHaveBeenCalledOnce());
        expect(invoke).toHaveBeenCalledWith("handle_office_file_link", {
            path: "C:/Users/admin/Downloads/AIPP 商店选品清单.xlsx",
            conversationId: 12,
            action: "preview",
        });
        expect(preview.mock.calls[0][0].detail).toEqual({
            title: "AIPP 商店选品清单.xlsx",
            extension: "xlsx",
            source: { relayToken: "preview-token" },
            conversationId: 12,
        });
    });

    it("should open the local file context menu when right-clicking a codex citation", async () => {
        render(
            <ChatMarkdown
                text=':codex-file-citation{path="C:/Users/admin/Downloads/AIPP 商店选品清单.xlsx" artifact_kind="workbook" purpose="source"}'
            />,
        );

        fireEvent.contextMenu(screen.getByRole("link", { name: "AIPP 商店选品清单.xlsx" }));
        expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual([
            "打开",
            "使用外部程序打开",
            "打开所在文件夹",
            "复制文件地址",
        ]);
    });

    it("should preserve paths containing underscores and Windows backslashes", async () => {
        vi.mocked(invoke).mockResolvedValue({
            request_id: "linked-file",
            files: [{ title: "a_b_report.md", type: "markdown", content: "# OK", language: "markdown" }],
        });

        render(
            <ChatMarkdown
                text='参考：:codex-file-citation{path="C:\\work_dir\\my_notes\\a_b_report.md" artifact_kind="document" purpose="reference"}'
            />,
        );

        const link = screen.getByRole("link", { name: "a_b_report.md" });
        expect(link.querySelector("svg")).toHaveClass("lucide-file-text");
        fireEvent.click(link);
        expect(await screen.findByRole("dialog", { name: "a_b_report.md" })).toBeVisible();
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("prepare_chat_text_file_preview", {
            path: "C:/work_dir/my_notes/a_b_report.md",
            conversationId: 12,
            language: "markdown",
        }));
    });

    it("should support bracket labels, line ranges, and multiple citations in one paragraph", () => {
        render(
            <ChatMarkdown
                text='详见 :codex-file-citation[选品表]{path="C:/docs/list.xlsx"} 与 :codex-file-citation{path="src/main.rs" start_line="10" end_line="25" purpose="source"}'
            />,
        );

        expect(screen.getByRole("link", { name: "选品表" })).toBeVisible();
        const rsLink = screen.getByRole("link", { name: "main.rs:10-25" });
        expect(rsLink).toBeVisible();
        expect(rsLink.querySelector("svg")).toHaveClass("lucide-code-xml");
    });

    it("should render citations inside GFM tables and list items", () => {
        const md = [
            "| 项目 | 来源 |",
            "| --- | --- |",
            '| 选品 | :codex-file-citation{path="C:/docs/a_b.xlsx" artifact_kind="workbook"} |',
            "",
            '- 列表项：:codex-file-citation{path="./notes/summary.md"}',
        ].join("\n");

        render(<ChatMarkdown text={md} />);
        expect(screen.getByRole("link", { name: "a_b.xlsx" })).toBeVisible();
        expect(screen.getByRole("link", { name: "summary.md" })).toBeVisible();
    });

    it("should leave directives inside inline code and fenced code blocks untouched", () => {
        const md = [
            '行内示例：`:codex-file-citation{path="C:/docs/a.xlsx"}`',
            "",
            "```markdown",
            ':codex-file-citation{path="C:/docs/b.xlsx"}',
            "```",
        ].join("\n");

        render(<ChatMarkdown text={md} />);
        expect(screen.queryByRole("link")).toBeNull();
        expect(screen.getByText(':codex-file-citation{path="C:/docs/a.xlsx"}')).toBeVisible();
        expect(screen.getByText(':codex-file-citation{path="C:/docs/b.xlsx"}')).toBeVisible();
    });

    it("should reject unsafe protocols and keep malformed directives safely as text", () => {
        render(
            <ChatMarkdown
                text='危险：:codex-file-citation{path="javascript:alert(1)"} 未闭合：:codex-file-citation{path="C:/a.xlsx"'
            />,
        );
        expect(screen.queryByRole("link")).toBeNull();
    });

    it("should encode special characters like % and # in local file paths safely", () => {
        expect(resolveCitationHref("C:/docs/100% 完成 #1.xlsx")).toBe(
            "C%3A/docs/100%25%20%E5%AE%8C%E6%88%90%20%231.xlsx",
        );
        expect(resolveCitationHref("javascript:alert(1)")).toBeNull();
    });

    it("should convert directives to markdown links outside code in plain text helper", () => {
        const input = [
            '原始：:codex-file-citation{path="C:/Users/admin/Downloads/AIPP 商店选品清单.xlsx" artifact_kind="workbook"}',
            '保留：`:codex-file-citation{path="C:/a.xlsx"}`',
            "```",
            ':codex-file-citation{path="C:/b.xlsx"}',
            "```",
        ].join("\n");

        const output = replaceCodexFileCitationsWithMarkdownLinks(input);
        expect(output).toContain(
            "原始：[AIPP 商店选品清单.xlsx](C%3A/Users/admin/Downloads/AIPP%20%E5%95%86%E5%BA%97%E9%80%89%E5%93%81%E6%B8%85%E5%8D%95.xlsx)",
        );
        expect(output).toContain('保留：`:codex-file-citation{path="C:/a.xlsx"}`');
        expect(output).toContain(':codex-file-citation{path="C:/b.xlsx"}');
    });

    it("should extract multiple attributes accurately", () => {
        const matches = findCodexFileCitations(
            ':codex-file-citation{path="C:/a/b.xlsx" artifact_kind="workbook" purpose="source"}',
        );
        expect(matches).toHaveLength(1);
        expect(matches[0].citation).toMatchObject({
            path: "C:/a/b.xlsx",
            artifactKind: "workbook",
            purpose: "source",
        });
    });
});
