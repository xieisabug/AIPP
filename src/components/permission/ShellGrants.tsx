import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";
import { useEffect, useId, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Bookmark } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useIsMobilePlatform } from "@/hooks/use-platform";

type Preview = {
    command: string;
    cwd: string;
    shell: string;
    timeout: number;
    background: boolean;
    butler: boolean;
    assistant: number;
    conversation: number;
    signature: string;
};

export function ShellGrantApproval({ callId, allow, disabled, children }: {
    children: (button?: React.ReactNode) => React.ReactNode;
    callId: number;
    allow: () => void;
    disabled?: boolean;
}) {
    const mobile = useIsMobilePlatform();
    const group = useId();
    const [preview, setPreview] = useState<Preview>();
    const [open, setOpen] = useState(false);
    const [persistent, setPersistent] = useState(false);
    const [busy, setBusy] = useState(false);
    const [error, setError] = useState("");
    useEffect(() => {
        if (mobile) return;
        let active = true;
        void invoke<Preview | null>("shell_grant_preview", { callId }).then(data => {
            if (active && data?.signature) setPreview(data);
        }).catch(() => {});
        return () => { active = false; };
    }, [callId, mobile]);
    if (mobile || !preview) return children();

    async function save() {
        setBusy(true);
        setError("");
        try {
            await invoke("save_shell_grant", { callId, preview, persistent });
            setOpen(false);
            allow();
        } catch (e) {
            setError(String(e));
        } finally {
            setBusy(false);
        }
    }
    if (!open) return children(<Button type="button" variant="outline" size="sm" disabled={disabled}
        className="order-first min-h-9 max-sm:min-h-11" onClick={() => setOpen(true)}>
        <Bookmark className="size-4" />记住此命令…
    </Button>);
    return <div className="order-first min-w-0 basis-full space-y-2 rounded-md border p-3 text-left text-xs">
        <div className="font-medium">仅允许这条完整命令</div>
        <pre className="whitespace-pre-wrap break-all rounded bg-muted p-2 font-mono text-foreground">{preview.command}</pre>
        <div className="break-all">{preview.shell} · {preview.background ? "后台" : "前台"} · {preview.timeout} 毫秒 · 启动目录 {preview.cwd}</div>
        <p className="text-muted-foreground">命令、Shell、启动目录或运行参数变化后重新审核。脚本内容可能变化，不会校验脚本文件。</p>
        <RadioGroup name={group} disabled={busy} value={persistent ? "assistant" : "session"}
            onValueChange={value => setPersistent(value === "assistant")} aria-label="命令授权范围">
            <label className="flex items-center gap-2"><RadioGroupItem value="session" />仅本会话，退出应用后失效</label>
            {!preview.butler && <label className="flex items-center gap-2"><RadioGroupItem value="assistant" />此助手在本机的所有普通聊天，直到撤销</label>}
        </RadioGroup>
        {error && <p role="alert" className="text-destructive">{error}</p>}
        <div className="flex flex-wrap justify-end gap-2">
            <Button type="button" size="sm" variant="outline" disabled={busy} onClick={() => {
                setOpen(false);
                setPersistent(false);
                setError("");
            }}>取消</Button>
            <Button type="button" size="sm" disabled={busy || disabled} onClick={() => void save()}>允许并记住</Button>
        </div>
    </div>;
}

type Rule = { id: number; conversation: number; uses: number; last_used?: number; command?: string };

export function ShellGrants({ assistantId }: { assistantId: number }) {
    const [rules, setRules] = useState<Rule[]>([]);
    const [error, setError] = useState("");
    const [confirm, setConfirm] = useState<number>();
    async function load(revoke?: number) {
        try {
            const data = await invoke<Rule[]>("shell_grants", { assistantId, revoke });
            setRules(data ?? []);
            setConfirm(undefined);
            setError("");
        } catch (e) {
            setError(String(e));
        }
    }
    useEffect(() => { void load(); }, [assistantId]);
    return <div className="space-y-2 border-b pb-3 text-xs">
        <strong>命令白名单</strong>
        {error && <p role="alert" className="text-destructive">{error}</p>}
        {!error && !rules.length && <p className="text-muted-foreground">在运行命令的审批卡中选择「记住此命令」即可添加。</p>}
        {rules.map(rule => <div key={rule.id} className="space-y-1 rounded-md border p-2">
            <div>{rule.conversation ? "会话 #" + rule.conversation : "此助手的所有普通聊天"} · 已放行 {rule.uses} 次</div>
            <pre className="whitespace-pre-wrap break-all rounded bg-muted p-2 font-mono text-foreground">{rule.command ?? "原命令记录已清理"}</pre>
            <div className="flex flex-wrap items-center justify-between gap-2">
                <span>{rule.last_used && "最近使用 " + new Date(rule.last_used * 1000).toLocaleString()}</span>
                <Button type="button" size="sm" variant="ghost" onClick={() => {
                    if (confirm === rule.id) void load(rule.id);
                    else setConfirm(rule.id);
                }}>{confirm === rule.id ? "确认撤销" : "撤销"}</Button>
            </div>
        </div>)}
        {!!rules.length && <p className="text-muted-foreground">撤销后按当前审核方式处理。已开启危险模式的会话仍会直接执行。</p>}
    </div>;
}
