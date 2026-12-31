import { invoke } from "@tauri-apps/api/core";
import { ShineBorder } from "@/components/magicui/shine-border";
import { DEFAULT_SHINE_BORDER_CONFIG } from "@/utils/shineConfig";
import {
    Check,
    Eraser,
    Keyboard,
    Loader2,
    Mic,
    Monitor,
    MonitorOff,
    MicOff,
    Pause,
    Play,
    SendHorizontal,
    ShieldAlert,
    Square,
    X,
} from "lucide-react";
import {
    useCallback,
    useEffect,
    useLayoutEffect,
    useRef,
    useState,
    type FormEvent,
    type KeyboardEvent,
    type MouseEvent,
    type PointerEvent,
} from "react";
import {
    cuaProcessing,
    expected,
    useCua,
    useCuaTheme,
    type CuaControlAction,
    type CuaState,
} from "@/components/butler/cua/useCua";
import "./cua.css";

export const BAR_MIN_WIDTH = 56;
const PREPARING_DELAY_MS = 500;

export function clampBarWidth(width: number): number {
    if (!Number.isFinite(width)) return BAR_MIN_WIDTH;
    return Math.max(BAR_MIN_WIDTH, Math.ceil(width));
}

function visualUnits(text: string): number {
    let units = 0;
    for (const ch of text) {
        units += ch.charCodeAt(0) > 0x7f ? 1.0 : 0.6;
    }
    return units;
}

export function formatProgress(state?: CuaState): { label: string; title: string } {
    if (!state) return { label: "", title: "" };
    const progress = state.capturePauseReason || state.progress?.trim() || "";
    const steps = state.stepCount ?? 0;
    const vision = state.visionCalls ?? 0;
    let label = "";
    if (progress) {
        label = steps > 0 && !progress.includes("步") ? `${progress} · ${steps}步` : progress;
    } else if (state.taskPaused) {
        label = steps > 0 ? `已暂停 · ${steps}步` : "已暂停";
    } else if (state.taskRunning) {
        label = steps > 0 ? `执行中 · ${steps}步` : "执行中";
    } else if (steps > 0) {
        label = `已完成 ${steps}步`;
    } else if (state.viewOnly) {
        label = "仅看屏";
    } else if (vision > 0) {
        label = `视觉 ${vision}次`;
    }

    const parts = [
        state.transcript ? "识别到的指令 · " + state.transcript : "",
        progress || (state.taskPaused ? "任务已暂停" : state.taskRunning ? "任务执行中" : ""),
        steps > 0 ? `已执行 ${steps} 步` : "",
        vision > 0 ? `视觉调用 ${vision} 次` : "",
    ].filter(Boolean);
    return { label, title: parts.join(" · ") || label };
}

export function estimateBarWidth(params: {
    phase?: CuaState["phase"];
    hasError: boolean;
    live: boolean;
    promptOpen: boolean;
    foregroundAllowed: boolean;
    foregroundNeeded: boolean;
    taskRunning?: boolean;
    taskPaused?: boolean;
    hasAnnotations?: boolean;
    multipleScreens?: boolean;
    confirmPrompt?: string | null;
    statusLabel: string;
    recoverText: string;
    hasState: boolean;
}): number {
    if (params.phase === "connecting") {
        return 236;
    }
    if (params.hasError || params.phase === "disconnected") {
        const textWidth = Math.max(88, Math.ceil(visualUnits(params.recoverText) * 13));
        const buttons = 76 + (params.hasState ? 44 : 0) + (params.live ? 44 : 0);
        return clampBarWidth(44 + textWidth + buttons);
    }
    if (params.phase !== "active") {
        return BAR_MIN_WIDTH;
    }
    const parts: number[] = [];
    parts.push(40);
    if (params.multipleScreens) parts.push(36);
    parts.push(params.promptOpen ? 300 : 36);
    if (params.hasAnnotations) parts.push(36);
    if (params.confirmPrompt) {
        const confirmW = Math.max(96, Math.ceil(visualUnits(params.confirmPrompt) * 12.5) + 22);
        parts.push(confirmW, 74, 54);
    } else if (params.taskRunning || params.taskPaused) {
        parts.push(36, 36);
    }
    if (!params.foregroundAllowed && params.foregroundNeeded) {
        parts.push(96);
    }
    parts.push(36);

    const gaps = Math.max(0, parts.length - 1) * 4;
    const total = 14 + gaps + parts.reduce((sum, item) => sum + item, 0);
    return clampBarWidth(total);
}

// Snap native window once per target state width within the monitor work area.
function useBarWidth(target: number | null, connecting: boolean, onError: (error: string) => void) {
    const width = useRef<number | null>(null);
    const inFlight = useRef<Promise<void>>(Promise.resolve());
    useEffect(() => {
        if (target === null) return;
        let disposed = false;
        const clamped = clampBarWidth(target);
        const place = () => {
            inFlight.current = inFlight.current.then(async () => {
                if (disposed || clamped === width.current) return;
                await invoke<void>("cua_bar_width", { width: clamped });
                width.current = clamped;
            }).catch(e => {
                if (!disposed) onError(String(e));
            });
        };
        // Fast connections can show the controls directly. Slow ones still need Cancel.
        const timer = connecting && width.current === null ? window.setTimeout(place, PREPARING_DELAY_MS) : undefined;
        if (timer === undefined) place();
        return () => {
            disposed = true;
            window.clearTimeout(timer);
        };
    }, [target, connecting, onError]);
}

function noFocusProps() {
    return {
        onPointerDown: (e: PointerEvent<HTMLButtonElement>) => e.currentTarget.setPointerCapture?.(e.pointerId),
        onMouseDown: (e: MouseEvent<HTMLButtonElement>) => e.preventDefault(),
    };
}

export default function CuaBarWindow() {
    useCuaTheme();
    const { state, accept, error, setError, retry } = useCua();
    const pending = useRef(false);
    const screenDrag = useRef<{x: number; y: number} | null>(null);
    const suppressClick = useRef(false);
    const inputRef = useRef<HTMLInputElement>(null);
    const contentRef = useRef<HTMLDivElement>(null);

    const [promptOpen, setPromptOpen] = useState(false);
    const [draft, setDraft] = useState("");
    const [busy, setBusy] = useState(false);
    const [measuredWidth, setMeasuredWidth] = useState<number | null>(null);

    const disconnected = state?.phase === "disconnected";
    const live = state?.voice === true;
    const connecting = state?.phase === "connecting";
    const active = state?.phase === "active";
    const processing = state && cuaProcessing(state);
    const taskPaused = state?.taskPaused === true;
    const taskRunning = state?.taskRunning === true;
    const foregroundAllowed = state?.foregroundAllowed === true;
    const foregroundNeeded = state?.foregroundNeeded === true;
    const confirmPrompt = state?.confirmPrompt?.trim() || null;
    const recoverText = error || state?.notice || "连接已断开";

    useEffect(() => {
        if (!active) {
            setPromptOpen(false);
        }
    }, [active]);

    useEffect(() => {
        if (promptOpen) {
            inputRef.current?.focus();
        }
    }, [promptOpen]);

    const fallbackWidth = estimateBarWidth({
        phase: state?.phase,
        hasError: Boolean(error),
        live,
        promptOpen,
        foregroundAllowed,
        foregroundNeeded,
        taskRunning,
        taskPaused,
        hasAnnotations: state?.hasAnnotations,
        multipleScreens: (state?.screenCount ?? 0) > 1,
        confirmPrompt,
        statusLabel: "",
        recoverText,
        hasState: Boolean(state),
    });

    const measureContent = useCallback(() => {
        const node = contentRef.current;
        if (!node) {
            setMeasuredWidth(null);
            return;
        }
        const children = Array.from(node.children) as HTMLElement[];
        if (children.length === 0) {
            setMeasuredWidth(null);
            return;
        }
        const isRecover = Boolean(error) || disconnected;
        const gap = isRecover ? 8 : 4;
        let sum = 0;
        let anyMeasured = false;
        for (const child of children) {
            const rectW = Math.ceil(child.getBoundingClientRect().width);
            const scrollW = Math.ceil(child.scrollWidth);
            let natural = Math.max(rectW, scrollW);
            if (natural > 0) anyMeasured = true;
            if (child.classList.contains("cua-prompt")) {
                natural = Math.max(300, natural);
            } else if (isRecover && child.tagName === "SPAN") {
                natural = Math.max(88, natural);
            }
            sum += natural;
        }
        if (!anyMeasured) {
            setMeasuredWidth(null);
            return;
        }
        const extra = isRecover ? 34 : 14;
        setMeasuredWidth(clampBarWidth(sum + Math.max(0, children.length - 1) * gap + extra));
    }, [error, disconnected]);

    useLayoutEffect(() => {
        measureContent();
        const node = contentRef.current;
        if (!node || typeof ResizeObserver === "undefined") return;
        const observer = new ResizeObserver(() => measureContent());
        observer.observe(node);
        return () => observer.disconnect();
    }, [
        measureContent,
        state?.phase,
        live,
        promptOpen,
        taskRunning,
        taskPaused,
        state?.hasAnnotations,
        state?.screenCount,
        confirmPrompt,
        foregroundAllowed,
        foregroundNeeded,
        recoverText,
    ]);

    const hasContent = connecting || active || disconnected || Boolean(error);
    const preparingWidth = state?.capturePauseReason
        ? clampBarWidth(112 + Math.ceil(visualUnits(state.capturePauseReason) * 13)) : fallbackWidth;
    const targetWidth = connecting ? preparingWidth : measuredWidth ?? fallbackWidth;
    useBarWidth(hasContent ? targetWidth : null, connecting, setError);

    async function runCommand(invokeFn: () => Promise<CuaState>) {
        if (!state || pending.current) return false;
        pending.current = true;
        setBusy(true);
        setError("");
        try {
            const next = await invokeFn();
            accept(next);
            return true;
        } catch (e) {
            setError(String(e));
            return false;
        } finally {
            setBusy(false);
            pending.current = false;
        }
    }

    async function send(command: "cua_set_voice" | "cua_reconnect" | "cua_end" | "cua_stop_action") {
        if (!state) return;
        const args = command === "cua_set_voice" ? { enabled: !live } : {};
        await runCommand(() => invoke<CuaState>(command, { expected: expected(state), ...args }));
    }

    async function control(action: CuaControlAction) {
        if (!state) return;
        await runCommand(() => invoke<CuaState>("cua_control", { expected: expected(state), action }));
    }

    async function submitText(e?: FormEvent) {
        e?.preventDefault();
        if (!state) return;
        const text = draft.trim();
        if (!text) return;
        const ok = await runCommand(() =>
            invoke<CuaState>("cua_submit_text", { expected: expected(state), text })
        );
        if (ok) {
            setDraft("");
            setPromptOpen(false);
        }
    }

    function handleInputKeyDown(e: KeyboardEvent<HTMLInputElement>) {
        if (e.nativeEvent.isComposing) return;
        if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            setPromptOpen(false);
        }
    }

    const stopVoice = live && (
        <button
            type="button"
            className="cua-hang"
            aria-label="结束语音"
            title="正在听取语音，点击关闭麦克风，任务继续"
            disabled={busy}
            {...noFocusProps()}
            onClick={() => void send("cua_set_voice")}
        ><MicOff size={17} /></button>
    );

    const foregroundButton = foregroundNeeded && !foregroundAllowed && (
        <button type="button" className="cua-pill cua-fg-needed" aria-label="启用前台键鼠"
            title="重新启用本次协助的前台键鼠控制" disabled={busy} {...noFocusProps()}
            onClick={() => void control("allow_foreground")}>
            <ShieldAlert size={15} />启用键鼠
        </button>
    );

    return (
        <div className="cua-surface">
            {connecting ? (
                <div className="cua-recover">
                    <div className="cua-recover-inner">
                        <span role="status" title={state?.capturePauseReason || undefined}>{state?.capturePauseReason || "正在准备共享…"}</span>
                        <button type="button" disabled={busy} onClick={() => void send("cua_end")}>取消</button>
                    </div>
                </div>
            ) : error || disconnected ? (
                <div className="cua-recover">
                    <div ref={contentRef} className="cua-recover-inner">
                        <span role="alert" title={recoverText}>{recoverText}</span>
                        <button type="button" disabled={busy} onClick={error ? retry : () => void send("cua_reconnect")}>
                            {error ? "重试" : "重新连接"}
                        </button>
                        {state && (
                            <button
                                type="button"
                                className="cua-recover-end"
                                aria-label="结束共享"
                                title="结束共享"
                                disabled={busy}
                                onClick={() => void send("cua_end")}
                            >
                                <MonitorOff size={15} />
                            </button>
                        )}
                        {stopVoice}
                    </div>
                </div>
            ) : active && (
                <div className="cua-bar" data-open={promptOpen ? "true" : "false"} role="group" aria-label="实时协助" aria-busy={processing}>
                    {processing && <ShineBorder
                        className="cua-bar-shine"
                        shineColor={DEFAULT_SHINE_BORDER_CONFIG.shineColor}
                        borderWidth={3}
                        duration={2.6}
                    />}
                    <div ref={contentRef} className="cua-bar-inner">
                        {state.voiceStarting ? (
                            <button type="button" className="cua-mic" disabled aria-label="正在开启麦克风" title="正在开启麦克风">
                                <Loader2 size={20} className="animate-spin" />
                            </button>
                        ) : !live && (
                            <button
                                type="button"
                                aria-label="开始语音"
                                title={state.voiceAvailable === false ? "请先在总管家设置中选择语音模型" : state.sourceName ? "开麦转写指令，不播报回复" : "开始语音（模拟）"}
                                className="cua-mic"
                                disabled={busy || state.voiceAvailable === false}
                                {...noFocusProps()}
                                onClick={() => void send("cua_set_voice")}
                            >
                                <Mic size={20} />
                            </button>
                        )}
                        {stopVoice}

                        {(state.screenCount ?? 0) > 1 && (
                            <button
                                type="button"
                                className="cua-tool cua-switch-screen"
                                aria-label="切换屏幕"
                                title="点击切换到下一屏，或拖到目标屏幕后松开"
                                disabled={busy || !!confirmPrompt}
                                onMouseDown={e => e.preventDefault()}
                                onPointerDown={e => {
                                    if (e.button !== 0) return;
                                    suppressClick.current = false;
                                    screenDrag.current = {x: e.clientX, y: e.clientY};
                                    e.currentTarget.setPointerCapture?.(e.pointerId);
                                }}
                                onPointerCancel={() => { screenDrag.current = null; }}
                                onPointerUp={e => {
                                    const start = screenDrag.current;
                                    screenDrag.current = null;
                                    if (!start || Math.hypot(e.clientX - start.x, e.clientY - start.y) < 5) return;
                                    suppressClick.current = true;
                                    void control("move_screen");
                                }}
                                onClick={e => {
                                    if (!suppressClick.current || e.detail === 0) void control("next_screen");
                                    suppressClick.current = false;
                                }}
                            >
                                <Monitor size={17} />
                            </button>
                        )}
                        {promptOpen ? (
                            <form className="cua-prompt" onSubmit={e => void submitText(e)}>
                                <input
                                    ref={inputRef}
                                    type="text"
                                    value={draft}
                                    aria-label="文字指令"
                                    placeholder="告诉我想做什么，回车发送"
                                    disabled={busy}
                                    onChange={e => setDraft(e.target.value)}
                                    onKeyDown={handleInputKeyDown}
                                />
                                <button
                                    type="submit"
                                    className="cua-send"
                                    aria-label="发送指令"
                                    title="发送指令"
                                    disabled={busy || !draft.trim()}
                                >
                                    <SendHorizontal size={14} />
                                </button>
                                <button
                                    type="button"
                                    className="cua-close-prompt"
                                    aria-label="收起文字输入"
                                    title="收起文字输入"
                                    {...noFocusProps()}
                                    onClick={() => setPromptOpen(false)}
                                >
                                    <X size={14} />
                                </button>
                            </form>
                        ) : (
                            <button
                                type="button"
                                className="cua-tool"
                                aria-label="展开文字输入"
                                title="输入文字指令"
                                disabled={busy}
                                onClick={() => setPromptOpen(true)}
                            >
                                <Keyboard size={17} />
                            </button>
                        )}

                        {state?.hasAnnotations && (
                            <button
                                type="button"
                                className="cua-tool"
                                aria-label="清空标注"
                                title="清空当前屏幕绘图和标注"
                                disabled={busy}
                                {...noFocusProps()}
                                onClick={() => void control("clear_annotations")}
                            >
                                <Eraser size={17} />
                            </button>
                        )}

                        {confirmPrompt ? (
                            <>
                                <span className="cua-status is-confirm" role="status" title={`敏感操作确认：${confirmPrompt}`}>
                                    确认：{confirmPrompt}
                                </span>
                                <button
                                    type="button"
                                    className="cua-pill cua-confirm-ok"
                                    aria-label="确认执行"
                                    title="允许执行该敏感操作"
                                    disabled={busy}
                                    {...noFocusProps()}
                                    onClick={() => void control("confirm_action")}
                                >
                                    <Check size={14} />执行
                                </button>
                                <button
                                    type="button"
                                    className="cua-pill cua-confirm-skip"
                                    aria-label="跳过操作"
                                    title="跳过该操作"
                                    disabled={busy}
                                    {...noFocusProps()}
                                    onClick={() => void control("skip_action")}
                                >
                                    跳过
                                </button>
                            </>
                        ) : (
                            <>
                                {taskRunning && (
                                    <button
                                        type="button"
                                        className="cua-tool"
                                        aria-label="暂停任务"
                                        title="暂停当前任务"
                                        disabled={busy}
                                        {...noFocusProps()}
                                        onClick={() => void control("pause")}
                                    >
                                        <Pause size={15} />
                                    </button>
                                )}
                                {taskPaused && (
                                    <button
                                        type="button"
                                        className="cua-tool cua-resume"
                                        aria-label="继续任务"
                                        title={state?.capturePauseReason || "继续执行当前任务"}
                                        disabled={busy || !!state?.capturePauseReason}
                                        {...noFocusProps()}
                                        onClick={() => void control("resume")}
                                    >
                                        <Play size={15} />
                                    </button>
                                )}
                                {(taskRunning || taskPaused) && (
                                    <button
                                        type="button"
                                        className="cua-tool cua-stop-task"
                                        aria-label="停止任务"
                                        title="停止当前任务（或连按两次 Esc）"
                                        disabled={busy}
                                        {...noFocusProps()}
                                        onClick={() => void send("cua_stop_action")}
                                    >
                                        <Square size={14} />
                                    </button>
                                )}
                            </>
                        )}

                        {!state?.viewOnly && foregroundButton}

                        <button
                            type="button"
                            className="cua-tool cua-end-share"
                            aria-label="结束共享"
                            title="结束共享"
                            disabled={busy}
                            {...noFocusProps()}
                            onClick={() => void send("cua_end")}
                        >
                            <MonitorOff size={16} />
                        </button>
                    </div>
                </div>
            )}
        </div>
    );
}
