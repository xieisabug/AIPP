import { useEffect, useMemo, useRef, useState } from "react";
import { motionValue } from "motion/react";
import { AvatarPlayer } from "./avatarPlayer";
import type { MorphKind } from "./avatarMorphs";
import { avatarRecipes, restPose, resolveRecipeState, type AvatarPose, type AvatarState, type StateRecipe } from "./avatarRecipes";

const morphKeys = ["amount", "swap", "spin", "kindTime", "outgoingTime", "scale", "dx", "dy", "sx", "sy", "opacity"] as const;
const morphRest: Record<(typeof morphKeys)[number], number> = { amount: 0, swap: 1, spin: 0, kindTime: 0, outgoingTime: 0, scale: 1, dx: 0, dy: 0, sx: 1, sy: 1, opacity: 1 };
type Values<K extends string> = { [P in K]: ReturnType<typeof motionValue<number>> };
const VALUE_EPSILON = 1e-4;
const setIfChanged = (mv: ReturnType<typeof motionValue<number>>, next: number) => {
    if (Math.abs(mv.get() - next) > VALUE_EPSILON) {
        mv.set(next);
    }
};

export function useAvatarPerformance(state: AvatarState, active: boolean, compact: boolean, seed: string, targetFps = 30) {
    const values = useMemo(() => Object.fromEntries(Object.entries(restPose).map(([key, value]) => [key, motionValue(value)])) as Values<keyof AvatarPose>, []);
    const morph = useMemo(() => Object.fromEntries(morphKeys.map(key => [key, motionValue(morphRest[key])])) as Values<(typeof morphKeys)[number]>, []);
    const time = useMemo(() => motionValue(0), []);
    const player = useRef<AvatarPlayer | null>(null);
    if (!player.current) player.current = new AvatarPlayer(state, [...seed].reduce((sum, char) => sum * 31 + char.charCodeAt(0) | 0, 7));
    const [playingState, setPlayingState] = useState(resolveRecipeState(state));
    // 装饰种类与轮换段落只在切换时变化，用 React state 驱动图元结构与偶发配饰动作；逐帧量走 motion value。
    const [kinds, setKinds] = useState<{ kind: MorphKind | null; outgoing: MorphKind | null }>({ kind: null, outgoing: null });
    const [segmentInfo, setSegmentInfo] = useState<{ segment: "morph" | "body"; bodyVisit: number }>({ segment: "morph", bodyVisit: 0 });
    useEffect(() => { player.current!.setState(state); setPlayingState(resolveRecipeState(state)); setSegmentInfo({ segment: "morph", bodyVisit: 0 }); }, [state]);
    useEffect(() => {
        if (!active) {
            for (const key of Object.keys(restPose) as (keyof AvatarPose)[]) setIfChanged(values[key], restPose[key]);
            for (const key of morphKeys) setIfChanged(morph[key], morphRest[key]);
            setKinds({ kind: null, outgoing: null });
            setSegmentInfo({ segment: "morph", bodyVisit: 0 });
            return;
        }
        const minFrameMs = targetFps > 0 ? 1000 / targetFps : 0;
        let frame = 0, last = -Infinity, lastState = player.current!.state;
        let lastKind: MorphKind | null = null, lastOutgoing: MorphKind | null = null;
        let lastSegment: "morph" | "body" = "morph", lastBodyVisit = 0;
        const tick = (now: number) => {
            // 限帧避免高刷屏（如 240Hz）每帧写入 CSS transform 撑大 Blink 托管堆；首帧立即采样。
            if (last > -Infinity && minFrameMs > 0 && now - last < minFrameMs - 1) {
                frame = requestAnimationFrame(tick);
                return;
            }
            const sampled = player.current!.advance(last > -Infinity ? (now - last) / 1000 : 0, compact);
            last = now;
            for (const key of Object.keys(restPose) as (keyof AvatarPose)[]) setIfChanged(values[key], sampled.pose[key]);
            const m = sampled.morph;
            setIfChanged(morph.amount, m.amount); setIfChanged(morph.swap, m.swap); setIfChanged(morph.spin, m.spin);
            setIfChanged(morph.kindTime, m.kindTime); setIfChanged(morph.outgoingTime, m.outgoingTime);
            for (const key of ["scale", "dx", "dy", "sx", "sy", "opacity"] as const) setIfChanged(morph[key], m.core[key]);
            setIfChanged(time, sampled.time);
            if (m.kind !== lastKind || m.outgoing !== lastOutgoing) {
                lastKind = m.kind; lastOutgoing = m.outgoing;
                setKinds({ kind: m.kind, outgoing: m.outgoing });
            }
            if (sampled.segment !== lastSegment || sampled.bodyVisit !== lastBodyVisit) {
                lastSegment = sampled.segment; lastBodyVisit = sampled.bodyVisit;
                setSegmentInfo({ segment: sampled.segment, bodyVisit: sampled.bodyVisit });
            }
            if (sampled.state !== lastState) { lastState = sampled.state; setPlayingState(sampled.state); }
            frame = requestAnimationFrame(tick);
        };
        frame = requestAnimationFrame(tick);
        return () => cancelAnimationFrame(frame);
    }, [active, compact, targetFps, values, morph, time]);
    const recipe: StateRecipe = avatarRecipes[playingState];
    return { values, morph, time, ...kinds, ...segmentInfo, overlay: recipe.effect === "confetti" ? "confetti" as const : null, playingState };
}
