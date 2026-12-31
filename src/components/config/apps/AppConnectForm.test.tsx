import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { invoke } from '@tauri-apps/api/core';
import { openUrl } from '@tauri-apps/plugin-opener';
import AppConnectForm from './AppConnectForm';
import { AppDefinition, visibleAppFields } from '@/data/ConnectedApp';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: async () => () => {} }));
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: vi.fn() }));
const app: AppDefinition = {
    id: 'test', name: 'Test', version: '1', description: 'Test app', publisher: 'Test', category: '效率', notice: '', platforms: ['windows'],
    connection: { transport: 'http', auth: 'fields', url: 'https://example.com/mcp' },
    fields: [{ key: 'token', label: 'API Key', kind: 'password', required: true, secret: true }],
};

describe('AppConnectForm', () => {
    beforeEach(() => vi.resetAllMocks());
    it('should install all linked skills after saving Stitch and retry without resending credentials', async () => {
        const completed = vi.fn();
        vi.mocked(invoke).mockResolvedValueOnce({server_id: 52, authorization_url: null})
            .mockRejectedValueOnce('下载超时').mockResolvedValueOnce(undefined);
        render(<AppConnectForm app={{...app, id:'google-stitch', skill_ids:['stitch-design-md']}} onConnected={completed} />);
        expect(screen.getByText(/自动安装全部配套技能/)).toBeInTheDocument();
        fireEvent.change(screen.getByLabelText('API Key *'), { target: { value: 'fake-token' } });
        fireEvent.click(screen.getByRole('button', { name: '保存并验证' }));
        expect(await screen.findByRole('alert')).toHaveTextContent('下载超时');
        expect(screen.getByLabelText('API Key *')).toHaveValue('');
        expect(completed).not.toHaveBeenCalled();
        fireEvent.click(screen.getByRole('button', { name: '重试安装技能' }));
        await waitFor(() => expect(completed).toHaveBeenCalledWith(52));
        expect(vi.mocked(invoke).mock.calls.slice(1)).toEqual([
            ['install_app_skills', {serverId:52}], ['install_app_skills', {serverId:52}],
        ]);
    });
    it('should open OAuth only once before installing linked skills for a new connection', async () => {
        const completed = vi.fn();
        vi.mocked(invoke).mockResolvedValueOnce({server_id: 5, authorization_url: 'https://example.com/oauth'})
            .mockResolvedValueOnce(undefined);
        vi.mocked(openUrl).mockResolvedValueOnce();
        render(<AppConnectForm app={{ ...app, fields: [], skill_ids: ['a', 'b'],
            connection: { ...app.connection, auth: 'oauth' } }} onConnected={completed} />);
        fireEvent.click(screen.getByRole('button', { name: '登录并连接' }));
        await waitFor(() => expect(completed).toHaveBeenCalledWith(5));
        expect(openUrl).toHaveBeenCalledTimes(1);
        expect(invoke).toHaveBeenLastCalledWith('install_app_skills', {serverId:5});
    });
    it('should open the published key settings when the user requests a key', () => {
        vi.mocked(openUrl).mockResolvedValueOnce();
        const keyUrl = 'https://accounts.example.com/settings/keys';
        render(<AppConnectForm app={{ ...app, connection: { ...app.connection, transport: 'http_api', http_api: { key_url: keyUrl } } }} onConnected={vi.fn()} />);
        fireEvent.click(screen.getByRole('button', { name: '创建 API Key' }));
        expect(openUrl).toHaveBeenCalledWith(keyUrl);
        expect(invoke).not.toHaveBeenCalled();
    });
    it('should install the companion pack through the same form for a native app with a plugin source', async () => {
        const source = {repo:'openai/plugins', git_ref:'main', path:'plugins/notion'};
        const completed = vi.fn();
        vi.mocked(invoke).mockImplementation(async cmd => {
            if (cmd === 'connect_catalog_app') return {server_id:8, authorization_url:null};
            if (cmd === 'inspect_agent_plugin') return {key:'pack',source,revision:'pinned',digest:'verified'};
            return undefined;
        });
        render(<AppConnectForm app={{...app, fields:[], plugin_source:source}} onConnected={completed} />);
        fireEvent.click(screen.getByRole('button', { name: '保存并验证' }));
        await waitFor(() => expect(completed).toHaveBeenCalledWith(8));
        expect(invoke).toHaveBeenCalledWith('install_agent_plugin', {source,revision:'pinned',digest:'verified'});
    });
    it.each([
        ['n8n_url', 'https://team.example.org/mcp-server/http'],
        ['ragflow_url', 'https://team.example.org/api/v1/mcp'],
    ] as const)('should send the %s address separately from the API key', async (kind, instance) => {
        vi.mocked(invoke).mockResolvedValueOnce({ server_id: 43, authorization_url: null });
        const fields: AppDefinition['fields'] = [
            { key: 'instance', label: '实例 MCP 地址', kind, required: true },
            ...app.fields,
        ];
        render(<AppConnectForm app={{ ...app, fields }} onConnected={vi.fn()} />);
        const url = screen.getByLabelText('实例 MCP 地址 *');
        expect(url).toHaveAttribute('type', 'url');
        expect(url).toHaveValue('');
        fireEvent.change(url, { target: { value: instance } });
        fireEvent.change(screen.getByLabelText('API Key *'), { target: { value: 'test-token' } });
        fireEvent.click(screen.getByRole('button', { name: '保存并验证' }));
        await waitFor(() => expect(screen.getByLabelText('API Key *')).toHaveValue(''));
        expect(invoke).toHaveBeenCalledWith('connect_catalog_app', {
            request: expect.objectContaining({ values: { instance, token: 'test-token' } }),
        });
        expect(url).toHaveValue(instance);
    });
    it('should authorize only the specified Metabase instance without requesting a token', async () => {
        vi.mocked(invoke).mockResolvedValueOnce({ server_id: 44, authorization_url: 'https://team.example.org/authorize' });
        vi.mocked(openUrl).mockResolvedValueOnce();
        const instance = 'https://team.example.org/api/metabase-mcp';
        render(<AppConnectForm app={{ ...app, id: 'metabase',
            fields: [{ key: 'instance', label: '实例地址', kind: 'metabase_url', required: true }],
            connection: { transport: 'http', auth: 'oauth', url: 'https://instance.invalid/api/metabase-mcp' },
        }} onConnected={vi.fn()} />);
        const input = screen.getByLabelText('实例地址 *');
        expect(input).toHaveAttribute('type', 'url');
        expect(input).toHaveValue('');
        fireEvent.change(input, { target: { value: instance } });
        fireEvent.click(screen.getByRole('button', { name: '登录并连接' }));
        await waitFor(() => expect(openUrl).toHaveBeenCalledWith('https://team.example.org/authorize'));
        expect(invoke).toHaveBeenCalledWith('connect_catalog_app', {
            request: expect.objectContaining({ app_id: 'metabase', values: { instance } }),
        });
    });
    it('should keep failure visible when connection fails', async () => {
        vi.mocked(invoke).mockRejectedValue('安全存储不可用');
        const completed = vi.fn();
        render(<AppConnectForm app={app} onConnected={completed} />);
        fireEvent.change(screen.getByLabelText('API Key *'), { target: { value: 'fake-token' } });
        fireEvent.click(screen.getByRole('button', { name: '保存并验证' }));
        expect(await screen.findByRole('alert')).toHaveTextContent('安全存储不可用');
        expect(completed).not.toHaveBeenCalled();
    });
    it('should clear secret input when a connection is created', async () => {
        vi.mocked(invoke).mockResolvedValue({ server_id: 12, authorization_url: null });
        const completed = vi.fn();
        render(<AppConnectForm app={app} onConnected={completed} />);
        fireEvent.change(screen.getByLabelText('API Key *'), { target: { value: 'fake-token' } });
        fireEvent.click(screen.getByRole('button', { name: '保存并验证' }));
        await waitFor(() => expect(completed).toHaveBeenCalledWith(12));
        expect(screen.getByLabelText('API Key *')).toHaveValue('');
        expect(screen.queryByText('已连接')).not.toBeInTheDocument();
    });
    it('should use declared defaults when evaluating conditional fields', () => {
        const fields = [{ key: 'service', label: 'Service', kind: 'select' as const, default: 'local' },
            { key: 'token', label: 'Token', kind: 'password' as const, visible_when: { field: 'service', equals: 'remote' } }];
        expect(visibleAppFields(fields, {}).map(f => f.key)).toEqual(['service']);
        expect(visibleAppFields(fields, { service: 'remote' })).toHaveLength(2);
    });
    it('should retain the authorization retry when the browser cannot open', async () => {
        vi.mocked(invoke).mockResolvedValue({ server_id: 12, authorization_url: 'https://example.com/authorize' });
        vi.mocked(openUrl).mockRejectedValueOnce(new Error('browser unavailable')).mockResolvedValueOnce();
        const completed = vi.fn();
        render(<AppConnectForm app={{ ...app, connection: { ...app.connection, auth: 'oauth' }, fields: [] }} onConnected={completed} />);
        fireEvent.click(screen.getByRole('button', { name: '登录并连接' }));
        expect(await screen.findByRole('alert')).toHaveTextContent('无法打开系统浏览器');
        expect(completed).not.toHaveBeenCalled();
        fireEvent.click(screen.getByRole('button', { name: '重新打开授权页面' }));
        await waitFor(() => expect(completed).toHaveBeenCalledWith(12));
        expect(invoke).toHaveBeenCalledTimes(1);
    });
});
