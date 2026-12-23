import { describe, expect, it } from 'vitest';
import type { AppConnection } from '@/data/ConnectedApp';
import { connectionNames } from './connectionNames';

const box = (server_id: number, label = 'Simular Box'): AppConnection => ({
    server_id, app_id: 'simular-box', label, config: {}, status: 'available', error: null,
    definition: {
        id: 'simular-box', name: 'Simular Box', version: '1', description: '', publisher: 'Simular',
        category: '工具', platforms: ['windows'], notice: '', fields: [],
        connection: { transport: 'http', url: 'https://example.com/mcp', auth: 'oauth' },
    },
});

describe('connectionNames', () => {
    it('numbers the whole group by local creation order, independent of status and display order', () => {
        const first = box(7);
        const last = box(41);
        expect(connectionNames([first]).get(7)).toBe('Simular Box');
        const names = connectionNames([last, first]);
        expect(names.get(7)).toBe('Simular Box · 连接 1');
        expect(names.get(41)).toBe('Simular Box · 连接 2');
        expect(connectionNames([box(7, '工作账号'), last]).get(41)).toBe('Simular Box · 连接 2');
        expect(connectionNames([box(7, '工作账号')]).get(7)).toBe('Simular Box · 工作账号');
    });

    it('uses account names for multiple managed connections without exposing account ids', () => {
        const cli = (id: number, label: string): AppConnection => {
            const item = box(id, label);
            item.app_id = item.definition.id = 'douyin';
            item.definition.name = '抖音';
            item.definition.connection.transport = 'managed_cli';
            item.config.account_id = 'internal';
            return item;
        };
        const one = cli(2, '抖音 · 张三');
        expect(connectionNames([one]).get(2)).toBe('抖音');
        const names = connectionNames([one, cli(4, '抖音 · 李四'), cli(6, '抖音 · internal')]);
        expect([...names.values()]).toEqual(['抖音 · 张三', '抖音 · 李四', '抖音 · 连接 3']);
        expect(connectionNames([cli(2, '工作账号')]).get(2)).toBe('抖音 · 工作账号');
    });

    it('disambiguates repeated labels and reserves explicit numbers', () => {
        const names = connectionNames([box(1), box(2, '连接 1'), box(3, '开发'), box(4, '开发')]);
        expect(new Set(names.values()).size).toBe(4);
        expect(names.get(2)).toBe('Simular Box · 连接 1');
        expect(names.get(4)).toBe('Simular Box · 开发 · 连接 4');
    });

    it('keeps a pack endpoint out of the app title and preserves intentional hex aliases', () => {
        const plugin = box(9, 'Cloudflare · cloudflare-api');
        plugin.app_id = 'agent-plugin:abc:cloudflare-api';
        plugin.definition.name = plugin.label;
        expect(connectionNames([plugin]).get(9)).toBe('Cloudflare');
        expect(connectionNames([box(1, 'Simular Box · deadbeef')]).get(1)).toBe('Simular Box · deadbeef');
    });
});
