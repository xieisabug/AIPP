import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { MESSAGE_SCROLL_START_GAP_PX } from "./scrollHighlight";

/** Pin the opening bubble while fonts, images and earlier history settle. Hand
 * control back immediately when the reader scrolls, navigates or sends. */
export function useOpeningMessage(container: HTMLDivElement | null, messageId: number | undefined,
    mount: (id: number) => void, end: RefObject<HTMLDivElement | null> | undefined,
    navigation: number, sending: boolean) {
    const [positioned, setPositioned] = useState(false);
    const released = useRef(false);
    useLayoutEffect(() => {
        if (navigation || sending) {
            released.current = true;
            if (end?.current) end.current.style.height = "";
        }
    }, [end, navigation, sending]);
    useLayoutEffect(() => {
        if (!container || messageId === undefined || !end?.current || released.current) return;
        const spacer = end.current;
        let frame = 0;
        let lastMount = -Infinity;
        const align = () => {
            if (released.current) return;
            const item = container.querySelector<HTMLElement>(`[data-message-id="${messageId}"]`);
            const target = item?.closest<HTMLElement>("[data-reading-anchor]") ?? item;
            if (!target || !target.getBoundingClientRect().height) {
                if (performance.now() - lastMount > 100) { mount(messageId); lastMount = performance.now(); }
                return;
            }
            const top = Math.max(0, container.scrollTop + target.getBoundingClientRect().top
                - container.getBoundingClientRect().top - MESSAGE_SCROLL_START_GAP_PX);
            const needed = Math.max(0, Math.ceil(top - (container.scrollHeight - spacer.offsetHeight - container.clientHeight)));
            if (Math.abs(needed - spacer.offsetHeight) > 1) spacer.style.height = `${needed}px`;
            if (Math.abs(container.scrollTop - top) > 1) container.scrollTop = top;
            setPositioned(true);
        };
        const schedule = () => {
            cancelAnimationFrame(frame);
            if (!released.current) frame = requestAnimationFrame(align);
        };
        const release = () => { released.current = true; setPositioned(true); };
        const key = (e: KeyboardEvent) => {
            if (["ArrowDown", "ArrowUp", "PageUp", "PageDown", "Home", "End", " "].includes(e.key)) release();
        };
        const pointer = (e: PointerEvent) => { if (e.target === container) release(); };
        const mutations = new MutationObserver(schedule);
        mutations.observe(container, { childList: true, subtree: true });
        const resize = new ResizeObserver(schedule);
        resize.observe(container);
        if (container.firstElementChild) resize.observe(container.firstElementChild);
        container.addEventListener("wheel", release, { passive: true });
        container.addEventListener("touchmove", release, { passive: true });
        container.addEventListener("pointerdown", pointer);
        container.addEventListener("keydown", key);
        align();
        schedule();
        return () => {
            cancelAnimationFrame(frame);
            mutations.disconnect(); resize.disconnect();
            container.removeEventListener("wheel", release);
            container.removeEventListener("touchmove", release);
            container.removeEventListener("pointerdown", pointer);
            container.removeEventListener("keydown", key);
        };
    }, [container, end, messageId, mount]);
    return messageId === undefined || positioned || navigation > 0 || sending;
}
