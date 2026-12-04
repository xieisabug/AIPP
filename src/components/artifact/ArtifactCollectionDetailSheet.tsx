import { useEffect, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
    Bot,
    Database,
    ExternalLink,
    MessageSquarePlus,
    MessageSquareShare,
    RefreshCw,
    Trash2,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import EmojiPicker from "@/components/ui/emoji-picker";
import { CatalogTag } from "@/components/config/catalog/CatalogCard";
import { InfoList, Notice } from "@/components/config/catalog/DetailParts";
import { useToast } from "@/hooks/use-toast";
import { formatIconDisplay } from "@/utils/emojiUtils";
import { generateRandomDbId, normalizeDbId } from "@/utils/artifactConfig";
import { cn } from "@/utils/utils";
import type { AssistantBasicInfo } from "@/data/ArtifactCollection";
import { previewTypeLabel, type ArtifactPreviewType } from "./artifactRuntime";

export interface CollectionSource {
    conversation_id: number;
    artifact_key: string;
    version: number;
}

export interface CollectionSourceUpdate {
    id: number;
    current_version: number;
    latest_version: number;
}

export interface ArtifactCollectionRecord {
    id: number;
    name: string;
    icon: string;
    description: string;
    artifact_type: string;
    tags?: string;
    created_time: string;
    last_used_time?: string;
    use_count: number;
    db_id?: string | null;
    assistant_id?: number | null;
    source?: string | null;
}

interface ArtifactCollectionDetailSheetProps {
    artifact: ArtifactCollectionRecord | null;
    source: CollectionSource | null;
    update: CollectionSourceUpdate | null;
    syncing: boolean;
    assistants: AssistantBasicInfo[];
    onClose: () => void;
    onUpdated: () => void;
    onOpenArtifact: (artifact: ArtifactCollectionRecord) => void;
    onOpenSource: (source: CollectionSource) => void;
    onIterateNew: (artifact: ArtifactCollectionRecord) => void;
    onSyncUpdate: (artifact: ArtifactCollectionRecord) => void;
    onRequestDelete: (artifact: ArtifactCollectionRecord) => void;
}

function isInsideEmojiPicker(event: { target: EventTarget | null; detail?: unknown }): boolean {
    const original = (event.detail as { originalEvent?: Event } | undefined)?.originalEvent;
    const path: EventTarget[] =
        original && typeof original.composedPath === "function"
            ? original.composedPath()
            : event.target instanceof HTMLElement
              ? (() => {
                    const list: HTMLElement[] = [];
                    let node: HTMLElement | null = event.target;
                    while (node) {
                        list.push(node);
                        node = node.parentElement;
                    }
                    return list;
                })()
              : [];
    return path.some(
        (node) =>
            node instanceof HTMLElement &&
            Boolean(node.closest?.('[data-emoji-picker="true"]') || node.closest?.('[data-emoji-panel="true"]')),
    );
}

function formatDate(raw?: string | null): string {
    if (!raw) return "—";
    const iso = /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/.test(raw) ? `${raw.replace(" ", "T")}Z` : raw;
    const date = new Date(iso);
    if (Number.isNaN(date.getTime())) return raw;
    return date.toLocaleString(undefined, { year: "numeric", month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" });
}

function formatTypeBadge(type: string): string {
    const known: ArtifactPreviewType[] = [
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
    return known.includes(type as ArtifactPreviewType) ? previewTypeLabel(type as ArtifactPreviewType) : type;
}

export default function ArtifactCollectionDetailSheet({
    artifact,
    source,
    update,
    syncing,
    assistants,
    onClose,
    onUpdated,
    onOpenArtifact,
    onOpenSource,
    onIterateNew,
    onSyncUpdate,
    onRequestDelete,
}: ArtifactCollectionDetailSheetProps) {
    const { toast } = useToast();
    const [name, setName] = useState("");
    const [icon, setIcon] = useState("");
    const [description, setDescription] = useState("");
    const [tags, setTags] = useState("");
    const [dbId, setDbId] = useState("");
    const [assistantId, setAssistantId] = useState<string>("none");
    const [saving, setSaving] = useState(false);

    useEffect(() => {
        if (!artifact) return;
        setName(artifact.name || "");
        setIcon(artifact.icon || "");
        setDescription(artifact.description || "");
        setTags(artifact.tags || "");
        setDbId(artifact.db_id || "");
        setAssistantId(typeof artifact.assistant_id === "number" ? String(artifact.assistant_id) : "none");
    }, [artifact]);

    const initialAssistant = typeof artifact?.assistant_id === "number" ? String(artifact.assistant_id) : "none";
    const isDirty = Boolean(
        artifact &&
            (name !== (artifact.name || "") ||
                icon !== (artifact.icon || "") ||
                description !== (artifact.description || "") ||
                tags !== (artifact.tags || "") ||
                dbId !== (artifact.db_id || "") ||
                assistantId !== initialAssistant),
    );

    const handleSave = async () => {
        if (!artifact) return;
        const trimmedName = name.trim();
        if (!trimmedName) {
            toast({ title: "名称不能为空", description: "请输入 Artifact 名称", variant: "destructive" });
            return;
        }
        setSaving(true);
        try {
            const dbChanged = dbId !== (artifact.db_id || "");
            const assistantChanged = assistantId !== initialAssistant;
            await invoke("update_artifact_collection", {
                request: {
                    id: artifact.id,
                    name: trimmedName,
                    icon: icon || null,
                    description: description.trim(),
                    tags: tags.trim(),
                    db_id: dbChanged ? dbId.trim() : null,
                    assistant_id: assistantChanged && assistantId !== "none" ? parseInt(assistantId, 10) : null,
                },
            });
            toast({ title: "已保存", description: `「${trimmedName}」已更新` });
            onUpdated();
        } catch (error) {
            toast({ title: "保存失败", description: String(error), variant: "destructive" });
        } finally {
            setSaving(false);
        }
    };

    const iconDisplay = artifact ? formatIconDisplay(icon || artifact.icon) : null;
    const infoRows: [string, ReactNode][] = artifact
        ? [
              [
                  "来源",
                  source ? (
                      <div className="flex flex-wrap items-center gap-2">
                          <span>原会话{source.version > 0 ? ` · v${source.version}` : ""}</span>
                          <Button
                              type="button"
                              variant="outline"
                              size="sm"
                              className="h-6 gap-1 px-2 text-xs"
                              onClick={() => onOpenSource(source)}
                          >
                              <MessageSquareShare className="size-3" />
                              打开原会话
                          </Button>
                      </div>
                  ) : (
                      <span className="text-muted-foreground">独立收藏</span>
                  ),
              ],
              ["使用次数", `${artifact.use_count} 次`],
              ["最近使用", formatDate(artifact.last_used_time)],
              ["收藏时间", formatDate(artifact.created_time)],
              [
                  "继续迭代",
                  <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      className="h-6 gap-1 px-2 text-xs"
                      onClick={() => onIterateNew(artifact)}
                  >
                      <MessageSquarePlus className="size-3" />
                      在新会话里修改
                  </Button>,
              ],
          ]
        : [];

    return (
        <Sheet open={Boolean(artifact)} onOpenChange={(open) => { if (!open && !saving) onClose(); }}>
            <SheetContent
                className="flex w-full flex-col gap-0 overflow-hidden p-0 sm:max-w-lg"
                onInteractOutside={(event) => {
                    if (isInsideEmojiPicker(event)) event.preventDefault();
                }}
                onPointerDownOutside={(event) => {
                    if (isInsideEmojiPicker(event)) event.preventDefault();
                }}
                data-aipp-slot="artifact-collection-detail-sheet"
            >
                {artifact && (
                    <>
                        <SheetHeader className="border-b border-border/60 px-6 pb-4 pt-6 text-left">
                            <div className="flex items-start gap-3.5 pr-6">
                                <div className="flex size-11 shrink-0 items-center justify-center overflow-hidden rounded-xl border border-border/60 bg-muted/50 text-xl">
                                    {iconDisplay?.isImage ? (
                                        <img src={iconDisplay.display} alt="" className="size-full object-cover" />
                                    ) : (
                                        <span className="leading-none">{iconDisplay?.display}</span>
                                    )}
                                </div>
                                <div className="min-w-0 flex-1">
                                    <div className="flex min-w-0 items-center gap-2">
                                        <SheetTitle className="truncate text-base font-semibold">{artifact.name}</SheetTitle>
                                        <CatalogTag>{formatTypeBadge(artifact.artifact_type)}</CatalogTag>
                                    </div>
                                    <SheetDescription className="mt-1 text-xs text-muted-foreground">
                                        使用 {artifact.use_count} 次 · 收藏于 {new Date(artifact.created_time).toLocaleDateString()}
                                    </SheetDescription>
                                </div>
                            </div>
                        </SheetHeader>

                        <div className="flex-1 space-y-6 overflow-y-auto px-6 py-5">
                            {update && (
                                <Notice
                                    tone="warn"
                                    icon={<RefreshCw className={cn(syncing && "animate-spin")} />}
                                    title={`原会话已有新版本 v${update.latest_version}`}
                                    actions={
                                        <>
                                            <Button
                                                type="button"
                                                size="sm"
                                                variant="outline"
                                                className="h-7 text-xs"
                                                disabled={syncing}
                                                onClick={() => onSyncUpdate(artifact)}
                                            >
                                                {syncing ? "正在更新…" : `更新到 v${update.latest_version}`}
                                            </Button>
                                            {source && (
                                                <Button
                                                    type="button"
                                                    size="sm"
                                                    variant="ghost"
                                                    className="h-7 text-xs"
                                                    onClick={() => onOpenSource(source)}
                                                >
                                                    查看原会话
                                                </Button>
                                            )}
                                        </>
                                    }
                                >
                                    当前收藏为 v{update.current_version}，可一键拉取最新代码。
                                </Notice>
                            )}

                            <section className="space-y-4">
                                <h4 className="text-sm font-medium">基本信息</h4>
                                <div className="space-y-3">
                                    <div className="space-y-1.5">
                                        <Label htmlFor="artifact-detail-icon" className="text-xs text-muted-foreground">
                                            图标
                                        </Label>
                                        <EmojiPicker
                                            value={icon}
                                            onChange={setIcon}
                                            className="focus:border-ring focus:ring-ring/20"
                                        />
                                    </div>
                                    <div className="space-y-1.5">
                                        <Label htmlFor="artifact-detail-name" className="text-xs text-muted-foreground">
                                            名称
                                        </Label>
                                        <Input
                                            id="artifact-detail-name"
                                            value={name}
                                            onChange={(event) => setName(event.target.value)}
                                            placeholder="输入 Artifact 名称"
                                        />
                                    </div>
                                    <div className="space-y-1.5">
                                        <Label htmlFor="artifact-detail-desc" className="text-xs text-muted-foreground">
                                            描述
                                        </Label>
                                        <Textarea
                                            id="artifact-detail-desc"
                                            rows={3}
                                            value={description}
                                            onChange={(event) => setDescription(event.target.value)}
                                            placeholder="描述这个小工具的用途或特点…"
                                            className="resize-none"
                                        />
                                    </div>
                                    <div className="space-y-1.5">
                                        <Label htmlFor="artifact-detail-tags" className="text-xs text-muted-foreground">
                                            标签
                                        </Label>
                                        <Input
                                            id="artifact-detail-tags"
                                            value={tags}
                                            onChange={(event) => setTags(event.target.value)}
                                            placeholder="逗号分隔多个标签，如：效率, 图表"
                                        />
                                    </div>
                                </div>
                            </section>

                            <section className="space-y-3">
                                <h4 className="text-sm font-medium">运行时绑定</h4>
                                <div className="space-y-3 rounded-lg border border-border/80 bg-muted/20 p-3.5">
                                    <div className="space-y-1.5">
                                        <Label htmlFor="artifact-detail-db" className="flex items-center gap-1.5 text-xs text-muted-foreground">
                                            <Database className="size-3.5" />
                                            数据库标识
                                        </Label>
                                        <div className="flex gap-2">
                                            <Input
                                                id="artifact-detail-db"
                                                value={dbId}
                                                onChange={(event) => setDbId(normalizeDbId(event.target.value))}
                                                placeholder="未绑定（如 artifact-xxxx）"
                                                className="h-8 bg-background text-xs"
                                            />
                                            <Button
                                                type="button"
                                                variant="outline"
                                                size="sm"
                                                className="h-8 shrink-0 px-2.5 text-xs"
                                                onClick={() => setDbId(generateRandomDbId())}
                                            >
                                                随机
                                            </Button>
                                        </div>
                                    </div>
                                    <div className="space-y-1.5">
                                        <Label className="flex items-center gap-1.5 text-xs text-muted-foreground">
                                            <Bot className="size-3.5" />
                                            关联助手
                                        </Label>
                                        <Select value={assistantId} onValueChange={setAssistantId}>
                                            <SelectTrigger className="h-8 w-full bg-background text-xs">
                                                <SelectValue placeholder="不关联助手" />
                                            </SelectTrigger>
                                            <SelectContent>
                                                <SelectItem value="none">不关联助手</SelectItem>
                                                {assistants.map((assistant) => (
                                                    <SelectItem key={assistant.id} value={String(assistant.id)}>
                                                        <span className="flex items-center gap-2">
                                                            <span>{assistant.icon}</span>
                                                            <span>{assistant.name}</span>
                                                        </span>
                                                    </SelectItem>
                                                ))}
                                            </SelectContent>
                                        </Select>
                                    </div>
                                </div>
                            </section>

                            <InfoList title="来源与信息" rows={infoRows} />
                        </div>

                        <div className="flex items-center justify-between gap-2 border-t border-border/60 bg-background px-6 py-3">
                            <Button
                                type="button"
                                variant="ghost"
                                size="sm"
                                className="gap-1.5 text-destructive hover:bg-destructive/10 hover:text-destructive"
                                onClick={() => onRequestDelete(artifact)}
                            >
                                <Trash2 className="size-3.5" />
                                删除
                            </Button>
                            <div className="flex items-center gap-2">
                                <Button
                                    type="button"
                                    variant="outline"
                                    size="sm"
                                    disabled={!isDirty || saving}
                                    onClick={() => void handleSave()}
                                >
                                    {saving ? "保存中…" : "保存修改"}
                                </Button>
                                <Button
                                    type="button"
                                    size="sm"
                                    className="gap-1.5"
                                    onClick={() => onOpenArtifact(artifact)}
                                >
                                    <ExternalLink className="size-3.5" />
                                    打开
                                </Button>
                            </div>
                        </div>
                    </>
                )}
            </SheetContent>
        </Sheet>
    );
}
