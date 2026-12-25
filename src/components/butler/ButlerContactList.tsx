import AssistantItemContextMenu, { type AssistantItemAction } from "@/components/config/assistant/AssistantItemContextMenu";
import { CalendarClock, CalendarHeart, ChevronDown, PackageOpen, Search, Settings, UsersRound } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import type { AssistantListItem } from "@/data/Assistant";
import type { ButlerGroupSummary } from "@/data/ButlerGroup";
import { IN_PROGRESS_STATES } from "@/components/avatar/contactActivity";
import type { useContactAvatarActivity } from "@/components/avatar/useContactAvatarActivity";
import { Button } from "@/components/ui/button";
import { cn } from "@/utils/utils";
import { ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuTrigger } from "@/components/ui/context-menu";
import AddAssistantDialog from "@/components/config/AddAssistantDialog";
import { useAssistantTypePlugin } from "@/hooks/assistant/useAssistantTypePlugin";
import { usePendingApprovalConversations } from "@/hooks/useApprovalAttention";
import ContactDirectory, { completedContactJump, type ContactJump } from "./ContactDirectory";
import ButlerAvatar from "./ButlerAvatar";
import ButlerGroupAvatar from "./ButlerGroupAvatar";
import { ConversationDraftPreview } from "@/components/conversation/ConversationDraftPreview";
import { groupPreview } from "./butlerGroupModel";
import { AppUpdateNotice } from "@/components/AppUpdateNotice";
import ArtifactQuickPanel from "@/components/artifact/ArtifactQuickPanel";
import { useFeatureAvailableOnPlatform } from "@/lib/mobileUnsupported";
import { WindowTitleBar, dragRegionProps, useFramelessTitleBar, useWindowTitleBarLayout } from "@/components/window/WindowTitleBar";

/** 待审批、未读和工作中标记分别展示。 */
function ApprovalDot() {
    return <span aria-label="待审批" title="等待审批" className="size-2 shrink-0 rounded-full bg-amber-500"/>;
}

function UnreadDot() {
    return <span aria-label="未读" className="size-2 shrink-0 rounded-full bg-primary"/>;
}

function BusyDot() {
    return <span aria-label="工作中" title="正在处理" className="butler-busy-pulse"/>;
}

type ButlerContactActivity = Omit<ReturnType<typeof useContactAvatarActivity>, "unread"> & { unread?: Set<number> };

const LABEL_FADE = 0.15;
const HOVER_PREFETCH_DELAY_MS = 200;
interface ActivityOrder {
    key: string;
    since: number;
    waitingForPreview?: ContactPreview[];
}

export interface RecoveredReply { conversationId: number; messageId: number; title: string; count: number }
export interface ContactPreview {
    assistantId: number;
    conversationId: number;
    messageId: number | null;
    replyId?: number | null;
    unread?: boolean;
    preview: string | null;
    recovered?: RecoveredReply;
}
interface Props {
    focused?: boolean;
    chief: string;
    mainConversationId?: string;
    contacts: AssistantListItem[];
    selected?: number;
    ready: boolean;
    previews: ContactPreview[];
    plugins: any[];
    error: string;
    onRefresh: () => void;
    onSelect: (assistant?: AssistantListItem) => void;
    onPrefetch?: (assistant?: AssistantListItem) => void;
    /** 打开管家消息搜索（与 ChatUI 搜索一致，范围限定为管家模式产生的消息） */
    onSearch: () => void;
    /** 打开总管家设置。入口在联系人列表左上角（macOS 由窗口放到侧栏底部）。 */
    onOpenSettings: () => void;
    /** 打开主动整理（跟进事项与整理手记）。只在主动整理已开启时传入，不传则不显示入口。 */
    onOpenProactive?: () => void;
    onAssistantAction: (assistant: AssistantListItem, action: AssistantItemAction) => void;
    /** 群聊和助手分别展示，切换标签不切换当前会话。 */
    groups: ButlerGroupSummary[];
    selectedGroup?: number;
    onSelectGroup: (group: ButlerGroupSummary) => void;
    onCreateGroup: (ids?: number[]) => void;
    onDeleteGroup: (group: ButlerGroupSummary) => void;
    /** 与顶部头像共用一份活动状态，避免两处各自订阅后动作错开。 */
    activity: ButlerContactActivity;
}

function groupUnread(group: ButlerGroupSummary, selected: boolean) {
    return !selected && !!group.unread;
}

/**
 * 侧栏图标按钮样式：移动端沿用描边圆钮；桌面统一布局下按钮在标题栏行里，用无边框图标，
 * 像系统标题栏工具按钮一样轻，且 3 个按钮在最窄侧栏（200px）也不压到 macOS 红黄绿按钮。
 */
function railIconButtonProps(titleBarLayout: boolean) {
    return titleBarLayout
        ? { variant: "ghost" as const, className: "size-8 rounded-full text-muted-foreground hover:text-foreground" }
        : { variant: "outline" as const, className: "size-8 rounded-full" };
}

/**
 * 总管家设置、更新提示、主动整理与定时任务入口：桌面统一布局下由窗口放在侧栏底部，移动端在联系人列表左上角。
 * 定时任务与聊天窗口一样是打开定时任务窗口的按钮；有任务需要处理时按钮上带红点。
 * Artifact 与聊天窗口共用同一个浮层（ArtifactQuickPanel）：列出收藏直接打开，「管理」才打开独立窗口。
 */
export function ButlerAppActions({ ready, onOpenSettings, onOpenProactive, onOpenSchedule, scheduleAttention = false }: {
    ready: boolean;
    onOpenSettings: () => void;
    onOpenProactive?: () => void;
    onOpenSchedule?: () => void;
    scheduleAttention?: boolean;
}) {
    const titleBarLayout = useWindowTitleBarLayout();
    const iconButton = railIconButtonProps(titleBarLayout);
    const multiWindowAvailable = useFeatureAvailableOnPlatform("desktop_multi_window");
    return <>
        <Button size="icon" {...iconButton} aria-label="总管家设置" title="总管家设置"
            onClick={onOpenSettings} data-aipp-slot="butler-main-open-settings"><Settings/></Button>
        <AppUpdateNotice rounded={!titleBarLayout} />
        {onOpenProactive && <Button size="icon" {...iconButton} aria-label="主动整理" title="主动整理：跟进事项与整理手记"
            disabled={!ready} onClick={onOpenProactive} data-aipp-slot="butler-proactive-open"><CalendarHeart/></Button>}
        {multiWindowAvailable && <ArtifactQuickPanel side={titleBarLayout ? "top" : "bottom"} align="start">
            <Button size="icon" {...iconButton} aria-label="Artifact" title="Artifact" data-aipp-slot="butler-open-artifacts"><PackageOpen/></Button>
        </ArtifactQuickPanel>}
        {onOpenSchedule && <Button size="icon" {...iconButton} className={cn(iconButton.className, "relative")}
            aria-label={scheduleAttention ? "定时任务（有任务需要处理）" : "定时任务"} title={scheduleAttention ? "定时任务：有任务需要处理" : "定时任务"}
            onClick={onOpenSchedule} data-aipp-slot="butler-open-schedule">
            <CalendarClock/>
            {scheduleAttention && <span className="absolute right-1 top-1 size-2 rounded-full bg-destructive" data-aipp-slot="butler-open-schedule-attention"/>}
        </Button>}
    </>;
}

export default function ButlerContactList({chief, mainConversationId, contacts, selected, focused, ready, previews, plugins, error, onRefresh, onSelect, onPrefetch, onSearch, onOpenSettings, onOpenProactive, onAssistantAction,
    groups, selectedGroup, onSelectGroup, onCreateGroup, onDeleteGroup, activity}: Props) {
    const titleBarLayout = useWindowTitleBarLayout();
    const framelessTitleBar = useFramelessTitleBar();
    const { visuals, approvals, unread: unreadAssistants, acknowledge } = activity;
    // 群成员在各自的执行会话里请求审批，群聊行按成员会话汇总。
    const pendingApprovals = usePendingApprovalConversations();
    // 只有真实活动（任务、回复、审批、完成/失败反馈）才驱动动画；空闲时头像保持静止。
    const state = (id: number) => visuals.get(id)?.state ?? "idle";
    const {assistantTypes} = useAssistantTypePlugin(plugins);
    const AVATAR_SIZE = 36;
    const hoverPrefetchTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
    const cancelHoverPrefetch = useCallback(() => {
        if (hoverPrefetchTimerRef.current !== null) {
            clearTimeout(hoverPrefetchTimerRef.current);
            hoverPrefetchTimerRef.current = null;
        }
    }, []);
    const scheduleHoverPrefetch = useCallback((assistant?: AssistantListItem) => {
        if (!ready || !onPrefetch) return;
        cancelHoverPrefetch();
        hoverPrefetchTimerRef.current = setTimeout(() => {
            hoverPrefetchTimerRef.current = null;
            onPrefetch(assistant);
        }, HOVER_PREFETCH_DELAY_MS);
    }, [ready, onPrefetch, cancelHoverPrefetch]);
    const triggerImmediatePrefetch = useCallback((assistant?: AssistantListItem) => {
        cancelHoverPrefetch();
        if (ready) onPrefetch?.(assistant);
    }, [ready, onPrefetch, cancelHoverPrefetch]);
    useEffect(() => cancelHoverPrefetch, [cancelHoverPrefetch]);

    interface ActiveEntry {
        id: string;
        label: string;
        status: "approval" | "question" | "failed" | "done" | "working";
        onJump: () => void;
        chip: ReactNode;
        token?: number | null;
        waitingForPreview?: ContactPreview[];
    }

    const activeEntries: ActiveEntry[] = [];
    const [expanded, setExpanded] = useState(() => localStorage.getItem("butler-work-expanded") === "true");
    const [jump, setJump] = useState<ContactJump>();
    const activityOrder = useRef(new Map<string, ActivityOrder>());
    const reducedMotion = useReducedMotion();

    const groupRows = groups.map(group => {
        const active = selectedGroup === group.id;
        const unread = groupUnread(group, !!focused && active);
        const speaker = group.last_message?.sender_member;
        const typing = group.members.filter(member => group.typing.includes(member.id)).map(member => member.name);
        const hasApproval = group.members.some(member => pendingApprovals.has(member.conversation_id));
        const isWorking = typing.length > 0 && !group.waiting_answer;
        const completed = !!group.unread && !!group.last_reply_seq;
        const rowId = `group:${group.id}`;
        const render = (actions: ReactNode) => <ContextMenu>
            <ContextMenuTrigger asChild><div className="w-full">
                <button onClick={() => onSelectGroup(group)} disabled={!ready} aria-pressed={active} className="butler-contact" data-aipp-slot="butler-group-contact">
                    <ButlerGroupAvatar members={group.members} size={AVATAR_SIZE} unreadMember={unread ? speaker : null} typingMembers={group.typing} />
                    <span className="min-w-0 flex-1">
                        <span className="block truncate text-sm font-medium">{group.name}</span>
                        <ConversationDraftPreview draftKey={`butler-group-${group.id}`}>
                            <span className={cn("flex items-center gap-1 truncate text-xs",
                                hasApproval ? "font-medium text-amber-600 dark:text-amber-400"
                                    : isWorking ? "font-medium text-primary"
                                        : "text-muted-foreground")}>
                                {isWorking && !hasApproval && <span aria-hidden="true" className="butler-typing-dots shrink-0"><i/><i/><i/></span>}
                                <span className="truncate">{typing.length ? `${typing.join("、")} 正在输入…` : groupPreview(group.last_message) || "尚无消息"}</span>
                            </span>
                        </ConversationDraftPreview>
                    </span>
                    {hasApproval ? <ApprovalDot/>
                        : unread ? <UnreadDot/>
                            : isWorking ? <BusyDot/> : null}
                </button>
            </div></ContextMenuTrigger>
            <ContextMenuContent>
                {actions}
                <ContextMenuItem variant="destructive" onSelect={() => onDeleteGroup(group)}>解散群聊</ContextMenuItem>
            </ContextMenuContent>
        </ContextMenu>;
        if (hasApproval || group.waiting_answer || isWorking || completed) {
            activeEntries.push({
                id: rowId,
                label: group.name,
                status: hasApproval ? "approval" : group.waiting_answer ? "question" : completed ? "done" : "working",
                onJump: () => onSelectGroup(group),
                chip: <ButlerGroupAvatar members={group.members} size={24} typingMembers={group.typing} />,
                token: group.last_reply_seq,
            });
        }
        return { id: rowId, label: group.name, render, pending: hasApproval || !!group.waiting_answer, unread };
    });

    const assistantRows = contacts.map(assistant => {
        const preview = previews.find(p => p.assistantId === assistant.id);
        const visual = visuals.get(assistant.id);
        const currentState = visual?.state ?? "idle";
        const hasApproval = approvals.has(assistant.id);
        const question = currentState === "waiting" && visual?.label === "等你回答";
        const failed = visual?.failure || currentState === "failed";
        const finishing = visual?.completion;
        const isWorking = !question && !finishing && IN_PROGRESS_STATES.has(currentState);
        const hasUnread = unreadAssistants?.has(assistant.id) ?? (currentState === "alerting" && !hasApproval);
        // 只有已落库的最终答复进入完成区，普通未读和头像短暂的完成动画不单独产生交付。
        const completed = !!preview?.recovered || (hasUnread && !!preview?.replyId);
        const rowId = `assistant:${assistant.id}`;
        // 完成反馈先于联系人摘要。只保留上一帧已在工作的行，直到下一份摘要或反馈结束。
        // 出错提醒独立于最终答复，不需要等摘要刷新。
        const previous = activityOrder.current.get(rowId);
        const awaitingReply = finishing && !completed && !hasApproval && !(focused && selected === assistant.id)
            && previous?.key === "working" && (!previous.waitingForPreview || previous.waitingForPreview === previews);
        const render = (actions: ReactNode) => <AssistantItemContextMenu contactActions={actions} assistant={assistant} onAction={onAssistantAction} canReset><button onClick={() => { acknowledge?.(assistant.id); onSelect(assistant); }} onPointerEnter={() => scheduleHoverPrefetch(assistant)} onPointerLeave={cancelHoverPrefetch} onPointerDown={() => triggerImmediatePrefetch(assistant)} disabled={!ready}
            aria-pressed={selected === assistant.id} className="butler-contact">
            <ButlerAvatar id={assistant.id} size={AVATAR_SIZE} compact figure animated={currentState !== "idle"} state={currentState} />
            <span className="min-w-0 flex-1">
                <span data-contact-name="" className="block truncate text-sm font-medium">{assistant.name}</span>
                <ConversationDraftPreview draftKey={preview?.conversationId.toString()}>
                    <span className={cn("flex items-center gap-1 truncate text-xs",
                        hasApproval ? "font-medium text-amber-600 dark:text-amber-400"
                            : isWorking ? "font-medium text-primary"
                                : "text-muted-foreground")}>
                        {isWorking && !hasApproval && <span aria-hidden="true" className="butler-typing-dots shrink-0"><i/><i/><i/></span>}
                        <span className="truncate">{visual?.label || preview?.preview || "尚未对话"}</span>
                    </span>
                </ConversationDraftPreview>
            </span>
            {hasApproval ? <ApprovalDot/>
                : hasUnread ? <UnreadDot/>
                    : isWorking ? <BusyDot/> : null}
        </button></AssistantItemContextMenu>;
        if (hasApproval || question || failed || completed || isWorking || awaitingReply) {
            activeEntries.push({
                id: rowId,
                label: assistant.name,
                status: hasApproval ? "approval" : question ? "question" : failed ? "failed" : completed ? "done" : "working",
                onJump: () => { acknowledge?.(assistant.id); onSelect(assistant); },
                chip: <ButlerAvatar id={assistant.id} size={24} compact figure animated={isWorking} state={currentState} />,
                token: preview?.replyId,
                waitingForPreview: awaitingReply ? previews : undefined,
            });
        }
        return { id: rowId, label: assistant.name, render, pending: hasApproval || question, unread: hasUnread };
    });

    const priority = { approval: 0, question: 0, failed: 1, done: 2, working: 3 };
    const labels = { approval: "待审批", question: "等你回答", failed: "执行出错", done: "已完成", working: "工作中" };
    const statusColors = {
        approval: "text-amber-700 dark:text-amber-400",
        question: "text-amber-700 dark:text-amber-400",
        failed: "font-medium text-destructive",
        done: "text-emerald-700 dark:text-emerald-400",
        working: "text-muted-foreground",
    };
    const order = new Map<string, ActivityOrder>();
    const now = Date.now();
    for (const entry of activeEntries) {
        const previous = activityOrder.current.get(entry.id);
        const key = entry.status === "done" ? "done:" + entry.token : entry.status;
        const since = previous?.key === key ? previous.since : now;
        order.set(entry.id, { key, since, waitingForPreview: entry.waitingForPreview });
    }
    useLayoutEffect(() => { activityOrder.current = order; });
    activeEntries.sort((a, b) => priority[a.status] - priority[b.status] || order.get(b.id)!.since - order.get(a.id)!.since);
    const visibleEntries = activeEntries.filter(entry => expanded || entry.status !== "working");
    const layoutOrder = visibleEntries.map(entry => entry.id).join(",");
    const completing = expanded && visibleEntries.some(entry =>
        entry.status === "done" && activityOrder.current.get(entry.id)?.key === "working");
    const chiefState = state(0);
    const chiefApproval = approvals.has(0);
    const chiefWorking = IN_PROGRESS_STATES.has(chiefState);
    const pending = activeEntries.filter(entry => priority[entry.status] === 0);
    const workingCount = activeEntries.filter(entry => entry.status === "working").length;
    const failedCount = activeEntries.filter(entry => entry.status === "failed").length;
    const completedCount = activeEntries.filter(entry => entry.status === "done").length;
    const summary = <>
        {pending.length > 0 && <span className="text-amber-700 dark:text-amber-400">{pending.length} {pending.some(entry => entry.status === "question") ? "待处理" : "待审批"}</span>}
        {failedCount > 0 && <span className="text-destructive">{failedCount} 出错</span>}
        {completedCount > 0 && <span className="text-emerald-700 dark:text-emerald-400">{completedCount} 已完成</span>}
        {workingCount > 0 && <span>{workingCount} 工作中</span>}
    </>;
    const iconButton = railIconButtonProps(titleBarLayout);
    const listActions = <>
        <Button size="icon" {...iconButton} aria-label="搜索管家消息" title="搜索管家消息"
            disabled={!ready} onClick={onSearch} data-aipp-slot="butler-search"><Search/></Button>
        <Button size="icon" {...iconButton} aria-label="发起群聊" title="发起群聊"
            disabled={!ready} onClick={() => onCreateGroup()} data-aipp-slot="butler-create-group"><UsersRound/></Button>
        <AddAssistantDialog assistantTypes={assistantTypes} onAssistantAdded={onRefresh} pluginList={plugins}
            triggerButtonProps={{...iconButton,size:"icon",title:"添加助手","aria-label":"添加助手"}}/>
    </>;
    return <>
        {titleBarLayout
            // 桌面统一布局：列表操作放在标题栏行（macOS 与红黄绿按钮同排）；设置类入口由窗口放到侧栏底部（ButlerAppActions）
            ? <WindowTitleBar data-aipp-slot="butler-rail-titlebar">{listActions}</WindowTitleBar>
            : <div className="flex min-h-12 shrink-0 flex-wrap items-center justify-between gap-1.5 px-3 py-1">
                <div className="flex items-center gap-1.5">
                    <ButlerAppActions ready={ready} onOpenSettings={onOpenSettings} onOpenProactive={onOpenProactive}/>
                </div>
                <div className="flex items-center gap-1.5">{listActions}</div>
            </div>}
        <div className="mb-3 flex shrink-0 justify-center" {...dragRegionProps(framelessTitleBar)}>
            <button onClick={() => { acknowledge?.(0); onSelect(); }} onPointerEnter={() => scheduleHoverPrefetch()} onPointerLeave={cancelHoverPrefetch} onPointerDown={() => triggerImmediatePrefetch()} aria-pressed={selected === undefined && selectedGroup === undefined}
                className="flex max-w-full flex-col items-center gap-1.5 rounded-xl px-5 py-2 text-xs font-medium hover:bg-muted aria-pressed:bg-muted">
                <ButlerAvatar id={0} chief size={50} compact figure animated={chiefState !== "idle"} state={chiefState}/>
                <span className="inline-flex max-w-full items-center gap-1.5">{chief}{chiefApproval ? <ApprovalDot/> : null}</span>
                <ConversationDraftPreview draftKey={mainConversationId}>
                    {visuals.get(0)?.label && <span className={cn("max-w-full truncate text-xs",
                        chiefApproval ? "font-medium text-amber-600 dark:text-amber-400"
                            : chiefWorking ? "font-medium text-primary"
                                : "text-muted-foreground")}>{visuals.get(0)?.label}</span>}
                </ConversationDraftPreview>
            </button>
        </div>
        <motion.nav layoutScroll aria-label="助手联系人" className="flex min-h-0 flex-1 flex-col overflow-y-auto px-2 pb-3 thin-scrollbar [scrollbar-gutter:stable]">
            {error && <button onClick={onRefresh} className="px-2 py-1 text-xs text-destructive">刷新联系人</button>}
            {activeEntries.length > 0 && <div data-aipp-slot="butler-active-summary" className="mb-2 shrink-0">
                {workingCount > 0
                    ? <button type="button" className="butler-active-summary w-full" aria-expanded={expanded}
                        title={expanded ? "收起工作中的会话" : "展开工作中的会话"}
                        onClick={() => {
                            localStorage.setItem("butler-work-expanded", String(!expanded));
                            setExpanded(!expanded);
                        }}>
                        {summary}<ChevronDown className={cn("size-3.5", !expanded && "-rotate-90")}/>
                    </button>
                    : <div className="butler-active-summary">{summary}</div>}
                {visibleEntries.length > 0 && <div data-aipp-slot="butler-active-section" className="isolate mt-1">
                    {visibleEntries.map((entry, index) => <motion.button key={entry.id} type="button" disabled={!ready}
                        layout={reducedMotion ? false : "position"} layoutDependency={layoutOrder}
                        transition={{ layout: { duration: 0.22, delay: completing ? LABEL_FADE : 0, ease: [0.22, 0.7, 0.25, 1] } }}
                        className={cn("relative flex min-h-9 w-full items-center gap-2 rounded-lg px-2 py-1 text-left text-[13px] hover:bg-muted [@media(hover:none)]:min-h-11",
                            entry.status === "done" && "butler-active-done")}
                        style={entry.status === "done" ? { zIndex: visibleEntries.length - index } : undefined}
                        data-butler-active-id={entry.id} aria-label={`切换到 ${entry.label}`} aria-description={labels[entry.status]}
                        onClick={event => {
                            const move = !reducedMotion && entry.status === "done" && entry.id.startsWith("assistant:");
                            setJump(move ? completedContactJump(entry.id, event.currentTarget) : { id: entry.id });
                            entry.onJump();
                        }}>
                        {entry.chip}
                        <span className="min-w-0 flex-1 truncate">{entry.label}</span>
                        <span className="grid shrink-0 text-xs">
                            <AnimatePresence initial={false}>
                                <motion.span key={entry.status} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
                                    transition={{ duration: reducedMotion ? 0 : LABEL_FADE }}
                                    className={cn("col-start-1 row-start-1 text-right", statusColors[entry.status])}>
                                    {labels[entry.status]}
                                </motion.span>
                            </AnimatePresence>
                        </span>
                    </motion.button>)}
                </div>}
            </div>}
            <ContactDirectory rows={[...groupRows, ...assistantRows]} jump={jump} onCreateGroup={onCreateGroup}
                selected={selectedGroup != null ? `group:${selectedGroup}` : selected != null ? `assistant:${selected}` : undefined}
                renderAddAssistant={(onAdded, close) => <AddAssistantDialog open assistantTypes={assistantTypes} pluginList={plugins}
                    onOpenChange={open => { if (!open) close(); }}
                    onAssistantAdded={detail => { onAdded(detail.assistant.id); onRefresh(); }}/>}/>
        </motion.nav>
    </>;
}
