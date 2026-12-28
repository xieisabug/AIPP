import { expect, it } from "vitest";
import { parsePreviewFileRequest, parsePreviewFileRequestId } from "./previewFileParsing";

it("should normalize persisted file descriptors without trimming file contents", () => {
    const raw = JSON.stringify({
        files: [{ title: " x ", type: " text ", content: " a " }, { title: " ", type: "image" }],
        view_mode: "grid", metadata: { origin: "review" },
    });
    expect(parsePreviewFileRequest(raw, 2, "r")).toMatchObject({
        files: [{ title: "x", type: "text", content: " a " }],
        viewMode: "grid", metadata: { origin: "review" }, conversation_id: 2, request_id: "r",
    });
    expect(parsePreviewFileRequestId(JSON.stringify({ result: [{ json: '{"request_id":" r "}' }] }))).toBe("r");
    expect(parsePreviewFileRequestId("invalid")).toBeNull();
});
