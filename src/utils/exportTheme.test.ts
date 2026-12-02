import { afterEach, describe, expect, it } from "vitest";
import {
    computeExportBackdrop,
    parseCssColor,
    resolveExportTheme,
    rgbToHsl,
} from "./exportTheme";

describe("exportTheme color parsing", () => {
    it("should parse hex, rgb/rgba, hsl/hsla, and Tailwind raw HSL triplets", () => {
        expect(parseCssColor("#fffff0")).toEqual({ r: 255, g: 255, b: 240, a: 1 });
        expect(parseCssColor("#0f8")).toEqual({ r: 0, g: 255, b: 136, a: 1 });
        expect(parseCssColor("rgb(194, 30, 38)")).toEqual({ r: 194, g: 30, b: 38, a: 1 });
        expect(parseCssColor("rgba(194, 30, 38, 0.5)")).toEqual({ r: 194, g: 30, b: 38, a: 0.5 });
        expect(parseCssColor("hsl(60 100% 97%)")).toEqual({ r: 255, g: 255, b: 240, a: 1 });
        expect(parseCssColor("60 100% 97%")).toEqual({ r: 255, g: 255, b: 240, a: 1 });

        const translucentBorder = parseCssColor("357 36% 80% / 0.88");
        expect(translucentBorder).not.toBeNull();
        expect(translucentBorder!.a).toBeCloseTo(0.88, 2);
        expect(parseCssColor("transparent")).toBeNull();
        expect(parseCssColor("")).toBeNull();
    });
});

describe("computeExportBackdrop gradient algorithm", () => {
    it("should derive a warm cinnabar-parchment gradient with clear card contrast for Guofeng Zhusha", () => {
        const bg = parseCssColor("60 100% 97%")!;
        const backdrop = computeExportBackdrop({
            isDark: false,
            background: bg,
            foreground: parseCssColor("357 45% 20%")!,
            card: bg,
            primary: parseCssColor("357 73% 44%")!,
            secondary: parseCssColor("48 43% 92%")!,
            muted: parseCssColor("50 38% 93%")!,
            accent: parseCssColor("50 38% 92%")!,
            border: parseCssColor("357 36% 80%")!,
            shinePrimary: parseCssColor("357 73% 50%")!,
            shineSecondary: parseCssColor("36 80% 68%")!,
            shineTertiary: parseCssColor("357 46% 72%")!,
        });

        expect(backdrop.backgroundImage).toContain("linear-gradient(");
        expect(backdrop.backgroundImage).toContain("radial-gradient(");
        expect(backdrop.backgroundImage).not.toMatch(/oklch|oklab|color-mix/i);

        // Backdrop stops must be visibly richer/deeper than the bright ivory card
        const cardL = rgbToHsl(bg).l;
        for (const stop of backdrop.stops) {
            const parsed = parseCssColor(stop)!;
            const stopHsl = rgbToHsl(parsed);
            expect(stopHsl.l).toBeLessThan(cardL - 4);
            expect(stopHsl.s).toBeGreaterThanOrEqual(15);
        }

        // First stop should stay anchored near cinnabar red hue (~357°)
        const firstHsl = rgbToHsl(parseCssColor(backdrop.stops[0])!);
        expect(firstHsl.h > 335 || firstHsl.h < 20).toBe(true);
        // Companion stop should pick up the warm amber/gold harmony (~36°)
        const secondHsl = rgbToHsl(parseCssColor(backdrop.stops[1])!);
        expect(secondHsl.h).toBeGreaterThan(20);
        expect(secondHsl.h).toBeLessThan(65);
    });

    it("should produce a restrained neutral mist gradient for default achromatic light theme", () => {
        const bg = parseCssColor("0 0% 100%")!;
        const backdrop = computeExportBackdrop({
            isDark: false,
            background: bg,
            foreground: parseCssColor("240 10% 3.9%")!,
            card: bg,
            primary: parseCssColor("240 5.9% 10%")!,
            secondary: parseCssColor("240 4.8% 95.9%")!,
            muted: parseCssColor("240 4.8% 95.9%")!,
            accent: parseCssColor("240 4.8% 95.9%")!,
            border: parseCssColor("240 5.9% 90%")!,
        });

        const stop1 = rgbToHsl(parseCssColor(backdrop.stops[0])!);
        expect(stop1.l).toBeLessThan(92);
        expect(stop1.l).toBeGreaterThan(72);
        expect(stop1.s).toBeLessThanOrEqual(30);
    });

    it("should produce a lifted jewel-toned dark gradient for chromatic dark themes", () => {
        const bg = parseCssColor("220 20% 8%")!;
        const backdrop = computeExportBackdrop({
            isDark: true,
            background: bg,
            foreground: parseCssColor("210 40% 96%")!,
            card: bg,
            primary: parseCssColor("205 78% 54%")!,
            secondary: parseCssColor("220 18% 16%")!,
            muted: parseCssColor("220 18% 16%")!,
            accent: parseCssColor("220 18% 16%")!,
            border: parseCssColor("215 24% 24%")!,
        });

        const cardL = rgbToHsl(bg).l;
        const stop1 = rgbToHsl(parseCssColor(backdrop.stops[0])!);
        expect(stop1.l).toBeGreaterThan(cardL);
        expect(stop1.l).toBeLessThan(28);
        expect(backdrop.cardShadow).toContain("rgba(0, 0, 0,");
    });

    it("should synthesize analogous companion hues when custom theme omits shine variables", () => {
        const bg = parseCssColor("135 28% 97%")!;
        const backdrop = computeExportBackdrop({
            isDark: false,
            background: bg,
            foreground: parseCssColor("150 35% 18%")!,
            card: bg,
            primary: parseCssColor("145 48% 36%")!,
            secondary: parseCssColor("140 24% 92%")!,
            muted: parseCssColor("140 22% 93%")!,
            accent: parseCssColor("140 22% 92%")!,
            border: parseCssColor("145 25% 80%")!,
        });

        expect(backdrop.stops[0]).not.toBe(backdrop.stops[1]);
        expect(backdrop.stops[1]).not.toBe(backdrop.stops[2]);
    });
});

describe("resolveExportTheme live DOM extraction", () => {
    afterEach(() => {
        const root = document.documentElement;
        root.className = "";
        root.removeAttribute("style");
    });

    it("should read active theme CSS variables from documentElement", () => {
        const root = document.documentElement;
        root.style.setProperty("--background", "60 100% 97%");
        root.style.setProperty("--foreground", "357 45% 20%");
        root.style.setProperty("--primary", "357 73% 44%");
        root.style.setProperty("--border", "357 36% 80%");
        root.style.setProperty("--muted", "50 38% 93%");
        root.style.setProperty("--shine-secondary", "36 80% 68%");

        const resolved = resolveExportTheme();
        expect(resolved.isDark).toBe(false);
        expect(resolved.background).toBe("rgb(255, 255, 240)");
        expect(resolved.foreground).toBe("rgb(74, 28, 30)");
        expect(resolved.primary).toBe("rgb(194, 30, 38)");
        expect(resolved.backdrop.backgroundImage).toContain("linear-gradient(");
    });
});
