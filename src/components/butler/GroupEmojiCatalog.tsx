import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export interface ImageEmoji { key: string; name: string; image: string }
const empty = new Map<string, ImageEmoji>();
const Catalog = createContext({ images: empty, error: "", reload: () => {} });
export const useGroupEmojiCatalog = () => useContext(Catalog);

export function GroupEmojiProvider({ children }: { children: ReactNode }) {
    const [images, setImages] = useState(empty);
    const [error, setError] = useState("");
    const [attempt, setAttempt] = useState(0);
    const reload = useCallback(() => setAttempt(n => n + 1), []);
    useEffect(() => {
        let mounted = true;
        let request = 0;
        const refresh = async () => {
            const version = ++request;
            try {
                const rows = await invoke<ImageEmoji[]>("list_group_custom_emoji");
                if (mounted && version === request) {
                    setImages(new Map(rows.map(row => [row.key, row])));
                    setError("");
                }
            } catch (reason) { if (mounted && request === version) setError(String(reason)); }
        };
        const subscription = listen("group_emoji_catalog_changed", refresh);
        void subscription.then(refresh, refresh);
        return () => { mounted = false; void subscription.then(stop => stop()).catch(() => {}); };
    }, [attempt]);
    const value = useMemo(() => ({ images, error, reload }), [images, error, reload]);
    return <Catalog.Provider value={value}>{children}</Catalog.Provider>;
}

export function EmojiGlyph({ emoji, className }: { emoji: string; className?: string }) {
    const asset = useGroupEmojiCatalog().images.get(emoji);
    if (asset?.image.startsWith("data:image/png;base64,")) {
        return <img src={asset.image} alt={asset.name} className={className ?? "size-5 object-contain"} />;
    }
    return <span>{emoji.startsWith("custom:") ? "▧" : emoji}</span>;
}
