export interface RgbaColor {
    r: number;
    g: number;
    b: number;
    a: number;
}

export interface HslColor {
    h: number; // 0..360
    s: number; // 0..100
    l: number; // 0..100
}

export interface ExportBackdrop {
    /** Solid base color (pure rgb()) used as html2canvas backgroundColor fallback. */
    baseColor: string;
    /** Multi-layered linear + radial gradient CSS backgroundImage using pure rgb()/rgba() stops. */
    backgroundImage: string;
    /** Theme-tinted elevation shadow for the floating bubble / sheet card. */
    cardShadow: string;
    /** Subtle top highlight inset or rim for card crispness. */
    cardBorderColor: string;
    /** Resolved stops exposed for testing and inspection. */
    stops: [string, string, string];
}

export interface ExportColorScheme {
    isDark: boolean;
    fontFamily: string;
    bubbleRadius: string;
    background: string;
    foreground: string;
    muted: string;
    mutedForeground: string;
    border: string;
    card: string;
    cardForeground: string;
    primary: string;
    primaryForeground: string;
    secondary: string;
    secondaryForeground: string;
    userBubble: string;
    assistantBubble: string;
    tableHeaderBg: string;
    success: string;
    error: string;
    warning: string;
    link: string;
    codeBg: string;
    codeText: string;
    backdrop: ExportBackdrop;
}

export interface ThemePaletteInput {
    isDark: boolean;
    background: RgbaColor;
    foreground: RgbaColor;
    card: RgbaColor;
    primary: RgbaColor;
    secondary: RgbaColor;
    muted: RgbaColor;
    accent: RgbaColor;
    border: RgbaColor;
    shinePrimary?: RgbaColor | null;
    shineSecondary?: RgbaColor | null;
    shineTertiary?: RgbaColor | null;
    action?: RgbaColor | null;
}

const DEFAULT_FONT_FAMILY =
    '"AlibabaPuHuiTi", -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif';

const FALLBACK_LIGHT_PALETTE = {
    background: { r: 255, g: 255, b: 255, a: 1 },
    foreground: { r: 10, g: 10, b: 11, a: 1 },
    card: { r: 255, g: 255, b: 255, a: 1 },
    cardForeground: { r: 10, g: 10, b: 11, a: 1 },
    primary: { r: 24, g: 24, b: 27, a: 1 },
    primaryForeground: { r: 250, g: 250, b: 250, a: 1 },
    secondary: { r: 244, g: 244, b: 245, a: 1 },
    secondaryForeground: { r: 24, g: 24, b: 27, a: 1 },
    muted: { r: 244, g: 244, b: 245, a: 1 },
    mutedForeground: { r: 113, g: 113, b: 122, a: 1 },
    accent: { r: 244, g: 244, b: 245, a: 1 },
    border: { r: 228, g: 228, b: 231, a: 1 },
    success: { r: 34, g: 197, b: 94, a: 1 },
    error: { r: 239, g: 68, b: 68, a: 1 },
    warning: { r: 245, g: 158, b: 11, a: 1 },
    link: { r: 1, g: 79, b: 153, a: 1 },
};

const FALLBACK_DARK_PALETTE = {
    background: { r: 10, g: 10, b: 11, a: 1 },
    foreground: { r: 250, g: 250, b: 250, a: 1 },
    card: { r: 24, g: 24, b: 27, a: 1 },
    cardForeground: { r: 250, g: 250, b: 250, a: 1 },
    primary: { r: 250, g: 250, b: 250, a: 1 },
    primaryForeground: { r: 24, g: 24, b: 27, a: 1 },
    secondary: { r: 39, g: 39, b: 42, a: 1 },
    secondaryForeground: { r: 250, g: 250, b: 250, a: 1 },
    muted: { r: 39, g: 39, b: 42, a: 1 },
    mutedForeground: { r: 161, g: 161, b: 170, a: 1 },
    accent: { r: 39, g: 39, b: 42, a: 1 },
    border: { r: 39, g: 39, b: 42, a: 1 },
    success: { r: 34, g: 197, b: 94, a: 1 },
    error: { r: 239, g: 68, b: 68, a: 1 },
    warning: { r: 245, g: 158, b: 11, a: 1 },
    link: { r: 96, g: 165, b: 250, a: 1 },
};

function clamp(value: number, min: number, max: number): number {
    return Math.min(max, Math.max(min, value));
}

function normalizeHue(hue: number): number {
    const mod = hue % 360;
    return mod < 0 ? mod + 360 : mod;
}

function hueDistance(h1: number, h2: number): number {
    const diff = Math.abs(normalizeHue(h1) - normalizeHue(h2));
    return diff > 180 ? 360 - diff : diff;
}

export function formatRgb(color: Pick<RgbaColor, "r" | "g" | "b">): string {
    return `rgb(${Math.round(clamp(color.r, 0, 255))}, ${Math.round(clamp(color.g, 0, 255))}, ${Math.round(clamp(color.b, 0, 255))})`;
}

export function formatRgba(color: Pick<RgbaColor, "r" | "g" | "b">, alpha: number): string {
    const a = Number(clamp(alpha, 0, 1).toFixed(3));
    return `rgba(${Math.round(clamp(color.r, 0, 255))}, ${Math.round(clamp(color.g, 0, 255))}, ${Math.round(clamp(color.b, 0, 255))}, ${a})`;
}

export function compositeOver(fg: RgbaColor, bg: RgbaColor): RgbaColor {
    const a = clamp(fg.a, 0, 1);
    if (a >= 0.999) {
        return { r: fg.r, g: fg.g, b: fg.b, a: 1 };
    }
    return {
        r: Math.round(fg.r * a + bg.r * (1 - a)),
        g: Math.round(fg.g * a + bg.g * (1 - a)),
        b: Math.round(fg.b * a + bg.b * (1 - a)),
        a: 1,
    };
}

export function mixRgb(c1: RgbaColor, c2: RgbaColor, weight: number): RgbaColor {
    const w = clamp(weight, 0, 1);
    return {
        r: Math.round(c1.r * (1 - w) + c2.r * w),
        g: Math.round(c1.g * (1 - w) + c2.g * w),
        b: Math.round(c1.b * (1 - w) + c2.b * w),
        a: 1,
    };
}

export function rgbToHsl(color: Pick<RgbaColor, "r" | "g" | "b">): HslColor {
    const r = clamp(color.r, 0, 255) / 255;
    const g = clamp(color.g, 0, 255) / 255;
    const b = clamp(color.b, 0, 255) / 255;

    const max = Math.max(r, g, b);
    const min = Math.min(r, g, b);
    const delta = max - min;
    const l = (max + min) / 2;

    if (delta === 0) {
        return { h: 0, s: 0, l: l * 100 };
    }

    const s = delta / (1 - Math.abs(2 * l - 1));
    let h = 0;
    if (max === r) {
        h = ((g - b) / delta) % 6;
    } else if (max === g) {
        h = (b - r) / delta + 2;
    } else {
        h = (r - g) / delta + 4;
    }

    return {
        h: normalizeHue(h * 60),
        s: clamp(s * 100, 0, 100),
        l: clamp(l * 100, 0, 100),
    };
}

export function hslToRgb(hsl: HslColor): RgbaColor {
    const h = normalizeHue(hsl.h);
    const s = clamp(hsl.s, 0, 100) / 100;
    const l = clamp(hsl.l, 0, 100) / 100;

    const c = (1 - Math.abs(2 * l - 1)) * s;
    const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
    const m = l - c / 2;

    let r1 = 0;
    let g1 = 0;
    let b1 = 0;

    if (h < 60) {
        [r1, g1, b1] = [c, x, 0];
    } else if (h < 120) {
        [r1, g1, b1] = [x, c, 0];
    } else if (h < 180) {
        [r1, g1, b1] = [0, c, x];
    } else if (h < 240) {
        [r1, g1, b1] = [0, x, c];
    } else if (h < 300) {
        [r1, g1, b1] = [x, 0, c];
    } else {
        [r1, g1, b1] = [c, 0, x];
    }

    return {
        r: Math.round((r1 + m) * 255),
        g: Math.round((g1 + m) * 255),
        b: Math.round((b1 + m) * 255),
        a: 1,
    };
}

function parseAlpha(raw?: string): number {
    if (!raw) return 1;
    const trimmed = raw.trim();
    if (trimmed.endsWith("%")) {
        const pct = Number.parseFloat(trimmed.slice(0, -1));
        return Number.isFinite(pct) ? clamp(pct / 100, 0, 1) : 1;
    }
    const num = Number.parseFloat(trimmed);
    return Number.isFinite(num) ? clamp(num, 0, 1) : 1;
}

function parseHexColor(input: string): RgbaColor | null {
    const hex = input.slice(1).trim();
    if (hex.length === 3 || hex.length === 4) {
        const r = Number.parseInt(hex[0] + hex[0], 16);
        const g = Number.parseInt(hex[1] + hex[1], 16);
        const b = Number.parseInt(hex[2] + hex[2], 16);
        const a = hex.length === 4 ? Number.parseInt(hex[3] + hex[3], 16) / 255 : 1;
        if ([r, g, b, a].some(Number.isNaN)) return null;
        return { r, g, b, a };
    }
    if (hex.length === 6 || hex.length === 8) {
        const r = Number.parseInt(hex.slice(0, 2), 16);
        const g = Number.parseInt(hex.slice(2, 4), 16);
        const b = Number.parseInt(hex.slice(4, 6), 16);
        const a = hex.length === 8 ? Number.parseInt(hex.slice(6, 8), 16) / 255 : 1;
        if ([r, g, b, a].some(Number.isNaN)) return null;
        return { r, g, b, a };
    }
    return null;
}

function parseRgbFunction(input: string): RgbaColor | null {
    const match = /^rgba?\(([^)]+)\)$/i.exec(input);
    if (!match) return null;
    const body = match[1].trim();
    const slashParts = body.split("/");
    const channelPart = slashParts[0].trim();
    const tokens = channelPart.includes(",")
        ? channelPart.split(",").map((s) => s.trim())
        : channelPart.split(/\s+/).filter(Boolean);

    if (tokens.length < 3) return null;
    const parseChannel = (token: string) => {
        if (token.endsWith("%")) {
            return clamp((Number.parseFloat(token.slice(0, -1)) / 100) * 255, 0, 255);
        }
        return clamp(Number.parseFloat(token), 0, 255);
    };
    const r = parseChannel(tokens[0]);
    const g = parseChannel(tokens[1]);
    const b = parseChannel(tokens[2]);
    const a = slashParts.length > 1 ? parseAlpha(slashParts[1]) : parseAlpha(tokens[3]);
    if ([r, g, b, a].some(Number.isNaN)) return null;
    return { r: Math.round(r), g: Math.round(g), b: Math.round(b), a };
}

function parseHslTokens(body: string): RgbaColor | null {
    const slashParts = body.split("/");
    const channelPart = slashParts[0].trim();
    const tokens = channelPart.includes(",")
        ? channelPart.split(",").map((s) => s.trim())
        : channelPart.split(/\s+/).filter(Boolean);

    if (tokens.length < 3) return null;
    const hToken = tokens[0].toLowerCase();
    let h = Number.parseFloat(hToken);
    if (hToken.endsWith("rad")) {
        h = (h * 180) / Math.PI;
    } else if (hToken.endsWith("turn")) {
        h = h * 360;
    } else if (hToken.endsWith("grad")) {
        h = h * 0.9;
    }
    const s = Number.parseFloat(tokens[1].replace("%", ""));
    const l = Number.parseFloat(tokens[2].replace("%", ""));
    const a = slashParts.length > 1 ? parseAlpha(slashParts[1]) : parseAlpha(tokens[3]);
    if ([h, s, l, a].some(Number.isNaN)) return null;
    const rgb = hslToRgb({ h, s, l });
    return { ...rgb, a };
}

let colorCanvasCtx: CanvasRenderingContext2D | null | undefined;

function getColorCanvasContext(): CanvasRenderingContext2D | null {
    if (colorCanvasCtx !== undefined) {
        return colorCanvasCtx;
    }
    if (typeof document === "undefined") {
        colorCanvasCtx = null;
        return null;
    }
    try {
        const canvas = document.createElement("canvas");
        canvas.width = 1;
        canvas.height = 1;
        colorCanvasCtx = canvas.getContext("2d", { willReadFrequently: true });
    } catch {
        colorCanvasCtx = null;
    }
    return colorCanvasCtx;
}

function parseColorViaCanvas(cssColor: string): RgbaColor | null {
    const ctx = getColorCanvasContext();
    if (!ctx) return null;
    try {
        ctx.clearRect(0, 0, 1, 1);
        ctx.fillStyle = "rgba(0, 0, 0, 0)";
        ctx.fillStyle = cssColor;
        // Verify browser actually recognized the color (invalid values leave fillStyle unchanged).
        if (ctx.fillStyle === "rgba(0, 0, 0, 0)" && !/transparent|,\s*0\s*\)|\/\s*0\s*\)/i.test(cssColor)) {
            return null;
        }
        ctx.fillRect(0, 0, 1, 1);
        const data = ctx.getImageData(0, 0, 1, 1).data;
        return {
            r: data[0],
            g: data[1],
            b: data[2],
            a: data[3] / 255,
        };
    } catch {
        return null;
    }
}

/**
 * Parse any CSS color string (hex, rgb/rgba, hsl/hsla, raw Tailwind HSL triplet "357 73% 44%",
 * or modern CSS Color 4 functions like oklch/oklab/color-mix via canvas) into sRGB RgbaColor.
 */
export function parseCssColor(raw: string | null | undefined): RgbaColor | null {
    if (!raw) return null;
    const value = raw.trim();
    if (!value || value === "none" || value === "transparent") return null;

    if (value.startsWith("#")) {
        return parseHexColor(value);
    }
    if (/^rgba?\(/i.test(value)) {
        return parseRgbFunction(value);
    }
    const hslFn = /^hsla?\(([^)]+)\)$/i.exec(value);
    if (hslFn) {
        return parseHslTokens(hslFn[1]);
    }
    // Raw Tailwind/shadcn HSL custom property value like "60 100% 97%" or "357 36% 80% / 0.88"
    if (/^-?[\d.]+(?:deg|rad|turn|grad)?\s+[\d.]+%\s+[\d.]+%(?:\s*\/\s*[\d.]+%?)?$/i.test(value)) {
        return parseHslTokens(value);
    }

    return parseColorViaCanvas(value);
}

/**
 * Algorithmic premium gradient backdrop generator derived from the active theme's palette.
 *
 * Strategy:
 * 1. Identify whether the theme has a chromatic brand identity (e.g. Guofeng Zhusha crimson+ivory,
 *    New Year red+gold, forest green, ocean blue) or is minimalist/achromatic (default light/dark).
 * 2. Derive three harmonized hues (anchor, companion, atmospheric undertone) using theme-authored
 *    secondary accents (--shine-secondary / --action / tinted surface) when harmonically distinct,
 *    or perceptually balanced analogous offsets when not provided.
 * 3. Enforce clear lightness separation between the backdrop and the message bubble so the card
 *    floats cleanly with editorial depth, never washing out or clashing with text readability.
 * 4. Output pure rgb()/rgba() stops (zero oklch/oklab/color-mix) for 100% html2canvas fidelity.
 */
export function computeExportBackdrop(input: ThemePaletteInput): ExportBackdrop {
    const bg = compositeOver(input.background, input.isDark ? FALLBACK_DARK_PALETTE.background : FALLBACK_LIGHT_PALETTE.background);
    const card = compositeOver(input.card, bg);
    const primary = compositeOver(input.primary, bg);
    const secondary = compositeOver(input.secondary, bg);
    const accent = compositeOver(input.accent, bg);
    const border = compositeOver(input.border, bg);

    const cardHsl = rgbToHsl(card);
    const primaryHsl = rgbToHsl(primary);
    const secondaryHsl = rgbToHsl(secondary);
    const accentHsl = rgbToHsl(accent);
    const borderHsl = rgbToHsl(border);
    const shinePrimaryHsl = input.shinePrimary ? rgbToHsl(compositeOver(input.shinePrimary, bg)) : null;
    const shineSecondaryHsl = input.shineSecondary ? rgbToHsl(compositeOver(input.shineSecondary, bg)) : null;
    const actionHsl = input.action ? rgbToHsl(compositeOver(input.action, bg)) : null;

    // Determine if theme itself carries a strong chromatic identity (ignoring default neutral primary)
    const primaryIsChromatic = primaryHsl.s >= 16 && primaryHsl.l > 6 && primaryHsl.l < 94;
    const borderIsChromatic = borderHsl.s >= 18 && borderHsl.l > 10 && borderHsl.l < 92;
    const accentIsChromatic = accentHsl.s >= 18 && accentHsl.l > 10 && accentHsl.l < 94;
    const isChromaticTheme = primaryIsChromatic || borderIsChromatic || accentIsChromatic;

    let hPrimary: number;
    let hCompanion: number;
    let hUndertone: number;
    let baseSat: number;

    if (isChromaticTheme) {
        const anchor = primaryIsChromatic
            ? primaryHsl
            : borderIsChromatic
                ? borderHsl
                : accentHsl;
        hPrimary = anchor.h;

        // Pick a theme-authored harmony companion hue when available & well-separated (20°..145°)
        const companionCandidates: HslColor[] = [
            ...(actionHsl && actionHsl.s >= 22 ? [actionHsl] : []),
            ...(shineSecondaryHsl && shineSecondaryHsl.s >= 22 ? [shineSecondaryHsl] : []),
            ...(secondaryHsl.s >= 20 ? [secondaryHsl] : []),
            ...(cardHsl.s >= 16 ? [cardHsl] : []),
        ];
        const authoredCompanion = companionCandidates.find((c) => {
            const dist = hueDistance(hPrimary, c.h);
            return dist >= 20 && dist <= 145;
        });

        hCompanion = authoredCompanion
            ? authoredCompanion.h
            : normalizeHue(hPrimary + 34);

        // Counter-analogous undertone for subtle silk depth
        hUndertone = normalizeHue(hPrimary - 22);
        baseSat = clamp(anchor.s * 0.52, 24, 46);
    } else {
        // Minimalist neutral theme (default light / dark):
        // Architectural slate-pearl / obsidian-indigo mist using muted shine accents or cool neutral slate
        hPrimary = shinePrimaryHsl && shinePrimaryHsl.s >= 20 ? normalizeHue(shinePrimaryHsl.h - 32) : 225;
        hCompanion = shineSecondaryHsl && shineSecondaryHsl.s >= 20 ? normalizeHue(shineSecondaryHsl.h - 45) : 265;
        hUndertone = 212;
        baseSat = input.isDark ? 24 : 22;
    }

    let stop1Rgb: RgbaColor;
    let stop2Rgb: RgbaColor;
    let stop3Rgb: RgbaColor;
    let glow1Rgb: RgbaColor;
    let glow2Rgb: RgbaColor;
    let glow1Alpha: number;
    let glow2Alpha: number;
    let cardShadow: string;

    if (!input.isDark) {
        // Light mode: create an editorial soft-silk gradient distinctly richer/deeper than the bright card
        // Ensure at least ~10-15% lightness separation below cardL so the card floats effortlessly.
        const maxBackdropL = clamp(cardHsl.l - 10, 74, 88);
        const midBackdropL = clamp(cardHsl.l - 6, 80, 92);
        const deepBackdropL = clamp(cardHsl.l - 13, 72, 85);

        const s1 = clamp(baseSat, 20, 44);
        const s2 = clamp(baseSat * 0.85, 16, 40);
        const s3 = clamp(baseSat * 0.96, 20, 42);

        stop1Rgb = hslToRgb({ h: hPrimary, s: s1, l: maxBackdropL });
        stop2Rgb = hslToRgb({ h: hCompanion, s: s2, l: midBackdropL });
        stop3Rgb = hslToRgb({ h: hUndertone, s: s3, l: deepBackdropL });

        glow1Rgb = hslToRgb({ h: hCompanion, s: clamp(baseSat * 1.35, 32, 68), l: 74 });
        glow2Rgb = hslToRgb({ h: hPrimary, s: clamp(baseSat * 1.25, 28, 62), l: 64 });
        glow1Alpha = isChromaticTheme ? 0.32 : 0.22;
        glow2Alpha = isChromaticTheme ? 0.18 : 0.14;

        // Tint the drop shadow softly with the theme's deep accent/foreground hue instead of harsh pure black
        const shadowTint = isChromaticTheme
            ? hslToRgb({ h: hPrimary, s: clamp(baseSat * 0.85, 18, 42), l: 22 })
            : hslToRgb({ h: 224, s: 24, l: 18 });

        cardShadow = [
            `0 22px 48px -16px ${formatRgba(shadowTint, 0.22)}`,
            `0 8px 20px -8px ${formatRgba(shadowTint, 0.12)}`,
            `0 1px 0 0 rgba(255, 255, 255, 0.65) inset`,
        ].join(", ");
    } else {
        // Dark mode: deep jewel-toned obsidian/aurora atmosphere that lifts the dark card with depth
        const baseL = clamp(cardHsl.l + 8, 12, 20);
        const midL = clamp(cardHsl.l + 4, 9, 15);
        const farL = clamp(cardHsl.l + 10, 14, 22);

        const s1 = clamp(baseSat * 1.05, 22, 46);
        const s2 = clamp(baseSat * 0.82, 16, 36);
        const s3 = clamp(baseSat * 1.0, 20, 44);

        stop1Rgb = hslToRgb({ h: hPrimary, s: s1, l: baseL });
        stop2Rgb = hslToRgb({ h: hUndertone, s: s2, l: midL });
        stop3Rgb = hslToRgb({ h: hCompanion, s: s3, l: farL });

        glow1Rgb = hslToRgb({ h: hPrimary, s: clamp(baseSat * 1.45, 36, 72), l: 52 });
        glow2Rgb = hslToRgb({ h: hCompanion, s: clamp(baseSat * 1.35, 34, 68), l: 48 });
        glow1Alpha = isChromaticTheme ? 0.24 : 0.18;
        glow2Alpha = isChromaticTheme ? 0.2 : 0.15;

        cardShadow = [
            `0 26px 56px -14px rgba(0, 0, 0, 0.62)`,
            `0 10px 24px -8px rgba(0, 0, 0, 0.42)`,
            `0 1px 0 0 ${formatRgba(glow1Rgb, 0.14)} inset`,
        ].join(", ");
    }

    const s1Str = formatRgb(stop1Rgb);
    const s2Str = formatRgb(stop2Rgb);
    const s3Str = formatRgb(stop3Rgb);
    const baseColor = formatRgb(mixRgb(stop1Rgb, stop2Rgb, 0.5));

    // Layered radial ambient pools + smooth diagonal gradient — all using html2canvas-safe rgb()/rgba()
    const backgroundImage = [
        `radial-gradient(circle at 86% 14%, ${formatRgba(glow1Rgb, glow1Alpha)} 0%, ${formatRgba(glow1Rgb, 0)} 56%)`,
        `radial-gradient(circle at 12% 88%, ${formatRgba(glow2Rgb, glow2Alpha)} 0%, ${formatRgba(glow2Rgb, 0)} 58%)`,
        `linear-gradient(135deg, ${s1Str} 0%, ${s2Str} 50%, ${s3Str} 100%)`,
    ].join(", ");

    return {
        baseColor,
        backgroundImage,
        cardShadow,
        cardBorderColor: formatRgb(border),
        stops: [s1Str, s2Str, s3Str],
    };
}

function readCssVarColor(rootStyle: CSSStyleDeclaration, varName: string): RgbaColor | null {
    const raw = rootStyle.getPropertyValue(varName);
    return parseCssColor(raw);
}

/**
 * Probe computed styles from actual utility classes on a hidden detached-offscreen node
 * inside document.body so plugin extraCss overrides (e.g. .bg-muted, .border, .rounded-2xl,
 * .aipp-markdown-link) are faithfully captured.
 */
function probeLiveThemeStyles(): {
    bubbleBg: RgbaColor | null;
    bubbleBorder: RgbaColor | null;
    bubbleRadius: string | null;
    mutedBg: RgbaColor | null;
    secondaryBg: RgbaColor | null;
    linkColor: RgbaColor | null;
    fontFamily: string | null;
} {
    if (typeof document === "undefined" || !document.body) {
        return {
            bubbleBg: null,
            bubbleBorder: null,
            bubbleRadius: null,
            mutedBg: null,
            secondaryBg: null,
            linkColor: null,
            fontFamily: null,
        };
    }

    const host = document.createElement("div");
    host.setAttribute("aria-hidden", "true");
    host.style.position = "fixed";
    host.style.left = "-99999px";
    host.style.top = "-99999px";
    host.style.visibility = "hidden";
    host.style.pointerEvents = "none";

    const bubbleProbe = document.createElement("div");
    bubbleProbe.className = "rounded-2xl border border-border bg-background text-foreground";

    const mutedProbe = document.createElement("div");
    mutedProbe.className = "bg-muted";

    const secondaryProbe = document.createElement("div");
    secondaryProbe.className = "bg-secondary";

    const linkProbe = document.createElement("a");
    linkProbe.className = "aipp-markdown-link";
    linkProbe.textContent = "link";

    host.append(bubbleProbe, mutedProbe, secondaryProbe, linkProbe);
    document.body.appendChild(host);

    try {
        const bubbleStyle = window.getComputedStyle(bubbleProbe);
        const mutedStyle = window.getComputedStyle(mutedProbe);
        const secondaryStyle = window.getComputedStyle(secondaryProbe);
        const linkStyle = window.getComputedStyle(linkProbe);
        const bodyStyle = window.getComputedStyle(document.body);

        const rawRadius = bubbleStyle.borderTopLeftRadius;
        const parsedRadius = Number.parseFloat(rawRadius);
        const bubbleRadius =
            Number.isFinite(parsedRadius) && parsedRadius > 0
                ? `${clamp(parsedRadius, 10, 28)}px`
                : null;

        const fontFamily = bodyStyle.fontFamily?.trim() || null;

        return {
            bubbleBg: parseCssColor(bubbleStyle.backgroundColor),
            bubbleBorder: parseCssColor(bubbleStyle.borderTopColor),
            bubbleRadius,
            mutedBg: parseCssColor(mutedStyle.backgroundColor),
            secondaryBg: parseCssColor(secondaryStyle.backgroundColor),
            linkColor: parseCssColor(linkStyle.color),
            fontFamily,
        };
    } finally {
        host.remove();
    }
}

/**
 * Resolve the currently active AIPP theme (default light/dark, built-in themes, or plugin themes)
 * into pure rgb()/rgba() tokens plus an algorithmically computed gradient backdrop.
 */
export function resolveExportTheme(): ExportColorScheme {
    const isDark =
        typeof document !== "undefined" &&
        document.documentElement.classList.contains("dark");
    const fallback = isDark ? FALLBACK_DARK_PALETTE : FALLBACK_LIGHT_PALETTE;

    const rootStyle =
        typeof document !== "undefined" && typeof window !== "undefined"
            ? window.getComputedStyle(document.documentElement)
            : null;
    const probed = probeLiveThemeStyles();

    const readVar = (name: string, fb: RgbaColor): RgbaColor => {
        if (!rootStyle) return fb;
        return readCssVarColor(rootStyle, name) ?? fb;
    };

    const background = compositeOver(
        probed.bubbleBg ?? readVar("--background", fallback.background),
        fallback.background,
    );
    const foreground = compositeOver(readVar("--foreground", fallback.foreground), background);
    const card = compositeOver(readVar("--card", background), background);
    const cardForeground = compositeOver(readVar("--card-foreground", foreground), card);
    const primary = compositeOver(readVar("--primary", fallback.primary), background);
    const primaryForeground = compositeOver(
        readVar("--primary-foreground", fallback.primaryForeground),
        primary,
    );
    const secondary = compositeOver(
        probed.secondaryBg ?? readVar("--secondary", fallback.secondary),
        background,
    );
    const secondaryForeground = compositeOver(
        readVar("--secondary-foreground", fallback.secondaryForeground),
        secondary,
    );
    const muted = compositeOver(
        probed.mutedBg ?? readVar("--muted", fallback.muted),
        background,
    );
    const mutedForeground = compositeOver(
        readVar("--muted-foreground", fallback.mutedForeground),
        background,
    );
    const accent = compositeOver(readVar("--accent", secondary), background);
    const border = compositeOver(
        probed.bubbleBorder ?? readVar("--border", fallback.border),
        background,
    );
    const success = compositeOver(readVar("--success", fallback.success), background);
    const error = compositeOver(readVar("--destructive", fallback.error), background);
    const link = compositeOver(probed.linkColor ?? fallback.link, background);

    const shinePrimary = rootStyle ? readCssVarColor(rootStyle, "--shine-primary") : null;
    const shineSecondary = rootStyle ? readCssVarColor(rootStyle, "--shine-secondary") : null;
    const shineTertiary = rootStyle ? readCssVarColor(rootStyle, "--shine-tertiary") : null;
    const action = rootStyle ? readCssVarColor(rootStyle, "--action") : null;

    const backdrop = computeExportBackdrop({
        isDark,
        background,
        foreground,
        card,
        primary,
        secondary,
        muted,
        accent,
        border,
        shinePrimary,
        shineSecondary,
        shineTertiary,
        action,
    });

    // If the theme doesn't distinguish user bubble from card, blend slightly toward secondary for conversation view
    const userBubbleColor = mixRgb(background, secondary, 0.72);

    return {
        isDark,
        fontFamily: probed.fontFamily || DEFAULT_FONT_FAMILY,
        bubbleRadius: probed.bubbleRadius || "16px",
        background: formatRgb(background),
        foreground: formatRgb(foreground),
        muted: formatRgb(muted),
        mutedForeground: formatRgb(mutedForeground),
        border: formatRgb(border),
        card: formatRgb(card),
        cardForeground: formatRgb(cardForeground),
        primary: formatRgb(primary),
        primaryForeground: formatRgb(primaryForeground),
        secondary: formatRgb(secondary),
        secondaryForeground: formatRgb(secondaryForeground),
        userBubble: formatRgb(userBubbleColor),
        assistantBubble: formatRgb(background),
        tableHeaderBg: formatRgb(muted),
        success: formatRgb(success),
        error: formatRgb(error),
        warning: formatRgb(fallback.warning),
        link: formatRgb(link),
        codeBg: formatRgb(muted),
        codeText: formatRgb(foreground),
        backdrop,
    };
}
