import { triggerMobileHapticNative, type MobileHapticStyle } from "@/services/mobileNativeService";
import { isAndroid } from "@/services/mobileFileService";

const HAPTICS_STORAGE_KEY = "aipp:mobile-haptics-enabled";

let cachedEnabled: boolean | null = null;
let androidPlatformPromise: Promise<boolean> | null = null;
let androidPlatformResolved: boolean | null = null;

function resolveAndroid(): Promise<boolean> {
    if (androidPlatformResolved !== null) {
        return Promise.resolve(androidPlatformResolved);
    }
    if (!androidPlatformPromise) {
        androidPlatformPromise = isAndroid()
            .then((ok) => {
                androidPlatformResolved = ok;
                return ok;
            })
            .catch(() => {
                androidPlatformResolved = false;
                return false;
            });
    }
    return androidPlatformPromise;
}

function readStoredEnabled(): boolean {
    if (cachedEnabled !== null) return cachedEnabled;
    try {
        const raw = window.localStorage.getItem(HAPTICS_STORAGE_KEY);
        if (raw === "false" || raw === "0") {
            cachedEnabled = false;
            return false;
        }
    } catch {
        // Ignore storage errors in restricted environments.
    }
    cachedEnabled = true;
    return true;
}

export function isMobileHapticsEnabled(): boolean {
    return readStoredEnabled();
}

export function setMobileHapticsEnabled(enabled: boolean): void {
    cachedEnabled = enabled;
    try {
        window.localStorage.setItem(HAPTICS_STORAGE_KEY, enabled ? "true" : "false");
    } catch {
        // Ignore storage errors.
    }
}

/**
 * Trigger a short tactile feedback on Android for explicit interactions
 * (send message, long-press menu, delete confirmation, turn scrubber tick).
 * Silently degrades on desktop / unsupported devices and respects the user toggle.
 */
export function triggerHaptic(style: MobileHapticStyle): void {
    if (!readStoredEnabled()) {
        return;
    }
    if (androidPlatformResolved === false) {
        return;
    }
    if (androidPlatformResolved === true) {
        void triggerMobileHapticNative(style);
        return;
    }
    void resolveAndroid().then((ok) => {
        if (ok && readStoredEnabled()) {
            void triggerMobileHapticNative(style);
        }
    });
}
