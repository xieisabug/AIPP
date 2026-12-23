import type { AppConnection } from '@/data/ConnectedApp';

// A pack can have several endpoints, each with its own app_id and a shared app name.
export function connectionIdentity(connection: AppConnection) {
    const { definition, app_id, label } = connection;
    const endpoint = app_id?.match(/^agent-plugin:[^:]+:(.+)$/)?.[1];
    const suffix = endpoint && ' · ' + endpoint;
    const name = definition.name ?? '';
    const app = suffix && name.endsWith(suffix) ? name.slice(0, -suffix.length) : name;
    const prefix = app + ' · ';
    const saved = label?.trim() ?? '';
    const automatic = definition.connection?.transport === 'managed_cli' && saved.startsWith(prefix);
    const value = saved.startsWith(prefix) ? saved.slice(prefix.length).trim() : saved;
    if (value && value === connection.config?.account_id) return { app, alias: '', account: '' };
    const alias = automatic || saved === name || saved === app ? '' : value;
    const account = automatic ? value : '';
    return { app, alias, account };
}

// Compute names from the full list, before search and status sorting. Never persist a generated number.
export function connectionNames(connections: AppConnection[]) {
    const groups = new Map<string, { id: number; alias: string; account: string }[]>();
    for (const item of connections) {
        const { app, alias, account } = connectionIdentity(item);
        if (!app) continue;
        const group = groups.get(app) ?? [];
        group.push({ id: item.server_id, alias, account });
        groups.set(app, group);
    }
    const result = new Map<number, string>();
    for (const [app, group] of groups) {
        group.sort((a, b) => a.id - b.id);
        const labels = group.map(({ alias, account }) => alias || (group.length > 1 ? account : ''));
        const reserved = new Set(labels);
        const used = new Set<string>();
        group.forEach(({ id }, index) => {
            let label = labels[index];
            if (group.length > 1 && (!label || used.has(label))) {
                const base = label ? label + ' · 连接 ' : '连接 ';
                let number = index + 1;
                while (reserved.has(base + number) || used.has(base + number)) number++;
                label = base + number;
            }
            used.add(label);
            // Keep existing full labels such as “Notion 工作区” intact.
            const name = label && !label.startsWith(app + ' ') ? app + ' · ' + label : label || app;
            result.set(id, name);
        });
    }
    return result;
}
