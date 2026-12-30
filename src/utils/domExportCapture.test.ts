import { afterEach, describe, expect, it, vi } from "vitest";
import {
    createExportFrameHost,
    findLiveMessageBubble,
    prepareClonedBubbleForExport,
} from "./domExportCapture";
import { resolveExportTheme } from "./exportTheme";

function mockRect(el: HTMLElement, width: number, height: number) {
    vi.spyOn(el, "getBoundingClientRect").mockReturnValue({
        width,
        height,
        top: 0,
        left: 0,
        right: width,
        bottom: height,
        x: 0,
        y: 0,
        toJSON: () => ({}),
    } as DOMRect);
}

describe("domExportCapture live bubble discovery and cloning", () => {
    afterEach(() => {
        document.body.innerHTML = "";
        vi.restoreAllMocks();
    });

    it("should locate standalone and merged live message bubbles while skipping segmented or collapsed ones", () => {
        const standalone = document.createElement("div");
        standalone.setAttribute("data-bubble-entry-id", "42");
        document.body.appendChild(standalone);
        mockRect(standalone, 680, 220);

        expect(findLiveMessageBubble(42)).toBe(standalone);

        const merged = document.createElement("div");
        merged.setAttribute("data-bubble-entry-id", "99");
        merged.setAttribute("data-bubble-entry-members", "98,99");
        document.body.appendChild(merged);
        mockRect(merged, 640, 300);

        expect(findLiveMessageBubble(98)).toBe(merged);

        // Segmented virtualized row must not be cloned directly
        const segWrapper = document.createElement("div");
        segWrapper.setAttribute("data-merged-segment", "last");
        const segBubble = document.createElement("div");
        segBubble.setAttribute("data-bubble-entry-id", "120");
        segWrapper.appendChild(segBubble);
        document.body.appendChild(segWrapper);
        mockRect(segBubble, 640, 120);

        expect(findLiveMessageBubble(120)).toBeNull();

        // Collapsed long user message must fall back to full uncollapsed render
        const collapsedBubble = document.createElement("div");
        collapsedBubble.setAttribute("data-bubble-entry-id", "150");
        const toggle = document.createElement("button");
        toggle.setAttribute("aria-expanded", "false");
        toggle.textContent = "展开";
        collapsedBubble.appendChild(toggle);
        document.body.appendChild(collapsedBubble);
        mockRect(collapsedBubble, 520, 180);

        expect(findLiveMessageBubble(150)).toBeNull();
    });

    it("should strip interactive toolbars and shine overlays while keeping bubble theme classes and content", () => {
        const bubble = document.createElement("div");
        bubble.className = "group relative inline-block max-w-[65%] px-5 py-4 rounded-2xl border border-border bg-background text-foreground";
        bubble.innerHTML = `
            <div class="pointer-events-none absolute inset-0 motion-safe:animate-shine"></div>
            <div class="prose prose-sm"><p>核心回复内容</p></div>
            <div class="code-toolbar"><button title="复制代码">Copy</button></div>
            <div class="code-toolbar"><button aria-label="复制代码" title="">Copy</button></div>
            <div data-aipp-slot="message-action-bar"><button>导出消息</button></div>
            <div data-aipp-slot="chat-table-tools"><button>全屏预览表格</button></div>
        `;
        document.body.appendChild(bubble);
        mockRect(bubble, 760, 260);

        const theme = resolveExportTheme();
        const { element, targetBubbleWidth } = prepareClonedBubbleForExport(bubble, theme);

        expect(targetBubbleWidth).toBe(760);
        expect(element.className).toContain("rounded-2xl");
        expect(element.className).toContain("border-border");
        expect(element.querySelector('[data-aipp-slot="message-action-bar"]')).toBeNull();
        expect(element.querySelector('[data-aipp-slot="chat-table-tools"]')).toBeNull();
        expect(element.querySelector('[class*="animate-shine"]')).toBeNull();
        expect(element.querySelector('button[title="复制代码"]')).toBeNull();
        expect(element.querySelector('button[aria-label="复制代码"]')).toBeNull();
        expect(element.textContent).toContain("核心回复内容");
        expect(element.style.boxShadow).toBe(theme.backdrop.cardShadow);
        expect(element.style.width).toBe("100%");
    });

    it("should build an offscreen host with an in-flow theme gradient capture frame", () => {
        const theme = resolveExportTheme();
        const { host, frame, slot } = createExportFrameHost(theme, 700);

        expect(host.style.position).toBe("fixed");
        expect(frame.style.position).toBe("relative");
        expect(frame.style.backgroundImage).toContain("linear-gradient(");
        expect(frame.style.width).toBe("788px");
        expect(slot.style.width).toBe("700px");
    });
});
