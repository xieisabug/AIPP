import { ExportFormatPicker, type ExportFormat } from "@/components/conversation/ExportFormatPicker";
import { useState, useCallback } from "react";
import {
    Dialog,
    CompactDialogContent,
    CompactDialogHeader,
    CompactDialogBody,
    DialogTrigger,
} from "@/components/ui/dialog";
import IconButton from "../IconButton";
import { conversationExportService } from "@/services/conversationExportService";
import { usePlatform } from "@/hooks/use-platform";
import { Download } from "lucide-react";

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
    const [exporting, setExporting] = useState<ExportFormat | null>(null);

    const handleOpenChange = useCallback(
        (value: boolean) => {
            setOpen(value);
            onOpenChange?.(value);
        },
        [onOpenChange],
    );

    const handleExport = useCallback(
        async (format: ExportFormat) => {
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
                    <ExportFormatPicker android={platform === "android"} exporting={exporting} onExport={handleExport} />
                </CompactDialogBody>
            </CompactDialogContent>
        </Dialog>
    );
};

export default MessageExportDialog;
