import { useEffect, useRef, useState, type RefObject } from "react";
import { useFocusedWindow } from "@/hooks/useFocusedWindow";
import { markRepliesRead } from "@/services/butlerGroupService";

/** Only the speaker and bubble are observed. Cards above or below a reply,
 * virtual overscan and the area covered by the composer do not count. */
export function useVisibleGroupReplies(groupId: number, root: RefObject<HTMLDivElement | null>, latest?: number) {
    const focused = useFocusedWindow();
    const seen = useRef(new Set<number>());
    const [latestBelow, setLatestBelow] = useState(false);
    useEffect(() => {
        const container = root.current;
        if (!container) return;
        const composer = container.closest('[data-aipp-slot="butler-group-chat"]')
            ?.querySelector('[data-aipp-slot="chat-input-area-container"]');
        let frame = 0;
        let disposed = false;
        let retry: ReturnType<typeof setTimeout>;
        const scan = () => {
            if (container.dataset.restoringReading) return;
            const bounds = container.getBoundingClientRect();
            const input = composer?.getBoundingClientRect();
            const bottom = input?.height ? Math.min(input.top, bounds.bottom) : bounds.bottom;
            if (bottom <= bounds.top) return;
            const visible: number[] = [];
            let firstInView: number | undefined;
            let latestTop: number | undefined;
            for (const row of container.querySelectorAll<HTMLElement>("[data-group-reply-seq]")) {
                if (getComputedStyle(row).visibility === "hidden") continue;
                const seq = Number(row.dataset.groupReplySeq);
                const rect = row.getBoundingClientRect();
                if (seq === latest) latestTop = rect.top;
                if (rect.height <= 0 || Math.min(rect.bottom, bottom) - Math.max(rect.top, bounds.top) < Math.min(24, rect.height)) continue;
                firstInView ??= seq;
                if (!seen.current.has(seq)) visible.push(seq);
            }
            setLatestBelow(latestTop !== undefined ? latestTop >= bottom : latest !== undefined
                && (firstInView ?? Number(container.querySelector<HTMLElement>("[data-group-message-seq]")?.dataset.groupMessageSeq)) < latest);
            if (!focused || document.hidden || !document.hasFocus() || !visible.length) return;
            visible.forEach(seq => seen.current.add(seq));
            void markRepliesRead(groupId, Math.max(...visible), true, visible).catch(error => {
                visible.forEach(seq => seen.current.delete(seq));
                if (disposed) return;
                console.warn("记录群聊已读失败", error);
                clearTimeout(retry);
                retry = setTimeout(schedule, 1000);
            });
        };
        function schedule() {
            cancelAnimationFrame(frame);
            frame = requestAnimationFrame(scan);
        }
        const mutations = new MutationObserver(schedule);
        mutations.observe(container, { childList: true, subtree: true, attributes: true, attributeFilter: ["style", "data-restoring-reading"] });
        const resize = new ResizeObserver(schedule);
        resize.observe(container);
        if (composer) resize.observe(composer);
        container.addEventListener("scroll", schedule, { passive: true });
        schedule();
        return () => {
            disposed = true;
            clearTimeout(retry); cancelAnimationFrame(frame);
            mutations.disconnect(); resize.disconnect();
            container.removeEventListener("scroll", schedule);
        };
    }, [focused, groupId, root, latest]);
    return latestBelow;
}
