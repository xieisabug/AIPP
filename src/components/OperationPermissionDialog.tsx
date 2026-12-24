import {RequestCommand} from "./schedule/CommandRules";
import { useApprovalPrivacy } from "./permission/useApprovalPrivacy";
import { AskPresentationContext } from "./ask/AskPresentationContext";
import { ReviewModelHint } from "./mcp-tool-components/ReviewModelHint";
import {
    AlertDialog,
    AlertDialogContent,
    AlertDialogDescription,
    AlertDialogFooter,
    AlertDialogHeader,
    AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { type ReactNode, useContext, useLayoutEffect, useMemo, useRef } from "react";
import { createPortal } from "react-dom";
import { usePermissionHost } from "./conversation/ComposerPermissionSlot";
import { ApprovalActions, type ApprovalAction } from "./permission/ApprovalActions";
import { Info, ShieldAlert } from "lucide-react";
import { RawRequestDetails, RawText, ToolCallDetails, ToolPanel } from "./permission/ToolCallDetails";
import { batchApprovalLabel, describeToolCall, isRecord, parseJson, permissionQuestion } from "./permission/toolCallView";
import { approvalLabels } from "./permission/approvalLabels";
import { describeManagementApproval } from "./permission/ManagementApproval";
import { acpToolView, openCodeToolView } from "./permission/agentPermissionView";

// Re-export types from InlineInteractionCards for backward compatibility
export type {
    AskUserQuestionOption,
    AskUserQuestionItem,
    AskUserQuestionMetadata,
    AskUserQuestionRequest,
    PreviewFileItem,
    PreviewFileMetadata,
    PreviewFileRequest,
} from "./InlineInteractionCards";

export interface OperationPermissionRequest {
    request_id: string;
    operation: string;
    path: string;
    conversation_id?: number;
    /** 发起请求的助手（后端按会话附上）。 */
    assistant_name?: string;
}

export interface AcpPermissionOption {
    option_id: string;
    name: string;
    kind: string;
}

export interface AcpPermissionRequest {
    request_id: string;
    conversation_id?: number;
    agent_kind?: "acp" | "codex_app_server" | string;
    tool_call_id: string;
    /** 发起请求的助手（后端按会话附上）。 */
    assistant_name?: string;
    title?: string;
    kind?: string;
    parameters?: string;
    options: AcpPermissionOption[];
    /** Present when AIPP's model review ran first and handed the decision to the user. */
    review?: { verdict: string; reason: string };
}

interface OperationPermissionDialogProps {
    request: OperationPermissionRequest | null;
    isOpen: boolean;
    inline?: boolean;
    isSubmitting?: boolean;
    onDecision: (
        requestId: string,
        decision: 'allow' | 'allow_for_conversation' | 'allow_for_assistant' | 'allow_and_save' | 'deny'
    ) => void;
    errorMessage?: string | null;
}

interface AcpPermissionDialogProps {
    request: AcpPermissionRequest | null;
    isOpen: boolean;
    inline?: boolean;
    isSubmitting?: boolean;
    onDecision: (requestId: string, optionId?: string, cancelled?: boolean) => void;
    errorMessage?: string | null;
}

const operationLabels: Record<string, string> = {
    superadmin_execute: "管理操作（仅本次批准）",
    read_file: "读取文件",
    write_file: "写入文件",
    edit_file: "编辑文件",
    list_directory: "列出目录",
};

export function PermissionSurface({ conversationId, open, inline, assistant, channel, question, actions, children }: {
    conversationId?: number;
    open: boolean;
    inline?: boolean;
    assistant?: string;
    channel: string;
    question: string;
    actions: ReactNode;
    children: ReactNode;
}) {
    const titleRef = useRef<HTMLHeadingElement>(null);
    const compact = useContext(AskPresentationContext);
    const reveal = useApprovalPrivacy();
    const host = usePermissionHost(inline ? undefined : conversationId);
    useLayoutEffect(() => {
        if (!host || !open) return;
        const composer = host.parentElement;
        const input = composer?.querySelector<HTMLElement>(".input-area-textarea-container");
        if (!composer || !input) return;
        const align = () => {
            const box = input.getBoundingClientRect();
            const root = composer.getBoundingClientRect();
            host.style.left = (box.left - root.left) + "px";
            host.style.width = box.width + "px";
            const below = host.dataset.placement === "top";
            host.style.top = (below ? box.bottom - root.top + 6 : box.top - root.top - 6) + "px";
            const viewport = window.visualViewport;
            const edge = viewport?.offsetTop ?? 0;
            const free = below ? edge + (viewport?.height ?? innerHeight) - box.bottom : box.top - edge;
            host.style.setProperty("--approval-space", Math.max(0, free - 14) + "px");
        };
        align();
        const observer = new ResizeObserver(align);
        observer.observe(input);
        observer.observe(composer);
        window.addEventListener("resize", align);
        window.visualViewport?.addEventListener("resize", align);
        return () => {
            observer.disconnect();
            window.removeEventListener("resize", align);
            window.visualViewport?.removeEventListener("resize", align);
        };
    }, [host, open]);
    if (!open) return null;
    if (compact && inline) {
        return <div className="ask-permission">
            <div className="min-h-0 overflow-auto">{children}</div>
            {actions}
        </div>;
    }
    const source = [assistant?.trim(), channel].filter(Boolean).join(" · ");
    if (reveal) {
        question = "待处理请求";
        children = <div>审批详情已遮盖</div>;
        actions = reveal;
    }
    if (inline || host) {
        const card = (
            <div data-reminder-card="" className="grid max-h-[var(--approval-height,48dvh)] min-w-0 grid-rows-[minmax(0,1fr)_auto] gap-2 overflow-hidden rounded-xl border bg-background px-3 py-2 text-sm shadow-lg">
                <details open className="min-h-0 min-w-0 overflow-y-auto overscroll-contain">
                    <summary className="sticky top-0 z-10 cursor-pointer bg-background font-semibold [overflow-wrap:anywhere]">
                        <ShieldAlert className="mx-1 inline-block size-4 text-amber-600 dark:text-amber-400" aria-hidden />
                        {question}
                        {!reveal && <span className="ml-2 text-xs font-normal text-muted-foreground">{source}</span>}
                    </summary>
                    <div className="mt-2">{children}</div>
                </details>
                <div className="max-h-[calc(var(--approval-height,48dvh)*0.55)] overflow-y-auto">{actions}</div>
            </div>);
        return host ? createPortal(card, host) : card;
    }
    return <AlertDialog open>
        <AlertDialogContent className="max-h-[calc(100dvh-2rem)] w-[calc(100vw-2rem)] grid-rows-[minmax(0,1fr)_auto] gap-0 overflow-hidden rounded-[14px] p-0 shadow-xl sm:max-w-xl" onOpenAutoFocus={event => {
            event.preventDefault();
            titleRef.current?.focus();
        }}>
            <AlertDialogHeader className="min-h-0 min-w-0 gap-4 overflow-y-auto overscroll-contain p-4 pb-3 text-left sm:px-[22px] sm:pt-[22px]">
                <AlertDialogTitle ref={titleRef} tabIndex={-1} className="flex items-center gap-3 text-base outline-none sm:text-lg">
                    <span className="grid size-11 shrink-0 place-items-center rounded-xl bg-amber-100/70 text-amber-700 dark:bg-amber-950 dark:text-amber-300">
                        <ShieldAlert className="size-6" aria-hidden />
                    </span>
                    <span className="min-w-0 [overflow-wrap:anywhere]">
                        {question}
                        {!reveal && <span className="mt-0.5 block text-[13px] font-normal text-muted-foreground">{source}</span>}
                    </span>
                </AlertDialogTitle>
                <AlertDialogDescription asChild><div className="min-w-0 text-left text-sm text-foreground">{children}</div></AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter className="block max-h-[50dvh] min-w-0 overflow-y-auto border-t px-4 py-3.5 sm:px-[22px]">{actions}</AlertDialogFooter>
        </AlertDialogContent>
    </AlertDialog>;
}

export function OperationPermissionDialog({
    request,
    isOpen,
    inline,
    isSubmitting = false,
    onDecision,
    errorMessage,
}: OperationPermissionDialogProps) {
    if (!request) return null;

    const operationLabel = operationLabels[request.operation] || request.operation;
    const oneTimeOnly = request.operation === "superadmin_execute";
    const management = oneTimeOnly ? describeManagementApproval(request.path) : undefined;

    const decide = (decision: Parameters<OperationPermissionDialogProps["onDecision"]>[1]) =>
        onDecision(request.request_id, decision);

    return (
        <PermissionSurface key={request.request_id} conversationId={request.conversation_id} open={isOpen} inline={inline}
            assistant={request.assistant_name} channel={request.assistant_name?.trim() ? "" : "操作权限请求"}
            question={oneTimeOnly ? management?.question ?? "允许执行管理操作吗？" : operationLabels[request.operation] ? `允许${operationLabel}吗？` : "允许执行此操作吗？"}
            actions={<ApprovalActions disabled={isSubmitting} actions={[
                { role: "deny", onClick: () => decide("deny") },
                {
                    role: "allow",
                    onClick: () => decide("allow"),
                    options: oneTimeOnly ? undefined : [
                        {
                            label: approvalLabels.allowSession,
                            description: "本会话可访问上一级目录及其内容",
                            onSelect: () => decide("allow_for_conversation"),
                        },
                        {
                            label: "添加到助手工作区",
                            description: "允许此助手在其他会话中访问该目录",
                            onSelect: () => decide("allow_for_assistant"),
                        },
                        {
                            label: "加入全局白名单",
                            description: "允许所有助手访问该目录",
                            onSelect: () => decide("allow_and_save"),
                        },
                    ],
                },
            ]} />}>
            <div className="min-w-0 space-y-3">
                {management?.body ?? <ToolPanel title={operationLabel} kind={request.operation}>
                    <div className="whitespace-pre-wrap p-3.5 font-mono text-[13px] [overflow-wrap:anywhere]">{request.path}</div>
                </ToolPanel>}
                {oneTimeOnly && (
                    <p className="flex gap-2 text-xs leading-relaxed text-muted-foreground">
                        <Info className="mt-0.5 size-4 shrink-0" aria-hidden />
                        <span>仅批准本次操作。请求在发起 5 分钟后失效，目标或参数变化时需重新批准。</span>
                    </p>
                )}
                {errorMessage ? (
                    <p className="text-xs text-destructive">{errorMessage}</p>
                ) : null}
            </div>
        </PermissionSurface>
    );
}

// The native ACP bridge maps this reserved choice to ACP's cancelled outcome.
const bridgeCancelOption = "__aipp_cancel_permission__";

function agentAction(agent: string | undefined, option: AcpPermissionOption): ApprovalAction {
    if (["antigravity", "kiro"].includes(agent ?? "") && option.option_id === bridgeCancelOption) return { role: "cancel" };
    if (agent === "codex_app_server") {
        switch (option.option_id) {
            case "accept": return { role: "allow" };
            case "acceptForSession": return { role: "session" };
            case "decline": return { role: "deny", label: option.name };
            case "cancel": return option.kind === "reject_always"
                ? { role: "abort", label: option.name }
                : { role: "cancel", label: option.name };
            default: return { role: "scope", label: option.name };
        }
    }
    switch (option.kind) {
        case "allow_once": return { role: "allow" };
        case "reject_once": return { role: "deny" };
        case "allow_always": return { role: "scope", label: agent === "opencode" && option.option_id === "always"
            ? approvalLabels.rememberRule : agent === "antigravity" || agent === "kiro" ? `始终允许（由 ${agent === "kiro" ? "Kiro" : "Antigravity"} 保存）` : "始终允许" };
        case "reject_always": return { role: "scope", label: "始终拒绝" };
        default: return { role: "scope", label: option.name || "未知选项" };
    }
}

interface PermissionContent {
    view: ReturnType<typeof describeToolCall>;
    labels?: Map<string, string>;
    description?: string;
    question?: string;
    plainText?: boolean;
}

function mcpContent(server: unknown, meta: Record<string, unknown>): PermissionContent {
    const name = typeof meta.tool_name === "string" ? meta.tool_name : "";
    const labels = new Map<string, string>();
    const displayValues = new Map<string, unknown>();
    if (Array.isArray(meta.tool_params_display)) {
        for (const field of meta.tool_params_display) {
            if (!isRecord(field) || typeof field.name !== "string") continue;
            if (typeof field.display_name === "string" && field.display_name !== field.name) {
                labels.set(field.name, field.display_name);
            }
            if ("value" in field) displayValues.set(field.name, field.value);
        }
    }
    // Display hints may abbreviate or omit values. Only actual arguments can establish an edit.
    const input = meta.tool_params ?? Object.fromEntries(displayValues);
    const view = describeToolCall(name, input, server === "aipp" ? undefined : typeof server === "string" ? server : "MCP");
    if (meta.tool_params == null) view.changes = undefined;
    return { view, labels, description: typeof meta.tool_description === "string" ? meta.tool_description : undefined };
}

function permissionContent(request: AcpPermissionRequest): PermissionContent {
    const parsed = parseJson(request.parameters);
    if (request.agent_kind === "claude_sdk" && isRecord(parsed) && typeof parsed.tool_name === "string") {
        return { view: describeToolCall(parsed.tool_name, parsed.input) };
    }
    if (isRecord(parsed) && (request.agent_kind === "acp" || request.agent_kind === "opencode")) {
        const describe = request.agent_kind === "acp" ? acpToolView : openCodeToolView;
        const view = describe(request.title ?? "", parsed);
        if (view) return { view };
    }
    if (request.agent_kind !== "codex_app_server" || !isRecord(parsed)) {
        const title = request.title ?? "";
        const name = request.agent_kind === "pi" ? title.replace(/^允许 Pi 使用 /, "") : title;
        return { view: describeToolCall(name, parsed), plainText: parsed === request.parameters };
    }
    if (isRecord(parsed._meta) && parsed._meta.codex_approval_kind === "mcp_tool_call") {
        return mcpContent(parsed.serverName, parsed._meta);
    }
    const { reason, message, threadId, turnId, itemId, approvalId, availableDecisions, ...args } = parsed;
    const command = request.kind === "item/commandExecution/requestApproval" || request.kind === "execCommandApproval" || typeof args.command === "string";
    const file = request.kind === "item/fileChange/requestApproval" || request.kind === "applyPatchApproval";
    const view = describeToolCall(command ? "执行命令" : file ? "文件变更" : "申请权限", args);
    const purpose = reason || message || request.title;
    if (typeof purpose === "string" && purpose !== args.command) view.purpose = purpose;
    if (command && args.kind === "writeStdin") return { view, question: "允许向正在运行的终端输入内容吗？" };
    if (command && args.kind === "humanCommand") return { view, question: "此命令需要你本人确认，允许运行吗？" };
    return { view, question: command ? "允许运行命令吗？" : file ? "允许修改文件吗？" : "允许授予这些权限吗？" };
}

function RequestDetails({ request, plainText }: { request: AcpPermissionRequest; plainText?: boolean }) {
    const review = request.review;
    const reason = review && review.verdict !== "manual" ? review.reason : "";
    const timeout = reason.match(/自动审核模型超时（(\d+)秒）$/);
    // 只简写单独的授权不足。含风险、意图冲突等其他原因时原样展示。
    const lowAuthorization = /^(?:自动审核认为需要人工确认：)?需人工确认（安全概率 \d+%，用户授权 (?:\d+% |略)低于阈值 \d+%，分类：对外或持久化变更操作）$/.test(reason);
    let notice = reason.replace(/^自动审核认为需要人工确认：/, "");
    if (timeout) notice = `自动审核在 ${timeout[1]} 秒内没有返回结果，请你决定是否允许。`;
    if (lowAuthorization) notice = "自动审核未能确认授权";
    return <RawRequestDetails summary={request.agent_kind === "codex_app_server" ? "原始请求" : "请求详情"}
        notice={notice && <span role="status" className="min-w-0 text-foreground/80 [overflow-wrap:anywhere]">{notice}</span>}>
        {notice !== reason && <p>{reason}</p>}
        {request.title && <p>{request.title}</p>}
        <p>请求编号 {request.tool_call_id}</p>
        {!plainText && request.parameters && <RawText text={request.parameters} />}
    </RawRequestDetails>;
}

const agentNames: Record<string, string> = {
    pi: "Pi", cursor: "Cursor", opencode: "OpenCode", kiro: "Kiro",
    antigravity: "Antigravity", claude_sdk: "Claude Code", codex_app_server: "Codex",
};

export function agentPermissionTitle(kind?: string) {
    if (kind === "codex_app_server") return "Codex 执行权限请求";
    return (agentNames[kind ?? ""] ?? "ACP") + " 工具权限请求";
}

export function AcpPermissionDialog({
    request,
    isOpen,
    inline,
    isSubmitting = false,
    onDecision,
    errorMessage,
}: AcpPermissionDialogProps) {
    const content = useMemo(() => request && permissionContent(request), [request]);
    if (!request || !content) return null;
    const { view, labels, description } = content;

    const actions: ApprovalAction[] = request.options.map(option => {
        const action = agentAction(request.agent_kind, option);
        if (action.role === "allow") action.label = batchApprovalLabel(view.changes);
        return {
            ...action, id: option.option_id,
            onClick: () => onDecision(request.request_id, option.option_id, false),
        };
    });
    if (!actions.some(action => action.role === "cancel" || action.role === "abort")) {
        actions.push({ role: "cancel", onClick: () => onDecision(request.request_id, undefined, true) });
    }
    return (
        <PermissionSurface key={request.request_id} conversationId={request.conversation_id} open={isOpen} inline={inline}
            assistant={request.assistant_name} channel={request.assistant_name?.trim()
                ? agentNames[request.agent_kind ?? ""] ?? "ACP"
                : agentPermissionTitle(request.agent_kind)}
            question={content.question ?? permissionQuestion(view)}
            actions={<ApprovalActions disabled={isSubmitting} actions={actions}
                source={request.options.filter(o => o.kind === "allow_once").length === 1 ? { request_id: request.request_id } : undefined} />}>
            <div className="min-w-0 space-y-2">
                <ToolCallDetails view={view} labels={labels}>
                    {description && <RawRequestDetails summary="工具说明" open={!view.label}>
                        <p className="whitespace-pre-wrap">{description}</p>
                    </RawRequestDetails>}
                    <RequestDetails request={request} plainText={content.plainText} />
                </ToolCallDetails>
                {errorMessage ? (
                    <p className="text-xs text-destructive">{errorMessage}</p>
                ) : null}
                <RequestCommand conversationId={request.conversation_id} parameters={request.parameters}/>
                {request.review?.verdict === "manual" && <ReviewModelHint />}
            </div>
        </PermissionSurface>
    );
}
