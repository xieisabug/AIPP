import { invoke } from "@tauri-apps/api/core";
import type { AssistantListItem } from "@/data/Assistant";
import { useDataRefresh } from "./useDataRefresh";

interface UseAssistantListListenerOptions {
    onAssistantListChanged: (assistantList: AssistantListItem[]) => void;
    enabled?: boolean;
    initial?: boolean;
    onError?: (error: unknown) => void;
}

export function useAssistantListListener({
    onAssistantListChanged, enabled = true, initial = false, onError,
}: UseAssistantListListenerOptions) {
    useDataRefresh({
        events: enabled ? ["assistant_list_changed", "assistant_order_changed"] : [],
        initial: enabled && initial,
        refresh: async isCurrent => {
            const list = await invoke<AssistantListItem[]>("get_assistants");
            if (isCurrent()) onAssistantListChanged(list);
        },
        onError: onError ?? (error => console.error("加载助手失败", error)),
    });
}
