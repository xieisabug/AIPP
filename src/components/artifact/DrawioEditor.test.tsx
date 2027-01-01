import { createRef } from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import DrawioEditor, { DrawioHistory, type DrawioGuard } from "./DrawioEditor";

const original = "<mxfile><diagram>old</diagram></mxfile>";
const changed = "<mxfile><diagram>changed</diagram></mxfile>";
const base = { conversation_id: 5, artifact_key: "demo", version: 1 };
const props = { xml: original, version: base, onExport: vi.fn() };

function message(event: string, xml = changed, origin = "https://embed.diagrams.net") {
    const frame = screen.getByTitle("Draw.io") as HTMLIFrameElement;
    act(() => {
        window.dispatchEvent(new MessageEvent("message", {
            origin, source: frame.contentWindow, data: JSON.stringify({ event, xml }),
        }));
    });
}

describe("Draw.io editing", () => {
    beforeEach(() => {
        // 保留 iframe 的真实 contentWindow 和 src 属性，不让 happy-dom 去联网。
        vi.spyOn(HTMLIFrameElement.prototype, "src", "get").mockReturnValue("about:blank");
        vi.clearAllMocks();
        const storage = new Map<string, string>();
        vi.stubGlobal("localStorage", {
            getItem: (key: string) => storage.get(key) ?? null,
            setItem: (key: string, value: string) => storage.set(key, value),
            removeItem: (key: string) => storage.delete(key),
        });
        mockInvokeHandler("save_drawio", () => 2);
    });
    afterEach(() => {
        vi.restoreAllMocks();
        clearAllMockHandlers();
        vi.unstubAllGlobals();
    });

    it("should keep a draft until a confirmed save and keep the editor mounted", async () => {
        const saved = vi.fn();
        const view = render(<DrawioEditor {...props} onSaved={saved} />);
        expect(screen.getByTitle("Draw.io").getAttribute("src")).toContain("saveAndExit=0");
        expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
        message("save", changed, "https://example.com");
        message("autosave");
        expect(screen.getByRole("button", { name: "保存" })).toBeEnabled();
        expect(invoke).not.toHaveBeenCalled();
        view.unmount();
        const reopened = render(<DrawioEditor {...props} onSaved={saved} />);
        fireEvent.click(screen.getByText("恢复草稿"));
        const frame = screen.getByTitle("Draw.io");
        fireEvent.click(screen.getByRole("button", { name: "保存" }));
        expect(await screen.findByText("已保存 · v2")).toBeVisible();
        expect(saved).toHaveBeenCalledWith(2, changed);
        expect(invoke).toHaveBeenCalledWith("save_drawio", { target: { kind: "version", base }, xml: changed });
        expect(screen.getByTitle("Draw.io")).toBe(frame);
        reopened.unmount();
        render(<DrawioEditor {...props} />);
        expect(screen.queryByText("恢复草稿")).toBeNull();
    });

    it("should retain unsaved work on conflict and allow cancelling or discarding on close", async () => {
        mockInvokeHandler("save_drawio", () => { throw new Error("已有新版 v2"); });
        const guard = createRef<DrawioGuard>();
        const close = vi.fn();
        render(<DrawioEditor {...props} guard={guard} latest={2} />);
        message("save");
        expect(await screen.findByRole("alert")).toHaveTextContent("已有新版");
        fireEvent.click(screen.getByText("导出副本"));
        expect(props.onExport).toHaveBeenCalledWith(changed);
        act(() => guard.current!.beforeLeave(close));
        fireEvent.click(screen.getByText("取消"));
        expect(close).not.toHaveBeenCalled();
        act(() => guard.current!.beforeLeave(close));
        fireEvent.click(screen.getByRole("button", { name: "放弃修改" }));
        expect(close).toHaveBeenCalledOnce();
        expect(guard.current!.dirty()).toBe(false);
    });

    it("should base the next save on the committed version if edits arrive during saving", async () => {
        let finish!: (n: number) => void;
        mockInvokeHandler("save_drawio", () => new Promise<number>((resolve) => { finish = resolve; }));
        render(<DrawioEditor {...props} />);
        message("save");
        const newer = changed.replace("changed", "newer");
        message("autosave", newer);
        await act(async () => finish(2));
        expect(await screen.findByText("仍有未保存的修改")).toBeVisible();
        message("save", newer);
        expect(invoke).toHaveBeenLastCalledWith("save_drawio", {
            target: { kind: "version", base: { ...base, version: 2 } }, xml: newer,
        });
        await act(async () => finish(3));
    });

    it("should write only the collection copy when editing a favorite", async () => {
        mockInvokeHandler("save_drawio", () => null);
        render(<DrawioEditor xml={original} collectionId={4} onExport={props.onExport} />);
        message("save");
        expect(await screen.findByText("已保存到收藏")).toBeVisible();
        expect(invoke).toHaveBeenCalledWith("save_drawio", { target: { kind: "collection", id: 4, original }, xml: changed });
    });

    it("should restore history as a new version against the latest base", async () => {
        mockInvokeHandler("save_drawio", () => 4);
        const select = vi.fn();
        render(<DrawioHistory {...props} latest={3} onSelect={select} />);
        fireEvent.click(screen.getByText("恢复为新版本"));
        await waitFor(() => expect(select).toHaveBeenCalledWith(4));
        expect(invoke).toHaveBeenCalledWith("save_drawio", {
            target: { kind: "version", base: { ...base, version: 3 } }, xml: original,
        });
    });

    it("should hide the embedded save button for temporary previews", () => {
        render(<DrawioEditor xml={original} onExport={props.onExport} />);
        expect(screen.queryByRole("button", { name: "保存" })).toBeNull();
        expect(screen.getByTitle("Draw.io").getAttribute("src")).toContain("noSaveBtn=1");
        message("save");
        expect(invoke).not.toHaveBeenCalled();
    });
});
