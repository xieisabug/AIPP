import {
    createContext,
    Suspense,
    useCallback,
    useContext,
    useEffect,
    useLayoutEffect,
    useRef,
    useState,
    type ReactNode,
} from "react";

/** 首屏一直没就绪时，最多盖住这么久就强制淡出，防止异常情况下挡住界面。 */
export const MAX_CURTAIN_HOLD_MS = 2500;
/** 加载画面淡出时长（转圈与文案同时缩小）。 */
export const CURTAIN_FADE_MS = 220;
/** 就绪后等主线程空闲的上限：避免入场和挂载后的首批副作用（读数据、测量布局）抢同一帧。 */
export const IDLE_WAIT_MS = 150;

/**
 * 入场编排：加载画面缩小淡出的同时，整窗从略小、略低、透明的状态放大落位，输入框再晚一拍跟上。
 * 动的只有三个合成层（加载画面、#root、可见的输入框），都只改 opacity / transform。
 */
export const ENTRANCE = {
    curtain: { scale: 0.85 },
    window: { delay: 40, duration: 600, scale: 0.94, offsetY: 32 },
    composer: { delay: 160, duration: 600, offsetY: 20 },
} as const;
const EXPO_OUT = "cubic-bezier(0.16, 1, 0.3, 1)";
const CURTAIN_EASING = "cubic-bezier(0.4, 0, 0.2, 1)";
/** index.html 里的 `#loading`；带上这个属性后，React 渲染出内容也不会立刻把它隐藏。 */
const HELD_ATTRIBUTE = "data-aipp-held";

type Hold = () => () => void;
const noopRelease = () => {};
const HoldContext = createContext<Hold>(() => noopRelease);
const HoldingContext = createContext(false);

export function prefersReducedMotion(): boolean {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") return false;
    return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

function bootLoader(): HTMLElement | null {
    return typeof document === "undefined" ? null : document.getElementById("loading");
}

function afterIdle(callback: () => void) {
    if (typeof window.requestIdleCallback === "function") window.requestIdleCallback(callback, { timeout: IDLE_WAIT_MS });
    else window.setTimeout(callback, 0);
}

function canAnimate(element: Element | null | undefined): element is HTMLElement {
    return !!element && typeof (element as HTMLElement).animate === "function";
}

/**
 * 整窗与输入框的入场。不设 fill: forwards，播完样式自动撤掉，不残留 transform；
 * 用 backwards 让带延迟的元素在启动那一帧就处于起始状态，不会先闪一下完整画面。
 */
function playEntrance() {
    const root = document.getElementById("root");
    if (canAnimate(root)) {
        const { delay, duration, scale, offsetY } = ENTRANCE.window;
        root.animate([
            { opacity: 0, transform: `translateY(${offsetY}px) scale(${scale})` },
            { opacity: 1, transform: "none" },
        ], { delay, duration, easing: EXPO_OUT, fill: "backwards" });
    }
    const { delay, duration, offsetY } = ENTRANCE.composer;
    document.querySelectorAll('[data-aipp-slot="chat-input-area"]').forEach(composer => {
        // 管家窗口里可能还挂着被 hidden 的会话，只动看得见的那个
        if (!canAnimate(composer) || composer.getClientRects().length === 0) return;
        composer.animate([
            { opacity: 0, transform: `translateY(${offsetY}px)` },
            { opacity: 1, transform: "none" },
        ], { delay, duration, easing: EXPO_OUT, fill: "backwards" });
    });
}

/**
 * 冷启动加载交接：直接沿用 index.html 的 `#loading`（转圈不重启、不闪），
 * 等首屏所有登记的 hold 都释放、内容画过一帧且主线程空闲后，播放一次入场（见 ENTRANCE）。
 *
 * 全程不触发 React 重渲染：动画由 Web Animations 直接驱动合成层，播完自动撤掉样式。
 * 每个窗口生命周期只发生一次，之后的 hold 都是空操作。
 */
export function ColdStartProvider({ enabled, children }: { enabled: boolean; children: ReactNode }) {
    const [holding, setHolding] = useState(() => {
        const loader = enabled ? bootLoader() : null;
        // 在首次提交前就标记，避免 #root 一有内容就被 index.html 的规则瞬间隐藏
        loader?.setAttribute(HELD_ATTRIBUTE, "");
        return !!loader;
    });
    // 只用 ref 记账：hold 的引用永远不变，登记/释放都不会让订阅它的窗口重渲染
    const state = useRef({ count: 0, registered: false, started: !holding });

    const finish = useCallback(() => {
        bootLoader()?.remove();
        setHolding(false);
    }, []);

    const start = useCallback(() => {
        const current = state.current;
        if (current.started) return;
        current.started = true;
        const loader = bootLoader();
        // 预创建的隐藏窗口没人看得见，不必播放；减弱动态效果时也直接撤掉
        if (!canAnimate(loader) || prefersReducedMotion() || document.visibilityState === "hidden") {
            finish();
            return;
        }
        loader.style.pointerEvents = "none";
        const fade = loader.animate([{ opacity: 1 }, { opacity: 0 }], {
            duration: CURTAIN_FADE_MS,
            easing: CURTAIN_EASING,
            fill: "forwards",
        });
        const content = loader.querySelector(".aipp-loading-content");
        if (canAnimate(content)) {
            content.animate([{ transform: "scale(1)" }, { transform: `scale(${ENTRANCE.curtain.scale})` }], {
                duration: CURTAIN_FADE_MS,
                easing: CURTAIN_EASING,
                fill: "forwards",
            });
        }
        // 同一任务里启动，加载画面开始消失的那一帧，底下的界面已经处于起始状态
        playEntrance();
        let finished = false;
        const done = () => {
            if (finished) return;
            finished = true;
            finish();
        };
        fade.onfinish = done;
        // 后台窗口可能不跑动画帧：兜底按时卸载
        window.setTimeout(done, CURTAIN_FADE_MS + 120);
    }, [finish]);

    const scheduleStart = useCallback(() => {
        const current = state.current;
        if (current.started || current.count > 0 || !current.registered) return;
        // 两帧：让刚就绪的内容先在加载画面下面完整画出来；再等空闲：避开挂载后紧跟的副作用
        requestAnimationFrame(() => requestAnimationFrame(() => afterIdle(() => {
            if (state.current.count === 0) start();
        })));
    }, [start]);

    const hold = useCallback<Hold>(() => {
        const current = state.current;
        if (current.started) return noopRelease;
        current.registered = true;
        current.count += 1;
        let released = false;
        return () => {
            if (released) return;
            released = true;
            current.count -= 1;
            scheduleStart();
        };
    }, [scheduleStart]);

    useEffect(() => {
        if (!holding) return;
        const timer = window.setTimeout(start, MAX_CURTAIN_HOLD_MS);
        return () => window.clearTimeout(timer);
    }, [holding, start]);

    return <HoldContext.Provider value={hold}>
        <HoldingContext.Provider value={holding}>{children}</HoldingContext.Provider>
    </HoldContext.Provider>;
}

/**
 * 首屏就绪登记：`active` 为 true 时冷启动加载画面继续盖着；变为 false（或一开始就是 false）即表示这一块已就绪。
 * 目标窗口必须至少调用一次，否则加载画面会等到 MAX_CURTAIN_HOLD_MS 才淡出。
 * 加载画面开始淡出后再调用是空操作，所以切换会话等后续加载不会重新挡住界面。
 */
export function useColdStartHold(active: boolean) {
    const hold = useContext(HoldContext);
    useLayoutEffect(() => {
        const release = hold();
        if (!active) release();
        return release;
    }, [active, hold]);
}

/** 冷启动加载画面是否还盖着（用于隐藏内层重复的 LoadingScreen）。 */
export function useColdStartHolding(): boolean {
    return useContext(HoldingContext);
}

/** 冷启动加载画面还盖着时不再叠一层内层 LoadingScreen，避免两个转圈交替闪烁。 */
export function ColdStartSuspense({ fallback, children }: { fallback: ReactNode; children: ReactNode }) {
    const holding = useColdStartHolding();
    return <Suspense fallback={holding ? null : fallback}>{children}</Suspense>;
}
