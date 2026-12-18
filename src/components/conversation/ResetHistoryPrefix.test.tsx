import { render } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { Message } from "@/data/Conversation";
import { ResetHistoryPrefix } from "./ResetHistoryPrefix";

vi.mock("../MessageItem", () => ({ default: (props: { message: Message; onMessageEdit?: unknown; onMessageRegenerate?: unknown }) => {
    expect(props.onMessageEdit).toBeUndefined();
    expect(props.onMessageRegenerate).toBeUndefined();
    return <div>{props.message.content}</div>;
} }));

afterEach(() => vi.unstubAllGlobals());

it("should preserve the visible row before paint when adding history with nonuniform heights", () => {
    const container = document.createElement("div");
    Object.defineProperties(container, { clientHeight: { value: 400 }, scrollHeight: { value: 2000 } });
    container.getBoundingClientRect = () => ({ top: 50, bottom: 450 } as DOMRect);
    const tree = (ids: number[]) => <ResetHistoryPrefix container={container} highlight={new Set()} target={null}
        empty={false} rows={ids.map(id => ({ id, content: String(id), message_type: "user" }) as Message)} />;
    const view = render(tree([3, 4]));
    container.scrollTop = 230;
    const anchor = view.container.querySelector<HTMLElement>('[data-reset-row="3"]')!;
    anchor.getBoundingClientRect = () => {
        const top = (anchor.previousElementSibling ? 513 : 0) + 250 - container.scrollTop;
        return { top, bottom: top + 100 } as DOMRect;
    };
    const before = anchor.getBoundingClientRect().top;
    view.rerender(tree([1, 2, 3, 4]));
    expect(container.scrollTop).toBe(743);
    expect(anchor.getBoundingClientRect().top).toBe(before);
    expect(anchor.isConnected).toBe(true);
});

it("should keep a bounded DOM when reaching a search hit in thousands of archived messages", () => {
    const container = document.createElement("div");
    const rows = Array.from({ length: 2000 }, (_, id) => ({
        id: id + 1, content: String(id + 1), message_type: "user",
    }) as Message);
    const tree = (target: number | null) => <ResetHistoryPrefix container={container}
        highlight={new Set()} target={target} empty rows={rows} />;
    const view = render(tree(null));
    expect(view.container.querySelectorAll("[data-reset-row]").length).toBeLessThan(20);
    expect(view.queryByText("84")).toBeNull();
    view.rerender(tree(84));
    expect(view.getByText("84")).toBeInTheDocument();
    expect(view.container.querySelectorAll("[data-reset-row]").length).toBeLessThan(20);
});

it("should release the reset height when sending from a distant history search hit", () => {
    const container = document.createElement("div");
    const rows = Array.from({ length: 30 }, (_, id) => ({
        id, message_type: id === 29 ? "butler_reset" : "user", content: String(id),
    }) as Message);
    const tree = (empty: boolean, target: number | null) => <ResetHistoryPrefix
        container={container} rows={rows} highlight={new Set()} target={target} empty={empty} />;
    const view = render(tree(true, null));
    const notice = view.getByText("29").parentElement!;
    const root = notice.parentElement!;
    notice.getBoundingClientRect = () => ({ height: 704 } as DOMRect);
    view.rerender(tree(true, null));
    view.rerender(tree(true, 1));
    expect(notice.isConnected).toBe(false);
    const before = parseFloat(root.style.paddingBottom);
    view.rerender(tree(false, 1));
    expect(before - parseFloat(root.style.paddingBottom)).toBe(704 - 24);
});

it("should hold the reading paragraph when an image above it loads inside the same bubble", () => {
    let resize!: () => void;
    vi.stubGlobal("ResizeObserver", class {
        constructor(callback: () => void) { resize = callback; }
        observe() {}
        disconnect() {}
    });
    const container = document.createElement("div");
    Object.defineProperties(container, { clientHeight: { value: 500 }, scrollHeight: { value: 4000 } });
    container.getBoundingClientRect = () => ({ top: 48, bottom: 548 } as DOMRect);
    const view = render(<ResetHistoryPrefix container={container} highlight={new Set()} target={null}
        empty={false} rows={[{ id: 1, content: "长回复", message_type: "response" } as Message]} />);
    const row = view.container.querySelector<HTMLElement>("[data-reset-row]")!;
    const text = document.createElement("p");
    row.append(text);
    let growth = 0;
    container.scrollTop = 300;
    row.parentElement!.getBoundingClientRect = () => ({ top: -container.scrollTop, bottom: 500 } as DOMRect);
    row.getBoundingClientRect = () => ({ top: -container.scrollTop, bottom: 400, height: 700 + growth } as DOMRect);
    text.getBoundingClientRect = () => ({ top: 440 + growth - container.scrollTop } as DOMRect);
    container.dispatchEvent(new Event("scroll"));
    growth = 264;
    resize();
    expect(text.getBoundingClientRect().top).toBe(140);
    resize();
    expect(container.scrollTop).toBe(564);
});
