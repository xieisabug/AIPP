import { useEffect, useState } from "react";
import { Progress } from "@/components/ui/progress";

export interface TransferSnapshot {
    phase: "preparing" | "upload" | "upload_parts" | "download" | "download_parts" | "applying" | "confirming";
    done: number;
    total: number | null;
    resumed: number;
    rows: number;
    batch_bytes: number;
    elapsed_ms: number;
    idle_ms: number;
    attempt: number;
}

function bytes(value: number) {
    if (value < 1000) return `${Math.floor(value)} B`;
    if (value < 1_000_000) return `${(value / 1000).toFixed(1)} KB`;
    if (value < 1_000_000_000) return `${(value / 1_000_000).toFixed(2)} MB`;
    return `${(value / 1_000_000_000).toFixed(2)} GB`;
}

function duration(seconds: number) {
    if (seconds < 60) return `${seconds} 秒`;
    const remainder = seconds % 60;
    return `${Math.floor(seconds / 60)} 分${remainder ? ` ${remainder} 秒` : ""}`;
}

const phaseNames = {
    preparing: "正在检查同步数据",
    upload: "上传变更",
    upload_parts: "上传当前记录",
    download: "下载当前页",
    download_parts: "下载当前记录",
    applying: "正在校验并写入本地",
    confirming: "正在等待服务器确认记录",
};

export function SyncTransferProgress({ snapshot }: { snapshot: TransferSnapshot }) {
    const [age, setAge] = useState(0);
    useEffect(() => {
        const start = performance.now();
        setAge(0);
        const timer = window.setInterval(() => setAge(performance.now() - start), 1000);
        return () => window.clearInterval(timer);
    }, [snapshot]);

    const { phase, done, total, resumed, elapsed_ms, idle_ms, attempt } = snapshot;
    const idle = Math.floor((idle_ms + age) / 1000);
    const label = phaseNames[phase];
    const upload = phase === "upload" || phase === "upload_parts";
    const waiting = idle >= 1 ? `已等待 ${duration(idle)}` : "";
    if (phase === "preparing" || phase === "applying" || phase === "confirming") {
        return (
            <div className="mt-2 flex flex-wrap gap-x-2 px-4 text-xs text-muted-foreground">
                <span>{label}</span>
                {idle >= 2 && <span>{phase === "confirming" ? waiting : `已用时 ${duration(idle)}`}</span>}
            </div>
        );
    }

    const percent = total ? Math.min(100, Math.floor((done / total) * 100)) : null;
    // The clock starts at the resume offset. Never charge cached bytes to this run.
    const rate = elapsed_ms >= 500 && idle < 15 && done > resumed
        ? (done - resumed) * 1000 / elapsed_ms : 0;
    const eta = rate && total && total > done && idle < 10 ? Math.ceil((total - done) / rate) : null;
    let amount = total ? `${bytes(done)} / ${bytes(total)}` : bytes(done);
    if (phase === "upload") {
        amount = `已确认 ${snapshot.rows.toLocaleString("zh-CN")} 条 · ${bytes(done)}`;
    }

    return (
        <div className="mt-3 space-y-1.5 px-4 text-xs tabular-nums">
            <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
                <span className="font-medium">
                    {label}{percent !== null && ` · ${percent}%`}
                </span>
                <span className="text-muted-foreground">{amount}</span>
            </div>
            {percent !== null && <Progress aria-label={label} value={percent} className="h-1.5" />}
            <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-muted-foreground">
                {attempt > 1 && <span>第 {attempt} 次尝试</span>}
                {resumed > 0 && <span>从 {bytes(resumed)} 续传</span>}
                {rate > 0 && <span>平均 {bytes(rate)}/s</span>}
                {eta !== null && <span>预计还需 {duration(eta)}</span>}
                {percent === 100 && <span>正在校验</span>}
                {percent !== 100 && upload && (phase === "upload_parts" || snapshot.batch_bytes > 0) && (idle >= 3 || !rate) && (
                    <span>
                        {snapshot.batch_bytes > 0 ? `本批 ${bytes(snapshot.batch_bytes)}，` : ""}
                        等待确认{waiting && ` · ${duration(idle)}`}
                    </span>
                )}
                {!upload && percent !== 100 && idle >= 3 && <span>等待接收 · {duration(idle)}</span>}
            </div>
        </div>
    );
}
