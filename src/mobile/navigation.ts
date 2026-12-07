export type MobileRoute = "chat_ui" | "config" | "collections" | "preview";
/** `collectionId` marks a preview opened from an existing collection item (no re-save offered). */
export interface MobilePreview { language: string; code: string; title?: string; collectionId?: number; conversationId?: number }
export function previewMobile(detail: MobilePreview): void {
    window.dispatchEvent(new CustomEvent("aipp:mobile-preview", { detail }));
}

export function navigateMobile(route: MobileRoute): void {
    if (route !== "config") cancelMobileConfigNavigation();
    window.dispatchEvent(new CustomEvent("aipp:mobile-navigate", { detail: route }));
}

export interface MobileConfigNavigation { menu: string; subNav?: string }
let pendingConfigNavigation: MobileConfigNavigation | null = null;
const configNavigationListeners = new Set<(target: MobileConfigNavigation) => void>();

export function cancelMobileConfigNavigation(): void {
    pendingConfigNavigation = null;
}

/** Retain the destination until the lazy settings page is ready, without a timer. */
export function navigateMobileConfig(menu: string, subNav?: string): void {
    pendingConfigNavigation = { menu, subNav };
    navigateMobile("config");
    deliverConfigNavigation();
}

function deliverConfigNavigation(): void {
    const target = pendingConfigNavigation;
    if (!target || configNavigationListeners.size === 0) return;
    pendingConfigNavigation = null;
    for (const listener of configNavigationListeners) listener(target);
}

export function subscribeMobileConfigNavigation(listener: (target: MobileConfigNavigation) => void): () => void {
    configNavigationListeners.add(listener);
    deliverConfigNavigation();
    return () => { configNavigationListeners.delete(listener); };
}

/** Pop the current page without consulting page back handlers (e.g. after a leave prompt confirmed). */
export function popMobile(): void {
    cancelMobileConfigNavigation();
    window.dispatchEvent(new CustomEvent("aipp:mobile-pop"));
}

export function isMobileRoute(value: unknown): value is MobileRoute {
    return value === "chat_ui" || value === "config" || value === "collections" || value === "preview";
}

/** Returns true when the handler consumed the back press (the shell must not pop the page). */
export type MobileBackHandler = () => boolean;

const backHandlers = new Map<MobileRoute, MobileBackHandler[]>();
const backHandlerListeners = new Set<() => void>();

function notifyBackHandlersChanged(): void {
    for (const listener of backHandlerListeners) listener();
}

/** Let a page intercept system back before MobileShell pops it; the latest registration runs first. */
export function registerMobileBackHandler(route: MobileRoute, handler: MobileBackHandler): () => void {
    backHandlers.set(route, [...(backHandlers.get(route) ?? []), handler]);
    notifyBackHandlersChanged();
    return () => {
        backHandlers.set(route, (backHandlers.get(route) ?? []).filter(item => item !== handler));
        notifyBackHandlersChanged();
    };
}

export function hasMobileBackHandlers(route: MobileRoute): boolean {
    return (backHandlers.get(route)?.length ?? 0) > 0;
}

export function subscribeMobileBackHandlersChanged(listener: () => void): () => void {
    backHandlerListeners.add(listener);
    return () => { backHandlerListeners.delete(listener); };
}

export function runMobileBackHandlers(route: MobileRoute): boolean {
    return [...(backHandlers.get(route) ?? [])].reverse().some(handler => handler());
}
