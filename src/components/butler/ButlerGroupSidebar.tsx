import { useMemo, useState, type ReactNode } from "react";
import { CornerUpLeft } from "lucide-react";
import { toast } from "sonner";
import ChatSidebar from "@/components/chat-sidebar/ChatSidebar";
import type { ContextItem, SidebarArtifact, SidebarMessageSource, TodoItem } from "@/components/chat-sidebar/types";
import ImageAttachments from "@/components/message-item/ImageAttachments";
import { openPublishedArtifact, type ShowArtifactResult } from "@/components/mcp-tool-components/ArtifactToolCall";
import { Button } from "@/components/ui/button";
import { CompactDialogBody, CompactDialogContent, CompactDialogFooter, CompactDialogHeader, Dialog } from "@/components/ui/dialog";
import { parseGroupTime, type ButlerGroupDetail, type ButlerGroupMember } from "@/data/ButlerGroup";
import { visibleGroupTurn, type GroupResult } from "./butlerGroupResults";
import { useGroupPlans } from "./useGroupPlans";

interface GroupArtifact extends SidebarArtifact {
    conversation: number;
    publication: ShowArtifactResult;
    messageSource: SidebarMessageSource;
    time: number;
}

interface GroupFile extends ContextItem {
    time: number;
    messageSource: SidebarMessageSource;
    preview: ReactNode;
}

interface Props {
    detail: ButlerGroupDetail;
    speakers: ReadonlyMap<number, ButlerGroupMember>;
    results: ReadonlyMap<number, GroupResult[]>;
    expanded: boolean;
    narrow: boolean;
    onToggle: () => void;
    onLocate: (seq: number) => void;
}

export default function ButlerGroupSidebar({ detail, speakers, results, onLocate, expanded, narrow, onToggle }: Props) {
    const plans = useGroupPlans(expanded ? detail.members.map(m => m.conversation_id).join(",") : "");
    const [previewKey, setPreviewKey] = useState<string>();
    const { artifacts, files } = useMemo(() => {
        const artifacts: GroupArtifact[] = [];
        const files: GroupFile[] = [];
        if (!expanded && !previewKey) return { artifacts, files };
        const bySeq = new Map(detail.messages.map(message => [message.seq, message]));
        for (const [conversation, events] of results) {
            const member = speakers.get(conversation);
            if (!member) continue;
            for (const event of events) {
                if (!event.delivery) continue;
                const turn = visibleGroupTurn(event, detail.interaction_turns, bySeq);
                if (!turn) continue;
                const { title } = event.delivery;
                const id = `${conversation}:${event.key}`;
                const messageSource = { sender: member.name, seq: turn.reply_seq ?? turn.trigger_seq };
                if (event.delivery.kind === "artifact") {
                    const publication = event.delivery.artifact;
                    artifacts.push({ id, title, conversation, publication, messageSource, time: event.time,
                        language: publication.language || publication.preview_type || "Artifact", version: publication.version });
                } else {
                    files.push({ id, name: title, type: "preview_file", source: "mcp", time: event.time, messageSource, preview: event.content });
                }
            }
        }
        for (const message of detail.messages) {
            for (const attachment of message.attachment_list ?? []) {
                const title = attachment.attachment_url?.split(/[\\/]/).pop() || "附件";
                files.push({ id: `attachment:${message.seq}:${attachment.id}`, time: parseGroupTime(message.created_at).getTime(),
                    name: title, type: "user_file", source: message.sender_member === null ? "user" : "assistant",
                    messageSource: { seq: message.seq, sender: message.sender_member === null ? "我" : message.sender_name },
                    attachmentData: { type: attachment.attachment_type },
                    preview: <ImageAttachments attachments={[attachment]} conversationId={message.source_conversation_id ?? detail.id}
                        messageContent="" messageId={message.source_message_id ?? undefined} /> });
            }
        }
        const newestFirst = (a: { messageSource: SidebarMessageSource; time: number }, b: typeof a) =>
            b.messageSource.seq - a.messageSource.seq || b.time - a.time;
        return { artifacts: artifacts.sort(newestFirst), files: files.sort(newestFirst) };
    }, [detail.messages, detail.interaction_turns, detail.id, speakers, results, expanded, previewKey]);
    const todos = useMemo(() => detail.members.flatMap(member => (plans.get(member.conversation_id)?.todos ?? [])
        .map((todo): TodoItem => ({ ...todo, owner: { id: member.conversation_id, name: member.name } }))), [plans, detail.members]);
    const selected = files.find(file => file.id === previewKey);
    return <>
        <ChatSidebar conversationId={String(detail.id)} todos={todos} artifacts={artifacts} contextItems={files}
            expansion={{ expanded, onToggle }} title="会话详情" showWindowControls
            className={narrow ? "absolute inset-y-0 right-0 z-30 max-w-full bg-background shadow-lg" : "max-w-[45%]"}
            onArtifactClick={item => void openPublishedArtifact(item.conversation, item.publication)
                .catch(error => toast.error(`打开 Artifact 失败：${String(error)}`))}
            onContextClick={item => setPreviewKey(item.id)} onLocateSource={onLocate}
            topPanel={detail.members.some(member => plans.get(member.conversation_id)?.error) && detail.members.map(member => {
                const error = plans.get(member.conversation_id)?.error;
                return error && <p key={member.id} role="alert" className="break-words p-3 text-xs text-destructive">
                    {member.name} 的规划读取失败：{error}
                </p>;
            })} />
        <Dialog open={!!selected} onOpenChange={value => { if (!value) setPreviewKey(undefined); }}>
            {selected && <CompactDialogContent className="h-[min(690px,85dvh)] sm:max-w-3xl">
                <CompactDialogHeader title={selected.name} subtitle={selected.messageSource.sender} description="群聊文件预览" />
                <CompactDialogBody>{selected.preview}</CompactDialogBody>
                <CompactDialogFooter><Button size="sm" variant="outline" onClick={() => { setPreviewKey(undefined); onLocate(selected.messageSource.seq); }}><CornerUpLeft />定位到消息</Button></CompactDialogFooter>
            </CompactDialogContent>}
        </Dialog>
    </>;
}
