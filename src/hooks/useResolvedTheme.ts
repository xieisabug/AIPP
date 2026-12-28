import { useSyncExternalStore } from "react";
import type { ResolvedTheme } from "./useTheme";

const listeners = new Set<() => void>();
let observer: MutationObserver | undefined;

function subscribe(notify: () => void) {
    listeners.add(notify);
    if (!observer) {
        observer = new MutationObserver(() => listeners.forEach(listener => listener()));
        observer.observe(document.documentElement, { attributes: true, attributeFilter: ["class"] });
    }
    return () => {
        listeners.delete(notify);
        if (listeners.size === 0) {
            observer?.disconnect();
            observer = undefined;
        }
    };
}

function readTheme(): ResolvedTheme {
    return document.documentElement.classList.contains("dark") ? "dark" : "light";
}

/** 只读窗口已应用的主题，包含首屏预加载。 */
export function useResolvedTheme() {
    return useSyncExternalStore(subscribe, readTheme, () => "light" as const);
}
