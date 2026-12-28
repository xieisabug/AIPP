import { it, expect } from "vitest";
import { shouldHandleConversationRequest } from "./conversationRequest";

it("should scope requests to member sessions before the active conversation", () => {
    expect(shouldHandleConversationRequest(2, 1, [2, 3])).toBe(true);
    expect(shouldHandleConversationRequest(1, 1, [2, 3])).toBe(false);
    expect(shouldHandleConversationRequest(1, 1, [])).toBe(true);
    expect(shouldHandleConversationRequest(2, 1)).toBe(false);
    expect(shouldHandleConversationRequest(undefined, 1)).toBe(true);
    expect(shouldHandleConversationRequest(2)).toBe(true);
});
