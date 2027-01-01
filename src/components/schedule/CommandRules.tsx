import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { GrantExpiryPicker } from "@/components/permission/GrantExpiryPicker";
import { CommandFields } from "./AutomationEditor";
import { emptyCommand, parseCommand, type CommandSpec } from "./automation";
import { useIsMobilePlatform } from "@/hooks/use-platform";

type Scope = { assistantId: number; taskId?: number; conversationId?: number };
type Catalog = {
    rules: { id: number; name: string; spec: CommandSpec; expires?: number; stale?: boolean }[];
    history: { name: string; used: number; conversation: number }[];
};
type Preview = { token: string; proof: { cwd?: string; program: { path: string; sha256?: string }; entry?: { path: string; sha256: string } } };
export function CommandRules({ scope, initial }: { scope: Scope; initial?: CommandSpec }) {
    const [data, setData] = useState<Catalog>();
    const [name, setName] = useState(initial?.program ?? "");
    const [spec, setSpec] = useState(initial ?? emptyCommand());
    const [adding, setAdding] = useState(!!initial);
    const [error, setError] = useState("");
    const [expiry, setExpiry] = useState("");
    const [preview, setPreview] = useState<Preview>();
    const [busy, setBusy] = useState(false);
    const [confirm, setConfirm] = useState<number>();
    const { assistantId, taskId, conversationId } = scope;
    async function load(revoke?: number) {
        setConfirm(undefined);
        try {
            setData(await invoke<Catalog>("operation_commands", { scope, revoke }));
        } catch (e) {
            setError(String(e));
        }
    }
    useEffect(() => {
        void load();
    }, [assistantId, taskId, conversationId]);
    async function save() {
        setBusy(true);
        setError("");
        try {
            if (expiry && !(Date.parse(expiry) > Date.now())) {
                throw new Error("请选择将来的到期时间，或清空后长期有效。");
            }
            const result = await invoke<Preview>("save_operation_command", {
                rule: { scope, name, spec, expires: expiry ? Math.floor(Date.parse(expiry) / 1000) : null },
                token: preview?.token,
            });
            if (!preview) {
                setPreview(result);
                return;
            }
            setPreview(undefined);
            setSpec(emptyCommand());
            setName("");
            setExpiry("");
            setAdding(false);
            await load();
        } catch (e) {
            setError(String(e));
            setPreview(undefined);
        } finally {
            setBusy(false);
        }
    }
    return (
        <div className="space-y-2">
            {error && (
                <p className="text-destructive" role="alert">
                    {error}
                </p>
            )}
            {adding ? (
                <div className="space-y-2 rounded-md border p-3">
                    {preview ? (
                        <div className="space-y-1 break-all text-xs">
                            <strong>
                                {name} · {taskId ? "当前任务" : conversationId ? "本会话" : "当前助手"}
                            </strong>
                            <p>
                                {preview.proof.program.path} {spec.args.map((a) => `「${a}」`).join(" ")}
                            </p>
                            <p>工作目录　{preview.proof.cwd || spec.cwd}</p>
                            {preview.proof.program.sha256 && <p>程序 SHA-256　{preview.proof.program.sha256}</p>}
                            {preview.proof.entry && <p>{preview.proof.entry.path}　SHA-256　{preview.proof.entry.sha256}</p>}
                            <p>
                                {expiry ? expiry.replace("T", " ") + " 到期" : "长期有效"}
                                。命令使用本机账户权限，文件校验不限制网络和文件访问。
                            </p>
                        </div>
                    ) : (
                        <>
                            <Input
                                value={name}
                                placeholder="操作名称"
                                aria-label="操作名称"
                                onChange={(e) => setName(e.target.value)}
                            />
                            <CommandFields value={spec} onChange={setSpec} />
                            <fieldset className="min-w-0 text-xs">
                                <legend className="mb-1">到期时间（留空长期有效）</legend>
                                <GrantExpiryPicker value={expiry} onChange={setExpiry} />
                            </fieldset>
                        </>
                    )}
                    <div className="flex gap-2">
                        <Button
                            disabled={busy}
                            size="sm"
                            variant="outline"
                            onClick={() => (preview ? setPreview(undefined) : setAdding(false))}
                        >
                            {preview ? "返回" : "取消"}
                        </Button>
                        <Button disabled={busy} size="sm" onClick={() => void save()}>
                            {preview ? "确认授权" : "核对命令"}
                        </Button>
                    </div>
                </div>
            ) : (
                <Button size="sm" variant="outline" onClick={() => setAdding(true)}>
                    新增命令授权
                </Button>
            )}
            {data?.rules.map((r) => (
                <div className="space-y-1 break-all rounded-md border p-2 text-xs" key={r.id}>
                    <strong>{r.name}</strong> ·{" "}
                    {r.stale ? "任务已更改，授权失效" : r.expires ? new Date(r.expires * 1000).toLocaleString() + " 到期" : "长期有效"}
                    <p>
                        {r.spec.program} {r.spec.args.map((a) => `「${a}」`).join(" ")}
                    </p>
                    <p>{r.spec.cwd}</p>
                    <Button
                        size="sm"
                        variant="ghost"
                        onClick={() => (confirm === r.id ? void load(r.id) : setConfirm(r.id))}
                    >
                        {confirm === r.id ? "确认撤销" : "撤销"}
                    </Button>
                </div>
            ))}
            {!!data?.history.length && (
                <details>
                    <summary>最近使用记录</summary>
                    {data.history.map((h, i) => (
                        <p key={i} className="text-xs">
                            {new Date(h.used * 1000).toLocaleString()} · {h.name} · 会话 #{h.conversation}
                        </p>
                    ))}
                </details>
            )}
        </div>
    );
}

export function RequestCommand({ conversationId, parameters }: { conversationId?: number; parameters?: string }) {
    const [scope, setScope] = useState<Scope>();
    const [error, setError] = useState("");
    const mobile = useIsMobilePlatform();
    if (!conversationId || mobile) return null;
    let args;
    try {
        args = JSON.parse(parameters ?? "");
    } catch {
        return null;
    }
    const spec = typeof args?.command === "string" ? parseCommand(args.command) : undefined;
    if (!spec || typeof args.cwd !== "string" || !args.cwd.trim()) return null;
    const name = spec.program
        .split(/[\\/]/)
        .pop()
        ?.replace(/\.exe$/i, "")
        .toLowerCase();
    if (
        !name ||
        ["rm", "rmdir", "del", "remove-item", "unlink", "cmd", "bash", "sh", "zsh"].includes(name) ||
        spec.args.some((a) => /^(-c|-e|-command|-encodedcommand|--eval|\/c)$/i.test(a))
    )
        return null;
    spec.cwd = args.cwd;
    async function choose(session: boolean) {
        try {
            const assistantId = await invoke<number>("operation_command_owner", { conversationId });
            setScope({ assistantId, conversationId: session ? conversationId : undefined });
        } catch (e) {
            setError(String(e));
        }
    }
    return (
        <details className="rounded-md border p-2 text-xs">
            <summary className="cursor-pointer">为后续调用添加命令授权</summary>
            <p className="my-2">只对已授权命令入口生效。本次原生请求需单独决定。</p>
            <div className="mb-2 flex gap-2">
                <Button size="sm" variant="outline" onClick={() => void choose(true)}>
                    本会话
                </Button>
                <Button size="sm" variant="outline" onClick={() => void choose(false)}>
                    当前助手
                </Button>
            </div>
            {error && <p role="alert">{error}</p>}
            {scope && <CommandRules scope={scope} initial={spec} key={scope.conversationId ?? "assistant"} />}
        </details>
    );
}
