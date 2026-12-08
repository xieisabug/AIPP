import { render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import entryHtml from "../../index.html?raw";
import startupLogo from "../assets/aipp-startup.svg";
import stillLogo from "../assets/aipp-normal.svg";
import LoadingScreen from "./LoadingScreen";

describe("startup artwork", () => {
    afterEach(() => {
        document.documentElement.classList.remove("aipp-android");
        vi.restoreAllMocks();
        vi.unstubAllGlobals();
    });

    it.each([
        ["Android WebView", true],
        ["Windows", false],
    ])("keeps the same loading content before and after React starts on %s", async (userAgent, android) => {
        const entry = new DOMParser().parseFromString(entryHtml, "text/html");
        const styles = entry.querySelector("style")!;
        const loader = entry.getElementById("loading")!;
        vi.spyOn(navigator, "userAgent", "get").mockReturnValue(userAgent);
        window.eval(entry.getElementById("aipp-bootstrap")!.textContent!);
        document.head.append(styles);
        document.body.append(loader);
        try {
            const invoke = vi.fn();
            vi.stubGlobal("__TAURI_INTERNALS__", { invoke });
            let finishDecoding!: () => void;
            const decoded = new Promise<void>(resolve => { finishDecoding = resolve; });
            loader.querySelector("img")!.decode = () => decoded;
            document.dispatchEvent(new Event("readystatechange"));
            expect(invoke).not.toHaveBeenCalled();
            finishDecoding();
            await decoded;
            if (android) expect(invoke).toHaveBeenCalledWith("mobile_mark_webview_ready");
            else expect(invoke).not.toHaveBeenCalled();

            const { container, rerender } = render(<LoadingScreen />);
            for (const [screen, moving, still] of [
                [loader, "/src/assets/aipp-startup.svg", "/src/assets/aipp-normal.svg"],
                [container, startupLogo, stillLogo],
            ] as const) {
                expect(getComputedStyle(screen.querySelector("img")!).display).toBe(android ? "block" : "none");
                expect(getComputedStyle(screen.querySelector("p")!).display).toBe(android ? "none" : "block");
                expect(screen.querySelector("img")).toHaveAttribute("src", moving);
                expect(screen.querySelector('source[media="(prefers-reduced-motion: reduce)"]')).toHaveAttribute("srcset", still);
            }
            rerender(<LoadingScreen title="正在打开页面" />);
            expect(container.querySelector("img")).toBeNull();
            expect(getComputedStyle(container.querySelector("p")!).display).toBe("block");
        } finally {
            loader.remove();
            styles.remove();
        }
    });
});
