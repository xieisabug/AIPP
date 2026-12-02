import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { mockInvokeHandler } from '@/__tests__/mocks/tauri';
import PluginSourceInstallDialog from './PluginSourceInstallDialog';

it('should block an incompatible package and install only the reviewed replacement', async () => {
    const close = vi.fn();
    const base = { from:'.', to:'notes', name:'摘记', version:'2', pluginType:['interfaceType'],
        willReplace:true, permissions:['plugin.storage','conversation.read'],addedPermissions:['conversation.read'] };
    mockInvokeHandler('inspect_plugin_archive_source', args => {
        const source = args?.source as { repo:string };
        const ok = source.repo === 'demo/compatible';
        return { source,sourceLabel:source.repo,archiveSha256:'checked',plugins:[{...base,
            validation:{ isInstallable:ok,warnings:[],errors:ok?[]:['此插件需要 AIPP 9.0.0，当前为 1.7.4'] }}] };
    });
    mockInvokeHandler('install_plugin_archive_source',()=>({installedPlugins:[base]}));
    render(<PluginSourceInstallDialog open onOpenChange={close} onInstalled={async()=>{}} mobile={false} />);
    const url = screen.getByRole('textbox',{name:'插件来源'});
    fireEvent.change(url,{target:{value:'demo/newer'}});
    fireEvent.click(screen.getByText('读取'));
    expect(await screen.findByText(/需要 AIPP 9/)).toBeVisible();
    expect(screen.getByRole('button',{name:'安装'})).toBeDisabled();
    fireEvent.change(url,{target:{value:'demo/compatible'}});
    fireEvent.click(screen.getByText('读取'));
    expect(await screen.findByText(/新增权限.*读取对话内容/)).toBeVisible();
    expect(screen.queryByText(/使用插件自己的本地数据库/)).toBeNull();
    fireEvent.click(screen.getByRole('button',{name:/同意新增权限并更新/}));
    await waitFor(()=>expect(close).toHaveBeenCalledWith(false));
    expect(invoke).toHaveBeenCalledWith('install_plugin_archive_source',expect.objectContaining({
        approvedPermissions:{notes:['conversation.read']},expectedSha256:'checked',
    }));
});
