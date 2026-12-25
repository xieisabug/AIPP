import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { CalendarClock, CircleHelp, Mail, Paperclip, Search, UserRound, WifiOff } from "lucide-react";
import { expected, useCua, type CuaState } from "@/components/butler/cua/useCua";
import { Button } from "@/components/ui/button";

const controls = {
    schedule: {name: "定时", icon: CalendarClock},
    recipient: {name: "收件人", icon: UserRound},
    attachment: {name: "附件", icon: Paperclip},
    search: {name: "搜索", icon: Search},
    help: {name: "帮助", icon: CircleHelp},
};
type Id = keyof typeof controls;

export default function CuaTestWindow() {
    const { state, accept, error, setError, retry } = useCua();
    const [counts, setCounts] = useState({schedule: 0, recipient: 0, attachment: 0, search: 0, help: 0});
    const root = useRef<HTMLElement>(null);
    const targets = useRef(new Map<Id, HTMLButtonElement>());
    const active = state?.phase === "active";

    useEffect(() => {
        const container = root.current;
        if (!container || !active) return;
        let frame = 0;
        let stopped = false;
        let pending = false;
        let dirty = false;
        async function measure() {
            if (pending) { dirty = true; return; }
            const layout = Object.fromEntries(Array.from(targets.current, ([id, button]) => {
                const {x, y, width, height} = button.getBoundingClientRect();
                return [id, [x, y, width, height]];
            }));
            pending = true;
            try {
                await invoke("cua_test_layout", {layout});
            } catch (e) {
                if (!stopped) setError(String(e));
            } finally {
                pending = false;
                if (!stopped && dirty) { dirty = false; schedule(); }
            }
        }
        function schedule() {
            cancelAnimationFrame(frame);
            frame = requestAnimationFrame(measure);
        }
        const observer = new ResizeObserver(schedule);
        observer.observe(container);
        targets.current.forEach(button => observer.observe(button));
        container.addEventListener("scroll", schedule);
        window.addEventListener("resize", schedule);
        schedule();
        return () => {
            stopped = true;
            cancelAnimationFrame(frame);
            observer.disconnect();
            container.removeEventListener("scroll", schedule);
            window.removeEventListener("resize", schedule);
        };
    }, [active, setError, error]);

    async function action(command: "cua_test_disconnect" | "cua_end" | "cua_stop_action") {
        if (!state) return;
        try {
            accept(await invoke<CuaState>(command, {expected: expected(state)}));
        } catch (e) {
            setError(String(e));
        }
    }

    function target(id: Id) {
        const {name, icon: Icon} = controls[id];
        return <button key={id} type="button" ref={node => {
            if (node) targets.current.set(id, node);
            else targets.current.delete(id);
        }} onClick={() => setCounts(value => ({...value, [id]: value[id] + 1}))}
            className="flex cursor-pointer items-center gap-2 rounded-lg border border-slate-200 bg-white px-3 py-2 text-sm shadow-xs hover:bg-slate-50 focus-visible:ring-2">
            <Icon size={17} />{name}
            <output className="min-w-6 rounded bg-slate-100 px-1.5 text-center text-xs tabular-nums leading-5">{counts[id]}</output>
        </button>;
    }

    return <main ref={root} className="h-screen overflow-auto bg-slate-50 text-slate-800">
        <div className="mx-auto flex max-w-[920px] flex-col gap-6 px-6 py-8 pb-28">
            <header className="flex flex-wrap items-center justify-between gap-4">
                <div>
                    <h1 className="text-lg font-semibold">实时协助 · 本地测试</h1>
                    <p className="mt-1 text-sm text-slate-500">仅模拟语音和标注，不录音、不上传画面。</p>
                </div>
                <div className="flex items-center gap-3">
                    <span className="text-sm text-slate-600" role="status">
                        {active ? state.voice ? "模拟语音中" : "已连接" : state?.phase === "disconnected" ? "连接已断开" : "正在连接…"}
                    </span>
                    <Button variant="outline" disabled={!active} onClick={() => void action("cua_test_disconnect")}><WifiOff />模拟断线</Button>
                    <Button disabled={!state} onClick={() => void action("cua_end")}>结束共享</Button>
                </div>
            </header>
            {error && <div role="alert" className="text-sm text-red-700">{error} <Button variant="outline" onClick={retry}>重试</Button></div>}
            <section className="rounded-2xl border border-slate-200 bg-white px-6 py-5 shadow-sm">
                <div className="flex items-center justify-between gap-3 border-b border-slate-100 pb-5">
                    <h2 className="flex items-center gap-2 font-medium"><Mail size={20} />测试草稿</h2>
                    {target("schedule")}
                </div>
                <div className="mt-6">{target("recipient")}</div>
                <div className="my-7 flex flex-col gap-2">
                    <h3 className="text-xl font-semibold">试着点击标注下的按钮</h3>
                    <p className="text-sm leading-6 text-slate-500">每点击一次，对应数字应增加 1。试着拖动选择这行文字。</p>
                </div>
                {target("attachment")}
            </section>
            <section className="flex flex-wrap items-center gap-4 rounded-2xl border border-slate-200 bg-white px-6 py-5 shadow-sm">
                <div className="mr-auto flex-1 basis-72">
                    <h2 className="font-medium">中途改口</h2>
                    <p className="mt-1 text-sm leading-6 text-slate-500">在悬浮条依次输入「搜索」「帮助」，检查标注是否切换。输入其他文字恢复三处标注。</p>
                </div>
                {target("search")}{target("help")}
            </section>
            <div className="flex items-center justify-end gap-3">
                <Button variant="outline" disabled={!active} onClick={() => void action("cua_stop_action")}>清除标注</Button>
                <Button variant="outline" onClick={() => setCounts({schedule: 0, recipient: 0, attachment: 0, search: 0, help: 0})}>重置计数</Button>
            </div>
        </div>
    </main>;
}
