import { invoke } from '@tauri-apps/api/core';
import type { AppDefinition } from '@/data/ConnectedApp';
import type { Preview } from './AgentPluginsConfig';
import { installPlugin } from './pluginInstallState';

export function hasCompanion(app: AppDefinition) {
    return !!app.skill_ids?.length || (!!app.plugin_source && !app.id.startsWith('agent-plugin:'));
}

export async function installCompanion(app: AppDefinition, serverId: number) {
    if (app.skill_ids?.length) {
        await invoke('install_app_skills', { serverId });
    }
    const source = app.plugin_source;
    if (!source || app.id.startsWith('agent-plugin:')) return;
    const preview = await invoke<Preview>('inspect_agent_plugin', { source });
    // A second connection must not update an existing pack or overwrite local changes.
    if (preview.installed_revision) return;
    if (preview.locally_modified) throw new Error('能力包已有本地修改，已保留原文件。');
    await installPlugin(preview);
}
