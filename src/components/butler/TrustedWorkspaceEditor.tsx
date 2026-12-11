import { Input } from "@/components/ui/input";
import { WorkspaceDirectoryEditor, WorkspaceDirectoryRow } from "@/components/config/WorkspaceDirectoryEditor";
import type { TrustedWorkspace } from "./butlerWorkspaceConfig";

export function TrustedWorkspaceEditor({ mainPath, workspaces, onChange }: {
    mainPath: string;
    workspaces: TrustedWorkspace[];
    onChange: (rows: TrustedWorkspace[]) => void;
}) {
    return (
        <WorkspaceDirectoryEditor existingPaths={[mainPath, ...workspaces.map(row => row.path)]}
            placeholder="选择或输入额外可信目录路径"
            onAdd={paths => onChange([...workspaces, ...paths.map(path => ({ path, description: "" }))])}>
            {workspaces.length === 0 && <p className="py-2 text-xs text-muted-foreground">暂无额外可信工作区</p>}
            {workspaces.map(row => <WorkspaceDirectoryRow key={row.path} path={row.path}
                onRemove={() => onChange(workspaces.filter(item => item.path !== row.path))}>
                <Input className="mt-1 h-8 text-xs" aria-label={`${row.path} 的描述`} placeholder="添加描述…"
                    value={row.description}
                    onChange={event => onChange(workspaces.map(item =>
                        item.path === row.path ? { ...item, description: event.target.value } : item))} />
            </WorkspaceDirectoryRow>)}
        </WorkspaceDirectoryEditor>
    );
}
