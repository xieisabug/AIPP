import { Checkbox } from "@/components/ui/checkbox";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { AppWindow, ChevronRight, Loader2, Monitor, RefreshCw } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import IconButton from "@/components/IconButton";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { usePlatform } from "@/hooks/use-platform";
import { expected, useCua, useCuaCapabilities, type CuaState } from "./useCua";

import { SettingsLink } from "@/components/config/SettingsLink";

type Choice = {id:string; name:string; screen?:boolean};
type ModelSummary = {llm_provider_id:number;name:string;code:string};
type Discovery = {sources:Choice[];model?:ModelSummary | null;visionModel?:ModelSummary | null;modelError?:string;voiceError?:string;localSpeech?:boolean};

const ENTRY_CLICKED_KEY = "butler-cua-entry-clicked";
const POINTER_PATH = "M3 5.5 16.5 12l-5 1.2 6 6-2.6 2.6-6-6L7.5 20Z";

function shouldHighlightEntry() {
    try {
        return localStorage.getItem(ENTRY_CLICKED_KEY) !== "1";
    } catch {
        return true;
    }
}

export default function CuaEntry({conversationId}: {conversationId: number}) {
    const platform = usePlatform();
    const tauri = isTauri();
    const capabilities = useCuaCapabilities(platform, tauri);
    if (!tauri || !capabilities.available) return null;
    return <PrivateEntry conversationId={conversationId} />;
}

function PrivateEntry({conversationId}: {conversationId: number}) {
    const { state, accept, error, setError, retry } = useCua();
    const [highlightEntry, setHighlightEntry] = useState(shouldHighlightEntry);
    const [open, setOpen] = useState(false);
    const [list, setList] = useState<Discovery>();
    const model = list?.model;
    const visionModel = list?.visionModel;
    const duplexModel = model && `${model.code}%%${model.llm_provider_id}`;
    const visionModelValue = visionModel && `${visionModel.code}%%${visionModel.llm_provider_id}`;
    const modelsReady = Boolean(visionModel);
    const [switching, setSwitching] = useState(false);
    const [attempt, setAttempt] = useState(0);
    const [busy, setBusy] = useState(false);
    const [selected, setSelected] = useState<string[] | null>(null);
    const monitors = list?.sources.filter(item => item.screen) ?? [];
    const hasWindows = list?.sources.some(item => !item.screen && item.id !== "local-test");
    const pending = useRef(false);
    const cancelStart = useRef(false);
    const skipNextFetch = useRef(false);
    const idle = state?.phase === "idle";
    const choosing = idle || switching;
    const active = !!state && !idle;
    const title = active ? "返回正在进行的协助" : "实时协助";

    useEffect(() => {
        if (!open || !choosing) return;
        if (skipNextFetch.current) {
            skipNextFetch.current = false;
            return;
        }
        let current = true;
        setSelected(null);
        setList(undefined);
        setError("");
        void invoke<Discovery>("cua_list_sources").then(items => {
            if (!current) return;
            setList(items);
            if (!items.sources.length) setError("没有可共享的窗口或屏幕");
        }).catch(e => { if (current) setError(String(e)); });
        return () => { current = false; };
    }, [open, choosing, setError, attempt]);

    async function run(command: "cua_start" | "cua_change_source" | "cua_return" | "cua_end" | "cua_reconnect" | "cua_control", sourceId?: string, additionalSourceIds?: string[]) {
        if (!state || pending.current) return;
        pending.current = true;
        cancelStart.current = false;
        setBusy(true);
        setError("");
        try {
            const args = command === "cua_start" ? {} : {expected:expected(state)};
            const selection = sourceId ? {
                sourceId,
                conversationId,
                ...(additionalSourceIds?.length ? {additionalSourceIds} : {}),
                ...(sourceId === "local-test" ? {} : {
                    ...(duplexModel ? {duplexModel} : {}),
                    ...(visionModelValue ? {visionModel: visionModelValue} : {}),
                }),
            } : {};
            if (command === "cua_control") {
                const action = state.foregroundAllowed ? "revoke_foreground" : "allow_foreground";
                accept(await invoke<CuaState>(command, {...args, action}));
                return;
            }
            const next = await invoke<CuaState | null>(command, {...args,...selection});
            if (next) accept(next);
            if ((command === "cua_start" || command === "cua_change_source") && next && cancelStart.current) {
                accept(await invoke<CuaState>("cua_end", {expected: expected(next)}));
            }
            setSwitching(false);
            setOpen(false);
        } catch (reason) {
            setError(String(reason));
        } finally {
            setBusy(false);
            pending.current = false;
        }
    }

    function changeOpen(value: boolean) {
        if (!value && pending.current) cancelStart.current = true;
        if (!value) {
            setSwitching(false);
            setList(undefined);
        }
        setOpen(value);
    }

    async function quickStart() {
        if (pending.current) return;
        if (highlightEntry) {
            setHighlightEntry(false);
            try {
                localStorage.setItem(ENTRY_CLICKED_KEY, "1");
            } catch {
                // The hint must never block sharing if local storage is unavailable.
            }
        }
        if (state && !idle) {
            changeOpen(true);
            return;
        }
        pending.current = true;
        cancelStart.current = false;
        setBusy(true);
        setError("");
        try {
            const currentState = state ?? await invoke<CuaState>("cua_snapshot").catch(() => undefined);
            if (currentState) accept(currentState);
            if (currentState && currentState.phase !== "idle") {
                setOpen(true);
                return;
            }
            const items = await invoke<Discovery>("cua_list_sources");
            const allMonitors = items.sources.filter(item => item.screen);
            if (!items.visionModel || allMonitors.length === 0) {
                setList(items);
                if (!items.sources.length) setError("没有可共享的窗口或屏幕");
                skipNextFetch.current = true;
                setOpen(true);
                return;
            }
            const m = items.model;
            const v = items.visionModel;
            const [first, ...rest] = allMonitors;
            const next = await invoke<CuaState>("cua_start", {
                sourceId: first.id,
                conversationId,
                ...(rest.length ? { additionalSourceIds: rest.map(item => item.id) } : {}),
                ...(m ? { duplexModel: `${m.code}%%${m.llm_provider_id}` } : {}),
                visionModel: `${v.code}%%${v.llm_provider_id}`,
            });
            accept(next);
            if (cancelStart.current) {
                accept(await invoke<CuaState>("cua_end", { expected: expected(next) }));
            }
        } catch (reason) {
            setError(String(reason));
            skipNextFetch.current = true;
            setOpen(true);
        } finally {
            setBusy(false);
            pending.current = false;
        }
    }

    return <>
        <IconButton
            icon={
                <svg aria-hidden="true" viewBox="0 0 24 24" className="size-5" fill="none"
                    strokeWidth={active ? 0.5 : 1.35} strokeLinejoin="round">
                    <path d={POINTER_PATH} stroke="currentColor" fill={active ? "currentColor" : "none"} />
                    {highlightEntry && idle && (
                        <g data-aipp-slot="butler-cua-hint" strokeLinecap="round">
                            <path d={POINTER_PATH} pathLength="100" stroke="hsl(var(--shine-primary))" strokeDasharray="42 58" />
                            <path d={POINTER_PATH} pathLength="100" stroke="hsl(var(--shine-secondary))" strokeDasharray="22 78" />
                            <path d={POINTER_PATH} pathLength="100" stroke="hsl(var(--shine-tertiary))" strokeDasharray="8 92" />
                        </g>
                    )}
                    <path d="M17.5 1.5Q18 6 22.5 6.5Q18 7 17.5 11.5Q17 7 12.5 6.5Q17 6 17.5 1.5Z" fill="currentColor" />
                </svg>
            }
            className="ml-auto"
            ghost
            title={title}
            dataAippSlot="butler-cua"
            onClick={() => void quickStart()}
        />
        <Dialog open={open} onOpenChange={changeOpen}>
            <DialogContent className="sm:max-w-[440px] max-h-[88vh] overflow-y-auto rounded-2xl gap-3 p-5">
                <DialogTitle>{choosing ? "共享什么？" : "实时协助"}</DialogTitle>
                <DialogDescription>
                    {choosing
                        ? `仅在收到指令后向视觉服务发送悬浮条所在屏幕${hasWindows ? "或所选窗口" : ""}的画面。整屏可能包含通知。蓝色指针标示助手的目标，前台操作可能切换窗口并短暂移动鼠标。连按两次 Esc 可停止任务。`
                        : state?.sourceId === "local-test" ? "本机模拟，不录音、不上传画面。" : state?.sourceName}
                </DialogDescription>
                {state?.phase === "disconnected" && state.notice && <p role="alert" className="text-sm text-destructive">{state.notice}</p>}
                {state?.capturePauseReason && <p role="alert" className="text-sm text-destructive">{state.capturePauseReason}。画面恢复后才能继续操作。</p>}
                {error && <div role="alert" className="text-sm text-destructive break-words">{error}</div>}
                {!state && error ? <Button onClick={retry}>重试</Button>
                : !state || busy || state.phase === "connecting" || state.phase === "ending" ?
                    <div role="status" className="flex items-center gap-2 text-sm">
                        <Loader2 className="size-4 animate-spin" />正在处理…
                        {state?.phase === "connecting" && !busy && <Button variant="outline" className="ml-auto" onClick={() => void run("cua_end")}>取消连接</Button>}
                        {busy && (idle || state?.phase === "connecting") &&
                            <Button variant="outline" className="ml-auto" onClick={() => changeOpen(false)}>取消</Button>}
                    </div>
                : choosing ? <>
                    <div className="flex items-center justify-between gap-2">
                        {modelsReady ? (
                            <div className="min-w-0 text-xs text-muted-foreground space-y-0.5">
                                <div className="truncate text-sm font-medium text-foreground">语音：{model?.name ?? (list?.localSpeech ? "本机转写" : "仅文字输入")}</div>
                                {list?.voiceError && <div>{list.voiceError}</div>}
                                <div>{model && !switching ? "开始共享时自动开麦，仅转写语音，不播报回复。" : ""}点击悬浮条上的键盘可输入文字。</div>
                                <div className="truncate">视觉：{visionModel!.name}</div>
                                <div className="text-[11px] text-status-positive">
                                    仅在提问或执行任务时按需调用视觉服务，空闲不产生费用
                                </div>
                            </div>
                        ) : list && (
                            <div className="min-w-0 text-sm">
                                {list.modelError && <p>{list.modelError}</p>}
                                <SettingsLink menu="butler-config" subNav="basic#butler-duplex" openWindow>配置语音与视觉模型</SettingsLink>
                            </div>
                        )}
                        <Button size="sm" variant="ghost" onClick={() => setAttempt(n => n + 1)}>
                            <RefreshCw className="size-3.5" />{error ? "重试" : "刷新"}
                        </Button>
                    </div>
                    {!list && !error && <span role="status">正在读取共享范围…</span>}
                    {monitors.length > 1 && <div className="flex items-center justify-between text-sm">
                        <span className="text-muted-foreground">{selected ? "从首选屏开始，只共享悬浮条所在屏" : hasWindows ? "窗口或显示器" : "显示器"}</span>
                        <Button type="button" variant="ghost" size="sm" onClick={() => setSelected(selected ? null : [])}>
                            {selected ? "返回单选" : "多选显示器"}
                        </Button>
                    </div>}
                    {selected ? <>
                        <div className="grid min-w-0 gap-2 max-h-[40vh] overflow-y-auto">
                            {monitors.map(({id, name}) => {
                                const checked = selected.includes(id);
                                return <label key={id} className={`flex items-center gap-3 rounded-xl border p-3 cursor-pointer text-sm ${checked ? "border-primary bg-primary/5" : "hover:bg-muted"}`}>
                                    <Monitor className="size-5 text-primary shrink-0" />
                                    <span className="flex-1 truncate">{name}</span>
                                    {selected[0] === id && <span className="text-xs text-muted-foreground">首选</span>}
                                    <Checkbox aria-label={name} checked={checked} className="size-4"
                                        onCheckedChange={() => setSelected(checked ? selected.filter(value => value !== id) : [...selected,id])}/>
                                </label>;
                            })}
                        </div>
                        <Button disabled={!modelsReady || !selected.length} onClick={() => void run(
                            switching ? "cua_change_source" : "cua_start", selected[0], selected.slice(1)
                        )}>{!selected.length ? "请选择显示器"
                            : selected.length === 1 ? "共享选中的屏幕"
                            : `在选中的 ${selected.length} 块屏幕间切换`}</Button>
                    </> : <div className="grid min-w-0 gap-2 max-h-[45vh] overflow-y-auto">
                        {list?.sources.map(source => {
                            const demo = source.id === "local-test";
                            if (demo && (!import.meta.env.DEV || switching)) return null;
                            const Icon = source.screen ? Monitor : AppWindow;
                            return <button key={source.id} type="button" disabled={!demo && !modelsReady}
                                onClick={() => void run(switching ? "cua_change_source" : "cua_start", source.id)}
                                className="flex min-w-0 items-center gap-3 rounded-xl border p-3 text-left enabled:cursor-pointer enabled:hover:bg-muted disabled:opacity-50">
                                <Icon className="size-5 shrink-0 text-primary" />
                                <span className="min-w-0 flex-1 text-sm font-medium">
                                    <span className="block truncate" title={source.name}>{source.name}</span>
                                    <span className="mt-1 block text-xs font-normal text-muted-foreground">
                                        {demo ? "仅本机模拟，不录音、不上传" : source.screen ? "共享整个屏幕" : "仅共享此窗口，不包含独立弹窗"}
                                    </span>
                                </span>
                                <ChevronRight className="size-4 shrink-0 text-muted-foreground" />
                            </button>;
                        })}
                    </div>}
                    {switching && <Button variant="outline" onClick={() => setSwitching(false)}>取消切换</Button>}
                </> : <>
                    <div className="space-y-1 text-sm">
                        <p>{state.phase === "disconnected" ? "连接已断开" : state.sourceName ? "正在协助" : "正在协助 · 本地测试窗口"}
                            {state.conversationId !== conversationId && "（由其他私聊发起）"}</p>
                        {(state.progress || state.taskPaused || state.taskRunning || (state.stepCount ?? 0) > 0 || (state.visionCalls ?? 0) > 0 || state.foregroundAllowed) && (
                            <p className="text-xs text-muted-foreground">
                                {[
                                    state.capturePauseReason ? "" : state.progress?.trim() || (state.taskPaused ? "任务已暂停" : state.taskRunning ? "任务执行中" : ""),
                                    (state.stepCount ?? 0) > 0 ? `已执行 ${state.stepCount} 步` : "",
                                    (state.visionCalls ?? 0) > 0 ? `视觉调用 ${state.visionCalls} 次` : "",
                                    state.foregroundAllowed ? "已允许前台输入" : "",
                                ].filter(Boolean).join(" · ")}
                            </p>
                        )}
                    </div>
                    <div className="flex flex-wrap justify-end gap-2">
                        {state.phase === "active" && state.sourceName && state.sourceId !== "local-test"
                            && !state.viewOnly && state.conversationId === conversationId &&
                            <Button variant="outline" onClick={() => void run("cua_control")}>
                                {state.foregroundAllowed ? "停用前台键鼠" : "启用前台键鼠"}
                            </Button>}
                        {state.sourceName && state.conversationId === conversationId &&
                            <Button variant="outline" onClick={() => setSwitching(true)}>切换共享范围</Button>}
                        <Button variant="outline" onClick={() => void run("cua_end")}>结束共享</Button>
                        {state.phase === "disconnected"
                            ? <Button onClick={() => void run("cua_reconnect")}>重新连接</Button>
                            : <Button onClick={() => void run("cua_return")}>返回正在进行的协助</Button>}
                    </div>
                </>}
            </DialogContent>
        </Dialog>
    </>;
}
