import type { Annotation } from "@/components/butler/cua/useCua";

type Point = [number, number];
type Shape = Annotation["shapes"][number];

// Midpoint quadratic segments keep the stroke inside its control points' bounding box.
function strokePath(points: Point[], kind: Shape["kind"], width: number) {
    const [start, end] = points;
    if (!start || !end) return "";
    if (kind === "arrow") {
        const dx = end[0] - start[0];
        const dy = end[1] - start[1];
        const length = Math.min(Math.hypot(dx, dy), Math.max(10, width * 4));
        const angle = Math.atan2(dy, dx);
        const wing = (r: number) => [end[0] - length * Math.cos(r), end[1] - length * Math.sin(r)];
        return "M" + start + " L" + end + " M" + wing(angle - .53) + " L" + end + " L" + wing(angle + .53);
    }
    if (kind !== "path" || points.length === 2) {
        return "M" + points.join(" L") + (kind === "polygon" ? " Z" : "");
    }
    let d = "M" + start;
    for (let i = 1; i < points.length - 1; i++) {
        const [x, y] = points[i];
        const [nx, ny] = points[i + 1];
        const tip = i === points.length - 2 ? points[i + 1] : [(x + nx) / 2, (y + ny) / 2];
        d += " Q" + points[i] + " " + tip;
    }
    return d;
}

export function CuaDrawing({shape, origin, scale}: {shape: Shape; origin: Point; scale: number}) {
    const [left, top] = origin;
    const [x, y, w, h] = shape.rect;
    const l = (x - left) / scale;
    const t = (y - top) / scale;
    const width = w / scale;
    const height = h / scale;
    const paint = (value?: string | null) => value && (typeof CSS === "undefined" || !CSS.supports || CSS.supports("color", value))
        ? value : undefined;
    const color = paint(shape.color) ?? "hsl(var(--primary))";
    const lineWidth = shape.width ?? 3.2;
    if (shape.kind === "text") {
        return <text x={l} y={t} fill={color} opacity={shape.opacity} fontSize={shape.size ?? 20}
            dominantBaseline="text-before-edge" className="cua-drawing-text"
            stroke={shape.color ? "none" : "hsl(var(--background) / .78)"}>
            {shape.text?.split("\n").map((line, i) =>
                <tspan key={i} x={l} dy={i ? "1.25em" : 0}>{line}</tspan>)}
        </text>;
    }
    const points = shape.points?.map<Point>(([px, py]) => [(px - left) / scale, (py - top) / scale]) ?? [];
    const d = strokePath(points, shape.kind, lineWidth);
    // Keep legacy control highlights padded. Filled artwork needs exact adjoining edges.
    const box = shape.kind === "rect" || shape.kind === "ellipse";
    const highlight = box && !shape.fill && (shape.order == null || Boolean(shape.caption));
    const halo = highlight || (!shape.fill && !shape.color);
    const draw = (halo: boolean) => {
        const line = {
            className: halo ? "cua-stroke cua-halo" : "cua-stroke",
            stroke: halo ? "hsl(var(--background))" : color,
            strokeWidth: halo ? lineWidth + 2.8 : lineWidth,
            fill: halo ? "none" : paint(shape.fill) ?? "none",
            pathLength: 1,
        };
        if (shape.kind === "ellipse") {
            const cx = l + width / 2;
            const cy = t + height / 2;
            const pad = highlight ? 6 : 0;
            return <ellipse {...line} cx={cx} cy={cy} rx={width / 2 + pad} ry={height / 2 + pad}
                transform={highlight ? "rotate(-5 " + cx + " " + cy + ")" : undefined} />;
        }
        if (shape.kind === "rect") {
            const pad = highlight ? 4 : 0;
            return <rect {...line} x={l - pad} y={t - pad} width={width + 2 * pad} height={height + 2 * pad} rx={highlight ? 9 : 0} />;
        }
        return <path {...line} d={d} />;
    };
    return <g opacity={shape.opacity}>{halo && draw(true)}{draw(false)}</g>;
}
