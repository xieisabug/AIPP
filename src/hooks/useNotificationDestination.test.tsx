import { renderHook, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { useNotificationDestination } from "./useNotificationDestination";

const { listen, invoke } = vi.hoisted(() => ({
    listen: vi.fn<(name: string, read: () => void) => Promise<() => void>>(),
    invoke: vi.fn(),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({ getCurrentWebviewWindow: () => ({ listen }) }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

it("should open a pending notification after window startup and handle later clicks in order", async () => {
    const open = vi.fn();
    const stop = vi.fn();
    let registered!: (stop: () => void) => void;
    listen.mockImplementation(() => new Promise(resolve => { registered = resolve; }));
    const targets = [
        { kind: "contact", id: 41, assistant: 7 },
        { kind: "group", id: 42 },
        { kind: "contact", id: 43, assistant: 8 },
    ];
    for (const target of targets) invoke.mockResolvedValueOnce(target);

    const hook = renderHook(({ ready }) => useNotificationDestination(ready, open), {
        initialProps: { ready: false },
    });
    expect(listen).not.toHaveBeenCalled();
    hook.rerender({ ready: true });
    expect(invoke).not.toHaveBeenCalled();
    registered(stop);
    await waitFor(() => expect(open).toHaveBeenCalledWith(targets[0]));
    const [, click] = listen.mock.calls[0];
    click();
    click();
    await waitFor(() => expect(open.mock.calls.map(([target]) => target)).toEqual(targets));
    expect(invoke).toHaveBeenCalledWith("take_notification_destination");
    hook.unmount();
    await waitFor(() => expect(stop).toHaveBeenCalledOnce());
});
