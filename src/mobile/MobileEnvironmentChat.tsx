import { lazy, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Check, ChevronDown, Monitor, Smartphone } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Sheet, SheetContent, SheetHeader, SheetTitle, SheetTrigger } from "@/components/ui/sheet";
import {
    MOBILE_INCOMING_SHARE_EVENT,
    MOBILE_NEW_CHAT_EVENT,
    MOBILE_OPEN_CONVERSATION_EVENT,
} from "@/services/mobileNativeService";
import RemoteConversations from "./RemoteConversations";

const Chat = lazy(() => import("../windows/ChatUIWindow"));
export interface PairedHost { id: string; name: string }
const selectionKey = "aipp.mobile.environment";

function restoredHost(): PairedHost | null {
    try {
        const value = JSON.parse(localStorage.getItem(selectionKey) ?? "null") as PairedHost | null;
        return value && /^[0-9a-f]{64}$/.test(value.id) && typeof value.name === "string" ? value : null;
    } catch { return null; }
}

export default function MobileEnvironmentChat() {
    const [active, setActive] = useState(restoredHost);
    const [open, setOpen] = useState(false);
    const [hosts, setHosts] = useState<PairedHost[]>([]);
    const [name, setName] = useState(() => localStorage.getItem("aipp.phone.name") ?? "我的手机");
    const [pairing, setPairing] = useState(false);
    const [error, setError] = useState("");
    useEffect(() => {
        if (!open) return;
        let live = true;
        setError("");
        invoke<{ hosts: PairedHost[] }>("bridge_environments").then(data => { if (live) setHosts(data.hosts); })
            .catch(e => { if (live) setError(String(e)); });
        return () => { live = false; };
    }, [open]);
    function choose(host: PairedHost | null) {
        setActive(host); setOpen(false);
        if (host) localStorage.setItem(selectionKey, JSON.stringify(host)); else localStorage.removeItem(selectionKey);
    }
    useEffect(() => {
        const switchToLocal = () => {
            setActive(null);
            setOpen(false);
            localStorage.removeItem(selectionKey);
        };
        window.addEventListener(MOBILE_OPEN_CONVERSATION_EVENT, switchToLocal);
        window.addEventListener(MOBILE_NEW_CHAT_EVENT, switchToLocal);
        window.addEventListener(MOBILE_INCOMING_SHARE_EVENT, switchToLocal);
        return () => {
            window.removeEventListener(MOBILE_OPEN_CONVERSATION_EVENT, switchToLocal);
            window.removeEventListener(MOBILE_NEW_CHAT_EVENT, switchToLocal);
            window.removeEventListener(MOBILE_INCOMING_SHARE_EVENT, switchToLocal);
        };
    }, []);
    async function pair() {
        setError(""); setPairing(true);
        try {
            const host = await invoke<PairedHost | null>("bridge_pair_phone", { name: name.trim() });
            if (host) {
                localStorage.setItem("aipp.phone.name", name.trim());
                choose(host);
            }
        } catch (e) { setError(String(e)); } finally { setPairing(false); }
    }
    const switcher = <Sheet open={open} onOpenChange={next => { if (!pairing) setOpen(next); }}>
        <SheetTrigger asChild><Button variant="outline" size="sm" className="min-h-9 max-w-36 gap-1 rounded-full px-3 font-normal"
            aria-label={`切换运行环境，当前为${active?.name ?? "该手机"}`} data-aipp-slot="mobile-env-trigger">
            {active ? <Monitor className="size-3.5 shrink-0" /> : <Smartphone className="size-3.5 shrink-0" />}
            <span className="truncate">{active?.name ?? "该手机"}</span><ChevronDown className="size-3 shrink-0 text-muted-foreground" />
        </Button></SheetTrigger>
        <SheetContent side="bottom" hideCloseButton aria-describedby={undefined}
            onOpenAutoFocus={event => event.preventDefault()}
            className="max-h-[85dvh] gap-0 overflow-y-auto rounded-t-2xl border-t-0 px-4 pt-2 pb-[max(1rem,env(safe-area-inset-bottom))]"
            data-aipp-slot="mobile-env-sheet">
            <div className="mx-auto mb-3 h-1 w-10 rounded-full bg-muted-foreground/30" aria-hidden />
            <SheetHeader className="p-0 pb-3">
                <SheetTitle className="text-base">运行环境</SheetTitle>
                <p className="text-xs text-muted-foreground">选择对话在哪台设备上运行</p>
            </SheetHeader>
            <div className="overflow-hidden rounded-xl border border-border">
                {[null, ...hosts].map((host, index) => {
                    const selected = host?.id === active?.id;
                    const label = host?.name ?? "该手机";
                    return <button type="button" key={host?.id ?? "local"} disabled={pairing} aria-label={label} aria-pressed={selected}
                        className={`flex h-14 w-full items-center gap-3 px-3 text-left active:bg-muted disabled:opacity-50 ${index > 0 ? "border-t border-border" : ""}`}
                        onClick={() => choose(host)}>
                        <span className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-muted">
                            {host ? <Monitor className="size-4" /> : <Smartphone className="size-4" />}
                        </span>
                        <span className="min-w-0 flex-1">
                            <span className="block truncate text-[15px]">{label}</span>
                            <span className="block truncate text-xs text-muted-foreground">{host ? "已配对的电脑" : "在本机直接对话"}</span>
                        </span>
                        {selected && <Check className="size-4 shrink-0" />}
                    </button>;
                })}
            </div>
            <div className="mt-5 space-y-2">
                <h3 className="px-1 text-xs font-medium text-muted-foreground">配对新电脑</h3>
                <label htmlFor="phone-name" className="sr-only">配对时显示的手机名称</label>
                <Input id="phone-name" maxLength={64} value={name} disabled={pairing} placeholder="配对时显示的手机名称" onChange={e => setName(e.target.value)} />
                <p className="px-1 text-xs text-muted-foreground">电脑上会显示这个名称，确认后即可在这里切换到电脑运行。</p>
                <Button className="min-h-11 w-full" disabled={pairing || !name.trim()} onClick={() => void pair()}>
                    {pairing ? "等待扫码和电脑确认…" : "扫码配对电脑"}
                </Button>
                {error && <p role="alert" className="break-words rounded-lg bg-muted px-3 py-2 text-sm text-destructive">{error}</p>}
            </div>
        </SheetContent>
    </Sheet>;
    return active ? <RemoteConversations key={active.id} host={active} switcher={switcher} /> :
        <Chat mobileEnvironmentSwitch={switcher} />;
}
