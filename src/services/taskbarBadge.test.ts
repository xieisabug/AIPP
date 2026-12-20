import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { updateTaskbarBadge } from "./taskbarBadge";

const windows = vi.hoisted(() => ["chat_ui", "ask", "butler_experiment", "config"]
    .map(label => ({ label, setOverlayIcon: vi.fn(async (_icon?: unknown) => {}) })));
const image = vi.hoisted(() => ({ close: vi.fn() }));
const create = vi.hoisted(() => vi.fn(async () => image));
vi.mock("@tauri-apps/api/window", () => ({ getAllWindows: async () => windows }));
vi.mock("@tauri-apps/api/image", () => ({ Image: { new: create } }));

const fillText = vi.fn();
beforeEach(() => {
    const context = {
        beginPath: vi.fn(), arc: vi.fn(), fill: vi.fn(), fillText,
        measureText: () => ({ actualBoundingBoxLeft: 0, actualBoundingBoxRight: 16,
            actualBoundingBoxAscent: 12, actualBoundingBoxDescent: 0 }),
        getImageData: () => ({ data: new Uint8ClampedArray(32 * 32 * 4) }),
    };
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(context as unknown as CanvasRenderingContext2D);
});
afterEach(() => {
    vi.restoreAllMocks();
    vi.clearAllMocks();
});

it("should cap the number and release each icon after all three windows receive it", async () => {
    for (const count of [1, 99, 100]) await updateTaskbarBadge(count);
    expect(fillText.mock.calls.map(call => call[0])).toEqual(["1", "99", "99+"]);
    expect(image.close).toHaveBeenCalledTimes(3);
    for (const win of windows.slice(0, 3)) expect(win.setOverlayIcon).toHaveBeenLastCalledWith(image);
    expect(windows[3].setOverlayIcon).not.toHaveBeenCalled();
});

it("should clear every window even when an earlier icon is still being created", async () => {
    const first = updateTaskbarBadge(1);
    void updateTaskbarBadge(4);
    void updateTaskbarBadge(0);
    await first;
    expect(create).toHaveBeenCalledTimes(1);
    for (const win of windows.slice(0, 3)) {
        expect(win.setOverlayIcon.mock.calls).toEqual([[image], [undefined]]);
    }
});
