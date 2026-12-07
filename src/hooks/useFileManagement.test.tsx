import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import useFileManagement from "./useFileManagement";
import { MOBILE_IMPORT_START_EVENT } from "@/services/mobileNativeService";
import { AttachmentType } from "@/data/Conversation";

const { invokeMock } = vi.hoisted(() => ({
    invokeMock: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
    invoke: invokeMock,
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
    open: vi.fn(),
}));

vi.mock("sonner", () => ({
    toast: {
        error: vi.fn(),
        success: vi.fn(),
        info: vi.fn(),
        warning: vi.fn(),
    },
}));

describe("useFileManagement pending attachment placeholders", () => {
    beforeEach(() => {
        invokeMock.mockReset();
    });

    it("should show pending placeholder immediately for share batch and replace in place when registered", async () => {
        let resolveRegister!: (value: unknown) => void;
        invokeMock.mockImplementation((cmd: string) => {
            if (cmd === "add_attachment") {
                return new Promise((resolve) => {
                    resolveRegister = resolve;
                });
            }
            return Promise.resolve(false);
        });

        const { result } = renderHook(() => useFileManagement());

        act(() => {
            result.current.beginMobilePendingBatch("share-1", [
                { name: "photo.jpg", mime: "image/jpeg" },
            ]);
        });

        expect(result.current.composerAttachments).toHaveLength(1);
        expect("pending" in result.current.composerAttachments![0]).toBe(true);
        expect(result.current.composerAttachments![0].name).toBe("photo.jpg");
        expect(result.current.fileInfoList).toEqual([]);

        let registerPromise!: Promise<unknown>;
        act(() => {
            registerPromise = result.current.registerImportedMobileFiles(
                [
                    {
                        path: "/data/user/0/com.xieisabug.aipp/files/mobile-files/imports/1/photo.jpg",
                        name: "photo.jpg",
                        mime: "image/jpeg",
                        size: 2048,
                        thumbnail: "data:image/png;base64,abc",
                    },
                ],
                undefined,
                "share-1",
            );
        });

        // Still pending while add_attachment is in flight.
        expect(result.current.composerAttachments).toHaveLength(1);
        expect("pending" in result.current.composerAttachments![0]).toBe(true);

        await act(async () => {
            resolveRegister({
                attachment_id: 99,
                attachment_type: AttachmentType.Image,
                thumbnail: "data:image/png;base64,abc",
            });
            await registerPromise;
        });

        expect(result.current.composerAttachments).toHaveLength(1);
        expect("pending" in result.current.composerAttachments![0]).toBe(false);
        expect(result.current.fileInfoList).toHaveLength(1);
        expect(result.current.fileInfoList![0].id).toBe(99);
    });

    it("should show pending placeholder immediately when Android camera capture emits import-start", async () => {
        let resolveCamera!: (value: unknown) => void;
        invokeMock.mockImplementation((cmd: string) => {
            if (cmd === "get_platform") return Promise.resolve("android");
            if (cmd === "mobile_file_action") {
                return new Promise((resolve) => {
                    resolveCamera = resolve;
                });
            }
            if (cmd === "add_attachment") {
                return Promise.resolve({
                    attachment_id: 101,
                    attachment_type: AttachmentType.Image,
                    thumbnail: "data:image/png;base64,cam",
                });
            }
            return Promise.resolve(false);
        });

        const { result } = renderHook(() => useFileManagement());

        let capturePromise!: Promise<void>;
        await act(async () => {
            capturePromise = result.current.handleCapturePhoto();
            await Promise.resolve();
        });

        act(() => {
            window.dispatchEvent(
                new CustomEvent(MOBILE_IMPORT_START_EVENT, {
                    detail: {
                        batchId: "cam-1",
                        source: "camera",
                        items: [{ name: "照片.jpg", mime: "image/jpeg" }],
                    },
                }),
            );
        });

        expect(result.current.composerAttachments).toHaveLength(1);
        expect("pending" in result.current.composerAttachments![0]).toBe(true);

        await act(async () => {
            resolveCamera({
                batchId: "cam-1",
                status: "selected",
                files: [
                    {
                        path: "/data/user/0/com.xieisabug.aipp/files/mobile-files/imports/2/camera.jpg",
                        name: "camera.jpg",
                        mime: "image/jpeg",
                        size: 4096,
                        thumbnail: "data:image/png;base64,cam",
                    },
                ],
                errors: [],
            });
            await capturePromise;
        });

        expect(result.current.composerAttachments).toHaveLength(1);
        expect("pending" in result.current.composerAttachments![0]).toBe(false);
        expect(result.current.fileInfoList![0].id).toBe(101);
        expect(result.current.fileInfoList![0].name).toBe("camera.jpg");
    });

    it("should show pending placeholder immediately for addLocalPaths and remove on error", async () => {
        let rejectAdd!: (reason?: unknown) => void;
        invokeMock.mockImplementation((cmd: string) => {
            if (cmd === "add_attachment") {
                return new Promise((_, reject) => {
                    rejectAdd = reject;
                });
            }
            return Promise.resolve(false);
        });

        const { result } = renderHook(() => useFileManagement());

        let addPromise!: Promise<void>;
        act(() => {
            addPromise = result.current.addLocalPaths(["/tmp/report.md"]);
        });

        expect(result.current.composerAttachments).toHaveLength(1);
        expect("pending" in result.current.composerAttachments![0]).toBe(true);

        await act(async () => {
            rejectAdd(new Error("read failed"));
            await addPromise;
        });

        expect(result.current.composerAttachments).toBeNull();
    });
});
