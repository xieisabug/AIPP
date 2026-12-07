/**
 * Mobile-only open auto-focus for Radix Dialog / AlertDialog / Sheet content.
 *
 * Radix focuses the first tabbable element when a panel opens. On a phone that is often a
 * text field, so the IME pops up before the user asked to type. When that would happen we
 * focus the panel container instead. Fields that set React `autoFocus` are focused before
 * Radix dispatches this event, so Radix skips it and they keep the keyboard on purpose.
 * Desktop keeps Radix's default.
 */
const FOCUSABLE = 'a[href], button, input, select, textarea, [tabindex], [contenteditable="true"], [contenteditable=""]';
const NON_TEXT_INPUT = new Set(["button", "checkbox", "color", "file", "hidden", "image", "radio", "range", "reset", "submit"]);

export function isTextEntry(element: Element): boolean {
    if (element instanceof HTMLTextAreaElement) return true;
    if (element instanceof HTMLInputElement) return !NON_TEXT_INPUT.has(element.type);
    return element instanceof HTMLElement && element.isContentEditable;
}

export function firstTabbable(container: HTMLElement): HTMLElement | null {
    for (const element of container.querySelectorAll<HTMLElement>(FOCUSABLE)) {
        if (element.tabIndex < 0 || element.hasAttribute("disabled") || element.closest("[hidden], [inert]")) continue;
        if (element.getClientRects().length === 0) continue;
        return element;
    }
    return null;
}

export function withMobileOpenAutoFocus(handler?: (event: Event) => void): (event: Event) => void {
    return (event) => {
        handler?.(event);
        if (event.defaultPrevented) return;
        if (!document.documentElement.classList.contains("aipp-mobile-platform")) return;
        const container = event.currentTarget;
        if (!(container instanceof HTMLElement)) return;
        const first = firstTabbable(container);
        if (!first || !isTextEntry(first)) return;
        event.preventDefault();
        container.focus({ preventScroll: true });
    };
}
