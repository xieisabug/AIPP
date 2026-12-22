import { lazy, Suspense, useState, type ComponentProps } from "react";
import type { ExtraProps } from "react-markdown";
import { invoke } from "@tauri-apps/api/core";
import { openPath, openUrl } from "@tauri-apps/plugin-opener";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import {
    Braces,
    CodeXml,
    File,
    FileSpreadsheet,
    FileText,
    Film,
    FolderGit2,
    Globe,
    Hash,
    Image,
    Mail,
    Music2,
    Presentation,
    Workflow,
} from "lucide-react";
import { toast } from "sonner";
import { ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuTrigger } from "@/components/ui/context-menu";
import { parseLocalFileLink, type LocalFileLink } from "@/react-markdown/localFileLink";
import { openOfficePreviewModal } from "@/utils/officeFile";
import { CompactDialogHeader, Dialog, DialogContent, DialogTrigger } from "@/components/ui/dialog";

const ChatTextFilePreview = lazy(() => import("./ChatTextFilePreview"));
const ChatBinaryFilePreview = lazy(() => import("../file-preview/ChatBinaryFilePreview"));

export function iconForFile(file: LocalFileLink) {
    switch (file.kind) {
        case "office":
            return file.extension === "xlsx" ? FileSpreadsheet : file.extension === "pptx" ? Presentation : FileText;
        case "table":
            return FileSpreadsheet;
        case "image":
            return Image;
        case "pdf":
            return FileText;
        case "audio":
            return Music2;
        case "video":
            return Film;
        case "artifact":
            return file.language === "svg" ? Image : file.language === "html" ? Globe : Workflow;
        case "text":
            return ["markdown", "text"].includes(file.language)
                ? FileText
                : ["json", "yaml", "toml", "ini"].includes(file.language)
                ? Braces
                : CodeXml;
        case "reveal":
            return File;
    }
}

function iconForLink(href: string) {
    if (href.startsWith("#")) return Hash;
    let url: URL;
    try {
        url = new URL(href, "https://relative.invalid");
    } catch {
        return Globe;
    }
    if (url.protocol === "mailto:") return Mail;
    const path = url.pathname.toLowerCase();
    if (/\/-\/(?:pipelines|jobs)(?:\/|$)|\/actions\/runs\//.test(path)) return Workflow;
    if (/\.(?:jsonc?|toml|ya?ml)$/.test(path)) return Braces;
    if (/\.(?:rs|[cm]?[jt]sx?|py|go|java|cs|cpp|c|h|html|css|sh|ps1)$/.test(path)) return CodeXml;
    if (/\.(?:md|txt|pdf|docx?)$/.test(path)) return FileText;
    if (/\.(?:xlsx?|csv|tsv)$/.test(path)) return FileSpreadsheet;
    if (/\.(?:pptx?)$/.test(path)) return Presentation;
    if (/\.(?:png|jpe?g|gif|webp|svg)$/.test(path)) return Image;
    if (/(^|\.)(github\.com|gitlab\.com)$/.test(url.hostname) || path.includes("/-/")) return FolderGit2;
    return Globe;
}

type MarkdownLinkProps = ComponentProps<"a"> & ExtraProps & { conversationId?: number; enableLocalFileLinks?: boolean; appearance?: "inline" | "attachment" };

export function MarkdownLink({
    node: _node,
    href,
    children,
    className,
    conversationId,
    enableLocalFileLinks = true,
    appearance = "inline",
    ...props
}: MarkdownLinkProps) {
    const localFile = enableLocalFileLinks ? parseLocalFileLink(href) : null;
    const [previewOpen, setPreviewOpen] = useState(false);
    const Icon = localFile ? iconForFile(localFile) : href ? iconForLink(href) : null;
    const handleFileAction = async (action: "open" | "open_externally" | "reveal" | "copy_path") => {
        if (!localFile) return;
        const args = { path: localFile.path, conversationId };
        try {
            if (action === "copy_path") {
                await writeText(await invoke<string>("resolve_chat_file_path", args));
                toast.success("已复制文件地址");
            } else if (localFile.kind === "office") {
                const relayToken = await invoke<string | null>("handle_office_file_link", {
                    ...args, action: action === "open" ? "preview" : action,
                });
                if (action === "open") {
                    if (!relayToken) throw new Error("未取得文件预览凭据");
                    openOfficePreviewModal({
                        title: localFile.title,
                        extension: localFile.extension,
                        source: { relayToken },
                        conversationId,
                    });
                }
            } else if (action === "open_externally") {
                await openPath(await invoke<string>("resolve_chat_file_path", args));
            } else if (action === "reveal" || localFile.kind === "reveal") {
                await invoke("reveal_chat_file", args);
            } else {
                setPreviewOpen(true);
            }
        } catch (error) {
            toast.error(String(error));
        }
    };
    const link = (
        <a
            {...props}
            href={href}
            className={appearance === "attachment" ? className : `aipp-markdown-link ${className ?? ""}`}
            onClick={(event) => {
                event.preventDefault();
                if (localFile) {
                    const external = localFile.kind === "office" && (event.ctrlKey || event.metaKey);
                    void handleFileAction(external ? "open_externally" : "open");
                } else if (href) {
                    void openUrl(href).catch(console.error);
                }
            }}
        >
            {appearance === "inline" && Icon && <Icon aria-hidden="true" className="me-[0.25em] inline-block size-[0.9em] align-[-0.1em]" />}
            {children}
        </a>
    );
    if (!localFile) return link;
    const hasPreviewDialog = localFile.kind !== "office" && localFile.kind !== "reveal";
    const fileMenu = (
        <ContextMenu>
            <ContextMenuTrigger asChild>
                {hasPreviewDialog ? <DialogTrigger asChild>{link}</DialogTrigger> : link}
            </ContextMenuTrigger>
            <ContextMenuContent>
                <ContextMenuItem onSelect={() => void handleFileAction("open")}>打开</ContextMenuItem>
                <ContextMenuItem onSelect={() => void handleFileAction("open_externally")}>使用外部程序打开</ContextMenuItem>
                <ContextMenuItem onSelect={() => void handleFileAction("reveal")}>打开所在文件夹</ContextMenuItem>
                <ContextMenuItem onSelect={() => void handleFileAction("copy_path")}>复制文件地址</ContextMenuItem>
            </ContextMenuContent>
        </ContextMenu>
    );
    if (hasPreviewDialog) {
        return (
            <Dialog open={previewOpen} onOpenChange={setPreviewOpen}>
                {fileMenu}
                {previewOpen && (
                    <DialogContent
                        aria-describedby={undefined}
                        showCloseButton={false}
                        className="flex h-[90dvh] w-[94vw] max-w-none flex-col gap-0 overflow-hidden p-0 sm:max-w-5xl"
                    >
                        <CompactDialogHeader
                            title={localFile.title}
                            icon={Icon && <Icon className="size-4 text-muted-foreground" />}
                        />
                        <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-auto">
                            <Suspense fallback={<p>正在读取文件…</p>}>
                                {localFile.kind === "text" || localFile.kind === "artifact" ? (
                                    <ChatTextFilePreview
                                        path={localFile.path}
                                        language={localFile.language}
                                        conversationId={conversationId}
                                    />
                                ) : (
                                    <ChatBinaryFilePreview file={localFile} conversationId={conversationId} />
                                )}
                            </Suspense>
                        </div>
                    </DialogContent>
                )}
            </Dialog>
        );
    }
    return fileMenu;
}
