import { useEffect, useRef, useState, type RefObject } from "react";
import { useReducedMotion } from "motion/react";
import { actionDuration, type AvatarShape, type AvatarAction, type AvatarState } from "./avatarDefinition";

export interface AvatarActionRequest { action: AvatarAction; sequence: number }

export function useAvatarMotion(ref: RefObject<HTMLElement | null>, enabled: boolean, state: AvatarState, request?: AvatarActionRequest, equipment = "", shape?: AvatarShape) {
    const reduced = useReducedMotion();
    const [visible, setVisible] = useState(!document.hidden);
    const [focused, setFocused] = useState(() => (typeof document.hasFocus === "function" ? document.hasFocus() : true));
    const [action, setAction] = useState<AvatarAction | null>(null);
    const [sequence, setSequence] = useState(0);
    const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
    // 窗口失焦时空闲态头像直接停帧，避免后台空转撑大 Blink 托管堆；工作/提醒态仍保留低帧率演出。
    const active = enabled && !reduced && visible && (focused || state !== "idle");

    useEffect(() => {
        let inView = true;
        const update = () => setVisible(inView && !document.hidden);
        const onFocus = () => setFocused(true);
        const onBlur = () => setFocused(false);
        const observer = typeof IntersectionObserver !== "undefined" ? new IntersectionObserver(entries => {
            inView = entries[0]?.isIntersecting ?? false;
            update();
        }) : undefined;
        if (ref.current) observer?.observe(ref.current);
        document.addEventListener("visibilitychange", update);
        window.addEventListener("focus", onFocus);
        window.addEventListener("blur", onBlur);
        return () => {
            observer?.disconnect();
            document.removeEventListener("visibilitychange", update);
            window.removeEventListener("focus", onFocus);
            window.removeEventListener("blur", onBlur);
        };
    }, [ref]);

    // State changes interrupt prop performances and settle in the equipped pose.
    useEffect(() => {
        clearTimeout(timer.current);
        setAction(null);
        return () => clearTimeout(timer.current);
    }, [state, active, equipment, shape]);

    useEffect(() => {
        if (!active || !request) return;
        clearTimeout(timer.current);
        setAction(request.action);
        setSequence(previous => previous + 1);
        timer.current = setTimeout(() => setAction(null), actionDuration(request.action, shape));
        return () => clearTimeout(timer.current);
        // A completed/interrupted request must never replay when visibility returns.
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [request?.sequence, request?.action]);

    return { active, focused, action: active ? action : null, sequence };
}
