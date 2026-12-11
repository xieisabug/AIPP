export interface ArtifactRuntimeConfig {
    db_id?: string;
    assistant_id?: number;
}

const ARTIFACT_RUNTIME_CONFIG_PREFIX = 'artifact_config_';
// Legacy key for migration
const LEGACY_ARTIFACT_RUNTIME_CONFIG_KEY = 'artifact_preview_config';

/**
 * Get the storage key for a specific conversation
 */
function getConfigKey(conversationId?: string | number): string {
    if (!conversationId) {
        return LEGACY_ARTIFACT_RUNTIME_CONFIG_KEY;
    }
    return `${ARTIFACT_RUNTIME_CONFIG_PREFIX}${conversationId}`;
}

/**
 * Load artifact runtime config for a specific conversation.
 * If no conversationId is provided, falls back to legacy global config.
 */
export function loadArtifactRuntimeConfig(conversationId?: string | number): ArtifactRuntimeConfig {
    if (typeof window === 'undefined') {
        return {};
    }

    const key = getConfigKey(conversationId);

    try {
        const stored = window.localStorage.getItem(key);
        if (stored) {
            const parsed = JSON.parse(stored) as ArtifactRuntimeConfig;
            return {
                db_id: typeof parsed.db_id === 'string' ? parsed.db_id : undefined,
                assistant_id: typeof parsed.assistant_id === 'number' ? parsed.assistant_id : undefined,
            };
        }
    } catch {
        // ignore invalid storage entries
    }

    return {};
}

/**
 * Persist artifact runtime config for a specific conversation.
 */
export function persistArtifactRuntimeConfig(config: ArtifactRuntimeConfig, conversationId?: string | number): void {
    if (typeof window === 'undefined') {
        return;
    }

    const key = getConfigKey(conversationId);

    try {
        // Keep the old DB name only as a hint for manually reconnecting legacy data.
        const payload: ArtifactRuntimeConfig = { db_id: loadArtifactRuntimeConfig(conversationId).db_id };
        if (typeof config.assistant_id === 'number') {
            payload.assistant_id = config.assistant_id;
        }
        window.localStorage.setItem(key, JSON.stringify(payload));
    } catch {
        // ignore storage errors
    }
}

/**
 * Clear artifact config for a specific conversation (e.g., when conversation is deleted)
 */
export function clearArtifactRuntimeConfig(conversationId: string | number): void {
    if (typeof window === 'undefined') {
        return;
    }

    const key = getConfigKey(conversationId);
    try {
        window.localStorage.removeItem(key);
    } catch {
        // ignore errors
    }
}
