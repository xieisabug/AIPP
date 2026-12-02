import { useMemo } from "react";
import { pluginRuntime, type LoadedPlugin } from "@/services/PluginRuntime";
import { useDisplayConfig } from "./useDisplayConfig";

interface SendButtonContext {
    conversationId: number | null;
    conversationName: string;
    assistantId: number | null;
    assistantName: string;
    isResponding: boolean;
    inputText: string;
    fileCount: number;
    isMobile: boolean;
    windowLabel: string;
}

export function useSendButtonSlots(plugins: LoadedPlugin[] | undefined, {
    conversationId, conversationName, assistantId, assistantName, isResponding, inputText, fileCount, isMobile, windowLabel,
}: SendButtonContext) {
    const { config } = useDisplayConfig();
    const activeTheme = config?.theme ?? "default";
    return useMemo(() => {
        const context = {
            activeTheme, conversationId, conversationName, assistantId, assistantName,
            isResponding, inputText, fileCount, placement: "bottom", isMobile, windowLabel,
        };
        return {
            sendButtonVisual: pluginRuntime.renderSendButtonSlot(plugins ?? [], "chat.input.send-button-visual", context),
            sendButtonIcon: pluginRuntime.renderSendButtonSlot(plugins ?? [], "chat.input.send-button-icon", context),
        };
    }, [plugins, activeTheme, conversationId, conversationName, assistantId, assistantName, isResponding, inputText, fileCount, isMobile, windowLabel]);
}
