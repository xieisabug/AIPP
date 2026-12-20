import { AskPresentationContext } from "@/components/ask/AskPresentationContext";
import { ButlerLiveCardsContext } from "@/components/butler/ButlerPresentationContext";
import { AskWorkspace } from "@/components/ask/AskWorkspace";
import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { Check, Copy, Expand, Eye, EyeOff, Plus, RotateCcw, Settings } from "lucide-react";
import { toast } from "sonner";
import ConversationUI, { type ConversationFooterState, type InlineInteractionItem } from "@/components/ConversationUI";
import IconButton from "@/components/IconButton";
import { AntiLeakageProvider, useAntiLeakage } from "@/contexts/AntiLeakageContext";
import { useAppShortcuts } from "@/hooks/useAppShortcuts";
import { useChatInteractions, useChatWindowPlugins } from "@/hooks/useChatInteractions";
import { useColdStartHold } from "@/hooks/useColdStartReveal";
import { useTaskbarSource } from "@/hooks/useTaskbarBadge";
import { ConversationDraftContext, createConversationDraftStore, useConversationDraftStore } from "@/hooks/useConversationDraft";
import { useFeatureConfig } from "@/hooks/feature/useFeatureConfig";
import { useTheme } from "@/hooks/useTheme";
import { openAskInChat } from "@/utils/askHandoff";
import { getErrorMessage } from "@/utils/error";
import { copyableResponseText } from "@/utils/exportFormatters";
import { collectPreferredRetryCopyContent } from "@/utils/streamRetryAttempts";

interface AskFooterProps extends ConversationFooterState {
    conversationId: string;
    onNew: () => void;
    tasks: InlineInteractionItem[];
}

function AskFooter(props: AskFooterProps) {
    const { conversationId, assistantId, messages, running, creating, regenerate, onNew } = props;
    const drafts = useConversationDraftStore();
    const { enabled, isRevealed, toggleReveal } = useAntiLeakage();
    const [copiedText, setCopiedText] = useState("");
    const [expanding, setExpanding] = useState(false);
    const response = !running && [...messages].reverse()
        .find(message => message.message_type === "response" && message.id > 0);
    const text = useMemo(() => {
        if (running) return "";
        const visible = enabled && !isRevealed ? messages.slice(-1) : messages;
        return copyableResponseText(collectPreferredRetryCopyContent(visible)).trim();
    }, [enabled, isRevealed, messages, running]);

    useEffect(() => {
        if (!copiedText) return;
        const timer = window.setTimeout(() => setCopiedText(""), 1500);
        return () => window.clearTimeout(timer);
    }, [copiedText]);
    const copy = async () => {
        if (!text) return;
        try {
            await writeText(text);
            setCopiedText(text);
        } catch (error) {
            toast.error("复制回答失败", { description: getErrorMessage(error) });
        }
    };
    const expand = async () => {
        if (creating || expanding) return;
        setExpanding(true);
        try {
            if (await openAskInChat(drafts, conversationId, assistantId)) {
                if (drafts.files(conversationId).savedDrafts.get().length) {
                    // 已转交的只包含当前输入，其他未发送的草稿仍留在 Ask。
                    drafts.set(conversationId, "");
                    drafts.files(conversationId).attachments.set(null);
                    drafts.clearSelections(conversationId);
                } else onNew();
            }
        } catch (error) {
            const ask = getCurrentWebviewWindow();
            try {
                await ask.show();
                await ask.setFocus();
            } catch {
                // 打开窗口失败时仍保留原草稿并显示原始错误。
            }
            toast.error(getErrorMessage(error));
        } finally {
            setExpanding(false);
        }
    };
    const settings = () => void invoke("open_config_window");
    useAppShortcuts("ask", { new: onNew, fullscreen: expand, copy, settings });

    return (
        <AskWorkspace {...props} regenerateButton={response && regenerate && <IconButton title="重新生成" icon={<RotateCcw size={15} />}
                onClick={() => regenerate(response.id)} dataAippSlot="ask-footer-regenerate" />}>
            {enabled && <IconButton title={isRevealed ? "恢复遮盖" : "临时显示原文"} onClick={toggleReveal}
                icon={isRevealed ? <EyeOff size={16} /> : <Eye size={16} />} />}
            <IconButton title="新建对话" icon={<Plus size={16} />} onClick={onNew} dataAippSlot="ask-footer-new-conversation" />
            {text && <IconButton title="复制回答" icon={copiedText === text ? <Check size={16} /> : <Copy size={16} />}
                onClick={copy} dataAippSlot="ask-footer-copy-response" />}
            <IconButton title="打开聊天窗口" icon={<Expand size={16} />} disabled={creating || expanding}
                onClick={expand} dataAippSlot="ask-footer-open-chat-ui" />
            <IconButton title="打开设置" icon={<Settings size={16} />} onClick={settings} dataAippSlot="ask-footer-open-config" />
        </AskWorkspace>
    );
}

function AskSession({ plugins, onNew }: { plugins: ReturnType<typeof useChatWindowPlugins>; onNew: () => void }) {
    const [conversationId, setConversationId] = useState("");
    useTaskbarSource("ask", Number(conversationId) || 0);
    const [drafts] = useState(createConversationDraftStore);
    const interactions = useChatInteractions(conversationId, true);
    const previews = useMemo(() => interactions.inlineInteractionItems.filter(item => item.key.startsWith("preview-file-")),
        [interactions.inlineInteractionItems]);
    return (
        <ConversationDraftContext.Provider value={drafts}>
            <AskPresentationContext.Provider value>
                <ButlerLiveCardsContext.Provider value={{ file: previews[0]?.callId }}>
                    <ConversationUI
                        windowLabel="ask"
                        conversationId={conversationId}
                        onChangeConversationId={setConversationId}
                        pluginList={plugins}
                        hideHeader hideSidebar
                        inlineInteractionItems={previews}
                        inlineInteractionVisible={previews.length > 0}
                        previewFileOpen={interactions.isPreviewFileDialogOpen}
                        onPreviewFileContextClick={selection => interactions.reopenPersistedPreviewFile(selection.callId)}
                        renderFooter={state => <AskFooter {...state} tasks={interactions.askTasks} conversationId={conversationId} onNew={onNew} />}
                    />
                </ButlerLiveCardsContext.Provider>
            </AskPresentationContext.Provider>
        </ConversationDraftContext.Provider>
    );
}

export default function AskWindow() {
    useTheme("ask");
    useColdStartHold(false);
    const plugins = useChatWindowPlugins();
    const { getConfigValue } = useFeatureConfig();
    // 新建时一起销毁旧草稿和订阅，迟到的建会话回执不能再切换当前窗口。
    const [session, setSession] = useState(0);
    const reset = useCallback(() => setSession(current => current === session ? current + 1 : current), [session]);
    useEffect(() => {
        const onEscape = (event: KeyboardEvent) => {
            if (event.key !== "Escape" || event.isComposing || event.defaultPrevented) return;
            if (document.querySelector('[role="dialog"][data-state="open"],[role="menu"][data-state="open"],[role="alertdialog"]')) return;
            void getCurrentWebviewWindow().hide();
        };
        window.addEventListener("keydown", onEscape);
        const closed = listen("ask-window-hidden", reset);
        return () => {
            window.removeEventListener("keydown", onEscape);
            void closed.then(stop => stop());
        };
    }, [reset]);

    return (
        <div className="h-screen overflow-hidden bg-background" data-aipp-window="ask" data-aipp-slot="window-root">
            <AntiLeakageProvider key={session} enabled={getConfigValue("anti_leakage", "enabled") === "true"}>
                <AskSession plugins={plugins} onNew={reset} />
            </AntiLeakageProvider>
        </div>
    );
}
