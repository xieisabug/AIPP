import { createContext, useContext, useEffect, useRef, useState } from "react";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import {
    chatSelectionFromAttrs,
    describeChatSelectionSource,
    type ChatSelectionTagAttrs,
    type SentChatSelection,
} from "@/utils/chatSelection";
import { SelectionChip } from "./SelectionChip";

export interface ChatSelectionJumpTarget {
    messageId?: number;
    groupSeq?: number;
}

/** 详情里的原消息入口。普通聊天和私聊按 messageId 跳转，管家群聊按 groupSeq 跳转。 */
export const ChatSelectionJumpContext = createContext<((target: ChatSelectionJumpTarget) => void) | null>(null);

export function SentSelectionChip({ item }: { item: SentChatSelection }) {
    const jump = useContext(ChatSelectionJumpContext);
    const { messageId, groupSeq, selectedText } = item.selection;
    const source = describeChatSelectionSource(item.selection);
    const [mode, setMode] = useState<"preview" | "pinned" | null>(null);
    const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
    const cancelTimer = () => clearTimeout(timer.current);
    useEffect(() => cancelTimer, []);

    // 给指针从徽章移入浮层留出时间。点击固定后，移开指针仍可阅读或复制长选区。
    const leave = () => {
        cancelTimer();
        if (mode === "preview") timer.current = setTimeout(() => setMode(null), 150);
    };

    return (
        <Popover open={mode !== null} onOpenChange={(open) => {
            cancelTimer();
            setMode(open ? "pinned" : null);
        }}>
            <PopoverTrigger asChild>
                <SelectionChip
                    item={item}
                    data-testid="message-text-selection"
                    onPointerEnter={(event) => {
                        if (event.pointerType !== "mouse") return;
                        cancelTimer();
                        if (!mode) timer.current = setTimeout(() => setMode("preview"), 180);
                    }}
                    onPointerLeave={leave}
                    onClick={(event) => {
                        if (mode === "preview") {
                            event.preventDefault();
                            cancelTimer();
                            setMode("pinned");
                        }
                    }}
                />
            </PopoverTrigger>
            <PopoverContent
                side="top"
                align="start"
                collisionPadding={12}
                aria-label={item.kind === "chat_suggestion" ? `建议 ${item.id}` : "选择文本"}
                data-aipp-no-selection-toolbar="true"
                onPointerEnter={cancelTimer}
                onPointerLeave={leave}
                onOpenAutoFocus={(event) => event.preventDefault()}
                onCloseAutoFocus={(event) => event.preventDefault()}
                className="flex max-h-[min(60vh,var(--radix-popover-content-available-height))] w-[304px] max-w-[calc(100vw-24px)] flex-col gap-2 overflow-y-auto p-3 text-xs [overflow-wrap:anywhere]"
            >
                <div className="flex items-center justify-between gap-2">
                    <span className="min-w-0 font-medium">{source}</span>
                    {jump && (messageId !== undefined || groupSeq !== undefined) && (
                        <button
                            type="button"
                            className="shrink-0 cursor-pointer text-muted-foreground hover:text-foreground hover:underline"
                            onClick={() => {
                                setMode(null);
                                jump({ messageId, groupSeq });
                            }}
                        >
                            查看原消息
                        </button>
                    )}
                </div>
                {selectedText && <div className="whitespace-pre-wrap border-l-2 border-border pl-2 text-muted-foreground">{selectedText}</div>}
                {item.comment && <div className="whitespace-pre-wrap">{item.comment}</div>}
            </PopoverContent>
        </Popover>
    );
}

/** 独立渲染的标签没有外层建议，仍可按选择文本查看摘录。 */
export default function MessageTextSelection(attrs: Partial<ChatSelectionTagAttrs>) {
    return <SentSelectionChip item={{ kind: "chat_quote", id: 1, selection: chatSelectionFromAttrs(attrs) }} />;
}
