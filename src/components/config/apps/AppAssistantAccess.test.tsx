import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { invoke } from '@tauri-apps/api/core';
import AppAssistantAccess from './AppAssistantAccess';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

describe('AppAssistantAccess', () => {
    beforeEach(() => vi.clearAllMocks());

    it('opens the full list in a dialog and grants the searched assistant without showing the system account', async () => {
        const rows = Array.from({ length: 32 }, (_, id) => ({ id, name: '助手' + id, enabled: id === 8 }));
        vi.mocked(invoke).mockResolvedValueOnce([{ id: 33, name: '__aipp_internal_butler_system_assistant__', enabled: true }, ...rows]);
        render(<AppAssistantAccess serverId={21} />);
        expect(screen.queryByRole('switch')).toBeNull();
        fireEvent.click(screen.getByRole('button', { name: '助手授权' }));
        expect(await screen.findByText('已允许 1 / 32')).toBeVisible();
        expect(screen.getAllByRole('switch')).toHaveLength(32);
        expect(screen.getAllByRole('switch')[0]).toBeChecked();
        fireEvent.change(screen.getByRole('searchbox'), { target: { value: '助手31' } });
        fireEvent.click(screen.getByRole('switch', { name: '允许 助手31 使用此连接' }));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith('update_assistant_mcp_config', { assistantId: 31, mcpServerId: 21, isEnabled: true }));
    });

    it('should grant paired skills and tools when a plugin assistant is enabled', async () => {
        vi.mocked(invoke).mockResolvedValueOnce([{ id: 7, name: '工作助手', enabled: false }]).mockResolvedValueOnce(undefined);
        render(<AppAssistantAccess serverId={21} pluginKey="notion-key" />);
        expect(screen.queryByRole('switch')).toBeNull();
        fireEvent.click(screen.getByRole('button', { name: '助手授权' }));
        fireEvent.click(await screen.findByRole('switch', { name: '允许 工作助手 使用此连接' }));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith('set_agent_plugin_assistant', { key: 'notion-key', serverId: 21, assistantId: 7, enabled: true }));
        expect(invoke).toHaveBeenCalledWith('get_agent_plugin_assistants', { key: 'notion-key', serverId: 21 });
    });

    it('should update the existing assistant binding when permission is changed', async () => {
        vi.mocked(invoke).mockResolvedValueOnce([{ id: 7, name: '工作助手', enabled: false }]).mockResolvedValueOnce(undefined);
        render(<AppAssistantAccess serverId={21} />);
        expect(screen.queryByRole('switch')).toBeNull();
        fireEvent.click(screen.getByRole('button', { name: '助手授权' }));
        const permission = await screen.findByRole('switch', { name: '允许 工作助手 使用此连接' });
        expect(permission).not.toBeChecked();
        fireEvent.click(permission);
        await waitFor(() => expect(permission).toBeChecked());
        expect(invoke).toHaveBeenCalledWith('update_assistant_mcp_config', { assistantId: 7, mcpServerId: 21, isEnabled: true });
    });

    it('should retain the saved permission when an update fails', async () => {
        vi.mocked(invoke).mockResolvedValueOnce([{ id: 7, name: '工作助手', enabled: true }]).mockRejectedValueOnce('权限保存失败');
        render(<AppAssistantAccess serverId={21} />);
        expect(screen.queryByRole('switch')).toBeNull();
        fireEvent.click(screen.getByRole('button', { name: '助手授权' }));
        const permission = await screen.findByRole('switch', { name: '允许 工作助手 使用此连接' });
        fireEvent.click(permission);
        expect(await screen.findByRole('alert')).toHaveTextContent('权限保存失败');
        expect(permission).toBeChecked();
    });
});
