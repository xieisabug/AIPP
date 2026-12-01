import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";

interface Defaults {
    approval_policy: string;
    sandbox: string;
}
type Selection = Partial<Defaults & { collaboration_mode: string }>;

/** Before a session connects, display the assistant defaults and send only explicit choices. */
export function useCodexComposerSettings(scope: string, assistantId: number | null, pending: boolean) {
    const [loaded, setLoaded] = useState<{ assistantId: number; values: Defaults } | null>(null);
    const [draft, setDraft] = useState<{ scope: string; values: Selection } | null>(null);
    useEffect(() => {
        setDraft(previous => pending && previous?.scope === scope ? previous : null);
    }, [pending, scope]);
    useEffect(() => {
        setLoaded(null);
        if (!pending || !assistantId) return;
        let active = true;
        void invoke<Defaults | null>("get_codex_agent_defaults", { assistantId }).then(values => {
            if (active && values) setLoaded({ assistantId, values });
        }).catch(error => {
            if (active) toast.error("读取 Codex 审批策略和沙箱模式失败", { description: String(error) });
        });
        return () => { active = false; };
    }, [assistantId, pending]);
    const choose = useCallback((field: keyof Selection, value: string) => {
        setDraft(previous => ({ scope, values: { ...(previous?.scope === scope ? previous.values : {}), [field]: value } }));
    }, [scope]);
    const overrides = pending && draft?.scope === scope ? draft.values : undefined;
    const defaults = pending && loaded?.assistantId === assistantId ? loaded?.values : undefined;
    return { defaults, overrides, choose };
}
