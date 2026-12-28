import { Checkbox } from "@/components/ui/checkbox";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { TriangleAlert } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { ComposerPermissionPill, type PermissionPillChoice } from "./ComposerPermissionPill";

export type ChatReviewMode = "off" | "auto_model" | "always";
type ReviewState = { mode: ChatReviewMode; persistent: boolean; butler: boolean };
const choices: PermissionPillChoice[] = [
    { value: "off", label: "人工审核", description: "需要审核的操作都由你确认" },
    { value: "auto_model", label: "模型自动审核", description: "审核未通过时再询问你" },
    { value: "always", label: "一直允许", risk: true, description: "跳过 AIPP 工具审核，直接执行" },
];

function useLocalReview(assistantId: number, conversationId: number) {
    const key = assistantId + "/" + conversationId;
    const [snapshot, setSnapshot] = useState<(ReviewState & { key: string })>();
    const [busy, setBusy] = useState(false);
    const sequence = useRef(0);
    const reload = async () => {
        const seq = ++sequence.current;
        const data = await invoke<ReviewState>("chat_review_state", { assistantId, conversationId });
        if (sequence.current === seq && data?.mode) setSnapshot({ ...data, key });
    };
    useEffect(() => {
        if (assistantId <= 0) return;
        let active = true;
        const refresh = () => {
            if (active) void reload().catch(() => {
                if (active) setSnapshot(undefined);
            });
        };
        const listeners = ["chat-review-changed", "assistant_list_changed"].map(event =>
            listen<number>(event, message => {
                if (event === "assistant_list_changed" || message.payload === assistantId) refresh();
            }).catch(() => undefined));
        refresh();
        return () => {
            active = false;
            sequence.current++;
            for (const listener of listeners) void listener.then(stop => stop?.());
        };
    }, [assistantId, conversationId]);

    async function write(mode: ChatReviewMode, persistent: boolean) {
        setBusy(true);
        const previous = sequence.current;
        try {
            await invoke("set_chat_review_mode", { assistantId, conversationId, mode, persistent });
            if (previous === sequence.current) await reload();
            return true;
        } catch (error) {
            toast.error("未能切换审核方式", { description: String(error) });
            return false;
        } finally {
            setBusy(false);
        }
    }
    return { key, state: snapshot?.key === key ? snapshot : undefined, busy, write };
}

function DangerConfirmation({ settings = false, butler = false, busy, cancel, confirm }: {
    settings?: boolean;
    butler?: boolean;
    busy: boolean;
    cancel: () => void;
    confirm: (persistent: boolean) => void;
}) {
    const [persist, setPersist] = useState(settings);
    return <Dialog open onOpenChange={open => { if (!open && !busy) cancel(); }}>
        <DialogContent className="sm:max-w-md">
            <DialogHeader>
                <DialogTitle className="flex items-center gap-2"><TriangleAlert className="size-5 text-destructive" />开启「一直允许」？</DialogTitle>
                <DialogDescription>
                    助手可以直接运行命令、删除文件或向外发送数据。AIPP 将跳过工具审核。保险箱和权限变更仍需单独批准。
                </DialogDescription>
            </DialogHeader>
            {!settings && !butler && <label className="flex items-center gap-2 text-sm">
                <Checkbox checked={persist} disabled={busy} onCheckedChange={next => setPersist(next === true)} />
                同时设为此助手在本机的默认方式
            </label>}
            <p className="text-xs text-muted-foreground">
                {persist ? "此助手沿用默认设置的普通聊天都会开启，重启后仍有效。可在助手设置中关闭。" : "只对本会话生效，退出应用后失效。"}
                从下一次工具审核起生效，待确认的请求仍需单独处理。
            </p>
            <DialogFooter>
                <Button type="button" variant="outline" disabled={busy} onClick={cancel}>取消</Button>
                <Button type="button" variant="destructive" disabled={busy} onClick={() => confirm(persist)}>
                    {persist ? "开启并设为默认" : "为本会话开启"}
                </Button>
            </DialogFooter>
        </DialogContent>
    </Dialog>;
}

export function useChatReviewMode(assistantId: number, conversationId: number) {
    const { key, state, busy, write } = useLocalReview(assistantId, conversationId);
    const [draft, setDraft] = useState<{ key: string; mode: ChatReviewMode }>();
    const [confirming, setConfirming] = useState<string>();
    useEffect(() => { setDraft(undefined); setConfirming(undefined); }, [key]);
    const initial = conversationId === 0 && draft?.key === key ? draft.mode : undefined;
    const mode = initial ?? state?.mode;

    async function apply(next: ChatReviewMode, persistent = false) {
        if (conversationId || persistent) {
            const saved = await write(next, persistent);
            if (!saved) return;
        }
        setDraft(!conversationId && !persistent ? { key, mode: next } : undefined);
        setConfirming(undefined);
        if (state?.persistent && !state.butler && next !== "always") {
            toast.info("仅切换本会话。此助手默认仍为「一直允许」，可在助手设置中关闭。");
        } else if (conversationId) {
            toast.success("审核方式已切换，从下一次工具审核起生效");
        }
    }

    const control = state && mode ? <>
        <ComposerPermissionPill
            groups={[{ id: "chat_review", label: "审核方式", value: mode, choices }]}
            scopeLabel={mode === "always" ? (state.persistent && !state.butler ? "助手默认" : "本会话") : undefined}
            switching={busy}
            disabled={busy}
            onChange={(_, value) => {
                if (value === mode) return;
                if (value === "always") setConfirming(key);
                else if (value === "auto_model" || value === "off") void apply(value);
            }}
        />
        {confirming === key && <DangerConfirmation key={key} busy={busy} butler={state.butler}
            cancel={() => setConfirming(undefined)} confirm={persist => void apply("always", persist)} />}
    </> : undefined;
    return { control, initial };
}

// A local grant never enters assistant model_configs, exports or sync. It is revoked immediately.
export function LocalReviewDefault({ assistantId, children }: { assistantId: number; children: ReactNode }) {
    const { state, busy, write } = useLocalReview(assistantId, 0);
    const [confirming, setConfirming] = useState(false);
    if (!state) return <>{children}</>;
    return <div className="space-y-2">
        {!state.persistent && children}
        <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
            {state.persistent ? <>
                <span className="text-destructive font-medium">审核方式 · 一直允许（本机危险模式）</span>
                <Button type="button" variant="outline" size="sm" disabled={busy}
                    onClick={() => void write("off", true)}>关闭危险模式</Button>
            </> : <>
                <span className="text-muted-foreground">本机危险模式单独保存，开启后立即生效。</span>
                <Button type="button" className="text-destructive" variant="outline" size="sm"
                    disabled={busy} onClick={() => setConfirming(true)}>一直允许…</Button>
            </>}
        </div>
        {confirming && <DangerConfirmation settings busy={busy} cancel={() => setConfirming(false)}
            confirm={async () => { if (await write("always", true)) setConfirming(false); }} />}
    </div>;
}
