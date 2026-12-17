import { useMemo, useState } from "react";
import { ArrowUpFromLine, Download, Globe } from "lucide-react";
import type { AppUpdateStatus } from "@/data/Update";
import { parseReleaseNotes } from "@/data/releaseNotes";
import { ReleaseText } from "./ReleaseNotes";
import { checkAppUpdate, installAppUpdate, restartAfterAppUpdate, useAppUpdater } from "@/hooks/useAppUpdater";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import {
    Dialog,
    CompactDialogContent,
    CompactDialogHeader,
    CompactDialogBody,
    CompactDialogFooter,
} from "@/components/ui/dialog";

const phaseLabel: Record<AppUpdateStatus["phase"], string> = {
    idle: "", checking: "正在检查更新…", up_to_date: "已是最新版本",
    downloading: "正在下载", ready: "已下载，可安装", installing: "正在安装…",
    installed: "更新已安装，重启应用后生效", failed: "更新失败",
};

function byteSize(bytes: number) {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

function RestartUpdateButton() {
    return <Button type="button" size="sm" onClick={restartAfterAppUpdate}>重启 AIPP</Button>;
}

function UpdateProgress({ status }: { status: AppUpdateStatus }) {
    const { phase, version, downloaded, total, error } = status;
    return <>
        {phase !== "idle" && <p role="status" className="text-sm font-medium">
            {version && `v${version} · `}{phaseLabel[phase]}
        </p>}
        {phase === "downloading" && <div className="space-y-1">
            {/* 总大小未知时不给 value（Radix 视为 indeterminate），用整条轨道脉动表示进行中。 */}
            <Progress aria-label="下载进度" className={total ? undefined : "animate-pulse bg-primary/40"}
                value={total ? Math.min(100, downloaded / total * 100) : null} />
            <p className="text-xs tabular-nums text-muted-foreground">
                {total ? `${Math.min(100, Math.floor(downloaded / total * 100))}% · ${byteSize(downloaded)} / ${byteSize(total)}`
                    : `已下载 ${byteSize(downloaded)}`}
            </p>
        </div>}
        {error && <p role="alert" className="max-h-24 overflow-y-auto wrap-anywhere text-sm text-destructive">{error}</p>}
    </>;
}

type UpdateProps = { status: AppUpdateStatus; canRestart: boolean };

function UpdateActions({ status: { phase, version }, canRestart }: UpdateProps) {
    if (canRestart) return <RestartUpdateButton />;
    if (phase === "ready" && version) {
        return <Button type="button" onClick={() => installAppUpdate(version)}>立即安装</Button>;
    }
    if (phase !== "failed" && phase !== "idle" && phase !== "up_to_date") return null;
    return <div className="flex gap-2">
        <Button type="button" variant="outline" onClick={() => checkAppUpdate()}>
            {phase === "failed" ? "重试" : "检查更新"}
        </Button>
        <Button type="button" variant="outline" size="icon" iconLabel="使用代理检查并下载更新"
            onClick={() => checkAppUpdate(true)}><Globe /></Button>
    </div>;
}

function UpdateBody({ status }: { status: AppUpdateStatus }) {
    const notes = useMemo(() => parseReleaseNotes(status.body ?? ""), [status.body]);
    if (!status.version) return null;
    if (!notes.title && !notes.intro.length && !notes.sections.length) {
        return <p className="text-sm text-muted-foreground">此版本暂无更新说明</p>;
    }
    return <ReleaseText notes={notes} />;
}

export function AppUpdateDetails(props: UpdateProps) {
    return <div className="space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="min-w-0 flex-1 space-y-2"><UpdateProgress status={props.status} /></div>
            <UpdateActions {...props} />
        </div>
        <UpdateBody status={props.status} />
    </div>;
}

export function AppUpdateNotice({ rounded = false }: { rounded?: boolean }) {
    const { available, status, canRestart } = useAppUpdater();
    const [open, setOpen] = useState(false);
    if (!available || !status?.version) return null;
    const version = status.version;
    const ready = status.phase === "ready";
    const title = `v${version} · ${ready ? "查看更新并安装" : phaseLabel[status.phase]}`;
    return <>
        {canRestart ? <RestartUpdateButton /> : <Button type="button" size="icon" variant={rounded ? "outline" : "ghost"}
            className={`relative size-8 text-primary ${rounded ? "rounded-full" : ""}`}
            title={title} aria-label={title}
            onClick={() => setOpen(true)}>
            {ready ? <ArrowUpFromLine /> : <Download />}
            <span aria-hidden className="absolute right-1 top-1 size-1.5 rounded-full bg-primary" />
        </Button>}
        <Dialog open={open} onOpenChange={setOpen}>
            <CompactDialogContent className="sm:max-w-[540px]" aria-describedby={undefined}>
                <CompactDialogHeader title="应用更新" />
                <CompactDialogBody className="max-h-[min(28rem,56dvh)]" tabIndex={0}>
                    <UpdateBody status={status} />
                </CompactDialogBody>
                <CompactDialogFooter>
                    <div className="min-w-0 flex-1 space-y-2"><UpdateProgress status={status} /></div>
                    <UpdateActions status={status} canRestart={canRestart} />
                </CompactDialogFooter>
            </CompactDialogContent>
        </Dialog>
    </>;
}
