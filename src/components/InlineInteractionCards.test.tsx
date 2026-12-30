import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { expect, it, vi } from "vitest";
import { AskUserQuestionCard, PreviewFileCard, type PreviewFileRequest } from "./InlineInteractionCards";
import { MessageTurnContext } from "./conversation/messageTurnContext";
import { clearMockHandler, mockInvokeHandler } from "@/__tests__/mocks/tauri";

it.each(["打开浏览器", "拒绝"])("should send only the current web interaction decision when choosing %s", (label) => {
    const onSubmit = vi.fn();
    const onCancel = vi.fn();
    render(<AskUserQuestionCard request={{ request_id: "web-id", questions: [],
        webRequest: { origin: "https://example.org", server: "Runway", message: "确认账号" },
    }} isOpen onSubmit={onSubmit} onCancel={onCancel} />);
    expect(screen.getByText("https://example.org")).toBeVisible();
    expect(screen.getByText("确认账号")).toBeVisible();
    expect(screen.queryByRole("link")).toBeNull();
    expect(onSubmit).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: label }));
    if (label === "打开浏览器") {
        expect(onSubmit).toHaveBeenCalledWith("web-id", {});
        expect(onCancel).not.toHaveBeenCalled();
    } else {
        expect(onCancel).toHaveBeenCalledWith("web-id");
        expect(onSubmit).not.toHaveBeenCalled();
    }
});

it("should hide custom responses when the Codex question forbids them", () => {
    render(<AskUserQuestionCard request={{ request_id: "q", questions: [{
        header: "选项", question: "选哪个", multiSelect: false, isOther: false,
        options: [{ label: "A", description: "" }, { label: "B", description: "" }],
    }] }} isOpen onSubmit={vi.fn()} onCancel={vi.fn()} />);
    expect(screen.queryByText("其他")).toBeNull();
    expect(screen.getByText("A")).toBeVisible();
});

it.each(["tabs", "list", "grid"] as const)("should scroll a Markdown table and reveal its original file in %s mode", (viewMode) => {
    const report = {
        title: "宽表", type: "markdown", localPath: "C:/资料/周报.md",
        content: "| 一月 | 二月 | 三月 |\n| --- | --- | --- |\n| 11 | 22 | 33 |",
    };
    const files = [{ title: "摘要", type: "text", content: "内联内容" }, report];
    render(<PreviewFileCard request={{ request_id: "table", conversation_id: 27, files, viewMode }} isOpen />);
    if (viewMode === "tabs") {
        expect(screen.queryByRole("button", { name: "在文件夹中显示" })).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: report.title }));
    }
    expect(screen.getByRole("table").parentElement).toHaveClass("aipp-markdown-table-scroll");
    fireEvent.click(screen.getByRole("button", { name: "在文件夹中显示" }));
    expect(invoke).toHaveBeenCalledWith("reveal_chat_file", { path: report.localPath, conversationId: 27 });
    fireEvent.click(screen.getAllByRole("button", { name: "窗口预览" }).at(-1)!);
    const dialog = within(screen.getByRole("dialog", { name: report.title }));
    expect(dialog.getByRole("table").parentElement).toHaveClass("aipp-markdown-table-scroll");
    expect(dialog.getByRole("cell", { name: "33" })).toBeVisible();
    expect(dialog.getByRole("button", { name: "在文件夹中显示" })).toBeVisible();
});

it.each([
    { type: "text", title: "说明", content: "正文" },
    { type: "image", title: "封面", content: "AAAA" },
    { type: "pdf", title: "报告", url: "aipp-preview://localhost/pdf-token" },
])("should enlarge a $type preview without a local source", (file) => {
    if (file.type === "pdf") vi.mocked(convertFileSrc).mockReturnValueOnce("about:blank").mockReturnValueOnce("about:blank");
    render(<PreviewFileCard request={{ request_id: "enlarge", files: [file] }} isOpen />);
    fireEvent.click(screen.getByRole("button", { name: "窗口预览" }));
    const dialog = within(screen.getByRole("dialog", { name: file.title }));
    if (file.type === "text") expect(dialog.getByText("正文")).toBeVisible();
    if (file.type === "image") expect(dialog.getByRole("img", { name: file.title })).toBeVisible();
    if (file.type === "pdf") {
        expect(convertFileSrc).toHaveBeenCalledWith("pdf-token", "aipp-preview");
        expect(dialog.getByTitle(file.title)).toHaveAttribute("src", "about:blank");
    }
    expect(dialog.queryByRole("button", { name: "在文件夹中显示" })).toBeNull();
});

it("should open a local HTML file using the WebView relay address", () => {
    // happy-dom has no native protocol handler. Use an inert URL for the converted address.
    vi.mocked(convertFileSrc).mockReturnValueOnce("about:blank");
    const file = { type: "html", title: "报告", url: "aipp-preview://localhost/report-token" };
    render(<PreviewFileCard request={{ request_id: "local-html", files: [file] }} isOpen />);
    expect(convertFileSrc).toHaveBeenCalledWith("report-token", "aipp-preview");
    expect(screen.getByTitle("报告")).toHaveAttribute("src", "about:blank");
});

it("should show prepared HTML when the request also contains its source URL", () => {
    const file = { type: "html", title: "报告", content: "<h1>报告</h1>", url: "https://example.com/" };
    render(<PreviewFileCard request={{ request_id: "inline-html", files: [file] }} isOpen />);
    expect(screen.getByTitle("报告")).toHaveAttribute("srcdoc", file.content);
    expect(screen.getByTitle("报告")).not.toHaveAttribute("src");
});

it("should use the WebView relay address for authorized audio inside an HTML file", () => {
    const token = "b".repeat(64);
    const url = `http://aipp-preview.localhost/${token}`;
    vi.mocked(convertFileSrc).mockReturnValueOnce(url);
    const file = { type: "html", title: "音色试听", content: `<audio controls src="aipp-preview://localhost/${token}"></audio>` };
    render(<PreviewFileCard request={{ request_id: "html-audio", files: [file] }} isOpen />);
    expect(screen.getByTitle(file.title)).toHaveAttribute("srcdoc", `<audio controls src="${url}"></audio>`);
});

it("should explain the placeholder when an HTML resource has not loaded", () => {
    const file = { type: "html", title: "报告", url: "about:blank" };
    render(<PreviewFileCard request={{ request_id: "pending-html", files: [file] }} isOpen />);
    expect(screen.getByText("HTML 文件尚未加载。")).toBeInTheDocument();
    expect(screen.queryByTitle("报告")).toBeNull();
    expect(screen.queryByRole("button", { name: "窗口预览" })).toBeNull();
});

it.each(["tabs", "list", "grid"] as const)("should enlarge the selected HTML and keep its inline frame in %s mode", async (viewMode) => {
    const file = { type: "html", title: "设计稿", content: "<h1>插件市场</h1>" };
    const files = [{ type: "html", title: "首页", content: "<h1>首页</h1>" }, file];
    render(<PreviewFileCard request={{ request_id: "window", files, viewMode }} isOpen />);
    if (viewMode === "tabs") fireEvent.click(screen.getByRole("button", { name: file.title }));
    const inline = screen.getByTitle(file.title);
    const actions = screen.getAllByRole("button", { name: "窗口预览" });
    fireEvent.click(actions[actions.length - 1]);
    const dialog = screen.getByRole("dialog", { name: file.title });
    expect(within(dialog).getByTitle(file.title)).toHaveAttribute("srcdoc", file.content);
    fireEvent.click(within(dialog).getByRole("button", { name: "关闭" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByTitle(file.title)).toBe(inline);
});

it("should collapse and expand the preview body when the header toggle is clicked", () => {
    const request: PreviewFileRequest = {
        request_id: "collapse",
        files: [{ type: "image", title: "封面", url: "data:image/png;base64,AAAA" }],
    };
    render(<PreviewFileCard request={request} isOpen />);
    expect(screen.getByRole("img", { name: "封面" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "收起预览" }));
    expect(screen.queryByRole("img", { name: "封面" })).toBeNull();
    expect(screen.getByText("封面")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "展开预览" }));
    expect(screen.getByRole("img", { name: "封面" })).toBeInTheDocument();
});

it("should fold the preview once a newer turn starts, like preview_code", () => {
    const request: PreviewFileRequest = {
        request_id: "turn",
        files: [{ type: "image", title: "封面", url: "data:image/png;base64,AAAA" }],
    };
    const renderInTurn = (isLatest: boolean) => (
        <MessageTurnContext.Provider value={isLatest}>
            <PreviewFileCard request={request} isOpen />
        </MessageTurnContext.Provider>
    );
    const { rerender } = render(renderInTurn(true));
    expect(screen.getByRole("img", { name: "封面" })).toBeInTheDocument();

    rerender(renderInTurn(false));
    expect(screen.queryByRole("img", { name: "封面" })).toBeNull();
    expect(screen.getByRole("button", { name: "展开预览" })).toBeInTheDocument();

    // 旧一轮的预览仍可手动展开查看
    fireEvent.click(screen.getByRole("button", { name: "展开预览" }));
    expect(screen.getByRole("img", { name: "封面" })).toBeInTheDocument();
});

it("should start folded when mounted inside an earlier turn", () => {
    const request: PreviewFileRequest = {
        request_id: "history",
        files: [{ type: "image", title: "封面", url: "data:image/png;base64,AAAA" }],
    };
    render(
        <MessageTurnContext.Provider value={false}>
            <PreviewFileCard request={request} isOpen />
        </MessageTurnContext.Provider>,
    );
    expect(screen.queryByRole("img", { name: "封面" })).toBeNull();
    expect(screen.getByText("封面")).toBeInTheDocument();
});

const localCover = {
    title: "封面", type: "image", localPath: "E:/成片/封面.png", url: "aipp-preview://localhost/expired",
};
const preparePreview = "prepare_preview_file_request_for_ui";

it("should renew an expired local image when switching tabs in a historical preview", async () => {
    const other = { ...localCover, title: "剧照", localPath: "E:/成片/剧照.png", url: "aipp-preview://localhost/still" };
    const request = { request_id: "history", conversation_id: 27, files: [other, localCover] };
    const prepare = vi.fn(() => ({ files: [{ ...localCover, url: "aipp-preview://localhost/renewed" }] }));
    mockInvokeHandler(preparePreview, prepare);
    try {
        render(<MessageTurnContext.Provider value={false}>
            <PreviewFileCard request={request} isOpen />
        </MessageTurnContext.Provider>);
        fireEvent.click(screen.getByRole("button", { name: "封面" }));
        expect(prepare).not.toHaveBeenCalled();
        fireEvent.error(screen.getByRole("img", { name: "封面" }));
        await waitFor(() => expect(screen.getByRole("img", { name: "封面" })).toHaveAttribute("src", "asset://renewed"));
        expect(prepare).toHaveBeenCalledExactlyOnceWith({
            conversationId: 27, request: { files: [{ type: "image", title: "封面", url: localCover.localPath }] },
        });
        fireEvent.load(screen.getByRole("img"));
        fireEvent.click(screen.getByRole("button", { name: "窗口预览" }));
        expect(within(screen.getByRole("dialog")).getByRole("img")).toHaveAttribute("src", "asset://renewed");
    } finally {
        clearMockHandler(preparePreview);
    }
});

it("should stop after one automatic retry and allow a manual retry when the window image still fails", async () => {
    const prepare = vi.fn()
        .mockResolvedValueOnce({ files: [{ ...localCover, url: "aipp-preview://localhost/invalid" }] })
        .mockRejectedValueOnce(new Error("file missing"))
        .mockResolvedValueOnce({ files: [{ ...localCover, url: "aipp-preview://localhost/restored" }] });
    mockInvokeHandler(preparePreview, prepare);
    try {
        render(<PreviewFileCard request={{ request_id: "window", files: [localCover] }} isOpen />);
        fireEvent.click(screen.getByRole("button", { name: "窗口预览" }));
        const dialog = within(screen.getByRole("dialog"));
        fireEvent.error(dialog.getByRole("img"));
        await waitFor(() => expect(dialog.getByRole("img")).toHaveAttribute("src", "asset://invalid"));
        fireEvent.error(dialog.getByRole("img"));
        expect(dialog.getByRole("alert")).toBeVisible();
        expect(prepare).toHaveBeenCalledTimes(1);
        fireEvent.click(dialog.getByRole("button", { name: "重试" }));
        await dialog.findByRole("alert");
        fireEvent.click(dialog.getByRole("button", { name: "重试" }));
        await waitFor(() => expect(dialog.getByRole("img")).toHaveAttribute("src", "asset://restored"));
        expect(prepare).toHaveBeenCalledTimes(3);
    } finally {
        clearMockHandler(preparePreview);
    }
});

it("should keep literal percent escapes in filenames when the renewed image expires again", async () => {
    const file = { ...localCover, localPath: "E:/成片/封面%20.png" };
    const prepare = vi.fn()
        .mockResolvedValueOnce({ files: [{ ...file, url: "aipp-preview://localhost/first" }] })
        .mockResolvedValueOnce({ files: [{ ...file, url: "aipp-preview://localhost/second" }] });
    mockInvokeHandler(preparePreview, prepare);
    try {
        render(<PreviewFileCard request={{ request_id: "repeat", files: [file] }} isOpen />);
        for (const token of ["first", "second"]) {
            fireEvent.error(screen.getByRole("img"));
            const image = await screen.findByRole("img");
            expect(image).toHaveAttribute("src", `asset://${token}`);
            fireEvent.load(image);
            expect(screen.getByRole("img")).toBe(image);
        }
        expect(prepare).toHaveBeenCalledTimes(2);
        expect(prepare.mock.calls.map(([args]) => args.request.files[0].url)).toEqual([
            "E:/成片/封面%2520.png", "E:/成片/封面%2520.png",
        ]);
    } finally {
        clearMockHandler(preparePreview);
    }
});

it("should keep the selected external image when a previous local retry completes late", async () => {
    const remote = { title: "外部图片", type: "image", url: "aipp-preview://localhost/external" };
    let finish!: (value: unknown) => void;
    const pending = new Promise(resolve => { finish = resolve; });
    const prepare = vi.fn(() => pending);
    mockInvokeHandler(preparePreview, prepare);
    try {
        render(<PreviewFileCard request={{ request_id: "tabs", files: [localCover, remote] }} isOpen />);
        fireEvent.error(screen.getByRole("img"));
        fireEvent.click(screen.getByRole("button", { name: remote.title }));
        await act(async () => finish({ files: [{ ...localCover, url: "aipp-preview://localhost/late" }] }));
        const image = screen.getByRole("img", { name: remote.title });
        expect(image).toHaveAttribute("src", "asset://external");
        fireEvent.error(image);
        expect(prepare).toHaveBeenCalledTimes(1);
    } finally {
        clearMockHandler(preparePreview);
    }
});

it("should render the WebView relay image when the user allows a pending URL", async () => {
    const originalUrl = "https://example.com/image.png";
    const placeholder = "data:image/svg+xml,%3Csvg/%3E";
    const file = { type: "image", title: "生成的图片", url: placeholder };
    const request: PreviewFileRequest = {
        request_id: "preview",
        files: [file],
        externalResources: {
            requestId: "preview",
            resources: [{
                id: "token", originalUrl, normalizedUrl: originalUrl, type: "image",
                source: "preview_file", occurrence: "file url", status: "pending", risk: "low",
            }],
        },
    };
    // 按命令名应答：弹窗打开时还会读取网络代理配置。
    mockInvokeHandler("authorize_preview_external_resources", () => ({
        previewFile: { request_id: "preview", files: [{ ...file, url: "aipp-preview://localhost/token" }] },
    }));
    vi.mocked(convertFileSrc).mockImplementationOnce((token, protocol) => `http://${protocol}.localhost/${token}`);

    render(<PreviewFileCard request={request} isOpen onOpenChange={vi.fn()} />);
    const image = screen.getByRole("img", { name: file.title });
    expect(image).toHaveAttribute("src", placeholder);
    fireEvent.click(screen.getByRole("button", { name: "加载外部资源" }));
    fireEvent.click(screen.getByRole("button", { name: "允许本次加载" }));
    await waitFor(() => expect(image).toHaveAttribute("src", "http://aipp-preview.localhost/token"));
    clearMockHandler("authorize_preview_external_resources");
});
