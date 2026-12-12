import { act, renderHook, waitFor } from "@testing-library/react";
import { listen } from "@tauri-apps/api/event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { AssistantListItem } from "@/data/Assistant";
import { useAssistantListListener } from "./useAssistantListListener";

describe("useAssistantListListener", () => {
    beforeEach(() => {
        clearAllMockHandlers();
        vi.clearAllMocks();
    });

    afterEach(() => {
        vi.restoreAllMocks();
    });

    it.each(["assistant_list_changed", "assistant_order_changed"])("registers once per event and dispatches %s to the latest callback", async event => {
        const assistantList: AssistantListItem[] = [
            {
                id: 7,
                name: "Current Assistant",
                assistant_type: 0,
            },
        ];
        mockInvokeHandler("get_assistants", () => assistantList);

        let registeredHandler: (() => Promise<void>) | null = null;
        vi.mocked(listen).mockImplementation(async (name, handler) => {
            if (name !== event) return () => {};
            registeredHandler = async () => {
                await handler({
                    event,
                    id: 1,
                    payload: undefined,
                });
            };
            return () => {
                registeredHandler = null;
            };
        });

        const firstCallback = vi.fn();
        const secondCallback = vi.fn();

        const { rerender } = renderHook(
            ({ onAssistantListChanged }) => useAssistantListListener({ onAssistantListChanged }),
            {
                initialProps: {
                    onAssistantListChanged: firstCallback,
                },
            }
        );

        expect(listen).toHaveBeenCalledTimes(2);
        rerender({ onAssistantListChanged: secondCallback });
        expect(listen).toHaveBeenCalledTimes(2);

        await act(async () => {
            await registeredHandler?.();
        });

        await waitFor(() => {
            expect(secondCallback).toHaveBeenCalledWith(assistantList);
        });
        expect(firstCallback).not.toHaveBeenCalled();
    });
});
