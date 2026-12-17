import { createContext, Dispatch, SetStateAction, useCallback, useContext, useRef, useState, useSyncExternalStore } from "react";
import { FileInfo } from "@/data/Conversation";
import type { ComposerSelectionItem } from "@/utils/chatSelection";
import { createFileDraft, createButlerComposerDraft, type ButlerComposerDraft } from "./composerDraft";
import {
    draftAttachmentsToFileInfo,
    draftMissingAttachments,
    MobileDraftDto,
    DraftRestoreOptions,
    MobileDraftMissingAttachmentDto,
    useMobileDraftPersistence,
} from "./useMobileDraftPersistence";

const EMPTY_SELECTIONS: ComposerSelectionItem[] = [];

export function createConversationDraftStore() {
    const drafts = new Map<string, string>();
    const selections = new Map<string, ComposerSelectionItem[]>();
    const nextSelectionIds = new Map<string, number>();
    const desktopFiles = new Map<string, ReturnType<typeof createFileDraft>>();
    const butlerComposers = new Map<string, ButlerComposerDraft>();
    const listeners = new Set<() => void>();
    const selectionListeners = new Set<() => void>();
    const notifySelections = () => selectionListeners.forEach(notify => notify());
    return {
        files(id: string) {
            let draft = desktopFiles.get(id);
            if (!draft) {
                draft = createFileDraft();
                desktopFiles.set(id, draft);
            }
            return draft;
        },
        butlerComposer(id: string) {
            let composer = butlerComposers.get(id);
            if (!composer) {
                composer = createButlerComposerDraft();
                butlerComposers.set(id, composer);
            }
            return composer;
        },
        forgetButlerComposer(id: string) {
            const composer = butlerComposers.get(id);
            if (composer) composer.lastSubmission.current = undefined;
            butlerComposers.delete(id);
            if (drafts.delete(id)) listeners.forEach(notify => notify());
            if (selections.delete(id)) {
                nextSelectionIds.delete(id);
                notifySelections();
            }
        },
        get: (id: string) => drafts.get(id) ?? "",
        set(id: string, text: string) {
            if ((drafts.get(id) ?? "") === text) return;
            if (text) drafts.set(id, text);
            else drafts.delete(id);
            listeners.forEach(notify => notify());
        },
        subscribe(notify: () => void) {
            listeners.add(notify);
            return () => { listeners.delete(notify); };
        },
        getSelections: (id: string): ComposerSelectionItem[] => selections.get(id) ?? EMPTY_SELECTIONS,
        setSelections(id: string, update: SetStateAction<ComposerSelectionItem[]>) {
            const current = selections.get(id) ?? EMPTY_SELECTIONS;
            const next = typeof update === "function" ? update(current) : update;
            if (Object.is(next, current)) return;
            if (next.length > 0) {
                selections.set(id, next);
                const maxId = next.reduce((max, item) => Math.max(max, item.id), 0);
                nextSelectionIds.set(id, Math.max(nextSelectionIds.get(id) ?? 1, maxId + 1));
            } else {
                selections.delete(id);
                nextSelectionIds.delete(id);
            }
            notifySelections();
        },
        addSelection(id: string, item: Omit<ComposerSelectionItem, "id">): ComposerSelectionItem {
            const current = selections.get(id) ?? EMPTY_SELECTIONS;
            const nextId = nextSelectionIds.get(id) ?? (current.reduce((max, entry) => Math.max(max, entry.id), 0) + 1);
            nextSelectionIds.set(id, nextId + 1);
            const created = { ...item, id: nextId } as ComposerSelectionItem;
            selections.set(id, [...current, created]);
            notifySelections();
            return created;
        },
        updateSelection(id: string, itemId: number, comment: string) {
            const current = selections.get(id);
            if (!current?.length) return;
            const next = current.map((entry) => (entry.id === itemId ? { ...entry, comment } : entry));
            selections.set(id, next);
            notifySelections();
        },
        removeSelection(id: string, itemId: number) {
            const current = selections.get(id);
            if (!current?.length) return;
            const next = current.filter((entry) => entry.id !== itemId);
            if (next.length > 0) {
                selections.set(id, next);
            } else {
                selections.delete(id);
                nextSelectionIds.delete(id);
            }
            notifySelections();
        },
        clearSelections(id: string) {
            if (!selections.has(id)) return;
            selections.delete(id);
            nextSelectionIds.delete(id);
            notifySelections();
        },
        subscribeSelections(notify: () => void) {
            selectionListeners.add(notify);
            return () => { selectionListeners.delete(notify); };
        },
    };
}

export const ConversationDraftContext = createContext<ReturnType<typeof createConversationDraftStore> | null>(null);

export function useConversationDraftStore() {
    const windowDrafts = useContext(ConversationDraftContext);
    const [localDrafts] = useState(createConversationDraftStore);
    return windowDrafts ?? localDrafts;
}

/** Desktop session drafts; mobile persists in the native app-local DB, never browser storage. */
export function useConversationDraft(
    conversationId: string,
    onRestoreAttachments?: (files: FileInfo[]) => void,
    onDraftReady?: () => void,
    onMissingAttachments?: (missing: MobileDraftMissingAttachmentDto[]) => void,
): [string, Dispatch<SetStateAction<string>>, (attachmentIds: number[]) => void] {
    const drafts = useConversationDraftStore();
    const content = useSyncExternalStore(drafts.subscribe, () => drafts.get(conversationId));
    const restoreAttachments = useRef(onRestoreAttachments);
    restoreAttachments.current = onRestoreAttachments;
    const draftReady = useRef(onDraftReady);
    draftReady.current = onDraftReady;
    const missingAttachments = useRef(onMissingAttachments);
    missingAttachments.current = onMissingAttachments;

    const { saveContent, saveAttachmentIds } = useMobileDraftPersistence(
        conversationId,
        (draft: MobileDraftDto, options?: DraftRestoreOptions) => {
            drafts.set(conversationId, draft.content);
            if (!options?.preserveAttachments) {
                restoreAttachments.current?.(draftAttachmentsToFileInfo(draft.attachments));
            }
            const missing = draftMissingAttachments(draft);
            if (missing.length > 0) missingAttachments.current?.(missing);
        },
        () => draftReady.current?.(),
    );

    const setDraft = useCallback<Dispatch<SetStateAction<string>>>(
        (value) => {
            const previous = drafts.get(conversationId);
            const next = typeof value === "function" ? value(previous) : value;
            drafts.set(conversationId, next);
            saveContent(next);
        },
        [conversationId, drafts, saveContent],
    );

    return [content, setDraft, saveAttachmentIds];
}

export function useConversationSelections(conversationKey: string) {
    const drafts = useConversationDraftStore();
    const items = useSyncExternalStore(
        drafts.subscribeSelections,
        () => drafts.getSelections(conversationKey),
    );
    const addSelection = useCallback(
        (item: Omit<ComposerSelectionItem, "id">) => drafts.addSelection(conversationKey, item),
        [conversationKey, drafts],
    );
    const updateSelection = useCallback(
        (itemId: number, comment: string) => drafts.updateSelection(conversationKey, itemId, comment),
        [conversationKey, drafts],
    );
    const removeSelection = useCallback(
        (itemId: number) => drafts.removeSelection(conversationKey, itemId),
        [conversationKey, drafts],
    );
    const clearSelections = useCallback(
        () => drafts.clearSelections(conversationKey),
        [conversationKey, drafts],
    );
    const setSelections = useCallback(
        (update: SetStateAction<ComposerSelectionItem[]>) => drafts.setSelections(conversationKey, update),
        [conversationKey, drafts],
    );
    return { items, addSelection, updateSelection, removeSelection, clearSelections, setSelections };
}
