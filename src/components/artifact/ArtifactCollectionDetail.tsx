import { useEffect, useMemo, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
    Bot,
    Database,
    ExternalLink,
    MessageSquarePlus,
    MessageSquareShare,
    MoreHorizontal,
    RefreshCw,
    Trash2,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import EmojiPicker from "@/components/ui/emoji-picker";
import { CatalogTag } from "@/components/config/catalog/CatalogCard";
import { Notice } from "@/components/config/catalog/DetailParts";
import { ConfigSaveFooter } from "@/components/common/ConfigSaveFooter";
import { generateRandomDbId, normalizeDbId } from "@/utils/artifactConfig";
import { cn } from "@/utils/utils";
import type { AssistantBasicInfo } from "@/data/ArtifactCollection";
import {
    ArtifactIconTile,
    artifactTypeLabel,
    formatCollectionTime,
    type ArtifactCollectionRecord,
    type CollectionSource,
    type CollectionSourceUpdate,
} from "./artifactCollection";

interface ArtifactCollectionDetailProps {
    artifact: ArtifactCollectionRecord;
    source: CollectionSource | null;
    update: CollectionSourceUpdate | null;
    syncing: boolean;
    assistants: AssistantBasicInfo[];
    onSaved: () => void;
    onOpen: () => void;
    onOpenSource: (source: CollectionSource) => void;
    onIterateNew: () => void;
    onSyncUpdate: () => void;
    onDelete: () => void;
}

interface FormValues {
    name: string;
    icon: string;
    description: string;
    tags: string;
    dbId: string;
    assistantId: string;
}

function valuesOf(artifact: ArtifactCollectionRecord): FormValues {
    return {
        name: artifact.name || "",
        icon: artifact.icon || "",
        description: artifact.description || "",
        tags: artifact.tags || "",
        dbId: artifact.db_id || "",
        assistantId: typeof artifact.assistant_id === "number" ? String(artifact.assistant_id) : "none",
    };
}

function Section({ title, children, slot }: { title: string; children: ReactNode; slot: string }) {
    return (
        <section className="space-y-4 rounded-lg border border-border p-5" data-aipp-slot={slot}>
            <h3 className="text-sm font-medium">{title}</h3>
            {children}
        </section>
    );
}

function Field({ label, htmlFor, icon, children }: { label: string; htmlFor?: string; icon?: ReactNode; children: ReactNode }) {
    return (
        <div className="space-y-1.5">
            <Label htmlFor={htmlFor} className="flex items-center gap-1.5 text-xs text-muted-foreground [&_svg]:size-3.5">
                {icon}
                {label}
            </Label>
            {children}
        </div>
    );
}

/**
 * Artifact 管理窗口右侧详情：概览、操作、可编辑信息与运行时绑定。
 * 表单以保存后的数据为基准判断是否有改动；外部刷新后基准随之更新。
 */
export default function ArtifactCollectionDetail({
    artifact,
    source,
    update,
    syncing,
    assistants,
    onSaved,
    onOpen,
    onOpenSource,
    onIterateNew,
    onSyncUpdate,
    onDelete,
}: ArtifactCollectionDetailProps) {
    const baseline = useMemo(() => valuesOf(artifact), [artifact]);
    const [values, setValues] = useState<FormValues>(baseline);
    const [saving, setSaving] = useState(false);

    useEffect(() => setValues(baseline), [baseline]);

    const set = <K extends keyof FormValues>(key: K, value: FormValues[K]) =>
        setValues((current) => ({ ...current, [key]: value }));
    const isDirty = (Object.keys(baseline) as (keyof FormValues)[]).some((key) => values[key] !== baseline[key]);

    const handleSave = async () => {
        const name = values.name.trim();
        if (!name) {
            toast.error("名称不能为空");
            return;
        }
        setSaving(true);
        try {
            const dbChanged = values.dbId !== baseline.dbId;
            const assistantChanged = values.assistantId !== baseline.assistantId;
            await invoke("update_artifact_collection", {
                request: {
                    id: artifact.id,
                    name,
                    icon: values.icon || null,
                    description: values.description.trim(),
                    tags: values.tags.trim(),
                    db_id: dbChanged ? values.dbId.trim() : null,
                    assistant_id: assistantChanged && values.assistantId !== "none" ? parseInt(values.assistantId, 10) : null,
                },
            });
            toast.success(`「${name}」已保存`);
            onSaved();
        } catch (error) {
            toast.error(`保存「${name}」失败：${String(error)}`);
        } finally {
            setSaving(false);
        }
    };

    const meta: [string, ReactNode][] = [
        ["来源", source ? `原会话${source.version > 0 ? ` · v${source.version}` : ""}` : "独立收藏"],
        ["使用次数", `${artifact.use_count} 次`],
        ["最近使用", formatCollectionTime(artifact.last_used_time)],
        ["收藏时间", formatCollectionTime(artifact.created_time)],
    ];

    return (
        <div className="space-y-4" data-aipp-slot="artifact-collection-detail">
            <section className="space-y-5 rounded-lg border border-border p-5" data-aipp-slot="artifact-collection-overview">
                <div className="flex flex-wrap items-start gap-4">
                    <ArtifactIconTile icon={values.icon || artifact.icon} className="size-12 rounded-xl text-2xl" />
                    <div className="min-w-0 flex-1 pt-0.5">
                        <div className="flex min-w-0 items-center gap-2">
                            <h2 className="truncate text-lg font-semibold">{artifact.name}</h2>
                            <CatalogTag>{artifactTypeLabel(artifact.artifact_type)}</CatalogTag>
                        </div>
                        <p className="mt-1 line-clamp-2 text-sm text-muted-foreground">
                            {artifact.description || "暂无描述"}
                        </p>
                    </div>
                    <div className="flex shrink-0 items-center gap-2">
                        {source ? (
                            <Button variant="outline" size="sm" onClick={() => onOpenSource(source)}>
                                <MessageSquareShare className="size-3.5" />
                                回到原会话
                            </Button>
                        ) : (
                            <Button variant="outline" size="sm" onClick={onIterateNew}>
                                <MessageSquarePlus className="size-3.5" />
                                在新会话里修改
                            </Button>
                        )}
                        <Button size="sm" onClick={onOpen}>
                            <ExternalLink className="size-3.5" />
                            打开
                        </Button>
                        <DropdownMenu>
                            <DropdownMenuTrigger asChild>
                                <Button variant="ghost" size="icon" className="size-8" aria-label="更多操作">
                                    <MoreHorizontal className="size-4" />
                                </Button>
                            </DropdownMenuTrigger>
                            <DropdownMenuContent align="end">
                                {source && (
                                    <>
                                        <DropdownMenuItem onSelect={onIterateNew}>
                                            <MessageSquarePlus className="size-4" />
                                            在新会话里修改
                                        </DropdownMenuItem>
                                        <DropdownMenuSeparator />
                                    </>
                                )}
                                <DropdownMenuItem variant="destructive" onSelect={onDelete}>
                                    <Trash2 className="size-4" />
                                    删除
                                </DropdownMenuItem>
                            </DropdownMenuContent>
                        </DropdownMenu>
                    </div>
                </div>

                {update && (
                    <Notice
                        tone="warn"
                        icon={<RefreshCw className={cn(syncing && "animate-spin")} />}
                        title={`原会话已有新版本 v${update.latest_version}`}
                        actions={
                            <Button size="sm" variant="outline" className="h-7 text-xs" disabled={syncing} onClick={onSyncUpdate}>
                                {syncing ? "正在更新…" : `更新到 v${update.latest_version}`}
                            </Button>
                        }
                    >
                        当前收藏的是 v{update.current_version}，更新后会替换为原会话里的最新代码。
                    </Notice>
                )}

                <dl className="grid grid-cols-2 gap-x-6 gap-y-3 md:grid-cols-4" data-aipp-slot="artifact-collection-meta">
                    {meta.map(([term, value]) => (
                        <div key={term} className="min-w-0 space-y-1">
                            <dt className="text-xs text-muted-foreground">{term}</dt>
                            <dd className="truncate text-sm">{value}</dd>
                        </div>
                    ))}
                </dl>
            </section>

            <Section title="基本信息" slot="artifact-collection-basic">
                <div className="grid gap-4 sm:grid-cols-[auto_1fr]">
                    <Field label="图标">
                        <EmojiPicker value={values.icon} onChange={(icon) => set("icon", icon)} />
                    </Field>
                    <Field label="名称" htmlFor="artifact-detail-name">
                        <Input
                            id="artifact-detail-name"
                            value={values.name}
                            onChange={(event) => set("name", event.target.value)}
                            placeholder="输入 Artifact 名称"
                        />
                    </Field>
                </div>
                <Field label="描述" htmlFor="artifact-detail-desc">
                    <Textarea
                        id="artifact-detail-desc"
                        rows={3}
                        value={values.description}
                        onChange={(event) => set("description", event.target.value)}
                        placeholder="描述这个 Artifact 的用途"
                        className="resize-none"
                    />
                </Field>
                <Field label="标签" htmlFor="artifact-detail-tags">
                    <Input
                        id="artifact-detail-tags"
                        value={values.tags}
                        onChange={(event) => set("tags", event.target.value)}
                        placeholder="逗号分隔多个标签，如：效率, 图表"
                    />
                </Field>
            </Section>

            <Section title="运行时绑定" slot="artifact-collection-runtime">
                <div className="grid gap-4 md:grid-cols-2">
                    <Field label="数据库标识" htmlFor="artifact-detail-db" icon={<Database />}>
                        <div className="flex gap-2">
                            <Input
                                id="artifact-detail-db"
                                value={values.dbId}
                                onChange={(event) => set("dbId", normalizeDbId(event.target.value))}
                                placeholder="未绑定（如 artifact-xxxx）"
                            />
                            <Button type="button" variant="outline" className="shrink-0" onClick={() => set("dbId", generateRandomDbId())}>
                                随机
                            </Button>
                        </div>
                    </Field>
                    <Field label="关联助手" icon={<Bot />}>
                        <Select value={values.assistantId} onValueChange={(value) => set("assistantId", value)}>
                            <SelectTrigger className="w-full" aria-label="关联助手">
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
                    </Field>
                </div>
            </Section>

            <ConfigSaveFooter>
                <div className="flex items-center justify-end gap-2">
                    {isDirty && (
                        <Button type="button" variant="ghost" disabled={saving} onClick={() => setValues(baseline)}>
                            放弃修改
                        </Button>
                    )}
                    <Button type="button" disabled={!isDirty || saving} onClick={() => void handleSave()}>
                        {saving ? "保存中…" : "保存修改"}
                    </Button>
                </div>
            </ConfigSaveFooter>
        </div>
    );
}
