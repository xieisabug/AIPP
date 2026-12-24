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

export function useSendButtonSlots(plugins: LoadedPlugin[] | null | undefined, {
    conversationId, conversationName, assistantId, assistantName, isResponding, inputText, fileCount, isMobile, windowLabel,
}: SendButtonContext) {
    const { config } = useDisplayConfig();
    const activeTheme = config && (config.theme || "default");
    const themeDecoration = useMemo(() => {
        if (!plugins?.length || !activeTheme || isMobile || windowLabel === "ask") return null;
        return pluginRuntime.renderInputSlot(plugins, "chat.input.decoration", { activeTheme, windowLabel });
    }, [plugins, activeTheme, isMobile, windowLabel]);
    return useMemo(() => {
        // null 表示窗口还在加载插件；空列表表示加载结束且没有插件。
        if (plugins === null || (!activeTheme && plugins?.length)) return { sendButtonPending: true };
        const context = {
            activeTheme: activeTheme ?? "default", conversationId, conversationName, assistantId, assistantName,
            isResponding, inputText, fileCount, placement: windowLabel === "ask" ? "top" : "bottom", isMobile, windowLabel,
        };
        return {
            themeDecoration,
            sendButtonVisual: pluginRuntime.renderSendButtonSlot(plugins ?? [], "chat.input.send-button-visual", context),
            sendButtonIcon: pluginRuntime.renderSendButtonSlot(plugins ?? [], "chat.input.send-button-icon", context),
        };
    }, [plugins, activeTheme, themeDecoration, conversationId, conversationName, assistantId, assistantName, isResponding, inputText, fileCount, isMobile, windowLabel]);
}
