import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { toast } from "sonner";
import ButlerProactiveCenter from "./ButlerProactiveCenter";
import { ConfirmHost } from "@/components/common/ConfirmHost";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
let refresh: () => void;
vi.mock("@tauri-apps/api/event", () => ({
    listen: vi.fn(async (_event, callback) => { refresh = callback; return () => undefined; }),
}));
vi.mock("sonner", () => ({ toast: { message: vi.fn(), success: vi.fn(), error: vi.fn() } }));

const item = (o: Record<string, unknown>) => ({
    kind: "followup", detail: "", tracking: "", date: undefined, revision: 1, instruction: "", source: 11, position: 4,
    yearly: false, calendar: "solar", lead: 0, ...o,
});
const content = {
    window: null,
    items: [
        item({ id: 1, title: "妈妈生日", status: "active", date: "03-14", yearly: true, calendar: "lunar", lead: 3, revision: 2 }),
        item({ id: 2, title: "整理季度报销单", status: "dismissed" }),
    ],
    watches: [
        {
            id: 7,
            uuid: "w-7",
            watch_kind: "pr_mr",
            title: "PR #142 修复同步锁",
            target_ref: "https://github.com/org/aipp/pull/142",
            check_instruction: "检查合并状态和 CI",
            check_interval_hours: 6,
            next_check_at: 1_700_020_000,
            last_checked_at: 1_700_000_000,
            last_state_json: "{}",
            last_summary: "CI 通过，等待 Review",
            status: "active",
            revision: 3,
            created_at: 1_699_990_000,
            updated_at: 1_700_000_000,
        },
    ],
    runs: [{
        id: "r1",
        trigger: "patrol",
        status: "acted",
        summary: "巡检并确认无异常",
        scanned: 2,
        time: 1_700_000_000,
        trace: {
            tier: "escalated",
            tool_calls_total: 5,
            read_conversations: [{ id: 10, label: "项目讨论" }],
            checked_watches: [{ id: 7, label: "PR #142 修复同步锁" }],
            mcp_servers: ["github"],
            skills: ["lark-im"],
        },
    }],
    deliveries: [],
};

beforeEach(() => {
    vi.clearAllMocks();
    invoke.mockReset();
    invoke.mockImplementation(async (cmd: string) => cmd === "get_butler_proactive_center" ? structuredClone(content) : null);
});
afterEach(cleanup);

it("should list active items with their timing and keep closed ones folded", async () => {
    render(<ButlerProactiveCenter open onOpenChange={vi.fn()} enabled />);
    expect(await screen.findByText("妈妈生日")).toBeInTheDocument();
    expect(screen.getByText("03-14 · 农历 · 每年 · 提前 3 天提醒")).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "跟进事项 1" })).toBeInTheDocument();
    expect(screen.getByText("已完成或关闭（1）")).toBeInTheDocument();
});

it("should dismiss an active item with its current revision", async () => {
    render(<ButlerProactiveCenter open onOpenChange={vi.fn()} enabled />);
    fireEvent.click(await screen.findByRole("button", { name: "不再跟进" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_butler_proactive_item",
        expect.objectContaining({ id: 1, revision: 2, action: "dismiss" })));
});

it("should disable running now while proactive is off", async () => {
    render(<ButlerProactiveCenter open onOpenChange={vi.fn()} enabled={false} />);
    await screen.findByText("妈妈生日");
    expect(screen.getByRole("button", { name: "立即整理一次" })).toBeDisabled();
});

it("should show the load failure reason", async () => {
    invoke.mockRejectedValue("database is locked");
    render(<ButlerProactiveCenter open onOpenChange={vi.fn()} enabled />);
    expect(await screen.findByRole("alert")).toHaveTextContent("读取主动整理内容失败：database is locked");
});

it("should display active watches tab and trigger immediate watch patrol", async () => {
    render(<ButlerProactiveCenter open onOpenChange={vi.fn()} enabled />);
    const watchTab = await screen.findByRole("tab", { name: "持续关注 1" });
    fireEvent.mouseDown(watchTab);
    fireEvent.click(watchTab);
    expect(await screen.findByText("PR #142 修复同步锁")).toBeInTheDocument();
    expect(screen.getByText("CI 通过，等待 Review")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "立即巡检" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("run_butler_proactive_watch_now", { id: 7 }));

    const runsTab = screen.getByRole("tab", { name: "整理手记" });
    fireEvent.mouseDown(runsTab);
    fireEvent.click(runsTab);
    expect(screen.queryByText("轻量侦察 → 主力深挖")).toBeNull();
    expect(screen.queryByRole("button", { name: "查看侦察" })).toBeNull();
    fireEvent.click(screen.getAllByRole("button", { name: "详情" })[0]);
    expect(screen.getByText("轻量侦察 → 主力深挖")).toBeInTheDocument();
    expect(screen.getByText("翻看：项目讨论")).toBeInTheDocument();
    expect(screen.getByText("巡检：PR #142 修复同步锁")).toBeInTheDocument();
    expect(screen.getByText("MCP：github")).toBeInTheDocument();
    expect(screen.getByText("Skill：lark-im")).toBeInTheDocument();
});

it("should show the previous result and retry time when a manual patrol misses the watch", async () => {
    const original = content.watches[0];
    const retryAt = original.last_checked_at + 15 * 60;
    let retry = false;
    invoke.mockImplementation(async (cmd: string) => {
        if (cmd === "run_butler_proactive_watch_now") {
            retry = true;
            return "本轮未取得巡检结果，已安排补查";
        }
        return { ...content, watches: [{ ...original, check_status: retry ? "retry" : null,
            next_check_at: retry ? retryAt : original.next_check_at }] };
    });
    render(<ButlerProactiveCenter open onOpenChange={vi.fn()} enabled />);
    const tab = await screen.findByRole("tab", { name: "持续关注 1" });
    fireEvent.mouseDown(tab);
    fireEvent.click(tab);
    fireEvent.click(await screen.findByRole("button", { name: "立即巡检" }));
    expect(await screen.findByText("待补查")).toBeInTheDocument();
    expect(screen.getByText(/上次检查/)).not.toBeVisible();
    fireEvent.click(screen.getByText("关注详情"));
    expect(screen.getByText(/上次检查/)).toBeVisible();
    expect(screen.getByText(/上次检查/)).toHaveTextContent(`上次检查 ${new Date(original.last_checked_at * 1000).toLocaleString()}`);
    expect(screen.getByText(`预计补查 ${new Date(retryAt * 1000).toLocaleString()}`)).toBeVisible();
    expect(screen.getByText(original.last_summary)).toBeInTheDocument();
    expect(toast.message).toHaveBeenCalledWith("本轮未取得巡检结果，已安排补查");
});

it("should keep the first check unconfirmed when the patrol fails", async () => {
    let running = false;
    invoke.mockImplementation(async (cmd: string) => {
        if (cmd === "run_butler_proactive_watch_now") {
            running = true;
            throw new Error("审批服务连接超时");
        }
        return { ...content, watches: [{ ...content.watches[0], check_status: running ? "retry" : null,
            last_checked_at: null, last_summary: "" }] };
    });
    render(<ButlerProactiveCenter open onOpenChange={vi.fn()} enabled />);
    const tab = await screen.findByRole("tab", { name: "持续关注 1" });
    fireEvent.mouseDown(tab);
    fireEvent.click(tab);
    fireEvent.click(await screen.findByRole("button", { name: "立即巡检" }));
    expect(await screen.findByText("待补查")).toBeInTheDocument();
    expect(screen.getByText(/暂无检查结果/).parentElement).toHaveTextContent("预计补查");
    expect(toast.error).toHaveBeenCalledWith("巡检失败：审批服务连接超时");
});

it("keeps a draft on concurrent rescheduling and never saves old timing under the new revision", async () => {
    render(<ButlerProactiveCenter open onOpenChange={vi.fn()} enabled />);
    fireEvent.click(await screen.findByRole("button", { name: "编辑" }));
    fireEvent.change(screen.getByLabelText("事项标题"), { target: { value: "家人生日" } });
    invoke.mockResolvedValueOnce({ ...content, items: [{ ...content.items[0], revision: 3, date: "05-11" }] });
    await act(async () => { refresh(); });
    expect(await screen.findByRole("alert")).toHaveTextContent("事项已更新");
    expect(screen.getByLabelText("事项标题")).toHaveValue("家人生日");
    expect(screen.getByRole("alert")).toHaveTextContent("05-11");
    fireEvent.change(screen.getByLabelText("提醒日期"), { target: { value: "05-12" } });
    expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
    fireEvent.change(screen.getByLabelText("提醒日期"), { target: { value: "03-14" } });
    fireEvent.click(screen.getByRole("button", { name: "仅保存标题" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("update_butler_proactive_item",
        expect.objectContaining({ revision: 3, title: "家人生日", timing: undefined })));
});

it("opens both execution records even when the deep stage failed", async () => {
    invoke.mockResolvedValueOnce({ ...content, runs: [{ ...content.runs[0], conversation: 88, status: "failed",
        trace: { ...content.runs[0].trace, scout_conversation: 77 } }] });
    render(<ButlerProactiveCenter open onOpenChange={vi.fn()} enabled />);
    await screen.findByText("妈妈生日");
    fireEvent.mouseDown(screen.getByRole("tab", { name: "整理手记" }));
    fireEvent.click((await screen.findAllByRole("button", { name: "详情" }))[0]);
    fireEvent.click(await screen.findByRole("button", { name: "查看侦察" }));
    fireEvent.click(screen.getByRole("button", { name: "查看深挖" }));
    expect(invoke).toHaveBeenCalledWith("open_butler_proactive_run", { conversation: 77 });
    expect(invoke).toHaveBeenCalledWith("open_butler_proactive_run", { conversation: 88 });
});

it("labels watch icons and lets the user cancel deletion", async () => {
    invoke.mockResolvedValueOnce({ ...content, watches: [{ ...content.watches[0], source_conversation_id: 10 }] });
    render(<><ButlerProactiveCenter open onOpenChange={vi.fn()} enabled /><ConfirmHost /></>);
    fireEvent.mouseDown(await screen.findByRole("tab", { name: "持续关注 1" }));
    for (const name of ["来源", "立即巡检", "暂停", "已闭环", "删除"]) {
        expect(screen.getByRole("button", { name })).toHaveAttribute("title", name);
    }
    fireEvent.click(screen.getByRole("button", { name: "删除" }));
    fireEvent.click(await screen.findByRole("button", { name: "取消" }));
    expect(invoke).not.toHaveBeenCalledWith("update_butler_proactive_watch", expect.anything());
});
