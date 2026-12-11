import { useCallback, useEffect, useState } from "react";
import { Loader2, RefreshCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import CapabilityCard, { CapabilityGrid } from "./CapabilityCard";
import { categoryNameOf, TAB_LABELS, type StoreActions } from "./CapabilityStoreHome";
import type { StoreHome, StoreTab } from "./storeTypes";
import { useStoreHome, useStorePage } from "./useStore";

type Report = (tab: StoreTab, total: number, settled: boolean) => void;

/** 设计稿 §4.1：搜索结果按类型分组，每组同样的卡片网格；都没有结果时给一句空状态。 */
export default function StoreSearchResults({ query, tabs, stateOf, onOpen, onPrimary }: StoreActions & { query: string; tabs: StoreTab[] }) {
    const { home, error, reload, generation } = useStoreHome();
    const [debounced, setDebounced] = useState(query.trim());
    useEffect(() => {
        const timer = setTimeout(() => setDebounced(query.trim()), 250);
        return () => clearTimeout(timer);
    }, [query]);

    const [results, setResults] = useState<Partial<Record<StoreTab, { total: number; settled: boolean }>>>({});
    const report = useCallback<Report>((tab, total, settled) => setResults((old) =>
        old[tab]?.total === total && old[tab]?.settled === settled ? old : { ...old, [tab]: { total, settled } }), []);
    const empty = tabs.every((tab) => results[tab]?.settled && results[tab]?.total === 0);

    if (!home && error) {
        return <div className="flex flex-col items-center gap-3 rounded-xl border border-dashed py-12 text-sm text-muted-foreground">
            <p>能力目录加载失败：{error}</p>
            <Button size="sm" variant="outline" onClick={() => void reload()}><RefreshCw className="h-4 w-4" />重试</Button>
        </div>;
    }
    return <div className="space-y-8" data-aipp-slot="capability-search">
        {tabs.map((tab) => <SearchGroup key={tab} tab={tab} query={debounced} home={home} generation={generation}
            onCatalogChanged={() => void reload()} report={report} stateOf={stateOf} onOpen={onOpen} onPrimary={onPrimary} />)}
        {empty && <p className="rounded-xl border border-dashed py-12 text-center text-sm text-muted-foreground">
            没有找到相关的{tabs.length > 1 ? "应用或技能" : "应用"}
        </p>}
    </div>;
}

function SearchGroup({ tab, query, home, generation, onCatalogChanged, report, stateOf, onOpen, onPrimary }: StoreActions & {
    tab: StoreTab; query: string; home?: StoreHome; generation: number; onCatalogChanged: () => void; report: Report;
}) {
    const page = useStorePage({ tab, sort: "recommended", query, version: home?.version, generation, onCatalogChanged });
    const settled = !!home && !page.loading && !page.error;
    useEffect(() => report(tab, page.total, settled), [report, tab, page.total, settled]);
    if (!page.items.length && !page.loading && !page.error) return null;
    return <section className="space-y-3">
        <h3 className="text-sm font-medium">{TAB_LABELS[tab]}<span className="ml-1.5 font-normal text-muted-foreground">{page.total}</span></h3>
        {page.error && <p role="alert" className="text-sm text-destructive">{page.error} <Button variant="link" size="sm" onClick={page.retry}>重试</Button></p>}
        {page.items.length > 0 && <CapabilityGrid>{page.items.map((card) => <CapabilityCard key={card.id} card={card} state={stateOf(card)}
            categoryName={categoryNameOf(home, card)} onOpen={() => onOpen(card)} onPrimary={onPrimary && (() => onPrimary(card))} />)}</CapabilityGrid>}
        {page.loading && <p role="status" className="flex items-center gap-2 text-sm text-muted-foreground"><Loader2 className="h-4 w-4 animate-spin" />正在搜索…</p>}
        {page.more && !page.loading && <div className="flex justify-center"><Button size="sm" variant="outline" onClick={page.more}>加载更多</Button></div>}
    </section>;
}
