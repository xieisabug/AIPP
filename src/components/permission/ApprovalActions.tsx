import { useApprovalPrivacy } from "./useApprovalPrivacy";
import { useContext } from "react";
import { AskPresentationContext } from "../ask/AskPresentationContext";
import { GrantApproval, type ApprovalSource } from "./ToolGrants";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { approvalLabels } from "./approvalLabels";

const defaultLabels = {
    cancel: "取消请求",
    deny: approvalLabels.deny,
    session: approvalLabels.allowSession,
    allow: approvalLabels.allowOnce,
};

type ApprovalRole = keyof typeof defaultLabels | "scope" | "abort";
export type ApprovalAction = {
    id?: string;
    disabled?: boolean;
    busy?: boolean;
    onClick?: () => void;
    type?: "button" | "submit";
} & ({ role: keyof typeof defaultLabels; label?: string } | { role: "scope" | "abort"; label: string });

export function ApprovalActions({ actions, disabled = false, source }: {
    source?: ApprovalSource;
    actions: (ApprovalAction | false)[];
    disabled?: boolean;
}) {
    const compact = useContext(AskPresentationContext);
    const reveal = useApprovalPrivacy();
    if (!compact && reveal) return reveal;
    const available = actions.filter((action): action is ApprovalAction => action !== false);
    const buttons = (roles: ApprovalRole[]) => roles.flatMap(role => available
        .filter(action => action.role === role)
        .map(action => (
            <Button
                key={`${role}:${action.id ?? ""}`}
                type={action.type ?? "button"}
                size="sm"
                variant={role === "allow" ? "default" : role === "cancel" ? "ghost" : "outline"}
                disabled={disabled || action.disabled}
                onClick={action.onClick}
                className={`h-auto min-h-9 max-w-full whitespace-normal py-1.5 [overflow-wrap:anywhere] max-sm:min-h-11 pointer-coarse:min-h-11 ${role === "abort" ? "border-destructive/40 text-destructive hover:text-destructive" : ""}`}
            >
                {action.busy && <Loader2 className="size-4 animate-spin" aria-hidden="true" />}
                {action.role === "scope" || action.role === "abort" ? action.label : action.label ?? defaultLabels[action.role]}
            </Button>
        )));
    const cancel = buttons(["cancel"]);
    const negative = buttons(["deny"]);
    const allow = available.find(a => a.role === "allow")?.onClick;
    const positive = buttons(["session", "allow"]);
    const additional = buttons(["scope", "abort"]);
    return (
        <div role="group" aria-label="审批操作" className="grid w-full min-w-0 gap-2">
            {(cancel.length > 0 || negative.length > 0 || positive.length > 0) && (
                <div className="flex min-w-0 flex-wrap items-center gap-2">
                    {cancel.length > 0 && <div className="mr-auto flex max-w-full flex-wrap gap-2">{cancel}</div>}
                    {negative}
                    {positive.length > 0 && <div className={`flex max-w-full flex-wrap justify-end gap-2 ${cancel.length ? "" : "ml-auto"}`}>
                        {positive}
                        {source && allow && <GrantApproval key={source.request_id ?? source.call_id} source={source} allow={allow} disabled={disabled} />}
                    </div>}
                </div>
            )}
            {additional.length > 0 && (compact && positive.length > 0
                ? <details className="text-right text-xs text-muted-foreground">
                    <summary className="cursor-pointer">更多选项</summary>
                    <div className="mt-1 flex flex-wrap justify-end gap-2 text-foreground">{additional}</div>
                </details>
                : <div className="flex min-w-0 flex-wrap justify-end gap-2">{additional}</div>) }
        </div>
    );
}
