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
