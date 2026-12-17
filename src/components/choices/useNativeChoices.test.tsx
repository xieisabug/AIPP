import { renderHook, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { useNativeChoices } from "./useNativeChoices";

vi.mock("./InlineChoicesCard", () => ({ default: () => null }));

it("keeps unanswered choices but removes previous deliveries in Ask only", async () => {
    mockInvokeHandler("list_native_choices", () => [["finished", 12], ["open", 13], ["new", 22], ["ended", null]]);
    mockInvokeHandler("get_present_choices", args => args?.requestId === "open" ? {} : { decision: { status: "selected" } });
    const { result, rerender } = renderHook(({ turn }: { turn?: number }) => useNativeChoices(83, true, turn),
        { initialProps: { turn: 11 } as { turn?: number } });
    const ids = () => result.current?.map(item => item.requestId);
    await waitFor(() => expect(ids()).toEqual(["finished", "open", "new"]));
    rerender({ turn: 21 });
    await waitFor(() => expect(ids()).toEqual(["open", "new"]));
    rerender({});
    await waitFor(() => expect(ids()).toEqual(["finished", "open", "new", "ended"]));
});
