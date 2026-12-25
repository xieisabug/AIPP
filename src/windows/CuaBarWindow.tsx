import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { Mic } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { expected, useCua, type CuaState } from "@/components/butler/cua/useCua";
import "./cua.css";

const wave = [9, 17, 24, 14, 27, 19, 11, 22, 29, 18, 10, 16, 8];

// Snap native window once per target state width (56px idle mic, 141px live voice).
function useBarWidth(target: number, onError: (error: string) => void) {
    const width = useRef(56);
    const inFlight = useRef<Promise<void>>(Promise.resolve());
    useEffect(() => {
        let disposed = false;
        if (target === width.current) return;
        const run = inFlight.current.then(async () => {
            if (disposed || target === width.current) return;
            await invoke<void>("cua_bar_width", {width: target});
            width.current = target;
        }).catch(e => {
            if (!disposed) onError(String(e));
        });
        inFlight.current = run;
        return () => { disposed = true; };
    }, [target, onError]);
}

export default function CuaBarWindow() {
    const {state, accept, error, setError, retry} = useCua();
    const pending = useRef(false);
    const disconnected = state?.phase === "disconnected";
    const live = state?.voice === true;
    const connecting = state?.phase === "connecting";
    const [level, setLevel] = useState(0);

    useEffect(() => {
        if (!live || !state?.sourceName) return;
        let closed = false;
        const listen = getCurrentWebviewWindow().listen<{sessionId: string; level: number}>("cua:level", ({payload}) => {
            if (!closed && payload.sessionId === state.sessionId) setLevel(payload.level);
        });
        return () => { closed = true; void listen.then(off => off()); };
    }, [live, state?.sessionId, state?.sourceName]);

    const width = connecting ? 236 : error ? 340 : disconnected ? 340 : live ? 141 : 56;
    useBarWidth(width, setError);

    async function send(command: "cua_set_voice" | "cua_reconnect" | "cua_end") {
        if (!state || pending.current) return;
        pending.current = true;
        try {
            const args = command === "cua_set_voice" ? {enabled: !live} : {};
            const next = await invoke<CuaState>(command, {expected: expected(state), ...args});
            accept(next);
        } catch (e) {
            setError(String(e));
        } finally {
            pending.current = false;
        }
    }

    const stopVoice = live && <button className="cua-hang" aria-label="结束语音" title="结束语音"
        onPointerDown={e => e.currentTarget.setPointerCapture?.(e.pointerId)}
        onMouseDown={e => e.preventDefault()} onClick={() => void send("cua_set_voice")} />;

    return <div className="cua-surface">
        {connecting ? <div className="cua-recover">
            <span role="status">正在连接面壁…</span>
            <button onClick={() => void send("cua_end")}>取消</button>
        </div> : error || disconnected ? <div className="cua-recover">
            <span role="alert" title={error || state?.notice}>{error || state?.notice || "连接已断开"}</span>
            <button onClick={error ? retry : () => void send("cua_reconnect")}>{error ? "重试" : "重新连接"}</button>
            {stopVoice}
        </div> : state?.phase === "active" && (
            <div className="cua-bar" role="group" aria-label="实时协助">
                {live ? <div className="cua-wave" role="status" aria-label={state.sourceName ? "语音中" : "模拟语音中"}>
                    {wave.map((height, i) => <i key={i} style={state.sourceName
                        ? {height: Math.max(3, height * level), animation: "none", transition: "height 70ms"}
                        : {height, animationDelay: -(i * 317 % 920) + "ms"}} />)}
                </div> : <button aria-label="开始语音" title={state.sourceName ? "点击开始语音" : "开始语音（模拟）"} className="cua-mic"
                    onPointerDown={e => e.currentTarget.setPointerCapture?.(e.pointerId)}
                    onMouseDown={e => e.preventDefault()} onClick={() => void send("cua_set_voice")}>
                    <Mic size={23} />
                </button>}
                {stopVoice}
            </div>
        )}
    </div>;
}
