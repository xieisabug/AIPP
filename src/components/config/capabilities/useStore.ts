import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import type { StoreCard, StoreHome, StorePage, StoreResponse, StoreSort, StoreTab } from './storeTypes';

/** 首页数据按 ETag 缓存在模块里：在设置窗口里切走再回来不用重新下载。 */
let homeCache: { data: StoreHome; etag: string | null } | undefined;

/** 仅供测试。 */
export function resetStoreHomeCache() { homeCache = undefined; }

export function useStoreHome() {
    const [home, setHome] = useState<StoreHome | undefined>(homeCache?.data);
    const [error, setError] = useState('');
    const [loading, setLoading] = useState(!homeCache);
    /** 每次拿到首页数据加 1：版本号没变时，分页也能据此从头重新加载。 */
    const [generation, setGeneration] = useState(0);

    const load = useCallback(async (force: boolean) => {
        setLoading(true); setError('');
        try {
            const etag = force ? null : homeCache?.etag ?? null;
            let result = await invoke<StoreResponse<StoreHome>>('fetch_store_home', { etag });
            // 首页一般不会 409；万一遇到就不带 ETag 再取一次，仍失败按错误处理。
            if ('changed' in result) result = await invoke<StoreResponse<StoreHome>>('fetch_store_home', { etag: null });
            if ('data' in result) { homeCache = result; setHome(result.data); setGeneration(value => value + 1); }
            else if ('unchanged' in result && homeCache) setHome(homeCache.data);
            else throw new Error('能力目录暂时不可用');
        } catch (e) {
            setError(String(e));
        } finally {
            setLoading(false);
        }
    }, []);

    useEffect(() => { void load(false); }, [load]);
    const reload = useCallback(() => load(true), [load]);
    return { home, error, loading, reload, generation };
}

export interface StorePageQuery {
    tab: StoreTab;
    category?: string;
    sort: StoreSort;
    query?: string;
    /** 首页的目录版本；没有时不请求。 */
    version?: string;
    /** useStoreHome 的 generation：首页重新取到数据后从头加载。 */
    generation?: number;
    /** 目录在翻页途中更新（409）：外层重新取首页，拿到新数据后这里会自动从头加载。 */
    onCatalogChanged: () => void;
}

export function useStorePage({ tab, category, sort, query, version, generation = 0, onCatalogChanged }: StorePageQuery) {
    const [items, setItems] = useState<StoreCard[]>([]);
    const [total, setTotal] = useState(0);
    const [replacing, setReplacing] = useState(false);
    const [cursor, setCursor] = useState<number | null>(null);
    const [loading, setLoading] = useState(false);
    const [error, setError] = useState('');
    const request = useRef(0);
    const changed = useRef(onCatalogChanged);
    changed.current = onCatalogChanged;
    /** 上一次 409 时的版本：同一版本连续两次 409 就停下报错，避免首页与分页来回重取。 */
    const changedAt = useRef<string | undefined>(undefined);

    const fetchPage = useCallback(async (from?: number) => {
        if (!version) return;
        const id = ++request.current;
        if (from === undefined) setReplacing(true);
        setLoading(true); setError('');
        try {
            const result = await invoke<StoreResponse<StorePage>>('fetch_store_page', {
                tab, category: category ?? null, sort, query: query?.trim() || null, cursor: from ?? null, version, etag: null,
            });
            if (id !== request.current) return;
            if ('changed' in result) {
                if (from === undefined) setItems([]);
                if (changedAt.current === version) { setError('目录正在更新，请稍后重试'); return; }
                changedAt.current = version;
                changed.current();
                return;
            }
            if (!('data' in result)) throw new Error('能力目录暂时不可用');
            changedAt.current = undefined;
            const page = result.data;
            setItems(old => from !== undefined ? [...old, ...page.items] : page.items);
            setTotal(page.total);
            setCursor(page.next_cursor);
        } catch (e) {
            if (id === request.current) {
                if (from === undefined) setItems([]);
                setError(String(e));
            }
        } finally {
            if (id === request.current) {
                setLoading(false);
                setReplacing(false);
            }
        }
        // generation 只用来触发重新加载。
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [tab, category, sort, query, version, generation]);

    useEffect(() => {
        // 浏览时保留上一页的高度，避免滚动位置被浏览器截断。搜索结果不能跨关键词沿用。
        if (query !== undefined || !version) setItems([]);
        setTotal(0);
        setCursor(null);
        void fetchPage();
        return () => { request.current++; };
    }, [fetchPage, query, version]);

    return {
        items, total, loading, replacing, error,
        more: cursor !== null ? () => void fetchPage(cursor) : undefined,
        retry: () => void fetchPage(),
    };
}
