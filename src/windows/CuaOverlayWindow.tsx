import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { CuaSpectrum } from "./CuaSpectrum";
import { cuaProcessing, useCua, useCuaTheme, type Annotation } from "@/components/butler/cua/useCua";
import { ShineBorder } from "@/components/magicui/shine-border";
import { DEFAULT_SHINE_BORDER_CONFIG } from "@/utils/shineConfig";
import { CuaDrawing } from "./CuaDrawing";
import "./cua.css";

function Caption({text, x, y}: {text: string; x: number; y: number}) {
    const box = useRef<HTMLSpanElement>(null);
    const [visible, setVisible] = useState(text);
    useLayoutEffect(() => {
        if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
            setVisible(text);
            return;
        }
        // Don't rebuild increasingly long strings for several minutes on long captions.
        if (text.length * 42 > 1000) {
            setVisible(text);
            return;
        }
        const letters = Array.from(new Intl.Segmenter("zh", {granularity:"grapheme"}).segment(text), part => part.segment);
        let count = 1;
        setVisible(letters[0] ?? "");
        if (letters.length <= 1) return;
        const timer = window.setInterval(() => {
            setVisible(letters.slice(0, ++count).join(""));
            if (count >= letters.length) window.clearInterval(timer);
        }, 42);
        return () => window.clearInterval(timer);
    }, [text]);

    useLayoutEffect(() => {
        const place = () => {
            const node = box.current;
            if (!node) return;
            const surface = node.closest<HTMLElement>(".cua-region");
            const width = surface?.clientWidth || window.innerWidth;
            const height = surface?.clientHeight || window.innerHeight;
            node.style.maxWidth = Math.max(1, width - 16) + "px";
            const left = Math.max(8, Math.min(width - node.offsetWidth - 8, x - 4));
            const below = window.innerWidth < 740 ? 35 : 41;
            node.style.left = (left - x) + "px";
            const fitsBelow = y + below + node.offsetHeight <= height - 168;
            node.style.top = (fitsBelow ? below : Math.max(8 - y, -node.offsetHeight - 10)) + "px";
        };
        place();
        window.addEventListener("resize", place);
        return () => window.removeEventListener("resize", place);
    }, [text, x, y]);

    return <span ref={box} className="cua-caption">
        <span style={{visibility:"hidden"}}>{text}</span>
        <span className={visible !== text ? "cua-writing" : ""}>{visible}</span>
    </span>;
}

type Box = { x:number; y:number; width:number; height:number };

function overlaps(a:Box, b:Box) {
    return a.x < b.x + b.width + 5 && b.x < a.x + a.width + 5
        && a.y < b.y + b.height + 5 && b.y < a.y + a.height + 5;
}

function labelBox(target:Box, width:number, height:number, viewport:Box, taken:Box[]) {
    const x = target.x + (target.width - width) / 2;
    const y = target.y + (target.height - height) / 2;
    const clamp = (left:number, top:number):Box => ({
        x: Math.max(6, Math.min(left, viewport.width - width - 6)),
        y: Math.max(6, Math.min(top, viewport.height - height - 6)), width, height,
    });
    const positions = [
        clamp(x, target.y - height - 11), clamp(x, target.y + target.height + 11),
        clamp(target.x + target.width + 12, y), clamp(target.x - width - 12, y),
    ];
    for (let i = 1; i * (height + 6) < viewport.height; i++) {
        positions.push(
            clamp(x, target.y - height - 11 - i * (height + 6)),
            clamp(x, target.y + target.height + 11 + i * (height + 6)),
        );
    }
    return positions.find(pos => taken.every(other => !overlaps(pos, other))) ?? positions[0];
}

function Labels({data}: {data: Annotation}) {
    const container = useRef<HTMLDivElement>(null);
    useLayoutEffect(() => {
        function layout() {
            const node = container.current;
            if (!node || !data.origin || !data.scale) return;
            const [left, top] = data.origin;
            const scale = data.scale;
            const viewport = { x: 0, y: 0, width: node.clientWidth, height: node.clientHeight };
            const targets = data.shapes.map(({rect: [x, y, w, h]}) => ({
                x: (x - left) / scale, y: (y - top) / scale, width: w / scale, height: h / scale,
            }));
            const taken = [...targets];
            const caption = node.parentElement?.querySelector<HTMLElement>(".cua-caption");
            if (caption && data.primary) {
                taken.push({
                    x: (data.primary.x - left) / scale + caption.offsetLeft,
                    y: (data.primary.y - top) / scale + caption.offsetTop,
                    width: caption.offsetWidth, height: caption.offsetHeight,
                });
            }
            node.querySelectorAll<HTMLElement>("[data-index]").forEach(label => {
                const target = targets[Number(label.dataset.index)];
                const box = labelBox(target, label.offsetWidth, label.offsetHeight, viewport, taken);
                label.style.left = box.x + "px";
                label.style.top = box.y + "px";
                taken.push(box);
            });
        }
        layout();
        window.addEventListener("resize", layout);
        return () => window.removeEventListener("resize", layout);
    }, [data]);
    return <div ref={container} className="cua-labels">
        {data.shapes.map(({targetId, caption}, i) => caption &&
            <span key={targetId} data-index={i}>{caption}</span>)}
    </div>;
}

function MovingPointer({x, y, duration, children}: {
    x: number; y: number; duration?: number; children: React.ReactNode;
}) {
    const pointer = useRef<HTMLDivElement>(null);
    const current = useRef({x, y});
    useLayoutEffect(() => {
        const node = pointer.current!;
        const from = current.current;
        const dx = x - from.x;
        const dy = y - from.y;
        const distance = Math.hypot(dx, dy);
        const place = (t: number) => {
            const position = {x: from.x + dx * t, y: from.y + dy * t};
            current.current = position;
            node.style.transform = 'translate(' + position.x + 'px, ' + position.y + 'px)';
        };
        if (!distance || window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
            place(1);
            return;
        }
        // Retarget from the on-screen position if a new command arrives mid-flight.
        const ms = duration || Math.min(260, 115 + distance / 8);
        const start = performance.now();
        node.style.setProperty("--trail-angle", Math.atan2(-dy, -dx) + "rad");
        node.dataset.moving = "true";
        let frame = 0;
        const step = (now: number) => {
            const t = Math.min(1, Math.max(0, (now - start) / ms));
            const eased = t * t * (3 - 2 * t);
            place(eased);
            const length = Math.min(110, distance * 0.28, distance * eased);
            node.style.setProperty("--trail-length", length * (1 - t * t) + "px");
            if (t < 1) frame = requestAnimationFrame(step);
            else delete node.dataset.moving;
        };
        frame = requestAnimationFrame(step);
        return () => {
            cancelAnimationFrame(frame);
            delete node.dataset.moving;
        };
    }, [x, y, duration]);
    return <div ref={pointer} className="cua-pointer">{children}</div>;
}

export function Ink({data}: {data: Annotation}) {
    if (data.phase !== "active" || !data.origin || !data.scale) return null;
    if (!data.primary && data.shapes.length === 0) return null;
    const {origin, scale, primary} = data;
    const [left, top] = origin;
    const version = [data.sessionId, data.scopeEpoch, data.turnRev].join("/");
    const x = primary ? (primary.x - left) / scale : 0;
    const y = primary ? (primary.y - top) / scale : 0;

    return <>
        {data.shapes.length > 0 && <svg className="cua-shapes" width="100%" height="100%">
            {data.shapes.map(shape => <CuaDrawing
                key={[data.sessionId, data.scopeEpoch, shape.targetId, shape.kind, ...shape.rect].join("/")}
                shape={shape} origin={origin} scale={scale}
            />)}
        </svg>}
        {primary && <MovingPointer key={data.sessionId + "/" + data.scopeEpoch} x={x} y={y} duration={primary.travelMs}>
            {data.actionPulse && <span key={`${data.seq}-${x}-${y}`} className="cua-ripple" />}
            <svg viewBox="0 0 46 51">
                <defs><linearGradient id="glow" x1=".05" y1="0" x2=".78" y2="1">
                    <stop stopColor="hsl(var(--shine-primary))" />
                    <stop offset=".55" stopColor="hsl(var(--primary))" />
                    <stop offset="1" stopColor="hsl(var(--primary))" />
                </linearGradient></defs>
                <path d="M5 5 Q4 2 7.8 4 L40 24 Q44 27 39 28 L27.5 29 35 41 Q36 43 34 44 L28 47 Q26 48 25 46 L18.2 33.3 10 42 Q7 45 7 40 Z"
                    fill="url(#glow)" stroke="hsl(var(--primary-foreground))" strokeWidth="3.4" strokeLinejoin="round"/>
            </svg>
            {data.caption && <Caption key={`${version}-${data.caption}`} x={x} y={y} text={data.caption} />}
        </MovingPointer>}
        {data.shapes.some(item => item.caption) && <Labels data={data} />}
    </>;
}

function Surface({state, first}: {state: Annotation; first: boolean}) {
    const processing = cuaProcessing(state);
    const notice = state.notice?.trim() || "";
    const progress = state.progress?.trim() || "";
    const message = state.message?.trim() || "";
    const transcript = state.voice && state.taskRunning ? state.transcript?.trim() || "" : "";
    const primaryLine = notice || progress || (transcript ? `听到「${transcript}」` : "");
    const secondaryLine = message && message !== primaryLine ? message : "";
    return <>
        {state && <Ink data={state} />}
        {state?.sourceName && state.phase === "active" && <>
            <div className={`cua-frame-glow${processing ? " is-running" : ""}`}>
                <ShineBorder
                    borderWidth={processing ? 6 : 5}
                    duration={processing ? 4 : 7}
                    shineColor={DEFAULT_SHINE_BORDER_CONFIG.shineColor}
                />
                {state.voice && <CuaSpectrum sessionId={state.sessionId} scopeEpoch={state.scopeEpoch} />}
            </div>
            <span className="cua-sharing">
                共享中 · {state.sourceName}
                {state.taskPaused ? " · 已暂停" : ""}
            </span>
            {first && (primaryLine || secondaryLine) && <div className="cua-answer" role="status">
                {primaryLine && <strong>{primaryLine}</strong>}
                {secondaryLine && <div>{secondaryLine}</div>}
            </div>}
        </>}
    </>;
}

function Screens({state}: {state: Annotation}) {
    const {regions, origin, scale} = state;
    if (!regions?.length || !origin || !scale) {
        return <Surface state={state} first={state.first ?? true} />;
    }
    return regions.map(([x, y, w, h], index) => {
        const contains = (px: number, py: number) => px >= x && py >= y && px < x + w && py < y + h;
        const primary = state.primary && contains(state.primary.x, state.primary.y) ? state.primary : null;
        const shapes = state.shapes.filter(({rect: [l, t, width, height]}) =>
            l < x + w && t < y + h && l + width > x && t + height > y
        ).map(shape => !shape.caption || contains(shape.rect[0], shape.rect[1])
            ? shape : {...shape, caption: ""});
        return <div key={index} className="cua-region" style={{
            left: (x - origin[0]) / scale, top: (y - origin[1]) / scale, width: w / scale, height: h / scale,
        }}>
            <Surface first={index === 0} state={{...state, origin: [x, y], primary, shapes}} />
        </div>;
    });
}

type PreviewRequest = {
    id: string; sessionId: string; scopeEpoch: number; count: number;
    x: number; y: number; width: number; height: number;
};

// Serialize only our own SVG primitives. No DOM screenshot, captions, toolbar,
// or cursor. Render to physical pixels to match the native frame exactly.
async function renderPreview(request: PreviewRequest, state?: Annotation | null) {
    const {width, height, x, y} = request;
    if (!state?.origin || !state.scale || state.sessionId !== request.sessionId
        || state.scopeEpoch !== request.scopeEpoch || state.shapes.length !== request.count
        || state.origin[0] !== x || state.origin[1] !== y || width * height > 33554432) return "";
    const layers = document.querySelectorAll<SVGSVGElement>("svg.cua-shapes");
    if (layers.length !== 1) return "";
    const svg = layers[0].cloneNode(true) as SVGSVGElement;
    svg.setAttribute("width", String(width));
    svg.setAttribute("height", String(height));
    svg.setAttribute("viewBox", "0 0 " + width / state.scale + " " + height / state.scale);
    const styles = getComputedStyle(layers[0]);
    for (const name of ["--primary", "--background"]) {
        svg.style.setProperty(name, styles.getPropertyValue(name));
    }
    const image = new Image();
    image.src = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(new XMLSerializer().serializeToString(svg));
    await image.decode();
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    const ctx = canvas.getContext("2d");
    if (!ctx) return "";
    ctx.drawImage(image, 0, 0);
    return canvas.toDataURL("image/png").split(",")[1] ?? "";
}

export default function CuaOverlayWindow() {
    useCuaTheme();
    const {state, error} = useCua<Annotation>("cua:annotation");
    const latest = useRef(state);
    useLayoutEffect(() => { latest.current = state; }, [state]);
    useEffect(() => {
        const subscription = getCurrentWebviewWindow().listen<PreviewRequest>("cua:preview", async ({payload}) => {
            const png = await renderPreview(payload, latest.current).catch(() => "");
            await invoke("cua_drawing_preview", {id:payload.id, png}).catch(() => {});
        });
        return () => { void subscription.then(stop => stop()); };
    }, []);
    useEffect(() => {
        if (error) console.error("标注窗口初始化失败", error);
    }, [error]);
    return <div className="cua-surface cua-ink" aria-hidden="true">
        {state && <Screens state={state} />}
    </div>;
}
