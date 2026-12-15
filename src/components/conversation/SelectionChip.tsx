import type { ComponentProps } from "react";
import { MessageSquarePlus, Quote, X } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { OfficeFormatIcon } from "@/components/office/OfficePreviewPane";
import { composerSelectionChipLabel, composerSelectionTitle, type ComposerSelectionItem } from "@/utils/chatSelection";

interface SelectionChipProps extends ComponentProps<"button"> {
    item: ComposerSelectionItem;
    onRemove?: (id: number) => void;
}

/** 输入框和已发送消息共用同一枚徽章，只有草稿允许删除。 */
export function SelectionChip({ item, onRemove, ...props }: SelectionChipProps) {
    const label = composerSelectionChipLabel(item);
    const iconClass = "size-3 shrink-0 text-muted-foreground";
    const button = (
        <button
            type="button"
            className="inline-flex min-w-0 cursor-pointer items-center gap-1 text-left hover:text-foreground disabled:opacity-50"
            {...props}
        >
            {item.kind === "office_suggestion" ? (
                <OfficeFormatIcon ext={item.format} className={iconClass} />
            ) : item.kind === "chat_quote" ? (
                <Quote className={iconClass} />
            ) : (
                <MessageSquarePlus className={iconClass} />
            )}
            <span className="truncate">{label}</span>
        </button>
    );
    const style = "max-w-[min(220px,100%)] gap-1 px-2 py-0.5 text-xs font-normal";
    if (!onRemove) {
        return <Badge asChild variant="secondary" className={style}>{button}</Badge>;
    }
    return (
        <Badge
            variant="secondary"
            title={composerSelectionTitle(item)}
            className={style + " aipp-selection-chip pr-1"}
            data-testid={`composer-selection-chip-${item.id}`}
        >
            {button}
            <button
                type="button"
                disabled={props.disabled}
                aria-label={`删除 ${label}`}
                title={`删除 ${label}`}
                className="aipp-icon-button inline-flex size-4 shrink-0 items-center justify-center rounded-full text-muted-foreground hover:bg-muted-foreground/15 hover:text-foreground disabled:opacity-50"
                onClick={() => onRemove(item.id)}
            >
                <X className="size-3" />
            </button>
        </Badge>
    );
}
