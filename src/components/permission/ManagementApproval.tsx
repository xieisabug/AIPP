import { useState, type ReactNode } from "react";
import { ArrowRight } from "lucide-react";
import { useAssistantListListener } from "@/hooks/useAssistantListListener";
import { CODEX_APPROVAL_POLICIES, CODEX_APPROVALS_REVIEWERS, CODEX_SANDBOX_MODES, permissionLabel } from "@/data/agentPermissions";
import { ApprovalFields, RawRequestDetails, RawText, Row, ToolPanel } from "./ToolCallDetails";
import { isRecord, parseJson } from "./toolCallView";

type Fields = Record<string, unknown>;

// 审批绑定的是编号。名称只用于辨认目标，不能用发起请求的助手名代替。
function TargetAssistant({ id }: { id: number }) {
    const [name, setName] = useState<string>();
    useAssistantListListener({
        initial: true,
        onAssistantListChanged: list => setName(list.find(item => item.id === id)?.name),
        onError: () => setName(undefined),
    });
    return <>{name && <bdi>{name} </bdi>}#{id}</>;
}

const fieldLabels = new Map(Object.entries({
    codex_sandbox: "Codex 沙箱", codex_approval_policy: "审批策略", codex_approvals_reviewer: "审批方式",
    acp_working_directory: "工作目录", agent_workspace: "工作目录授予的信任范围",
    tool_review_mode: "通道工具审核", aipp_tool_review_mode: "AIPP 工具审核", stream: "流式输出",
}));

function displayValue(key: string, value: unknown) {
    if (value == null) return "未设置";
    if (typeof value === "boolean") return value ? "开启" : "关闭";
    if (typeof value !== "string") return JSON.stringify(value);
    switch (key) {
        case "codex_sandbox": return permissionLabel(CODEX_SANDBOX_MODES, value);
        case "codex_approval_policy": return permissionLabel(CODEX_APPROVAL_POLICIES, value);
        case "codex_approvals_reviewer": return permissionLabel(CODEX_APPROVALS_REVIEWERS, value);
        case "tool_review_mode":
        case "aipp_tool_review_mode":
            if (value === "off") return "关闭自动审核";
            if (value === "auto_model") return "模型自动审核";
            if (value === "auto_model_if_configured") return "已配置模型时自动审核";
    }
    return value;
}

function permissionRows(args: Fields, before: Fields, after: Fields) {
    const prev = before.permissions;
    const next = after.permissions;
    const { set, remove } = args;
    if (!isRecord(prev) || !isRecord(next) || !isRecord(set) || !Array.isArray(remove)
        || !remove.every(key => typeof key === "string")) return;
    // 同一次设置可能同时影响通道、内置工具审核和文件信任。也要显示恢复继承但当前值不变的项。
    const keys = new Set([...Object.keys(prev), ...Object.keys(next), ...Object.keys(set), ...remove]);
    const rows: ReactNode[] = [];
    for (const key of keys) {
        const inherited = remove.includes(key);
        const explicit = Object.hasOwn(set, key);
        if (prev[key] === next[key] && !explicit && !inherited) continue;
        const tracked = Object.hasOwn(prev, key) || Object.hasOwn(next, key);
        rows.push(<Row key={key} label={fieldLabels.get(key) ?? key}>
            <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                {tracked && <>
                    <span className="text-muted-foreground">{displayValue(key, prev[key])}</span>
                    <ArrowRight className="size-3.5 text-muted-foreground" aria-label="改为" />
                    <span className="font-medium">{displayValue(key, next[key])}</span>
                </>}
                {explicit && (!tracked || set[key] !== next[key]) && <span>设为 {displayValue(key, set[key])}</span>}
                {inherited && <span className="rounded bg-muted px-1.5 text-xs text-muted-foreground">恢复继承</span>}
            </div>
        </Row>);
    }
    return rows.length ? rows : undefined;
}

function workspaceRows(args: Fields, before: Fields, after: Fields) {
    const prev = before.workspace_paths;
    const next = after.workspace_paths;
    if (typeof args.path !== "string" || !Array.isArray(prev) || !Array.isArray(next)
        || ![...prev, ...next].every(path => typeof path === "string")) return;
    const added = next.filter(path => !prev.includes(path));
    return <>
        {!added.includes(args.path) && <Row label="申请目录"><bdi>{args.path}</bdi></Row>}
        {added.length > 0 && <Row label="新增信任范围">
            {added.map(path => <div key={path}>{path} 及其子目录</div>)}
        </Row>}
        <Row label="已登记工作区">{prev.length} 个 → {next.length} 个</Row>
    </>;
}

function managementPanel(action: string, args: Fields, resource: Fields) {
    if (action === "assistant.grant_workspace" || action === "assistant.patch_agent_permissions") {
        const workspace = action === "assistant.grant_workspace";
        const id = args.assistant_id;
        const { before, after } = resource;
        if (typeof id !== "number" || !isRecord(before) || !isRecord(after)
            || before.assistant_id !== id || after.assistant_id !== id) return;
        const rows = workspace ? workspaceRows(args, before, after) : permissionRows(args, before, after);
        if (!rows) return;
        return {
            question: workspace ? "允许添加可信工作区吗？" : "允许修改助手权限吗？",
            title: workspace ? "可信工作区" : "助手权限变更",
            rows: <><Row label="目标助手"><TargetAssistant key={id} id={id} /></Row>{rows}</>,
            impact: workspace ? "内置文件工具将持续信任该目录及其子目录" : "保存后对后续请求持续生效",
        };
    }
    const target = resource.approved_resource;
    if (resource._type !== action || !isRecord(target)) return;
    const name = typeof target.name === "string" ? target.name : "";
    const assistant = target.assistant_id;
    if (action === "conversation.delete" && typeof args.conversation_id === "number" && target.conversation_id === args.conversation_id) {
        return {
            question: "允许永久删除会话吗？", title: "删除会话",
            rows: <>
                <Row label="会话"><bdi>{name}</bdi> #{args.conversation_id}</Row>
                {typeof assistant === "number" && <Row label="所属助手"><TargetAssistant key={assistant} id={assistant} /></Row>}
                {typeof target.message_count === "number" && <Row label="消息">{target.message_count} 条</Row>}
            </>,
            impact: "消息、附件和工具调用记录将一并删除，无法撤销。开启同步后，其他设备也会删除该会话。",
            destructive: true,
        };
    }
    if (action === "schedule.delete" && typeof args.task_id === "number" && target.id === args.task_id) {
        return {
            question: "允许删除定时任务吗？", title: "删除定时任务",
            rows: <>
                <Row label="任务"><bdi>{name}</bdi> #{args.task_id}</Row>
                {typeof assistant === "number" && <Row label="执行助手"><TargetAssistant key={assistant} id={assistant} /></Row>}
                {typeof target.schedule_expr === "string" && <Row label="执行计划">{target.schedule_expr}</Row>}
            </>,
            impact: "任务将停止调度，已有的运行记录也会删除，无法恢复。",
            destructive: true,
        };
    }
}

export function describeManagementApproval(raw: string) {
    const data = parseJson(raw);
    if (!isRecord(data) || typeof data.动作 !== "string" || !isRecord(data.参数)) return;
    const resource = data.操作对象;
    const panel = isRecord(resource) && managementPanel(data.动作, data.参数, resource);
    if (!panel) {
        const error = isRecord(resource) && typeof resource.error === "string" ? resource.error : undefined;
        return {
            question: "允许执行管理操作吗？",
            body: <ToolPanel title={data.动作} kind="superadmin_execute">
                <div className="space-y-2 p-3.5">
                    {error && <p role="alert" className="text-destructive [overflow-wrap:anywhere]">权限预览失败，无法执行。{error}</p>}
                    <RawText text={raw} />
                </div>
            </ToolPanel>,
        };
    }
    return {
        question: panel.question,
        body: <div>
            <ToolPanel kind="superadmin_execute" title={<>
                {panel.title}
                {!panel.destructive && <span className="ml-2 inline-block text-xs font-normal text-muted-foreground">{panel.impact}</span>}
            </>}>
                <ApprovalFields>{panel.rows}</ApprovalFields>
                {panel.destructive && <p className="border-t px-3.5 py-2.5 text-[13px] text-destructive">{panel.impact}</p>}
            </ToolPanel>
            <RawRequestDetails><RawText text={raw} /></RawRequestDetails>
        </div>,
    };
}
