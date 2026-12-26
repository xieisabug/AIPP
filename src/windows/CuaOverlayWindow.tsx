import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useCua, type Annotation } from "@/components/butler/cua/useCua";
import { ShineBorder } from "@/components/magicui/shine-border";
import "./cua.css";

function Caption({text, x, y}: {text: string; x: number; y: number}) {
    const box = useRef<HTMLSpanElement>(null);
    const [visible, setVisible] = useState(text);
    useLayoutEffect(() => {
        if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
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
            node.style.maxWidth = Math.max(1, Math.min(360, width - 16)) + "px";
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
    for (let i = 1; i <= taken.length; i++) {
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

export function Ink({data}: {data: Annotation}) {
    if (data.phase !== "active" || !data.origin || !data.scale) return null;
    if (!data.primary && data.shapes.length === 0) return null;
    const {origin: [left, top], scale, primary} = data;
    const version = [data.sessionId, data.scopeEpoch, data.turnRev].join("/");
    const x = primary ? (primary.x - left) / scale : 0;
    const y = primary ? (primary.y - top) / scale : 0;

    return <>
        {data.shapes.length > 0 && <svg className="cua-shapes" width="100%" height="100%">
            {data.shapes.map(({targetId, kind, rect}, index) => {
                const l = (rect[0] - left) / scale;
                const t = (rect[1] - top) / scale;
                const w = rect[2] / scale;
                const h = rect[3] / scale;
                const cx = l + w / 2;
                const cy = t + h / 2;
                return <g key={`${version}-${targetId}-${kind}-${rect.join(",")}`}>
                    {[true, false].map(halo => {
                        const line = {
                            className: halo ? "cua-halo" : "",
                            pathLength: 1,
                            style: {animationDelay: index * 105 + "ms"},
                        };
                        return kind === "ellipse"
                            ? <ellipse key={String(halo)} {...line} cx={cx} cy={cy} rx={w / 2 + 6} ry={h / 2 + 6}
                                transform={`rotate(-5 ${cx} ${cy})`} />
                            : <rect key={String(halo)} {...line} x={l - 4} y={t - 4} width={w + 8} height={h + 8} rx="9" />;
                    })}
                </g>;
            })}
        </svg>}
        {primary && <div className="cua-pointer" style={{transform: `translate(${x}px, ${y}px)`}}>
            {data.actionPulse && <span key={`${data.seq}-${x}-${y}`} className="cua-ripple" />}
            <svg viewBox="0 0 46 51">
                <defs><linearGradient id="glow" x1=".05" y1="0" x2=".78" y2="1">
                    <stop stopColor="#62eeff"/><stop offset=".39" stopColor="#148aff"/><stop offset=".85" stopColor="#174bff"/>
                </linearGradient></defs>
                <path d="M5 5 Q4 2 7.8 4 L40 24 Q44 27 39 28 L27.5 29 35 41 Q36 43 34 44 L28 47 Q26 48 25 46 L18.2 33.3 10 42 Q7 45 7 40 Z"
                    fill="url(#glow)" stroke="white" strokeWidth="3.4" strokeLinejoin="round"/>
            </svg>
            {data.caption && <Caption key={`${version}-${data.caption}`} x={x} y={y} text={data.caption} />}
        </div>}
        {data.shapes.some(item => item.caption) && <Labels data={data} />}
    </>;
}

function Surface({state, first}: {state: Annotation; first: boolean}) {
    const notice = state.notice?.trim() || "";
    const progress = state.progress?.trim() || "";
    const message = state.message?.trim() || "";
    const transcript = state.voice && state.taskRunning ? state.transcript?.trim() || "" : "";
    const primaryLine = notice || progress || (transcript ? `听到「${transcript}」` : "");
    const secondaryLine = message && message !== primaryLine ? message : "";
    return <>
        {state && <Ink data={state} />}
        {state?.sourceName && state.phase === "active" && <>
            <div className={`cua-frame-glow${state.taskRunning ? " is-running" : ""}`}>
                <ShineBorder
                    borderWidth={state.taskRunning ? 6 : 5}
                    duration={state.taskRunning ? 4 : 7}
                    shineColor={["#38bdf8", "#a07cfe", "#fe8fb5", "#ffbe7b"]}
                />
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
        const shapes = state.shapes.filter(({rect}) => contains(rect[0], rect[1]));
        return <div key={index} className="cua-region" style={{
            left: (x - origin[0]) / scale, top: (y - origin[1]) / scale, width: w / scale, height: h / scale,
        }}>
            <Surface first={index === 0} state={{...state, origin: [x, y], primary, shapes}} />
        </div>;
    });
}

export default function CuaOverlayWindow() {
    const {state, error} = useCua<Annotation>("cua:annotation");
    useEffect(() => {
        if (error) console.error("标注窗口初始化失败", error);
    }, [error]);
    return <div className="cua-surface cua-ink" aria-hidden="true">
        {state && <Screens state={state} />}
    </div>;
}
