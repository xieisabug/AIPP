import { beforeEach, describe, it, expect, vi } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { invoke } from '@tauri-apps/api/core';
import type { AppDefinition } from '@/data/ConnectedApp';
import LocalMcpConnect from './LocalMcpConnect';
import { installPlugin } from './pluginInstallState';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: vi.fn() }));
vi.mock('./pluginInstallState', () => ({ installPlugin: vi.fn() }));
const app: AppDefinition = {
    id:'jianying', name:'剪映', version:'0.8.116', publisher:'剪映', category:'设计与创作', notice:'', description:'',
    platforms:['windows'], fields:[], connection:{transport:'local_mcp',auth:'none',url:'https://registry.npmjs.org/'},
    plugin_source:{repo:'example/apps',git_ref:'main',path:'plugins/jianying'},
};
const ready = { node:'node', version:'22.0.0', publisher:'剪映', confirmation:'digest', matches:[],
    manifest:{ package:'@capcut/jianying-mcp', version:app.version, integrity:'sha512-example' } };

describe('local MCP setup', () => {
    beforeEach(() => vi.resetAllMocks());
    it('recovers after missing Node and waits for explicit confirmation', async () => {
        const done = vi.fn();
        vi.mocked(invoke).mockRejectedValueOnce('未检测到 Node.js').mockResolvedValueOnce(ready).mockResolvedValueOnce({server_id:4}).mockResolvedValueOnce({installed_revision:'existing'});
        render(<LocalMcpConnect app={app} onConnected={done} onSelect={vi.fn()} />);
        expect(await screen.findByText('下载 Node.js')).toBeVisible();
        expect(screen.queryByText('安装并连接')).toBeNull();
        fireEvent.click(screen.getByText('重新检测'));
        const button = await screen.findByText('安装并连接');
        expect(invoke).toHaveBeenCalledTimes(2);
        fireEvent.click(button);
        await waitFor(() => expect(done).toHaveBeenCalledWith(4));
        expect(invoke).toHaveBeenCalledWith('connect_catalog_app', {
            request:expect.objectContaining({app_id:'jianying',values:{confirmation:'digest'}}),
        });
        expect(installPlugin).not.toHaveBeenCalled();
    });
    it('can open a disabled match without starting it', async () => {
        const select = vi.fn();
        vi.mocked(invoke).mockResolvedValueOnce({...ready,matches:[{id:3,name:'剪映 · 7548abcd',enabled:false}]});
        render(<LocalMcpConnect app={app} names={new Map([[3,'旧连接']])} onConnected={vi.fn()} onSelect={select} />);
        fireEvent.click(await screen.findByText('旧连接（已停用）'));
        expect(select).toHaveBeenCalledWith(3);
        expect(invoke).toHaveBeenCalledTimes(1);
    });
    it('retries a failed companion independently', async () => {
        const done = vi.fn();
        vi.mocked(invoke).mockResolvedValueOnce(ready).mockResolvedValueOnce({server_id:7}).mockResolvedValue({});
        vi.mocked(installPlugin).mockRejectedValueOnce('下载失败').mockResolvedValueOnce();
        render(<LocalMcpConnect app={app} onConnected={done} onSelect={vi.fn()} />);
        fireEvent.click(await screen.findByText('安装并连接'));
        expect(screen.queryByRole('checkbox')).toBeNull();
        fireEvent.click(await screen.findByText('重试安装技能'));
        await waitFor(() => expect(done).toHaveBeenCalledWith(7));
        expect(vi.mocked(invoke).mock.calls.filter(([name]) => name === 'connect_catalog_app')).toHaveLength(1);
    });
});
