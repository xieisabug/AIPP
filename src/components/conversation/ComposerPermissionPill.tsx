import { ChevronDown, ShieldCheck } from "lucide-react";
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuLabel,
    DropdownMenuRadioGroup,
    DropdownMenuRadioItem,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";

export interface PermissionPillChoice {
    value: string;
    label: string;
    description?: string;
    risk?: boolean;
}

/** 一组可选的权限设置（Claude Code 只有一组；Codex 有「审批策略」「沙箱模式」两组） */
export interface PermissionPillGroup {
    id: string;
    label: string;
    value: string;
    choices: PermissionPillChoice[];
}

interface ComposerPermissionPillProps {
    groups: PermissionPillGroup[];
    /** 规划中：显示「确认后」，菜单提示所选方式在方案确认后生效 */
    planning?: boolean;
    switching?: boolean;
    disabled?: boolean;
    agentName?: string;
    scopeLabel?: string;
    onChange: (groupId: string, value: string) => void;
}

/**
 * 输入框上边框的权限胶囊（与「先规划」并排）。各 Agent 只列自己支持的选项，
 * 名称与说明来自统一词表或 Agent 会话返回的同名文案。
 */
export function ComposerPermissionPill({ groups, planning = false, switching = false, disabled = false, agentName, scopeLabel, onChange }: ComposerPermissionPillProps) {
    if (groups.length === 0) return null;
    const selected = groups.map(group => group.choices.find(choice => choice.value === group.value));
    const risky = selected.some(choice => choice?.risk);
    const summary = groups.map((group, index) => selected[index]?.label ?? group.value).join(" · ");
    const title = planning
        ? "方案确认后，按所选方式处理工具调用"
        : `${agentName ? `${agentName} ` : ""}本会话后续的工具调用使用所选权限模式`;

    return (
        <DropdownMenu modal={false}>
            <DropdownMenuTrigger asChild disabled={disabled}>
                <button
                    type="button"
                    className="input-area-mode-pill"
                    data-theme-slot="input-area-permission-mode"
                    data-aipp-slot="chat-input-permission-mode"
                    data-risk={risky ? "high" : undefined}
                    data-chat-review={groups[0]?.id === "chat_review" ? "true" : undefined}
                    aria-label={`${agentName ? `${agentName} ` : ""}权限模式：${summary}`}
                    title={title}
                >
                    {planning ? <span className="input-area-mode-pill-prefix">确认后</span> : null}
                    <ShieldCheck aria-hidden="true" />
                    <span>{switching ? "正在切换…" : summary}</span>
                    {!switching && scopeLabel && <span>· {scopeLabel}</span>}
                    {risky ? <span className="input-area-mode-pill-dot" aria-hidden="true" /> : null}
                    <ChevronDown aria-hidden="true" />
                </button>
            </DropdownMenuTrigger>
            <DropdownMenuContent side="top" align="start" className="w-72">
                {planning ? (
                    <p className="mx-1 mt-1 mb-1.5 rounded-md bg-muted px-2 py-1.5 text-xs text-muted-foreground">
                        规划阶段只读。方案确认后，按这里选的方式执行。
                    </p>
                ) : null}
                {groups.map((group, index) => (
                    <div key={group.id} role="group" aria-label={group.label}>
                        {index > 0 ? <DropdownMenuSeparator /> : null}
                        <DropdownMenuLabel className="text-xs font-normal text-muted-foreground">{group.label}</DropdownMenuLabel>
                        <DropdownMenuRadioGroup value={group.value} onValueChange={value => onChange(group.id, value)}>
                            {group.choices.map(choice => (
                                <DropdownMenuRadioItem key={choice.value} value={choice.value} className="items-start">
                                    <span className="flex min-w-0 flex-col gap-0.5">
                                        <span className={choice.risk ? "font-medium" : undefined}>{choice.label}
                                            {group.id === "chat_review" && choice.risk &&
                                                <span className="ml-2 text-xs text-destructive">危险</span>}
                                        </span>
                                        {choice.description ? (
                                            <span className="text-xs text-muted-foreground">{choice.description}</span>
                                        ) : null}
                                    </span>
                                </DropdownMenuRadioItem>
                            ))}
                        </DropdownMenuRadioGroup>
                    </div>
                ))}
            </DropdownMenuContent>
        </DropdownMenu>
    );
}
