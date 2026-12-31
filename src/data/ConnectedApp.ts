export interface AppField {
    key: string;
    label: string;
    kind: 'text' | 'url' | 'multiselect' | 'textarea' | 'n8n_url' | 'metabase_url' | 'ragflow_url' | 'password' | 'select' | 'boolean' | 'number';
    required?: boolean;
    secret?: boolean;
    help?: string;
    default?: string;
    options?: { label: string; value: string }[];
    visible_when?: { field: string; equals: string } | null;
    header?: string | null;
    query_param?: string | null;
    prefix?: string;
}

export function isInstanceUrlField(field: AppField) {
    return field.kind === 'n8n_url' || field.kind === 'metabase_url' || field.kind === 'ragflow_url';
}

export interface FieldRule {
    min?: number;
    max?: number;
    min_length?: number;
    max_length?: number;
    pattern?: string;
    placeholder?: string;
    help_url?: string;
    env?: string;
    argument?: string;
}

export interface AuthMethod {
    method: string;
    label: string;
    connection: AppDefinition['connection'];
    fields: AppField[];
    rules?: Record<string, FieldRule>;
}

export interface AppForm {
    version: number;
    endpoint: { kind: 'fixed' } | { kind: 'full' | 'base'; field: string; suffix?: string }
        | { kind: 'region'; field: string; choices: Record<string, string> }
        | { kind: 'template'; field: string; template: string };
    rules?: Record<string, FieldRule>;
    method?: string;
    label?: string;
    alternatives?: AuthMethod[];
}

export interface AppDefinition {
    form?: AppForm;
    id: string;
    version: string;
    name: string;
    description: string;
    publisher: string;
    category: string;
    icon?: string | null;
    homepage?: string | null;
    notice: string;
    platforms: string[];
    connection: { transport: 'http' | 'stdio' | 'http_api' | 'managed_cli' | 'local_mcp'; local_mcp?: { package: string; version: string; integrity: string; node_min: string; targets: string[] }; managed_cli?: { tools?: {local?: boolean}[]; login: { setup?: string[] | null; instructions_url?: string | null; qr_hint?: string } }; http_api?: { key_url?: string; tools?: {name:string; method:string; path:string; description:string; input_schema:unknown}[] }; url: string; auth: 'none' | 'fields' | 'oauth'; client_id?: string | null; scopes?: string[] };
    fields: AppField[];
    skill_ids?: string[];
    plugin_source?: { repo: string; git_ref: string; path: string } | null;
}

export interface AppCatalog {
    schema_version: number;
    version: string;
    apps: AppDefinition[];
}

export interface CatalogResponse {
    catalog: AppCatalog | null;
    fetched_at: string | null;
    warning: string | null;
    /** Entries this client cannot use yet (new auth kind/field type); skipped instead of rejecting the catalog. */
    skipped?: string[];
}

export interface AppConnection {
    request_id?: string;
    replacement?: string | null;
    server_id: number;
    app_id: string;
    definition: AppDefinition;
    label: string;
    config: Record<string, string>;
    status: 'connecting' | 'available' | 'unchecked' | 'auth_required' | 'disconnected' | 'error';
    error: string | null;
    credential_status?: string | null;
    /** Per device, never synced. `false`: the connection syncs here but its credential does not. */
    credential_on_device?: boolean | null;
    credential_sync?: CredentialSync;
}

export type CredentialSync = 'not_configured' | 'needs_passphrase' | 'mismatch' | 'ready' | 'unavailable' | 'pending_unlock';

/** Why this device has no copy of a synced connection's credential, and what the user can do about it. */
export function missingCredentialHint(sync?: CredentialSync): { title: string; body: string; actionable: boolean } {
    switch (sync) {
        case 'pending_unlock': return { title: '本机密钥尚未解锁', body: '在「数据与同步」中点击「立即同步一次」，按系统提示解锁后再检查连接。', actionable: true };
        case 'needs_passphrase': return { title: '凭据需要同步口令解锁', body: '其他设备已开启凭据加密同步。在「数据与同步」中输入同步口令后即可使用此连接。', actionable: true };
        case 'mismatch': return { title: '同步口令已在其他设备更换', body: '在「数据与同步」中输入新的同步口令后即可使用此连接。', actionable: true };
        case 'not_configured': return { title: '这台设备没有此连接的凭据', body: '未设置同步口令时，连接凭据只保存在创建连接的设备上。要在多台设备使用，请在每台设备的「数据与同步」中设置相同的同步口令。', actionable: false };
        default: return { title: '凭据尚未同步到这台设备', body: '完成一次同步后即可使用。如果原设备没有设置同步口令，凭据不会上传，请先在原设备设置。', actionable: false };
    }
}

export function visibleAppFields(fields: AppField[], values: Record<string, string>): AppField[] {
    return fields.filter(field => !field.visible_when ||
        (values[field.visible_when.field] ?? fields.find(f => f.key === field.visible_when?.field)?.default ?? '').trim() === field.visible_when.equals);
}

export function connectionStatus(status?: AppConnection['status']): string {
    return ({ connecting: '等待授权', available: '可用', unchecked: '待验证', auth_required: '需要重新登录', disconnected: '已断开', error: '连接失败' } as const)[status ?? 'unchecked'];
}

export function initialValues(fields: AppField[], config?: Record<string, string>) {
    // A new definition can reuse an old ordinary key for a secret input.
    return activeValues(fields, Object.fromEntries(fields.filter(f => !f.secret && config?.[f.key] !== undefined)
        .map(f => [f.key, config![f.key]])));
}

export function activeValues(fields: AppField[], input: Record<string, string>) {
    const values = Object.fromEntries(fields.map(f => [f.key, input[f.key] ?? (f.default || (f.kind === 'boolean' ? 'false' : ''))]));
    return Object.fromEntries(visibleAppFields(fields, values).map(f => [f.key, values[f.key]]));
}

// Preview only. Rust resolves the published recipe again and requires an exact match.
export function mcpDestination(app: AppDefinition, values: Record<string, string>) {
    const endpoint = app.form?.endpoint;
    if (!endpoint || endpoint.kind === 'fixed') return app.connection.url;
    const input = values[endpoint.field]?.trim();
    if (!input || /[\s\\@%?#]/.test(input) || input.split('/').some(part => part === '.' || part === '..')) return '';
    try {
        if (endpoint.kind === 'region') return new URL(endpoint.choices[input]).href;
        if (endpoint.kind === 'template') {
            if (!/^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/i.test(input)) return '';
            return new URL(endpoint.template.replace('{value}', input)).href;
        }
        const url = new URL(input);
        if (!input.startsWith('https://') || !url.hostname.includes('.') || /^[\d.]+$/.test(url.hostname)
            || /\.(local|localhost|invalid|internal)\.?$/i.test(url.hostname)) return '';
        const path = url.pathname.replace(/\/+$/, '');
        const suffix = endpoint.suffix ?? '';
        if (!path.endsWith(suffix)) {
            if (endpoint.kind === 'full') return '';
            url.pathname = path + suffix;
        }
        return url.href;
    } catch { return ''; }
}

export function formConfirmation(source: AppDefinition, active: AppDefinition, values: Record<string, string>) {
    if (!source.form) return {};
    const {version, fields, connection, form} = source;
    return {expected: {version, fields, connection, form}, method: active.form?.method ?? '', http_destination: mcpDestination(active, values)};
}
