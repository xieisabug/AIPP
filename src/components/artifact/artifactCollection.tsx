import { formatIconDisplay } from "@/utils/emojiUtils";
import { cn } from "@/utils/utils";
import { previewTypeLabel, type ArtifactPreviewType } from "./artifactRuntime";

/** 合集里的一条收藏（`get_artifacts_collection` 返回的行，不含代码）。 */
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

/** 从会话收藏时记下的来源：可以回到原会话继续修改。 */
export interface CollectionSource {
    conversation_id: number;
    artifact_key: string;
    version: number;
}

/** 原会话里已有比收藏更新的版本。 */
export interface CollectionSourceUpdate {
    id: number;
    current_version: number;
    latest_version: number;
}

export function parseCollectionSource(raw?: string | null): CollectionSource | null {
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

/** 类型显示名；未知类型原样显示。 */
export function artifactTypeLabel(type: string): string {
    return previewTypeLabel(type as ArtifactPreviewType) || type;
}

/** SQLite `CURRENT_TIMESTAMP` 是不带时区的 UTC 文本，按 UTC 解析。 */
export function formatCollectionTime(raw?: string | null): string {
    if (!raw) return "—";
    const iso = /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/.test(raw) ? `${raw.replace(" ", "T")}Z` : raw;
    const date = new Date(iso);
    if (Number.isNaN(date.getTime())) return raw;
    return date.toLocaleString(undefined, { year: "numeric", month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" });
}

/** 收藏图标：emoji 或图片，统一放在圆角方块里。尺寸与字号由 className 决定。 */
export function ArtifactIconTile({ icon, className }: { icon: string; className?: string }) {
    const display = formatIconDisplay(icon || "📦");
    return (
        <span
            aria-hidden="true"
            className={cn(
                "flex shrink-0 items-center justify-center overflow-hidden rounded-lg border border-border bg-muted/50 leading-none",
                className,
            )}
            data-aipp-slot="artifact-icon-tile"
        >
            {display.isImage ? <img src={display.display} alt="" className="size-full object-cover" /> : display.display}
        </span>
    );
}
