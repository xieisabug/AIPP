import { useMemo, useState } from "react";
import { Search, X } from "lucide-react";
import { Sheet, SheetContent, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import { Input } from "@/components/ui/input";
import { cn } from "@/utils/utils";
import type { TurnRailItem } from "./ConversationTurnRail";

export interface MobileTurnSheetProps {
    open: boolean;
    onOpenChange: (open: boolean) => void;
    turns: TurnRailItem[];
    activeTurnId: number | null;
    onSelect: (messageId: number) => void;
}

/**
 * Mobile bottom sheet for jumping to any user turn in long conversations (#256).
 * Reuses TurnRailItem data from ConversationTurnRail and avoids stealing composer/IME focus.
 */
export default function MobileTurnSheet({
    open,
    onOpenChange,
    turns,
    activeTurnId,
    onSelect,
}: MobileTurnSheetProps) {
    const [query, setQuery] = useState("");
    const normalizedQuery = query.trim().toLowerCase();

    const indexedTurns = useMemo(
        () =>
            turns.map((turn, index) => ({
                turn,
                index,
            })),
        [turns],
    );

    const filteredTurns = useMemo(() => {
        if (!normalizedQuery) return indexedTurns;
        return indexedTurns.filter(
            ({ turn, index }) =>
                turn.preview.toLowerCase().includes(normalizedQuery) ||
                String(index + 1) === normalizedQuery,
        );
    }, [indexedTurns, normalizedQuery]);

    const handleOpenChange = (next: boolean) => {
        if (!next) {
            setQuery("");
        }
        onOpenChange(next);
    };

    return (
        <Sheet open={open} onOpenChange={handleOpenChange}>
            <SheetContent
                side="bottom"
                hideCloseButton
                aria-describedby={undefined}
                onOpenAutoFocus={(event) => event.preventDefault()}
                onCloseAutoFocus={(event) => event.preventDefault()}
                className="flex max-h-[75dvh] flex-col gap-0 rounded-t-2xl border-t-0 px-0 pt-2 pb-[max(0.75rem,env(safe-area-inset-bottom))]"
                data-aipp-slot="chat-mobile-turn-sheet"
            >
                <div className="mx-auto mb-2 h-1 w-10 shrink-0 rounded-full bg-muted-foreground/30" aria-hidden />
                <SheetHeader className="flex flex-row items-center justify-between px-4 pb-2">
                    <div>
                        <SheetTitle className="text-base">对话轮次（共 {turns.length} 轮）</SheetTitle>
                    </div>
                    <button
                        type="button"
                        aria-label="关闭轮次列表"
                        className="flex min-h-11 min-w-11 items-center justify-center rounded-md text-muted-foreground active:bg-muted"
                        onClick={() => handleOpenChange(false)}
                    >
                        <X className="h-5 w-5" />
                    </button>
                </SheetHeader>

                {turns.length >= 12 ? (
                    <div className="px-4 pb-2">
                        <div className="relative">
                            <Search className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-muted-foreground" />
                            <Input
                                value={query}
                                onChange={(e) => setQuery(e.target.value)}
                                placeholder="筛选轮次关键词或序号"
                                className="min-h-11 pl-9 pr-9"
                                aria-label="筛选轮次"
                            />
                            {query ? (
                                <button
                                    type="button"
                                    aria-label="清除筛选"
                                    className="absolute right-1 top-1/2 flex min-h-9 min-w-9 -translate-y-1/2 items-center justify-center text-muted-foreground"
                                    onClick={() => setQuery("")}
                                >
                                    <X className="h-4 w-4" />
                                </button>
                            ) : null}
                        </div>
                    </div>
                ) : null}

                <div
                    className="flex-1 overflow-y-auto px-3"
                    role="list"
                    aria-label="对话轮次列表"
                    data-aipp-slot="chat-mobile-turn-sheet-list"
                >
                    {filteredTurns.length === 0 ? (
                        <div className="py-8 text-center text-sm text-muted-foreground">
                            没有匹配的轮次
                        </div>
                    ) : (
                        filteredTurns.map(({ turn, index }) => {
                            const isCurrent = turn.id === activeTurnId;
                            return (
                                <button
                                    key={turn.id}
                                    type="button"
                                    role="listitem"
                                    aria-current={isCurrent ? "true" : undefined}
                                    data-aipp-slot="chat-mobile-turn-sheet-item"
                                    className={cn(
                                        "mb-1 flex min-h-11 w-full items-center gap-3 rounded-xl px-3 py-2.5 text-left text-sm transition-colors active:bg-muted",
                                        isCurrent
                                            ? "bg-muted font-medium text-foreground"
                                            : "text-foreground/90",
                                    )}
                                    style={{
                                        contentVisibility: "auto",
                                        containIntrinsicSize: "52px",
                                    }}
                                    onClick={() => {
                                        handleOpenChange(false);
                                        onSelect(turn.id);
                                    }}
                                >
                                    <span
                                        className={cn(
                                            "flex h-6 min-w-6 shrink-0 items-center justify-center rounded-full px-1.5 text-xs",
                                            isCurrent
                                                ? "bg-foreground text-background"
                                                : "bg-muted text-muted-foreground",
                                        )}
                                    >
                                        {index + 1}
                                    </span>
                                    <span className="line-clamp-2 min-w-0 flex-1 break-words">
                                        {turn.preview}
                                    </span>
                                </button>
                            );
                        })
                    )}
                </div>
            </SheetContent>
        </Sheet>
    );
}
