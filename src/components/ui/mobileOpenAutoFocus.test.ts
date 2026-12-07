import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { withMobileOpenAutoFocus } from "./mobileOpenAutoFocus";

function openEvent(container: HTMLElement): Event {
    const event = new Event("focusScope.autoFocusOnMount", { cancelable: true });
    Object.defineProperty(event, "currentTarget", { value: container });
    return event;
}

function panel(html: string): HTMLElement {
    const container = document.createElement("div");
    container.tabIndex = -1;
    container.innerHTML = html;
    document.body.append(container);
    return container;
}

describe("withMobileOpenAutoFocus", () => {
    beforeEach(() => {
        // happy-dom has no layout; treat every element as rendered.
        vi.spyOn(HTMLElement.prototype, "getClientRects").mockReturnValue([{}] as unknown as DOMRectList);
    });
    afterEach(() => {
        vi.restoreAllMocks();
        document.documentElement.classList.remove("aipp-mobile-platform");
        document.body.innerHTML = "";
    });

    it("should focus the panel instead of a text field when opened on mobile", () => {
        document.documentElement.classList.add("aipp-mobile-platform");
        const container = panel('<input type="text" /><button>ok</button>');
        const event = openEvent(container);
        withMobileOpenAutoFocus()(event);
        expect(event.defaultPrevented).toBe(true);
        expect(document.activeElement).toBe(container);
    });

    it("should keep the default when the first tabbable is a button", () => {
        document.documentElement.classList.add("aipp-mobile-platform");
        const container = panel('<button>ok</button><input type="text" />');
        const event = openEvent(container);
        withMobileOpenAutoFocus()(event);
        expect(event.defaultPrevented).toBe(false);
    });

    it("should keep the default on desktop", () => {
        const container = panel('<input type="text" />');
        const event = openEvent(container);
        withMobileOpenAutoFocus()(event);
        expect(event.defaultPrevented).toBe(false);
    });

    it("should respect a caller that already handled the event", () => {
        document.documentElement.classList.add("aipp-mobile-platform");
        const container = panel('<input type="text" />');
        const event = openEvent(container);
        const caller = vi.fn((e: Event) => e.preventDefault());
        withMobileOpenAutoFocus(caller)(event);
        expect(caller).toHaveBeenCalledOnce();
        expect(document.activeElement).not.toBe(container);
    });
});
