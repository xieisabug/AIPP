import type { ReactNode } from "react";
import { ArrowLeft, ChevronRight } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/utils/utils";
import { InfoList } from "../catalog/DetailParts";

/** 设计稿 §4.5：左栏区块顺序固定，没有内容的区块不显示。 */
export type DetailBlockId = "intro" | "includes" | "usage" | "settings" | "related";
export const DETAIL_BLOCK_ORDER: DetailBlockId[] = ["intro", "includes", "usage", "settings", "related"];

export interface DetailBlock {
    id: DetailBlockId;
    title?: string;
    count?: number;
    content: ReactNode;
}

export function orderedBlocks(blocks: DetailBlock[]): DetailBlock[] {
    return DETAIL_BLOCK_ORDER.flatMap((id) => blocks.filter((block) => block.id === id && hasContent(block.content)));
}

const hasContent = (content: ReactNode) => content !== null && content !== undefined && content !== false && content !== "";

export interface CapabilityDetailProps {
    icon: ReactNode;
    name: string;
    tagline?: string;
    /** 类型 · 来源 */
    meta: string;
    titleAction?: ReactNode;
    actions?: ReactNode;
    /** 页头下方的状态提示（需要授权、断开未完成等）。 */
    notice?: ReactNode;
    onBack: () => void;
    blocks: DetailBlock[];
    info: [string, ReactNode][];
    /** 所有更新、回退、卸载、删除入口只放在这里。 */
    manage: ReactNode;
}

export default function CapabilityDetail({ icon, name, tagline, meta, titleAction, actions, notice, onBack, blocks, info, manage }: CapabilityDetailProps) {
    const visible = orderedBlocks(blocks);
    return (
        <div className="space-y-6 wrap-anywhere" data-aipp-slot="capability-detail">
            <Button variant="ghost" size="sm" className="-ml-2 text-muted-foreground" onClick={onBack}>
                <ArrowLeft className="h-4 w-4" />返回
            </Button>
            <header className="space-y-4">
                <div className={cn("flex gap-4", titleAction ? "items-center" : "items-start")}>
                    {icon}
                    <div className="min-w-0 flex-1 space-y-1">
                        <h2 className="truncate text-lg font-semibold">{name}</h2>
                        {tagline && <p className="line-clamp-2 text-sm text-muted-foreground">{tagline}</p>}
                        <p className="truncate text-xs text-muted-foreground">{meta}</p>
                    </div>
                    {titleAction}
                </div>
                {actions && <div className="flex flex-wrap items-center gap-2">{actions}</div>}
                {notice}
            </header>
            <div className="grid items-start gap-8 lg:grid-cols-[minmax(0,1fr)_17rem]">
                <div className="min-w-0 space-y-8">
                    {visible.map((block) => (
                        <section key={block.id} className="space-y-3" data-block={block.id}>
                            {block.title && <h3 className="text-sm font-medium">
                                {block.title}
                                {block.count !== undefined && <span className="ml-1.5 font-normal text-muted-foreground">{block.count}</span>}
                            </h3>}
                            {block.content}
                        </section>
                    ))}
                </div>
                <aside className="min-w-0 space-y-6">
                    {info.length > 0 && <InfoList rows={info} />}
                    {hasContent(manage) && <section className="space-y-3">
                        <h4 className="text-sm font-medium">管理</h4>
                        <div className="space-y-1 rounded-lg border p-2 text-sm">{manage}</div>
                    </section>}
                </aside>
            </div>
        </div>
    );
}

/** 管理卡里的一行操作。 */
export function ManageItem({ children, onClick, danger = false, disabled = false, hint }: {
    children: ReactNode;
    onClick: () => void;
    danger?: boolean;
    disabled?: boolean;
    hint?: string;
}) {
    return (
        <button type="button" onClick={onClick} disabled={disabled}
            className={cn("flex w-full items-center gap-2 rounded-md px-2 py-2 text-left transition-colors hover:bg-muted disabled:pointer-events-none disabled:opacity-50",
                danger && "text-destructive hover:bg-destructive/5")}>
            <span className="min-w-0 flex-1">
                <span className="block truncate">{children}</span>
                {hint && <span className="block truncate text-xs text-muted-foreground">{hint}</span>}
            </span>
            <ChevronRight className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
        </button>
    );
}

/** 管理卡里没有操作时的一句说明（「内置，不需要管理」等）。 */
export function ManageNote({ children }: { children: ReactNode }) {
    return <p className="px-2 py-2 text-xs leading-5 text-muted-foreground">{children}</p>;
}
