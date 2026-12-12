import { invoke } from "@tauri-apps/api/core";

const legacyKey = "butler-contact-order";

function legacyOrder(): string[] {
    try {
        const ids: unknown = JSON.parse(localStorage.getItem(legacyKey) ?? "[]");
        return Array.isArray(ids) ? ids.filter((id): id is string => typeof id === "string" && /^(assistant|group):[1-9]\d*$/.test(id)) : [];
    } catch { return []; }
}

export async function loadContactOrder(legacy = legacyOrder()) {
    const order = await invoke<string[]>("get_butler_contact_order", { legacy });
    if (legacy.length) localStorage.removeItem(legacyKey);
    return order;
}

// 老版本的顺序只在 WebView 中。首次打开设置时先迁移，后端再按同一顺序返回列表。
export async function migrateLegacyContactOrder() {
    const legacy = legacyOrder();
    if (legacy.length) await loadContactOrder(legacy);
}
