import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ChevronRight } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { Checkbox } from "@/components/ui/checkbox";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { withConsent, type Consent } from "@/utils/consent";
import { getErrorMessage } from "@/utils/error";

interface SpaceInfo {
    email?: string;
    used: number;
    capacity?: number;
    expires?: number;
}

interface Props {
    email?: string;
    url: string;
    lastSync?: string | null;
    onProfileError?: (message: string) => void;
    onChanged: () => Promise<void>;
}

function planLabel(expires?: number): string {
    if (expires === -1) return "永久会员";
    if ((expires ?? 0) * 1000 > Date.now()) {
        return "会员至 " + new Date(expires! * 1000).toLocaleDateString();
    }
    return "普通账号";
}

/** Connected AIPP member: avatar trigger with account, usage and exit actions in a popover. */
export function MemberAccountMenu({ email, url, lastSync, onChanged, onProfileError }: Props) {
    const [open, setOpen] = useState(false);
    const [profile, setProfile] = useState<SpaceInfo>();
    const [error, setError] = useState("");
    const [leaving, setLeaving] = useState(false);
    const [forget, setForget] = useState(false);
    const [busy, setBusy] = useState(false);

    useEffect(() => {
        if (!open) return;
        let live = true;
        setError("");
        void invoke<SpaceInfo>("encrypted_space_info").then(value => {
            if (!live) return;
            setProfile(value);
            onProfileError?.("");
        }).catch(reason => {
            if (!live) return;
            const message = getErrorMessage(reason);
            setError(message);
            onProfileError?.(message);
        });
        return () => { live = false; };
    }, [open, lastSync, email, onProfileError]);

    const mail = profile?.email || email || "AIPP 会员";
    const initial = (profile?.email || email || "A").trim().charAt(0).toUpperCase() || "A";

    const copyKey = async () => {
        setError("");
        try {
            const copied = await withConsent(confirmedPrompt =>
                invoke<Consent<void>>("copy_space_key", { confirmedPrompt }),
                { title: "复制空间密钥？", confirmText: "复制" });
            if (copied) toast.success("空间密钥已复制，请妥善保存");
        } catch (reason) {
            setError(getErrorMessage(reason));
        }
    };

    const leave = async () => {
        setBusy(true);
        setError("");
        try {
            await invoke("disconnect_encrypted_space", { removeKey: forget });
            await onChanged();
        } catch (reason) {
            setError(getErrorMessage(reason));
        } finally {
            setBusy(false);
        }
    };

    const itemClass = "flex w-full items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-sm hover:bg-muted";

    return (
        <Popover open={open} onOpenChange={setOpen}>
            <PopoverTrigger asChild>
                <button
                    type="button"
                    aria-label="账号与空间"
                    title="账号与空间"
                    className="flex size-9 shrink-0 items-center justify-center rounded-full bg-primary text-sm font-semibold text-primary-foreground transition-shadow hover:shadow-[0_0_0_3px_var(--color-muted)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                >
                    {initial}
                </button>
            </PopoverTrigger>
            <PopoverContent align="start" className="w-72 p-3">
                <div className="space-y-3 text-sm">
                    <div className="flex items-center gap-2.5">
                        <div className="flex size-8 shrink-0 items-center justify-center rounded-full bg-primary text-xs font-semibold text-primary-foreground">
                            {initial}
                        </div>
                        <div className="min-w-0">
                            <div className="truncate font-medium">{mail}</div>
                            <div className="mt-0.5 flex items-center gap-1.5 text-xs text-muted-foreground">
                                <span>AIPP 会员</span>
                                {profile?.expires != null ? (
                                    <span className="rounded-full border px-1.5">{planLabel(profile.expires)}</span>
                                ) : null}
                            </div>
                        </div>
                    </div>

                    {profile?.capacity ? (
                        <div className="space-y-1.5">
                            <Progress
                                value={Math.min(100, (100 * profile.used) / profile.capacity)}
                                aria-label="空间用量"
                                className="h-1 bg-muted"
                            />
                            <div className="flex justify-between text-xs text-muted-foreground tabular-nums">
                                <span>空间用量</span>
                                <span>
                                    {(profile.used / 1e6).toFixed(2)} MB / {profile.capacity / 1e9} GB
                                </span>
                            </div>
                            {profile.used > profile.capacity ? (
                                <p className="text-xs text-muted-foreground">容量已超额。云端内容保留，新增内容暂存本机。</p>
                            ) : null}
                        </div>
                    ) : null}

                    {error ? <p className="break-words text-xs text-destructive" role="alert">{error}</p> : null}

                    {leaving ? (
                        <div className="space-y-2 border-t pt-2">
                            <p className="text-xs text-muted-foreground">停止同步并退出当前设备，本机资料和未上传的编辑会保留。</p>
                            <label className="flex items-start gap-2 text-xs">
                                <Checkbox
                                    className="mt-0.5"
                                    checked={forget}
                                    onCheckedChange={value => setForget(value === true)}
                                />
                                从本机移除空间密钥，下次需要重新导入
                            </label>
                            <div className="flex gap-2">
                                <Button type="button" size="sm" disabled={busy} onClick={() => void leave()}>
                                    确认退出
                                </Button>
                                <Button
                                    type="button"
                                    size="sm"
                                    variant="outline"
                                    onClick={() => { setLeaving(false); setForget(false); }}
                                >
                                    取消
                                </Button>
                            </div>
                        </div>
                    ) : (
                        <div className="space-y-0.5 border-t pt-2">
                            <button
                                type="button"
                                className={itemClass}
                                onClick={() => void openUrl(url + "/member").catch(reason => setError(getErrorMessage(reason)))}
                            >
                                <span>账号与设备</span>
                                <ChevronRight className="h-4 w-4 text-muted-foreground" />
                            </button>
                            <button type="button" className={itemClass} onClick={() => void copyKey()}>
                                <span>复制空间密钥</span>
                            </button>
                            <button
                                type="button"
                                className={`${itemClass} text-destructive hover:bg-destructive/10`}
                                onClick={() => setLeaving(true)}
                            >
                                <span>退出同步</span>
                            </button>
                        </div>
                    )}
                </div>
            </PopoverContent>
        </Popover>
    );
}
