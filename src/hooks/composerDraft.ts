import type { SetStateAction } from "react";
import type { ComposerAttachment } from "@/data/Conversation";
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

export function createFileDraft() {
    return {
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
