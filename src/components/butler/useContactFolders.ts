import { useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { useDataRefresh } from "@/hooks/useDataRefresh";

export type ContactKind = "assistant" | "group";
export interface ContactFolder {
    id: string;
    kind: ContactKind;
    name: string;
    members: string[];
}
interface Folders { folders: ContactFolder[]; stars: string[] }
const empty: Folders = { folders: [], stars: [] };

function readExpanded() {
    try {
        const value = JSON.parse(localStorage.getItem("butler-expanded-folders") ?? "[]");
        if (Array.isArray(value)) return value.filter((item): item is string => typeof item === "string");
    } catch { /* 本机的展开偏好可以重建。 */ }
    return [];
}

export function useContactFolders() {
    const [snapshot, setSnapshot] = useState<Folders>();
    const [failed, setFailed] = useState(false);
    const [open, setOpen] = useState<string[]>(readExpanded);
    const writes = useRef(Promise.resolve());
    const revision = useRef(0);
    const refresh = useDataRefresh({
        initial: true,
        events: ["feature_config_changed", "assistant_list_changed", "conversation_data_changed"],
        refresh: async current => {
            const version = revision.current;
            await writes.current;
            const data = await invoke<Folders>("get_butler_contact_folders");
            if (!current() || version !== revision.current) return;
            setSnapshot(data);
            setFailed(false);
        },
        onError: error => {
            setFailed(true);
            toast.error(`读取分组失败：${String(error)}`);
        },
    });
    function expand(ids: string[], value = true) {
        setOpen(previous => {
            const next = value ? Array.from(new Set([...previous, ...ids])) : previous.filter(id => !ids.includes(id));
            if (next.length === previous.length) return previous;
            localStorage.setItem("butler-expanded-folders", JSON.stringify(next));
            return next;
        });
    }
    function save(next: Folders) {
        if (!snapshot || failed) return;
        const version = ++revision.current;
        setSnapshot(next);
        writes.current = writes.current
            .then(() => invoke<void>("save_butler_contact_folders", { expected: snapshot, folders: next }))
            .catch(error => {
                toast.error(`保存分组失败：${String(error)}`);
                if (version === revision.current) setSnapshot(snapshot);
            })
            .then(() => { if (version === revision.current) refresh(); });
    }
    const { folders, stars } = snapshot ?? empty;
    function move(ids: string[], target: string | null, newFolder?: ContactFolder) {
        const moving = new Set(ids);
        const next = folders.map(folder => {
            const members = folder.members.filter(id => !moving.has(id));
            if (folder.id === target) members.push(...ids);
            return { ...folder, members };
        });
        if (newFolder) next.unshift(newFolder);
        save({ folders: next, stars });
        if (target && !newFolder) expand([target]);
    }
    function sort(ordered: string[]) {
        const byId = new Map(folders.map(folder => [folder.id, folder]));
        const included = new Set(ordered);
        let index = 0;
        save({ folders: folders.map(f => included.has(f.id) ? byId.get(ordered[index++])! : f), stars });
    }
    function toggleStar(id: string) {
        const starred = stars.includes(id);
        save({ folders, stars: starred ? stars.filter(key => key !== id) : [...stars, id] });
        if (!starred) expand(["star:" + id.split(":")[0]]);
    }
    return {
        folders, stars, open, expand, move, sort, toggleStar, refresh, failed,
        ready: !!snapshot && !failed,
        update: (next: ContactFolder[]) => save({ folders: next, stars }),
    };
}
