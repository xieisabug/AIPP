import { useSyncExternalStore } from "react";
import { WifiOff } from "lucide-react";

function subscribe(onChange: () => void) {
    window.addEventListener("online", onChange);
    window.addEventListener("offline", onChange);
    return () => {
        window.removeEventListener("online", onChange);
        window.removeEventListener("offline", onChange);
    };
}

export default function MobileOfflineBanner() {
    const offline = useSyncExternalStore(subscribe, () => navigator.onLine === false);
    if (!offline) return null;
    return (
        <div role="status" className="flex shrink-0 items-center gap-2 border-b border-border bg-muted px-4 py-2 text-sm text-foreground">
            <WifiOff aria-hidden="true" className="size-4 shrink-0 text-muted-foreground" />
            当前无网络
        </div>
    );
}
