import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import {
    Dialog,
    CompactDialogContent,
    CompactDialogHeader,
    CompactDialogBody,
    CompactDialogFooter,
} from "@/components/ui/dialog";
import {
    ContextMenu,
    ContextMenuTrigger,
    ContextMenuContent,
    ContextMenuItem,
    ContextMenuSeparator,
} from "@/components/ui/context-menu";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { useToast } from "@/hooks/use-toast";
import { useTheme } from "@/hooks/useTheme";
import { formatIconDisplay } from "@/utils/emojiUtils";
import { cn } from "@/utils/utils";
import {
    Bot,
    ChevronRight,
    Database,
    Folder,
    LayoutGrid,
    List,
    MessageSquarePlus,
    MessageSquareShare,
    PackageOpen,
    Pencil,
    RefreshCw,
    Search,
    Trash2,
} from "lucide-react";
import { WindowTopBar, dragRegionProps, useFramelessTitleBar, useWindowTitleBarLayout } from "@/components/window/WindowTitleBar";
import { CatalogTag } from "@/components/config/catalog/CatalogCard";
import FilterChips from "@/components/config/catalog/FilterChips";
import { ChoiceSegmented, type SegmentOption } from "@/components/choices/ChoiceControls";
import ArtifactCollectionDetailSheet, {
    type ArtifactCollectionRecord,
    type CollectionSource,
    type CollectionSourceUpdate,
} from "@/components/artifact/ArtifactCollectionDetailSheet";
import { previewTypeLabel, type ArtifactPreviewType } from "@/components/artifact/artifactRuntime";
import type { AssistantBasicInfo } from "@/data/ArtifactCollection";
import { openConversationInChat, startConversationInChat } from "@/utils/openConversationInChat";
import {
    COLLECTION_SORT_LABELS,
    collectTags,
    collectTypes,
    filterAndSortCollections,
    parseTags,
    type CollectionSort,
} from "./artifactCollectionFilters";

function parseSource(raw?: string | null): CollectionSource | null {
    if (!raw) return null;
    try {
        const value = JSON.parse(raw) as Partial<CollectionSource>;
        return typeof value.conversation_id === "number" && typeof value.artifact_key === "string"
            ? (value as CollectionSource)
            : null;
    } catch {
        return null;
    }
}

const KNOWN_TYPES: ArtifactPreviewType[] = [
    "vue",
    "react",
    "html",
    "svg",
    "xml",
    "markdown",
    "md",
    "mermaid",
    "drawio",
    "project",
    "powershell",
    "applescript",
];

function displayTypeLabel(type: string): string {
    return KNOWN_TYPES.includes(type as ArtifactPreviewType)
        ? previewTypeLabel(type as ArtifactPreviewType)
        : type;
}

function formatShortDate(raw?: string | null): string {
    if (!raw) return "";
    const iso = /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/.test(raw) ? `${raw.replace(" ", "T")}Z` : raw;
    const date = new Date(iso);
    if (Number.isNaN(date.getTime())) return "";
    return date.toLocaleDateString(undefined, { month: "numeric", day: "numeric" });
}

const ALL = "__all__";
const VIEW_MODE_KEY = "aipp.artifactCollections.viewMode";
type ViewMode = "grid" | "list";
type CollectionTab = "all" | "updates";

const VIEW_OPTIONS: SegmentOption<ViewMode>[] = [
    { value: "grid", label: "卡片视图", icon: <LayoutGrid /> },
    { value: "list", label: "列表视图", icon: <List /> },
];

/** 卡片 / 列表行悬停或聚焦时出现的操作按钮。 */
const CARD_ACTION_CLASS =
    "size-7 text-muted-foreground opacity-0 transition-opacity hover:bg-muted/80 hover:text-foreground group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100";

function readInitialViewMode(): ViewMode {
    try {
        return localStorage.getItem(VIEW_MODE_KEY) === "list" ? "list" : "grid";
    } catch {
        return "grid";
    }
}

export default function ArtifactCollectionsWindow() {
    useTheme("artifact_collections");
    const titleBarLayout = useWindowTitleBarLayout();
    const framelessTitleBar = useFramelessTitleBar();

    const [artifacts, setArtifacts] = useState<ArtifactCollectionRecord[]>([]);
    const [updates, setUpdates] = useState<Map<number, CollectionSourceUpdate>>(new Map());
    const [assistants, setAssistants] = useState<AssistantBasicInfo[]>([]);
    const [syncingId, setSyncingId] = useState<number | null>(null);
    const [activeTab, setActiveTab] = useState<CollectionTab>("all");
    const [searchQuery, setSearchQuery] = useState("");
    const [typeFilter, setTypeFilter] = useState<string | null>(null);
    const [tagFilter, setTagFilter] = useState<string | null>(null);
    const [sort, setSort] = useState<CollectionSort>("frequent");
    const [viewMode, setViewMode] = useState<ViewMode>(readInitialViewMode);
    const [isLoading, setIsLoading] = useState(true);
    const [editingArtifactId, setEditingArtifactId] = useState<number | null>(null);
    const [showDeleteDialog, setShowDeleteDialog] = useState(false);
    const [deletingArtifact, setDeletingArtifact] = useState<ArtifactCollectionRecord | null>(null);
    const { toast } = useToast();

    useEffect(() => {
        invoke<AssistantBasicInfo[]>("artifact_get_assistants")
            .then(setAssistants)
            .catch(() => setAssistants([]));
    }, []);

    const changeViewMode = (next: ViewMode) => {
        setViewMode(next);
        try {
            localStorage.setItem(VIEW_MODE_KEY, next);
        } catch {
            // 存储不可用时仅影响本次会话
        }
    };

    // 加载所有 artifacts，以及原会话里已有新版本的收藏
    const loadArtifacts = async (isCurrent: () => boolean = () => true) => {
        try {
            setIsLoading(true);
            const [result, pending] = await Promise.all([
                invoke<ArtifactCollectionRecord[]>("get_artifacts_collection", { artifactType: null }),
                invoke<CollectionSourceUpdate[]>("get_collection_source_updates").catch((error) => {
                    console.warn("读取收藏来源更新失败:", error);
                    return [] as CollectionSourceUpdate[];
                }),
            ]);
            if (!isCurrent()) return;
            setArtifacts(result);
            setUpdates(new Map(pending.map((update) => [update.id, update])));
            setEditingArtifactId((current) =>
                current !== null && result.some((item) => item.id === current) ? current : null,
            );
            setDeletingArtifact((current) => {
                if (current && !result.some((item) => item.id === current.id)) {
                    setShowDeleteDialog(false);
                    return null;
                }
                return current;
            });
        } catch (error) {
            console.error("加载 artifacts 失败:", error);
            toast({
                title: "加载失败",
                description: error as string,
                variant: "destructive",
            });
        } finally {
            if (isCurrent()) setIsLoading(false);
        }
    };

    const editingArtifact = useMemo(
        () => (editingArtifactId !== null ? artifacts.find((item) => item.id === editingArtifactId) ?? null : null),
        [artifacts, editingArtifactId],
    );
    const assistantMap = useMemo(
        () => new Map(assistants.map((assistant) => [assistant.id, assistant])),
        [assistants],
    );

    const scopedArtifacts = useMemo(
        () => (activeTab === "updates" ? artifacts.filter((item) => updates.has(item.id)) : artifacts),
        [artifacts, activeTab, updates],
    );

    const types = useMemo(() => collectTypes(scopedArtifacts), [scopedArtifacts]);
    const tags = useMemo(() => collectTags(scopedArtifacts), [scopedArtifacts]);
    const activeType = typeFilter && types.includes(typeFilter) ? typeFilter : null;
    const activeTag = tagFilter && tags.includes(tagFilter) ? tagFilter : null;
    const typeChips = useMemo(() => {
        const counts = new Map<string, number>();
        for (const item of scopedArtifacts) counts.set(item.artifact_type, (counts.get(item.artifact_type) ?? 0) + 1);
        return [
            { value: ALL, label: "全部", count: scopedArtifacts.length },
            ...types.map((type) => ({
                value: type,
                label: displayTypeLabel(type),
                count: counts.get(type) ?? 0,
            })),
        ];
    }, [scopedArtifacts, types]);

    const filteredArtifacts = useMemo(
        () => filterAndSortCollections(scopedArtifacts, { query: searchQuery, type: activeType, tag: activeTag, sort }),
        [scopedArtifacts, searchQuery, activeType, activeTag, sort],
    );
    const isFiltering = Boolean(searchQuery.trim() || activeType || activeTag || activeTab === "updates");

    useDataRefresh({
        events: ["artifact-collection-updated", "artifacts_collection_changed"],
        initial: true,
        refresh: async (isCurrent) => {
            await loadArtifacts(isCurrent);
        },
    });

    const openArtifact = async (artifact: ArtifactCollectionRecord) => {
        try {
            await invoke("open_artifact_window", { artifactId: artifact.id });
        } catch (error) {
            console.error("打开 artifact 失败:", error);
            toast({
                title: "打开失败",
                description: error as string,
                variant: "destructive",
            });
        }
    };

    const openSource = (source: CollectionSource) => {
        openConversationInChat(source.conversation_id).catch((error) =>
            toast({ title: "打开原会话失败", description: String(error), variant: "destructive" }),
        );
    };

    // 新会话里输入框预填 `#名称 `：发送时附带它的代码，模型发布新版本后可在这里更新收藏
    const iterateInNewConversation = (artifact: ArtifactCollectionRecord) => {
        startConversationInChat(`#${artifact.name} `).catch((error) =>
            toast({ title: "打开聊天窗口失败", description: String(error), variant: "destructive" }),
        );
    };

    const syncFromSource = async (artifact: ArtifactCollectionRecord) => {
        setSyncingId(artifact.id);
        try {
            const version = await invoke<number>("update_collection_from_source", { id: artifact.id });
            toast({ title: "已更新", description: `「${artifact.name}」已更新到原会话的 v${version}` });
            await loadArtifacts();
        } catch (error) {
            toast({ title: "更新失败", description: String(error), variant: "destructive" });
        } finally {
            setSyncingId(null);
        }
    };

    const handleEdit = (artifact: ArtifactCollectionRecord) => {
        setEditingArtifactId(artifact.id);
    };

    const handleDelete = (artifact: ArtifactCollectionRecord) => {
        setDeletingArtifact(artifact);
        setShowDeleteDialog(true);
    };

    const confirmDelete = async () => {
        if (!deletingArtifact) return;
        const targetId = deletingArtifact.id;
        try {
            await invoke("delete_artifact_collection", { id: targetId });
            toast({
                title: "删除成功",
                description: `已删除 "${deletingArtifact.name}"`,
            });
            setShowDeleteDialog(false);
            setDeletingArtifact(null);
            if (editingArtifactId === targetId) setEditingArtifactId(null);
            void loadArtifacts();
        } catch (error) {
            console.error("删除失败:", error);
            toast({
                title: "删除失败",
                description: error as string,
                variant: "destructive",
            });
        }
    };

    const renderIconTile = (artifact: ArtifactCollectionRecord, sizeClass: string, emojiClass: string) => {
        const iconDisplay = formatIconDisplay(artifact.icon);
        return (
            <div
                className={cn(
                    "flex shrink-0 items-center justify-center overflow-hidden rounded-lg border border-border/60 bg-muted/50",
                    sizeClass,
                )}
            >
                {iconDisplay.isImage ? (
                    <img src={iconDisplay.display} alt={`Icon for ${artifact.name}`} className="size-full object-cover" />
                ) : (
                    <span className={cn("leading-none", emojiClass)}>{iconDisplay.display}</span>
                )}
            </div>
        );
    };

    const renderUpdateBadge = (artifact: ArtifactCollectionRecord, update: CollectionSourceUpdate, syncing: boolean) => (
        <button
            type="button"
            disabled={syncing}
            title={`原会话已有 v${update.latest_version}（收藏的是 v${update.current_version}），点击更新`}
            onClick={(event) => {
                event.stopPropagation();
                void syncFromSource(artifact);
            }}
            data-aipp-slot="artifact-collections-update"
            className="inline-flex h-5 shrink-0 items-center gap-1 rounded-md border border-amber-500/35 bg-amber-500/10 px-1.5 text-[11px] font-medium text-amber-700 transition-colors hover:bg-amber-500/20 disabled:opacity-60 dark:text-amber-400"
        >
            <RefreshCw className={cn("size-3", syncing && "animate-spin")} />
            v{update.latest_version}
        </button>
    );

    const renderQuickActions = (artifact: ArtifactCollectionRecord, source: CollectionSource | null) => (
        <div className="flex shrink-0 items-center gap-0.5" onClick={(event) => event.stopPropagation()}>
            {source ? (
                <Button
                    variant="ghost"
                    size="icon"
                    iconLabel="回到原会话继续修改"
                    className={CARD_ACTION_CLASS}
                    onClick={() => openSource(source)}
                >
                    <MessageSquareShare className="size-3.5" />
                </Button>
            ) : (
                <Button
                    variant="ghost"
                    size="icon"
                    iconLabel="在新会话里修改"
                    className={CARD_ACTION_CLASS}
                    onClick={() => iterateInNewConversation(artifact)}
                >
                    <MessageSquarePlus className="size-3.5" />
                </Button>
            )}
            <Button
                variant="ghost"
                size="icon"
                iconLabel="编辑"
                className={CARD_ACTION_CLASS}
                onClick={() => handleEdit(artifact)}
            >
                <Pencil className="size-3.5" />
            </Button>
            <Button
                variant="ghost"
                size="icon"
                iconLabel="删除"
                className={cn(CARD_ACTION_CLASS, "hover:text-destructive")}
                onClick={() => handleDelete(artifact)}
            >
                <Trash2 className="size-3.5" />
            </Button>
        </div>
    );

    const renderContextMenu = (
        artifact: ArtifactCollectionRecord,
        source: CollectionSource | null,
        update: CollectionSourceUpdate | undefined,
        syncing: boolean,
    ) => (
        <ContextMenuContent>
            <ContextMenuItem onClick={() => void openArtifact(artifact)}>打开</ContextMenuItem>
            <ContextMenuItem onClick={() => handleEdit(artifact)}>详情与编辑</ContextMenuItem>
            {source && (
                <ContextMenuItem onClick={() => openSource(source)}>
                    回到原会话继续修改{source.version > 0 ? `（v${source.version}）` : ""}
                </ContextMenuItem>
            )}
            <ContextMenuItem onClick={() => iterateInNewConversation(artifact)}>在新会话里修改</ContextMenuItem>
            {update && (
                <ContextMenuItem disabled={syncing} onClick={() => void syncFromSource(artifact)}>
                    更新到原会话的 v{update.latest_version}
                </ContextMenuItem>
            )}
            <ContextMenuSeparator />
            <ContextMenuItem variant="destructive" onClick={() => handleDelete(artifact)}>
                删除
            </ContextMenuItem>
            <ContextMenuSeparator />
            <ContextMenuItem disabled>使用次数: {artifact.use_count}</ContextMenuItem>
            <ContextMenuItem disabled>
                创建时间: {new Date(artifact.created_time).toLocaleDateString()}
            </ContextMenuItem>
        </ContextMenuContent>
    );

    return (
        <div
            className="flex h-screen flex-col bg-background"
            data-aipp-window="artifact_collections"
            data-aipp-slot="window-root"
        >
            <WindowTopBar title="Artifact 合集" icon={<PackageOpen />} data-aipp-slot="artifact-collections-titlebar">
                <span
                    className="shrink-0 select-none text-xs text-muted-foreground"
                    {...dragRegionProps(framelessTitleBar)}
                >
                    共 {artifacts.length} 个
                </span>
            </WindowTopBar>

            <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
                <div
                    className="flex flex-shrink-0 flex-col gap-4 border-b border-border/60 px-6 pb-4 pt-5"
                    data-aipp-slot="artifact-collections-header"
                >
                    {!titleBarLayout && (
                        <div>
                            <h1 className="text-xl font-semibold tracking-tight">Artifact 合集</h1>
                            <p className="mt-1 text-sm text-muted-foreground">
                                管理并快速运行已保存的小工具、页面和图表，共 {artifacts.length} 个项目
                            </p>
                        </div>
                    )}

                    <div
                        className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between"
                        data-aipp-slot="artifact-collections-toolbar"
                    >
                        <Tabs
                            value={activeTab}
                            onValueChange={(value) => {
                                setActiveTab(value as CollectionTab);
                                setTypeFilter(null);
                                setTagFilter(null);
                            }}
                        >
                            <TabsList>
                                <TabsTrigger value="all" className="gap-1.5 px-3.5 text-xs">
                                    全部收藏
                                    {artifacts.length > 0 && (
                                        <span className="text-muted-foreground tabular-nums">{artifacts.length}</span>
                                    )}
                                </TabsTrigger>
                                <TabsTrigger value="updates" className="gap-1.5 px-3.5 text-xs">
                                    有新版本
                                    {updates.size > 0 && (
                                        <>
                                            <span className="text-muted-foreground tabular-nums">{updates.size}</span>
                                            <span
                                                aria-label={`${updates.size} 个可更新`}
                                                className="size-1.5 rounded-full bg-amber-500"
                                            />
                                        </>
                                    )}
                                </TabsTrigger>
                            </TabsList>
                        </Tabs>

                        <div className="flex flex-wrap items-center gap-2">
                            <div className="relative min-w-48 flex-1 sm:w-64 sm:flex-initial" data-aipp-slot="artifact-collections-search">
                                <Search className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
                                <Input
                                    placeholder="搜索名称、描述或标签…"
                                    value={searchQuery}
                                    onChange={(event) => setSearchQuery(event.target.value)}
                                    className="h-8 pl-9 text-xs"
                                />
                            </div>
                            <Select value={sort} onValueChange={(value) => setSort(value as CollectionSort)}>
                                <SelectTrigger className="h-8 w-28 text-xs" aria-label="排序方式">
                                    <SelectValue />
                                </SelectTrigger>
                                <SelectContent>
                                    {(Object.keys(COLLECTION_SORT_LABELS) as CollectionSort[]).map((key) => (
                                        <SelectItem key={key} value={key}>
                                            {COLLECTION_SORT_LABELS[key]}
                                        </SelectItem>
                                    ))}
                                </SelectContent>
                            </Select>
                            <ChoiceSegmented
                                label="布局视图"
                                value={viewMode}
                                options={VIEW_OPTIONS}
                                onChange={changeViewMode}
                            />
                        </div>
                    </div>

                    {types.length > 1 && (
                        <div className="pt-1">
                            <FilterChips
                                label="按类型筛选"
                                items={typeChips}
                                value={activeType ?? ALL}
                                onChange={(value) => setTypeFilter(value === ALL ? null : value)}
                            />
                        </div>
                    )}

                    {tags.length > 0 && (
                        <div
                            className="flex flex-wrap items-center gap-1.5"
                            role="group"
                            aria-label="按标签筛选"
                            data-aipp-slot="artifact-collections-tags"
                        >
                            {[null, ...tags].map((tag) => {
                                const active = activeTag === tag;
                                return (
                                    <button
                                        key={tag ?? ALL}
                                        type="button"
                                        aria-pressed={active}
                                        onClick={() => setTagFilter(tag)}
                                        className={cn(
                                            "inline-flex h-6 items-center rounded-full border px-2.5 text-xs transition-colors",
                                            active
                                                ? "border-border bg-secondary font-medium text-foreground"
                                                : "border-transparent bg-transparent text-muted-foreground hover:bg-muted/70 hover:text-foreground",
                                        )}
                                    >
                                        {tag ?? "全部"}
                                    </button>
                                );
                            })}
                        </div>
                    )}
                </div>

                <div className="flex-1 overflow-y-auto px-6 py-5" data-aipp-slot="artifact-collections-content">
                    {isLoading && artifacts.length === 0 ? (
                        <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
                            {[0, 1, 2, 3, 4, 5].map((index) => (
                                <div key={index} className="h-44 animate-pulse rounded-xl bg-muted/60" />
                            ))}
                        </div>
                    ) : filteredArtifacts.length === 0 ? (
                        <div className="flex flex-col items-center justify-center gap-2 rounded-xl border border-dashed border-border/80 py-16 text-center">
                            <Folder className="size-9 text-muted-foreground/70" />
                            <p className="text-sm text-muted-foreground">
                                {activeTab === "updates"
                                    ? "所有收藏都已是最新版本"
                                    : isFiltering
                                      ? "没有找到匹配的 Artifact"
                                      : "还没有保存任何 Artifact"}
                            </p>
                            {isFiltering && (
                                <Button
                                    variant="ghost"
                                    size="sm"
                                    className="mt-1 h-7 text-xs"
                                    onClick={() => {
                                        setActiveTab("all");
                                        setSearchQuery("");
                                        setTypeFilter(null);
                                        setTagFilter(null);
                                    }}
                                >
                                    重置筛选
                                </Button>
                            )}
                        </div>
                    ) : viewMode === "grid" ? (
                        <div
                            className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4"
                            data-aipp-slot="artifact-collections-grid"
                        >
                            {filteredArtifacts.map((artifact) => {
                                const source = parseSource(artifact.source);
                                const update = updates.get(artifact.id);
                                const syncing = syncingId === artifact.id;
                                const itemTags = parseTags(artifact.tags);
                                const boundAssistant =
                                    typeof artifact.assistant_id === "number"
                                        ? assistantMap.get(artifact.assistant_id)
                                        : undefined;
                                const recentDate = formatShortDate(artifact.last_used_time || artifact.created_time);

                                return (
                                    <ContextMenu key={artifact.id}>
                                        <ContextMenuTrigger asChild>
                                            <div
                                                role="button"
                                                tabIndex={0}
                                                title={artifact.description || artifact.name}
                                                onClick={() => void openArtifact(artifact)}
                                                onKeyDown={(event) => {
                                                    if (
                                                        event.target === event.currentTarget &&
                                                        (event.key === "Enter" || event.key === " ")
                                                    ) {
                                                        event.preventDefault();
                                                        void openArtifact(artifact);
                                                    }
                                                }}
                                                data-aipp-slot="artifact-collections-card"
                                                className="group relative flex h-full min-w-0 cursor-pointer flex-col gap-3 rounded-xl border border-border bg-card p-4 text-left transition-colors hover:border-foreground/20 hover:bg-muted/30 focus-visible:outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"
                                            >
                                                <div className="flex w-full items-start gap-3">
                                                    {renderIconTile(artifact, "size-10", "text-xl")}
                                                    <div className="min-w-0 flex-1 pt-0.5">
                                                        <div className="flex min-w-0 items-center gap-1.5">
                                                            <p className="truncate text-sm font-medium text-foreground">
                                                                {artifact.name}
                                                            </p>
                                                            <CatalogTag>{displayTypeLabel(artifact.artifact_type)}</CatalogTag>
                                                        </div>
                                                        <div className="mt-0.5 truncate text-xs text-muted-foreground">
                                                            使用 {artifact.use_count} 次
                                                            {recentDate && ` · ${recentDate}`}
                                                        </div>
                                                    </div>
                                                    <div className="-mr-1 -mt-1">{renderQuickActions(artifact, source)}</div>
                                                </div>

                                                <div className="min-h-10 flex-1 text-xs leading-5 text-muted-foreground line-clamp-2">
                                                    {artifact.description || "暂无描述"}
                                                </div>

                                                {(itemTags.length > 0 || artifact.db_id || boundAssistant) && (
                                                    <div className="flex flex-wrap items-center gap-1">
                                                        {itemTags.slice(0, 3).map((tag) => (
                                                            <span
                                                                key={tag}
                                                                className="rounded bg-muted px-1.5 py-0.5 text-[11px] leading-none text-muted-foreground"
                                                            >
                                                                #{tag}
                                                            </span>
                                                        ))}
                                                        {itemTags.length > 3 && (
                                                            <span className="text-[11px] text-muted-foreground">
                                                                +{itemTags.length - 3}
                                                            </span>
                                                        )}
                                                        {artifact.db_id && (
                                                            <span
                                                                className="inline-flex items-center gap-1 rounded bg-muted px-1.5 py-0.5 text-[11px] leading-none text-muted-foreground"
                                                                title={`已绑定数据库：${artifact.db_id}`}
                                                            >
                                                                <Database className="size-2.5" />
                                                                DB
                                                            </span>
                                                        )}
                                                        {boundAssistant && (
                                                            <span
                                                                className="inline-flex items-center gap-1 rounded bg-muted px-1.5 py-0.5 text-[11px] leading-none text-muted-foreground"
                                                                title={`已关联助手：${boundAssistant.name}`}
                                                            >
                                                                <Bot className="size-2.5" />
                                                                {boundAssistant.name}
                                                            </span>
                                                        )}
                                                    </div>
                                                )}

                                                <div className="mt-auto flex w-full items-center justify-between gap-2 border-t border-border/60 pt-3 text-xs">
                                                    <div className="flex min-w-0 items-center gap-1.5">
                                                        {update ? (
                                                            renderUpdateBadge(artifact, update, syncing)
                                                        ) : (
                                                            <span className="truncate text-muted-foreground">
                                                                {source
                                                                    ? `源自会话${source.version > 0 ? ` v${source.version}` : ""}`
                                                                    : "本地收藏"}
                                                            </span>
                                                        )}
                                                    </div>
                                                    <span className="inline-flex shrink-0 items-center gap-0.5 text-muted-foreground transition-colors group-hover:text-foreground">
                                                        打开
                                                        <ChevronRight className="size-3.5" />
                                                    </span>
                                                </div>
                                            </div>
                                        </ContextMenuTrigger>
                                        {renderContextMenu(artifact, source, update, syncing)}
                                    </ContextMenu>
                                );
                            })}
                        </div>
                    ) : (
                        <div
                            className="divide-y divide-border/60 overflow-hidden rounded-xl border border-border bg-card"
                            data-aipp-slot="artifact-collections-list"
                        >
                            {filteredArtifacts.map((artifact) => {
                                const source = parseSource(artifact.source);
                                const update = updates.get(artifact.id);
                                const syncing = syncingId === artifact.id;
                                return (
                                    <ContextMenu key={artifact.id}>
                                        <ContextMenuTrigger asChild>
                                            <div
                                                role="button"
                                                tabIndex={0}
                                                onClick={() => void openArtifact(artifact)}
                                                onKeyDown={(event) => {
                                                    if (
                                                        event.target === event.currentTarget &&
                                                        (event.key === "Enter" || event.key === " ")
                                                    ) {
                                                        event.preventDefault();
                                                        void openArtifact(artifact);
                                                    }
                                                }}
                                                data-aipp-slot="artifact-collections-card"
                                                className="group flex cursor-pointer items-center gap-3.5 px-4 py-3 text-left transition-colors hover:bg-muted/40 focus-visible:bg-muted/40 focus-visible:outline-none"
                                            >
                                                {renderIconTile(artifact, "size-9", "text-lg")}
                                                <div className="min-w-0 flex-1">
                                                    <div className="flex min-w-0 items-center gap-2">
                                                        <p className="truncate text-sm font-medium text-foreground">
                                                            {artifact.name}
                                                        </p>
                                                        <CatalogTag>{displayTypeLabel(artifact.artifact_type)}</CatalogTag>
                                                        {update && renderUpdateBadge(artifact, update, syncing)}
                                                    </div>
                                                    <div className="mt-0.5 truncate text-xs text-muted-foreground">
                                                        {artifact.description || "暂无描述"}
                                                    </div>
                                                </div>
                                                <div className="hidden shrink-0 items-center gap-2 text-xs text-muted-foreground md:flex">
                                                    {artifact.db_id && (
                                                        <span className="inline-flex items-center gap-1 rounded bg-muted px-1.5 py-0.5 text-[11px]">
                                                            <Database className="size-3" />
                                                            {artifact.db_id}
                                                        </span>
                                                    )}
                                                    <span className="w-16 text-right tabular-nums">
                                                        {artifact.use_count} 次
                                                    </span>
                                                </div>
                                                {renderQuickActions(artifact, source)}
                                                <ChevronRight className="size-4 shrink-0 text-muted-foreground transition-colors group-hover:text-foreground" />
                                            </div>
                                        </ContextMenuTrigger>
                                        {renderContextMenu(artifact, source, update, syncing)}
                                    </ContextMenu>
                                );
                            })}
                        </div>
                    )}
                </div>
            </div>

            <ArtifactCollectionDetailSheet
                artifact={editingArtifact}
                source={editingArtifact ? parseSource(editingArtifact.source) : null}
                update={editingArtifact ? updates.get(editingArtifact.id) ?? null : null}
                syncing={Boolean(editingArtifact && syncingId === editingArtifact.id)}
                assistants={assistants}
                onClose={() => setEditingArtifactId(null)}
                onUpdated={() => void loadArtifacts()}
                onOpenArtifact={(item) => void openArtifact(item)}
                onOpenSource={openSource}
                onIterateNew={iterateInNewConversation}
                onSyncUpdate={(item) => void syncFromSource(item)}
                onRequestDelete={handleDelete}
            />

            <Dialog open={showDeleteDialog} onOpenChange={setShowDeleteDialog}>
                <CompactDialogContent className="sm:max-w-md">
                    <CompactDialogHeader title="确认删除" description="此操作无法撤销" />
                    <CompactDialogBody>
                        <p className="text-sm text-muted-foreground">
                            确定要删除 &quot;{deletingArtifact?.name}&quot; 吗？此操作无法撤销。
                        </p>
                    </CompactDialogBody>
                    <CompactDialogFooter>
                        <Button
                            type="button"
                            variant="outline"
                            className="min-h-11 px-4 sm:min-h-9"
                            onClick={() => setShowDeleteDialog(false)}
                        >
                            取消
                        </Button>
                        <Button
                            type="button"
                            variant="destructive"
                            className="min-h-11 px-5 sm:min-h-9"
                            onClick={() => void confirmDelete()}
                        >
                            删除
                        </Button>
                    </CompactDialogFooter>
                </CompactDialogContent>
            </Dialog>
        </div>
    );
}
