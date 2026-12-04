import { File, FileArchive } from "lucide-react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { MarkdownLink, iconForFile } from "@/components/conversation/MarkdownLink";
import { OfficeFormatIcon } from "@/components/office/OfficePreviewPane";
import { useIsMobilePlatform } from "@/hooks/use-platform";
import { parseLocalFileLink } from "@/react-markdown/localFileLink";
import { fileErrorMessage } from "@/services/mobileFileService";
import { type OfficeExtension, detectOfficeExtension, isModernOfficeExtension, officeFormatLabel, openOfficePreviewModal } from "@/utils/officeFile";

interface MessageFileAttachmentProps {
    title?: string;
    name?: string;
    attachment_url?: string;
    attachment_id?: number;
    attachment_type?: string;
    conversationId?: number | null;
}

const officeDefaults = new Map<string, OfficeExtension>([["Word", "docx"], ["Excel", "xlsx"], ["PowerPoint", "pptx"]]);
const archiveExtensions = new Set(["7Z", "ZIP", "RAR", "TAR", "GZ", "TGZ", "BZ2", "TBZ2", "XZ", "TXZ", "ZST", "TZST"]);

export function FileAttachmentCard({
    title, name, attachment_url, attachment_id, attachment_type, conversationId,
}: MessageFileAttachmentProps) {
    const mobile = useIsMobilePlatform();
    const path = attachment_url ?? name ?? "";
    const baseName = (name?.replace(/^user-content-/, "") || path).split(/[\\/]/).pop();
    const filename = title || baseName || "文件附件";
    const office = detectOfficeExtension(baseName) ?? detectOfficeExtension(path)
        ?? officeDefaults.get(attachment_type ?? "");
    const href = encodeURIComponent(path);
    const localFile = !mobile && attachment_id ? parseLocalFileLink(href) : null;
    const remote = !mobile && attachment_id && path.startsWith("aipp-remote:/");
    const officeSource = office && (attachment_id || attachment_url)
        ? { attachmentId: attachment_id, localPath: attachment_url } : null;
    const preview = office ? !!officeSource && isModernOfficeExtension(office) : !!localFile && localFile.kind !== "reveal";
    const extension = baseName?.match(/\.([^.]+)$/)?.[1].toUpperCase();
    const format = office ? officeFormatLabel(office) : extension ? `${extension} 文件` : "文件";
    const Icon = archiveExtensions.has(extension ?? "") ? FileArchive : localFile ? iconForFile(localFile) : File;
    const content = <>
        {office ? <OfficeFormatIcon ext={office} /> : <Icon className="size-4 shrink-0 text-muted-foreground" />}
        <span className="min-w-0">
            <span className="block truncate font-medium">{filename}</span>
            <span className="block truncate text-[11px] text-muted-foreground">{format}{preview && " · 打开预览"}</span>
        </span>
    </>;
    const style = "inline-flex min-h-11 min-w-0 max-w-[min(100%,20rem)] items-center gap-2 rounded-lg border border-border bg-card px-3 py-2 text-left text-xs text-card-foreground";
    const interactive = `${style} transition-colors hover:bg-muted/60`;
    if (localFile && !office) {
        return <MarkdownLink appearance="attachment" href={href} conversationId={conversationId ?? undefined}
            title={filename} className={interactive}>{content}</MarkdownLink>;
    }
    if (officeSource || remote) {
        const open = () => {
            if (office && officeSource && preview) {
                openOfficePreviewModal({ title: filename, extension: office, source: officeSource, conversationId });
                return;
            }
            const action = officeSource ? invoke("open_office_file_externally", { source: officeSource })
                : invoke("open_attachment_with_default_app", { id: attachment_id, reveal: true });
            void action.catch(error => toast.error(fileErrorMessage(error)));
        };
        return <button type="button" onClick={open} title={filename} className={interactive}>{content}</button>;
    }
    return <span className={style} title={filename}>{content}</span>;
}

// 正文标签只沿用原有的 Office 打开入口。普通文件的操作依赖附件列表里的登记记录。
export default function MessageFileAttachment({ title, name, attachment_url, attachment_id }: MessageFileAttachmentProps) {
    const office = detectOfficeExtension(name) ?? detectOfficeExtension(attachment_url);
    return <FileAttachmentCard title={title} name={name} attachment_url={attachment_url}
        attachment_id={office ? attachment_id : undefined} />;
}
