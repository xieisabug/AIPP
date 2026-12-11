import React, { useCallback } from "react";
import { Input } from "@/components/ui/input";
import { Button } from "@/components/ui/button";
import { FolderOpen } from "lucide-react";
import { open } from '@tauri-apps/plugin-dialog';
import { toast } from "sonner";
import { selectWorkspaceDirectories } from "@/utils/workspaceDirectories";
import { getErrorMessage } from "@/utils/error";

interface FolderPickerProps {
    value: string;
    onChange: (value: string) => void;
    placeholder?: string;
    disabled?: boolean;
    readOnly?: boolean;
    onSelectMultiple?: (paths: string[]) => void;
    className?: string;
}

export const FolderPicker: React.FC<FolderPickerProps> = ({
    value,
    onChange,
    placeholder = "选择工作目录",
    disabled = false,
    readOnly = false,
    onSelectMultiple,
    className = "",
}) => {
    const handleSelectFolder = useCallback(async () => {
        try {
            if (onSelectMultiple) {
                const paths = await selectWorkspaceDirectories();
                if (paths.length) onSelectMultiple(paths);
                return;
            }
            const selected = await open({
                directory: true,
                multiple: false,
            });

            if (selected && typeof selected === 'string') {
                onChange(selected);
            }
        } catch (error) {
            toast.error("选择文件夹失败", { description: getErrorMessage(error) });
        }
    }, [onChange, onSelectMultiple]);

    return (
        <div className={`flex items-center gap-2 ${className}`}>
            <Input
                type="text"
                value={value}
                onChange={(e) => onChange(e.target.value)}
                placeholder={placeholder}
                disabled={disabled}
                readOnly={readOnly}
                aria-label={placeholder}
                className="min-w-0 flex-1"
            />
            <Button
                iconLabel="选择文件夹"
                type="button"
                variant="outline"
                size="icon"
                onClick={handleSelectFolder}
                disabled={disabled}
                className="shrink-0"
            >
                <FolderOpen className="h-4 w-4" />
            </Button>
        </div>
    );
};
