import React from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import AgentWorkspacePanel from "./AgentWorkspacePanel";
import { open } from "@tauri-apps/plugin-dialog";
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
import type { AgentGitBranch, AgentGitStatus } from "@/data/AgentWorkspace";
import { clearAllMockHandlers, invoke, mockInvokeHandler } from "@/__tests__/mocks/tauri";

const toastMock = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn() }));
vi.mock("sonner", () => ({ toast: toastMock }));

// Radix Popover / cmdk 在 happy-dom 里依赖 portal 与布局 API，这里换成直接渲染的简化版本
vi.mock("@/components/ui/popover", () => {
    const PopoverContext = React.createContext<{ open: boolean; onOpenChange: (open: boolean) => void }>({
        open: false,
        onOpenChange: () => {},
    });
    return {
        Popover: ({ open, onOpenChange, children }: { open: boolean; onOpenChange: (open: boolean) => void; children: React.ReactNode }) => (
            <PopoverContext.Provider value={{ open, onOpenChange }}>{children}</PopoverContext.Provider>
        ),
        PopoverTrigger: ({ children }: { children: React.ReactElement<{ onClick?: () => void }> }) => {
            const { open, onOpenChange } = React.useContext(PopoverContext);
            return React.cloneElement(children, { onClick: () => onOpenChange(!open) });
        },
        PopoverContent: ({ children }: { children: React.ReactNode }) => {
            const { open } = React.useContext(PopoverContext);
            return open ? <div data-testid="popover-content">{children}</div> : null;
        },
    };
});
vi.mock("@/components/ui/command", () => ({
    Command: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
    CommandInput: ({ value, onValueChange, placeholder }: { value: string; onValueChange: (value: string) => void; placeholder?: string }) => (
        <input aria-label={placeholder} value={value} onChange={(event) => onValueChange(event.target.value)} />
    ),
    CommandList: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
    CommandEmpty: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
    CommandGroup: ({ heading, children }: { heading: string; children: React.ReactNode }) => (
        <div role="group" aria-label={heading}>{children}</div>
    ),
    CommandItem: ({ children, onSelect, disabled }: { children: React.ReactNode; onSelect: () => void; disabled?: boolean }) => (
        <button type="button" role="option" disabled={disabled} onClick={onSelect}>{children}</button>
    ),
}));

const repoStatus = (overrides: Partial<AgentGitStatus> = {}): AgentGitStatus => ({
    working_directory: "E:/repo",
    is_repo: true,
    branch: "main",
    detached: false,
    upstream: "origin/main",
    ahead: 0,
    behind: 0,
    has_remote: true,
    has_uncommitted_changes: true,
    diff: { base: "HEAD", files_changed: 3, insertions: 1331, deletions: 37, untracked_files: 1 },
    ...overrides,
});

const branch = (name: string, isRemote = false, isCurrent = false): AgentGitBranch => ({
    name,
    full_ref: isRemote ? `refs/remotes/${name}` : `refs/heads/${name}`,
    is_remote: isRemote,
    is_current: isCurrent,
    upstream: null,
    committed_at: null,
});

function renderPanel(props: Partial<React.ComponentProps<typeof AgentWorkspacePanel>> = {}) {
    const onCompact = vi.fn(async () => {});
    const utils = render(
        <AgentWorkspacePanel
            conversationId="42"
            compactSupported
            busy={false}
            onCompact={onCompact}
            {...props}
        />,
    );
    return { ...utils, onCompact };
}

describe("AgentWorkspacePanel", () => {
    beforeEach(() => {
        clearAllMockHandlers();
        mockInvokeHandler("get_conversation_workspaces_info", () => ({
            is_agent: true, multi_workspace: false,
            workspaces: [{ slot_key: "repo", path: "E:/repo", repo_name: "repo", is_primary: true, exists: true, source: "assistant_workspace" }],
        }));
        invoke.mockClear();
        toastMock.success.mockReset();
        toastMock.error.mockReset();
    });

    it("first shows a configured workspace already expanded", async () => {
        mockInvokeHandler("get_agent_git_status", () => repoStatus({ is_repo: false }));
        renderPanel();
        expect(screen.queryByRole("button", { name: /工作区/ })).toBeNull();
        const toggle = await screen.findByRole("button", { name: "工作区 1" });
        expect(toggle).toHaveAttribute("aria-expanded", "true");
    });

    it("allows manual retry after the initial workspace read fails", async () => {
        mockInvokeHandler("get_agent_git_status", () => repoStatus({ is_repo: false }));
        mockInvokeHandler("get_conversation_workspaces_info", () => { throw new Error("读取失败"); });
        renderPanel();
        const toggle = await screen.findByRole("button", { name: "工作区", expanded: false });
        mockInvokeHandler("get_conversation_workspaces_info", () => ({ workspaces: [], multi_workspace: true }));
        await userEvent.setup().click(toggle);
        expect(toggle).toHaveAttribute("aria-expanded", "true");
    });

    it("only auto-expands when a workspace is configured and respects manual collapse on refresh", async () => {
        const home = { slot_key: "home", path: "E:/home", repo_name: "home", is_primary: true, exists: true, source: "home_fallback" };
        const extra = { ...home, slot_key: "app", path: "E:/app", repo_name: "app", is_primary: false, source: "conversation_added" };
        let workspaces = [home];
        mockInvokeHandler("get_conversation_workspaces_info", () => ({ is_agent: true, multi_workspace: true, workspaces }));
        mockInvokeHandler("get_agent_git_status", () => repoStatus({ is_repo: false }));
        renderPanel();
        const toggle = await screen.findByRole("button", { name: "工作区" });
        const refresh = async () => {
            await act(async () => { window.dispatchEvent(new Event("focus")); });
        };
        await act(async () => {});
        expect(toggle).toHaveAttribute("aria-expanded", "false");
        expect(screen.queryByTitle(home.path)).toBeNull();
        workspaces = [home, extra];
        await refresh();
        expect(toggle).toHaveAttribute("aria-expanded", "true");
        expect(screen.getByTitle(home.path)).toBeVisible();
        fireEvent.click(toggle);
        await refresh();
        expect(toggle).toHaveAttribute("aria-expanded", "false");
        await act(async () => { fireEvent.click(toggle); });
        workspaces = [home];
        await refresh();
        expect(toggle).toHaveAttribute("aria-expanded", "false");
        workspaces = [extra];
        await refresh();
        expect(toggle).toHaveAttribute("aria-expanded", "true");
        workspaces = [];
        await refresh();
        expect(toggle).toHaveAttribute("aria-expanded", "false");
    });

    it("keeps a removed assistant workspace out of subsequent turns", async () => {
        const workspaces = ["app", "lib"].map((name, index) => ({
            slot_key: name, path: `E:/${name}`, repo_name: name, is_primary: index === 0,
            is_repo: false, exists: true, trusted: true, source: "assistant_workspace",
        }));
        const info = { multi_workspace: true, workspaces };
        mockInvokeHandler("get_conversation_workspaces_info", () => info);
        mockInvokeHandler("get_agent_git_status", () => repoStatus({ is_repo: false }));
        mockInvokeHandler("update_conversation_workspaces", () => ({ ...info, workspaces: workspaces.slice(0, 1) }));
        const user = userEvent.setup();
        renderPanel();
        await user.click(await screen.findByTitle("E:/app"));
        await user.click(await screen.findByTitle("移除附加工作区"));
        expect(invoke).toHaveBeenCalledWith("update_conversation_workspaces", {
            conversationId: 42, entries: [
                expect.objectContaining({ slot_key: "app", is_primary: true }),
                expect.objectContaining({ slot_key: "lib", origin: "removed", trusted: false }),
            ],
        });
    });

    it("saves selected additional directories together without switching the active workspace", async () => {
        const root = { slot_key: "app", path: "E:/app", repo_name: "app", is_primary: true,
            is_repo: false, exists: true, trusted: true, source: "assistant_workspace" };
        const info = { multi_workspace: true, workspaces: [root] };
        mockInvokeHandler("get_conversation_workspaces_info", () => info);
        mockInvokeHandler("get_agent_git_status", () => repoStatus({ is_repo: false }));
        mockInvokeHandler("update_conversation_workspaces", () => info);
        vi.mocked(open).mockResolvedValueOnce(["e:/APP", "E:/lib", "E:/docs"]);
        const user = userEvent.setup();
        renderPanel();
        await user.click(await screen.findByTitle("E:/app"));
        await user.click(screen.getByRole("button", { name: /添加附加工作区目录/ }));
        expect(invoke.mock.calls.filter(([name]) => name === "update_conversation_workspaces")).toEqual([[
            "update_conversation_workspaces", { conversationId: 42, entries: [
                expect.objectContaining({ path: "E:/app", is_primary: true }),
                expect.objectContaining({ path: "E:/lib", sort_order: 1, is_primary: false }),
                expect.objectContaining({ path: "E:/docs", sort_order: 2, is_primary: false }),
            ] },
        ]]);
        expect(screen.getByTitle("E:/app")).toBeVisible();
    });

    it("should show branch, change summary, commit and compact actions for a git repo", async () => {
        mockInvokeHandler("get_agent_git_status", () => repoStatus({ ahead: 2 }));
        renderPanel();

        expect(await screen.findByText("main")).toBeInTheDocument();
        expect(screen.getByRole("button", { name: "提交" })).toBeInTheDocument();
        expect(screen.getByText("3 个文件待提交").closest("[title]")).toHaveAttribute("title", expect.stringContaining("对比 HEAD"));
        expect(screen.getByText("↑2")).toBeInTheDocument();
        expect(screen.queryByRole("button", { name: "刷新工作区状态" })).not.toBeInTheDocument();
        expect(screen.getByText("+1,331")).toBeInTheDocument();
        expect(screen.getByText("−37")).toBeInTheDocument();
        expect(screen.getByRole("button", { name: /压缩/ })).toBeEnabled();
        expect(invoke).toHaveBeenCalledWith("get_agent_git_status", { conversationId: 42 });
    });

    it("collapses all workspace actions and preserves the commit draft on keyboard reopen", async () => {
        mockInvokeHandler("get_agent_git_status", () => repoStatus());
        mockInvokeHandler("list_agent_git_changes", () => []);
        const user = userEvent.setup();
        const { onCompact } = renderPanel();
        const toggle = await screen.findByRole("button", { name: "工作区 1", expanded: true });
        await user.click(await screen.findByRole("button", { name: "提交" }));
        const draft = screen.getByLabelText("提交信息");
        await user.type(draft, "保留草稿");
        const compact = screen.getByRole("button", { name: "压缩上下文" });
        expect(compact).toHaveAttribute("title", "压缩上下文");
        expect(compact.textContent).toBe("");
        expect(compact.querySelector("svg")).toBeInTheDocument();
        expect(draft.compareDocumentPosition(compact) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
        await user.click(toggle);
        expect(toggle).toHaveAttribute("aria-expanded", "false");
        expect(screen.queryByText("main")).toBeNull();
        expect(screen.queryByLabelText("提交信息")).toBeNull();
        expect(screen.queryByRole("button", { name: "压缩上下文" })).toBeNull();

        await user.keyboard("{Enter}");
        expect(toggle).toHaveAttribute("aria-expanded", "true");
        expect(screen.getByLabelText("提交信息")).toHaveValue("保留草稿");
        await user.click(screen.getByRole("button", { name: "压缩上下文" }));
        expect(onCompact).toHaveBeenCalledOnce();
        expect(toggle).toHaveAttribute("aria-expanded", "true");
    });

    it("keeps compact available without Git controls in a non-repository directory", async () => {
        mockInvokeHandler("get_agent_git_status", () => repoStatus({ is_repo: false, branch: null }));
        renderPanel();

        await waitFor(() => expect(invoke).toHaveBeenCalledWith("get_agent_git_status", { conversationId: 42 }));
        expect(await screen.findByRole("button", { name: /压缩/ })).toBeInTheDocument();
        expect(screen.queryByText("main")).not.toBeInTheDocument();
        expect(screen.queryByText(/改动/)).not.toBeInTheDocument();
    });

    it("should surface the git status error with a retry", async () => {
        let calls = 0;
        mockInvokeHandler("get_agent_git_status", () => {
            calls += 1;
            if (calls === 1) throw new Error("未找到 git 可执行文件");
            return repoStatus();
        });
        const user = userEvent.setup();
        renderPanel();

        expect(await screen.findByText(/Git 状态读取失败：未找到 git 可执行文件/)).toBeInTheDocument();
        await user.click(screen.getByRole("button", { name: "重试读取 Git 状态" }));
        expect(await screen.findByText("main")).toBeInTheDocument();
    });

    it("should call onCompact and disable compact when the agent does not support it", async () => {
        mockInvokeHandler("get_agent_git_status", () => repoStatus());
        const user = userEvent.setup();
        const { onCompact, rerender } = renderPanel();
        await screen.findByText("main");

        await user.click(screen.getByRole("button", { name: /压缩/ }));
        expect(onCompact).toHaveBeenCalledOnce();

        rerender(
            <AgentWorkspacePanel
                conversationId="42"
                compactSupported={false}
                busy={false}
                onCompact={onCompact}
            />,
        );
        const compact = screen.getByRole("button", { name: /压缩/ });
        expect(compact).toBeDisabled();
        expect(compact).toHaveAttribute("title", "当前 Agent 暂不支持手动压缩");
    });

    it("should disable branch switching and compact while the agent is responding", async () => {
        mockInvokeHandler("get_agent_git_status", () => repoStatus());
        renderPanel({ busy: true });
        await screen.findByText("main");

        expect(screen.getByText("main").closest("button")).toBeDisabled();
        expect(screen.getByRole("button", { name: /压缩/ })).toBeDisabled();
    });

    it("should refresh git status when the agent finishes a turn", async () => {
        mockInvokeHandler("get_agent_git_status", () => repoStatus());
        const props = { conversationId: "42", compactSupported: true, onCompact: async () => {} };
        const { rerender } = render(<AgentWorkspacePanel {...props} busy />);
        await screen.findByText("main");
        const before = invoke.mock.calls.filter(([cmd]) => cmd === "get_agent_git_status").length;

        rerender(<AgentWorkspacePanel {...props} busy={false} />);
        await waitFor(() =>
            expect(invoke.mock.calls.filter(([cmd]) => cmd === "get_agent_git_status").length).toBe(before + 1),
        );
    });

    it("should refresh external changes only while the workspace is visible", async () => {
        vi.useFakeTimers();
        const read = vi.fn(() => repoStatus({ has_uncommitted_changes: false }));
        mockInvokeHandler("get_agent_git_status", read);
        try {
            const { unmount } = renderPanel();
            await act(async () => {});
            expect(read).toHaveBeenCalledTimes(1);
            const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
            await act(() => vi.advanceTimersByTimeAsync(8000));
            expect(read).toHaveBeenCalledTimes(1);
            hidden.mockReturnValue(false);
            read.mockReturnValue(repoStatus());
            await act(() => vi.advanceTimersByTimeAsync(8000));
            expect(screen.getByText("3 个文件待提交")).toBeInTheDocument();
            const toggle = screen.getByRole("button", { name: "工作区 1" });
            fireEvent.click(toggle);
            await act(() => vi.advanceTimersByTimeAsync(8000));
            expect(read).toHaveBeenCalledTimes(2);
            read.mockReturnValue(repoStatus({ branch: "dev" }));
            await act(async () => { fireEvent.click(toggle); });
            expect(screen.getByText("dev")).toBeVisible();
            expect(read).toHaveBeenCalledTimes(3);
            unmount();
            await vi.advanceTimersByTimeAsync(8000);
            expect(read).toHaveBeenCalledTimes(3);
        } finally {
            vi.restoreAllMocks();
            vi.useRealTimers();
        }
    });

    it("should filter branches and switch to a remote branch", async () => {
        mockInvokeHandler("get_agent_git_status", () => repoStatus());
        mockInvokeHandler("list_agent_git_branches", () => [
            branch("main", false, true),
            branch("dev"),
            branch("origin/feature/compact", true),
        ]);
        mockInvokeHandler("switch_agent_git_branch", () => repoStatus({ branch: "feature/compact" }));
        const user = userEvent.setup();
        renderPanel();

        await user.click(await screen.findByText("main"));
        expect(await screen.findByRole("option", { name: "dev" })).toBeInTheDocument();
        expect(screen.getByRole("group", { name: "远程" })).toBeInTheDocument();

        await user.type(screen.getByLabelText("筛选分支…"), "compact");
        expect(screen.queryByRole("option", { name: "dev" })).not.toBeInTheDocument();

        await user.click(screen.getByRole("option", { name: "origin/feature/compact" }));
        expect(invoke).toHaveBeenCalledWith("switch_agent_git_branch", {
            conversationId: 42,
            branch: "origin/feature/compact",
            isRemote: true,
        });
        expect(await screen.findByText("feature/compact")).toBeInTheDocument();
        expect(toastMock.success).toHaveBeenCalledWith("已切换到 feature/compact");
    });

    it("should show the git error when switching branch fails", async () => {
        mockInvokeHandler("get_agent_git_status", () => repoStatus());
        mockInvokeHandler("list_agent_git_branches", () => [branch("main", false, true), branch("dev")]);
        mockInvokeHandler("switch_agent_git_branch", () => {
            throw new Error("git switch dev 失败：local changes would be overwritten");
        });
        const user = userEvent.setup();
        renderPanel();

        await user.click(await screen.findByText("main"));
        await user.click(await screen.findByRole("option", { name: "dev" }));
        await waitFor(() =>
            expect(toastMock.error).toHaveBeenCalledWith("切换分支失败", {
                description: "git switch dev 失败：local changes would be overwritten",
            }),
        );
    });

    it("should fill the editable draft from the helper and commit only on click", async () => {
        mockInvokeHandler("get_agent_git_status", () => repoStatus());
        mockInvokeHandler("generate_workspace_commit_message", () => "提交信息：feat: generated");
        mockInvokeHandler("list_agent_git_changes", () => [
            { path: "src/app.ts", original_path: null, status: "modified", insertions: 3, deletions: 1, binary: false },
        ]);
        mockInvokeHandler("commit_agent_git_changes", () => ({
            commit: "abc1234",
            summary: "feat: generated",
            pushed: true,
            push_error: null,
            status: repoStatus({ has_uncommitted_changes: false }),
        }));
        const user = userEvent.setup();
        renderPanel();

        await user.click(await screen.findByRole("button", { name: "提交" }));
        expect(await screen.findByText("app.ts")).toBeInTheDocument();
        const commitButton = screen.getByRole("button", { name: "提交" });
        expect(commitButton).toBeDisabled();

        await user.click(screen.getByRole("button", { name: "生成提交信息" }));
        expect(invoke).toHaveBeenCalledWith("generate_workspace_commit_message", { conversationId: 42 });
        await waitFor(() => expect(screen.getByLabelText("提交信息")).toHaveValue("feat: generated"));
        expect(invoke.mock.calls.map(([cmd]) => cmd)).not.toContain("commit_agent_git_changes");
        await user.type(screen.getByLabelText("提交信息"), " draft");

        await user.click(screen.getByRole("button", { name: "提交并推送" }));
        expect(invoke).toHaveBeenCalledWith("commit_agent_git_changes", {
            conversationId: 42,
            message: "feat: generated draft",
            push: true,
        });
        await waitFor(() => expect(toastMock.success).toHaveBeenCalledWith("已提交并推送 abc1234", { description: "feat: generated" }));
        await waitFor(() => expect(screen.queryByRole("button", { name: "提交" })).not.toBeInTheDocument());
        expect(screen.queryByLabelText("提交信息")).not.toBeInTheDocument();
    });

    it("should draft for the selected workspace and discard its reply after switching", async () => {
        const workspaces = ["app", "lib"].map((name, index) => ({
            slot_key: name, path: `E:/${name}`, repo_name: name, is_primary: index === 0,
            is_repo: true, exists: true, trusted: true, source: "assistant_workspace",
        }));
        mockInvokeHandler("get_conversation_workspaces_info", () => ({ workspaces, multi_workspace: true }));
        mockInvokeHandler("get_agent_git_status", () => repoStatus());
        mockInvokeHandler("list_agent_git_changes", () => []);
        let finish!: (draft: string) => void;
        mockInvokeHandler("generate_workspace_commit_message", () => new Promise<string>(resolve => { finish = resolve; }));
        const user = userEvent.setup();
        renderPanel();
        await user.click(await screen.findByTitle("E:/app"));
        await user.click(screen.getByRole("button", { name: /lib 附加/ }));
        await user.click(screen.getByTitle("E:/lib"));
        await user.click(await screen.findByRole("button", { name: "提交" }));
        await user.click(screen.getByRole("button", { name: "生成提交信息" }));
        expect(invoke).toHaveBeenCalledWith("generate_workspace_commit_message", { conversationId: 42, workspacePath: "E:/lib" });
        await user.click(screen.getByTitle("E:/lib"));
        await user.click(screen.getByRole("button", { name: /app 主/ }));
        await user.click(await screen.findByRole("button", { name: "提交" }));
        await user.type(screen.getByLabelText("提交信息"), "app draft");
        await act(async () => finish("lib draft"));
        expect(screen.getByLabelText("提交信息")).toHaveValue("app draft");
    });

    it("should report a push failure after a successful commit", async () => {
        mockInvokeHandler("get_agent_git_status", () => repoStatus());
        mockInvokeHandler("list_agent_git_changes", () => []);
        mockInvokeHandler("commit_agent_git_changes", () => ({
            commit: "abc1234",
            summary: "fix",
            pushed: false,
            push_error: "git push 失败：rejected",
            status: repoStatus({ has_uncommitted_changes: false, ahead: 1 }),
        }));
        const user = userEvent.setup();
        renderPanel();

        await user.click(await screen.findByRole("button", { name: "提交" }));
        await user.type(screen.getByLabelText("提交信息"), "fix");
        await user.click(screen.getByRole("button", { name: "提交并推送" }));
        await waitFor(() =>
            expect(toastMock.error).toHaveBeenCalledWith("已提交 abc1234，但推送失败", { description: "git push 失败：rejected" }),
        );
        expect(await screen.findByText("推送 1 个提交")).toBeInTheDocument();
    });

    it("should push when only local commits are pending", async () => {
        mockInvokeHandler("get_agent_git_status", () => repoStatus({ has_uncommitted_changes: false, ahead: 2 }));
        mockInvokeHandler("push_agent_git_branch", () => repoStatus({ has_uncommitted_changes: false, ahead: 0 }));
        const user = userEvent.setup();
        renderPanel();

        await user.click(await screen.findByText("推送 2 个提交"));
        expect(invoke).toHaveBeenCalledWith("push_agent_git_branch", { conversationId: 42 });
        await waitFor(() => expect(screen.queryByText("推送 2 个提交")).not.toBeInTheDocument());
        expect(screen.queryByText(/个文件待提交/)).not.toBeInTheDocument();
        expect(screen.queryByText("+1,331")).not.toBeInTheDocument();
    });

    it("should show the generation failure reason", async () => {
        mockInvokeHandler("get_agent_git_status", () => repoStatus());
        mockInvokeHandler("list_agent_git_changes", () => []);
        const user = userEvent.setup();
        mockInvokeHandler("generate_workspace_commit_message", () => { throw new Error("请配置小型辅助模型"); });
        renderPanel({ busy: true });

        await user.click(await screen.findByRole("button", { name: "提交" }));
        await act(async () => {
            await user.click(screen.getByRole("button", { name: "生成提交信息" }));
        });
        expect(toastMock.error).toHaveBeenCalledWith("生成提交信息失败", { description: "请配置小型辅助模型" });
    });
});
