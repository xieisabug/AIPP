import type { SetStateAction } from "react";
import type { ComposerSelectionItem } from "@/utils/chatSelection";
import type { FileInfo, ComposerAttachment } from "@/data/Conversation";
import type { ButlerQuoteTarget } from "@/components/butler/ButlerQuote";

function createDraftValue<T>(initial: T) {
    let value = initial;
    const listeners = new Set<() => void>();
    return {
        get: () => value,
        set(update: SetStateAction<T>) {
            const next = typeof update === "function" ? (update as (previous: T) => T)(value) : update;
            if (Object.is(next, value)) return;
            value = next;
            listeners.forEach(notify => notify());
        },
        subscribe(notify: () => void) {
            listeners.add(notify);
            return () => { listeners.delete(notify); };
        },
    };
}

export interface ComposerSnapshot {
    text: string;
    files: FileInfo[];
    selections: ComposerSelectionItem[];
    quote: ButlerQuoteTarget | null;
    groupPost?: { signature: string; key: string } | null;
    failed?: boolean;
}

export function createFileDraft() {
    return {
        savedDrafts: createDraftValue<ComposerSnapshot[]>([]),
        attachments: createDraftValue<ComposerAttachment[] | null>(null),
        activeImports: new Set<number>(),
        pendingBatches: new Map<string, number[]>(),
        nextPendingId: -1,
        revision: 0,
        editedSinceRestore: false,
    };
}

export function createButlerComposerDraft() {
    return {
        files: createFileDraft(),
        quote: createDraftValue<ButlerQuoteTarget | null>(null),
        lastSubmission: { current: undefined as string | undefined },
        groupPost: null as { signature: string; key: string } | null,
    };
}

export type ButlerComposerDraft = ReturnType<typeof createButlerComposerDraft>;
