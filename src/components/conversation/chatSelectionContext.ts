import { createContext, useContext } from "react";
import { invoke } from "@tauri-apps/api/core";
import { officeSourceKey } from "@/utils/officeFile";
import type {
    ComposerSelectionItem,
    InlineOfficeSuggestionItem,
    RegisteredOfficeSelectionRef,
} from "@/utils/chatSelection";

export interface ChatSelectionComposerApi {
    focus: () => void;
    /** 将内联 Office 预览中的选区建议添加到当前聊天输入框。 */
    addOfficeSuggestion: (item: Omit<InlineOfficeSuggestionItem, "id">) => void;
    /** 当前会话标识（用于提示发往哪里）。 */
    label: string;
}

/**
 * 由 ConversationUI 和 ButlerGroupChat 提供，供消息引用和内联 Office 建议使用当前会话的输入框。
 */
export const ChatSelectionComposerContext = createContext<ChatSelectionComposerApi | null>(null);

export const useChatSelectionComposer = () => useContext(ChatSelectionComposerContext);

/**
 * 发送前统一为输入框里的内联 Office 建议登记 `office_file_ref`（按文件去重，同一文件共用一个 refId）。
 */
export async function resolveComposerOfficeRefs(
    items: readonly ComposerSelectionItem[],
    conversationId: number | null,
): Promise<Map<string, RegisteredOfficeSelectionRef>> {
    const resolved = new Map<string, RegisteredOfficeSelectionRef>();
    const uniqueFiles = new Map<string, InlineOfficeSuggestionItem>();

    for (const item of items) {
        if (item.kind !== "office_suggestion") continue;
        const key = officeSourceKey(item.source);
        const existing = uniqueFiles.get(key);
        if (existing) {
            if (existing.sha256 !== item.sha256) {
                throw new Error(`OFFICE_PREVIEW_ERROR:stale_selection:「${item.fileName}」的选区来自不同版本，请重新加载预览后选择`);
            }
            continue;
        }
        uniqueFiles.set(key, item);
    }

    for (const [key, item] of uniqueFiles) {
        const ref = await invoke<RegisteredOfficeSelectionRef>("register_office_selection_ref", {
            source: item.source,
            expectedSha256: item.sha256,
            includeDocumentText: false,
            conversationId,
        });
        resolved.set(key, ref);
    }

    return resolved;
}
