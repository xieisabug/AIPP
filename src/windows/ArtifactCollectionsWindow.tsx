import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ArrowDownUp, PackageOpen, SearchX } from "lucide-react";
import { toast } from "sonner";
import { useDataRefresh } from "@/hooks/useDataRefresh";
import { useTheme } from "@/hooks/useTheme";
import { Button } from "@/components/ui/button";
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuLabel,
    DropdownMenuRadioGroup,
    DropdownMenuRadioItem,
    DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { ConfigPageLayout, EmptyState, ListItemButton, SidebarList, SidebarListGroups } from "@/components/common";
import { confirmDialog } from "@/components/common/ConfirmHost";
import { WindowTopBar } from "@/components/window/WindowTitleBar";
import ArtifactCollectionDetail from "@/components/artifact/ArtifactCollectionDetail";
import {
    ArtifactIconTile,
    artifactTypeLabel,
    parseCollectionSource,
    type ArtifactCollectionRecord,
    type CollectionSource,
    type CollectionSourceUpdate,
} from "@/components/artifact/artifactCollection";
import type { AssistantBasicInfo } from "@/data/ArtifactCollection";
import { openConversationInChat, startConversationInChat } from "@/utils/openConversationInChat";
import { COLLECTION_SORT_LABELS, filterAndSortCollections, type CollectionSort } from "./artifactCollectionFilters";

const SORT_KEY = "aipp.artifactCollections.sort";

function readInitialSort(): CollectionSort {
    try {
        const saved = localStorage.getItem(SORT_KEY);
        return saved && saved in COLLECTION_SORT_LABELS ? (saved as CollectionSort) : "frequent";
    } catch {
        return "frequent";
    }
}

/**
 * Artifact 管理窗口：与定时任务、设置页同一套「左列表 + 右详情」布局。
 * 日常打开收藏走聊天 / 管家窗口里的 Artifact 浮层，这里负责整理、编辑与更新。
 */
export default function ArtifactCollectionsWindow() {
    useTheme("artifact_collections");

    const [artifacts, setArtifacts] = useState<ArtifactCollectionRecord[]>([]);
    const [updates, setUpdates] = useState<Map<number, CollectionSourceUpdate>>(new Map());
    const [assistants, setAssistants] = useState<AssistantBasicInfo[]>([]);
    const [isLoading, setIsLoading] = useState(true);
    const [search, setSearch] = useState("");
    const [sort, setSort] = useState<CollectionSort>(readInitialSort);
    const [selectedId, setSelectedId] = useState<number | null>(null);
    const [syncingId, setSyncingId] = useState<number | null>(null);

    useEffect(() => {
        invoke<AssistantBasicInfo[]>("artifact_get_assistants")
            .then(setAssistants)
            .catch((error) => {
                console.warn("读取助手列表失败:", error);
                setAssistants([]);
            });
    }, []);

    // 收藏列表，以及原会话里已有新版本的收藏
    const loadArtifacts = async (isCurrent: () => boolean = () => true) => {
        try {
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
        } catch (error) {
            toast.error(`读取 Artifact 合集失败：${String(error)}`);
        } finally {
            if (isCurrent()) setIsLoading(false);
        }
    };

    useDataRefresh({
        events: ["artifact-collection-updated", "artifacts_collection_changed"],
        initial: true,
        refresh: async (isCurrent) => {
            await loadArtifacts(isCurrent);
        },
    });

    const visible = useMemo(
        () => filterAndSortCollections(artifacts, { query: search, type: null, tag: null, sort }),
        [artifacts, search, sort],
    );
    const withUpdates = visible.filter((item) => updates.has(item.id));
    const upToDate = visible.filter((item) => !updates.has(item.id));

    // 选中项被删除或被搜索过滤掉时，落到列表第一项
    const selected = visible.find((item) => item.id === selectedId) ?? withUpdates[0] ?? upToDate[0] ?? null;

    const changeSort = (next: CollectionSort) => {
        setSort(next);
        try {
            localStorage.setItem(SORT_KEY, next);
        } catch {
            // 存储不可用时仅影响本次打开
        }
    };

    const openArtifact = (artifact: ArtifactCollectionRecord) => {
        invoke("open_artifact_window", { artifactId: artifact.id }).catch((error) =>
            toast.error(`打开「${artifact.name}」失败：${String(error)}`),
        );
    };

    const openSource = (source: CollectionSource) => {
        openConversationInChat(source.conversation_id).catch((error) =>
            toast.error(`打开原会话失败：${String(error)}`),
        );
    };

    // 新会话里输入框预填 `#名称 `：发送时附带它的代码，模型发布新版本后可在这里更新收藏
    const iterateInNewConversation = (artifact: ArtifactCollectionRecord) => {
        startConversationInChat(`#${artifact.name} `).catch((error) =>
            toast.error(`打开聊天窗口失败：${String(error)}`),
        );
    };

    const syncFromSource = async (artifact: ArtifactCollectionRecord) => {
        setSyncingId(artifact.id);
        try {
            const version = await invoke<number>("update_collection_from_source", { id: artifact.id });
            toast.success(`「${artifact.name}」已更新到原会话的 v${version}`);
            await loadArtifacts();
        } catch (error) {
            toast.error(`更新「${artifact.name}」失败：${String(error)}`);
        } finally {
            setSyncingId(null);
        }
    };

    const deleteArtifact = async (artifact: ArtifactCollectionRecord) => {
        const confirmed = await confirmDialog({
            title: "删除 Artifact",
            description: `确定删除「${artifact.name}」吗？此操作无法撤销。`,
            confirmText: "删除",
            destructive: true,
        });
        if (!confirmed) return;
        try {
            await invoke("delete_artifact_collection", { id: artifact.id });
            toast.success(`已删除「${artifact.name}」`);
            await loadArtifacts();
        } catch (error) {
            toast.error(`删除「${artifact.name}」失败：${String(error)}`);
        }
    };

    const renderRow = (artifact: ArtifactCollectionRecord) => (
        <ListItemButton key={artifact.id} isSelected={artifact.id === selected?.id} onClick={() => setSelectedId(artifact.id)}>
            <ArtifactIconTile icon={artifact.icon} className="size-6 rounded-md text-sm" />
            <span className="min-w-0 flex-1 truncate">{artifact.name}</span>
            <span className="shrink-0 text-[11px] font-normal text-muted-foreground">
                {artifactTypeLabel(artifact.artifact_type)}
            </span>
        </ListItemButton>
    );

    const sortMenu = (
        <DropdownMenu>
            <DropdownMenuTrigger asChild>
                <Button variant="ghost" size="icon" className="size-9" aria-label={`排序：${COLLECTION_SORT_LABELS[sort]}`}>
                    <ArrowDownUp className="size-4" />
                </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
                <DropdownMenuLabel className="text-xs font-normal text-muted-foreground">排序</DropdownMenuLabel>
                <DropdownMenuRadioGroup value={sort} onValueChange={(value) => changeSort(value as CollectionSort)}>
                    {(Object.keys(COLLECTION_SORT_LABELS) as CollectionSort[]).map((key) => (
                        <DropdownMenuRadioItem key={key} value={key}>
                            {COLLECTION_SORT_LABELS[key]}
                        </DropdownMenuRadioItem>
                    ))}
                </DropdownMenuRadioGroup>
            </DropdownMenuContent>
        </DropdownMenu>
    );

    const sidebar = (
        <SidebarList
            title="Artifact 合集"
            addButton={sortMenu}
            searchValue={search}
            onSearchChange={setSearch}
            searchPlaceholder="搜索名称、描述或标签"
        >
            {visible.length === 0 ? (
                <p className="py-6 text-center text-sm text-muted-foreground">没有匹配的 Artifact</p>
            ) : withUpdates.length > 0 ? (
                <SidebarListGroups
                    groups={[
                        { key: "updates", label: "有新版本", count: withUpdates.length, children: withUpdates.map(renderRow) },
                        ...(upToDate.length > 0
                            ? [{ key: "rest", label: "其他", count: upToDate.length, children: upToDate.map(renderRow) }]
                            : []),
                    ]}
                />
            ) : (
                visible.map(renderRow)
            )}
        </SidebarList>
    );

    const content = selected ? (
        <ArtifactCollectionDetail
            artifact={selected}
            source={parseCollectionSource(selected.source)}
            update={updates.get(selected.id) ?? null}
            syncing={syncingId === selected.id}
            assistants={assistants}
            onSaved={() => void loadArtifacts()}
            onOpen={() => openArtifact(selected)}
            onOpenSource={openSource}
            onIterateNew={() => iterateInNewConversation(selected)}
            onSyncUpdate={() => void syncFromSource(selected)}
            onDelete={() => void deleteArtifact(selected)}
        />
    ) : isLoading ? null : (
        <EmptyState
            icon={<SearchX className="h-8 w-8 text-muted-foreground" />}
            title="没有匹配的 Artifact"
            description="换个关键词试试，或清空左侧搜索框。"
        />
    );

    return (
        <div className="flex h-screen flex-col bg-background" data-aipp-window="artifact_collections" data-aipp-slot="window-root">
            <WindowTopBar title="Artifact 合集" icon={<PackageOpen />} data-aipp-slot="artifact-collections-titlebar" />
            <div className="min-h-0 flex-1">
                <ConfigPageLayout
                    sidebar={sidebar}
                    content={content}
                    selectOptions={visible.map((item) => ({
                        id: String(item.id),
                        label: item.name,
                        icon: <ArtifactIconTile icon={item.icon} className="size-5 rounded text-xs" />,
                    }))}
                    selectedOptionId={selected ? String(selected.id) : undefined}
                    onSelectOption={(id) => setSelectedId(Number(id))}
                    selectPlaceholder="选择 Artifact"
                    addButton={sortMenu}
                    showEmptyState={!isLoading && artifacts.length === 0}
                    emptyState={
                        <EmptyState
                            icon={<PackageOpen className="h-8 w-8 text-muted-foreground" />}
                            title="还没有保存的 Artifact"
                            description="在对话里预览 Artifact 时可以保存到合集，之后就能在聊天和管家窗口的 Artifact 浮层里直接打开。"
                        />
                    }
                />
            </div>
        </div>
    );
}
