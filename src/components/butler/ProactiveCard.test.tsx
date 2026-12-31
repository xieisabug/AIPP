import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import ProactiveCard from "./ProactiveCard";
import { type Delivery } from "./proactiveApi";

const { invoke } = vi.hoisted(() => ({invoke:vi.fn()}));
vi.mock("@tauri-apps/api/core", () => ({invoke}));
vi.mock("@/components/mcp-tool-components/MessagePreviewToolCall", () => ({default:()=> <p>指定的最终简报</p>}));
const data:Delivery={origin:"butler_proactive",role:"result",kind:"proposal",revision:2,uuid:"abc",delivery:4,item:5,source:10,position:11,stage:"due"};
beforeEach(()=>{invoke.mockReset();});
afterEach(cleanup);

it("keeps the editor separate from confirmation and requires a fresh review before sending", async () => {
    let instruction = "提醒复诊";
    invoke.mockImplementation(async (cmd, args) => {
        if (cmd === "get_butler_proactive_card") return { item: 5, delivery: 4, state: "active", status: "delivered" };
        if (cmd === "update_butler_proactive_item") { instruction = args.title; return; }
        return { status: "confirm", assistant: 8, revision: 2, name: "教练", instruction };
    });
    render(<ProactiveCard data={data} conversation={10} message={12} />);
    await screen.findByText("提醒复诊");
    fireEvent.click(screen.getByRole("button", { name: "改一下再发" }));
    expect(screen.getByText(/教练/)).toBeInTheDocument();
    expect(screen.getAllByRole("button")).toHaveLength(2);
    expect(screen.queryByRole("button", { name: "改一下再发" })).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("待执行指令"), { target: { value: "改到周六提醒" } });
    fireEvent.click(screen.getByRole("button", { name: "保存并核对" }));
    expect(await screen.findByRole("button", { name: "采纳并执行" })).toBeEnabled();
    expect(screen.queryByLabelText("待执行指令")).toBeNull();
    expect(screen.getByText("改到周六提醒")).toBeInTheDocument();
    expect(invoke).not.toHaveBeenCalledWith("accept_butler_proactive_proposal",
        expect.objectContaining({ confirmedAssistant: 8 }));
});

it("should show the confirmed target and instruction before dispatching and opening its receipt",async()=>{
    invoke.mockImplementation(async (cmd, args)=>{
        if(cmd==="get_butler_proactive_card") return {item:5,delivery:4,state:"active",status:"delivered"};
        return args.confirmedAssistant ? {status:"sent",conversation:42,message:90} :
            {status:"confirm",assistant:8,revision:2,name:"健身教练",instruction:"安排周五复查"};
    });
    const open=vi.fn();
    window.addEventListener("butler-proactive-open",open);
    try {
        render(<ProactiveCard data={data} conversation={10} message={12}/>);
        expect(await screen.findByText("安排周五复查")).toBeInTheDocument();
        expect(screen.getByText(/健身教练/)).toBeInTheDocument();
        fireEvent.click(screen.getByRole("button",{name:"采纳并执行"}));
        await waitFor(()=>expect(open).toHaveBeenCalledOnce());
        expect((open.mock.calls[0][0] as CustomEvent).detail).toEqual({conversation:42,position:90});
        expect(invoke).toHaveBeenCalledWith("accept_butler_proactive_proposal",{id:5,revision:2,confirmedAssistant:8,confirmedInstruction:"安排周五复查"});
    } finally {window.removeEventListener("butler-proactive-open",open);}
});

it("should offer only acknowledge and detail on a notice, opening the brief and confirming the delivery",async()=>{
    invoke.mockResolvedValue({item:5,delivery:4,state:"active",status:"delivered"});
    render(<ProactiveCard data={{...data,kind:"prep_topic",brief:9}} conversation={10} message={12}/>);
    fireEvent.click(await screen.findByRole("button",{name:"查看详情"}));
    expect(screen.getByText("指定的最终简报")).toBeInTheDocument();
    expect(screen.queryByRole("button",{name:"明天再提醒"})).not.toBeInTheDocument();
    expect(screen.queryByRole("button",{name:"不再跟进"})).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button",{name:"知道了"}));
    expect(await screen.findByText("已确认本次提醒")).toBeInTheDocument();
    expect(invoke).toHaveBeenCalledWith("update_butler_proactive_item",expect.objectContaining({id:5,action:"done",deliveryId:4}));
});

it("should jump to the source message as detail when a notice has no brief",async()=>{
    invoke.mockResolvedValue({item:5,delivery:4,state:"active",status:"delivered"});
    const open=vi.fn();
    window.addEventListener("butler-proactive-open",open);
    try {
        render(<ProactiveCard data={{...data,kind:"prep_topic"}} conversation={10} message={12}/>);
        fireEvent.click(await screen.findByRole("button",{name:"查看详情"}));
        expect((open.mock.calls[0][0] as CustomEvent).detail).toEqual({conversation:10,position:11});
    } finally {window.removeEventListener("butler-proactive-open",open);}
});

it("should hide local controls when a synced message has no matching delivery",async()=>{
    invoke.mockResolvedValue(null);
    render(<ProactiveCard data={data} conversation={33} message={8}/>);
    expect(await screen.findByText("此提醒可在发出它的设备上管理")).toBeInTheDocument();
    expect(screen.queryByRole("button",{name:"采纳并执行"})).not.toBeInTheDocument();
});

it("should open the quoted conversation and keep a revised plan visible when reopening a suggestion", async () => {
    invoke.mockImplementation(async cmd => cmd === "get_butler_proactive_card"
        ? { item: 5, delivery: 4, revision: 3, state: "active", status: "delivered", reason: "之前计划周五复查。" }
        : { status: "confirm", assistant: 8, revision: 3, name: "教练", instruction: "改到周六提醒" });
    const open = vi.fn();
    window.addEventListener("butler-proactive-open", open);
    try {
        render(<ProactiveCard data={data} conversation={10} message={12} />);
        expect(await screen.findByText("改到周六提醒")).toBeInTheDocument();
        fireEvent.click(screen.getByRole("button", { name: "查看相关对话" }));
        expect((open.mock.calls[0][0] as CustomEvent).detail).toEqual({ conversation: 10, position: 11 });
        fireEvent.click(screen.getByRole("button", { name: "暂不需要" }));
        expect(await screen.findByText("已停止跟进")).toBeInTheDocument();
        expect(screen.queryByText("改到周六提醒")).toBeNull();
    } finally {
        window.removeEventListener("butler-proactive-open", open);
    }
});

it("should display a replaced instruction and wait for a second confirmation", async () => {
    const confirmed: string[] = [];
    invoke.mockImplementation(async (cmd, args) => {
        if (cmd === "get_butler_proactive_card") return {item:5, delivery:4, state:"active", status:"delivered"};
        if (args.confirmedAssistant) confirmed.push(args.confirmedInstruction);
        return {status:"confirm", assistant:8, revision:2, name:"教练", instruction:confirmed.length ? "预约复诊" : "提醒复诊"};
    });
    render(<ProactiveCard data={data} conversation={10} message={12}/>);
    expect(await screen.findByText("提醒复诊")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button",{name:"采纳并执行"}));
    expect(await screen.findByText("预约复诊")).toBeInTheDocument();
    expect(confirmed).toEqual(["提醒复诊"]);
    fireEvent.click(screen.getByRole("button",{name:"采纳并执行"}));
    await waitFor(() => expect(confirmed).toEqual(["提醒复诊","预约复诊"]));
});

it.each([true, false])("should show the reason once and require review before dispatch when includes_reason=%s", async includes_reason => {
    const reason = "上次导出中断，昨晚复核时仍缺少修订版。";
    const instruction = "复查后导出到 out/revised.mp4";
    invoke.mockImplementation(async (cmd, args) => {
        if (cmd === "get_butler_proactive_card") {
            return { item: 5, delivery: 4, revision: 2, state: "active", status: "delivered", reason };
        }
        if (args.confirmedAssistant) return { status: "sent" };
        return { status: "confirm", assistant: 8, revision: 2, name: "编辑", instruction };
    });
    render(<>
        {includes_reason && <p>{reason}</p>}
        <ProactiveCard data={{ ...data, includes_reason }} conversation={10} message={12} />
    </>);
    await screen.findByText(/交给 编辑 执行/);
    expect(screen.getAllByText(reason)).toHaveLength(1);
    expect(screen.queryByText(instruction)).toBeNull();
    expect(screen.queryByRole("button", { name: "采纳并执行" })).toBeNull();
    const preview = screen.getByRole("button", { name: "查看执行方案" });
    preview.focus();
    fireEvent.click(preview);
    expect(screen.getByRole("button", { name: "采纳并执行" })).not.toHaveFocus();
    expect(screen.getByText(instruction)).toBeInTheDocument();
    expect(invoke).not.toHaveBeenCalledWith("accept_butler_proactive_proposal", expect.objectContaining({ confirmedAssistant: 8 }));
    fireEvent.click(screen.getByRole("button", { name: "收起执行方案" }));
    expect(screen.queryByText(instruction)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "查看执行方案" }));
    fireEvent.click(screen.getByRole("button", { name: "采纳并执行" }));
    expect(await screen.findByText("已派发")).toBeInTheDocument();
    expect(invoke).toHaveBeenCalledWith("accept_butler_proactive_proposal",
        { id: 5, revision: 2, confirmedAssistant: 8, confirmedInstruction: instruction });
});

it("should support multiple evidence jumps, switching target assistant, and marking proposal resolved", async () => {
    let assistantId = 8;
    let assistantName = "开发助手";
    let instruction = "把发版检查沉淀成 Skill";
    invoke.mockImplementation(async (cmd, args) => {
        if (cmd === "get_butler_proactive_card") {
            return {
                item: 5,
                delivery: 4,
                revision: 2,
                state: "active",
                status: "delivered",
                sources: [
                    { conversation: 10, position: 11, title: "开发助手", quote: "每次发版先跑构建检查" },
                    { conversation: 12, position: 21, title: "发布助手", quote: "再生成更新日志和封面" },
                    { conversation: 15, position: 31, title: "测试助手", quote: "最后核对移动端编译条件" },
                ],
            };
        }
        if (cmd === "update_butler_proactive_item") {
            if (args.action === "edit_proposal") {
                instruction = args.title;
                if (args.ownerAssistantId === 9) {
                    assistantId = 9;
                    assistantName = "技能助手";
                }
            }
            return;
        }
        return {
            status: "confirm",
            assistant: assistantId,
            revision: 2,
            name: assistantName,
            instruction,
            candidates: [
                { id: 1, name: "总管家" },
                { id: 8, name: "开发助手" },
                { id: 9, name: "技能助手" },
            ],
        };
    });
    const open = vi.fn();
    window.addEventListener("butler-proactive-open", open);
    try {
        render(<ProactiveCard data={data} conversation={10} message={12} />);
        expect(await screen.findByText("把发版检查沉淀成 Skill")).toBeInTheDocument();

        // 展开多条依据并跳转第 2 条
        fireEvent.click(screen.getByRole("button", { name: "查看依据（3）" }));
        const jumps = screen.getAllByRole("button", { name: "跳转" });
        expect(jumps).toHaveLength(3);
        fireEvent.click(jumps[1]);
        expect((open.mock.calls[0][0] as CustomEvent).detail).toEqual({ conversation: 12, position: 21 });

        // 改选目标助手并保存核对
        fireEvent.click(screen.getByRole("button", { name: "改一下再发" }));
        fireEvent.change(screen.getByLabelText("目标助手"), { target: { value: "9" } });
        fireEvent.click(screen.getByRole("button", { name: "保存并核对" }));
        await waitFor(() => expect(screen.getByText(/交给 技能助手 执行/)).toBeInTheDocument());
        expect(invoke).toHaveBeenCalledWith(
            "update_butler_proactive_item",
            expect.objectContaining({ id: 5, action: "edit_proposal", ownerAssistantId: 9 }),
        );

        // 标记已解决（区别于暂不需要）
        fireEvent.click(screen.getByRole("button", { name: "已解决" }));
        expect(await screen.findByText("已标记为已解决")).toBeInTheDocument();
        expect(invoke).toHaveBeenCalledWith(
            "update_butler_proactive_item",
            expect.objectContaining({ id: 5, action: "resolve", deliveryId: 4 }),
        );
    } finally {
        window.removeEventListener("butler-proactive-open", open);
    }
});
