import { useEffect, useRef, type KeyboardEvent } from "react";

// WebKit2 GTK may report isComposing=false during candidate confirmation.
// Restarting composition must cancel the previous grace period.
export function useComposerEnter() {
    const isComposingRef = useRef(false);
    const release = useRef<number | undefined>(undefined);
    useEffect(() => () => window.clearTimeout(release.current), []);

    function isEnter(event: KeyboardEvent) {
        return event.key === "Enter" && !isComposingRef.current && !event.nativeEvent.isComposing;
    }

    function submit(event: KeyboardEvent, send: () => void) {
        if (!isEnter(event) || event.shiftKey) return;
        event.preventDefault();
        if (!event.repeat) send();
    }

    return {
        isEnter,
        submit,
        composition: {
            onCompositionStart() {
                window.clearTimeout(release.current);
                isComposingRef.current = true;
            },
            onCompositionEnd() {
                window.clearTimeout(release.current);
                release.current = window.setTimeout(() => { isComposingRef.current = false; }, 100);
            },
        },
    };
}
