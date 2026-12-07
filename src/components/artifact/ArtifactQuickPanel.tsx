import { useCallback, useMemo, useRef, useState, type ReactElement } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AppWindow, PackageOpen, Search } from "lucide-react";
import { toast } from "sonner";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { filterAndSortCollections } from "@/windows/artifactCollectionFilters";
import { ArtifactIconTile, artifactTypeLabel, type ArtifactCollectionRecord } from "./artifactCollection";

/** 收藏数超过此值时显示搜索框。 */
const SEARCH_THRESHOLD = 6;

interface ArtifactQuickPanelProps {
    /** 触发按钮（会作为 PopoverTrigger 的 asChild 子元素）。 */
    children: ReactElement;
    side?: "top" | "bottom" | "right";
    align?: "start" | "center" | "end";
}

/**
 * Artifact 快捷浮层：聊天窗口与管家窗口共用。
 * 列出已保存的 Artifact，点击直接打开；「管理」才打开独立的 Artifact 管理窗口。
 */
export default function ArtifactQuickPanel({ children, side = "bottom", align = "start" }: ArtifactQuickPanelProps) {
    const [open, setOpen] = useState(false);
    const [items, setItems] = useState<ArtifactCollectionRecord[] | null>(null);
    const [error, setError] = useState<string | null>(null);
    const [query, setQuery] = useState("");
    const requestRef = useRef(0);

    // 每次打开都重新读取：收藏可能在别的窗口里新增、改名或删除
    const load = useCallback(async () => {
        const request = ++requestRef.current;
        try {
            const result = await invoke<ArtifactCollectionRecord[]>("get_artifacts_collection", { artifactType: null });
            if (request !== requestRef.current) return;
            setItems(result);
            setError(null);
        } catch (reason) {
            if (request !== requestRef.current) return;
            setError(`读取 Artifact 合集失败：${String(reason)}`);
        }
    }, []);

    const handleOpenChange = (next: boolean) => {
        setOpen(next);
        if (next) {
            setQuery("");
            void load();
            // 用户在浮层里挑选时，后台把 Artifact 窗口和管理窗口先建好（隐藏），点开即显示
            invoke("prewarm_artifact_windows").catch((reason) => console.warn("预热 Artifact 窗口失败:", reason));
        }
    };

    const visible = useMemo(
        () => filterAndSortCollections(items ?? [], { query, type: null, tag: null, sort: "recent" }),
        [items, query],
    );

    const openArtifact = (artifact: ArtifactCollectionRecord) => {
        setOpen(false);
        invoke("open_artifact_window", { artifactId: artifact.id }).catch((reason) =>
            toast.error(`打开「${artifact.name}」失败：${String(reason)}`),
        );
    };

    const openManager = () => {
        setOpen(false);
        invoke("open_artifact_collections_window").catch((reason) =>
            toast.error(`打开 Artifact 管理窗口失败：${String(reason)}`),
        );
    };

    const total = items?.length ?? 0;
    const showSearch = total > SEARCH_THRESHOLD;

    return (
        <Popover open={open} onOpenChange={handleOpenChange}>
            <PopoverTrigger asChild>{children}</PopoverTrigger>
            <PopoverContent
                side={side}
                align={align}
                sideOffset={6}
                className="flex w-80 flex-col overflow-hidden p-0"
                aria-label="Artifact"
                data-aipp-slot="artifact-quick-panel"
            >
                <div
                    className="flex h-11 shrink-0 items-center gap-2 border-b border-border pl-3.5 pr-1.5"
                    data-aipp-slot="artifact-quick-panel-header"
                >
                    <span className="text-sm font-medium">Artifact</span>
                    {total > 0 && <span className="text-xs tabular-nums text-muted-foreground">{total}</span>}
                    <Button
                        variant="ghost"
                        size="sm"
                        className="ml-auto h-8 gap-1.5 px-2.5 text-xs"
                        title="打开 Artifact 管理窗口"
                        onClick={openManager}
                        data-aipp-slot="artifact-quick-panel-manage"
                    >
                        <AppWindow className="size-3.5" />
                        管理
                    </Button>
                </div>

                {showSearch && (
                    <div className="relative shrink-0 border-b border-border p-2" data-aipp-slot="artifact-quick-panel-search">
                        <Search className="pointer-events-none absolute left-4.5 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" />
                        <Input
                            type="search"
                            autoFocus
                            aria-label="搜索 Artifact"
                            placeholder="搜索名称、描述或标签"
                            value={query}
                            onChange={(event) => setQuery(event.target.value)}
                            onKeyDown={(event) => {
                                if (event.key === "Enter" && visible[0]) {
                                    event.preventDefault();
                                    openArtifact(visible[0]);
                                }
                            }}
                            className="h-8 pl-8 text-sm"
                        />
                    </div>
                )}

                <div className="max-h-80 min-h-0 overflow-y-auto p-1.5 thin-scrollbar" data-aipp-slot="artifact-quick-panel-list">
                    {error ? (
                        <p role="alert" className="break-words px-2 py-4 text-xs text-destructive">
                            {error}
                        </p>
                    ) : items === null ? (
                        <div className="space-y-1" aria-busy="true">
                            {[0, 1, 2].map((index) => (
                                <div key={index} className="h-9 animate-pulse rounded-md bg-muted/60" />
                            ))}
                        </div>
                    ) : total === 0 ? (
                        <div className="flex flex-col items-center gap-1.5 px-4 py-6 text-center">
                            <PackageOpen className="size-6 text-muted-foreground" />
                            <p className="text-sm">还没有保存的 Artifact</p>
                            <p className="text-xs leading-5 text-muted-foreground">
                                在对话里预览 Artifact 时可以保存到合集，之后就能从这里直接打开。
                            </p>
                        </div>
                    ) : visible.length === 0 ? (
                        <p className="px-2 py-4 text-center text-xs text-muted-foreground">没有匹配的 Artifact</p>
                    ) : (
                        visible.map((artifact) => (
                            <button
                                key={artifact.id}
                                type="button"
                                title={artifact.description || artifact.name}
                                onClick={() => openArtifact(artifact)}
                                className="flex h-9 w-full items-center gap-2.5 rounded-md px-2 text-left text-sm transition-colors hover:bg-muted focus-visible:bg-muted focus-visible:outline-none"
                                data-aipp-slot="artifact-quick-panel-item"
                            >
                                <ArtifactIconTile icon={artifact.icon} className="size-6 rounded-md text-sm" />
                                <span className="min-w-0 flex-1 truncate">{artifact.name}</span>
                                <span className="shrink-0 text-[11px] text-muted-foreground">
                                    {artifactTypeLabel(artifact.artifact_type)}
                                </span>
                            </button>
                        ))
                    )}
                </div>
            </PopoverContent>
        </Popover>
    );
}
