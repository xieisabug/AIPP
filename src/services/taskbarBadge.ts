const size = 32;
const chatWindows = new Set(["chat_ui", "butler_experiment", "ask"]);

export function drawUnreadBadge(count: number): HTMLCanvasElement {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = size;
    const ctx = canvas.getContext("2d")!;
    const text = count > 99 ? "99+" : String(count);
    const center = size / 2;
    ctx.fillStyle = "#25252f";
    ctx.beginPath();
    ctx.arc(center, center, center, 0, 2 * Math.PI);
    ctx.fill();
    ctx.fillStyle = "#fff";
    ctx.font = `bold ${[0, 25, 21, 16][text.length]}px "Segoe UI", sans-serif`;
    const metrics = ctx.measureText(text);
    const x = center + (metrics.actualBoundingBoxLeft - metrics.actualBoundingBoxRight) / 2;
    const y = center + (metrics.actualBoundingBoxAscent - metrics.actualBoundingBoxDescent) / 2;
    ctx.fillText(text, x, y);
    return canvas;
}

async function createIcon(count: number) {
    const { Image } = await import("@tauri-apps/api/image");
    const canvas = drawUnreadBadge(count);
    const rgba = canvas.getContext("2d")!.getImageData(0, 0, size, size).data;
    return Image.new(new Uint8Array(rgba.buffer), size, size);
}

async function applyBadge(count: number) {
    const { getAllWindows } = await import("@tauri-apps/api/window");
    const windows = (await getAllWindows()).filter(win => chatWindows.has(win.label));
    const icon = count > 0 ? await createIcon(count) : undefined;
    try {
        // Windows 合并任务栏按钮时会恢复同组窗口之前的角标，清零也要覆盖每个窗口。
        await Promise.all(windows.map(win => win.setOverlayIcon(icon).catch(error => {
            console.warn("更新任务栏未读角标失败", win.label, error);
        })));
    } finally {
        await icon?.close();
    }
}

// 只在 chat_ui 里写角标。串行提交，避免较慢的图片创建覆盖后来的已读状态。
let pending: number | undefined;
let updating = false;
export async function updateTaskbarBadge(count: number) {
    pending = count;
    if (updating) return;
    updating = true;
    while (pending !== undefined) {
        const next = pending;
        pending = undefined;
        try {
            await applyBadge(next);
        } catch (error) {
            console.warn("更新任务栏未读角标失败", error);
        }
    }
    updating = false;
}
