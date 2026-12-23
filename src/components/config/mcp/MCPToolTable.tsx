import { useState } from "react";
import { ChevronRight, Search } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import type { MCPServerTool } from "@/data/MCP";
import { cn } from "@/utils/utils";
import MCPToolParameters from "../MCPToolParameters";

export interface ToolDialogOptions {
    busy: boolean;
    onSetAll?: (enabled: boolean) => Promise<void>;
}

interface Props extends ToolDialogOptions {
    tools: MCPServerTool[];
    officeServerId?: number;
    onUpdate: (id: number, enabled: boolean, autoRun: boolean) => Promise<void>;
    truncateText: (text: string, maxLines?: number) => string;
}

const filters = [["all", "全部"], ["enabled", "已启用"], ["disabled", "已停用"]] as const;
const columns = "grid grid-cols-[minmax(0,1fr)_4rem_5rem] items-center gap-1 px-3";

function ToolParameters({ parameters, truncateText }: Pick<MCPServerTool, "parameters"> & Pick<Props, "truncateText">) {
    if (!parameters) return null;
    try {
        const schema = JSON.parse(parameters);
        if (!schema?.properties || !Object.keys(schema.properties).length) return null;
        return <MCPToolParameters isExpanded parameters={schema} truncateText={truncateText} />;
    } catch {
        return <p className="px-4 pb-3 text-xs text-muted-foreground">无法解析参数说明</p>;
    }
}

export default function MCPToolTable({ tools, officeServerId, busy, onSetAll, onUpdate, truncateText }: Props) {
    const [search, setSearch] = useState("");
    const [filter, setFilter] = useState<typeof filters[number][0]>("all");
    const [expanded, setExpanded] = useState<number>();
    const [saving, setSaving] = useState(false);
    const query = search.trim().toLowerCase();
    const filtered = filter !== "all" || !!query;
    const matches = tools.filter(tool => {
        if (filter !== "all" && tool.is_enabled !== (filter === "enabled")) return false;
        return !query || tool.tool_name.toLowerCase().includes(query) || tool.tool_description?.toLowerCase().includes(query);
    });
    const enabled = tools.filter(tool => tool.is_enabled).length;
    const change = async (id: number, enabled: boolean, autoRun: boolean) => {
        setSaving(true);
        try {
            await onUpdate(id, enabled, autoRun);
        } finally {
            setSaving(false);
        }
    };

    return <>
        <div className="flex shrink-0 flex-wrap items-center gap-2 pb-3">
            <div className="relative min-w-36 flex-1">
                <Search className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
                <Input type="search" aria-label="搜索工具" placeholder="搜索工具名称或说明" value={search}
                    onChange={event => setSearch(event.target.value)} className="pl-9" />
            </div>
            <div role="group" aria-label="工具状态" className="flex rounded-lg border p-0.5">
                {filters.map(([value, label]) => <button type="button" key={value} aria-pressed={filter === value}
                    className={cn("rounded-md px-3 py-1.5 text-xs", filter === value ? "bg-muted font-medium" : "text-muted-foreground hover:text-foreground")}
                    onClick={() => setFilter(value)}>{label}</button>)}
            </div>
        </div>
        <div key={filter + ":" + query} className="min-h-0 flex-1 overflow-y-auto overscroll-contain rounded-lg border [scrollbar-gutter:stable]" data-aipp-slot="tool-list">
            <div className={cn(columns, "sticky top-0 z-10 border-b bg-muted py-2 text-center text-xs text-muted-foreground")}>
                <span className="pl-6 text-left">工具名称{filtered && ` · ${matches.length}`}</span>
                <span>启用</span><span>自动运行</span>
            </div>
            <ul className="divide-y">
                {matches.map(tool => {
                    const open = expanded === tool.id;
                    const canExpand = !!tool.tool_description || !!(tool.parameters && !["{}", "null"].includes(tool.parameters));
                    return <li key={tool.id} className="hover:bg-muted/30">
                        <div className={cn(columns, "py-3")}>
                            <button type="button" className="flex min-w-0 items-start gap-2 text-left disabled:cursor-default" disabled={!canExpand}
                                aria-label={tool.tool_name} aria-expanded={canExpand ? open : undefined}
                                onClick={() => setExpanded(open ? undefined : tool.id)}>
                                <ChevronRight className={cn("mt-0.5 size-4 shrink-0 text-muted-foreground transition-transform", open && "rotate-90", !canExpand && "invisible")} />
                                <span className="min-w-0 space-y-1">
                                    <span className={cn("block text-sm font-medium", open ? "break-all" : "truncate")}>{tool.tool_name}</span>
                                    {tool.tool_description && <span className={cn("block text-xs leading-5 text-muted-foreground", open ? "whitespace-pre-wrap break-words" : "truncate")}>{tool.tool_description}</span>}
                                </span>
                            </button>
                            <Switch className="justify-self-center" aria-label={`启用 ${tool.tool_name}`} checked={tool.is_enabled}
                                disabled={busy || saving} onCheckedChange={checked => void change(tool.id, checked, tool.is_auto_run)} />
                            {officeServerId !== undefined && tool.server_id === officeServerId
                                ? <span className="text-center text-muted-foreground">—</span>
                                : <Switch className="justify-self-center" aria-label={`自动运行 ${tool.tool_name}`} checked={tool.is_auto_run}
                                    disabled={busy || saving} onCheckedChange={checked => void change(tool.id, tool.is_enabled, checked)} />}
                        </div>
                        {open && <ToolParameters parameters={tool.parameters} truncateText={truncateText} />}
                    </li>;
                })}
            </ul>
            {!matches.length && <div className="py-8 text-center text-sm text-muted-foreground">
                <p>没有符合条件的工具</p>
                <Button variant="link" size="sm" onClick={() => { setFilter("all"); setSearch(""); }}>清除筛选</Button>
            </div>}
        </div>
        <div className="flex min-h-11 shrink-0 flex-wrap items-center gap-2 pt-3">
            <span role="status" className="mr-auto text-xs text-muted-foreground">已启用 {enabled} / {tools.length} 个工具</span>
            {onSetAll && !filtered && [true, false].map(value => <Button key={String(value)} size="sm" variant="outline"
                disabled={busy || saving || enabled === (value ? tools.length : 0)} onClick={() => void onSetAll(value)}>
                {value ? "全部开启" : "全部关闭"}
            </Button>)}
        </div>
    </>;
}
