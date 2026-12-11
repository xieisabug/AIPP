import { useState, type ReactNode } from "react";
import { Plus, Trash2, X } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { FolderPicker } from "./FolderPicker";
import { getErrorMessage } from "@/utils/error";
import { newWorkspaceDirectories, workspaceAddMessage } from "@/utils/workspaceDirectories";

export interface WorkspaceAddFailure {
    path: string;
    error: string;
}

interface WorkspaceDirectoryEditorProps {
    existingPaths: string[];
    onAdd: (paths: string[]) => Promise<WorkspaceAddFailure[]> | void;
    placeholder?: string;
    disabled?: boolean;
    children: ReactNode;
}

export function WorkspaceDirectoryEditor({ existingPaths, onAdd, children, disabled, placeholder = "选择或输入工作区目录" }: WorkspaceDirectoryEditorProps) {
    const [pending, setPending] = useState<string[]>([]);
    const [busy, setBusy] = useState(false);
    const [errors, setErrors] = useState<WorkspaceAddFailure[]>([]);
    const multiple = pending.length > 1;
    const changeSelection = (paths: string[]) => {
        setErrors([]);
        setPending(paths);
    };
    const add = async () => {
        if (disabled || busy) return;
        const { paths, skipped } = newWorkspaceDirectories(pending, existingPaths);
        if (!paths.length) {
            if (skipped) toast.info(workspaceAddMessage(0, skipped));
            changeSelection([]);
            return;
        }
        setBusy(true);
        setErrors([]);
        try {
            const failures = await onAdd(paths) ?? [];
            setErrors(failures);
            setPending(failures.map(item => item.path));
            const added = paths.length - failures.length;
            if (added) toast.success(workspaceAddMessage(added, skipped));
        } catch (error) {
            setErrors([{ path: "", error: getErrorMessage(error) }]);
        } finally {
            setBusy(false);
        }
    };
    return (
        <div className="space-y-3">
            <div className="flex items-center gap-2">
                <FolderPicker
                    className="min-w-0 flex-1"
                    placeholder={placeholder}
                    value={multiple ? `已选择 ${pending.length} 个文件夹` : pending[0] ?? ""}
                    readOnly={multiple}
                    disabled={disabled || busy}
                    onChange={path => changeSelection([path])}
                    onSelectMultiple={changeSelection}
                />
                <Button type="button" size="sm" disabled={disabled || busy || !pending.some(path => path.trim())} onClick={add}>
                    <Plus className="h-4 w-4" />
                    {busy ? "正在添加…" : multiple ? `添加 ${pending.length} 个` : "添加"}
                </Button>
            </div>
            {multiple && (
                <ul aria-label="待添加目录" className="max-h-36 overflow-y-auto">
                    {pending.map((path, index) => (
                        <li key={index} className="flex items-center gap-2 px-2 text-xs">
                            <span className="min-w-0 flex-1 break-all font-mono">{path}</span>
                            <Button type="button" size="icon" variant="ghost" className="h-7 w-7 shrink-0"
                                iconLabel={`取消选择 ${path}`} disabled={busy}
                                onClick={() => changeSelection(pending.filter((_, i) => i !== index))}>
                                <X className="h-3.5 w-3.5" />
                            </Button>
                        </li>
                    ))}
                </ul>
            )}
            {errors.length > 0 && <div role="alert" className="space-y-1 break-all text-xs text-destructive">
                {errors.map(({ path, error }) => <p key={path}>{path && `${path} · `}{error}</p>)}
            </div>}
            <div className="max-h-72 space-y-1.5 overflow-y-auto">{children}</div>
        </div>
    );
}

export function WorkspaceDirectoryRow({ path, label, primary, onRemove, action, children }: {
    path: string;
    label?: string;
    primary?: boolean;
    onRemove: () => void;
    action?: ReactNode;
    children?: ReactNode;
}) {
    return (
        <div className="rounded-lg border border-border bg-muted/40 px-3 py-2">
            <div className="flex items-center justify-between gap-2">
                <div className="min-w-0 flex-1 space-y-0.5">
                    {label && <span className={`rounded px-1.5 py-0.5 text-[10px] ${primary ? "bg-primary/10 text-primary" : "bg-muted text-muted-foreground"}`}>{label}</span>}
                    <div className="break-all font-mono text-xs">{path}</div>
                </div>
                {action}
                <Button type="button" iconLabel={`移除 ${path}`} size="icon" variant="ghost"
                    className="h-7 w-7 shrink-0 text-muted-foreground hover:text-destructive" onClick={onRemove}>
                    <Trash2 className="h-3.5 w-3.5" />
                </Button>
            </div>
            {children}
        </div>
    );
}
