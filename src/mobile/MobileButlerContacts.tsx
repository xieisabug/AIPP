import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import ButlerAvatar from "@/components/butler/ButlerAvatar";
import type { AssistantListItem } from "@/data/Assistant";
import type { ButlerMainLoadResponse } from "@/data/Butler";

export default function MobileButlerContacts({ onSelect }: { onSelect: (id: string) => void }) {
    const [assistants, setAssistants] = useState<AssistantListItem[]>([]);
    const [error, setError] = useState("");
    const [opening, setOpening] = useState(false);
    useEffect(() => {
        let live = true;
        invoke<AssistantListItem[]>("get_assistants").then(items => { if (live) setAssistants(items); })
            .catch(e => { if (live) setError(String(e)); });
        return () => { live = false; };
    }, []);
    const mounted = useRef(false);
    useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
    async function select(assistant?: AssistantListItem) {
        setOpening(true); setError("");
        try {
            const id = assistant ? await invoke<number>("open_butler_contact", { assistantId: assistant.id })
                : (await invoke<ButlerMainLoadResponse>("load_butler_main_conversation", { reconcile: false })).conversation.id;
            if (mounted.current) onSelect(String(id));
        } catch (e) { if (mounted.current) setError(String(e)); }
        finally { if (mounted.current) setOpening(false); }
    }
    const row = "flex h-14 w-full items-center gap-3 rounded-xl px-2 text-left active:bg-muted disabled:opacity-50";
    return <div className="min-h-0 flex-1 overflow-y-auto px-3 pb-3 pt-2" data-aipp-slot="mobile-butler-contacts">
        <button type="button" disabled={opening} className={row} onClick={() => void select()}>
            <ButlerAvatar id={0} chief size={36} figure />
            <span className="min-w-0 flex-1">
                <span className="block truncate text-sm font-medium">总管家</span>
                <span className="block truncate text-xs text-muted-foreground">统筹任务与助手</span>
            </span>
        </button>
        {assistants.length > 0 && <h3 className="mb-1 mt-3 px-2 text-xs font-medium text-muted-foreground">助手</h3>}
        {assistants.map(assistant => <button type="button" key={assistant.id} disabled={opening} className={row}
            onClick={() => void select(assistant)}>
            <ButlerAvatar id={assistant.id} size={36} compact figure />
            <span className="min-w-0 flex-1 truncate text-sm font-medium">{assistant.name}</span>
        </button>)}
        {error && <p role="alert" className="mt-2 break-words rounded-lg bg-muted px-3 py-2 text-sm text-destructive">{error}</p>}
    </div>;
}
