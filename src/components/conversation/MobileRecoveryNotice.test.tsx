import { describe, expect, it } from "vitest";
import { recoveryNotices } from "./MobileRecoveryNotice";

describe("recoveryNotices", () => {
    it("should include traceable conversation id, stage and reason when interrupted", () => {
        const notices = recoveryNotices({
            conversation_id: 77,
            local_running: false,
            unknown_tool_ids: [],
            incomplete_message_ids: [101],
            missing_attachment_ids: [],
            interruption: {
                conversation_id: 77,
                stage: "stream",
                reason: "TLS connection reset by peer",
                occurred_at: "2026-12-07T03:00:00Z",
            },
        });
        expect(notices[0]).toContain("#77");
        expect(notices[0]).toContain("stream");
        expect(notices[0]).toContain("TLS connection reset by peer");
        expect(notices[1]).toContain("101");
    });

    it("should omit interruption notice while conversation is actively running", () => {
        const notices = recoveryNotices({
            conversation_id: 77,
            local_running: true,
            unknown_tool_ids: [],
            incomplete_message_ids: [],
            missing_attachment_ids: [],
            interruption: {
                conversation_id: 77,
                stage: "stream",
                reason: "old error",
                occurred_at: "2026-12-07T03:00:00Z",
            },
        });
        expect(notices).toEqual([]);
    });
});
