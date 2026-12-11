import AssistantItemContextMenu, { type AssistantItemAction } from "@/components/config/assistant/AssistantItemContextMenu";
import { CalendarClock, CalendarHeart, PackageOpen, Search, Settings, UsersRound } from "lucide-react";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import type { ReactNode } from "react";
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
import ButlerSortableList from "./ButlerSortableList";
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

const SMOOTH_EASE = [0.22, 1, 0.36, 1] as const;

type ButlerContactActivity = Omit<ReturnType<typeof useContactAvatarActivity>, "unread"> & { unread?: Set<number> };

export interface ContactPreview { assistantId: number; conversationId: number; messageId: number | null; replyId?: number | null; unread?: boolean; preview: string | null }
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
    /** 群聊与联系人在同一个列表里，选中群聊时 selected 联系人为空。 */
    groups: ButlerGroupSummary[];
    selectedGroup?: number;
    onSelectGroup: (group: ButlerGroupSummary) => void;
    onCreateGroup: () => void;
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
    const reduced = useReducedMotion();
    const smoothTransition = reduced ? { duration: 0 } : { duration: 0.25, ease: SMOOTH_EASE };
    const { visuals, approvals, unread: unreadAssistants, acknowledge } = activity;
    // 群成员在各自的执行会话里请求审批，群聊行按成员会话汇总。
    const pendingApprovals = usePendingApprovalConversations();
    // 只有真实活动（任务、回复、审批、完成/失败反馈）才驱动动画；空闲时头像保持静止。
    const state = (id: number) => visuals.get(id)?.state ?? "idle";
    const {assistantTypes} = useAssistantTypePlugin(plugins);
    const AVATAR_SIZE = 36;

    interface ActiveEntry {
        id: string;
        label: string;
        status: "approval" | "working" | "unread";
        onJump: () => void;
        chip: ReactNode;
        content: ReactNode;
    }

    const activeEntries: ActiveEntry[] = [];

    const groupRows = groups.map(group => {
        const active = selectedGroup === group.id;
        const unread = groupUnread(group, !!focused && active);
        const speaker = group.last_message?.sender_member;
        const typing = group.members.filter(member => group.typing.includes(member.id)).map(member => member.name);
        const hasApproval = group.members.some(member => pendingApprovals.has(member.conversation_id));
        const isWorking = typing.length > 0;
        const inProgress = hasApproval || isWorking;
        const rowId = `group:${group.id}`;
        const content = <ContextMenu>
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
                <ContextMenuItem variant="destructive" onSelect={() => onDeleteGroup(group)}>解散群聊</ContextMenuItem>
            </ContextMenuContent>
        </ContextMenu>;
        if (inProgress) {
            activeEntries.push({
                id: rowId,
                label: group.name,
                status: hasApproval ? "approval" : "working",
                onJump: () => onSelectGroup(group),
                chip: <ButlerGroupAvatar members={group.members} size={18} typingMembers={group.typing} />,
                content,
            });
        }
        return { id: rowId, label: group.name, content, hidden: inProgress };
    });

    const assistantRows = contacts.map(assistant => {
        const preview = previews.find(p => p.assistantId === assistant.id);
        const currentState = state(assistant.id);
        const hasApproval = approvals.has(assistant.id);
        const isWorking = IN_PROGRESS_STATES.has(currentState);
        const hasUnread = unreadAssistants?.has(assistant.id) ?? (currentState === "alerting" && !hasApproval);
        const showInWorkSection = hasApproval || isWorking || hasUnread;
        const rowId = `assistant:${assistant.id}`;
        const content = <AssistantItemContextMenu assistant={assistant} onAction={onAssistantAction} canReset><button onClick={() => { acknowledge?.(assistant.id); onSelect(assistant); }} onPointerEnter={() => ready && onPrefetch?.(assistant)} onPointerDown={() => ready && onPrefetch?.(assistant)} disabled={!ready}
            aria-pressed={selected === assistant.id} className="butler-contact">
            <ButlerAvatar id={assistant.id} size={AVATAR_SIZE} compact figure animated={currentState !== "idle"} state={currentState} />
            <span className="min-w-0 flex-1">
                <span className="block truncate text-sm font-medium">{assistant.name}</span>
                <ConversationDraftPreview draftKey={preview?.conversationId.toString()}>
                    <span className={cn("flex items-center gap-1 truncate text-xs",
                        hasApproval ? "font-medium text-amber-600 dark:text-amber-400"
                            : isWorking ? "font-medium text-primary"
                                : "text-muted-foreground")}>
                        {isWorking && !hasApproval && <span aria-hidden="true" className="butler-typing-dots shrink-0"><i/><i/><i/></span>}
                        <span className="truncate">{visuals.get(assistant.id)?.label || preview?.preview || "尚未对话"}</span>
                    </span>
                </ConversationDraftPreview>
            </span>
            {hasApproval ? <ApprovalDot/>
                : hasUnread ? <UnreadDot/>
                    : isWorking ? <BusyDot/> : null}
        </button></AssistantItemContextMenu>;
        if (showInWorkSection) {
            activeEntries.push({
                id: rowId,
                label: assistant.name,
                status: hasApproval ? "approval" : isWorking ? "working" : "unread",
                onJump: () => { acknowledge?.(assistant.id); onSelect(assistant); },
                chip: <ButlerAvatar id={assistant.id} size={16} compact figure />,
                content,
            });
        }
        return { id: rowId, label: assistant.name, content, hidden: showInWorkSection };
    });

    const priority = { approval: 0, working: 1, unread: 2 };
    activeEntries.sort((a, b) => priority[a.status] - priority[b.status]);
    const chiefState = state(0);
    const chiefApproval = approvals.has(0);
    const chiefWorking = IN_PROGRESS_STATES.has(chiefState);
    const approvalCount = activeEntries.filter(entry => entry.status === "approval").length;
    const workingCount = activeEntries.filter(entry => entry.status === "working").length;
    const unreadCount = activeEntries.filter(entry => entry.status === "unread").length;
    const summaryText = [
        workingCount > 0 && `${workingCount} 位工作中`,
        approvalCount > 0 && `${approvalCount} 项待审批`,
        unreadCount > 0 && `${unreadCount} 位有未读回复`,
    ].filter(Boolean).join(" · ");
    const allRows = [...groupRows, ...assistantRows];
    const hasIdleRows = allRows.some(row => !row.hidden);

    const iconButton = railIconButtonProps(titleBarLayout);
    const listActions = <>
        <Button size="icon" {...iconButton} aria-label="搜索管家消息" title="搜索管家消息"
            disabled={!ready} onClick={onSearch} data-aipp-slot="butler-search"><Search/></Button>
        <Button size="icon" {...iconButton} aria-label="发起群聊" title="发起群聊"
            disabled={!ready} onClick={onCreateGroup} data-aipp-slot="butler-create-group"><UsersRound/></Button>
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
            <button onClick={() => { acknowledge?.(0); onSelect(); }} onPointerEnter={() => ready && onPrefetch?.()} onPointerDown={() => ready && onPrefetch?.()} aria-pressed={selected === undefined && selectedGroup === undefined}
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
        <AnimatePresence initial={false}>
            {activeEntries.length > 0 && <motion.div key="active-summary"
                data-aipp-slot="butler-active-summary"
                initial={reduced ? false : { opacity: 0, height: 0, y: -6 }}
                animate={{ opacity: 1, height: "auto", y: 0 }}
                exit={reduced ? { opacity: 0 } : { opacity: 0, height: 0, y: -6 }}
                transition={smoothTransition}
                className="shrink-0 overflow-hidden px-2.5">
                <div className="butler-active-summary mb-2">
                    <span className="inline-flex min-w-0 items-center gap-1.5">
                        {workingCount || approvalCount ? <span aria-hidden="true" className="butler-busy-pulse"/> : <UnreadDot/>}
                        <span className="truncate" title={summaryText}>{summaryText}</span>
                    </span>
                    <span className="flex shrink-0 items-center">
                        <AnimatePresence initial={false}>
                            {activeEntries.slice(0, 5).map((entry, idx) => (
                                <motion.button key={entry.id} type="button"
                                    layout={reduced ? false : "position"}
                                    initial={reduced ? false : { opacity: 0, scale: 0.6 }}
                                    animate={{ opacity: 1, scale: 1 }}
                                    exit={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.6 }}
                                    transition={smoothTransition}
                                    disabled={!ready}
                                    onClick={entry.onJump}
                                    aria-label={`切换到 ${entry.label}`}
                                    title={`切换到 ${entry.label}`}
                                    className={cn("inline-flex size-5 items-center justify-center rounded-full border border-background bg-background shadow-xs transition-transform hover:-translate-y-0.5 hover:z-10",
                                        idx > 0 && "-ml-1.5")}>
                                    {entry.chip}
                                </motion.button>
                            ))}
                        </AnimatePresence>
                        {activeEntries.length > 5 && <span className="ml-1 text-[10px] opacity-80">+{activeEntries.length - 5}</span>}
                    </span>
                </div>
            </motion.div>}
        </AnimatePresence>
        <nav aria-label="助手联系人" className="min-h-0 flex-1 overflow-y-auto px-2 pb-3">
            {error && <button onClick={onRefresh} className="px-2 py-1 text-xs text-destructive">刷新联系人</button>}
            <AnimatePresence initial={false}>
                {activeEntries.length > 0 && <motion.div key="active-section"
                    data-aipp-slot="butler-active-section"
                    initial={reduced ? false : { opacity: 0, height: 0, y: -8 }}
                    animate={{ opacity: 1, height: "auto", y: 0 }}
                    exit={reduced ? { opacity: 0 } : { opacity: 0, height: 0, y: -6 }}
                    transition={smoothTransition}
                    className="mb-2.5 overflow-hidden">
                    <div className="flex items-center justify-between px-1.5 pb-1 text-[11px] font-medium text-muted-foreground">
                        <span>工作</span>
                        <span>{activeEntries.length}</span>
                    </div>
                    <div className="butler-active-section">
                        <AnimatePresence initial={false}>
                            {activeEntries.map(entry => (
                                <motion.div key={entry.id}
                                    data-butler-active-id={entry.id}
                                    layout={reduced ? false : "position"}
                                    initial={reduced ? false : { opacity: 0, height: 0, y: -8, scale: 0.97 }}
                                    animate={{ opacity: 1, height: "auto", y: 0, scale: 1 }}
                                    exit={reduced ? { opacity: 0 } : { opacity: 0, height: 0, y: -6, scale: 0.97 }}
                                    transition={smoothTransition}
                                    className="overflow-hidden">
                                    {entry.content}
                                </motion.div>
                            ))}
                        </AnimatePresence>
                    </div>
                </motion.div>}
            </AnimatePresence>
            <AnimatePresence initial={false}>
                {activeEntries.length > 0 && hasIdleRows && <motion.div key="idle-section-label"
                    initial={reduced ? false : { opacity: 0, height: 0 }}
                    animate={{ opacity: 1, height: "auto" }}
                    exit={reduced ? { opacity: 0 } : { opacity: 0, height: 0 }}
                    transition={smoothTransition}
                    className="overflow-hidden px-1.5 pb-1 text-[11px] font-medium text-muted-foreground">
                    全部联系人
                </motion.div>}
            </AnimatePresence>
            <ButlerSortableList rows={allRows}/>
        </nav>
    </>;
}
