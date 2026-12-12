import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { AssistantBasicInfo } from "@/data/ArtifactCollection";
import { useDataRefresh } from "./useDataRefresh";

export function useArtifactAssistants(enabled = true) {
    const [assistants, setAssistants] = useState<AssistantBasicInfo[]>([]);
    useDataRefresh({
        events: enabled ? ["assistant_list_changed", "assistant_order_changed"] : [],
        initial: enabled,
        refresh: async isCurrent => {
            const list = await invoke<AssistantBasicInfo[]>("artifact_get_assistants");
            if (isCurrent()) setAssistants(list);
        },
        onError: error => console.warn("读取制品助手列表失败", error),
    });
    return assistants;
}
