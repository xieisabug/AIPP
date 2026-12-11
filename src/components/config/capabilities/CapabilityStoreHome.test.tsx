import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { invoke } from '@tauri-apps/api/core';
import CapabilityStoreHome, { FeaturedCarousel } from './CapabilityStoreHome';
import { resetStoreHomeCache } from './useStore';
import type { StoreCard, StoreFeatured, StoreHome } from './storeTypes';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

const card = (id: string, tab: 'apps' | 'skills', extra: Partial<StoreCard> = {}): StoreCard => ({
    id, kind: tab === 'apps' ? 'app' : 'skill', tab, name: id, publisher: 'Acme', description: `${id} 简介`, icon: null, icon_dark: null, source: null,
    category: 'productivity', featured_rank: 1, published_at: '2026-12-01', skill_count: 0, connector_count: 0, version: '1', ...extra,
});

const notion = card('Notion', 'apps');
const github = card('GitHub', 'apps', { category: 'development' });
const pdf = card('PDF 处理', 'skills');
const fresh = card('新技能', 'skills');
const slide = (item: StoreCard, title: string): StoreFeatured => ({ type: 'app', eyebrow: '精选', title, tagline: `${title} 说明`, includes: '', icons: [], item });

const home: StoreHome = {
    schema_version: 2, version: 'v-1',
    featured: [slide(notion, '把笔记接进来'), slide(pdf, '处理 PDF')],
    topics: [{ id: 'dev', title: '开发者工具箱', icons: [], target: { tab: 'apps', category: 'development', sort: 'newest' } }],
    rankings: { apps: { recommended: [notion, github], newest: [github] }, skills: { recommended: [pdf], newest: [fresh] } },
    tabs: {
        apps: { total: 2, categories: [{ id: 'productivity', name: '效率与协作', total: 1 }, { id: 'development', name: '开发工具', total: 1 }] },
        skills: { total: 2, categories: [{ id: 'productivity', name: '效率与协作', total: 2 }] },
    },
};

const actions = () => ({ stateOf: () => ({ phase: 'available' as const }), onOpen: vi.fn(), onPrimary: vi.fn() });

function mockStore(pages: (args: Record<string, unknown>) => StoreCard[] = () => [notion, github]) {
    vi.mocked(invoke).mockImplementation(async (command, args) => {
        if (command === 'fetch_store_home') return { data: home, etag: 'e1' };
        if (command === 'fetch_store_page') {
            const items = pages(args as Record<string, unknown>);
            return { data: { version: 'v-1', items, total: items.length, next_cursor: null }, etag: null };
        }
        throw new Error(`Unexpected command: ${command}`);
    });
}

const pageCalls = () => vi.mocked(invoke).mock.calls.filter(([command]) => command === 'fetch_store_page').map(([, args]) => args as Record<string, unknown>);

describe('CapabilityStoreHome', () => {
    beforeEach(() => { vi.clearAllMocks(); resetStoreHomeCache(); });

    it('should render featured, topics, rankings and the apps tab from the home data', async () => {
        mockStore();
        render(<CapabilityStoreHome {...actions()} />);
        expect(await screen.findByText('把笔记接进来')).toBeInTheDocument();
        expect(screen.getByText('开发者工具箱')).toBeInTheDocument();
        expect(screen.getByRole('tab', { name: /应用/ })).toHaveAttribute('aria-selected', 'true');
        await waitFor(() => expect(pageCalls()[0]).toMatchObject({ tab: 'apps', sort: 'recommended', category: null, version: 'v-1' }));
        expect(await screen.findByText('Notion 简介')).toBeInTheDocument();
    });

    it('should switch rankings between recommended and newest', async () => {
        mockStore();
        const { container } = render(<CapabilityStoreHome {...actions()} />);
        await screen.findByText('排行榜');
        const skills = () => container.querySelector('[data-ranking="skills"]')!;
        expect(skills().textContent).toContain('PDF 处理');
        fireEvent.click(screen.getByRole('button', { name: '新上架' }));
        expect(skills().textContent).toContain('新技能');
        expect(skills().textContent).not.toContain('PDF 处理');
    });

    it('should preset tab, category and sort when a topic is clicked', async () => {
        mockStore(args => args.category === 'development' ? [github] : [notion, github]);
        render(<CapabilityStoreHome {...actions()} />);
        fireEvent.click(await screen.findByText('开发者工具箱'));
        await waitFor(() => expect(pageCalls().at(-1)).toMatchObject({ tab: 'apps', category: 'development', sort: 'newest' }));
        expect(screen.getByRole('button', { name: '开发工具', pressed: true })).toBeInTheDocument();
        expect(screen.getByRole('button', { name: '最新', pressed: true })).toBeInTheDocument();
    });

    it('should show the empty state for a category without content', async () => {
        mockStore(args => args.tab === 'skills' ? [] : [notion]);
        render(<CapabilityStoreHome {...actions()} />);
        fireEvent.click(await screen.findByRole('tab', { name: /技能/ }));
        expect(await screen.findByText('这个分类下还没有内容')).toBeInTheDocument();
    });

    it('should only show the apps tab and rankings when skills are unavailable', async () => {
        mockStore();
        const { container } = render(<CapabilityStoreHome {...actions()} tabs={['apps']} />);
        await screen.findByText('把笔记接进来');
        expect(screen.queryByRole('tab', { name: /技能/ })).not.toBeInTheDocument();
        expect(container.querySelector('[data-ranking="skills"]')).toBeNull();
        expect(screen.queryByRole('button', { name: /处理 PDF/ })).not.toBeInTheDocument();
    });

    it('should route the primary button and card click to separate callbacks', async () => {
        mockStore();
        const handlers = actions();
        render(<CapabilityStoreHome {...handlers} />);
        fireEvent.click(await screen.findByRole('button', { name: '详情' }));
        expect(handlers.onOpen).toHaveBeenCalledWith(notion);
        fireEvent.click(screen.getAllByRole('button', { name: '连接' })[0]);
        expect(handlers.onPrimary).toHaveBeenCalledWith(notion);
    });

    it('should retry after the home request fails', async () => {
        vi.mocked(invoke).mockRejectedValueOnce(new Error('网络不可用'));
        render(<CapabilityStoreHome {...actions()} />);
        expect(await screen.findByText(/能力目录加载失败/)).toBeInTheDocument();
        mockStore();
        fireEvent.click(screen.getByRole('button', { name: '重试' }));
        expect(await screen.findByText('把笔记接进来')).toBeInTheDocument();
    });

    it('should reload home and refetch the page when the catalog changes mid-browse', async () => {
        let first = true;
        vi.mocked(invoke).mockImplementation(async (command) => {
            if (command === 'fetch_store_home') return { data: home, etag: 'e1' };
            if (command === 'fetch_store_page') {
                if (first) { first = false; return { changed: true }; }
                return { data: { version: 'v-1', items: [notion], total: 1, next_cursor: null }, etag: null };
            }
            throw new Error(`Unexpected command: ${command}`);
        });
        render(<CapabilityStoreHome {...actions()} />);
        expect(await screen.findByText('Notion 简介')).toBeInTheDocument();
        expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === 'fetch_store_home').length).toBe(2);
    });

    it('should stop and report when the same catalog version keeps returning 409', async () => {
        vi.mocked(invoke).mockImplementation(async (command) => {
            if (command === 'fetch_store_home') return { data: home, etag: 'e1' };
            if (command === 'fetch_store_page') return { changed: true };
            throw new Error(`Unexpected command: ${command}`);
        });
        render(<CapabilityStoreHome {...actions()} />);
        expect(await screen.findByText('目录正在更新，请稍后重试')).toBeInTheDocument();
        expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === 'fetch_store_home').length).toBe(2);
        expect(pageCalls().length).toBe(2);
    });
});

describe('FeaturedCarousel', () => {
    beforeEach(() => vi.useFakeTimers());
    afterEach(() => vi.useRealTimers());
    const slides = [slide(notion, '第一张'), slide(pdf, '第二张'), slide(github, '第三张')];

    it('should advance every 6 seconds and allow manual switching', () => {
        render(<FeaturedCarousel slides={slides} {...actions()} />);
        expect(screen.getByText('第一张')).toBeInTheDocument();
        act(() => { vi.advanceTimersByTime(6000); });
        expect(screen.getByText('第二张')).toBeInTheDocument();
        fireEvent.click(screen.getByRole('button', { name: /第 3 张/ }));
        expect(screen.getByText('第三张')).toBeInTheDocument();
        act(() => { vi.advanceTimersByTime(6000); });
        expect(screen.getByText('第一张')).toBeInTheDocument();
    });

    it('should not advance while paused or hovered', () => {
        const { rerender, container } = render(<FeaturedCarousel slides={slides} paused {...actions()} />);
        act(() => { vi.advanceTimersByTime(12000); });
        expect(screen.getByText('第一张')).toBeInTheDocument();
        rerender(<FeaturedCarousel slides={slides} {...actions()} />);
        fireEvent.mouseEnter(container.querySelector('section')!);
        act(() => { vi.advanceTimersByTime(12000); });
        expect(screen.getByText('第一张')).toBeInTheDocument();
        fireEvent.mouseLeave(container.querySelector('section')!);
        act(() => { vi.advanceTimersByTime(6000); });
        expect(screen.getByText('第二张')).toBeInTheDocument();
    });
});
