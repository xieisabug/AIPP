import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import {
    CompactDialogBody,
    CompactDialogContent,
    CompactDialogHeader,
    Dialog,
    DialogContent,
    DialogTitle,
} from "./dialog";
import {
    AlertDialog,
    AlertDialogContent,
    AlertDialogDescription,
    AlertDialogTitle,
} from "./alert-dialog";

describe("Dialog centering without subpixel percentage translate", () => {
    it("centers DialogContent with inset + auto margins instead of translate(-50%)", () => {
        render(
            <Dialog open>
                <DialogContent aria-describedby={undefined}>
                    <DialogTitle>测试弹窗</DialogTitle>
                </DialogContent>
            </Dialog>,
        );

        const content = document.querySelector("[data-slot='dialog-content']");
        expect(content).toBeTruthy();
        expect(content).toHaveClass("inset-x-0", "top-0", "bottom-0", "mx-auto", "my-auto", "h-fit");
        expect(content?.className).not.toContain("translate-x-[-50%]");
        expect(content?.className).not.toContain("translate-y-[-50%]");
    });

    it("lets explicit height classes override h-fit on DialogContent", () => {
        render(
            <Dialog open>
                <DialogContent
                    aria-describedby={undefined}
                    className="flex h-[90dvh] w-[94vw] max-w-none flex-col gap-0 overflow-hidden p-0 sm:max-w-5xl"
                >
                    <DialogTitle>文件预览</DialogTitle>
                </DialogContent>
            </Dialog>,
        );

        const content = document.querySelector("[data-slot='dialog-content']");
        expect(content).toHaveClass("h-[90dvh]", "inset-x-0", "top-0", "bottom-0", "mx-auto", "my-auto");
        expect(content).not.toHaveClass("h-fit");
    });

    it("centers CompactDialogContent on desktop without percentage translate", () => {
        render(
            <Dialog open>
                <CompactDialogContent aria-describedby={undefined}>
                    <CompactDialogHeader title="紧凑弹窗" />
                </CompactDialogContent>
            </Dialog>,
        );

        const content = document.querySelector("[data-slot='dialog-content']");
        expect(content).toHaveClass("inset-x-0", "mx-auto", "bottom-auto", "my-0", "sm:top-0", "sm:bottom-0", "sm:my-auto");
        expect(content?.className).not.toContain("translate-x-[-50%]");
        expect(content?.className).not.toContain("translate-y-[-50%]");
    });

    it("should size the scrollable body from content when a compact dialog has no explicit height", () => {
        render(
            <Dialog open>
                <CompactDialogContent aria-describedby={undefined}>
                    <CompactDialogHeader title="更新亮点" />
                    <CompactDialogBody>正文</CompactDialogBody>
                </CompactDialogContent>
            </Dialog>,
        );

        const body = document.querySelector("[data-slot='compact-dialog-body']");
        expect(body).toHaveClass("flex-auto", "min-h-0", "overflow-y-auto");
        expect(body).not.toHaveClass("flex-1");
    });

    it("centers AlertDialogContent with inset + auto margins instead of translate(-50%)", () => {
        render(
            <AlertDialog open>
                <AlertDialogContent>
                    <AlertDialogTitle>确认</AlertDialogTitle>
                    <AlertDialogDescription>内容</AlertDialogDescription>
                </AlertDialogContent>
            </AlertDialog>,
        );

        const content = document.querySelector("[data-slot='alert-dialog-content']");
        expect(content).toBeTruthy();
        expect(content).toHaveClass("inset-x-0", "top-0", "bottom-0", "mx-auto", "my-auto", "h-fit");
        expect(content?.className).not.toContain("translate-x-[-50%]");
        expect(content?.className).not.toContain("translate-y-[-50%]");
    });
});
