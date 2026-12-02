import { useState, useCallback } from "react";
import {
    Dialog,
    CompactDialogContent,
    CompactDialogHeader,
    CompactDialogBody,
    DialogTrigger,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import IconButton from "../IconButton";
import { conversationExportService } from "@/services/conversationExportService";
import { usePlatform } from "@/hooks/use-platform";
import { Loader2, FileText, FileImage, File, FileType, Download } from "lucide-react";

interface MessageExportDialogProps {
    messageId?: number;
    messageContent: string;
    messageType: string;
    onOpenChange?: (open: boolean) => void;
    /** 受控打开状态（移动端由操作面板打开时使用） */
    open?: boolean;
    /** 隐藏内置图标触发器（由外部入口控制打开） */
    hideTrigger?: boolean;
}

const MessageExportDialog: React.FC<MessageExportDialogProps> = ({
    messageId,
    messageContent,
    messageType,
    onOpenChange,
    open: controlledOpen,
    hideTrigger = false,
}) => {
    const [uncontrolledOpen, setOpen] = useState(false);
    const open = controlledOpen ?? uncontrolledOpen;
    const platform = usePlatform();
    const [exporting, setExporting] = useState<string | null>(null);

    const handleOpenChange = useCallback(
        (value: boolean) => {
            setOpen(value);
            onOpenChange?.(value);
        },
        [onOpenChange],
    );

    const handleExport = useCallback(
        async (format: "markdown" | "pdf" | "png" | "word") => {
            setExporting(format);
            try {
                let exportSucceeded = false;
                switch (format) {
                    case "markdown":
                        exportSucceeded =
                            await conversationExportService.exportSingleMessageToMarkdown(
                                messageContent,
                                messageType,
                            );
                        break;
                    case "word":
                        exportSucceeded =
                            await conversationExportService.exportSingleMessageToWord(
                                messageContent,
                                messageType,
                            );
                        break;
                    case "pdf":
                        exportSucceeded =
                            await conversationExportService.exportSingleMessageToPDF(
                                messageContent,
                                messageType,
                            );
                        break;
                    case "png":
                        exportSucceeded =
                            await conversationExportService.exportSingleMessageToPNG(
                                messageContent,
                                messageType,
                                { messageId },
                            );
                        break;
                }
                if (exportSucceeded) {
                    handleOpenChange(false);
                }
            } catch (error) {
                console.error("Export failed:", error);
            } finally {
                setExporting(null);
            }
        },
        [messageId, messageContent, messageType, handleOpenChange],
    );

    const isExporting = exporting !== null;

    return (
        <Dialog open={open} onOpenChange={handleOpenChange}>
            {hideTrigger ? null : (
                <DialogTrigger asChild>
                    <IconButton
                        icon={<Download size={16} className="text-icon" />}
                        onClick={() => {}}
                        title="导出消息"
                    />
                </DialogTrigger>
            )}
            <CompactDialogContent className="sm:max-w-sm">
                <CompactDialogHeader
                    icon={<Download className="h-4 w-4" />}
                    title="导出消息"
                    subtitle="选择导出格式"
                    description="选择导出格式"
                    closeDisabled={isExporting}
                />
                <CompactDialogBody>
                    <div className="grid grid-cols-4 gap-2">
                        <Button
                            variant="outline"
                            onClick={() => handleExport("markdown")}
                            disabled={isExporting}
                            className="flex h-auto flex-col items-center gap-1 py-3"
                        >
                            {exporting === "markdown" ? (
                                <Loader2 className="h-4 w-4 animate-spin" />
                            ) : (
                                <FileText className="h-4 w-4" />
                            )}
                            <span className="text-xs">Markdown</span>
                        </Button>

                        <Button
                            variant="outline"
                            onClick={() => handleExport("word")}
                            disabled={isExporting}
                            className="flex h-auto flex-col items-center gap-1 py-3"
                        >
                            {exporting === "word" ? (
                                <Loader2 className="h-4 w-4 animate-spin" />
                            ) : (
                                <FileType className="h-4 w-4" />
                            )}
                            <span className="text-xs">Word</span>
                        </Button>

                        <Button
                            variant="outline"
                            onClick={() => handleExport("pdf")}
                            disabled={isExporting}
                            className="flex h-auto flex-col items-center gap-1 py-3"
                        >
                            {exporting === "pdf" ? (
                                <Loader2 className="h-4 w-4 animate-spin" />
                            ) : (
                                <File className="h-4 w-4" />
                            )}
                            <span className="text-xs">{platform === "android" ? "打印 / PDF" : "PDF"}</span>
                        </Button>

                        <Button
                            variant="outline"
                            onClick={() => handleExport("png")}
                            disabled={isExporting}
                            className="flex h-auto flex-col items-center gap-1 py-3"
                        >
                            {exporting === "png" ? (
                                <Loader2 className="h-4 w-4 animate-spin" />
                            ) : (
                                <FileImage className="h-4 w-4" />
                            )}
                            <span className="text-xs">图片</span>
                        </Button>
                    </div>
                </CompactDialogBody>
            </CompactDialogContent>
        </Dialog>
    );
};

export default MessageExportDialog;
