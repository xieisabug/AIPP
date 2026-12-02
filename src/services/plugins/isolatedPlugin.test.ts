import { describe, expect, it, vi } from 'vitest';
import { startIsolatedPlugin } from './isolatedPlugin';

vi.mock('@jitl/quickjs-wasmfile-release-sync/wasm?url', () => ({
    default: undefined,
}));
const plugin = { pluginId: 7, name: 'Notes', code: 'notes', permissions: ['plugin.storage'] };

describe('isolated plugin', () => {
    it('should use only the supplied methods and render inside the approved data boundary', async () => {
        const save = vi.fn(async () => 'saved');
        const guest = await startIsolatedPlugin(plugin, `
            window.notes = class {
                async onPluginLoad(api) {
                    this.result = await api.setData('key','value');
                    this.environment = [typeof document, typeof fetch, typeof window.__TAURI_INTERNALS__, typeof api.invoke];
                    api.hooks.register('example', context => ({context}));
                }
                renderView(id, context) { return [this.result,...this.environment,context.messageContent].join('|'); }
            };`, new Map([['setData',save]]));
        try {
            expect(save).toHaveBeenCalledWith('key','value');
            expect(guest.instance.renderView('v',{messageContent:'private'})).toBe('saved|undefined|undefined|undefined|undefined|');
            expect(guest.hookNames).toEqual(['example']);
            expect(await guest.hook('example',{ok:true})).toEqual({context:{ok:true}});
        } finally { guest.stop(); }
        expect(() => guest.instance.renderView('v')).toThrow('插件已停止');
    });

    it('should report a missing permission when the script requests an unavailable operation', async () => {
        await expect(startIsolatedPlugin(plugin, `window.notes = class { async onPluginLoad() {
            await hostCall("unapproved", "[]");
        }}`,new Map())).rejects.toThrow('未授权');
    });
});
