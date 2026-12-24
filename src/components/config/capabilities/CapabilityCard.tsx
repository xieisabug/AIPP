import type { ReactNode } from "react";
import { Check } from "lucide-react";
import { cn } from "@/utils/utils";
import AppIcon from "../apps/AppIcon";
import type { StoreCard } from "./storeTypes";

/** 卡片在本机的状态：目录数据之外，由已安装列表、连接和在用统计算出。 */
export type CardPhase = "available" | "installing" | "waiting" | "update" | "unconnected" | "connected" | "installed";

export interface CardState {
    phase: CardPhase;
    assistantAction?: string;
    disabled?: boolean;
    /** installing 时的进度，例如 2/3。 */
    progress?: { done: number; total: number };
    /** 已安装时，显式启用它的助手数。 */
    inUse?: number;
}

export type CardActionStyle = "primary" | "outline" | "done";

export interface CardPresentation {
    typeLabel: string;
    note: string;
    action: { label: string; style: CardActionStyle; disabled: boolean };
}

/** 设计稿 §4.3：底部说明 + 主按钮。完成状态用弱化样式，不抢主按钮的位置。 */
export function cardPresentation(card: StoreCard, state: CardState): CardPresentation {
    const skillTab = card.tab === "skills";
    const typeLabel = skillTab ? "技能" : "应用";
    if (state.assistantAction) {
        return { typeLabel, note: card.publisher, action: { label: state.assistantAction,
            style: state.assistantAction === "已添加" ? "done" : "primary", disabled: !!state.disabled } };
    }
    const inUse = `${state.inUse ?? 0} 个助手在用`;
    if (state.phase === "installing") {
        const progress = state.progress && state.progress.total > 1 ? ` ${state.progress.done}/${state.progress.total}` : "";
        return { typeLabel, note: skillTab ? card.publisher : includesNote(card), action: { label: `正在安装${progress}`, style: "outline", disabled: true } };
    }
    if (state.phase === "waiting") {
        return { typeLabel, note: "安装完成，还差连接", action: { label: "等待连接", style: "outline", disabled: false } };
    }
    if (skillTab) {
        return state.phase === "available"
            ? { typeLabel, note: card.publisher || "官方技能", action: { label: "安装", style: "primary", disabled: false } }
            : { typeLabel, note: inUse, action: { label: "已安装", style: "done", disabled: false } };
    }
    switch (state.phase) {
        case "update": return { typeLabel, note: "工具有更新", action: { label: "查看更新", style: "outline", disabled: false } };
        case "connected": return { typeLabel, note: `已连接 · ${inUse}`, action: { label: "已连接", style: "done", disabled: false } };
        case "unconnected": case "installed": return { typeLabel, note: "未连接", action: { label: "连接", style: "primary", disabled: false } };
        default: return { typeLabel, note: includesNote(card), action: { label: card.kind === "pack" ? "安装" : "连接", style: "primary", disabled: false } };
    }
}

function includesNote(card: StoreCard): string {
    if (card.skill_count > 0) return `含 ${card.skill_count} 个技能`;
    return card.publisher || "应用";
}

export function CapabilityGrid({ children }: { children: ReactNode }) {
    return <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-3">{children}</div>;
}

export default function CapabilityCard({ card, state, categoryName, onOpen, onPrimary }: {
    card: StoreCard;
    state: CardState;
    categoryName?: string;
    onOpen: () => void;
    /** 不传时主按钮也打开详情。 */
    onPrimary?: () => void;
}) {
    const view = cardPresentation(card, state);
    const meta = [view.typeLabel, categoryName ?? card.publisher].filter(Boolean).join(" · ");
    const { action } = view;
    const progress = state.phase === "installing" && state.progress && state.progress.total > 0
        ? Math.min(100, Math.round((state.progress.done / state.progress.total) * 100)) : undefined;
    return (
        <article className="group relative flex h-full min-w-0 flex-col gap-3 rounded-xl border bg-card p-4 transition-colors hover:border-foreground/20 hover:bg-muted/30" data-aipp-slot="capability-card">
            <button type="button" aria-label={`查看 ${card.name}`} onClick={onOpen}
                className="absolute inset-0 rounded-xl focus-visible:outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50" />
            <div className="pointer-events-none flex items-start gap-3">
                <AppIcon official={card} catalogId={card.id} />
                <div className="min-w-0 flex-1 pt-0.5">
                    <p className="truncate font-medium">{card.name}</p>
                    <p className="mt-0.5 truncate text-xs text-muted-foreground">{meta}</p>
                </div>
            </div>
            <p className="pointer-events-none line-clamp-2 min-h-10 flex-1 text-sm leading-5 text-muted-foreground">{card.description}</p>
            <div className="mt-auto flex items-center justify-between gap-2 border-t pt-3 text-xs">
                <span className="pointer-events-none min-w-0 truncate text-muted-foreground">{view.note}</span>
                <button type="button" disabled={action.disabled} onClick={onPrimary ?? onOpen}
                    className={cn(
                        "relative z-10 inline-flex h-7 shrink-0 items-center gap-1 overflow-hidden rounded-md px-3 text-xs font-medium transition-colors disabled:cursor-default",
                        action.style === "primary" && "bg-primary text-primary-foreground hover:bg-primary/90",
                        action.style === "outline" && "border bg-background hover:bg-muted disabled:text-muted-foreground",
                        action.style === "done" && "text-muted-foreground hover:text-foreground",
                    )}>
                    {action.style === "done" && <Check className="h-3.5 w-3.5" />}
                    <span className="relative">{action.label}</span>
                    {progress !== undefined && <span aria-hidden className="absolute inset-x-0 bottom-0 h-0.5 bg-foreground/60" style={{ width: `${progress}%` }} />}
                </button>
            </div>
        </article>
    );
}
