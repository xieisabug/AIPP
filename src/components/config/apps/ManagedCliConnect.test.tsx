import { beforeEach, describe, it, expect, vi } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { invoke } from '@tauri-apps/api/core';
import type { AppDefinition } from '@/data/ConnectedApp';
import ManagedCliConnect from './ManagedCliConnect';

vi.mock('@tauri-apps/api/core', () => ({invoke: vi.fn()}));
vi.mock('@tauri-apps/plugin-opener', () => ({openUrl: vi.fn()}));
const app: AppDefinition = {
    id:'sample', name:'示例', version:'1.0.0', publisher:'测试', category:'测试', notice:'', description:'',
    platforms:['windows'], fields:[], connection:{transport:'managed_cli',auth:'none',url:'https://example.org',managed_cli:{login:{}}},
};

describe('managed CLI connection', () => {
    beforeEach(() => { sessionStorage.clear(); vi.clearAllMocks(); });

    it.each([false, true])('enables only local tools without inspecting an account (reuse=%s)', async reuse => {
        const done = vi.fn();
        vi.mocked(invoke).mockImplementation(async cmd => {
            if (cmd === 'inspect_managed_cli') return {target:'Windows', compatible:reuse ? 'sample.exe' : null, local_tools:['读取文档指南']};
            if (cmd === 'install_managed_cli') return 'private';
            if (cmd === 'connect_catalog_app') return {server_id:17};
            throw new Error(cmd);
        });
        render(<ManagedCliConnect app={app} onConnected={done} />);
        fireEvent.click(await screen.findByRole('button', {name:reuse ? '使用已有 CLI 并启用本地工具' : '安装并启用本地工具'}));
        await waitFor(() => expect(done).toHaveBeenCalledWith(17));
        expect(invoke).toHaveBeenCalledWith('connect_catalog_app', {request:{
            app_id:'sample', request_id:'private', server_id:null, label:'示例 · 本地工具', values:{mode:'local'},
        }});
        expect(vi.mocked(invoke).mock.calls.map(([cmd]) => cmd)).toEqual(['inspect_managed_cli','install_managed_cli','connect_catalog_app']);
    });

    it('retries a pending local installation without login or reinstalling', async () => {
        sessionStorage.setItem('aipp.managed-cli.pending.sample.new', 'pending');
        const done = vi.fn();
        let attempts = 0;
        vi.mocked(invoke).mockImplementation(async cmd => {
            if (cmd === 'inspect_managed_cli') return {target:'Windows',compatible:null,local_tools:['列出指南']};
            if (cmd === 'resume_managed_cli') return {binding:'pending',reuse:false,setup_ready:false,local_tools:true};
            if (cmd === 'connect_catalog_app') {
                if (++attempts === 1) throw new Error('验证失败');
                return {server_id:18};
            }
            throw new Error(cmd);
        });
        render(<ManagedCliConnect app={app} onConnected={done} />);
        const enable = await screen.findByRole('button', {name:'启用本地工具'});
        fireEvent.click(enable);
        expect(await screen.findByRole('alert')).toHaveTextContent('验证失败');
        fireEvent.click(enable);
        await waitFor(() => expect(done).toHaveBeenCalledWith(18));
        expect(vi.mocked(invoke).mock.calls.map(([cmd]) => cmd)).toEqual([
            'inspect_managed_cli','resume_managed_cli','connect_catalog_app','connect_catalog_app',
        ]);
    });

    it('shows the reason for an unsupported native target before installation', async () => {
        vi.mocked(invoke).mockRejectedValue(new Error('linux-aarch64：首次扫码不受支持'));
        render(<ManagedCliConnect app={app} onConnected={vi.fn()} />);
        expect(await screen.findByRole('alert')).toHaveTextContent('linux-aarch64');
        expect(screen.queryByRole('button', {name:'单独安装 CLI 和 Skills'})).toBeNull();
        expect(invoke).toHaveBeenCalledTimes(1);
    });

    it('allows installation on a target with no first-time login support', async () => {
        vi.mocked(invoke).mockImplementation(async cmd => {
            if (cmd === 'inspect_managed_cli') return {target:'Linux ARM64',compatible:null,login_unavailable:'此架构暂不支持首次扫码'};
            if (cmd === 'install_managed_cli') return 'local';
            throw new Error(cmd);
        });
        render(<ManagedCliConnect app={app} onConnected={vi.fn()} />);
        expect(await screen.findByText('此架构暂不支持首次扫码')).toBeVisible();
        fireEvent.click(screen.getByRole('button',{name:'单独安装 CLI 和 Skills'}));
        expect(await screen.findByText('CLI 和 Skills 已就绪')).toBeVisible();
        expect(screen.queryByRole('button',{name:'开始账号授权'})).toBeNull();
    });

    it('runs the declared setup first and exposes the browser authorization link', async () => {
        const configured = {...app, connection:{...app.connection, managed_cli:{login:{setup:['init']}}}};
        vi.mocked(invoke).mockImplementation(async cmd => {
            switch (cmd) {
                case 'inspect_managed_cli': return {target:'Windows ARM64', compatible:null};
                case 'install_managed_cli': return 'private';
                case 'managed_cli_setup': return;
                case 'managed_cli_setup_status': return {done:true};
                case 'managed_cli_login': return {url:'https://example.org/authorize', pending:false};
                default: throw new Error(cmd);
            }
        });
        render(<ManagedCliConnect app={configured} onConnected={vi.fn()} />);
        fireEvent.click(await screen.findByRole('button', {name:'单独安装 CLI 和 Skills'}));
        const setupButton = await screen.findByRole('button', {name:'配置示例应用'});
        expect(screen.queryByRole('button', {name:'开始账号授权'})).toBeNull();
        fireEvent.click(setupButton);
        fireEvent.click(await screen.findByRole('button', {name:'开始账号授权'}));
        expect(await screen.findByRole('button', {name:'打开账号授权页面'})).toBeEnabled();
        expect(screen.queryByRole('button', {name:'使用此账号'})).toBeNull();
    });

    it('reuses an existing CLI without starting login and waits for explicit account confirmation', async () => {
        vi.mocked(invoke).mockImplementation(async cmd => {
            if (cmd === 'inspect_managed_cli') return {target:'Windows x64',compatible:'C:/bin/sample.exe'};
            if (cmd === 'install_managed_cli') return 'reuse';
            if (cmd === 'managed_cli_identity') return {id:'terminal-user',label:'终端账号'};
            throw new Error(cmd);
        });
        render(<ManagedCliConnect app={app} onConnected={vi.fn()} />);
        fireEvent.click(await screen.findByRole('button', {name:'复用已有 CLI 和账号'}));
        expect(await screen.findByRole('button', {name:'使用此账号'})).toBeEnabled();
        expect(invoke).toHaveBeenCalledWith('install_managed_cli', {id:'sample',reuse:true});
        expect(vi.mocked(invoke).mock.calls.map(([cmd])=>cmd)).toEqual([
            'inspect_managed_cli', 'install_managed_cli', 'managed_cli_identity',
        ]);
    });
    it('waits for a verified identity and explicit account selection before registering tools', async () => {
        let checks = 0;
        vi.mocked(invoke).mockImplementation(async (cmd, args) => {
            switch(cmd) {
                case 'inspect_managed_cli': return {target:'Windows x64',compatible:null};
                case 'install_managed_cli': return 'binding';
                case 'managed_cli_login':
                    if (!(args as {complete:boolean}).complete) return { image:'data:image/png;base64,AA==', pending:true };
                    return ++checks === 1 ? {pending:true} : {pending:false};
                case 'managed_cli_identity': return {id:'account-1',label:'我的账号'};
                case 'connect_catalog_app': return { server_id:42 };
                default: throw new Error(cmd);
            }
        });
        const done = vi.fn();
        const hint = '请打开抖音 App，使用「扫一扫」扫描下方二维码。';
        const configured = {...app, connection:{...app.connection, managed_cli:{login:{qr_hint:hint}}}};
        render(<ManagedCliConnect app={configured} onConnected={done} />);
        fireEvent.click(await screen.findByRole('button',{name:'单独安装 CLI 和 Skills'}));
        fireEvent.click(await screen.findByRole('button',{name:'开始账号授权'}));
        expect(await screen.findByRole('img',{name:'用手机扫码授权'})).toBeVisible();
        expect(screen.getByText(hint)).toBeVisible();
        fireEvent.click(screen.getByRole('button',{name:'已授权，检查账号'}));
        await waitFor(() => expect(screen.getByRole('button',{name:'已授权，检查账号'})).toBeEnabled());
        expect(done).not.toHaveBeenCalled();
        expect(screen.getByText(hint)).toBeVisible();
        fireEvent.click(screen.getByRole('button',{name:'已授权，检查账号'}));
        fireEvent.click(await screen.findByRole('button',{name:'使用此账号'}));
        expect(screen.queryByText(hint)).toBeNull();
        await waitFor(() => expect(done).toHaveBeenCalledWith(42));
        expect(invoke).toHaveBeenCalledWith('connect_catalog_app', {request:expect.objectContaining({
            request_id:'binding',values:{account_id:'account-1'},
        })});
    });

    it('keeps an installation error actionable without enabling login', async () => {
        vi.mocked(invoke).mockImplementation(async cmd => {
            if(cmd==='inspect_managed_cli') return {target:'Windows x64',compatible:null};
            throw new Error('安装包 SHA-256 校验失败');
        });
        render(<ManagedCliConnect app={app} onConnected={vi.fn()} />);
        fireEvent.click(await screen.findByRole('button',{name:'单独安装 CLI 和 Skills'}));
        expect(await screen.findByRole('alert')).toHaveTextContent('校验失败');
        expect(screen.getByRole('button',{name:'单独安装 CLI 和 Skills'})).toBeEnabled();
        expect(screen.queryByRole('button',{name:'开始账号授权'})).toBeNull();
    });

    it('lets the user retry a missing nickname without repeating authorization', async () => {
        let reads = 0;
        vi.mocked(invoke).mockImplementation(async cmd => {
            if (cmd === 'inspect_managed_cli') return {target:'Windows x64',compatible:null};
            if (cmd === 'install_managed_cli') return 'private';
            if (cmd === 'managed_cli_login') return {pending:false};
            if (cmd === 'managed_cli_identity') {
                return {id:'opaque-open-id',label: ++reads === 1 ? 'opaque-open-id' : '小满'};
            }
            throw new Error(cmd);
        });
        render(<ManagedCliConnect app={app} onConnected={vi.fn()} />);
        fireEvent.click(await screen.findByRole('button', {name:'单独安装 CLI 和 Skills'}));
        fireEvent.click(await screen.findByRole('button', {name:'开始账号授权'}));
        const retry = await screen.findByRole('button', {name:'重新读取账号资料'});
        expect(screen.queryByRole('button', {name:'使用此账号'})).toBeNull();
        fireEvent.click(retry);
        expect(await screen.findByText('连接账号：小满')).toBeVisible();
        expect(screen.queryByText(/opaque-open-id/)).toBeNull();
        expect(vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === 'managed_cli_login')).toHaveLength(1);
    });
});
