import { useAntiLeakage } from "@/contexts/AntiLeakageContext";
import { ReviewModelHint } from "./ReviewModelHint";
import React, { useEffect, useState } from "react";
import { loadMcpToolCall } from "@/services/conversationResourceCache";
import { ToolGrantsButton } from "../permission/ToolGrants";
import { Loader2 } from "lucide-react";
import { useToolReview } from "@/hooks/toolReviewStore";

function GrantedTool({ callId, reason }: { callId: number; reason: string }) {
    const [server, setServer] = useState<number>();
    useEffect(() => {
        let current = true;
        void loadMcpToolCall(callId).then(call => {
            if (current) setServer(call.server_id);
        }).catch(() => {});
        return () => { current = false; };
    }, [callId]);
    return <div className="mt-2 flex flex-wrap items-center justify-between gap-2 rounded-md border bg-muted px-2 py-1.5 text-xs">
        <span>{reason}</span>
        {server && <ToolGrantsButton serverId={server} />}
    </div>;
}

const verdictLabel = (verdict: string): string => {
    switch (verdict) {
        case "safe":
            return "审核通过";
        case "risky":
            return "审核认为有风险";
        case "error":
            return "自动审核失败";
        case "cancelled":
            return "已停止自动审核";
        default:
            return "自动审核";
    }
};

export const ToolReviewNotice: React.FC<{ callId?: number | null }> = ({ callId }) => {
    const review = useToolReview(callId);
    const privacy = useAntiLeakage(true);

    if (!review) {
        return null;
    }

    // Manual intervene cancels auto-review; hide the transient cancelled state.
    if (review.phase === "done" && review.verdict === "cancelled") {
        return null;
    }

    if (privacy?.enabled && !privacy.isRevealed && review.phase === "done") {
        return <span className="text-xs">{review.verdict === "granted" ? "已授权" : verdictLabel(review.verdict)}</span>;
    }
    if (review.phase === "done" && review.verdict === "granted" && !/定时任务|命令白名单|危险模式/.test(review.reason)) {
        return <GrantedTool key={review.callId} callId={review.callId} reason={review.reason} />;
    }
    if (review.phase === "done" && review.verdict === "granted") return <p className="text-xs">{review.reason}</p>;
    if (review.phase === "done" && review.verdict === "manual") return <ReviewModelHint />;

    if (review.phase === "reviewing") {
        return (
            <div className="mt-2 flex items-center gap-1.5 rounded-md border border-border bg-muted px-2 py-1.5 text-xs text-foreground">
                <Loader2 className="h-3 w-3 animate-spin" />
                <span className="font-medium">自动审核中</span>
            </div>
        );
    }

    return (
        <div className="mt-2 rounded-md border border-border bg-muted px-2 py-1.5 text-xs text-foreground">
            <span className="font-medium">{verdictLabel(review.verdict)}</span>
            {review.reason ? <span className="text-muted-foreground">：{review.reason}</span> : null}
        </div>
    );
};
