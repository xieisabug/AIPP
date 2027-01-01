import React, { useCallback } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { ExternalLink } from 'lucide-react';
import { toast } from 'sonner';
import { useIsMobilePlatform } from '@/hooks/use-platform';
import { fileErrorMessage, outputMobileFile } from '@/services/mobileFileService';
import { isOfficeFileName } from "@/utils/officeFile";
import { FileAttachmentCard } from "@/components/MessageFileAttachment";

const MOBILE_IMAGE_EXTENSIONS: Record<string, string> = {
    'image/png': 'png',
    'image/jpeg': 'jpg',
    'image/gif': 'gif',
    'image/webp': 'webp',
};

interface Attachment {
    id?: number;
    attachment_url?: string;
    attachment_content?: string;
    attachment_type: string;
}

interface ImageAttachmentsProps {
    attachments?: Attachment[];
    conversationId?: number | null;
    messageId?: number;
    messageContent?: string;
}

const ImageAttachments: React.FC<ImageAttachmentsProps> = ({
    attachments,
    conversationId,
    messageId,
    messageContent,
}) => {
    const isMobilePlatform = useIsMobilePlatform();

    const handleOpenImage = useCallback(
        async (attachment: Attachment) => {
            const imageData = attachment.attachment_content || attachment.attachment_url;
            if (!imageData) {
                return;
            }

            try {
                if (isMobilePlatform) {
                    // 移动端 open_image（open::that）不可用：读出图片字节，走 FileProvider 交给系统应用打开
                    const response = await fetch(imageData);
                    if (!response.ok) {
                        throw new Error(`读取图片失败：HTTP ${response.status}`);
                    }
                    const blob = await response.blob();
                    const ext = MOBILE_IMAGE_EXTENSIONS[blob.type];
                    if (!ext) {
                        throw new Error(`不支持打开图片格式：${blob.type || '未知'}`);
                    }
                    await outputMobileFile('open', new Uint8Array(await blob.arrayBuffer()), `image.${ext}`);
                    return;
                }
                await invoke('open_image', {
                    imageData,
                    conversationId:
                        conversationId !== undefined && conversationId !== null
                            ? String(conversationId)
                            : undefined,
                    messageId: String(attachment.id ?? messageId ?? ''),
                });
            } catch (error) {
                console.error('Open image failed', error);
                toast.error(`图片打开失败：${fileErrorMessage(error)}`);
            }
        },
        [conversationId, messageId, isMobilePlatform]
    );

    if (!attachments?.length) {
        return null;
    }

    const imageAttachments = attachments.filter(
        (attachment) =>
            attachment.attachment_type === 'Image' &&
            Boolean(attachment.attachment_content || attachment.attachment_url)
    );

    const fileAttachments = attachments.filter(attachment => {
        const type = attachment.attachment_type;
        if (type === 'Image' || type === 'Skill') return false;
        if (type === 'Text' && messageContent?.includes(`<fileattachment name="${attachment.attachment_url ?? '附件'}">`)) return false;
        return type === 'Text' || type === 'File' || type === 'PDF' || type === 'Word'
            || type === 'Excel' || type === 'PowerPoint' || isOfficeFileName(attachment.attachment_url);
    });
    if (!imageAttachments.length && !fileAttachments.length) return null;

    const useGridLayout = imageAttachments.length > 1;
    // 移动端气泡可能窄于 300px，避免撑破气泡
    const widthClass = isMobilePlatform ? 'w-full max-w-[300px]' : 'w-[300px] max-w-full';
    // 桌面多图按气泡可用宽度自动流式换行；卡片宽高显式固定且图片绝对定位脱离文档流，
    // 避免 macOS 14 WebKit 下按原图尺寸或 button aspect-ratio 算高导致错位。
    // 移动端保留 2 列自适应网格与原图参与气泡宽度计算。
    const desktopMultiImage = useGridLayout && !isMobilePlatform;
    const imageListClassName = desktopMultiImage
        ? 'mt-3 flex min-w-0 flex-wrap gap-2'
        : useGridLayout
            ? `mt-3 grid ${widthClass} grid-cols-2 gap-2`
            : `mt-3 flex ${widthClass} flex-col gap-2`;
    const generatingTileClassName = desktopMultiImage
        ? 'relative h-[146px] w-[146px] max-w-full shrink-0 overflow-hidden rounded-xl border border-border bg-muted/40'
        : 'relative aspect-square w-full overflow-hidden rounded-xl border border-border bg-muted/40';
    const imageButtonClassName = desktopMultiImage
        ? 'group relative block h-[146px] w-[146px] max-w-full shrink-0 overflow-hidden rounded-xl border border-border bg-muted/20 text-left transition-colors hover:bg-muted/30'
        : useGridLayout
            ? 'group relative aspect-square w-full overflow-hidden rounded-xl border border-border bg-muted/20 text-left transition-colors hover:bg-muted/30'
            : 'group relative aspect-[4/3] w-full overflow-hidden rounded-xl border border-border bg-muted/20 text-left transition-colors hover:bg-muted/30';

    return (
        <div>
            {imageAttachments.length > 0 && (
                <div className={imageListClassName}>
                    {imageAttachments.map((attachment, index) => {
                        const imageSrc = attachment.attachment_content || attachment.attachment_url;
                        if (!imageSrc) {
                            return null;
                        }
                        const isGenerating = attachment.attachment_url?.startsWith('aipp://image-generation/pending/');

                        if (isGenerating) {
                            return (
                                <div
                                    key={attachment.id ?? `image-generating-${index}`}
                                    className={generatingTileClassName}
                                    role="status"
                                    aria-label="正在生成图片"
                                >
                                    <div className="flex h-full items-center justify-center text-sm text-muted-foreground">正在生成中…</div>
                                </div>
                            );
                        }

                        return (
                            <button
                                key={attachment.id ?? attachment.attachment_url ?? `image-${index}`}
                                type="button"
                                className={imageButtonClassName}
                                onClick={() => void handleOpenImage(attachment)}
                                title="点击使用系统默认程序打开图片"
                                aria-label="点击使用系统默认程序打开图片"
                            >
                                <img
                                    className={`block h-full w-full object-contain ${desktopMultiImage ? 'absolute inset-0' : ''}`}
                                    src={imageSrc}
                                    alt={attachment.attachment_url || 'Message attachment'}
                                    decoding="async"
                                />
                                <div className={`pointer-events-none absolute inset-x-0 bottom-0 flex items-center justify-between bg-gradient-to-t from-black/70 via-black/30 to-transparent px-3 py-2 text-white transition-opacity ${isMobilePlatform ? 'opacity-100' : 'opacity-0 group-hover:opacity-100'}`}>
                                    <span className="truncate text-xs">
                                        {attachment.attachment_url || '打开图片'}
                                    </span>
                                    <ExternalLink className="h-3.5 w-3.5 flex-shrink-0" />
                                </div>
                            </button>
                        );
                    })}
                </div>
            )}
            {fileAttachments.length > 0 && (
                <div className={`${imageAttachments.length > 0 ? 'mt-4' : 'mt-2'} flex min-w-0 flex-wrap items-stretch gap-2`}>
                    {fileAttachments.map((file, index) => (
                        <FileAttachmentCard key={file.id ?? index}
                            attachment_id={file.id} attachment_url={file.attachment_url}
                            attachment_type={file.attachment_type} conversationId={conversationId} />
                    ))}
                </div>
            )}
        </div>
    );
};

export default ImageAttachments;
