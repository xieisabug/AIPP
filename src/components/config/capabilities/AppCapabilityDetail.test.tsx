import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import { invoke } from '@tauri-apps/api/core';
import AppCapabilityDetail from './AppCapabilityDetail';
import type { AppDetailProps } from '../apps/AppDetailSheet';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: vi.fn() }));
vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({ writeText: vi.fn() }));
vi.mock('../MCPConfig', () => ({ default: ({ initialServerId }: { initialServerId: number }) => <div>管理实例 {initialServerId}</div> }));
vi.mock('../apps/AppAssistantAccess', () => ({ default: ({ serverId }: { serverId: number }) => <div>助手授权 {serverId}</div> }));
vi.mock('../apps/AppConnectForm', () => ({ default: () => <div>连接表单</div> }));
vi.mock('../apps/AgentPluginsConfig', () => ({ default: () => <div>能力包概览</div> }));

const builtin = { id: 7, name: '搜索工具', description: '搜索网页', command: 'aipp:search', is_builtin: true, is_enabled: true, is_deletable: false, transport_type: 'stdio' };
const custom = { id: 8, name: '公司知识库', description: '已有配置', command: null, is_builtin: false, is_enabled: true, is_deletable: true, transport_type: 'http' };
const definition = { id: 'notes', name: '笔记服务', version: '1', publisher: 'Example', category: '效率', description: '笔记', notice: '', platforms: ['windows'], fields: [], connection: { transport: 'http', url: 'https://example.com/mcp', auth: 'none' } };

function renderDetail(selection: unknown, extra: Record<string, unknown> = {}) {
    const props = {
        checks: [], selection, onSelect: vi.fn(), apps: [], servers: [builtin, custom], connections: [], tools: new Map(),
        mobile: false, refresh: vi.fn(async () => {}), onOpenPluginManager: vi.fn(), ...extra,
    } as unknown as AppDetailProps;
    return render(<AppCapabilityDetail {...props} />);
}

const blockOrder = (container: HTMLElement) => [...container.querySelectorAll('[data-block]')].map(node => node.getAttribute('data-block'));

describe('AppCapabilityDetail', () => {
    beforeEach(() => {
        vi.clearAllMocks();
        vi.mocked(invoke).mockResolvedValue([]);
    });

    it('should show only intro and settings for a builtin tool and expand its tools on demand', () => {
        const { container } = renderDetail({ kind: 'server', serverId: 7 });
        expect(blockOrder(container)).toEqual(['intro', 'settings']);
        expect(screen.getByText('内置，不需要管理')).toBeInTheDocument();
        expect(screen.queryByText('管理实例 7')).not.toBeInTheDocument();
        fireEvent.click(screen.getByRole('button', { expanded: false }));
        expect(screen.getByText('管理实例 7')).toBeInTheDocument();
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
        expect(screen.queryByText('能力包概览')).not.toBeInTheDocument();
        expect(screen.getByRole('button', { name: '安装配套技能' })).toBeInTheDocument();
        fireEvent.click(screen.getByRole('button', { name: '验证草稿查询' }));
        expect(invoke).toHaveBeenCalledWith('check_jianying_drafts', { serverId: 8 });
        expect(await screen.findByRole('button', { name: '验证草稿查询' })).toBeEnabled();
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
