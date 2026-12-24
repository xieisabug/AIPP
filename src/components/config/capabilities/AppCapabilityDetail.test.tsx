import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { invoke } from '@tauri-apps/api/core';
import { writeText } from '@tauri-apps/plugin-clipboard-manager';
import type { ContextType } from 'react';
import { BindingContext } from './assistantBindings';
import AppCapabilityDetail from './AppCapabilityDetail';
import type { AppDetailProps } from '../apps/AppDetailSheet';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: vi.fn() }));
vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({ writeText: vi.fn() }));
vi.mock('../MCPConfig', () => ({ default: ({ initialServerId }: { initialServerId: number }) => <div>管理实例 {initialServerId}</div> }));
vi.mock('../apps/AppAssistantAccess', () => ({ default: ({ serverId }: { serverId: number }) => <div>助手授权 {serverId}</div> }));
vi.mock('../apps/AppConnectForm', () => ({ default: () => <div>连接表单</div> }));


const builtin = { id: 7, name: '搜索工具', description: '搜索网页', command: 'aipp:search', is_builtin: true, is_enabled: true, is_deletable: false, transport_type: 'stdio' };
const custom = { id: 8, name: '公司知识库', description: '已有配置', command: null, is_builtin: false, is_enabled: true, is_deletable: true, transport_type: 'http' };
const definition = { id: 'notes', name: '笔记服务', version: '1', publisher: 'Example', category: '效率', description: '笔记', notice: '', platforms: ['windows'], fields: [], connection: { transport: 'http', url: 'https://example.com/mcp', auth: 'none' } };

function renderDetail(selection: unknown, extra: Record<string, unknown> = {}, context: ContextType<typeof BindingContext> = null) {
    const props = {
        checks: [], selection, onSelect: vi.fn(), apps: [], servers: [builtin, custom], connections: [], tools: new Map(),
        mobile: false, refresh: vi.fn(async () => {}), onOpenPluginManager: vi.fn(), ...extra,
    } as unknown as AppDetailProps;
    return render(<BindingContext.Provider value={context}><AppCapabilityDetail {...props} /></BindingContext.Provider>);
}

const blockOrder = (container: HTMLElement) => [...container.querySelectorAll('[data-block]')].map(node => node.getAttribute('data-block'));

describe('AppCapabilityDetail', () => {
    beforeEach(() => {
        vi.clearAllMocks();
        vi.mocked(invoke).mockResolvedValue([]);
    });

    it('should show only intro and settings for a builtin tool and open tool settings in a dialog', () => {
        const { container } = renderDetail({ kind: 'server', serverId: 7 });
        expect(blockOrder(container)).toEqual(['intro', 'settings']);
        expect(screen.getByText('内置，不需要管理')).toBeInTheDocument();
        expect(screen.queryByText('管理实例 7')).not.toBeInTheDocument();
        fireEvent.click(screen.getByRole('button', { name: '工具设置' }));
        expect(screen.getByRole('dialog', { name: '工具设置' })).toHaveTextContent('管理实例 7');
        fireEvent.click(screen.getByRole('button', { name: '关闭' }));
        expect(screen.queryByText('管理实例 7')).toBeNull();
    });

    it('should order blocks and keep delete in the manage card for a custom connection', async () => {
        const { container } = renderDetail({ kind: 'server', serverId: 8 });
        expect(blockOrder(container)).toEqual(['intro', 'usage', 'settings']);
        expect(screen.getByText('助手授权 8')).toBeInTheDocument();
        expect(screen.getByRole('button', { name: '操作授权' })).toBeInTheDocument();
        expect(screen.getByRole('button', { name: '复制分享配置' })).toBeInTheDocument();
        fireEvent.click(screen.getByRole('button', { name: '删除连接' }));
        expect(await screen.findByText(/删除「公司知识库」的连接/)).toBeInTheDocument();
    });

    it('should copy only the catalog identity when sharing a query-authenticated connection', async () => {
        const app = { ...definition, id: 'maps', connection: { ...definition.connection, auth: 'fields' },
            fields: [{ key: 'api_key', label: 'Key', secret: true, kind: 'password', query_param: 'key' }] };
        const connection = { server_id: 8, app_id: app.id, label: '地图', definition: app, status: 'available', config: {} };
        renderDetail({ kind: 'server', serverId: 8 }, {
            connections: [connection], servers: [{ ...custom, url: app.connection.url,
                headers: JSON.stringify({ 'x-aipp-credential-ref': 'private-reference' }) }],
        });
        fireEvent.click(screen.getByRole('button', { name: '复制分享配置' }));
        await waitFor(() => expect(writeText).toHaveBeenCalledOnce());
        expect(JSON.parse(vi.mocked(writeText).mock.calls[0][0])).toEqual({ format: 'aipp.connection.v1', app: 'maps' });
    });

    it('shows only the assistants using this connection before a disconnect', async () => {
        const connection = { server_id: 8, app_id: 'notes', label: '工作账号', definition, status: 'available', config: {} };
        const context = {
            assistants: [{ id: 1, name: '写作助手' }, { id: 2, name: '研究助手' }],
            data: { connections: [connection], servers: [custom], checks: [], receipts: [],
                usage: { servers: { 8: [2], 9: [1] }, skills: {} } },
        } as unknown as ContextType<typeof BindingContext>;
        renderDetail({ kind: 'server', serverId: 8 }, { connections: [connection] }, context);
        fireEvent.click(screen.getByRole('button', { name: '断开连接' }));
        expect(await screen.findByText('受影响的助手包括研究助手。')).toBeInTheDocument();
        expect(invoke).not.toHaveBeenCalledWith('disconnect_app_connection', expect.anything());
    });

    it('renames the chosen connection without reconnecting, and allows retry after a failed save', async () => {
        const connections = [8, 18].map(server_id => ({
            server_id, app_id: definition.id, label: definition.name, definition, status: 'available', config: {},
        }));
        const refresh = vi.fn(async () => {});
        let fail = true;
        vi.mocked(invoke).mockImplementation(async command => {
            if (command === 'rename_app_connection' && fail) throw new Error('写入失败');
            return [];
        });
        renderDetail({ kind: 'server', serverId: 8 }, { connections, refresh });
        expect(screen.getByRole('heading', { name: '笔记服务 · 连接 1' })).toBeVisible();
        fireEvent.click(screen.getByRole('button', { name: '重命名连接' }));
        const input = screen.getByRole('textbox', { name: '连接名称' });
        const save = screen.getByRole('button', { name: '保存' });
        fireEvent.change(input, { target: { value: '  ' } });
        expect(save).toBeDisabled();
        fireEvent.change(input, { target: { value: ' 工作账号 ' } });
        fireEvent.click(save);
        expect(await screen.findByRole('alert')).toHaveTextContent('写入失败');
        expect(refresh).not.toHaveBeenCalled();
        fail = false;
        fireEvent.click(save);
        await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
        expect(invoke).toHaveBeenCalledWith('rename_app_connection', { serverId: 8, appId: 'notes', label: '工作账号' });
        expect(invoke).not.toHaveBeenCalledWith('connect_catalog_app', expect.anything());
        expect(refresh).toHaveBeenCalledOnce();
    });

    it('runs a connection test from the first management row and leaves the header clear', async () => {
        const connection = { server_id: 8, app_id: definition.id, label: definition.name, definition, status: 'available', config: {} };
        vi.mocked(invoke).mockImplementation(async command => command === 'preview_connection_refresh'
            ? { token: 'check', added: [], changed: [], removed: [] } : []);
        const { container } = renderDetail({ kind: 'server', serverId: 8 }, { connections: [connection] });
        const test = screen.getByRole('button', { name: '测试连接' });
        expect(container.querySelector('header button')).toBeNull();
        expect(container.querySelector('aside section:last-child button')).toBe(test);
        fireEvent.click(test);
        expect(screen.getByRole('button', { name: '正在测试连接…' })).toBeDisabled();
        await waitFor(() => expect(invoke).toHaveBeenCalledWith('apply_connection_refresh', { serverId: 8, token: 'check' }));
        expect(await screen.findByRole('button', { name: '测试连接' })).toBeEnabled();
    });

    it('keeps pack maintenance in the sidebar and previews tool changes without an error alert', async () => {
        const source = { repo: 'simular-ai/box-plugin', git_ref: 'main', path: 'openai' };
        const preview = { key: 'box', source, revision: 'abc', digest: 'old', files: [], name: 'Simular Box', version: '1.0',
            servers: [], notices: [], skills: [{ id: 'box', name: 'box', description: '操作电脑', content: '', files: [] }] };
        const app = { ...definition, id: 'box', name: preview.name, plugin_source: source };
        const connection = { server_id: 8, app_id: app.id, label: app.name, definition: app, status: 'error', config: {},
            error: '服务工具已变化（新增 0、修改 2、移除 0），请刷新并查看变化。' };
        vi.mocked(invoke).mockImplementation(async command => {
            if (command === 'list_agent_plugins') return [{ preview, installed_at: 'now' }];
            if (command === 'inspect_agent_plugin') return { ...preview, digest: 'new' };
            if (command === 'preview_connection_refresh') return { token: 'review', added: [], changed: ['a', 'b'], removed: [] };
            return [];
        });
        const { container } = renderDetail({ kind: 'server', serverId: 8 }, { connections: [connection] });
        const check = await screen.findByRole('button', { name: '检查能力包更新' });
        expect(check.closest('aside')).toBeTruthy();
        expect(screen.getByRole('button', { name: '卸载应用' }).closest('aside')).toBeTruthy();
        expect(screen.queryByRole('button', { name: '更多能力包操作' })).toBeNull();
        expect(container.querySelector('aside [data-tone="update"]')).toHaveTextContent('工具有更新');
        expect(screen.getByRole('note')).toHaveTextContent('修改 2 个');
        expect(screen.getByRole('note')).not.toHaveTextContent('新增 0');
        expect(screen.queryByRole('button', { name: '重新测试' })).toBeNull();
        expect(screen.queryByRole('button', { name: '测试连接' })).toBeNull();
        fireEvent.click(check);
        expect((await screen.findByRole('button', { name: '更新能力包' })).closest('aside')).toBeTruthy();
        fireEvent.click(screen.getByRole('button', { name: '查看更新' }));
        expect(await screen.findByRole('dialog')).toHaveTextContent('确认工具更新');
        expect(invoke).not.toHaveBeenCalledWith('apply_connection_refresh', expect.anything());
        fireEvent.click(screen.getByRole('button', { name: '应用更新' }));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith('apply_connection_refresh', { serverId: 8, token: 'review' }));
    });

    it('keeps the retry action for a real MCP connection failure', () => {
        const { container } = renderDetail({ kind: 'server', serverId: 8 }, {
            checks: [{ server_id: 8, current: false, error: '网络超时' }],
        });
        expect(container.querySelector('aside [data-tone="error"]')).toHaveTextContent('网络连接失败');
        expect(screen.getByRole('button', { name: '重新测试' })).toBeEnabled();
        expect(screen.queryByRole('button', { name: '查看更新' })).toBeNull();
    });

    it('should keep local app actions when the app also has a companion pack', async () => {
        const app = {
            ...definition, id: 'jianying', name: '剪映',
            connection: { transport: 'local_mcp', auth: 'none' },
            plugin_source: { repo: 'example/apps', git_ref: 'main', path: 'plugins/jianying' },
        };
        const connection = { server_id: 8, app_id: app.id, label: app.name, definition: app, status: 'available', config: {} };
        renderDetail({ kind: 'server', serverId: 8 }, {
            connections: [connection], servers: [{ ...custom, transport_type: 'stdio' }],
        });
        expect(screen.queryByTestId('app-plugin-overview')).not.toBeInTheDocument();
        expect(screen.getByRole('button', { name: '安装配套技能' })).toBeInTheDocument();
        fireEvent.click(screen.getByRole('button', { name: '验证草稿查询' }));
        expect(invoke).toHaveBeenCalledWith('check_jianying_drafts', { serverId: 8 });
        expect(await screen.findByRole('button', { name: '验证草稿查询' })).toBeEnabled();
    });

    it('keeps installation in the header and pack facts in the sidebar', async () => {
        const source = { repo: 'example/packs', git_ref: 'main', path: 'plugins/pack' };
        const preview = { key: 'pack', source, revision: 'abc123', digest: 'sha', files: [], name: '测试包', publisher: '开发团队', description: '开发技能',
            version: '1.2', servers: [], notices: [], skills: [{ id: 'review', name: '评审', description: '审查代码', content: '说明', files: [] }] };
        vi.mocked(invoke).mockImplementation(async command => command === 'inspect_agent_plugin' ? preview : []);
        const { container } = renderDetail({ kind: 'plugin', source, name: preview.name });
        await screen.findByText('审查代码');
        expect(screen.getByRole('button', { name: '安装能力包' }).closest('header')).toBeTruthy();
        expect(screen.getByRole('link', { name: 'example/packs' })).toHaveAttribute('href', 'https://github.com/example/packs/tree/abc123/plugins/pack');
        expect(screen.getByText('开发团队').closest('aside')).toBeTruthy();
        expect(screen.getByText('1.2').closest('aside')).toBeTruthy();
        expect(container.querySelector('[data-block="includes"]')).not.toHaveTextContent('安装能力包');
        expect(screen.queryByText('连接后可以在这里重新配置、断开和删除')).toBeNull();
    });

    it('should offer connect for a catalog app and switch to the connect form', () => {
        renderDetail({ kind: 'app', appId: 'notes' }, { apps: [definition] });
        expect(screen.getByText('Example')).toBeInTheDocument();
        expect(screen.getByText('连接后可以在这里重新配置、断开和删除')).toBeInTheDocument();
        fireEvent.click(screen.getByRole('button', { name: '连接' }));
        expect(screen.getByText('连接表单')).toBeInTheDocument();
        expect(screen.queryByText('Example')).not.toBeInTheDocument();
    });
});
