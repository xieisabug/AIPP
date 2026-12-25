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

function expectCenteredContent(content: Element | null) {
    expect(content?.parentElement).toHaveClass("fixed", "inset-0", "flex", "items-start", "pointer-events-none");
    expect(content).toHaveClass("relative", "pointer-events-auto", "mx-auto", "my-auto");
    expect(content?.className).not.toMatch(/\b(fixed|h-fit|translate-[xy])\b/);
}

describe("Dialog centering", () => {
    it("should keep the grid in normal flow when a dialog sizes to its content", () => {
        render(
            <Dialog open>
                <DialogContent aria-describedby={undefined}>
                    <DialogTitle>测试弹窗</DialogTitle>
                </DialogContent>
            </Dialog>,
        );

        const content = document.querySelector("[data-slot='dialog-content']");
        expectCenteredContent(content);
        expect(content).toHaveClass("grid");
    });

    it("should preserve explicit height and stacking order when a dialog overrides them", () => {
        render(
            <Dialog open>
                <DialogContent
                    aria-describedby={undefined}
                    positionerClassName="z-[200]"
                    className="flex h-[90dvh] w-[94vw] max-w-none flex-col gap-0 overflow-hidden p-0 sm:max-w-5xl"
                >
                    <DialogTitle>文件预览</DialogTitle>
                </DialogContent>
            </Dialog>,
        );

        const content = document.querySelector("[data-slot='dialog-content']");
        expectCenteredContent(content);
        expect(content).toHaveClass("h-[90dvh]", "flex");
        expect(content?.parentElement).toHaveClass("z-[200]");
    });

    it("should align a compact dialog at the top when narrow and center it on desktop", () => {
        render(
            <Dialog open>
                <CompactDialogContent aria-describedby={undefined}>
                    <CompactDialogHeader title="紧凑弹窗" />
                </CompactDialogContent>
            </Dialog>,
        );

        const content = document.querySelector("[data-slot='dialog-content']");
        expect(content).toHaveClass("relative", "mx-auto", "my-0", "sm:top-0", "sm:my-auto");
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

    it("should keep the grid in normal flow when a confirmation sizes to its content", () => {
        render(
            <AlertDialog open>
                <AlertDialogContent>
                    <AlertDialogTitle>确认</AlertDialogTitle>
                    <AlertDialogDescription>内容</AlertDialogDescription>
                </AlertDialogContent>
            </AlertDialog>,
        );

        const content = document.querySelector("[data-slot='alert-dialog-content']");
        expectCenteredContent(content);
        expect(content).toHaveClass("grid");
    });
});
