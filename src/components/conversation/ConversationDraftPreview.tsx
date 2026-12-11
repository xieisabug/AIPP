import { PencilLine } from "lucide-react";
import { useContext, useSyncExternalStore, type ReactNode } from "react";
import AntiLeakageContext from "@/contexts/AntiLeakageContext";
import { ConversationDraftContext } from "@/hooks/useConversationDraft";
import { maskContent } from "@/utils/antiLeakage";

const subscribeToNothing = () => () => {};

export function ConversationDraftPreview({ draftKey, children }: { draftKey?: string; children?: ReactNode }) {
    const drafts = useContext(ConversationDraftContext);
    const privacy = useContext(AntiLeakageContext);
    const draft = useSyncExternalStore(drafts?.subscribe ?? subscribeToNothing,
        () => draftKey ? drafts?.get(draftKey) ?? "" : "");
    const preview = draft.trim();
    if (!preview) return <>{children}</>;

    return <span className="flex min-w-0 max-w-full items-center gap-1 text-xs font-normal text-muted-foreground">
        <PencilLine aria-hidden="true" className="size-3 shrink-0 text-destructive" />
        <span className="sr-only">未发送草稿：</span>
        <span className="truncate">{privacy?.enabled && !privacy.isRevealed ? maskContent(preview) : preview}</span>
    </span>;
}
