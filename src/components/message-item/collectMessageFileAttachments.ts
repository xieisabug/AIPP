import type { Message } from "@/data/Conversation";

/** 文本附件既可能登记在附件列表里，也可能只随正文保存。投影到同一排卡片，保留原消息供复制和回放。 */
export function collectMessageFileAttachments(content: string, attachments: Message["attachment_list"]) {
    if (!content.includes("<fileattachment ")) return { content, attachments };

    const files = [...(attachments ?? [])];
    const registeredNames = new Set(files.map(file => file.attachment_url ?? "附件"));
    const body = content.replace(/(?:\r?\n)?<fileattachment name="([^"]*)">[\s\S]*?<\/fileattachment>/g, (_, name: string) => {
        if (!registeredNames.has(name)) files.push({ attachment_type: "Text", attachment_url: name });
        return "";
    });
    return { content: body, attachments: files };
}
