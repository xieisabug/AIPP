import { useApprovalPrivacy } from "./useApprovalPrivacy";
import { useContext } from "react";
import { AskPresentationContext } from "../ask/AskPresentationContext";
import { GrantApproval, type ApprovalSource } from "./ToolGrants";
import { ShellGrantApproval } from "./ShellGrants";
import { ChevronDown, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { approvalLabels } from "./approvalLabels";

const defaultLabels = {
    cancel: "取消请求",
    deny: approvalLabels.deny,
    session: approvalLabels.allowSession,
    allow: approvalLabels.allowOnce,
};

type ApprovalRole = keyof typeof defaultLabels | "scope" | "abort";
type AllowOption = { label: string; description: string; onSelect: () => void };
export type ApprovalAction = {
    id?: string;
    disabled?: boolean;
    busy?: boolean;
    onClick?: () => void;
    type?: "button" | "submit";
} & (
    | { role: "allow"; label?: string; options?: AllowOption[] }
    | { role: "cancel" | "deny" | "session"; label?: string }
    | { role: "scope" | "abort"; label: string }
);

function AllowMenu({ options, disabled, children }: { options: AllowOption[]; disabled?: boolean; children: React.ReactNode }) {
    return (
        <div className="inline-flex max-w-full [&>button:first-child]:rounded-r-none">
            {children}
            <DropdownMenu>
                <DropdownMenuTrigger asChild>
                    <Button type="button" size="icon" iconLabel="更多授权方式" disabled={disabled}
                        className="h-auto rounded-l-none border-l border-primary-foreground/25 max-sm:w-11 pointer-coarse:w-11">
                        <ChevronDown />
                    </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end" collisionPadding={12} className="z-[200] max-w-[calc(100vw-1.5rem)]">
                    {options.map(option => (
                        <DropdownMenuItem key={option.label} disabled={disabled} onSelect={option.onSelect}
                            aria-label={option.label} aria-description={option.description}
                            className="flex-col items-start gap-0.5 px-3 py-2">
                            <span className="font-medium">{option.label}</span>
                            <span className="text-xs text-muted-foreground">{option.description}</span>
                        </DropdownMenuItem>
                    ))}
                </DropdownMenuContent>
            </DropdownMenu>
        </div>
    );
}

export function ApprovalActions({ actions, disabled = false, source, toolName }: {
    toolName?: string;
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
        .map(action => {
            const key = `${role}:${action.id ?? ""}`;
            const button = <Button
                key={key}
                type={action.type ?? "button"}
                size="sm"
                variant={role === "allow" ? "default" : role === "cancel" ? "ghost" : "outline"}
                disabled={disabled || action.disabled}
                onClick={action.onClick}
                className={`h-auto min-h-9 max-w-full whitespace-normal py-1.5 [overflow-wrap:anywhere] max-sm:min-h-11 pointer-coarse:min-h-11 ${role === "abort" ? "border-destructive/40 text-destructive hover:text-destructive" : ""}`}
            >
                {action.busy && <Loader2 className="size-4 animate-spin" aria-hidden="true" />}
                {action.role === "scope" || action.role === "abort" ? action.label : action.label ?? defaultLabels[action.role]}
            </Button>;
            if (action.role !== "allow" || !action.options?.length) return button;
            return <AllowMenu key={key} options={action.options} disabled={disabled || action.disabled}>{button}</AllowMenu>;
        }));
    const cancel = buttons(["cancel"]);
    const negative = buttons(["deny"]);
    const allow = available.find(a => a.role === "allow")?.onClick;
    const positive = buttons(["session", "allow"]);
    const additional = buttons(["scope", "abort"]);
    const renderActions = (shellButton?: React.ReactNode) => (
        <div role="group" aria-label="审批操作" className="grid w-full min-w-0 gap-2">
            {(cancel.length > 0 || negative.length > 0 || positive.length > 0) && (
                <div className="flex min-w-0 flex-wrap items-center gap-2">
                    {cancel.length > 0 && <div className="mr-auto flex max-w-full flex-wrap gap-2">{cancel}</div>}
                    {negative}
                    {positive.length > 0 && <div className={`flex max-w-full flex-wrap justify-end gap-2 ${cancel.length ? "" : "ml-auto"}`}>
                        {positive}
                        {shellButton}
                        {source && allow && toolName !== "execute_bash" &&
                            <GrantApproval key={source.request_id ?? source.call_id} source={source} allow={allow} disabled={disabled} />}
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
    if (toolName === "execute_bash" && source?.call_id && allow) {
        return <ShellGrantApproval key={source.call_id} callId={source.call_id} allow={allow} disabled={disabled}>
            {renderActions}
        </ShellGrantApproval>;
    }
    return renderActions();
}
