import { fireEvent, render, screen } from '@testing-library/react';
import { invoke } from '@tauri-apps/api/core';
import { expect, it, vi } from 'vitest';
import AssistantMCPConfigDialog from './AssistantMCPConfigDialog';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock('@/hooks/use-platform', () => ({ useIsMobilePlatform: () => false }));

it('searches assistant connections by the same name as the installed list', async () => {
    vi.mocked(invoke).mockImplementation(async command => {
        if (command === 'get_assistant_mcp_servers_with_tools') return [
            { id: 7, name: 'Box · deadbeef', is_enabled: true, tools: [] },
            { id: 9, name: '自定义 MCP', is_enabled: true, tools: [] },
        ];
        if (command === 'list_app_connections') return [
            { server_id: 7, app_id: 'box', label: '工作账号', definition: { name: 'Box' } },
        ];
        return [];
    });
    render(<AssistantMCPConfigDialog isOpen assistantId={2} onClose={vi.fn()} />);
    expect(await screen.findByText('Box · 工作账号')).toBeVisible();
    expect(screen.queryByText(/deadbeef/)).toBeNull();
    expect(screen.getByText('自定义 MCP')).toBeVisible();
    fireEvent.change(screen.getByPlaceholderText('搜索 MCP 服务器...'), { target: { value: '工作账号' } });
    expect(screen.queryByText('自定义 MCP')).toBeNull();
    expect(screen.getByText('Box · 工作账号')).toBeVisible();
});
