import { useState } from "react";
import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { isTauri } from "@tauri-apps/api/core";
import { emit } from "@tauri-apps/api/event";
import InputArea from "./InputArea";
import useFileManagement from "@/hooks/useFileManagement";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";

const onFocusChanged = vi.hoisted(() => vi.fn<(handler: (event: { payload: boolean }) => void) => Promise<() => void>>());
vi.mock("@tauri-apps/api/core", async () => ({
    ...await import("@/__tests__/mocks/tauri"),
    isTauri: vi.fn(() => false),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
    getCurrentWebviewWindow: () => ({ onFocusChanged }),
}));

vi.mock("../../utils/caretCoordinates", () => ({
    getCaretCoordinates: () => ({
        cursorLeft: 0,
        cursorTop: 0,
    }),
}));

function InputAreaHarness({
    initialText = "",
    aiIsResponsing = false,
    planMode = false,
    planModeSwitching = false,
    onPlanModeToggle,
    isMobile = false,
    placement = "bottom",
    permissionConversationIds,
    onSend = () => {},
    fileInfoList = null,
    onDeleteFile = () => {},
    commandMode,
    onContextCommand,
    busySendBehavior,
    permissionControl,
    topChip,
    selectionBar,
    hasSelectionItems,
}: {
    permissionControl?: import("react").ReactNode;
    topChip?: import("react").ReactNode;
    selectionBar?: import("react").ReactNode;
    hasSelectionItems?: boolean;
    busySendBehavior?: "queue" | "interrupt";
    commandMode?: "chat" | "butler";
    onContextCommand?: (command: "compact" | "reload") => Promise<void>;
    initialText?: string;
    aiIsResponsing?: boolean;
    planMode?: boolean;
    planModeSwitching?: boolean;
    onPlanModeToggle?: () => void;
    isMobile?: boolean;
    placement?: "top" | "bottom";
    permissionConversationIds?: number | readonly number[];
    onSend?: () => void;
    fileInfoList?: import("../../data/Conversation").FileInfo[] | null;
    onDeleteFile?: (id: number) => void;
}) {
    const [inputText, setInputText] = useState(initialText);

    return (
        <InputArea
            commandMode={commandMode}
            onContextCommand={onContextCommand}
            inputText={inputText}
            setInputText={setInputText}
            fileInfoList={fileInfoList}
            handleChooseFile={() => {}}
            handlePaste={() => {}}
            handleDeleteFile={onDeleteFile}
            handleSend={onSend}
            busySendBehavior={busySendBehavior}
            aiIsResponsing={aiIsResponsing}
            placement={placement}
            permissionConversationIds={permissionConversationIds}
            isMobile={isMobile}
            planMode={planMode}
            planModeSwitching={planModeSwitching}
            onPlanModeToggle={onPlanModeToggle}
            permissionControl={permissionControl}
            topChip={topChip}
            selectionBar={selectionBar}
            hasSelectionItems={hasSelectionItems}
        />
    );
}

describe("InputArea window focus", () => {
    beforeEach(() => {
        clearAllMockHandlers();
        mockInvokeHandler("get_bang_list", () => []);
        mockInvokeHandler("get_assistants", () => []);
        mockInvokeHandler("get_artifacts_for_completion", () => []);
    });

    it("should focus the composer and keep its draft when the webview regains focus", async () => {
        render(<><button>聊天记录</button><InputAreaHarness initialText="草稿" /></>);
        const history = screen.getByRole("button", { name: "聊天记录" });
        const textarea = screen.getByRole("textbox");
        history.focus();

        await act(async () => {
            window.dispatchEvent(new Event("focus"));
            window.dispatchEvent(new Event("blur"));
            await new Promise<number>(requestAnimationFrame);
        });
        expect(history).toHaveFocus();

        await act(async () => {
            window.dispatchEvent(new Event("focus"));
            await new Promise<number>(requestAnimationFrame);
        });
        expect(textarea).toHaveFocus();
        expect(textarea).toHaveValue("草稿");
    });

    it("should focus the composer in a narrow desktop window when native focus returns", async () => {
        const stopListening = vi.fn();
        onFocusChanged.mockResolvedValueOnce(stopListening);
        vi.mocked(isTauri).mockReturnValueOnce(true);
        const { unmount } = render(<InputAreaHarness isMobile />);
        const handleFocusChange = onFocusChanged.mock.lastCall![0];

        await act(async () => {
            handleFocusChange({ payload: true });
            await new Promise<number>(requestAnimationFrame);
        });
        expect(screen.getByRole("textbox")).toHaveFocus();
        unmount();
        await vi.waitFor(() => expect(stopListening).toHaveBeenCalledOnce());
    });

    it.each(["editor", "dialog"] as const)("should preserve focus in an active %s", async target => {
        render(<>
            {target === "editor" ? <input aria-label="会话名称" /> : (
                <div role="dialog" data-state="open"><button>确认</button></div>
            )}
            <InputAreaHarness />
        </>);
        const active = target === "editor" ? screen.getByLabelText("会话名称") : screen.getByRole("button", { name: "确认" });
        active.focus();

        await act(async () => {
            window.dispatchEvent(new Event("focus"));
            await new Promise<number>(requestAnimationFrame);
        });
        expect(active).toHaveFocus();
    });
});

describe("InputArea repeat submissions", () => {
    beforeEach(() => {
        clearAllMockHandlers();
        mockInvokeHandler("get_platform", () => "windows");
        mockInvokeHandler("get_skills_for_slash_completion", () => []);
        mockInvokeHandler("get_bang_list", () => []);
        mockInvokeHandler("get_assistants", () => []);
        mockInvokeHandler("get_artifacts_for_completion", () => []);
        vi.useFakeTimers({ toFake: ["performance"] });
    });

    afterEach(() => {
        vi.useRealTimers();
    });

    it.each([
        { placement: "top", isMobile: false },
        { placement: "bottom", isMobile: false },
        { placement: "bottom", isMobile: true },
    ] as const)("should send one continuation per 500 ms from $placement (mobile=$isMobile)", async props => {
        const onSend = vi.fn();
        const { rerender } = await act(async () => render(<InputAreaHarness {...props} onSend={onSend} />));
        fireEvent.click(screen.getByLabelText("发送"));
        expect(onSend).toHaveBeenCalledWith("继续你的工作");
        rerender(<InputAreaHarness {...props} onSend={onSend} />);
        vi.advanceTimersByTime(499);
        fireEvent.click(screen.getByLabelText("发送"));
        expect(onSend).toHaveBeenCalledOnce();
        vi.advanceTimersByTime(1);
        fireEvent.click(screen.getByLabelText("发送"));
        expect(onSend).toHaveBeenCalledTimes(2);
    });

    it("should ignore a second click after clearing the draft and switching to stop", async () => {
        const onSend = vi.fn();
        const view = (text: string, busy: boolean) => (
            <InputArea inputText={text} setInputText={vi.fn()} aiIsResponsing={busy} handleSend={onSend} />
        );
        const { rerender } = await act(async () => render(view("开始", false)));
        fireEvent.click(screen.getByLabelText("发送"));
        rerender(view("", false));
        fireEvent.click(screen.getByLabelText("发送"));
        rerender(view("", true));
        fireEvent.click(screen.getByLabelText("停止"));
        expect(onSend).toHaveBeenCalledOnce();
        vi.advanceTimersByTime(500);
        fireEvent.click(screen.getByLabelText("停止"));
        expect(onSend).toHaveBeenCalledTimes(2);
    });

    it("should share the guard with Enter and immediately allow a retyped draft", async () => {
        const onSend = vi.fn();
        await act(async () => {
            render(<InputAreaHarness initialText="继续" aiIsResponsing busySendBehavior="queue" onSend={onSend} />);
        });
        const input = screen.getByRole("textbox");
        fireEvent.keyDown(input, { key: "Enter" });
        fireEvent.keyDown(input, { key: "Enter" });
        fireEvent.click(screen.getByLabelText("发送"));
        expect(onSend).toHaveBeenCalledOnce();
        fireEvent.change(input, { target: { value: "" } });
        fireEvent.change(input, { target: { value: "继续" } });
        fireEvent.keyDown(input, { key: "Enter", ctrlKey: true });
        expect(onSend).toHaveBeenCalledTimes(2);
        expect(onSend).toHaveBeenLastCalledWith(undefined, "interrupt");
    });

    it("should keep guarding while text and attachments clear separately and allow a new attachment", async () => {
        const onSend = vi.fn();
        const view = (text: string, fileId?: number) => (
            <InputArea inputText={text} setInputText={vi.fn()} aiIsResponsing={false} handleSend={onSend}
                allowAttachmentOnlySend fileInfoList={fileId ? [{ id: fileId, type: 2, name: "a.txt", path: "a.txt" }] : []} />
        );
        const { rerender } = await act(async () => render(view("阅读", 1)));
        fireEvent.click(screen.getByLabelText("发送"));
        rerender(view("", 1));
        rerender(view(""));
        fireEvent.click(screen.getByLabelText("发送"));
        expect(onSend).toHaveBeenCalledOnce();
        rerender(view("", 2));
        fireEvent.click(screen.getByLabelText("发送"));
        expect(onSend).toHaveBeenCalledTimes(2);
    });

    it("should ignore auto-repeat from a held Enter key even after 500 ms", async () => {
        const onSend = vi.fn();
        await act(async () => { render(<InputAreaHarness initialText="开始" onSend={onSend} />); });
        const input = screen.getByRole("textbox");
        fireEvent.keyDown(input, { key: "Enter" });
        vi.advanceTimersByTime(600);
        fireEvent.keyDown(input, { key: "Enter", repeat: true });
        expect(onSend).toHaveBeenCalledOnce();
        const button = screen.getByLabelText("发送");
        expect(fireEvent.keyDown(button, { key: "Enter", repeat: true })).toBe(false);
        expect(fireEvent.keyDown(button, { key: "Enter" })).toBe(true);
    });
});

describe("InputArea slash completion", () => {
    let bangList: [string, string, string, unknown?][];

    beforeEach(() => {
        bangList = [];
        clearAllMockHandlers();
        mockInvokeHandler("get_bang_list", () => bangList);
        mockInvokeHandler("get_assistants", () => []);
        mockInvokeHandler("get_artifacts_for_completion", () => []);
        mockInvokeHandler("get_skills_for_slash_completion", () => [
            {
                identifier: "agents:react-best-practices",
                displayName: "React Best Practices",
                invokeName: "React Best Practices",
                aliases: ["React Best Practices"],
                sourceType: "agents",
                sourceDisplayName: "Agents",
                description: "React coding conventions",
                tags: ["react", "frontend"],
            },
        ]);
    });

    it.each(["top", "bottom"] as const)("should hide the zero when the %s composer has no conversation yet", async (placement) => {
        await act(async () => {
            render(<InputAreaHarness placement={placement} permissionConversationIds={0} />);
        });
        expect(screen.queryByText("0")).not.toBeInTheDocument();
    });

    it("should request continuation when clicking send with a blank idle draft", async () => {
        const onSend = vi.fn();
        render(<InputAreaHarness initialText="   " onSend={onSend} />);
        await userEvent.click(screen.getByRole("button", { name: "发送" }));
        expect(onSend).toHaveBeenCalledWith("继续你的工作");
    });

    it("should show a removable placeholder on paste and enable sending once the image is ready", async () => {
        let finish!: (value: unknown) => void;
        const registration = vi.fn(() => new Promise(resolve => { finish = resolve; }));
        mockInvokeHandler("add_attachment", registration);
        const onSend = vi.fn();
        function Composer() {
            const { composerAttachments, handlePaste, handleDeleteFile, fileInfoList } = useFileManagement();
            const [inputText, setInputText] = useState("这张图");
            return <InputArea inputText={inputText} setInputText={setInputText} fileInfoList={composerAttachments}
                handlePaste={handlePaste} handleDeleteFile={handleDeleteFile} handleSend={() => onSend(fileInfoList)}
                aiIsResponsing={false} placement="bottom" />;
        }
        render(<Composer />);
        const textbox = screen.getByRole("textbox");
        const send = screen.getByRole("button", { name: "发送" });
        const image = new File(["png"], "截图.png", { type: "image/png" });
        fireEvent.paste(textbox, { clipboardData: { files: [image] } });
        expect(screen.getByRole("status")).toHaveTextContent("正在准备 截图.png");
        expect(screen.getByRole("button", { name: "移除 截图.png" })).toBeInTheDocument();
        expect(screen.queryByRole("button", { name: "预览 截图.png" })).toBeNull();
        expect(send).toBeDisabled();
        fireEvent.keyDown(textbox, { key: "Enter" });
        expect(onSend).not.toHaveBeenCalled();
        await vi.waitFor(() => expect(registration).toHaveBeenCalledOnce());
        await act(async () => finish({ attachment_id: 19, attachment_type: 1, thumbnail: "data:image/png;base64,AA==" }));
        expect(screen.queryByRole("status")).toBeNull();
        expect(screen.getByRole("button", { name: "预览 截图.png" })).toBeInTheDocument();
        expect(send).toBeEnabled();
        await userEvent.click(send);
        expect(onSend).toHaveBeenCalledWith([expect.objectContaining({ id: 19, name: "截图.png" })]);
    });

    it("should preserve the stop button when the assistant is running and the draft is empty", async () => {
        const onSend = vi.fn();
        render(<InputAreaHarness aiIsResponsing onSend={onSend} />);

        await userEvent.click(screen.getByRole("button", { name: "停止" }));

        expect(onSend).toHaveBeenCalledOnce();
    });

    it("should allow a natural message to be sent while the assistant is running", async () => {
        const onSend = vi.fn();
        render(<InputAreaHarness aiIsResponsing initialText="再短一些" onSend={onSend} />);

        expect(screen.getByRole("textbox")).toHaveValue("再短一些");
        await userEvent.click(screen.getByRole("button", { name: "发送" }));

        expect(onSend).toHaveBeenCalledOnce();
    });

    it.each([["queue", "interrupt"], ["interrupt", "queue"]] as const)(
        "should switch %s to %s with Ctrl+Enter during a reply", (busySendBehavior, expected) => {
            const onSend = vi.fn();
            render(<InputAreaHarness aiIsResponsing initialText="补充一句" busySendBehavior={busySendBehavior} onSend={onSend} />);
            fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter", ctrlKey: true });
            expect(onSend).toHaveBeenCalledWith(undefined, expected);
        },
    );

    it("shows slash namespaces after typing slash", async () => {
        const user = userEvent.setup();
        render(<InputAreaHarness />);

        const textarea = screen.getByRole("textbox");
        await user.type(textarea, "/");

        expect(await screen.findByText("skills")).toBeInTheDocument();
        expect(screen.getByText("artifacts")).toBeInTheDocument();
        expect(screen.getByText("即将支持")).toBeInTheDocument();
    });

    it("should run reload from the shared Butler menu when selected", async () => {
        const run = vi.fn().mockResolvedValue(undefined);
        render(<InputAreaHarness commandMode="butler" onContextCommand={run} />);
        await userEvent.type(screen.getByRole("textbox"), "/");
        expect(screen.getByText("skills")).toBeVisible();
        await userEvent.click(screen.getByRole("button", { name: /reload/ }));
        expect(run).toHaveBeenCalledExactlyOnceWith("reload");
        expect(screen.getByRole("textbox")).toHaveValue("");
    });

    it("should offer compact without reload when opening the Chat menu", async () => {
        render(<InputAreaHarness commandMode="chat" onContextCommand={vi.fn()} />);
        await userEvent.type(screen.getByRole("textbox"), "/");
        expect(screen.getByText("compact")).toBeVisible();
        expect(screen.queryByText("reload")).toBeNull();
    });

    it("should execute reload when submitting the typed Butler command with Enter", async () => {
        const run = vi.fn().mockResolvedValue(undefined);
        render(<InputAreaHarness commandMode="butler" onContextCommand={run} />);
        await userEvent.type(screen.getByRole("textbox"), "/reload{Enter}");
        expect(run).toHaveBeenCalledExactlyOnceWith("reload");
    });

    it.each(["chat", "butler"] as const)("should execute a bare compact command when sent in %s", async mode => {
        const run = vi.fn().mockResolvedValue(undefined);
        const send = vi.fn();
        render(<InputAreaHarness commandMode={mode} onContextCommand={run} onSend={send} initialText="/compact" />);
        await userEvent.click(screen.getByRole("button", { name: "发送" }));
        expect(run).toHaveBeenCalledExactlyOnceWith("compact");
        expect(send).not.toHaveBeenCalled();
    });

    it("inserts skills invocation through slash selection", async () => {
        const user = userEvent.setup();
        render(<InputAreaHarness />);

        const textarea = screen.getByRole("textbox") as HTMLTextAreaElement;
        await user.type(textarea, "/");
        await user.keyboard("{Enter}");
        await new Promise((resolve) => setTimeout(resolve, 0));

        expect(textarea.value).toBe("/skills()");
        expect(textarea.selectionStart).toBe("/skills(".length);
    });

    it("replaces the skill query with the selected invoke name", async () => {
        const user = userEvent.setup();
        render(<InputAreaHarness initialText="/skills(react" />);
        await act(async () => {
            await new Promise((resolve) => setTimeout(resolve, 0));
        });

        const textarea = screen.getByRole("textbox") as HTMLTextAreaElement;
        act(() => {
            textarea.focus();
            textarea.setSelectionRange(textarea.value.length, textarea.value.length);
            document.dispatchEvent(new Event("selectionchange"));
        });

        expect(
            await screen.findByText("React coding conventions"),
        ).toBeInTheDocument();

        await user.keyboard("{Enter}");
        await new Promise((resolve) => setTimeout(resolve, 0));
        expect(textarea.value).toBe("/skills(React Best Practices)");
    });

    it("refreshes bang completions when plugin registry changes", async () => {
        const user = userEvent.setup();
        render(<InputAreaHarness />);

        await act(async () => {
            await new Promise((resolve) => setTimeout(resolve, 0));
        });

        bangList = [
            ["run_script", "run_script(|)", "执行一段 shell 命令，并将输出直接注入到提示词上下文。"],
        ];

        await act(async () => {
            await emit("plugin_registry_changed");
            await new Promise((resolve) => setTimeout(resolve, 0));
        });

        const textarea = screen.getByRole("textbox");
        await user.type(textarea, "!run");

        expect(
            await screen.findByText("执行一段 shell 命令，并将输出直接注入到提示词上下文。"),
        ).toBeInTheDocument();
    });
});

describe("InputArea artifact references", () => {
    const tool = { id: 4, name: "番茄钟", icon: "⏱", description: "", artifact_type: "html", tags: null, created_time: "", use_count: 2 };

    beforeEach(() => {
        clearAllMockHandlers();
        mockInvokeHandler("get_bang_list", () => []);
        mockInvokeHandler("get_assistants", () => []);
        mockInvokeHandler("get_skills_for_slash_completion", () => []);
        mockInvokeHandler("get_artifacts_for_completion", () => [tool]);
    });

    it.each(["Enter", "Tab"])("should insert a #name reference on %s instead of opening the tool", async (key) => {
        const opened = vi.fn();
        mockInvokeHandler("open_artifact_window", opened);
        const user = userEvent.setup();
        render(<InputAreaHarness />);
        await act(async () => {
            await new Promise((resolve) => setTimeout(resolve, 0));
        });
        const textarea = screen.getByRole("textbox") as HTMLTextAreaElement;
        await user.type(textarea, "改一下 #番");
        expect(screen.getByText(/Enter 引用/)).toBeInTheDocument();
        await user.keyboard("{" + key + "}");
        await new Promise((resolve) => setTimeout(resolve, 0));

        expect(textarea.value).toBe("改一下 #番茄钟 ");
        expect(opened).not.toHaveBeenCalled();
    });

    it("should open the tool with Ctrl+Enter and remove the typed #query", async () => {
        const opened = vi.fn();
        mockInvokeHandler("open_artifact_window", opened);
        const user = userEvent.setup();
        render(<InputAreaHarness />);
        await act(async () => {
            await new Promise((resolve) => setTimeout(resolve, 0));
        });
        const textarea = screen.getByRole("textbox") as HTMLTextAreaElement;
        await user.type(textarea, "#番");
        await user.keyboard("{Control>}{Enter}{/Control}");
        await new Promise((resolve) => setTimeout(resolve, 0));

        expect(textarea.value).toBe("");
        expect(opened).toHaveBeenCalledWith({ artifactId: 4 });
    });
});

describe("InputArea Plan mode", () => {
    beforeEach(() => {
        clearAllMockHandlers();
        mockInvokeHandler("get_bang_list", () => []);
        mockInvokeHandler("get_assistants", () => []);
        mockInvokeHandler("get_artifacts_for_completion", () => []);
        mockInvokeHandler("get_skills_for_slash_completion", () => []);
    });

    afterEach(() => {
        vi.unstubAllGlobals();
    });

    it("should render the Plan pill on the capsule border when the assistant supports Plan", async () => {
        const onPlanModeToggle = vi.fn();
        const user = userEvent.setup();
        const { container } = render(<InputAreaHarness onPlanModeToggle={onPlanModeToggle} />);

        const toggle = screen.getByRole("button", { name: "Plan 模式" });
        expect(toggle).toHaveAttribute("aria-pressed", "false");
        expect(toggle).toHaveAttribute("data-state", "off");
        expect(toggle).toHaveTextContent(/^先规划$/);
        expect(toggle.closest('[data-aipp-slot="chat-input-footer"]')).toHaveAttribute("data-layout", "legend");
        // 胶囊是输入框的兄弟节点：不被输入框的 overflow 裁掉，也不跟着静止透明度变淡
        expect(container.querySelector(".input-area-textarea-container")?.contains(toggle)).toBe(false);
        expect(container.querySelector(".input-area")).toHaveClass("has-footer", "has-mode-legend");

        await user.click(toggle);
        expect(onPlanModeToggle).toHaveBeenCalledOnce();
    });

    it("should show the planning state when Plan is on", () => {
        render(<InputAreaHarness planMode onPlanModeToggle={() => {}} />);

        const toggle = screen.getByRole("button", { name: "Plan 模式" });
        expect(toggle).toHaveAttribute("aria-pressed", "true");
        expect(toggle).toHaveAttribute("data-state", "on");
        expect(toggle).toHaveTextContent(/^规划$/);
    });

    it("should put Plan before the permission control on the border", () => {
        render(<InputAreaHarness onPlanModeToggle={() => {}} permissionControl={<button type="button">每次询问</button>} />);

        const footer = screen.getByRole("button", { name: "Plan 模式" }).closest('[data-aipp-slot="chat-input-footer"]');
        expect(Array.from(footer!.querySelectorAll("button")).map(button => button.textContent)).toEqual(["先规划", "每次询问"]);
    });

    it("should disable the pill and show progress when Plan is switching", () => {
        render(<InputAreaHarness planMode planModeSwitching onPlanModeToggle={() => {}} />);

        const toggle = screen.getByRole("button", { name: "Plan 模式" });
        expect(toggle).toBeDisabled();
        expect(screen.getByLabelText("正在切换")).toBeInTheDocument();
    });

    it("should disable the pill when the AI is responding", () => {
        render(<InputAreaHarness aiIsResponsing onPlanModeToggle={() => {}} />);

        const toggle = screen.getByRole("button", { name: "Plan 模式" });
        expect(toggle).toBeDisabled();
        expect(toggle).toHaveAttribute("title", "回复进行中，结束后可切换");
    });

    it("should not render the Plan pill when the assistant has no Plan mode", () => {
        const { container } = render(<InputAreaHarness />);

        expect(screen.queryByRole("button", { name: "Plan 模式" })).not.toBeInTheDocument();
        expect(container.querySelector('[data-aipp-slot="chat-input-footer"]')).toBeNull();
        expect(container.querySelector(".input-area")).not.toHaveClass("has-footer");
        expect(container.querySelector(".input-area")).not.toHaveClass("has-mode-legend");
    });

    it("should keep the Plan row below the input in the mobile layout", () => {
        const { container } = render(<InputAreaHarness isMobile onPlanModeToggle={() => {}} />);

        expect(screen.getByRole("button", { name: "Plan 模式" }).closest('[data-aipp-slot="chat-input-footer"]'))
            .toHaveAttribute("data-layout", "row");
        expect(container.querySelector(".input-area")).toHaveClass("mobile", "has-footer");
        expect(container.querySelector(".input-area")).not.toHaveClass("has-mode-legend");
    });

    it("should center the pills on the capsule top border and follow capsule resizes", () => {
        const observers: Array<() => void> = [];
        vi.stubGlobal("ResizeObserver", class {
            constructor(callback: () => void) { observers.push(callback); }
            observe() {}
            disconnect() {}
        });
        const { container } = render(<InputAreaHarness onPlanModeToggle={() => {}} />);
        const root = container.querySelector(".input-area") as HTMLElement;
        const capsule = container.querySelector(".input-area-textarea-container") as HTMLElement;
        let capsuleTop = 40;
        Object.defineProperty(root, "clientHeight", { get: () => 125, configurable: true });
        Object.defineProperty(capsule, "offsetTop", { get: () => capsuleTop, configurable: true });
        Object.defineProperty(capsule, "offsetLeft", { get: () => 100, configurable: true });
        Object.defineProperty(capsule, "clientTop", { get: () => 2, configurable: true });

        act(() => observers.forEach(sync => sync()));
        // 125 - 40 - 11 - 1：22px 胶囊的中线压在 2px 边框的中线上
        expect(root.style.getPropertyValue("--aipp-composer-legend-bottom")).toBe("73px");
        expect(root.style.getPropertyValue("--aipp-composer-legend-left")).toBe("118px");

        // 多行输入时胶囊向上长高，胶囊跟着顶边走
        capsuleTop = 10;
        act(() => observers.forEach(sync => sync()));
        expect(root.style.getPropertyValue("--aipp-composer-legend-bottom")).toBe("103px");
    });

    it("should leave room for the border pills above the top chip", () => {
        const { container, rerender } = render(<InputAreaHarness onPlanModeToggle={() => {}} topChip={<span>引用</span>} />);
        expect(container.querySelector('[data-aipp-slot="chat-input-top-chip"]')).toHaveStyle({ height: "36px" });

        rerender(<InputAreaHarness topChip={<span>引用</span>} />);
        expect(container.querySelector('[data-aipp-slot="chat-input-top-chip"]')).toHaveStyle({ height: "30px" });
    });
});

describe("InputArea mobile vs desktop layout", () => {
    beforeEach(() => {
        clearAllMockHandlers();
        mockInvokeHandler("get_bang_list", () => []);
        mockInvokeHandler("get_assistants", () => []);
        mockInvokeHandler("get_artifacts_for_completion", () => []);
        mockInvokeHandler("get_skills_for_slash_completion", () => []);
    });

    it("should insert newline instead of sending when Enter is pressed on mobile", () => {
        const onSend = vi.fn();
        render(<InputAreaHarness isMobile initialText="你好" onSend={onSend} />);
        const textarea = screen.getByRole("textbox");

        expect(textarea).toHaveAttribute("enterkeyhint", "enter");
        const event = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true });
        textarea.dispatchEvent(event);

        // 未 preventDefault：浏览器默认行为（插入换行）得以保留
        expect(event.defaultPrevented).toBe(false);
        expect(onSend).not.toHaveBeenCalled();
    });

    it("should send only via the send button on mobile", () => {
        const onSend = vi.fn();
        const { container } = render(<InputAreaHarness isMobile initialText="你好" onSend={onSend} />);
        const send = container.querySelector('[data-aipp-slot="chat-input-send-button"]') as HTMLElement;
        fireEvent.click(send);
        expect(onSend).toHaveBeenCalledOnce();
    });

    it("does not send when Enter confirms Chinese composition, then sends after the debounce", async () => {
        const onSend = vi.fn();
        render(<InputAreaHarness initialText="你好" onSend={onSend} />);
        const textarea = screen.getByRole("textbox");

        fireEvent.compositionStart(textarea);
        // WebKit may report isComposing=false even while confirming a candidate.
        fireEvent.keyDown(textarea, { key: "Enter", isComposing: false });
        fireEvent.compositionEnd(textarea, { data: "你好" });
        fireEvent.keyDown(textarea, { key: "Enter", isComposing: false });
        expect(onSend).not.toHaveBeenCalled();

        await act(async () => { await new Promise(resolve => setTimeout(resolve, 120)); });
        fireEvent.keyDown(textarea, { key: "Enter", isComposing: false });
        expect(onSend).toHaveBeenCalledOnce();
    });

    it("applies mobile class and keeps add/send slots without desktop inline right", () => {
        const { container } = render(<InputAreaHarness isMobile placement="bottom" />);

        const root = container.querySelector('[data-aipp-slot="chat-input-area"]');
        expect(root).toHaveClass("input-area");
        expect(root).toHaveClass("bottom");
        expect(root).toHaveClass("mobile");

        const textareaContainer = container.querySelector(
            '[data-aipp-slot="chat-input-area-container"]',
        ) as HTMLElement;
        expect(textareaContainer).toBeTruthy();
        // mobile must not carry desktop sidebar inline right
        expect(textareaContainer.style.right).toBe("");

        const add = container.querySelector(
            '[data-aipp-slot="chat-input-add-button"]',
        ) as HTMLElement;
        const send = container.querySelector(
            '[data-aipp-slot="chat-input-send-button"]',
        ) as HTMLElement;
        expect(add).toHaveClass("input-area-add-button");
        expect(send).toHaveClass("input-area-send-button");
        // CircleButton medium = h-8 w-8; CSS forces 44px send on mobile
        expect(send.className).toMatch(/\bh-8\b/);
        expect(send.className).not.toMatch(/\bh-14\b/);
        expect(add.style.right).toBe("");
        expect(send.style.right).toBe("");
    });

    it("keeps desktop wide layout: no mobile class, large send, inline right present", () => {
        const { container } = render(
            <InputAreaHarness isMobile={false} placement="bottom" />,
        );

        const root = container.querySelector('[data-aipp-slot="chat-input-area"]');
        expect(root).toHaveClass("input-area");
        expect(root).toHaveClass("bottom");
        expect(root).not.toHaveClass("mobile");

        const textareaContainer = container.querySelector(
            '[data-aipp-slot="chat-input-area-container"]',
        ) as HTMLElement;
        // desktop bottom uses inline right for sidebar clearance
        expect(textareaContainer.style.right).not.toBe("");

        const send = container.querySelector(
            '[data-aipp-slot="chat-input-send-button"]',
        ) as HTMLElement;
        expect(send.className).toMatch(/\bh-14\b/);
        expect(send.style.right).not.toBe("");
    });
});


describe("InputArea mobile attachment tray", () => {
    beforeEach(() => {
        clearAllMockHandlers();
        mockInvokeHandler("get_bang_list", () => []);
        mockInvokeHandler("get_assistants", () => []);
        mockInvokeHandler("get_artifacts_for_completion", () => []);
        mockInvokeHandler("get_skills_for_slash_completion", () => []);
    });

    it("shows dedicated tray with count, text chip, and always-visible remove outside the capsule", () => {
        const files = [
            { id: 1, name: "shot.png", path: "/a.png", type: 1, thumbnail: "data:image/png;base64,aa" },
            { id: 2, name: "notes.txt", path: "/a.txt", type: 2 },
        ] as import("../../data/Conversation").FileInfo[];
        const { container } = render(
            <InputAreaHarness isMobile placement="bottom" fileInfoList={files} />,
        );

        const root = container.querySelector('[data-aipp-slot="chat-input-area"]');
        expect(root).toHaveClass("has-attachments");
        expect(root).toHaveAttribute("data-attachment-count", "2");

        expect(container.querySelector('[data-aipp-slot="chat-input-attachment-tray"]')).toBeTruthy();
        expect(screen.getByText("附件 2")).toBeTruthy();
        expect(screen.getByText("notes.txt")).toBeTruthy();
        expect(screen.getByText("TXT")).toBeTruthy();
        expect(screen.getByText("shot.png")).toBeTruthy();
        expect(screen.getByText("IMG")).toBeTruthy();

        const capsule = container.querySelector('[data-aipp-slot="chat-input-area-container"]');
        expect(capsule?.querySelector('[data-aipp-slot="chat-input-attachments"]')).toBeNull();

        const removes = container.querySelectorAll('[data-aipp-slot="chat-input-attachment-remove"]');
        expect(removes.length).toBe(2);
    });
});

describe("InputArea desktop capsule height", () => {
    const LINE_HEIGHT = 55;
    let originalScrollHeight: PropertyDescriptor | undefined;

    beforeEach(() => {
        clearAllMockHandlers();
        mockInvokeHandler("get_bang_list", () => []);
        mockInvokeHandler("get_assistants", () => []);
        mockInvokeHandler("get_artifacts_for_completion", () => []);
        mockInvokeHandler("get_skills_for_slash_completion", () => []);
        // happy-dom 不做布局，scrollHeight 恒为 0，initialHeight 永远量不到
        originalScrollHeight = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "scrollHeight");
        Object.defineProperty(HTMLTextAreaElement.prototype, "scrollHeight", {
            configurable: true,
            get: () => LINE_HEIGHT,
        });
    });

    afterEach(() => {
        if (originalScrollHeight) {
            Object.defineProperty(HTMLTextAreaElement.prototype, "scrollHeight", originalScrollHeight);
        } else {
            delete (HTMLTextAreaElement.prototype as { scrollHeight?: number }).scrollHeight;
        }
    });

    it("shrinks back to one line when attachments are cleared while unfocused", () => {
        const files = [
            { id: 1, name: "shot.png", path: "/a.png", type: 1, thumbnail: "data:image/png;base64,aa" },
        ] as import("../../data/Conversation").FileInfo[];
        const { container, rerender } = render(<InputAreaHarness fileInfoList={files} />);
        const capsule = container.querySelector(
            '[data-aipp-slot="chat-input-area-container"]',
        ) as HTMLElement;
        const textarea = screen.getByRole("textbox");

        // 点发送钮：先失焦（按有附件的高度收起），随后发送清空附件
        fireEvent.focus(textarea);
        fireEvent.blur(textarea);
        expect(capsule.style.height).toBe(`${LINE_HEIGHT + 62}px`);

        rerender(<InputAreaHarness fileInfoList={null} />);
        expect(capsule.style.height).toBe(`${LINE_HEIGHT}px`);
    });

    it("accounts for capsule borders and resets stray container scrollTop on desktop resize", () => {
        const { container } = render(<InputAreaHarness />);
        const capsule = container.querySelector(
            '[data-aipp-slot="chat-input-area-container"]',
        ) as HTMLElement;
        const textarea = screen.getByRole("textbox");

        capsule.style.borderTopWidth = "2px";
        capsule.style.borderBottomWidth = "2px";
        capsule.scrollTop = 10;

        fireEvent.focus(textarea);
        expect(capsule.style.height).toBe(`${LINE_HEIGHT + 4}px`);
        expect(capsule.scrollTop).toBe(0);

        capsule.scrollTop = 10;
        fireEvent.blur(textarea);
        expect(capsule.style.height).toBe(`${LINE_HEIGHT + 4}px`);
        expect(capsule.scrollTop).toBe(0);
    });

    it("submits directly without continuation prompt when text is empty but selection items exist", async () => {
        const onSend = vi.fn();
        render(
            <InputAreaHarness
                initialText="   "
                onSend={onSend}
                selectionBar={<div data-testid="fake-selection-bar">建议 1</div>}
                hasSelectionItems
            />,
        );
        expect(screen.getByTestId("fake-selection-bar")).toBeInTheDocument();
        await userEvent.click(screen.getByRole("button", { name: "发送" }));
        expect(onSend).toHaveBeenCalledWith(undefined);
    });
});
