import { useEffect } from "react";

export function useProviderQuotaExpiry(
    apiType: string | undefined,
    expiresAt: number | undefined,
    failed: boolean,
    refresh: () => void,
) {
    useEffect(() => {
        if (!failed && expiresAt === undefined) return;
        const retryDelay = (apiType === "antigravity" ? 30 : 15) * 60_000;
        const delay = failed ? retryDelay : Math.max(0, expiresAt! - Date.now());
        const timer = setTimeout(refresh, delay);
        return () => clearTimeout(timer);
    }, [apiType, expiresAt, failed, refresh]);
}
