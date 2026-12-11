import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { it, expect, vi } from 'vitest';
import { useIsMobilePlatform } from '@/hooks/use-platform';
import ConnectedAppsConfig from './ConnectedAppsConfig';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn() }));
vi.mock('@/hooks/use-platform', async importOriginal => ({
    ...await importOriginal<typeof import('@/hooks/use-platform')>(),
    useIsMobilePlatform: vi.fn(),
}));
vi.mock('@/hooks/use-mobile', () => ({ useIsMobile: () => false }));

it.each([false, true])('should manage Office editing alongside file editing (mobile: %s)', async mobile => {
    vi.mocked(useIsMobilePlatform).mockReturnValue(mobile);
    const operation = { id: 7, name: '操作工具', command: 'aipp:operation', is_enabled: true, is_builtin: true, transport_type: 'stdio' };
    const office = { ...operation, id: 8, name: 'Office 文档工具', command: 'aipp:office', is_enabled: false };
    const edit = { id: 71, server_id: 7, tool_name: 'edit_file', is_enabled: true, is_auto_run: false };
    const officeEdit = { ...edit, id: 81, server_id: 8, tool_name: 'office_edit' };
    const invalidate: (() => void)[] = [];
    vi.mocked(listen).mockImplementation(async (event, callback) => {
        if (event === 'mcp_state_changed') invalidate.push(() => callback({ event, id: 1, payload: undefined as never }));
        return () => {};
    });
    vi.mocked(invoke).mockImplementation(async (command, args) => {
        if (command === 'get_platform') return mobile ? 'android' : 'windows';
        if (command === 'get_mcp_servers') return [operation, { ...office }];
        if (command === 'get_mcp_server_tools') return [(args as { serverId: number }).serverId === operation.id ? edit : officeEdit];
        if (command === 'fetch_app_directory') return { data: { version: '1', categories: [] } };
        if (command === 'toggle_mcp_server') {
            const { id, isEnabled } = args as { id: number; isEnabled: boolean };
            expect(id).toBe(office.id);
            office.is_enabled = isEnabled;
            invalidate.forEach(callback => callback());
        }
        return [];
    });

    const user = userEvent.setup();
    render(<ConnectedAppsConfig />);
    if (mobile) await user.click(screen.getByRole('button', { name: '搜索与筛选' }));
    await user.click(screen.getByRole('tab', { name: /我的应用/ }));
    const operationRow = await screen.findByRole('button', { name: /^操作工具/ });
    expect(screen.queryByRole('button', { name: /^Office 文档工具/ })).not.toBeInTheDocument();
    await user.type(screen.getByRole('textbox', { name: '搜索应用与工具' }), 'office_edit');
    expect(operationRow).toBeVisible();

    await user.click(operationRow);
    const detail = screen.getByRole('dialog');
    await user.click(await within(detail).findByRole('tab', { name: '工具 2' }));
    const officeSwitch = await within(detail).findByRole('switch', { name: '启用 office_edit' });
    expect(officeSwitch).not.toBeChecked();
    const editSwitch = within(detail).getByRole('switch', { name: '启用 edit_file' });
    expect(editSwitch).toBeChecked();
    const officeRow = officeSwitch.closest('[data-aipp-slot]');
    expect(officeRow).not.toHaveTextContent('自动运行');

    await user.click(officeSwitch);
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('toggle_mcp_server', { id: 8, isEnabled: true }));
    await waitFor(() => expect(detail).toHaveTextContent('2 / 2 个工具已启用'));
    expect(officeSwitch).toBeChecked();
    expect(editSwitch).toBeChecked();

    await act(async () => {
        office.is_enabled = false;
        invalidate.forEach(callback => callback());
    });
    await waitFor(() => expect(officeSwitch).not.toBeChecked());
    expect(editSwitch).toBeChecked();
});
