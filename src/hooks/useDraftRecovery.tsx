import type { FileInfo } from "@/data/Conversation";
import { useSyncExternalStore } from "react";
import type { ButlerComposerDraft, ComposerSnapshot } from "./composerDraft";
import type { createConversationDraftStore } from "./useConversationDraft";

// 失败回执可能在用户切走后到达。按发送时的会话读取完整草稿，不能分别补空字段。
export function useDraftRecovery(store: ReturnType<typeof createConversationDraftStore>, id: string,
    composer?: ButlerComposerDraft) {
    const files = composer?.files ?? store.files(id);
    const saved = files.savedDrafts;
    const drafts = useSyncExternalStore(saved.subscribe, saved.get);

    function occupied() {
        return Boolean(store.get(id) || files.attachments.get()?.length || store.getSelections(id).length
            || composer?.quote.get());
    }

    function apply(snapshot: ComposerSnapshot) {
        store.set(id, snapshot.text);
        files.attachments.set(snapshot.files.length ? snapshot.files : null);
        store.setSelections(id, snapshot.selections);
        if (composer) {
            composer.quote.set(snapshot.quote);
            composer.groupPost = snapshot.groupPost ?? null;
        }
    }

    function recover(snapshot: ComposerSnapshot, key: string) {
        if (composer && !composer.lastSubmission.current) return;
        if (occupied() || (composer && composer.lastSubmission.current !== key)) {
            saved.set(previous => [...previous, { ...snapshot, failed: true }]);
        } else {
            apply(snapshot);
        }
    }

    function switchDraft() {
        const [next, ...rest] = saved.get();
        const currentFiles = files.attachments.get() ?? [];
        if (!next || currentFiles.some(file => "pending" in file)) return;
        if (occupied()) {
            rest.push({
                text: store.get(id), selections: store.getSelections(id), quote: composer?.quote.get() ?? null,
                files: currentFiles.filter((file): file is FileInfo => !("pending" in file)), groupPost: composer?.groupPost,
            });
        }
        saved.set(rest);
        apply(next);
    }

    const first = drafts[0];
    const importing = files.attachments.get()?.some(file => "pending" in file);
    const chip = first ? <button type="button" onClick={switchDraft} disabled={importing}
        title={importing ? "正在导入附件" : "切换草稿，当前输入会保留"}
        className="mr-2 shrink-0 text-xs text-primary hover:underline disabled:opacity-50">
        {first.failed ? "发送失败 · " : ""}{occupied() ? "切换草稿" : "恢复草稿"}
        {drafts.length > 1 && " (" + drafts.length + ")"}
    </button> : null;
    return { recover, chip };
}
