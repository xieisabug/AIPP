import { useEffect, useRef, useState, type ReactNode } from 'react';
import { ChevronRight, Loader2, RefreshCw } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Skeleton } from '@/components/ui/skeleton';
import { cn } from '@/utils/utils';
import { catalogFallback } from './catalogFallbacks';
import AppIcon from '../apps/AppIcon';
import CapabilityCard, { CapabilityGrid, cardPresentation, type CardState } from './CapabilityCard';
import { useStoreHome, useStorePage } from './useStore';
import type { StoreCard, StoreFeatured, StoreHome, StoreSort, StoreTab, StoreTopic } from './storeTypes';

export const TAB_LABELS: Record<StoreTab, string> = { apps: '应用', skills: '技能' };
const TAB_HINTS: Record<StoreTab, string> = {
    apps: '应用把外部服务接进 AIPP，连接后助手可以使用它的工具。',
    skills: '技能是写给助手的做法和资料，安装后选择给哪些助手用。',
};
const SORT_LABELS: Record<StoreSort, string> = { recommended: '推荐', newest: '最新' };
const RANKING_LABELS: Record<StoreSort, string> = { recommended: '推荐榜', newest: '新上架' };

export interface StoreActions {
    stateOf: (card: StoreCard) => CardState;
    onOpen: (card: StoreCard) => void;
    /** 不传时主按钮也打开详情。 */
    onPrimary?: (card: StoreCard) => void;
}

export interface CapabilityStoreHomeProps extends StoreActions {
    /** 搜索中、从助手进入或有弹窗时暂停轮播。 */
    paused?: boolean;
    choosing?: boolean;
    /** 可见的标签页；技能管理不可用时只剩应用。 */
    tabs?: StoreTab[];
    /** 深链接指定的标签页：打开时选中并滚到标签页区。 */
    initialTab?: StoreTab;
}

interface TabView { tab: StoreTab; category?: string; sort: StoreSort }

export const categoryNameOf = (home: StoreHome | undefined, card: StoreCard) =>
    home?.tabs[card.tab]?.categories.find(group => group.id === card.category)?.name;

/** 分段切换：普通按钮 + aria-pressed（不用 ToggleGroup，避免和 Tooltip 抢 data-state）。 */
function Segmented<T extends string>({ value, options, onChange, label }: { value: T; options: [T, ReactNode][]; onChange: (value: T) => void; label: string }) {
    return <div role="group" aria-label={label} data-slot="tabs-list" className="inline-flex shrink-0 rounded-lg border p-0.5 text-xs">
        {options.map(([key, text]) => <button key={key} type="button" data-slot="tabs-trigger" data-state={value === key ? "active" : "inactive"} aria-pressed={value === key} onClick={() => onChange(key)}
            className={cn('rounded-md px-2.5 py-1 transition-colors', value === key ? 'bg-muted font-medium text-foreground' : 'text-muted-foreground hover:text-foreground')}>{text}</button>)}
    </div>;
}

const featuredScenes = new Map([
    ['papercraft', 'papercraft.webp'],
    ['notion', 'notion.webp'],
    ['plugins/superpowers', 'superpowers.png'],
    ['aipp-skills', 'aipp-skills.webp'],
]);

export function FeaturedCarousel({ slides, paused = false, stateOf, onOpen, onPrimary }: StoreActions & { slides: StoreFeatured[]; paused?: boolean }) {
    const [index, setIndex] = useState(0);
    const [held, setHeld] = useState(false);
    const count = slides.length;
    // index 在依赖里：手动切换后重新计时。
    useEffect(() => {
        if (paused || held || count < 2) return;
        const timer = window.setTimeout(() => setIndex(current => (current + 1) % count), 6000);
        return () => window.clearTimeout(timer);
    }, [paused, held, count, index]);
    if (!count) return null;
    const slide = slides[Math.min(index, count - 1)];
    const scene = featuredScenes.get(slide.item.id);
    const skills = slide.item.skill_contents ?? catalogFallback(slide.item.id)?.skill_contents;
    const includes = slide.item.kind === 'skill' && skills && Object.keys(skills).length > 1
        ? `${Object.keys(skills).length} 个技能` : slide.includes;
    const { action } = cardPresentation(slide.item, stateOf(slide.item));
    return <section aria-roledescription="carousel" aria-label="精选" data-aipp-slot="capability-featured"
        onMouseEnter={() => setHeld(true)} onMouseLeave={() => setHeld(false)}
        onFocus={() => setHeld(true)} onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setHeld(false); }}>
        <div className="flex flex-col gap-6 rounded-2xl border bg-muted/30 px-6 py-4 sm:flex-row sm:items-center" aria-roledescription="slide" aria-label={`${index + 1} / ${count}`}>
            <div key={slide.item.id} aria-hidden className="grid h-[170px] w-56 max-w-full shrink-0 place-items-center overflow-hidden rounded-xl bg-muted bg-cover bg-center shadow-xs ring-1 ring-black/10 motion-safe:animate-in motion-safe:fade-in"
                style={scene ? { backgroundImage: `url(/capabilities/scenes/${scene})` } : undefined}>
                <span className="rounded-2xl bg-white shadow-[0_4px_18px_#0004] ring-4 ring-white/75">
                    <AppIcon size="xl" official={slide.item} catalogId={slide.item.id} />
                </span>
            </div>
            <div className="min-w-0 flex-1 space-y-2">
                {slide.eyebrow && <p className="text-xs text-muted-foreground">{slide.eyebrow}</p>}
                <h3 className="text-xl font-semibold">{slide.title}</h3>
                {slide.tagline && <p className="line-clamp-2 text-sm text-muted-foreground">{slide.tagline}</p>}
                {includes && <p className="text-xs text-muted-foreground">{includes}</p>}
                <div className="flex flex-wrap gap-2 pt-2">
                    <Button size="sm" variant={action.style === 'primary' ? 'default' : 'outline'} disabled={action.disabled} onClick={() => (onPrimary ?? onOpen)(slide.item)}>{action.label}</Button>
                    <Button size="sm" variant="ghost" onClick={() => onOpen(slide.item)}>详情</Button>
                </div>
            </div>
        </div>
        {count > 1 && <div className="mt-3 flex justify-center gap-1.5">
            {slides.map((item, i) => <button key={`${item.item.id}-${i}`} type="button" aria-label={`第 ${i + 1} 张：${item.title}`} aria-current={i === index}
                onClick={() => setIndex(i)}
                className={cn('h-1.5 rounded-full transition-all', i === index ? 'w-4 bg-foreground' : 'w-1.5 bg-muted-foreground/40 hover:bg-muted-foreground')} />)}
        </div>}
    </section>;
}

export function TopicRow({ topics, home, onSelect }: { topics: StoreTopic[]; home?: StoreHome; onSelect: (topic: StoreTopic) => void }) {
    if (!topics.length) return null;
    return <div className="grid gap-3 sm:grid-cols-3">
        {topics.map(topic => {
            const category = topic.target.category && home?.tabs[topic.target.tab]?.categories.find(group => group.id === topic.target.category)?.name;
            return <button key={topic.id} type="button" onClick={() => onSelect(topic)}
                className="flex min-w-0 cursor-pointer flex-col gap-3 rounded-xl border p-4 text-left transition hover:border-foreground/25 hover:bg-muted/40 hover:shadow-sm">
                <span className="flex -space-x-2" aria-hidden>{topic.icons.slice(0, 4).map((icon, i) => <span key={`${icon}-${i}`} className="rounded-lg ring-2 ring-background"><AppIcon size="sm" icon={icon} /></span>)}</span>
                <span className="min-w-0">
                    <span className="block truncate text-xs text-muted-foreground">{[TAB_LABELS[topic.target.tab], category].filter(Boolean).join(' · ')}</span>
                    <span className="mt-0.5 block truncate font-medium">{topic.title}</span>
                </span>
            </button>;
        })}
    </div>;
}

export function Rankings({ home, tabs, stateOf, onOpen, onPrimary, onJump }: StoreActions & { home: StoreHome; tabs: StoreTab[]; onJump: (tab: StoreTab, sort: StoreSort) => void }) {
    const [sort, setSort] = useState<StoreSort>('recommended');
    return <section className="space-y-3">
        <div className="flex items-center justify-between gap-3">
            <h3 className="text-sm font-medium">排行榜</h3>
            <Segmented label="排行榜排序" value={sort} onChange={setSort} options={(['recommended', 'newest'] as StoreSort[]).map(key => [key, RANKING_LABELS[key]])} />
        </div>
        <div className={cn('grid gap-3', tabs.length > 1 && 'md:grid-cols-2')}>
            {tabs.map(tab => {
                const rows = home.rankings[tab]?.[sort] ?? [];
                return <div key={tab} className="min-w-0 rounded-xl border p-2" data-ranking={tab}>
                    <button type="button" onClick={() => onJump(tab, sort)}
                        className="flex w-full items-center gap-1 rounded-md px-2 py-1.5 text-left text-sm font-medium hover:bg-muted">
                        {TAB_LABELS[tab]}<ChevronRight className="h-3.5 w-3.5 text-muted-foreground" />
                    </button>
                    {rows.length ? <ol key={sort} className="motion-safe:animate-in motion-safe:fade-in motion-safe:duration-200">{rows.map((card, i) => {
                        const { action } = cardPresentation(card, stateOf(card));
                        return <li key={card.id} className="relative flex items-center gap-3 rounded-md px-2 py-2 hover:bg-muted/40">
                            <button type="button" aria-label={`查看 ${card.name}`} onClick={() => onOpen(card)} className="absolute inset-0 rounded-md" />
                            <span className="pointer-events-none w-4 shrink-0 text-center text-xs tabular-nums text-muted-foreground">{i + 1}</span>
                            <span className="pointer-events-none"><AppIcon size="sm" official={card} catalogId={card.id} /></span>
                            <span className="pointer-events-none min-w-0 flex-1">
                                <span className="block truncate text-sm">{card.name}</span>
                                <span className="block truncate text-xs text-muted-foreground">{categoryNameOf(home, card) ?? card.publisher}</span>
                            </span>
                            <button type="button" disabled={action.disabled} onClick={() => (onPrimary ?? onOpen)(card)}
                                className={cn('relative z-10 h-7 shrink-0 rounded-md px-3 text-xs font-medium transition-colors',
                                    action.style === 'primary' ? 'border hover:bg-muted' : 'text-muted-foreground hover:text-foreground')}>{action.label}</button>
                        </li>;
                    })}</ol> : <p className="px-2 py-6 text-center text-xs text-muted-foreground">还没有内容</p>}
                </div>;
            })}
        </div>
    </section>;
}

export function StoreTabsSection({ home, generation, view, tabs, onViewChange, onCatalogChanged, stateOf, onOpen, onPrimary }: StoreActions & {
    home: StoreHome; generation?: number; view: TabView; tabs: StoreTab[]; onViewChange: (view: TabView) => void; onCatalogChanged: () => void;
}) {
    const page = useStorePage({ tab: view.tab, category: view.category, sort: view.sort, version: home.version, generation, onCatalogChanged });
    const categories = home.tabs[view.tab]?.categories ?? [];
    return <section className="space-y-4">
        <div className="flex flex-wrap items-end justify-between gap-3 border-b">
            <div role="tablist" aria-label="能力类型" className="flex gap-5">
                {tabs.map(tab => <button key={tab} type="button" role="tab" aria-selected={view.tab === tab}
                    onClick={() => onViewChange({ tab, sort: view.sort })}
                    className={cn('-mb-px border-b-2 pb-2 text-sm transition-colors', view.tab === tab ? 'border-foreground font-medium' : 'border-transparent text-muted-foreground hover:text-foreground')}>
                    {TAB_LABELS[tab]}<span className="ml-1 text-xs font-normal text-muted-foreground">{home.tabs[tab]?.total ?? 0}</span>
                </button>)}
            </div>
            <div className="pb-2"><Segmented label="排序" value={view.sort} onChange={sort => onViewChange({ ...view, sort })}
                options={(['recommended', 'newest'] as StoreSort[]).map(key => [key, SORT_LABELS[key]])} /></div>
        </div>
        <div className="space-y-2">
            <div className="flex flex-wrap gap-1.5" role="group" aria-label="分类">
                {[{ id: undefined as string | undefined, name: '全部' }, ...categories].map(group => <button key={group.id ?? 'all'} type="button" aria-pressed={view.category === group.id}
                    onClick={() => onViewChange({ ...view, category: group.id })}
                    className={cn('rounded-full border px-3 py-1 text-xs transition-colors', view.category === group.id ? 'border-foreground bg-foreground text-background' : 'text-muted-foreground hover:text-foreground')}>{group.name}</button>)}
            </div>
            <p className="text-xs text-muted-foreground">{TAB_HINTS[view.tab]}</p>
        </div>
        {page.error && !page.items.length
            ? <div className="flex flex-col items-center gap-3 rounded-xl border border-dashed py-10 text-sm text-muted-foreground">
                <p>{page.error}</p><Button size="sm" variant="outline" onClick={page.retry}><RefreshCw className="h-4 w-4" />重试</Button>
            </div>
            : page.loading && !page.items.length
                ? <CapabilityGrid>{[0, 1, 2].map(i => <Skeleton key={i} className="h-40 rounded-xl" />)}</CapabilityGrid>
                : page.items.length
                    ? <div aria-busy={page.replacing} inert={page.replacing}
                        className={cn('motion-safe:transition-opacity motion-safe:duration-200', page.replacing && 'opacity-40')}>
                        <CapabilityGrid>{page.items.map(card => <CapabilityCard key={card.id} card={card} state={stateOf(card)} categoryName={categoryNameOf(home, card)}
                            onOpen={() => onOpen(card)} onPrimary={onPrimary && (() => onPrimary(card))} />)}</CapabilityGrid>
                    </div>
                    : <p className="rounded-xl border border-dashed py-10 text-center text-sm text-muted-foreground">这个分类下还没有内容</p>}
        {page.more && <div className="flex justify-center">
            <Button size="sm" variant="outline" disabled={page.loading} onClick={page.more}>{page.loading && <Loader2 className="h-4 w-4 animate-spin" />}加载更多</Button>
        </div>}
        {page.error && page.items.length > 0 && <p className="text-center text-xs text-destructive">{page.error}</p>}
    </section>;
}

/** 设计稿 §4.2「发现」首页：精选轮播 → 专题卡 → 排行榜 → 类型标签页。 */
export default function CapabilityStoreHome({ paused = false, choosing = false, tabs = ['apps', 'skills'], initialTab, stateOf, onOpen, onPrimary }: CapabilityStoreHomeProps) {
    const { home, error, loading, reload, generation } = useStoreHome();
    const [view, setView] = useState<TabView>({ tab: initialTab && tabs.includes(initialTab) ? initialTab : tabs[0], sort: 'recommended' });
    const tabsRef = useRef<HTMLDivElement>(null);
    const actions = { stateOf, onOpen, onPrimary };
    // 深链接指定了标签页（如旧「应用与工具」入口）：首页数据到了以后滚到标签页区。
    const scrolledToInitial = useRef(false);
    useEffect(() => {
        if (choosing || !initialTab || !home || scrolledToInitial.current) return;
        scrolledToInitial.current = true;
        tabsRef.current?.scrollIntoView?.({ block: 'start' });
    }, [choosing, initialTab, home]);

    const jump = (next: TabView) => {
        setView(next);
        tabsRef.current?.scrollIntoView?.({ behavior: 'smooth', block: 'start' });
    };

    if (!home) {
        return error && !loading
            ? <div className="flex flex-col items-center gap-3 rounded-xl border border-dashed py-16 text-sm text-muted-foreground">
                <p>能力目录加载失败：{error}</p>
                <Button size="sm" variant="outline" onClick={() => void reload()}><RefreshCw className="h-4 w-4" />重试</Button>
            </div>
            : <div className="space-y-6" aria-busy><Skeleton className="h-44 rounded-2xl" /><div className="grid gap-3 sm:grid-cols-3">{[0, 1, 2].map(i => <Skeleton key={i} className="h-24 rounded-xl" />)}</div></div>;
    }

    const featured = home.featured.filter(slide => tabs.includes(slide.item.tab));
    const topics = home.topics.filter(topic => tabs.includes(topic.target.tab));
    return <div className="space-y-8" data-aipp-slot="capability-store-home">
        {!choosing && <>
            <FeaturedCarousel slides={featured} paused={paused} {...actions} />
            <TopicRow topics={topics} home={home} onSelect={topic => jump({ tab: topic.target.tab, category: topic.target.category, sort: topic.target.sort ?? 'recommended' })} />
            <Rankings home={home} tabs={tabs} {...actions} onJump={(tab, sort) => jump({ tab, sort })} />
        </>}
        <div ref={tabsRef} className="scroll-mt-4">
            <StoreTabsSection home={home} generation={generation} view={tabs.includes(view.tab) ? view : { tab: tabs[0], sort: view.sort }} tabs={tabs}
                onViewChange={setView} onCatalogChanged={() => void reload()} {...actions} />
        </div>
    </div>;
}
