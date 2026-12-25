(() => {
    const React = (window as any).React as typeof import("react");
    const theme = "crayon-christmas";
    const preference = "aipp.crayon-christmas.snow";
    const red = "#a23720", green = "#315935", gold = "#d29920";

    function prng(seed: number) {
        return () => (seed = seed * 16807 % 2147483647) / 2147483647;
    }

    function releaseCanvas(cv: HTMLCanvasElement) {
        cv.width = 0;
        cv.height = 0;
    }

    function encodeAndRelease(cv: HTMLCanvasElement, quality = .84): string {
        let url = cv.toDataURL("image/webp", quality);
        if (!url.startsWith("data:image/webp")) url = cv.toDataURL("image/png");
        releaseCanvas(cv);
        return url;
    }

    function mixHex(a: string, b: string, t: number) {
        const k = Math.max(0, Math.min(1, t));
        const pa = parseInt(a.slice(1), 16), pb = parseInt(b.slice(1), 16);
        const r = Math.round(((pa >> 16) & 255) * (1 - k) + ((pb >> 16) & 255) * k);
        const g = Math.round(((pa >> 8) & 255) * (1 - k) + ((pb >> 8) & 255) * k);
        const bl = Math.round((pa & 255) * (1 - k) + (pb & 255) * k);
        return `rgb(${r},${g},${bl})`;
    }

    function chalkOn(c: CanvasRenderingContext2D, rand: () => number, path: string, color: string, width: number, scatter = 1, passes = 12) {
        const jitter = () => rand() - .5;
        c.strokeStyle = color;
        for (let i = 0; i < passes; i++) {
            c.save();
            c.translate(jitter() * width * .4 * scatter, jitter() * width * .42 * scatter);
            c.globalAlpha = i === 0 ? .62 : .28;
            c.lineWidth = width * (i === 0 ? .69 : rand() * .65 + .22);
            c.stroke(new Path2D(path.replace(/[0-9]+/g, s => String(+s + jitter() * scatter * 2.6))));
            c.restore();
        }
    }

    // Draw once per color mode in the same 241 × 370 coordinates used by the snow ledges.
    const cachedTrees: Partial<Record<"light" | "dark", HTMLCanvasElement>> = {};
    function drawTree(darkMode: boolean) {
        const key = darkMode ? "dark" : "light";
        if (cachedTrees[key]) return cachedTrees[key]!;
        const treeRed = darkMode ? "#db5b3e" : red;
        const treeGreen = darkMode ? "#4e8d58" : green;
        const treeGold = darkMode ? "#f3c046" : gold;
        const trunk = darkMode ? "#a6452b" : "#822917";
        const art = document.createElement("canvas");
        art.width = 482;
        art.height = 740;
        const c = art.getContext("2d")!;
        c.scale(2, 2);
        c.lineCap = c.lineJoin = "round";
        const random = prng(34711);
        const jitter = () => random() - .5;
        const chalk = (path: string, color: string, width: number, scatter = 1) => chalkOn(c, random, path, color, width, scatter);
        function star(x: number, y: number, size: number, angle: number) {
            c.save();
            c.translate(x, y);
            c.rotate(angle);
            c.scale(size / 24, size / 24);
            chalk("M12 1L18 25L1 10L26 8L5 24Z", treeGold, darkMode ? 3.2 : 3);
            c.restore();
        }
        chalk("M115 323L109 356L130 354L125 326L119 353L121 333", trunk, 7);
        chalk("M112 47C110 73 94 75 100 89Q104 94 116 83", treeRed, 5);
        chalk("M131 79C168 106 60 116 74 135C89 155 174 98 151 96M134 84C152 104 77 114 83 134Q94 144 140 112", treeRed, 5, 1.4);
        chalk("M88 125Q55 154 114 137C174 116 181 120 163 147C133 184 46 174 47 201C48 226 155 182 179 157", treeRed, 5.5, 1.6);
        chalk("M169 130C163 165 42 181 57 201C72 221 194 170 172 154M58 183C7 232 117 211 161 175", treeRed, 3, 1.6);
        chalk("M75 210C29 224 15 252 53 256C83 259 227 204 186 184M53 222C6 275 178 217 181 189", treeRed, 5, 1.4);
        chalk("M170 189C220 170 231 203 190 231C131 271 13 266 19 301C24 330 218 275 220 248Q222 218 179 247", treeRed, 5.5, 1.6);
        chalk("M198 195C221 222 128 253 78 266Q12 283 29 301C68 321 210 267 211 248M47 268C12 277 4 313 43 314", treeRed, 3.2, 2);
        chalk("M43 313C13 334 55 344 134 320C204 299 240 267 215 263M66 315C2 351 207 310 221 273M48 332Q95 354 198 305", treeRed, 5.3, 1.7);
        chalk("M145 96Q156 119 68 144Q92 172 179 174Q163 221 29 255Q111 299 224 274", treeGreen, 10, 1.35);
        chalk("M143 91C146 110 108 127 69 136M67 146Q102 185 182 180Q144 237 33 262Q116 303 218 283", treeGold, 4.6);
        chalk("M70 140Q111 172 181 170M173 187Q141 228 27 251Q135 292 219 269", treeGreen, 2.8);
        star(87,91,19,-.27);
        star(134,139,21,.13);
        star(91,203,23,.15);
        star(165,242,22,-.22);
        star(60,295,24,-.1);
        [[127,70,7],[60,166,7],[114,192,8],[198,169,6],[37,216,6],[121,247,8],[155,303,8],[216,231,7],[82,345,5]]
            .forEach(([x,y,s],i) => chalk("M" + x + " " + y + "l1 1", i === 1 || i === 4 ? treeGreen : treeGold, s, .6));
        chalk("M110 42Q83 11 66 24Q52 51 67 55Q86 58 111 42M119 39C153 8 173 4 170 43Q167 56 122 43M110 47L76 82L91 76L94 85L115 49M124 44L154 73L141 70L141 82L117 49", treeRed, 4.1);
        chalk("M112 37C48 2 64 29 66 55Q80 67 112 42M122 39C158 10 180 29 169 47Q148 62 122 41M110 45L90 71M122 48L139 67", treeGreen, 3);
        chalk("M107 35Q113 28 122 34L121 46L108 47L108 37L114 40L119 35", treeRed, 6);
        const pixels = c.getImageData(0, 0, art.width, art.height);
        const d = pixels.data;
        for (let i = 0; i < d.length; i += 4) {
            if (!d[i + 3]) continue;
            const grain = random(), shade = jitter() * (darkMode ? 34 : 39);
            d[i] = Math.max(0, Math.min(255, d[i] + shade));
            d[i + 1] = Math.max(0, Math.min(255, d[i + 1] + shade));
            d[i + 2] = Math.max(0, Math.min(255, d[i + 2] + shade));
            d[i + 3] *= grain < .1 ? grain * 2 : grain < .22 ? .64 : 1;
        }
        c.putImageData(pixels, 0, 0);
        cachedTrees[key] = art;
        return art;
    }

    type FlakeSprites = {
        lightDot: HTMLCanvasElement;
        darkDot: HTMLCanvasElement;
        lightCrystal: HTMLCanvasElement;
        darkCrystal: HTMLCanvasElement;
    };
    let cachedFlakeSprites: FlakeSprites | null = null;
    function getFlakeSprites(): FlakeSprites {
        if (cachedFlakeSprites) return cachedFlakeSprites;
        const makeDot = (stops: [number, string][]) => {
            const cv = document.createElement("canvas");
            cv.width = cv.height = 36;
            const g = cv.getContext("2d")!;
            const grad = g.createRadialGradient(18, 17, 1, 18, 18, 15.5);
            for (const [offset, color] of stops) grad.addColorStop(offset, color);
            g.fillStyle = grad;
            g.fillRect(0, 0, 36, 36);
            return cv;
        };
        const makeCrystal = (darkMode: boolean) => {
            const cv = document.createElement("canvas");
            cv.width = cv.height = 36;
            const g = cv.getContext("2d")!;
            g.translate(18, 18);
            g.lineCap = "round";
            g.strokeStyle = darkMode ? "rgba(232,244,255,0.94)" : "rgba(116,149,178,0.88)";
            g.lineWidth = darkMode ? 2.1 : 2.3;
            for (let a = 0; a < 6; a++) {
                g.save();
                g.rotate((a * Math.PI) / 3);
                g.beginPath();
                g.moveTo(0, 0);
                g.lineTo(0, -12.5);
                g.moveTo(0, -7.2);
                g.lineTo(-3.4, -10.2);
                g.moveTo(0, -7.2);
                g.lineTo(3.4, -10.2);
                g.stroke();
                g.restore();
            }
            g.fillStyle = darkMode ? "#ffffff" : "#f5fafe";
            g.beginPath();
            g.arc(0, 0, 2.7, 0, Math.PI * 2);
            g.fill();
            return cv;
        };
        cachedFlakeSprites = {
            lightDot: makeDot([
                [0, "#ffffff"],
                [.36, "#e3eef7"],
                [.66, "rgba(128,158,184,0.82)"],
                [.84, "rgba(128,158,184,0.28)"],
                [1, "rgba(128,158,184,0)"],
            ]),
            darkDot: makeDot([
                [0, "#ffffff"],
                [.42, "rgba(222,239,255,0.92)"],
                [.74, "rgba(155,198,236,0.34)"],
                [1, "rgba(155,198,236,0)"],
            ]),
            lightCrystal: makeCrystal(false),
            darkCrystal: makeCrystal(true),
        };
        return cachedFlakeSprites;
    }

    // Tileable paper-tooth, wax shade, and cotton-paper patterns built once per window.
    type CrayonTextures = {
        tooth: HTMLCanvasElement;
        shade: HTMLCanvasElement;
        paper: HTMLCanvasElement;
        darkPaper: HTMLCanvasElement;
    };
    let cachedTextures: CrayonTextures | null = null;
    function getCrayonTextures(): CrayonTextures {
        if (cachedTextures) return cachedTextures;
        const size = 128, coarseSize = 28;
        const rand = prng(91813);
        const grid = new Float32Array(coarseSize * coarseSize);
        for (let i = 0; i < grid.length; i++) grid[i] = rand();
        const sampleCoarse = (x: number, y: number) => {
            const gx = (x / size) * coarseSize, gy = (y / size) * coarseSize;
            const x0 = Math.floor(gx) % coarseSize, y0 = Math.floor(gy) % coarseSize;
            const x1 = (x0 + 1) % coarseSize, y1 = (y0 + 1) % coarseSize;
            const fx = gx - Math.floor(gx), fy = gy - Math.floor(gy);
            const a = grid[y0 * coarseSize + x0] * (1 - fx) + grid[y0 * coarseSize + x1] * fx;
            const b = grid[y1 * coarseSize + x0] * (1 - fx) + grid[y1 * coarseSize + x1] * fx;
            return a * (1 - fy) + b * fy;
        };

        const make = (fill: (d: Uint8ClampedArray, x: number, y: number, idx: number) => void) => {
            const cv = document.createElement("canvas");
            cv.width = cv.height = size;
            const ctx = cv.getContext("2d")!;
            const img = ctx.createImageData(size, size);
            for (let y = 0; y < size; y++) {
                for (let x = 0; x < size; x++) {
                    fill(img.data, x, y, (y * size + x) * 4);
                }
            }
            ctx.putImageData(img, 0, 0);
            return cv;
        };

        const tooth = make((d, x, y, idx) => {
            const g = sampleCoarse(x, y) * .48 + rand() * .52;
            // Dry paper valleys lift wax pigment off the stroke.
            let cut = 0;
            if (g < .14) cut = Math.round(178 + (.14 - g) * 560);
            else if (g < .28) cut = Math.round(58 + (.28 - g) * 410);
            d[idx] = d[idx + 1] = d[idx + 2] = 0;
            d[idx + 3] = Math.min(244, cut);
        });

        const shade = make((d, x, y, idx) => {
            const v = (sampleCoarse(x, y) * .35 + rand() * .65) - .5;
            if (v > 0) {
                d[idx] = 255; d[idx + 1] = 250; d[idx + 2] = 236;
                d[idx + 3] = Math.round(v * 68);
            } else {
                d[idx] = 74; d[idx + 1] = 24; d[idx + 2] = 12;
                d[idx + 3] = Math.round(-v * 72);
            }
        });

        const paper = make((d, x, y, idx) => {
            const g = sampleCoarse(x, y) * .5 + rand() * .5;
            d[idx] = 138; d[idx + 1] = 94; d[idx + 2] = 58;
            d[idx + 3] = g < .18 ? Math.round((.18 - g) * 58) : 0;
        });

        const darkPaper = make((d, x, y, idx) => {
            const g = sampleCoarse(x, y) * .5 + rand() * .5;
            d[idx] = 218; d[idx + 1] = 228; d[idx + 2] = 244;
            d[idx + 3] = g < .16 ? Math.round((.16 - g) * 34) : 0;
        });

        cachedTextures = { tooth, shade, paper, darkPaper };
        return cachedTextures;
    }

    type LoopPoint = { x: number; y: number; nx: number; ny: number; s: number; isTop: boolean };

    function sampleCapsulePerimeter(x: number, y: number, w: number, h: number, r: number): LoopPoint[] {
        const pts: LoopPoint[] = [];
        const rad = Math.max(4, Math.min(r, w / 2, h / 2));
        let s = 0;
        const pushLine = (x0: number, y0: number, x1: number, y1: number, nx: number, ny: number, isTop: boolean) => {
            const len = Math.hypot(x1 - x0, y1 - y0);
            if (len < 1) return;
            const steps = Math.max(2, Math.round(len / 8));
            for (let i = 0; i < steps; i++) {
                const t = i / steps;
                pts.push({ x: x0 + (x1 - x0) * t, y: y0 + (y1 - y0) * t, nx, ny, s: s + len * t, isTop });
            }
            s += len;
        };
        const pushArc = (cx: number, cy: number, a0: number, a1: number) => {
            const arcLen = Math.abs(a1 - a0) * rad;
            const steps = Math.max(5, Math.round(arcLen / 6));
            for (let i = 0; i < steps; i++) {
                const a = a0 + (a1 - a0) * (i / steps);
                const nx = Math.cos(a), ny = Math.sin(a);
                pts.push({ x: cx + nx * rad, y: cy + ny * rad, nx, ny, s: s + arcLen * (i / steps), isTop: false });
            }
            s += arcLen;
        };
        pushLine(x + rad, y, x + w - rad, y, 0, -1, true);
        pushArc(x + w - rad, y + rad, -Math.PI / 2, 0);
        pushLine(x + w, y + rad, x + w, y + h - rad, 1, 0, false);
        pushArc(x + w - rad, y + h - rad, 0, Math.PI / 2);
        pushLine(x + w - rad, y + h, x + rad, y + h, 0, 1, false);
        pushArc(x + rad, y + h - rad, Math.PI / 2, Math.PI);
        pushLine(x, y + h - rad, x, y + rad, -1, 0, false);
        pushArc(x + rad, y + rad, Math.PI, Math.PI * 1.5);
        return pts;
    }

    function buildOrganicLoop(pts: LoopPoint[], amp: number, phase: number, offset = 0) {
        const n = pts.length;
        const shifted = new Array<{ x: number; y: number }>(n);
        for (let i = 0; i < n; i++) {
            const p = pts[i];
            const topScale = p.isTop ? .55 : 1;
            const wave = Math.sin(p.s * .035 + phase) * .54
                + Math.sin(p.s * .091 + phase * 1.7 + 1.1) * .30
                + Math.cos(p.s * .185 + phase * .6 + .4) * .16;
            const d = offset + wave * amp * topScale;
            shifted[i] = { x: p.x + p.nx * d, y: p.y + p.ny * d };
        }
        const path = new Path2D();
        const last = shifted[n - 1], first = shifted[0];
        path.moveTo((last.x + first.x) / 2, (last.y + first.y) / 2);
        for (let i = 0; i < n; i++) {
            const curr = shifted[i], next = shifted[(i + 1) % n];
            path.quadraticCurveTo(curr.x, curr.y, (curr.x + next.x) / 2, (curr.y + next.y) / 2);
        }
        path.closePath();
        return path;
    }

    function buildOrganicCircle(cx: number, cy: number, radius: number, amp: number, phase: number, steps = 40) {
        const pts: { x: number; y: number }[] = [];
        for (let i = 0; i < steps; i++) {
            const a = (i / steps) * Math.PI * 2;
            const r = radius + (Math.sin(a * 3 + phase) * .52 + Math.cos(a * 5 - phase * 1.4) * .31 + Math.sin(a * 7 + phase * .8) * .17) * amp;
            pts.push({ x: cx + Math.cos(a) * r, y: cy + Math.sin(a) * r });
        }
        const path = new Path2D();
        const last = pts[steps - 1], first = pts[0];
        path.moveTo((last.x + first.x) / 2, (last.y + first.y) / 2);
        for (let i = 0; i < steps; i++) {
            const curr = pts[i], next = pts[(i + 1) % steps];
            path.quadraticCurveTo(curr.x, curr.y, (curr.x + next.x) / 2, (curr.y + next.y) / 2);
        }
        path.closePath();
        return path;
    }

    function applyCrayonGrain(ctx: CanvasRenderingContext2D, width: number, height: number, seed: number,
                              cx: number, cy: number, edgeStart: number, edgeSpan: number, interiorTooth = .055, shadeStrength = 34) {
        const rand = prng(seed);
        const img = ctx.getImageData(0, 0, width, height);
        const d = img.data;
        for (let y = 0; y < height; y++) {
            for (let x = 0; x < width; x++) {
                const idx = (y * width + x) * 4;
                if (!d[idx + 3]) continue;
                const grain = rand();
                const shade = (rand() - .5) * shadeStrength;
                d[idx] = Math.max(0, Math.min(255, d[idx] + shade));
                d[idx + 1] = Math.max(0, Math.min(255, d[idx + 1] + shade));
                d[idx + 2] = Math.max(0, Math.min(255, d[idx + 2] + shade));
                const dist = Math.hypot(x - cx, y - cy);
                const edge = edgeSpan > 0 ? Math.max(0, Math.min(1, (dist - edgeStart) / edgeSpan)) : 0;
                const holeCut = interiorTooth + edge * .28;
                const softCut = holeCut + .11 + edge * .12;
                if (grain < holeCut) {
                    d[idx + 3] = Math.round(d[idx + 3] * (edge > .15 ? grain * 1.7 : .28 + grain * 4.5));
                } else if (grain < softCut) {
                    d[idx + 3] = Math.round(d[idx + 3] * (.72 - edge * .18));
                }
            }
        }
        ctx.putImageData(img, 0, 0);
    }

    function drawSendButtonArt(kind: "send" | "stop", darkMode: boolean): string {
        const size = 128;
        const out = document.createElement("canvas");
        out.width = out.height = size;
        const octx = out.getContext("2d")!;
        const s = size / 80;
        octx.scale(s, s);
        octx.lineCap = octx.lineJoin = "round";

        // Soft warm shadow underneath the wax button (disc radius ~32.5 in 80x80).
        octx.save();
        octx.translate(.7, 2.8);
        octx.fillStyle = darkMode ? "rgba(6, 10, 16, 0.34)" : "rgba(128, 42, 22, 0.14)";
        octx.fill(buildOrganicCircle(40, 40, 32.2, 1.1, .4));
        octx.restore();
        octx.save();
        octx.translate(.2, 1.4);
        octx.fillStyle = darkMode ? "rgba(6, 10, 16, 0.2)" : "rgba(128, 42, 22, 0.09)";
        octx.fill(buildOrganicCircle(40, 40, 31.8, .95, 1.2));
        octx.restore();

        // Layer 1: hand-colored crimson crayon disc with diagonal hatching + outer chalk rim.
        const disc = document.createElement("canvas");
        disc.width = disc.height = size;
        const dc = disc.getContext("2d")!;
        dc.scale(s, s);
        dc.lineCap = dc.lineJoin = "round";
        const rand = prng(kind === "send" ? 51209 : 77419);
        const jitter = () => rand() - .5;
        const baseColor = darkMode
            ? (kind === "send" ? "#cb4d32" : "#b54229")
            : (kind === "send" ? "#a53821" : "#95311c");
        const lightColor = darkMode
            ? (kind === "send" ? "#e66b4c" : "#d65d40")
            : (kind === "send" ? "#c44f30" : "#b24227");
        const deepColor = darkMode
            ? (kind === "send" ? "#a3361f" : "#8f2f1b")
            : (kind === "send" ? "#842917" : "#752212");
        const midColor = darkMode ? "#db5b3e" : red;
        const gleamGold = darkMode ? "#f3c046" : gold;

        const bodyLoop = buildOrganicCircle(40, 40, 31.8, 1.2, kind === "send" ? .6 : 1.9);
        dc.save();
        dc.globalAlpha = .86;
        dc.fillStyle = baseColor;
        dc.fill(bodyLoop);

        // Diagonal back-and-forth crayon strokes inside the disc.
        dc.clip(buildOrganicCircle(40, 40, 32.6, 1.25, kind === "send" ? 1.1 : 2.3));
        for (const [angle, spacing, alpha, width] of [[-.56, 3.2, .36, 4.8], [-.40, 4.4, .24, 3.6]] as const) {
            dc.save();
            dc.translate(40, 40);
            dc.rotate(angle);
            for (let y = -36; y <= 36; y += spacing) {
                const tone = y < -9 ? lightColor : y > 11 ? deepColor : midColor;
                dc.strokeStyle = tone;
                dc.globalAlpha = alpha * (.82 + rand() * .38);
                dc.lineWidth = width * (.72 + rand() * .46);
                dc.beginPath();
                const y0 = y + jitter() * 1.8;
                const yc = y + jitter() * 2.3;
                const y1 = y + jitter() * 1.8;
                dc.moveTo(-38, y0);
                dc.quadraticCurveTo(jitter() * 7, yc, 38, y1);
                dc.stroke();
            }
            dc.restore();
        }
        // Subtle warm gold crayon gleam along the upper-left arc.
        dc.strokeStyle = gleamGold;
        for (let i = 0; i < 4; i++) {
            dc.globalAlpha = .17 + rand() * .09;
            dc.lineWidth = 2.3 + rand() * 1.5;
            dc.beginPath();
            dc.arc(39.4 + jitter() * 1.6, 39.4 + jitter() * 1.6, 25.2 + jitter() * 2.4, Math.PI * 1.06, Math.PI * 1.46);
            dc.stroke();
        }
        dc.restore();

        // Multi-pass hand-sketched outer crayon contour.
        for (let i = 0; i < 12; i++) {
            dc.save();
            dc.translate(jitter() * 1.6, jitter() * 1.6);
            dc.strokeStyle = i % 3 === 0 ? deepColor : i % 3 === 1 ? midColor : lightColor;
            dc.globalAlpha = i === 0 ? .52 : .24 + rand() * .15;
            dc.lineWidth = i === 0 ? 2.7 : 1.4 + rand() * 2.2;
            dc.stroke(buildOrganicCircle(40, 40, 32.1 + jitter() * 1.2, 1.3, i * .9 + .3));
            dc.restore();
        }
        // Extra dry-crayon end-loop flick on the rim for authentic handmade character.
        dc.save();
        dc.strokeStyle = deepColor;
        dc.globalAlpha = .36;
        dc.lineWidth = 1.7;
        dc.beginPath();
        dc.arc(40.5, 39.8, 32.8, -1.15, -.28);
        dc.stroke();
        dc.restore();

        applyCrayonGrain(dc, size, size, kind === "send" ? 61091 : 88231, size / 2, size / 2, size * .35, size * .075, .055, 36);
        octx.drawImage(disc, 0, 0, 80, 80);
        releaseCanvas(disc);

        // Stop state adds a delicate hand-drawn warm gold crayon dashed halo around the rim.
        if (kind === "stop") {
            const halo = document.createElement("canvas");
            halo.width = halo.height = size;
            const hc = halo.getContext("2d")!;
            hc.scale(s, s);
            hc.lineCap = hc.lineJoin = "round";
            const hrand = prng(43917);
            const hj = () => hrand() - .5;
            for (let k = 0; k < 10; k++) {
                const a0 = (k / 10) * Math.PI * 2 + .08 + hj() * .07;
                const a1 = a0 + .34 + hj() * .06;
                for (let p = 0; p < 5; p++) {
                    hc.strokeStyle = p === 0 ? gleamGold : (darkMode ? "#d89c2a" : "#b97f18");
                    hc.globalAlpha = p === 0 ? .56 : .25;
                    hc.lineWidth = 1.4 + hrand() * 1.2;
                    hc.beginPath();
                    hc.arc(40 + hj() * .8, 40 + hj() * .8, 36.4 + hj() * .7, a0, a1);
                    hc.stroke();
                }
            }
            applyCrayonGrain(hc, size, size, 43991, size / 2, size / 2, size * .41, size * .075, .12, 22);
            octx.drawImage(halo, 0, 0, 80, 80);
            releaseCanvas(halo);
        }

        // Layer 2: hand-drawn cream chalk icon (upward arrow for send, rounded square for stop).
        const icon = document.createElement("canvas");
        icon.width = icon.height = size;
        const ic = icon.getContext("2d")!;
        ic.scale(s, s);
        ic.lineCap = ic.lineJoin = "round";
        const irand = prng(kind === "send" ? 31415 : 27182);
        if (kind === "send") {
            chalkOn(ic, irand, "M40 55Q39 40 40 25", "#f3e6cf", 5.2, .68, 5);
            chalkOn(ic, irand, "M27 38Q34 31 40 24Q46 31 53 38", "#f3e6cf", 5.2, .68, 5);
            chalkOn(ic, irand, "M40 55Q40 40 40 25", "#fffef9", 4.3, .54, 9);
            chalkOn(ic, irand, "M27 38Q34 31 40 24Q46 31 53 38", "#fffef9", 4.3, .54, 9);
        } else {
            // Hand-colored cream chalk rounded square.
            ic.save();
            ic.fillStyle = "#fffef9";
            ic.globalAlpha = .86;
            ic.beginPath();
            ic.roundRect(29.5, 29.5, 21, 21, 4.5);
            ic.fill();
            ic.restore();
            chalkOn(ic, irand, "M31 34L49 32M30 41L50 39M31 47L49 46", "#fffef9", 4.6, .5, 4);
            chalkOn(ic, irand, "M34 29Q40 28 46 29Q51 30 51 35Q52 40 51 46Q50 51 45 51Q40 52 34 51Q29 50 29 45Q28 40 29 35Q29 29 34 29", "#fffef9", 3.3, .5, 8);
        }
        applyCrayonGrain(ic, size, size, kind === "send" ? 19283 : 98213, size / 2, size / 2, size, 0, .065, 16);
        octx.drawImage(icon, 0, 0, 80, 80);
        releaseCanvas(icon);

        return encodeAndRelease(out, .86);
    }

    function drawAddRingArt(body: string, core: string, seed: number): string {
        const size = 72;
        const cv = document.createElement("canvas");
        cv.width = cv.height = size;
        const c = cv.getContext("2d")!;
        c.scale(size / 40, size / 40);
        c.lineCap = c.lineJoin = "round";
        const rand = prng(seed);
        const jitter = () => rand() - .5;
        for (let i = 0; i < 10; i++) {
            c.save();
            c.translate(jitter() * 1.1, jitter() * 1.1);
            c.strokeStyle = i < 3 ? core : body;
            c.globalAlpha = i === 0 ? .55 : .25 + rand() * .16;
            c.lineWidth = i < 2 ? 1.6 : 1.15 + rand() * 1.65;
            c.stroke(buildOrganicCircle(20, 20, 17.5 + jitter() * .75, .85, i * 1.1 + .4, 28));
            c.restore();
        }
        applyCrayonGrain(c, size, size, seed + 17, size / 2, size / 2, size * .36, size * .11, .1, 26);
        return encodeAndRelease(cv, .85);
    }

    type BorderAssets = {
        boxLg: string;
        boxSm: string;
        boxSmFocus: string;
        divider: string;
        dividerFocus: string;
        progressTrack: string;
        progressFill: string;
        progressDanger: string;
    };

    function drawCrayonProgressTrack(darkMode: boolean): string {
        const w = 120, h = 10, scale = 1.5;
        const cv = document.createElement("canvas");
        cv.width = Math.round(w * scale);
        cv.height = Math.round(h * scale);
        const c = cv.getContext("2d")!;
        c.scale(scale, scale);
        c.lineCap = c.lineJoin = "round";
        const textures = getCrayonTextures();
        const toothPattern = c.createPattern(textures.tooth, "repeat");
        const rand = prng(darkMode ? 44109 : 44019);
        const j = () => rand() - .5;

        // Soft paper groove fill.
        c.fillStyle = darkMode ? "rgba(220, 232, 248, 0.08)" : "rgba(155, 114, 82, 0.13)";
        c.beginPath();
        c.roundRect(1, 1.5, w - 2, h - 3, 3.5);
        c.fill();

        // Subtle dry-crayon sketch lines along top and bottom of the track.
        const strokeColor = darkMode ? "#6d5b52" : "#c5a287";
        for (const yBase of [1.8, h - 1.8]) {
            for (let p = 0; p < 3; p++) {
                c.save();
                c.strokeStyle = strokeColor;
                c.globalAlpha = .24 + rand() * .14;
                c.lineWidth = .7 + rand() * .55;
                c.beginPath();
                const steps = 24;
                for (let i = 0; i <= steps; i++) {
                    const t = i / steps;
                    const x = t * w;
                    const a = t * Math.PI * 2;
                    const y = yBase + j() * .3 + (Math.sin(a * 3 + p * 1.4) * .32 + Math.cos(a * 6 - p) * .18);
                    if (i === 0) c.moveTo(x, y);
                    else c.lineTo(x, y);
                }
                c.stroke();
                c.restore();
            }
        }
        if (toothPattern) {
            c.globalCompositeOperation = "destination-out";
            c.globalAlpha = .72;
            c.fillStyle = toothPattern;
            c.fillRect(0, 0, w, h);
        }
        c.globalCompositeOperation = "source-over";
        return encodeAndRelease(cv, .82);
    }

    function drawCrayonProgressFill(
        colors: { base: string; light: string; deep: string; gold?: string },
        seed: number,
    ): string {
        const w = 120, h = 10, scale = 1.5;
        const cv = document.createElement("canvas");
        cv.width = Math.round(w * scale);
        cv.height = Math.round(h * scale);
        const c = cv.getContext("2d")!;
        c.scale(scale, scale);
        c.lineCap = c.lineJoin = "round";
        const textures = getCrayonTextures();
        const toothPattern = c.createPattern(textures.tooth, "repeat");
        const shadePattern = c.createPattern(textures.shade, "repeat");
        const rand = prng(seed);
        const j = () => rand() - .5;

        // Slightly organic horizontal wax band.
        c.save();
        c.fillStyle = colors.base;
        c.globalAlpha = .86;
        c.beginPath();
        c.moveTo(0, 1.8);
        for (let i = 0; i <= 24; i++) {
            const t = i / 24;
            const a = t * Math.PI * 2;
            c.lineTo(t * w, 1.5 + Math.sin(a * 3 + .4) * .4 + Math.cos(a * 7) * .2);
        }
        for (let i = 24; i >= 0; i--) {
            const t = i / 24;
            const a = t * Math.PI * 2;
            c.lineTo(t * w, h - 1.5 + Math.sin(a * 3 + 2.1) * .4 + Math.cos(a * 6 + .8) * .2);
        }
        c.closePath();
        c.fill();
        c.clip();

        // Diagonal back-and-forth crayon scribble strokes (seamless wrap across x = 0 / w).
        for (let x = -14; x < w + 14; x += 3.8) {
            for (const dx of [0, w, -w]) {
                const sx = x + dx;
                if (sx < -18 || sx > w + 18) continue;
                c.strokeStyle = rand() < .35 ? colors.light : rand() < .68 ? colors.base : colors.deep;
                c.globalAlpha = .34 + rand() * .24;
                c.lineWidth = 1.9 + rand() * 1.2;
                c.beginPath();
                c.moveTo(sx - 4 + j() * 1.4, h + 1);
                c.lineTo(sx + 4.5 + j() * 1.4, -1);
                c.stroke();
            }
        }

        // Horizontal wax drag passes + subtle warm gleam along upper ridge.
        for (let p = 0; p < 4; p++) {
            c.strokeStyle = p === 0 && colors.gold ? colors.gold : p % 2 === 0 ? colors.light : colors.deep;
            c.globalAlpha = p === 0 && colors.gold ? .22 : .26 + rand() * .16;
            c.lineWidth = 1.3 + rand() * 1.1;
            c.beginPath();
            const y0 = p === 0 ? 2.5 : 2.2 + (p / 3) * (h - 4.4);
            for (let i = 0; i <= 24; i++) {
                const t = i / 24;
                const a = t * Math.PI * 2;
                const y = y0 + Math.sin(a * 2 + p * 1.3) * .48 + Math.cos(a * 5 + p) * .22;
                if (i === 0) c.moveTo(t * w, y);
                else c.lineTo(t * w, y);
            }
            c.stroke();
        }
        c.restore();

        // Apply wax pigment shade and dry-paper tooth texture.
        if (shadePattern) {
            c.globalCompositeOperation = "source-atop";
            c.globalAlpha = .9;
            c.fillStyle = shadePattern;
            c.fillRect(0, 0, w, h);
        }
        if (toothPattern) {
            c.globalCompositeOperation = "destination-out";
            c.globalAlpha = .72;
            c.fillStyle = toothPattern;
            c.fillRect(0, 0, w, h);
        }
        c.globalCompositeOperation = "source-over";
        return encodeAndRelease(cv, .82);
    }

    function drawCrayonBoxFrame(
        logicalSize: number,
        margin: number,
        radius: number,
        colors: { under: string; bodyA: string; bodyB: string; core: string; gold?: string },
        seed: number,
        weight = 1,
    ): string {
        const scale = 2;
        const px = logicalSize * scale;
        const cv = document.createElement("canvas");
        cv.width = cv.height = px;
        const c = cv.getContext("2d")!;
        c.scale(scale, scale);
        c.lineCap = c.lineJoin = "round";
        const textures = getCrayonTextures();
        const toothPattern = c.createPattern(textures.tooth, "repeat");
        const shadePattern = c.createPattern(textures.shade, "repeat");
        const pts = sampleCapsulePerimeter(margin, margin, logicalSize - margin * 2, logicalSize - margin * 2, radius);
        const rand = prng(seed);
        const j = () => rand() - .5;
        const amp = logicalSize > 64 ? .64 : .52;

        // Soft waxy under-rub passes.
        for (let i = 0; i < 2; i++) {
            c.save();
            c.translate(j() * 1.1, j() * 1.1);
            c.strokeStyle = i === 1 && colors.gold ? colors.gold : colors.under;
            c.globalAlpha = i === 1 && colors.gold ? .22 : .16 + rand() * .07;
            c.lineWidth = (2.4 + rand() * .85) * weight;
            c.stroke(buildOrganicLoop(pts, amp * 1.12, .7 + i * 1.6, j() * .65));
            c.restore();
        }

        // Layered crayon fibers.
        for (let i = 0; i < 6; i++) {
            c.save();
            c.translate(j() * .95, j() * .95);
            c.strokeStyle = i % 2 === 0 ? colors.bodyA : colors.bodyB;
            c.globalAlpha = .24 + rand() * .15;
            c.lineWidth = (1.3 + rand() * .9) * weight;
            c.stroke(buildOrganicLoop(pts, amp, 1.4 + i * 1.17, j() * .6));
            c.restore();
        }

        // Crisp wax-core passes with subtle dry-drag break.
        for (let i = 0; i < 2; i++) {
            c.save();
            c.translate(j() * .55, j() * .55);
            c.strokeStyle = colors.core;
            c.globalAlpha = .30 + rand() * .14;
            c.lineWidth = (.85 + rand() * .5) * weight;
            if (i === 1) c.setLineDash([14, 4, 22, 3, 10, 3]);
            c.stroke(buildOrganicLoop(pts, amp * .65, 2.9 + i * 1.8, j() * .3));
            c.restore();
        }

        if (shadePattern) {
            c.globalCompositeOperation = "source-atop";
            c.globalAlpha = 1;
            c.fillStyle = shadePattern;
            c.fillRect(0, 0, logicalSize, logicalSize);
        }
        if (toothPattern) {
            c.globalCompositeOperation = "destination-out";
            c.globalAlpha = 1;
            c.fillStyle = toothPattern;
            c.fillRect(0, 0, logicalSize, logicalSize);
        }
        c.globalCompositeOperation = "source-over";
        return encodeAndRelease(cv, .82);
    }

    function drawCrayonDividerSprite(
        colors: { under: string; bodyA: string; bodyB: string; core: string },
        seed: number,
    ): string {
        const logicalSize = 72;
        const scale = 2;
        const px = logicalSize * scale;
        const cv = document.createElement("canvas");
        cv.width = cv.height = px;
        const c = cv.getContext("2d")!;
        c.scale(scale, scale);
        c.lineCap = c.lineJoin = "round";
        const textures = getCrayonTextures();
        const toothPattern = c.createPattern(textures.tooth, "repeat");
        const shadePattern = c.createPattern(textures.shade, "repeat");
        const rand = prng(seed);
        const j = () => rand() - .5;

        function strokeStrip(horizontal: boolean, pos: number, phaseBase: number) {
            const steps = 28;
            const buildLine = (amp: number, phase: number, offset: number) => {
                const path = new Path2D();
                for (let i = 0; i <= steps; i++) {
                    const t = i / steps;
                    const coord = t * logicalSize;
                    const a = t * Math.PI * 2;
                    // Strictly periodic harmonics so border-image tiling has zero seam.
                    const wave = Math.sin(a * 2 + phase) * .52
                        + Math.sin(a * 4 + phase * 1.6 + .9) * .31
                        + Math.cos(a * 6 + phase * .7 + .3) * .17;
                    const cross = pos + offset + wave * amp;
                    const x = horizontal ? coord : cross;
                    const y = horizontal ? cross : coord;
                    if (i === 0) path.moveTo(x, y);
                    else path.lineTo(x, y);
                }
                return path;
            };
            // Under-rub
            c.save();
            c.strokeStyle = colors.under;
            c.globalAlpha = .17;
            c.lineWidth = 2.5;
            c.stroke(buildLine(.64, phaseBase, j() * .45));
            c.restore();
            // Primary fibers
            for (let i = 0; i < 5; i++) {
                c.save();
                c.strokeStyle = i % 2 === 0 ? colors.bodyA : colors.bodyB;
                c.globalAlpha = .24 + rand() * .14;
                c.lineWidth = 1.15 + rand() * .85;
                c.stroke(buildLine(.52, phaseBase + i * 1.23, j() * .55));
                c.restore();
            }
            // Wax core
            c.save();
            c.strokeStyle = colors.core;
            c.globalAlpha = .34;
            c.lineWidth = 1.0;
            c.setLineDash([12, 3, 18, 3, 10, 2]);
            c.stroke(buildLine(.38, phaseBase + 2.8, j() * .28));
            c.restore();
        }

        // Top, bottom, left, right strips centered inside each 7px logical (14px physical) slice.
        strokeStrip(true, 3.5, .4);
        strokeStrip(true, logicalSize - 3.5, 2.1);
        strokeStrip(false, 3.5, 3.7);
        strokeStrip(false, logicalSize - 3.5, 5.2);

        if (shadePattern) {
            c.globalCompositeOperation = "source-atop";
            c.globalAlpha = 1;
            c.fillStyle = shadePattern;
            c.fillRect(0, 0, logicalSize, logicalSize);
        }
        if (toothPattern) {
            c.globalCompositeOperation = "destination-out";
            c.globalAlpha = 1;
            c.fillStyle = toothPattern;
            c.fillRect(0, 0, logicalSize, logicalSize);
        }
        c.globalCompositeOperation = "source-over";
        return encodeAndRelease(cv, .82);
    }

    const cachedBorderAssets: Partial<Record<"light" | "dark", BorderAssets>> = {};
    function getBorderAssets(darkMode: boolean): BorderAssets {
        const key = darkMode ? "dark" : "light";
        if (cachedBorderAssets[key]) return cachedBorderAssets[key]!;
        cachedBorderAssets[key] = darkMode
            ? {
                boxLg: drawCrayonBoxFrame(72, 3.5, 9, { under: "#5a463d", bodyA: "#7d6052", bodyB: "#6b5247", core: "#947362" }, 31013, .95),
                boxSm: drawCrayonBoxFrame(56, 3, 6.5, { under: "#6e5144", bodyA: "#966956", bodyB: "#825949", core: "#b07c67" }, 31081, 1.0),
                boxSmFocus: drawCrayonBoxFrame(56, 3, 6.5, { under: "#b84e35", bodyA: "#db5b3e", bodyB: "#c94c31", core: "#f07c5c", gold: "#f3c046" }, 31121, 1.08),
                divider: drawCrayonDividerSprite({ under: "#534139", bodyA: "#735a4e", bodyB: "#634d43", core: "#8a6c5d" }, 31193),
                dividerFocus: drawCrayonDividerSprite({ under: "#a9432d", bodyA: "#db5b3e", bodyB: "#c94c31", core: "#f07c5c" }, 31247),
                progressTrack: drawCrayonProgressTrack(true),
                progressFill: drawCrayonProgressFill({ base: "#d65639", light: "#ef7a59", deep: "#a93b22", gold: "#f3c046" }, 31307),
                progressDanger: drawCrayonProgressFill({ base: "#ef4444", light: "#f87171", deep: "#b91c1c" }, 31391),
            }
            : {
                boxLg: drawCrayonBoxFrame(72, 3.5, 9, { under: "#d6b99c", bodyA: "#bd9172", bodyB: "#ad7e60", core: "#96674b" }, 21013, .95),
                boxSm: drawCrayonBoxFrame(56, 3, 6.5, { under: "#cda485", bodyA: "#b3775a", bodyB: "#a26549", core: "#8a5038" }, 21081, 1.0),
                boxSmFocus: drawCrayonBoxFrame(56, 3, 6.5, { under: "#c96842", bodyA: red, bodyB: "#b8452a", core: "#822917", gold }, 21121, 1.08),
                divider: drawCrayonDividerSprite({ under: "#d8bda2", bodyA: "#c1987a", bodyB: "#b38769", core: "#9e7054" }, 21193),
                dividerFocus: drawCrayonDividerSprite({ under: "#c96842", bodyA: red, bodyB: "#b8452a", core: "#822917" }, 21247),
                progressTrack: drawCrayonProgressTrack(false),
                progressFill: drawCrayonProgressFill({ base: "#a53821", light: "#c65232", deep: "#812716", gold }, 21307),
                progressDanger: drawCrayonProgressFill({ base: "#dc2626", light: "#ef4444", deep: "#991b1b" }, 21391),
            };
        return cachedBorderAssets[key]!;
    }

    type ButtonAssets = { send: string; stop: string; addIdle: string; addHover: string };
    const cachedButtonAssets: Partial<Record<"light" | "dark", ButtonAssets>> = {};
    function getButtonAssets(darkMode = false): ButtonAssets {
        const key = darkMode ? "dark" : "light";
        if (cachedButtonAssets[key]) return cachedButtonAssets[key]!;
        cachedButtonAssets[key] = {
            send: drawSendButtonArt("send", darkMode),
            stop: drawSendButtonArt("stop", darkMode),
            addIdle: darkMode
                ? drawAddRingArt("#a87059", "#c98b70", 14091)
                : drawAddRingArt("#b37356", "#8f5139", 14091),
            addHover: darkMode
                ? drawAddRingArt("#e06245", "#f3c046", 14197)
                : drawAddRingArt(red, "#822917", 14197),
        };
        return cachedButtonAssets[key]!;
    }

    // Each strip carries a local snow height profile. Only a full strip slides.
    function ledge(x0:number, y0:number, cx:number, cy:number, x1:number, y1:number,
                   start:number, end:number, depth:number, limit:number) {
        const points = Array.from({ length: 33 }, (_, i) => {
            const u = i / 32, t = start + (end - start) * u, v = 1 - t;
            const x = v*v*x0 + 2*v*t*cx + t*t*x1;
            const y = v*v*y0 + 2*v*t*cy + t*t*y1;
            const shape = Math.sin(Math.PI*u)**.55 * (.91 + .09*Math.sin(14*u+x0) + .05*Math.sin(23*u));
            return { x, y, shape, depth: depth * shape };
        });
        if (points[0].x > points[32].x) points.reverse();
        return { points, limit, slip: 0, direction: points[0].y > points[32].y ? -1 : 1 };
    }
    type Strip = ReturnType<typeof ledge>;
    type Particle = { x:number; y:number; radius:number; vx:number; vy:number; age:number; life:number };
    const random = Math.random;
    const clamp = (value:number, max:number) => Math.max(0, Math.min(max, value));
    const smoothstep = (e0:number, e1:number, x:number) => {
        const t = Math.max(0, Math.min(1, (x - e0) / (e1 - e0)));
        return t * t * (3 - 2 * t);
    };

    function scene(canvas: HTMLCanvasElement, frameCanvas: HTMLCanvasElement, main: HTMLElement, capsule: HTMLElement, input: HTMLElement) {
        const ctx = canvas.getContext("2d")!;
        const fctx = frameCanvas.getContext("2d")!;
        const scratch = document.createElement("canvas");
        const sctx = scratch.getContext("2d")!;
        const textures = getCrayonTextures();
        const toothPattern = sctx.createPattern(textures.tooth, "repeat");
        const shadePattern = sctx.createPattern(textures.shade, "repeat");
        const paperPattern = fctx.createPattern(textures.paper, "repeat");
        const darkPaperPattern = fctx.createPattern(textures.darkPaper, "repeat");
        const sprites = getFlakeSprites();
        const strips = [
            ledge(64,24,72,10,109,35,.01,.92,2.6,8),
            ledge(124,33,161,-1,169,24,.02,.97,2,9),
            ledge(145,94,156,117,68,142,.24,.98,5,12),
            ledge(68,142,92,170,179,172,.1,.93,6,12),
            ledge(179,172,163,219,29,253,.12,.61,3,11),
            ledge(179,172,163,219,29,253,.59,.99,6,12),
            ledge(29,253,111,297,224,272,.02,.45,4,13),
            ledge(29,253,111,297,224,272,.445,.96,8,11)
        ];
        const ready: Strip[] = [];
        const particles: Particle[] = [];
        const height = new Float32Array(161);
        for (let i = 0; i < height.length; i++) height[i] = 3 + Math.sin(i*.16) + random();
        let width = 0, origin = 0, top = 0, left = 0, right = 0, scale = 0, treeX = 0, treeY = 0, treeAlpha = 1, treeClipTop = 0;
        let lastScrollTop = -1, lastScrollHeight = -1;
        let time = 0, nextSlide = 2, sentAt = -2, frame = 0, last = 0;
        let active = false, dark = false, visible = false, snow = true;
        let flakes: ReturnType<typeof spawn>[] = [];

        // Input-box crayon frame state (redrawn only on resize or focus/hover change).
        const pad = 10;
        let boxW = 0, boxH = 0, frameRatio = 1, lastFrameKey = "";
        let focused = capsule.matches(":focus-within"), hovered = capsule.matches(":hover");
        let focusMix = focused ? 1 : hovered ? .35 : 0;

        function paintInputFrame() {
            if (!active || boxW <= 0 || boxH <= 0) return;
            const frameKey = `${Math.round(boxW)}|${Math.round(boxH)}|${frameRatio}|${dark ? 1 : 0}|${focusMix}`;
            if (frameKey === lastFrameKey && frameCanvas.width > 0) return;
            lastFrameKey = frameKey;
            const cw = boxW + pad * 2, ch = boxH + pad * 2;
            const pw = Math.ceil(cw * frameRatio), ph = Math.ceil(ch * frameRatio);
            if (frameCanvas.width !== pw || frameCanvas.height !== ph) {
                frameCanvas.width = pw;
                frameCanvas.height = ph;
                fctx.setTransform(frameRatio, 0, 0, frameRatio, 0, 0);
            }
            if (scratch.width !== pw || scratch.height !== ph) {
                scratch.width = pw;
                scratch.height = ph;
                sctx.setTransform(frameRatio, 0, 0, frameRatio, 0, 0);
            }
            fctx.clearRect(0, 0, cw, ch);
            const r = Math.min(28, boxH / 2);
            const pts = sampleCapsulePerimeter(pad + 1.5, pad + 1.5, boxW - 3, boxH - 3, Math.max(4, r - 1.5));
            const baseLoop = buildOrganicLoop(pts, .85, .55, 0);

            // Soft paper lift shadow underneath.
            fctx.save();
            fctx.translate(0, 2.3);
            fctx.fillStyle = dark
                ? `rgba(6, 10, 16, ${(0.28 + focusMix * 0.12).toFixed(3)})`
                : `rgba(130, 74, 42, ${(0.055 + focusMix * 0.03).toFixed(3)})`;
            fctx.fill(baseLoop);
            fctx.restore();
            fctx.save();
            fctx.translate(0, 1.1);
            fctx.fillStyle = dark ? "rgba(6, 10, 16, 0.16)" : "rgba(130, 82, 48, 0.04)";
            fctx.fill(baseLoop);
            fctx.restore();

            // Opaque drawing-paper fill with delicate fiber texture.
            fctx.save();
            fctx.fillStyle = dark ? "#1f252e" : "#fffef9";
            fctx.fill(baseLoop);
            fctx.clip(baseLoop);
            const fillPattern = dark ? darkPaperPattern : paperPattern;
            if (fillPattern) {
                fctx.fillStyle = fillPattern;
                fctx.fillRect(pad - 2, pad - 2, boxW + 4, boxH + 4);
            }
            const rimShade = fctx.createLinearGradient(0, pad + boxH - 14, 0, pad + boxH);
            if (dark) {
                rimShade.addColorStop(0, "rgba(219, 91, 62, 0)");
                rimShade.addColorStop(1, `rgba(219, 91, 62, ${(0.05 + focusMix * 0.045).toFixed(3)})`);
            } else {
                rimShade.addColorStop(0, "rgba(162, 55, 32, 0)");
                rimShade.addColorStop(1, `rgba(162, 55, 32, ${(0.028 + focusMix * 0.022).toFixed(3)})`);
            }
            fctx.fillStyle = rimShade;
            fctx.fillRect(pad, pad + boxH - 14, boxW, 16);
            fctx.restore();

            // Multi-pass waxy crayon border drawn to scratch, then textured with dry paper tooth.
            sctx.clearRect(0, 0, cw, ch);
            sctx.globalCompositeOperation = "source-over";
            sctx.lineCap = sctx.lineJoin = "round";

            const underColor = dark ? mixHex("#7c5749", "#c45c3c", focusMix) : mixHex("#cca07c", "#c8653f", focusMix);
            const bodyColorA = dark ? mixHex("#9e634d", "#db5b3e", focusMix) : mixHex("#b36f52", red, focusMix);
            const bodyColorB = dark ? mixHex("#8a5340", "#c94c31", focusMix) : mixHex("#a15b40", "#b8452a", focusMix);
            const coreColor = dark ? mixHex("#b87960", "#f07c5c", focusMix) : mixHex("#8c4f38", "#822917", focusMix);
            const focusGold = dark ? "#f3c046" : gold;

            const brand = prng(241225);
            const bj = () => brand() - .5;

            // Soft waxy under-rub passes.
            for (let i = 0; i < 3; i++) {
                sctx.save();
                sctx.translate(bj() * 1.9, bj() * 1.9);
                sctx.strokeStyle = i === 2 && focusMix > .15 ? focusGold : underColor;
                sctx.globalAlpha = i === 2 && focusMix > .15 ? .22 * focusMix : .18 + brand() * .08;
                sctx.lineWidth = 3.8 + brand() * 1.4;
                sctx.stroke(buildOrganicLoop(pts, 1.32, .9 + i * 1.4, bj() * 1.25));
                sctx.restore();
            }

            // Primary layered crayon strokes with individual weaving fibers.
            for (let i = 0; i < 8; i++) {
                sctx.save();
                sctx.translate(bj() * 1.65, bj() * 1.65);
                sctx.strokeStyle = i % 2 === 0 ? bodyColorA : bodyColorB;
                sctx.globalAlpha = (.27 + brand() * .16) * (.94 + focusMix * .16);
                sctx.lineWidth = (2.1 + brand() * 1.65) * (.95 + focusMix * .10);
                sctx.stroke(buildOrganicLoop(pts, 1.12, 1.7 + i * 1.13, bj() * 1.1));
                sctx.restore();
            }

            // Crisp wax-core passes (subtle broken drag on one pass for authentic crayon feel).
            for (let i = 0; i < 3; i++) {
                sctx.save();
                sctx.translate(bj() * .95, bj() * .95);
                sctx.strokeStyle = coreColor;
                sctx.globalAlpha = (.32 + brand() * .16) * (.90 + focusMix * .20);
                sctx.lineWidth = 1.1 + brand() * .8;
                if (i === 2) sctx.setLineDash([22, 6, 38, 5, 16, 4]);
                sctx.stroke(buildOrganicLoop(pts, .76, 3.1 + i * 1.7, bj() * .6));
                sctx.restore();
            }

            // Modulate wax pigment shade and punch dry-paper tooth holes into only the strokes.
            if (shadePattern) {
                sctx.globalCompositeOperation = "source-atop";
                sctx.globalAlpha = 1;
                sctx.fillStyle = shadePattern;
                sctx.fillRect(0, 0, cw, ch);
            }
            if (toothPattern) {
                sctx.globalCompositeOperation = "destination-out";
                sctx.globalAlpha = 1;
                sctx.fillStyle = toothPattern;
                sctx.fillRect(0, 0, cw, ch);
            }
            sctx.globalCompositeOperation = "source-over";

            fctx.drawImage(scratch, 0, 0, cw, ch);
            releaseCanvas(scratch);
        }

        function kickFocus() {
            const target = focused ? 1 : hovered ? .35 : 0;
            if (Math.abs(target - focusMix) < .01) return;
            focusMix = target;
            paintInputFrame();
        }

        function spawn(initial: boolean) {
            const z = random()**1.35;
            const crystal = z > .58 && random() < .3;
            const x = scale > .38 && treeAlpha > .4 && random() < .28 ? treeX + (22 + random()*200)*scale : random()*width;
            return { x, y: initial ? random()*top : -4, z, crystal,
                radius: crystal ? 3.4+z*3.0 : .85+z*2.35,
                speed: 26+z*50+random()*16, phase: random()*6.28,
                rot: random()*6.28, rotSpeed: (random()-.5)*1.1 };
        }

        function catchFlake(f: ReturnType<typeof spawn>, oldY: number) {
            if (!scale || treeAlpha < .35 || f.z > .94) return false;
            const x = (f.x-treeX)/scale;
            if (x < 20 || x > 226) return false;
            for (const strip of strips) {
                const p = strip.points;
                if (strip.slip || x < p[0].x || x > p[32].x) continue;
                // Different depths in the snowfall let flakes reach lower ribbons.
                if ((f.z > .71 && p[16].y < 240) || (f.z > .54 && p[16].y < 152)) continue;
                let k = 1;
                while (k < 32 && p[k].x < x) k++;
                const a = p[k-1], b = p[k], u = (x-a.x)/(b.x-a.x);
                const surface = treeY + scale*((a.y-a.depth)*(1-u)+(b.y-b.depth)*u) - f.radius*.6;
                if (surface < treeClipTop || surface > top) continue;
                if (oldY > surface || f.y < surface) continue;
                const gain = (.84+.68*Math.min(f.radius, 3.2))*(scale < .4 ? 2 : 1)*(p[16].y < 40 ? .5 : 1);
                let sum = 0, capacity = 0;
                p.forEach((point, i) => {
                    const added = gain*point.shape*(.24+.76*Math.exp(-(i-k)*(i-k)/68));
                    point.depth = Math.min(point.depth+added, strip.limit*1.12*point.shape);
                    sum += point.depth;
                    capacity += point.shape*strip.limit;
                });
                if (sum >= capacity && !ready.includes(strip)) ready.push(strip);
                return true;
            }
            return false;
        }

        function detach(strip: Strip) {
            strip.points.forEach((p, i) => {
                const size = Math.min(5, p.depth*.52)*scale;
                if (size > .4 && i%2 === 0) {
                    for (let j = 0; j < 3; j++) {
                        particles.push({
                            x: treeX+scale*(p.x+strip.direction*7), y: treeY+scale*(p.y-p.depth*.36+4),
                            vx: strip.direction*28+(i-16)*.5+(random()-.5)*(j ? 90 : 11),
                            vy: j ? random()*65-53 : random()*22, radius: j ? size*(.12+random()*.35) : size,
                            age: 0, life: 0
                        });
                    }
                }
                p.depth *= .1;
            });
            strip.slip = 0;
        }

        function drawTreeSnow(dt: number) {
            if (time >= nextSlide && ready.length) {
                ready.shift()!.slip = .001;
                nextSlide = time + 1.2 + random()*.8;
            }
            const shadowFill = dark ? "#7f9bb5" : "#b8ccd9";
            const shadowStroke = dark ? "rgba(140,176,208,0.48)" : "rgba(122,150,174,0.58)";
            const topFill = dark ? "#f2f8ff" : "#ffffff";
            ctx.save();
            ctx.translate(treeX, treeY);
            ctx.scale(scale, scale);
            for (const strip of strips) {
                if (strip.slip) {
                    strip.slip += dt/.32;
                    if (strip.slip >= 1) {
                        detach(strip);
                        continue;
                    }
                }
                const offset = strip.slip**2;
                ctx.save();
                ctx.translate(strip.direction*7*offset, 5*offset);
                for (const shadow of [true,false]) {
                    ctx.beginPath();
                    for (const p of strip.points) ctx.lineTo(p.x,p.y-p.depth);
                    for (let i = 32; i >= 0; i--) {
                        const p = strip.points[i];
                        const edge = shadow ? Math.min(p.depth*.6,2.1+.7*Math.sin(i*.5)) : -p.depth*.15;
                        ctx.lineTo(p.x,p.y+edge);
                    }
                    ctx.closePath();
                    if (shadow) {
                        ctx.strokeStyle = shadowStroke;
                        ctx.stroke();
                    }
                    ctx.fillStyle = shadow ? shadowFill : topFill;
                    ctx.fill();
                }
                ctx.restore();
            }
            ctx.restore();
        }

        function settle(x: number, radius: number) {
            if (time-sentAt < .85) return;
            const k = index(x);
            for (let j = -4; j <= 4; j++) {
                const i = k+j;
                if (i < 0 || i >= height.length) continue;
                const cap = 12+2.2*Math.sin(i*.081)+1.7*Math.cos(i*.23)+.84*Math.sin(i*.59);
                height[i] = Math.min(cap, height[i]+Math.exp(-j*j/7)*(.42+.62*Math.min(radius, 3)));
            }
        }
        const index = (x: number) => clamp(Math.round(160*(x-left)/(right-left)),160);
        const at = (i: number) => left + (right-left)*i/160;
        const depth = (i: number) => height[i]*Math.min(1,i/5,(160-i)/5);
        function drawPile() {
            const elapsed = time-sentAt;
            if (elapsed < .85) {
                for (let i = 160; i >= 0; i--) {
                    if ((1-i/160)*.46 > elapsed || !height[i]) continue;
                    const h = depth(i);
                    for (let j = 0; j < h*.33; j++) {
                        particles.push({ x: at(i), y: top-random()*h, vx: -22-random()*98, vy: -38-random()*130,
                            radius: .85+random()*2.2, age: 0, life: .43+random()*.5 });
                    }
                    height[i] = 0;
                }
            }
            const shadowCol = dark ? "#7690a8" : "#aec3d4";
            const strokeCol = dark ? "rgba(130,168,200,0.4)" : "rgba(132,160,184,0.42)";
            const snowCol = dark ? "#edf5fc" : "#ffffff";
            for (const shadow of [true,false]) {
                ctx.beginPath();
                for (let i = 0; i <= 160; i++) ctx.lineTo(at(i),top-depth(i));
                for (let i = 160; i >= 0; i--) {
                    ctx.lineTo(at(i),top+(shadow ? Math.min(depth(i),1.8+.6*Math.sin(i*.4)) : -depth(i)*.24));
                }
                ctx.closePath();
                if (shadow) {
                    ctx.strokeStyle = strokeCol;
                    ctx.lineWidth = .75;
                    ctx.stroke();
                }
                ctx.fillStyle = shadow ? shadowCol : snowCol;
                ctx.fill();
            }
        }
        function dust(x:number, y:number, r:number) {
            const sp = dark ? sprites.darkDot : sprites.lightDot;
            ctx.drawImage(sp,x-r*1.7,y-r*1.7,r*3.4,r*3.4);
        }
        function animate(dt: number) {
            time += dt;
            for (const f of flakes) {
                const oldY = f.y;
                const phase = f.phase + time*(.67+f.z*.32);
                f.x += dt*(12*Math.cos(time*.62)+Math.sin(phase)*14);
                f.y += dt*(f.speed+6*Math.sin(phase*2));
                f.rot += dt*f.rotSpeed;
                const hit = f.x >= left && f.x <= right && f.y >= top-depth(index(f.x))-f.radius*.55;
                if (catchFlake(f,oldY)) Object.assign(f,spawn(false));
                else if (hit || f.y > top+2 || f.x < -12 || f.x > width+12) {
                    if (hit) settle(f.x,f.radius);
                    Object.assign(f,spawn(false));
                } else if (f.crystal) {
                    ctx.save();
                    ctx.globalAlpha = dark ? .54+.38*f.z : .58+.34*f.z;
                    ctx.translate(f.x, f.y);
                    ctx.rotate(f.rot);
                    const s = f.radius*2.2;
                    ctx.drawImage(dark ? sprites.darkCrystal : sprites.lightCrystal, -s/2, -s/2, s, s);
                    ctx.restore();
                } else {
                    ctx.globalAlpha = dark ? .44+.46*f.z : .50+.38*f.z;
                    dust(f.x,f.y,f.radius);
                }
            }
            ctx.globalAlpha = 1;
            if (scale && treeAlpha > .01) {
                ctx.save();
                ctx.beginPath();
                ctx.rect(0, treeClipTop, width, Math.max(0, top - treeClipTop + 1));
                ctx.clip();
                ctx.globalAlpha = treeAlpha;
                drawTreeSnow(dt);
                ctx.restore();
            }
            drawPile();
            for (let i = particles.length-1; i >= 0; i--) {
                const p = particles[i];
                p.age += dt;
                p.x += p.vx*dt;
                p.y += p.vy*dt;
                p.vy += (p.life ? 230 : 440)*dt;
                const overInput = p.x >= left && p.x <= right;
                if ((p.life && p.age >= p.life) || p.y >= top-(overInput ? depth(index(p.x)) : 0)) {
                    if (!p.life && overInput) settle(p.x,p.radius*.45);
                    particles.splice(i,1);
                    continue;
                }
                ctx.globalAlpha = p.life ? (1-p.age/p.life)*.92 : .9;
                dust(p.x,p.y,p.radius);
            }
            ctx.globalAlpha = 1;
        }

        const scroll = main.querySelector<HTMLElement>('[data-aipp-slot="chat-conversation-scroll"]');
        let hint: HTMLElement | null = null;
        const root = document.documentElement;
        const motion = matchMedia("(prefers-reduced-motion: reduce)");

        function updateTreeMetrics() {
            if (!width || top <= 0) {
                scale = 0;
                treeAlpha = 0;
                return;
            }
            if (scroll) {
                lastScrollTop = scroll.scrollTop;
                lastScrollHeight = scroll.scrollHeight;
            }
            const empty = main.dataset.chatEmpty === "true";
            treeClipTop = 0;
            if (hint) {
                // Only draw into the free space above the keyboard hints.
                const content = hint.firstElementChild;
                const reserved = content ? content.getBoundingClientRect().top - hint.getBoundingClientRect().top : 0;
                treeY = hint.getBoundingClientRect().top-origin;
                scale = Math.max(0, Math.min((reserved-6)/370, width/300, (top-treeY-12)/370));
                treeX = (width-241*scale)/2;
                treeAlpha = scale > 0 ? 1 : 0;
            } else if (empty) {
                const resets = scroll ? scroll.querySelectorAll<HTMLElement>('[data-aipp-slot="butler-context-reset"]') : null;
                const resetDivider = resets && resets.length ? resets[resets.length - 1] : null;
                const hasResetRows = Boolean(scroll?.querySelector('[data-reset-row]'));
                const distFromBottom = scroll ? Math.max(0, scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight) : 0;
                if (resetDivider) {
                    const divRect = resetDivider.getBoundingClientRect();
                    const dividerBottom = divRect.bottom - origin;
                    const baseScale = Math.max(0, Math.min(1, (top - 92) / 370, width / 340));
                    const scrollPadTop = scroll ? parseFloat(getComputedStyle(scroll).paddingTop) || 24 : 24;
                    const restingDividerBottom = scrollPadTop + divRect.height;
                    const restingY = Math.max(restingDividerBottom + 12, (top - 370 * baseScale) / 2 + 16);
                    const offsetFromDivider = Math.max(12, restingY - restingDividerBottom);
                    scale = baseScale;
                    treeX = (width - 241 * scale) / 2;
                    treeY = dividerBottom + offsetFromDivider;
                    treeClipTop = Math.max(0, dividerBottom + 4);
                    const visibleH = top - treeY;
                    const ratioVisible = scale > 0 ? visibleH / (370 * scale) : 0;
                    treeAlpha = motion.matches ? (ratioVisible > .55 ? 1 : 0) : smoothstep(.18, .78, ratioVisible);
                    if (treeAlpha < .01 || treeY >= top - 4) treeAlpha = 0;
                } else if (hasResetRows || distFromBottom > 48) {
                    scale = 0;
                    treeAlpha = 0;
                } else {
                    scale = Math.max(0, Math.min(1,(top-92)/370,width/340));
                    treeX = (width-241*scale)/2;
                    treeY = (top-370*scale)/2+16;
                    treeAlpha = scale > 0 ? 1 : 0;
                }
            } else {
                scale = 0;
                treeAlpha = 0;
            }
        }

        function paint(now: number) {
            frame = 0;
            if (!active || !visible || document.hidden || !width) return;
            if (snow) frame = requestAnimationFrame(paint);
            if (last && now-last < 30 && snow) return;
            if (!hint && main.dataset.chatEmpty === "true" && scroll &&
                (scroll.scrollTop !== lastScrollTop || scroll.scrollHeight !== lastScrollHeight)) {
                updateTreeMetrics();
            }
            const dt = last ? Math.min(.065,(now-last)/1000) : 0;
            last = now;
            ctx.clearRect(0,0,width,top+5);
            if (scale && treeAlpha > .01) {
                ctx.save();
                ctx.beginPath();
                ctx.rect(0, treeClipTop, width, Math.max(0, top - treeClipTop + 1));
                ctx.clip();
                ctx.globalAlpha = treeAlpha;
                ctx.drawImage(drawTree(dark),treeX,treeY,241*scale,370*scale);
                ctx.restore();
            }
            if (snow) animate(dt);
        }

        function clearFrameState() {
            frameCanvas.hidden = true;
            lastFrameKey = "";
            releaseCanvas(frameCanvas);
            releaseCanvas(scratch);
            delete input.dataset.crayonFrame;
        }

        function layout() {
            cancelAnimationFrame(frame);
            frame = last = 0;
            active = root.matches(".theme-" + theme);
            dark = root.classList.contains("dark");
            canvas.hidden = !active;
            if (!active || !visible || document.hidden) {
                if (!active) clearFrameState();
                releaseCanvas(canvas);
                width = 0;
                return;
            }
            snow = (localStorage.getItem(preference) ?? (motion.matches ? "off" : "on")) === "on";
            const box = capsule.getBoundingClientRect();
            const base = input.getBoundingClientRect();
            const ratio = Math.min(1.5, window.devicePixelRatio || 1);
            const isTop = input.classList.contains("top");

            // Position & paint the hand-drawn crayon frame around the floating bottom input capsule.
            if (!isTop && box.width > 8 && box.height > 8) {
                boxW = box.width;
                boxH = box.height;
                frameRatio = ratio;
                frameCanvas.hidden = false;
                Object.assign(frameCanvas.style, {
                    left: box.left - base.left - pad + "px",
                    top: box.top - base.top - pad + "px",
                    width: boxW + pad * 2 + "px",
                    height: boxH + pad * 2 + "px",
                });
                paintInputFrame();
                input.dataset.crayonFrame = "ready";
            } else {
                clearFrameState();
            }

            const viewport = (scroll ?? main).getBoundingClientRect();
            origin = viewport.top;
            width = viewport.width;
            top = box.top-origin;
            const inset = Math.min(20,box.width/5);
            left = box.left-viewport.left+inset;
            right = box.right-viewport.left-inset;
            if (!width || top <= 0 || right <= left) {
                width = 0;
                canvas.hidden = true;
                releaseCanvas(canvas);
                return;
            }
            const w = Math.ceil(width*ratio), h = Math.ceil((top+5)*ratio);
            if (canvas.width !== w || canvas.height !== h) {
                canvas.width = w;
                canvas.height = h;
                ctx.setTransform(ratio,0,0,ratio,0,0);
            }
            const clearance = Math.ceil(viewport.bottom-box.top+20) + "px";
            if (main.style.getPropertyValue("--crayon-clearance") !== clearance) {
                main.style.setProperty("--crayon-clearance",clearance);
            }
            Object.assign(canvas.style, {
                top: origin-base.top+"px", left: viewport.left-base.left+"px",
                width: width+"px", height: top+5+"px"
            });
            const next = main.querySelector<HTMLElement>('[data-aipp-slot="chat-new-conversation-hint"]');
            if (hint !== next) {
                if (hint) sizes.unobserve(hint);
                hint = next;
                if (hint) sizes.observe(hint);
            }
            updateTreeMetrics();
            if (snow && !flakes.length) {
                flakes = Array.from({length: Math.min(250,Math.round(width*top/1900)+18)}, () => spawn(true));
            }
            paint(performance.now());
        }
        function onSend() {
            if (active && visible && snow && !document.hidden) sentAt = time;
        }
        function onFocusIn() {
            focused = true;
            kickFocus();
        }
        function onFocusOut(e: FocusEvent) {
            focused = capsule.contains(e.relatedTarget as Node | null) || capsule.matches(":focus-within");
            kickFocus();
        }
        function onMouseEnter() {
            hovered = true;
            kickFocus();
        }
        function onMouseLeave() {
            hovered = false;
            kickFocus();
        }
        const sizes = new ResizeObserver(layout);
        [main, input, capsule].forEach(element => sizes.observe(element));
        if (scroll) sizes.observe(scroll);
        const changes = new MutationObserver(layout);
        changes.observe(root,{attributes:true,attributeFilter:["class"]});
        changes.observe(main,{attributes:true,attributeFilter:["data-chat-empty"]});
        // Only direct children change when replacing the start page with the transcript.
        if (scroll) changes.observe(scroll,{childList:true});
        const visibility = new IntersectionObserver(entries => {
            visible = entries[0].isIntersecting;
            layout();
        });
        visibility.observe(main);
        function onScroll() {
            if (!active) return;
            if (hint || main.dataset.chatEmpty === "true") {
                updateTreeMetrics();
                if (!snow) paint(performance.now());
            }
        }
        function preferenceChanged(e: StorageEvent) {
            if (e.key === preference) layout();
        }
        scroll?.addEventListener("scroll",onScroll,{passive:true});
        input.addEventListener("aipp:input-sent",onSend);
        capsule.addEventListener("focusin",onFocusIn);
        capsule.addEventListener("focusout",onFocusOut);
        capsule.addEventListener("mouseenter",onMouseEnter);
        capsule.addEventListener("mouseleave",onMouseLeave);
        document.addEventListener("visibilitychange",layout);
        motion.addEventListener("change",layout);
        window.addEventListener("storage",preferenceChanged);
        window.addEventListener(preference,layout);
        layout();
        return () => {
            active = visible = false;
            cancelAnimationFrame(frame);
            clearFrameState();
            releaseCanvas(canvas);
            sizes.disconnect();
            changes.disconnect();
            visibility.disconnect();
            main.style.removeProperty("--crayon-clearance");
            scroll?.removeEventListener("scroll",onScroll);
            input.removeEventListener("aipp:input-sent",onSend);
            capsule.removeEventListener("focusin",onFocusIn);
            capsule.removeEventListener("focusout",onFocusOut);
            capsule.removeEventListener("mouseenter",onMouseEnter);
            capsule.removeEventListener("mouseleave",onMouseLeave);
            document.removeEventListener("visibilitychange",layout);
            motion.removeEventListener("change",layout);
            window.removeEventListener("storage",preferenceChanged);
            window.removeEventListener(preference,layout);
        };
    }

    const Decoration = React.memo(function Decoration() {
        const snowRef = React.useRef<HTMLCanvasElement>(null);
        const frameRef = React.useRef<HTMLCanvasElement>(null);
        React.useLayoutEffect(() => {
            const snowCanvas = snowRef.current!;
            const frameCanvas = frameRef.current!;
            const main = snowCanvas.closest<HTMLElement>('[data-theme-slot="chat-main"]');
            const input = snowCanvas.closest<HTMLElement>('[data-theme-slot="input-area"]');
            const capsule = input?.querySelector<HTMLElement>('[data-theme-slot="input-area-container"]');
            if (main && input && capsule) return scene(snowCanvas, frameCanvas, main, capsule, input);
        }, []);
        return React.createElement(
            React.Fragment,
            null,
            React.createElement("canvas", {
                ref: frameRef,
                "aria-hidden": true,
                className: "crayon-input-frame",
                style: { position: "absolute", pointerEvents: "none", zIndex: 0 },
            }),
            React.createElement("canvas", {
                ref: snowRef,
                "aria-hidden": true,
                className: "crayon-snow",
                style: { position: "absolute", pointerEvents: "none", zIndex: 2 },
            }),
        );
    });

    const SendButtonVisual = React.memo(function SendButtonVisual({ isStop, size }: { isStop: boolean; size: number }) {
        const [darkMode, setDarkMode] = React.useState(() => document.documentElement.classList.contains("dark"));
        React.useEffect(() => {
            const root = document.documentElement;
            const sync = () => setDarkMode(root.classList.contains("dark"));
            sync();
            const observer = new MutationObserver(sync);
            observer.observe(root, { attributes: true, attributeFilter: ["class"] });
            return () => observer.disconnect();
        }, []);
        const assets = getButtonAssets(darkMode);
        return React.createElement(
            "span",
            {
                className: `crayon-send-button-visual ${isStop ? "responding" : "idle"}`,
                "data-aipp-slot": isStop ? "crayon-stop-visual" : "crayon-send-visual",
                style: {
                    width: size,
                    height: size,
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "center",
                    flexShrink: 0,
                    pointerEvents: "none",
                },
            },
            React.createElement("img", {
                src: isStop ? assets.stop : assets.send,
                alt: "",
                draggable: false,
                style: {
                    width: "100%",
                    height: "100%",
                    objectFit: "contain",
                    userSelect: "none",
                },
            }),
        );
    });

    function renderSendButtonVisual(context?: Record<string, unknown>) {
        const activeTheme = context && typeof context.activeTheme === "string" ? context.activeTheme : "";
        if (activeTheme !== theme) return null;
        const hasDraft = Boolean(
            (typeof context?.inputText === "string" && context.inputText.trim()) ||
            (typeof context?.fileCount === "number" && context.fileCount > 0),
        );
        const isStop = Boolean(context?.isResponding) && !hasDraft;
        const placement = context?.placement === "top" ? "top" : "bottom";
        const isMobile = Boolean(context?.isMobile);
        const size = placement === "top" ? 40 : isMobile ? 54 : 68;
        return React.createElement(SendButtonVisual, { isStop, size });
    }

    function SnowSetting() {
        const [enabled, setEnabled] = React.useState(() =>
            (localStorage.getItem(preference) ?? (matchMedia("(prefers-reduced-motion: reduce)").matches ? "off" : "on")) === "on");
        return React.createElement("label", {className:"flex items-center gap-2 p-3"},
            React.createElement("input", {
                type: "checkbox", checked: enabled,
                onChange: () => {
                    localStorage.setItem(preference,enabled ? "off" : "on");
                    setEnabled(!enabled);
                    window.dispatchEvent(new Event(preference));
                }
            }), "聊天窗口落雪和积雪动画（关闭后保留圣诞树）");
    }

    class CrayonChristmas implements AippPlugin {
        onPluginLoad(api: SystemApi) {
            const lightBorders = getBorderAssets(false);
            const darkBorders = getBorderAssets(true);
            const lightButtons = getButtonAssets(false);
            const darkButtons = getButtonAssets(true);
            const shine = '[class~="motion-safe:animate-shine"]';
            const chatFrame = ':where([data-bubble-entry-id], [data-mcp-motion="card"], [data-merged-segment] > .border-x)';
            api.registerTheme({
                id: theme, label: "蜡笔圣诞", mode: "both",
                description: "奶油画纸与冬夜黑卡纸双模式丝带圣诞树，搭配全界面手绘蜡笔边框、画笔质感输入框与发送按钮。雪落在树梢和输入框上，发送消息时轻轻吹散。",
                variables: {
                    background: "48 54% 96%", foreground: "22 28% 21%",
                    card: "48 54% 96%", "card-foreground": "22 28% 21%",
                    popover: "48 64% 98%", "popover-foreground": "22 28% 21%",
                    primary: "8 57% 39%", "primary-foreground": "48 70% 98%",
                    action: "8 57% 39%", "action-foreground": "48 70% 98%",
                    secondary: "30 45% 90%", "secondary-foreground": "14 42% 25%",
                    muted: "40 38% 92%", "muted-foreground": "23 17% 38%",
                    accent: "44 42% 89%", "accent-foreground": "133 24% 24%",
                    border: "31 33% 77%", input: "28 32% 72%", ring: "8 51% 44%",
                    icon: "8 57% 39%", "icon-selected": "8 64% 30%",
                    sidebar: "hsl(43 46% 93%)", "sidebar-foreground": "hsl(22 28% 21%)",
                    "sidebar-primary": "hsl(8 57% 39%)", "sidebar-primary-foreground": "hsl(48 70% 98%)",
                    "sidebar-accent": "hsl(36 43% 87%)", "sidebar-accent-foreground": "hsl(14 45% 26%)",
                    "sidebar-border": "hsl(31 33% 77%)", "sidebar-ring": "hsl(8 51% 44%)",
                },
                extraCss: `
:scope.dark {
  --background: 215 22% 11%;
  --foreground: 34 30% 90%;
  --card: 215 22% 11%;
  --card-foreground: 34 30% 90%;
  --popover: 215 21% 14%;
  --popover-foreground: 34 30% 90%;
  --primary: 11 68% 55%;
  --primary-foreground: 38 60% 97%;
  --action: 11 68% 55%;
  --action-foreground: 38 60% 97%;
  --secondary: 215 18% 19%;
  --secondary-foreground: 34 36% 88%;
  --muted: 215 18% 17%;
  --muted-foreground: 215 16% 64%;
  --accent: 138 22% 20%;
  --accent-foreground: 135 40% 78%;
  --border: 215 17% 26%;
  --input: 215 17% 28%;
  --ring: 11 65% 56%;
  --icon: 11 68% 58%;
  --icon-selected: 11 76% 68%;
  --sidebar: hsl(216 24% 9%);
  --sidebar-foreground: hsl(34 30% 90%);
  --sidebar-primary: hsl(11 68% 55%);
  --sidebar-primary-foreground: hsl(38 60% 97%);
  --sidebar-accent: hsl(215 19% 16%);
  --sidebar-accent-foreground: hsl(20 68% 82%);
  --sidebar-border: hsl(215 17% 23%);
  --sidebar-ring: hsl(11 65% 56%);
}
:scope .border-t:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]),
:scope .border-r:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]),
:scope .border-b:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]),
:scope .border-l:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]),
:scope .border-x:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]),
:scope .border-y:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]),
:scope .divide-y > :not(.border):not([data-slot="card"]):not(.rounded-full),
:scope .divide-x > :not(.border):not([data-slot="card"]):not(.rounded-full) {
  border-image-source: url("${lightBorders.divider}");
  border-image-slice: 14;
  border-image-width: 5.5;
  border-image-outset: 2;
  border-image-repeat: repeat;
}
:scope.dark .border-t:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]),
:scope.dark .border-r:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]),
:scope.dark .border-b:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]),
:scope.dark .border-l:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]),
:scope.dark .border-x:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]),
:scope.dark .border-y:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]),
:scope.dark .divide-y > :not(.border):not([data-slot="card"]):not(.rounded-full),
:scope.dark .divide-x > :not(.border):not([data-slot="card"]):not(.rounded-full) {
  border-image-source: url("${darkBorders.divider}");
}
:scope .rounded-lg.border:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]):not([data-slot="switch"]):not([data-slot="checkbox"]):not([data-slot="tabs-trigger"]):not(th):not(td),
:scope .rounded-xl.border:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]):not([data-slot="switch"]):not([data-slot="checkbox"]):not([data-slot="tabs-trigger"]):not(th):not(td),
:scope .rounded-2xl.border:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]):not([data-slot="switch"]):not([data-slot="checkbox"]):not([data-slot="tabs-trigger"]):not(th):not(td),
:scope [class*="rounded-["].border:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]):not([data-slot="switch"]):not([data-slot="checkbox"]):not([data-slot="tabs-trigger"]):not(th):not(td),
:scope [data-aipp-slot="chat-new-conversation-controls"],
:scope [data-slot="card"]:not(.border-0):not(.border-none):not(.border-dashed),
:scope [data-slot="dialog-content"]:not(.border-0):not(.border-none),
:scope [data-slot="alert-dialog-content"]:not(.border-0):not(.border-none),
:scope [data-slot="popover-content"]:not(.border-0):not(.border-none),
:scope [data-slot="select-content"]:not(.border-0):not(.border-none),
:scope [data-slot="dropdown-menu-content"]:not(.border-0):not(.border-none) {
  border-color: transparent;
  border-image-source: url("${lightBorders.boxLg}");
  border-image-slice: 28;
  border-image-width: 14px;
  border-image-outset: 2px;
  border-image-repeat: repeat;
}
:scope.dark .rounded-lg.border:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]):not([data-slot="switch"]):not([data-slot="checkbox"]):not([data-slot="tabs-trigger"]):not(th):not(td),
:scope.dark .rounded-xl.border:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]):not([data-slot="switch"]):not([data-slot="checkbox"]):not([data-slot="tabs-trigger"]):not(th):not(td),
:scope.dark .rounded-2xl.border:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]):not([data-slot="switch"]):not([data-slot="checkbox"]):not([data-slot="tabs-trigger"]):not(th):not(td),
:scope.dark [class*="rounded-["].border:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]):not([data-slot="switch"]):not([data-slot="checkbox"]):not([data-slot="tabs-trigger"]):not(th):not(td),
:scope.dark [data-aipp-slot="chat-new-conversation-controls"],
:scope.dark [data-slot="card"]:not(.border-0):not(.border-none):not(.border-dashed),
:scope.dark [data-slot="dialog-content"]:not(.border-0):not(.border-none),
:scope.dark [data-slot="alert-dialog-content"]:not(.border-0):not(.border-none),
:scope.dark [data-slot="popover-content"]:not(.border-0):not(.border-none),
:scope.dark [data-slot="select-content"]:not(.border-0):not(.border-none),
:scope.dark [data-slot="dropdown-menu-content"]:not(.border-0):not(.border-none) {
  border-image-source: url("${darkBorders.boxLg}");
}
:scope .rounded-md.border:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]):not([data-slot="switch"]):not([data-slot="checkbox"]):not([data-slot="tabs-trigger"]):not([data-slot="select-content"]):not([data-slot="popover-content"]):not([data-slot="dropdown-menu-content"]):not(th):not(td),
:scope .rounded.border:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]):not([data-slot="switch"]):not([data-slot="checkbox"]):not([data-slot="tabs-trigger"]):not(th):not(td),
:scope [data-slot="input"]:not(.border-0):not(.border-none),
:scope [data-slot="textarea"]:not(.border-0):not(.border-none):not([data-theme-slot="input-area-textarea"]),
:scope [data-slot="select-trigger"]:not(.border-0):not(.border-none),
:scope [data-slot="button"].border:not(.border-0):not(.border-none):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]) {
  border-color: transparent;
  border-image-source: url("${lightBorders.boxSm}");
  border-image-slice: 22;
  border-image-width: 11px;
  border-image-outset: 1.5px;
  border-image-repeat: repeat;
}
:scope.dark .rounded-md.border:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]):not([data-slot="switch"]):not([data-slot="checkbox"]):not([data-slot="tabs-trigger"]):not([data-slot="select-content"]):not([data-slot="popover-content"]):not([data-slot="dropdown-menu-content"]):not(th):not(td),
:scope.dark .rounded.border:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]):not([data-slot="switch"]):not([data-slot="checkbox"]):not([data-slot="tabs-trigger"]):not(th):not(td),
:scope.dark [data-slot="input"]:not(.border-0):not(.border-none),
:scope.dark [data-slot="textarea"]:not(.border-0):not(.border-none):not([data-theme-slot="input-area-textarea"]),
:scope.dark [data-slot="select-trigger"]:not(.border-0):not(.border-none),
:scope.dark [data-slot="button"].border:not(.border-0):not(.border-none):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]) {
  border-image-source: url("${darkBorders.boxSm}");
}
/* 把蜡笔线单独画在伪元素上，保留原边框占位。只有流光退出才渐显，重新高亮立即隐藏。 */
:scope ${chatFrame} {
  border-image-width: 0 !important;
  border-color: transparent !important;
}
:scope ${chatFrame}::after {
  content: "";
  position: absolute;
  inset: -1px;
  pointer-events: none;
  border: inherit;
  border-image: inherit;
  border-image-width: 14px;
  transition: opacity 360ms ease-out;
}
:scope [data-mcp-motion="card"]::after {
  inset: 0;
  border-image-width: 11px;
}
:scope [data-merged-segment] > .border-x::after {
  border-image-width: 5.5;
}
:scope ${chatFrame}:has(> ${shine})::after {
  opacity: 0;
  transition: none;
}
@media (prefers-reduced-motion: reduce) {
  :scope ${chatFrame}::after { transition: none; }
}
/* 插件与应用详情原本使用下划线，恢复与市场页相同的分段布局和留白。 */
:scope [data-slot="tabs-list"]:has(> [data-slot="tabs-trigger"].border-b-2) {
  height: 2.25rem;
  gap: 0;
  padding: 3px;
  margin-bottom: 1rem;
  border-radius: var(--radius);
  background-color: hsl(var(--muted));
}
:scope [data-slot="tabs-trigger"].border-b-2 {
  flex: 1;
  height: calc(100% - 1px);
  padding-inline: 1rem;
  margin-bottom: 0;
  border-radius: calc(var(--radius) - 2px);
}
:scope [data-slot="tabs-trigger"],
:scope [data-contact-directory] button[aria-pressed] {
  border: 1px solid transparent;
  border-image: none;
  color: hsl(var(--muted-foreground));
  transition: background-color 0.16s ease, color 0.16s ease;
}
:scope [data-slot="tabs-trigger"]:hover:not([data-state="active"]),
:scope [data-contact-directory] button[aria-pressed="false"]:hover {
  color: hsl(var(--foreground));
  background-color: rgba(162, 55, 32, 0.06);
}
:scope.dark [data-slot="tabs-trigger"]:hover:not([data-state="active"]),
:scope.dark [data-contact-directory] button[aria-pressed="false"]:hover {
  background-color: rgba(219, 91, 62, 0.1);
}
:scope [data-slot="tabs-trigger"][data-state="active"],
:scope [data-contact-directory] button[aria-pressed="true"] {
  background-color: #f6e1d6 !important;
  color: #8c2a15 !important;
  font-weight: 600;
  border-color: transparent !important;
  border-image-source: url("${lightBorders.boxSmFocus}");
  border-image-slice: 22;
  border-image-width: 11px;
  border-image-outset: 1.5px;
  border-image-repeat: repeat;
  box-shadow: 0 1px 3px rgba(162, 55, 32, 0.12);
}
:scope.dark [data-slot="tabs-trigger"][data-state="active"],
:scope.dark [data-contact-directory] button[aria-pressed="true"] {
  background-color: rgba(219, 91, 62, 0.24) !important;
  color: #fff2e8 !important;
  border-image-source: url("${darkBorders.boxSmFocus}");
  box-shadow: 0 1px 4px rgba(0, 0, 0, 0.28);
}
:scope [data-slot="input"]:focus-visible:not(.border-0):not(.border-none),
:scope [data-slot="textarea"]:focus-visible:not(.border-0):not(.border-none):not([data-theme-slot="input-area-textarea"]),
:scope [data-slot="select-trigger"]:focus-visible:not(.border-0):not(.border-none),
:scope [data-slot="select-trigger"][data-state="open"]:not(.border-0):not(.border-none),
:scope [data-aipp-slot="chat-new-conversation-controls"]:focus-within,
:scope [data-slot="button"].border:hover:not(:disabled):not(.border-0):not(.border-none):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]),
:scope .rounded-md.border:focus-within:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-slot="tabs-trigger"]) {
  border-image-source: url("${lightBorders.boxSmFocus}");
  box-shadow: 0 0 0 2px rgba(162, 55, 32, 0.12);
}
:scope.dark [data-slot="input"]:focus-visible:not(.border-0):not(.border-none),
:scope.dark [data-slot="textarea"]:focus-visible:not(.border-0):not(.border-none):not([data-theme-slot="input-area-textarea"]),
:scope.dark [data-slot="select-trigger"]:focus-visible:not(.border-0):not(.border-none),
:scope.dark [data-slot="select-trigger"][data-state="open"]:not(.border-0):not(.border-none),
:scope.dark [data-aipp-slot="chat-new-conversation-controls"]:focus-within,
:scope.dark [data-slot="button"].border:hover:not(:disabled):not(.border-0):not(.border-none):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-add-button"]):not([data-aipp-slot="chat-input-send-button"]),
:scope.dark .rounded-md.border:focus-within:not(.border-0):not(.border-none):not(.border-dashed):not(.border-transparent):not(.rounded-full):not([data-theme-slot="input-area-container"]):not([data-slot="tabs-trigger"]) {
  border-image-source: url("${darkBorders.boxSmFocus}");
  box-shadow: 0 0 0 2px rgba(219, 91, 62, 0.2);
}
:scope [data-slot="progress"],
:scope [role="progressbar"],
:scope .h-1\\.5.bg-muted.rounded-full.overflow-hidden:has(> .h-full.bg-primary) {
  background-color: transparent !important;
  background-image: url("${lightBorders.progressTrack}");
  background-size: 120px 100%;
  background-repeat: repeat-x;
  min-height: 9px;
}
:scope.dark [data-slot="progress"],
:scope.dark [role="progressbar"],
:scope.dark .h-1\\.5.bg-muted.rounded-full.overflow-hidden:has(> .h-full.bg-primary) {
  background-image: url("${darkBorders.progressTrack}");
}
:scope [data-slot="progress-indicator"],
:scope [role="progressbar"] > div:first-child,
:scope .h-1\\.5.bg-muted.rounded-full.overflow-hidden > .h-full.bg-primary {
  background-color: transparent !important;
  background-image: url("${lightBorders.progressFill}");
  background-size: 120px 100%;
  background-repeat: repeat-x;
}
:scope.dark [data-slot="progress-indicator"],
:scope.dark [role="progressbar"] > div:first-child,
:scope.dark .h-1\\.5.bg-muted.rounded-full.overflow-hidden > .h-full.bg-primary {
  background-image: url("${darkBorders.progressFill}");
}
:scope [data-slot="progress"][data-tone="danger"] [data-slot="progress-indicator"],
:scope [role="progressbar"].text-red-600 > div:first-child {
  background-image: url("${lightBorders.progressDanger}");
}
:scope.dark [data-slot="progress"][data-tone="danger"] [data-slot="progress-indicator"],
:scope.dark [role="progressbar"].dark\\:text-red-400 > div:first-child {
  background-image: url("${darkBorders.progressDanger}");
}
:scope [data-aipp-window="config"] [data-aipp-slot="config-content"] {
  background-image: radial-gradient(#8255320e .55px,transparent .8px), radial-gradient(#81542b0a .5px,transparent .8px);
  background-size: 13px 17px, 19px 11px;
  background-position: 0 0, 6px 3px;
}
:scope.dark [data-aipp-window="config"] [data-aipp-slot="config-content"] {
  background-image: radial-gradient(rgba(220,232,248,0.045) .55px,transparent .85px), radial-gradient(rgba(240,189,66,0.03) .5px,transparent .85px);
}
:scope [data-theme-slot="chat-main"]:has(.crayon-snow) {
  background-color: #faf8ee;
  background-image: radial-gradient(#82553214 .55px,transparent .8px), radial-gradient(#81542b10 .5px,transparent .8px);
  background-size: 13px 17px, 19px 11px;
  background-position: 0 0, 6px 3px;
}
:scope.dark [data-theme-slot="chat-main"]:has(.crayon-snow) {
  background-color: #161b22;
  background-image: radial-gradient(rgba(220,232,248,0.06) .55px,transparent .85px), radial-gradient(rgba(240,189,66,0.04) .5px,transparent .85px);
  background-size: 13px 17px, 19px 11px;
  background-position: 0 0, 6px 3px;
}
:scope [data-theme-slot="chat-main"]:has(.crayon-snow) [data-aipp-slot="chat-conversation-scroll"]:has([data-aipp-slot="chat-new-conversation"]) {
  padding-bottom: var(--crayon-clearance, 140px);
}
:scope [data-theme-slot="chat-main"]:has(.crayon-snow) [data-aipp-slot="chat-new-conversation"] {
  min-height: 0;
  flex: 1 0 100%;
}
:scope [data-theme-slot="chat-main"]:has(.crayon-snow) [data-aipp-slot="chat-new-conversation-hint"] {
  display: flex;
  flex: 0 1 415px;
  flex-direction: column;
  justify-content: flex-end;
  min-height: min-content;
}
:scope [data-theme-slot="input-area-container"] {
  background-color: #fffef9;
  border-color: #c79a7d;
  opacity: 1;
}
:scope.dark [data-theme-slot="input-area-container"] {
  background-color: #1f252e;
  border-color: #8e5b48;
  opacity: 1;
}
:scope .bottom [data-theme-slot="input-area-container"] {
  box-shadow: 0 2px 6px rgba(130, 82, 48, 0.08), inset 0 0 0 1px rgba(207, 168, 136, 0.35);
}
:scope.dark .bottom [data-theme-slot="input-area-container"] {
  box-shadow: 0 3px 10px rgba(6, 10, 16, 0.32), inset 0 0 0 1px rgba(184, 121, 96, 0.25);
}
:scope [data-theme-slot="input-area-container"]:focus-within {
  border-color: #a23720;
}
:scope.dark [data-theme-slot="input-area-container"]:focus-within {
  border-color: #db5b3e;
}
:scope .bottom [data-theme-slot="input-area-container"]:focus-within {
  box-shadow: 0 3px 10px rgba(162, 55, 32, 0.12), inset 0 0 0 1px rgba(162, 55, 32, 0.28);
}
:scope.dark .bottom [data-theme-slot="input-area-container"]:focus-within {
  box-shadow: 0 4px 12px rgba(219, 91, 62, 0.18), inset 0 0 0 1px rgba(219, 91, 62, 0.34);
}
:scope .top [data-theme-slot="input-area-container"] {
  background-color: transparent;
}
:scope .top [data-theme-slot="input-area-textarea"] {
  border-bottom: 1px solid transparent;
  border-image-source: url("${lightBorders.divider}");
  border-image-slice: 14;
  border-image-width: 0 0 5.5 0;
  border-image-outset: 0 0 2 0;
  border-image-repeat: repeat;
}
:scope.dark .top [data-theme-slot="input-area-textarea"] {
  border-image-source: url("${darkBorders.divider}");
}
:scope .top [data-theme-slot="input-area-textarea"]:focus {
  border-image-source: url("${lightBorders.dividerFocus}");
}
:scope.dark .top [data-theme-slot="input-area-textarea"]:focus {
  border-image-source: url("${darkBorders.dividerFocus}");
}
:scope [data-aipp-slot="ask-footer-bar"] button {
  color: hsl(var(--icon));
}
:scope [data-aipp-slot="ask-footer-bar"] button:hover:not(:disabled) {
  color: hsl(var(--icon-selected));
}
:scope [data-slot="button"].border:not(.bg-primary):not(.bg-destructive) svg {
  color: hsl(var(--icon));
}
:scope [data-theme-slot="input-area"][data-crayon-frame="ready"] [data-theme-slot="input-area-container"],
:scope [data-theme-slot="input-area"][data-crayon-frame="ready"] [data-theme-slot="input-area-container"]:focus-within,
:scope.dark [data-theme-slot="input-area"][data-crayon-frame="ready"] [data-theme-slot="input-area-container"],
:scope.dark [data-theme-slot="input-area"][data-crayon-frame="ready"] [data-theme-slot="input-area-container"]:focus-within {
  background-color: transparent;
  border-color: transparent;
  box-shadow: none;
  z-index: 1;
}
:scope [data-theme-slot="input-area-textarea"] {
  background-color: transparent;
}
:scope [data-theme-slot="input-area-add-button"] {
  border-color: transparent !important;
  border-image: none !important;
  background-color: transparent !important;
  background-image: url("${lightButtons.addIdle}");
  background-size: 100% 100%;
  background-repeat: no-repeat;
  z-index: 3;
  transition: transform 0.16s ease, filter 0.16s ease, color 0.16s ease;
}
:scope.dark [data-theme-slot="input-area-add-button"] {
  background-image: url("${darkButtons.addIdle}");
}
:scope [data-theme-slot="input-area-add-button"]:hover:not(:disabled) {
  background-image: url("${lightButtons.addHover}");
  color: hsl(var(--icon-selected));
  transform: scale(1.07) rotate(-4deg);
}
:scope.dark [data-theme-slot="input-area-add-button"]:hover:not(:disabled) {
  background-image: url("${darkButtons.addHover}");
}
:scope [data-theme-slot="input-area-add-button"]:hover:not(:disabled) svg {
  color: hsl(var(--icon-selected));
}
:scope [data-theme-slot="input-area-add-button"]:active:not(:disabled) {
  transform: scale(0.95);
}
:scope [data-aipp-slot="chat-input-send-button"][data-custom-visual="true"] {
  background: transparent !important;
  border: 0 !important;
  border-radius: 0 !important;
  box-shadow: none !important;
  overflow: visible;
  z-index: 3;
}
:scope .crayon-send-button-visual {
  transition: transform 0.18s cubic-bezier(0.22, 1, 0.36, 1), filter 0.18s ease;
}
:scope [data-aipp-slot="chat-input-send-button"][data-custom-visual="true"]:hover:not(:disabled) .crayon-send-button-visual {
  animation: none;
  transform: scale(1.07) rotate(-3deg);
  filter: drop-shadow(0 4px 8px rgba(130, 41, 23, 0.22));
}
:scope.dark [data-aipp-slot="chat-input-send-button"][data-custom-visual="true"]:hover:not(:disabled) .crayon-send-button-visual {
  filter: drop-shadow(0 4px 10px rgba(219, 91, 62, 0.34));
}
:scope [data-aipp-slot="chat-input-send-button"][data-custom-visual="true"]:active:not(:disabled) .crayon-send-button-visual {
  animation: none;
  transform: scale(0.94) rotate(1.5deg);
}
:scope .crayon-send-button-visual.responding {
  animation: crayon-stop-breathe 2.2s ease-in-out infinite;
}
@keyframes crayon-stop-breathe {
  0%, 100% { transform: scale(1) rotate(0deg); }
  50% { transform: scale(1.04) rotate(-2deg); }
}
@media (prefers-reduced-motion: reduce) {
  :scope .crayon-send-button-visual,
  :scope .crayon-send-button-visual.responding,
  :scope [data-theme-slot="input-area-add-button"] {
    transition: none;
    animation: none;
  }
}
:scope .user-message { color: #653224; background-color: #f2e7db; }
:scope.dark .user-message { color: #f6e7dc; background-color: #302220; }
`
            });
        }
        renderSlot(id: string, context?: Record<string, unknown>) {
            if (id === "crayon-snow") return React.createElement(Decoration);
            if (id === "crayon-send-button") return renderSendButtonVisual(context);
            return null;
        }
        renderView(id: string) {
            return id === "crayon-settings" ? React.createElement(SnowSetting) : null;
        }
    }
    (window as any)["crayon-christmas-theme-plugin"] = CrayonChristmas;
})();
