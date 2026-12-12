import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { History, Loader2 } from "lucide-react";
import UnifiedMarkdown from "@/components/UnifiedMarkdown";
import type { MessagePreviewData } from "@/components/mcp-tool-components/MessagePreviewToolCall";
import { Button } from "@/components/ui/button";
import { CompactDialogContent, CompactDialogHeader, Dialog } from "@/components/ui/dialog";
import { useFocusedWindow } from "@/hooks/useFocusedWindow";
import { markRepliesRead } from "@/services/butlerGroupService";
import { getErrorMessage } from "@/utils/error";
import type { RecoveredReply } from "./ButlerContactList";

interface Props {
    viewer: number;
    next?: RecoveredReply;
    refresh: () => Promise<void>;
    openHistory: (reply: RecoveredReply) => void;
}

// 回执刷新后仍保留用户正在阅读的原文，下一条必须由用户主动打开。
export default function RecoveredContactReplies({ viewer, next, refresh, openHistory }: Props) {
    const [selected, setSelected] = useState<RecoveredReply>();
    return <>
        {next && <Button type="button" variant="ghost" size="sm"
            className="min-w-0 max-w-full gap-1.5 px-2 text-xs text-primary"
            title={`其他会话有 ${next.count} 条未读`} onClick={() => setSelected(next)}>
            <History className="size-4 shrink-0" />
            <span className="truncate">其他会话 · {next.count} 条未读</span>
        </Button>}
        {selected && <Dialog open onOpenChange={open => { if (!open) setSelected(undefined); }}>
            <CompactDialogContent className="sm:max-w-2xl" aria-describedby={undefined}>
                <CompactDialogHeader title={selected.title} subtitle="已归档" icon={<History className="size-4" />} />
                <OriginalReply key={selected.messageId} viewer={viewer} reply={selected} refresh={refresh} />
                <div className="flex shrink-0 items-center justify-between border-t px-4 py-2">
                    <Button variant="ghost" size="sm" onClick={() => openHistory(selected)}>查看原会话</Button>
                    {next && next.messageId !== selected.messageId &&
                        <Button size="sm" onClick={() => setSelected(next)}>下一条未读</Button>}
                </div>
            </CompactDialogContent>
        </Dialog>}
    </>;
}

function OriginalReply({ viewer, reply, refresh }: Pick<Props, "viewer" | "refresh"> & { reply: RecoveredReply }) {
    const [content, setContent] = useState<string>();
    const [error, setError] = useState("");
    const [attempt, setAttempt] = useState(0);
    const focused = useFocusedWindow();
    const submitted = useRef(false);
    const { conversationId, messageId } = reply;
    useEffect(() => {
        let active = true;
        invoke<MessagePreviewData>("get_message_preview", { viewerConversationId: viewer, messageId, workRef: null })
            .then(result => {
                if (!active) return;
                if (result.conversation_id !== conversationId || result.message_id !== messageId || !result.archived || !result.content.trim()) {
                    throw new Error("原消息已变更，请重新打开");
                }
                setContent(result.content);
            })
            .catch(reason => { if (active) setError(getErrorMessage(reason)); });
        return () => { active = false; };
    }, [viewer, conversationId, messageId, attempt]);

    useEffect(() => {
        if (!focused || !content || submitted.current) return;
        // 等弹窗与正文绘制完成。加载失败、后台窗口和提前关闭都不确认。
        const timer = window.setTimeout(() => {
            if (document.hidden || !document.hasFocus()) return;
            submitted.current = true;
            void markRepliesRead(conversationId, messageId, false, [messageId])
                .then(refresh)
                .catch(reason => setError(`记录已读失败，${getErrorMessage(reason)}`));
        }, 250);
        return () => window.clearTimeout(timer);
    }, [focused, content, conversationId, messageId, refresh]);

    return <div className="min-h-0 overflow-y-auto px-5 py-4 text-sm">
        {content && <UnifiedMarkdown>{content}</UnifiedMarkdown>}
        {!content && !error && <Loader2 aria-label="正在读取原消息" className="mx-auto size-4 animate-spin" />}
        {error && <div role="alert" className="flex items-center gap-2">
            <span className="text-destructive">{error}</span>
            <Button variant="outline" size="sm" onClick={() => {
                submitted.current = false;
                setError("");
                setContent(undefined);
                setAttempt(value => value + 1);
            }}>重试</Button>
        </div>}
    </div>;
}
