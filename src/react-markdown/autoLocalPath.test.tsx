import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { openPath, openUrl } from "@tauri-apps/plugin-opener";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import UnifiedMarkdown from "@/components/UnifiedMarkdown";
import { useMarkdownConfig } from "@/hooks/useMarkdownConfig";
import { OPEN_OFFICE_PREVIEW_EVENT } from "@/utils/officeFile";
import { resetLocalPathInspectorCache } from "@/services/localPathInspector";
import {
    extractLocalPathFromInlineCode,
    findBareLocalPaths,
} from "./localPathDetection";

let mockIsMobile = false;

vi.mock("@tauri-apps/plugin-opener", () => ({
    openUrl: vi.fn().mockResolvedValue(undefined),
    openPath: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
    writeText: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("@/hooks/use-platform", () => ({
    useIsMobilePlatform: () => mockIsMobile,
}));
vi.mock("@/components/RustCodeBlock", () => ({
    default: ({ children }: { children: string }) => <pre>{children}</pre>,
}));
vi.mock("@/components/common/LazyImage", () => ({ default: () => null }));

function ChatMarkdown(props: {
    text: string;
    conversationId?: number;
    isStreaming?: boolean;
    disableMarkdownSyntax?: boolean;
}) {
    const { text, isStreaming = false, disableMarkdownSyntax = false } = props;
    const conversationId = "conversationId" in props ? props.conversationId : 12;
    const config = useMarkdownConfig({ conversationId, disableMarkdownSyntax });
    return (
        <UnifiedMarkdown
            markdownConfig={config}
            isStreaming={isStreaming}
            disableMarkdownSyntax={disableMarkdownSyntax}
        >
            {text}
        </UnifiedMarkdown>
    );
}

describe("localPathDetection", () => {
    it("extracts Windows absolute file and directory paths from inline code", () => {
        expect(
            extractLocalPathFromInlineCode(
                "E:\\workspace\\godot\\5-mao\\tmp\\phrase_qa_20270101\\独立验收报告_20270101.md",
            ),
        ).toEqual({
            raw: "E:\\workspace\\godot\\5-mao\\tmp\\phrase_qa_20270101\\独立验收报告_20270101.md",
            path: "E:/workspace/godot/5-mao/tmp/phrase_qa_20270101/独立验收报告_20270101.md",
            isRelative: false,
        });

        expect(
            extractLocalPathFromInlineCode(
                "E:\\workspace\\godot\\5-mao-wt-phrase-qa\\tmp\\qa_20270101\\",
            ),
        ).toEqual({
            raw: "E:\\workspace\\godot\\5-mao-wt-phrase-qa\\tmp\\qa_20270101\\",
            path: "E:/workspace/godot/5-mao-wt-phrase-qa/tmp/qa_20270101/",
            isRelative: false,
        });

        expect(
            extractLocalPathFromInlineCode("D:\\My Documents\\Release (v2)\\最终方案 2027.docx"),
        ).toEqual({
            raw: "D:\\My Documents\\Release (v2)\\最终方案 2027.docx",
            path: "D:/My Documents/Release (v2)/最终方案 2027.docx",
            isRelative: false,
        });

        expect(
            extractLocalPathFromInlineCode("E:\\docs\\100% 完成 #1\\报告@v2.md"),
        ).toEqual({
            raw: "E:\\docs\\100% 完成 #1\\报告@v2.md",
            path: "E:/docs/100% 完成 #1/报告@v2.md",
            isRelative: false,
        });
    });

    it("extracts file://, tilde, POSIX, line-range, and workspace relative paths", () => {
        expect(
            extractLocalPathFromInlineCode("file:///C:/My%20Files/%E6%8A%A5%E5%91%8A.md"),
        ).toMatchObject({
            path: "C:/My Files/报告.md",
            isRelative: false,
        });
        expect(extractLocalPathFromInlineCode("~/Documents/report.md")).toMatchObject({
            path: "~/Documents/report.md",
            isRelative: false,
        });
        expect(extractLocalPathFromInlineCode("~\\Downloads\\archive.zip")).toMatchObject({
            path: "~/Downloads/archive.zip",
            isRelative: false,
        });
        expect(extractLocalPathFromInlineCode("/Users/alice/work/notes.md:12:4")).toMatchObject({
            path: "/Users/alice/work/notes.md",
            isRelative: false,
        });
        expect(extractLocalPathFromInlineCode("/tmp/output.log")).toMatchObject({
            path: "/tmp/output.log",
            isRelative: false,
        });
        expect(extractLocalPathFromInlineCode("src/App.tsx:10-20")).toMatchObject({
            path: "src/App.tsx",
            isRelative: true,
        });
        expect(extractLocalPathFromInlineCode("src/App.tsx#L12-L30")).toMatchObject({
            path: "src/App.tsx",
            isRelative: true,
        });
        expect(extractLocalPathFromInlineCode("./my notes/todo.md")).toMatchObject({
            path: "./my notes/todo.md",
            isRelative: true,
        });
        expect(extractLocalPathFromInlineCode("../shared/config.toml")).toMatchObject({
            path: "../shared/config.toml",
            isRelative: true,
        });
        expect(extractLocalPathFromInlineCode("README.md")).toMatchObject({
            path: "README.md",
            isRelative: true,
        });
        expect(extractLocalPathFromInlineCode("Dockerfile")).toMatchObject({
            path: "Dockerfile",
            isRelative: true,
        });
    });

    it("rejects non-paths, unsafe protocols, wildcards, and bare roots in inline code", () => {
        const rejected = [
            "",
            "   ",
            "a\nb",
            "a\tb",
            "C:\\",
            "E:/",
            "/",
            "~/",
            "./",
            "../",
            "\\\\server\\share\\a.md",
            "//server/share/a.md",
            "file://server/share/a.md",
            "https://example.com/Users/a.md",
            "http://localhost:3000/a",
            "mailto:test@example.com",
            "javascript:alert(1)",
            "data:text/plain,abc",
            "/plan",
            "/compact",
            "1/2",
            "2027/01/02",
            "v1.10.3",
            "1.12.3",
            "npm run build",
            "git diff src/a.ts",
            "a=b/c",
            "foo | bar",
            "cmd && run",
            "E:\\docs\\*.md",
            "E:\\docs\\bad:name.md",
            "hello",
            "foo.unknownext",
            "React.FC",
        ];

        for (const sample of rejected) {
            expect(extractLocalPathFromInlineCode(sample), `should reject "${sample}"`).toBeNull();
        }
    });

    it("finds bare local paths inside Chinese and English sentences cleanly", () => {
        const text =
            "报告见 E:\\workspace\\godot\\5-mao\\tmp\\独立验收报告_20270101.md，目录在 E:\\workspace\\tmp\\qa_20270101\\。";
        const matches = findBareLocalPaths(text);
        expect(matches).toMatchObject([
            {
                raw: "E:\\workspace\\godot\\5-mao\\tmp\\独立验收报告_20270101.md",
                path: "E:/workspace/godot/5-mao/tmp/独立验收报告_20270101.md",
                isRelative: false,
            },
            {
                raw: "E:\\workspace\\tmp\\qa_20270101\\",
                path: "E:/workspace/tmp/qa_20270101/",
                isRelative: false,
            },
        ]);
        expect(text.slice(matches[0].start, matches[0].end)).toBe(matches[0].raw);
        expect(text.slice(matches[1].start, matches[1].end)).toBe(matches[1].raw);

        // 括号包裹与路径本身含括号的区分
        expect(findBareLocalPaths("(详见 E:\\work\\report(1).pdf)")).toMatchObject([
            {
                raw: "E:\\work\\report(1).pdf",
                path: "E:/work/report(1).pdf",
                isRelative: false,
            },
        ]);

        // 行号与标点混合
        expect(findBareLocalPaths("报错在 ./src/main.rs:42:10，请检查 /Users/dev/app.ts；")).toMatchObject([
            { raw: "./src/main.rs:42:10", path: "./src/main.rs", isRelative: true },
            { raw: "/Users/dev/app.ts", path: "/Users/dev/app.ts", isRelative: false },
        ]);

        // 忽略 URL、普通斜杠词、日期和紧邻字母边界
        expect(findBareLocalPaths("访问 https://example.com/Users/alice/a.md 即可")).toEqual([]);
        expect(findBareLocalPaths("开发/测试 2027/01/02 fooC:\\bar\\a.md 见 C:\\ 目录")).toEqual([]);
        expect(findBareLocalPaths("查看 ~/Downloads/demo.pdf 和 ../docs/spec.md.")).toMatchObject([
            { raw: "~/Downloads/demo.pdf", path: "~/Downloads/demo.pdf", isRelative: false },
            { raw: "../docs/spec.md", path: "../docs/spec.md", isRelative: true },
        ]);
    });
});

describe("AutoLocalPathLink rendering", () => {
    beforeEach(() => {
        mockIsMobile = false;
        vi.clearAllMocks();
        vi.mocked(invoke).mockReset();
        resetLocalPathInspectorCache();
    });

    it("batches inline-code file and directory checks and turns verified paths into interactive links", async () => {
        const filePath =
            "E:/workspace/godot/5-mao/tmp/phrase_qa_20270101/独立验收报告_20270101.md";
        const dirPath = "E:/workspace/godot/5-mao-wt-phrase-qa/tmp/qa_20270101/";

        vi.mocked(invoke).mockImplementation(async (command, args) => {
            if (command === "inspect_chat_file_paths") {
                return {
                    [filePath]: "file",
                    [dirPath]: "directory",
                };
            }
            if (command === "prepare_chat_text_file_preview") {
                return {
                    request_id: "linked-file",
                    files: [
                        {
                            title: "独立验收报告_20270101.md",
                            type: "markdown",
                            content: "# 验收通过",
                            language: "markdown",
                        },
                    ],
                };
            }
            if (command === "resolve_chat_file_path") {
                const pathArg = (args as { path?: string })?.path;
                return pathArg === dirPath
                    ? "E:\\workspace\\godot\\5-mao-wt-phrase-qa\\tmp\\qa_20270101"
                    : "E:\\workspace\\godot\\5-mao\\tmp\\phrase_qa_20270101\\独立验收报告_20270101.md";
            }
            return undefined;
        });

        const markdown = [
            "报告位置",
            "",
            "- `E:\\workspace\\godot\\5-mao\\tmp\\phrase_qa_20270101\\独立验收报告_20270101.md`",
            "- 同份报告以及全部日志、探针、截图：`E:\\workspace\\godot\\5-mao-wt-phrase-qa\\tmp\\qa_20270101\\`",
        ].join("\n");

        render(<ChatMarkdown text={markdown} />);

        const fileLink = await screen.findByRole("link", {
            name: "E:\\workspace\\godot\\5-mao\\tmp\\phrase_qa_20270101\\独立验收报告_20270101.md",
        });
        const dirLink = await screen.findByRole("link", {
            name: "E:\\workspace\\godot\\5-mao-wt-phrase-qa\\tmp\\qa_20270101\\",
        });

        expect(invoke).toHaveBeenCalledTimes(1);
        expect(invoke).toHaveBeenCalledWith("inspect_chat_file_paths", {
            paths: [filePath, dirPath],
            conversationId: 12,
        });

        expect(fileLink.querySelector("svg")).toHaveClass("lucide-file-text");
        expect(dirLink.querySelector("svg")).toHaveClass("lucide-folder");

        // 点击文件弹出内置预览
        fireEvent.click(fileLink);
        expect(await screen.findByRole("heading", { name: "验收通过" })).toBeVisible();

        // 点击文件夹直接打开该目录
        fireEvent.click(dirLink);
        await waitFor(() =>
            expect(openPath).toHaveBeenCalledWith(
                "E:\\workspace\\godot\\5-mao-wt-phrase-qa\\tmp\\qa_20270101",
            ),
        );

        // 文件夹右键菜单展示目录专属动作
        fireEvent.contextMenu(dirLink);
        expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual([
            "打开文件夹",
            "在上一级目录中显示",
            "复制文件夹地址",
        ]);
        fireEvent.click(screen.getByRole("menuitem", { name: "复制文件夹地址" }));
        await waitFor(() =>
            expect(writeText).toHaveBeenCalledWith(
                "E:\\workspace\\godot\\5-mao-wt-phrase-qa\\tmp\\qa_20270101",
            ),
        );
    });

    it("detects directories without a trailing slash or with dots in their name", async () => {
        const plainDir = "E:/workspace/godot/5-mao-wt-phrase-qa/tmp/qa_20270101";
        const dottedDir = "E:/releases/v1.12.3";
        vi.mocked(invoke).mockImplementation(async (command, args) => {
            if (command === "inspect_chat_file_paths") {
                return { [plainDir]: "directory", [dottedDir]: "directory" };
            }
            if (command === "resolve_chat_file_path") {
                const pathArg = (args as { path?: string })?.path;
                return pathArg === dottedDir
                    ? "E:\\releases\\v1.12.3"
                    : "E:\\workspace\\godot\\5-mao-wt-phrase-qa\\tmp\\qa_20270101";
            }
            return undefined;
        });

        render(
            <ChatMarkdown text="目录：`E:\workspace\godot\5-mao-wt-phrase-qa\tmp\qa_20270101` 和 `E:\releases\v1.12.3`" />,
        );
        const dirLink = await screen.findByRole("link", {
            name: "E:\\workspace\\godot\\5-mao-wt-phrase-qa\\tmp\\qa_20270101",
        });
        const dottedLink = await screen.findByRole("link", {
            name: "E:\\releases\\v1.12.3",
        });
        expect(dirLink.querySelector("svg")).toHaveClass("lucide-folder");
        expect(dottedLink.querySelector("svg")).toHaveClass("lucide-folder");

        fireEvent.click(dottedLink);
        await waitFor(() => expect(openPath).toHaveBeenCalledWith("E:\\releases\\v1.12.3"));
    });

    it("opens Office preview and supports Ctrl-click external open for auto-detected Office files", async () => {
        const xlsxPath = "E:/docs/100% 季度汇报 #1.xlsx";
        const preview = vi.fn();
        window.addEventListener(OPEN_OFFICE_PREVIEW_EVENT, preview, { once: true });

        vi.mocked(invoke).mockImplementation(async (command) => {
            if (command === "inspect_chat_file_paths") {
                return { [xlsxPath]: "file" };
            }
            if (command === "handle_office_file_link") {
                return "office-relay-token";
            }
            return undefined;
        });

        render(<ChatMarkdown text="表格：`E:\docs\100% 季度汇报 #1.xlsx`" />);
        const link = await screen.findByRole("link", { name: "E:\\docs\\100% 季度汇报 #1.xlsx" });
        expect(link.querySelector("svg")).toHaveClass("lucide-file-spreadsheet");

        fireEvent.click(link);
        await waitFor(() => expect(preview).toHaveBeenCalledOnce());
        expect(invoke).toHaveBeenCalledWith("handle_office_file_link", {
            path: xlsxPath,
            conversationId: 12,
            action: "preview",
        });

        fireEvent.click(link, { ctrlKey: true });
        expect(invoke).toHaveBeenCalledWith("handle_office_file_link", {
            path: xlsxPath,
            conversationId: 12,
            action: "open_externally",
        });
    });

    it("keeps missing paths and failed/invalid backend responses as plain code or text", async () => {
        vi.mocked(invoke).mockResolvedValue({
            "C:/fake/demo.txt": "missing",
            "C:/fake/other.md": "missing",
        });

        const { unmount } = render(<ChatMarkdown text="示例 `C:\fake\demo.txt` 和 C:\fake\other.md" />);
        await waitFor(() =>
            expect(invoke).toHaveBeenCalledWith("inspect_chat_file_paths", {
                paths: ["C:/fake/demo.txt", "C:/fake/other.md"],
                conversationId: 12,
            }),
        );
        expect(screen.queryByRole("link")).toBeNull();
        expect(screen.getByText("C:\\fake\\demo.txt").tagName).toBe("CODE");
        unmount();

        // 后端抛错或返回非对象时也安全降级，不报错不生成链接
        resetLocalPathInspectorCache();
        vi.mocked(invoke).mockClear();
        vi.mocked(invoke).mockRejectedValueOnce(new Error("ipc unavailable"));
        const { unmount: unmountErr } = render(<ChatMarkdown text="见 `E:\work\err.md`" />);
        await waitFor(() => expect(invoke).toHaveBeenCalled());
        expect(screen.queryByRole("link")).toBeNull();
        unmountErr();

        vi.mocked(invoke).mockClear();
        vi.mocked(invoke).mockResolvedValueOnce("unexpected-string");
        render(<ChatMarkdown text="见 `E:\work\str.md`" />);
        await waitFor(() => expect(invoke).toHaveBeenCalled());
        expect(screen.queryByRole("link")).toBeNull();
    });

    it("upgrades bare paths in plain text, tables, and blockquotes while preserving backslash escapes", async () => {
        const draftPath = "E:/work/_draft/report.md";
        const tablePath = "E:/work/table.csv";
        const quotePath = "E:/work/quote.png";
        vi.mocked(invoke).mockResolvedValue({
            [draftPath]: "file",
            [tablePath]: "file",
            [quotePath]: "file",
        });

        const md = [
            "报告位置：E:\\work\\_draft\\report.md，请查收。",
            "",
            "| 项 | 文件 |",
            "| --- | --- |",
            "| 数据 | `E:\\work\\table.csv` |",
            "",
            "> 截图在 E:\\work\\quote.png。",
        ].join("\n");

        render(<ChatMarkdown text={md} />);

        const draftLink = await screen.findByRole("link", { name: "E:\\work\\_draft\\report.md" });
        const tableLink = await screen.findByRole("link", { name: "E:\\work\\table.csv" });
        const quoteLink = await screen.findByRole("link", { name: "E:\\work\\quote.png" });

        expect(draftLink.querySelector("svg")).toHaveClass("lucide-file-text");
        expect(tableLink.querySelector("svg")).toHaveClass("lucide-file-spreadsheet");
        expect(quoteLink.querySelector("svg")).toHaveClass("lucide-image");
        expect(invoke).toHaveBeenCalledTimes(1);
    });

    it("reuses cached verification results across remounts without duplicate IPC calls", async () => {
        const filePath = "E:/work/cached.md";
        vi.mocked(invoke).mockResolvedValue({ [filePath]: "file" });

        const { unmount } = render(<ChatMarkdown text="见 `E:\work\cached.md`" />);
        expect(await screen.findByRole("link", { name: "E:\\work\\cached.md" })).toBeVisible();
        expect(invoke).toHaveBeenCalledTimes(1);
        unmount();

        // 重新挂载时应直接命中缓存，立即渲染链接且不再发 IPC
        render(<ChatMarkdown text="见 `E:\work\cached.md`" />);
        expect(screen.getByRole("link", { name: "E:\\work\\cached.md" })).toBeVisible();
        await new Promise((resolve) => setTimeout(resolve, 40));
        expect(invoke).toHaveBeenCalledTimes(1);
    });

    it("chunks batches larger than 64 unique paths so overflow paths still resolve", async () => {
        const total = 70;
        const paths = Array.from({ length: total }, (_, i) => `E:/batch/file_${i}.md`);
        vi.mocked(invoke).mockImplementation(async (command, args) => {
            if (command === "inspect_chat_file_paths") {
                const reqPaths = (args as { paths: string[] }).paths;
                return Object.fromEntries(reqPaths.map((p) => [p, "file"]));
            }
            return undefined;
        });

        const markdown = paths.map((p) => `- \`${p.replace(/\//g, "\\")}\``).join("\n");
        render(<ChatMarkdown text={markdown} />);

        expect(await screen.findByRole("link", { name: "E:\\batch\\file_69.md" })).toBeVisible();
        expect(invoke).toHaveBeenCalledTimes(2);
        const firstBatch = (vi.mocked(invoke).mock.calls[0][1] as { paths: string[] }).paths;
        const secondBatch = (vi.mocked(invoke).mock.calls[1][1] as { paths: string[] }).paths;
        expect(firstBatch).toHaveLength(64);
        expect(secondBatch).toHaveLength(6);
    });

    it("waits until streaming finishes before inspecting paths", async () => {
        const filePath = "E:/work/final.md";
        vi.mocked(invoke).mockResolvedValue({ [filePath]: "file" });

        const { rerender } = render(<ChatMarkdown text="见 `E:\work\final.md`" isStreaming={true} />);
        await new Promise((resolve) => setTimeout(resolve, 40));
        expect(invoke).not.toHaveBeenCalled();
        expect(screen.queryByRole("link")).toBeNull();

        rerender(<ChatMarkdown text="见 `E:\work\final.md`" isStreaming={false} />);
        expect(await screen.findByRole("link", { name: "E:\\work\\final.md" })).toBeVisible();
    });

    it("does not nest links or inspect paths inside existing links or fenced code blocks", async () => {
        vi.mocked(invoke).mockResolvedValue({
            "E:/work/a.md": "file",
            "E:/work/nested.md": "file",
            "E:/work/b.md": "file",
        });

        const markdown = [
            "[`E:\\work\\a.md`](https://example.com)",
            "",
            "[_E:\\work\\nested.md_](https://example.org)",
            "",
            "```text",
            "E:\\work\\b.md",
            "```",
        ].join("\n");

        render(<ChatMarkdown text={markdown} />);
        await new Promise((resolve) => setTimeout(resolve, 40));
        expect(invoke).not.toHaveBeenCalled();
        const links = screen.getAllByRole("link");
        expect(links).toHaveLength(2);
        fireEvent.click(links[0]);
        expect(openUrl).toHaveBeenCalledWith("https://example.com");
    });

    it("disables auto local-path inspection on mobile and when disableMarkdownSyntax is enabled", async () => {
        vi.mocked(invoke).mockResolvedValue({ "E:/work/a.md": "file" });

        mockIsMobile = true;
        const { unmount } = render(<ChatMarkdown text="见 `E:\work\a.md` 和 E:\work\a.md" />);
        await new Promise((resolve) => setTimeout(resolve, 40));
        expect(invoke).not.toHaveBeenCalled();
        expect(screen.queryByRole("link")).toBeNull();
        unmount();

        mockIsMobile = false;
        render(<ChatMarkdown text="见 `E:\work\a.md` 和 E:\work\a.md" disableMarkdownSyntax={true} />);
        await new Promise((resolve) => setTimeout(resolve, 40));
        expect(invoke).not.toHaveBeenCalled();
        expect(screen.queryByRole("link")).toBeNull();
    });

    it("supports workspace relative paths when conversationId is present and skips without it", async () => {
        vi.mocked(invoke).mockResolvedValue({ "src/App.tsx": "file" });

        const { unmount } = render(<ChatMarkdown text="编辑了 `src/App.tsx:25`" conversationId={undefined} />);
        await new Promise((resolve) => setTimeout(resolve, 40));
        expect(invoke).not.toHaveBeenCalled();
        unmount();

        render(<ChatMarkdown text="编辑了 `src/App.tsx:25`" conversationId={42} />);
        const link = await screen.findByRole("link", { name: "src/App.tsx:25" });
        expect(link.querySelector("svg")).toHaveClass("lucide-code-xml");
        expect(invoke).toHaveBeenCalledWith("inspect_chat_file_paths", {
            paths: ["src/App.tsx"],
            conversationId: 42,
        });
    });

    it("renders explicit trailing-slash Markdown links as folder links", async () => {
        vi.mocked(invoke).mockResolvedValue("C:\\work\\out");
        render(<ChatMarkdown text="[输出目录](C:/work/out/)" />);
        const link = screen.getByRole("link", { name: "输出目录" });
        expect(link.querySelector("svg")).toHaveClass("lucide-folder");

        fireEvent.click(link);
        await waitFor(() => expect(openPath).toHaveBeenCalledWith("C:\\work\\out"));

        fireEvent.contextMenu(link);
        fireEvent.click(screen.getByRole("menuitem", { name: "在上一级目录中显示" }));
        expect(invoke).toHaveBeenCalledWith("reveal_chat_file", {
            path: "C:/work/out/",
            conversationId: 12,
        });
    });
});
