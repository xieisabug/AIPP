import type { PluginSource } from "../apps/AgentPluginsConfig";

/** helper `/api/v2`（AIPP-helper src/worker/v2.ts）的卡片与首页结构。 */
export type StoreKind = "app" | "pack" | "skill";
export type StoreTab = "apps" | "skills";
export type StoreSort = "recommended" | "newest";

export interface StoreCard {
    id: string;
    /** app = 原生应用；pack = 能力包（含连接时合并成应用卡，纯技能包在技能标签页）；skill = 官方技能。 */
    kind: StoreKind;
    tab: StoreTab;
    name: string;
    publisher: string;
    description: string;
    examples?: string[];
    /** 目录收录时的安装目录及中文用途，实际安装仍读取归档。 */
    skill_contents?: Record<string, string>;
    icon: string | null;
    icon_dark: string | null;
    source: PluginSource | null;
    /** 6 组分类 id：productivity / development / creative / research / commerce / other。 */
    category: string;
    featured_rank: number | null;
    /** YYYY-MM-DD */
    published_at: string | null;
    skill_count: number;
    connector_count: number;
    /** 能力包为包版本（仅展示）；应用为应用目录版本；官方技能为日期版本。 */
    version: string | null;
    /**
     * 能力包（或应用背后能力包）的安装摘要，和本机安装回执的 `preview.digest` 比较判断有无更新；
     * 官方技能为 null。旧版 helper 不返回此字段。
     */
    digest?: string | null;
}

export interface StoreFeatured {
    type: string;
    eyebrow: string;
    title: string;
    tagline: string;
    /** 例：「2 个连接 · 6 个技能」「官方技能」。 */
    includes: string;
    icons: string[];
    item: StoreCard;
}

export interface StoreTopic {
    id: string;
    title: string;
    icons: string[];
    target: { tab: StoreTab; category?: string; sort?: StoreSort };
}

export interface StoreCategory { id: string; name: string; total: number }

export interface StoreHome {
    schema_version: 2;
    version: string;
    featured: StoreFeatured[];
    topics: StoreTopic[];
    rankings: Record<StoreTab, Record<StoreSort, StoreCard[]>>;
    tabs: Record<StoreTab, { total: number; categories: StoreCategory[] }>;
}

export interface StorePage {
    version: string;
    items: StoreCard[];
    total: number;
    next_cursor: number | null;
}

/** `fetch_store_home` / `fetch_store_page` 的返回。 */
export type StoreResponse<T> = { data: T; etag: string | null } | { unchanged: true } | { changed: true };
