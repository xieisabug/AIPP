import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useEffect, useId, useRef } from "react";
import type { CuaState } from "@/components/butler/cua/useCua";

type Scope = Pick<CuaState, "sessionId" | "scopeEpoch">;
type SpectrumEvent = Scope & { bands: number[] };

const BANDS = 16;
const PITCH = 30;
const PERIOD = BANDS * PITCH;
const DEPTH = 26;

// Joining adjacent band midpoints gives each tile the same height and slope at both ends.
function wavePath(levels: Float32Array) {
    const heights = Array.from(levels, level => Math.round(3 + level * 21));
    const seam = (heights[BANDS - 1] + heights[0]) / 2;
    let d = `M0 ${seam}`;
    for (let i = 0; i < BANDS; i++) {
        const end = (heights[i] + heights[(i + 1) % BANDS]) / 2;
        d += ` Q${(i + 0.5) * PITCH} ${heights[i]} ${(i + 1) * PITCH} ${end}`;
    }
    return `${d} L${PERIOD} 0 H0 Z`;
}

// One small repeating strip per orientation keeps the center transparent even at 4K.
export function CuaSpectrum({ sessionId, scopeEpoch }: Scope) {
    const id = useId();
    const svg = useRef<SVGSVGElement>(null);
    const path = useRef<SVGPathElement>(null);
    useEffect(() => {
        const node = svg.current;
        const wave = path.current;
        if (!node || !wave) return;
        let disposed = false;
        let release: number | undefined;
        const levels = new Float32Array(BANDS);
        const listener = getCurrentWebviewWindow().listen<SpectrumEvent>("cua:level", ({payload}) => {
            if (disposed || payload.sessionId !== sessionId || payload.scopeEpoch !== scopeEpoch) return;
            if (payload.bands?.length !== BANDS) return;
            // Respond quickly to the start of a syllable and let peaks recede gently.
            for (let i = 0; i < BANDS; i++) {
                const value = payload.bands[i];
                levels[i] += (value - levels[i]) * (value > levels[i] ? 0.75 : 0.28);
            }
            wave.setAttribute("d", wavePath(levels));
            node.classList.add("is-speaking");
            window.clearTimeout(release);
            release = window.setTimeout(() => {
                node.classList.remove("is-speaking");
                levels.fill(0);
            }, 120);
        });
        return () => {
            disposed = true;
            window.clearTimeout(release);
            node.classList.remove("is-speaking");
            void listener.then(off => off());
        };
    }, [sessionId, scopeEpoch]);

    return <svg ref={svg} className="cua-spectrum" aria-hidden="true">
        <defs>
            <linearGradient id={id + "-color"} gradientUnits="userSpaceOnUse" x2={PERIOD} y2={0}>
                <stop stopColor="hsl(var(--shine-primary))" />
                <stop offset=".25" stopColor="hsl(var(--shine-secondary))" />
                <stop offset=".5" stopColor="hsl(var(--shine-tertiary))" />
                <stop offset=".75" stopColor="hsl(var(--shine-secondary))" />
                <stop offset="1" stopColor="hsl(var(--shine-primary))" />
            </linearGradient>
            <path ref={path} id={id + "-wave"} fill={`url(#${id}-color)`} />
            <g id={id}>
                <use href={"#" + id + "-wave"} opacity={0.42} />
                <use href={"#" + id + "-wave"} transform="scale(1 .72)" opacity={0.86} />
            </g>
            <pattern id={id + "-x"} width={PERIOD} height={DEPTH} patternUnits="userSpaceOnUse">
                <use href={"#" + id} />
            </pattern>
            <pattern id={id + "-y"} width={DEPTH} height={PERIOD} patternUnits="userSpaceOnUse">
                <use href={"#" + id} transform="matrix(0 1 1 0 0 0)" />
            </pattern>
        </defs>
        {["edge", "mirror"].map(side => <g key={side} className={side}>
            <rect className="horizontal" width="100%" height={DEPTH} fill={`url(#${id}-x)`} />
            <rect className="vertical" width={DEPTH} height="100%" fill={`url(#${id}-y)`} />
        </g>)}
    </svg>;
}
