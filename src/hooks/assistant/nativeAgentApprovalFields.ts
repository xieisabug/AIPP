import React from "react";
import type { AssistantFormConfig } from "@/types/forms";
import {
    CODEX_APPROVAL_POLICIES, CODEX_SANDBOX_MODES, CODEX_APPROVALS_REVIEWERS, permissionLabel,
    CURSOR_AUTO_REVIEW, OPENCODE_PERMISSION,
    ANTIGRAVITY_MODES,
    CLAUDE_PERMISSION_MODES,
    KIRO_AUTOPILOT,
    PI_APPROVAL,
    permissionSelectOptions,
    type PermissionChoice,
} from "@/data/agentPermissions";

type ConfigGetter = (name: string, defaultValue: string) => string;
type ConfigSetter = (key: string, value: string | boolean, valueType: string) => void;

export function usesClaudePermissionMode(apiType: string, config: Record<string, string>): boolean {
    return apiType === "acp" && Boolean(config.claude_cli_command?.trim() ||
        /(?:^|[/\\])claude(?:\.(?:exe|com|cmd|bat|ps1))?$/i.test(config.acp_cli_command?.trim() || ""));
}

export function hasReviewModel(getConfigValue: (feature: string, key: string) => string): boolean {
    return Boolean(
        (getConfigValue("conversation_summary", "auto_review_model").trim()
            && /^[1-9]\d*$/.test(getConfigValue("conversation_summary", "auto_review_provider_id").trim()))
        || getConfigValue("conversation_summary", "default_decision_model").includes("%%")
    );
}

export function buildCodexApprovalFields(get: ConfigGetter, set: ConfigSetter, providerConfigMap: Record<string, string>): AssistantFormConfig[] {
    const select = (key: string, label: string, choices: PermissionChoice[], fallback: string, tooltip: string): AssistantFormConfig => ({
        key,
        config: {
            type: "select", label, tooltip,
            value: get(key, "") || "default",
            options: [{ value: "default", label: `跟随提供商（当前：${permissionLabel(choices, providerConfigMap[key] || fallback)}）` },
                ...permissionSelectOptions(choices)],
            onChange: value => set(key, value, "string"),
        },
    });
    return [
        select("codex_approval_policy", "审批策略", CODEX_APPROVAL_POLICIES, "on-request", "决定 Codex 什么时候请求审批。"),
        select("codex_sandbox", "沙箱模式", CODEX_SANDBOX_MODES, "workspace-write", "Codex 执行命令时可以访问的范围。"),
        select("codex_approvals_reviewer", "审批人", CODEX_APPROVALS_REVIEWERS, "user", "选择由你审批，或由 Codex 的审核子代理处理。"),
    ];
}

const REVIEW_TOOLTIP =
    "智能体请求执行操作时：人工审批会弹出确认；AIPP 模型自动审核先由「设置 → AI 与自动化」中的审核模型判断，安全的直接按「允许一次」执行（不会替你选「始终允许」），有风险或审核失败才弹出确认并说明原因。";

/**
 * Native permission controls and AIPP review settings for agent assistants.
 * Empty stored values mean the safe default (every action asks).
 */
export function buildNativeAgentApprovalFields(
    apiType: string,
    get: ConfigGetter,
    set: ConfigSetter,
    reviewModelConfigured: boolean,
    missingModelHint?: () => React.ReactNode,
    providerReviewMode?: "off" | "auto_model" | null,
): AssistantFormConfig[] {
    if (!["pi", "opencode", "cursor", "kiro", "antigravity", "acp", "claude_sdk", "anthropic"].includes(apiType)) return [];

    // 第一项是默认值：选中时存空串，表示「每一步都询问」的安全默认
    const select = (key: string, choices: PermissionChoice[], tooltip: string): AssistantFormConfig => ({
        key,
        config: {
            type: "select" as const,
            label: "权限模式",
            value: get(key, "") || choices[0].value,
            options: permissionSelectOptions(choices),
            tooltip,
            onChange: (value: string | boolean) => set(key, value === choices[0].value ? "" : value, "string"),
        },
    });
    const native: AssistantFormConfig[] = {
        claude_sdk: [{
            key: "claude_permission_mode",
            config: {
                type: "select" as const,
                label: "权限模式",
                inheritedValue: "inherit",
                value: get("claude_permission_mode", "") || "inherit",
                options: [{ value: "inherit", label: "跟随提供商" }, ...permissionSelectOptions(CLAUDE_PERMISSION_MODES)],
                tooltip: "新会话启动 Claude Code 时使用。可以在聊天输入框为当前会话切换，规划在输入框单独开关。",
                onChange: (value: string | boolean) => set("claude_permission_mode", value === "inherit" ? "" : value, "string"),
            },
        }],
        pi: [select("pi_approval", PI_APPROVAL,
            "Pi 自身没有权限系统，审批由 AIPP 在工具调用前加入。只读工具可以读取本机任意文件；命令、编辑、写入和 MCP 工具按下方「审批请求的处理」进行。")],
        kiro: [select("kiro_autopilot", KIRO_AUTOPILOT,
            "「跳过审核」会开启 Kiro 原生的 Autopilot。「每次询问」时 Kiro 的每次权限请求都交给 AIPP 处理。")],
        antigravity: [select("antigravity_mode", ANTIGRAVITY_MODES,
            "「跳过审核」会在 agy 启动时开启 yolo 模式；使用独立 ACP 程序时，该程序须提供 yolo 模式。")],
        opencode: [select("opencode_permission", OPENCODE_PERMISSION, "新会话默认使用的 OpenCode 权限规则。")],
        cursor: [select("cursor_auto_review", CURSOR_AUTO_REVIEW, "Cursor SDK 负责自动审核，不支持逐项人工确认。")],
    }[apiType === "anthropic" ? "claude_sdk" : apiType] ?? [];

    if (apiType === "cursor") return native;

    const defaultReviewMode = providerReviewMode ?? (reviewModelConfigured ? "auto_model" : "off");
    const reviewMode = get("tool_review_mode", "") || defaultReviewMode;
    return [
        ...native,
        {
            key: "tool_review_mode",
            config: {
                type: "select" as const,
                label: "审批请求的处理",
                value: reviewMode,
                inheritedValue: defaultReviewMode,
                options: [
                    { value: "off", label: "人工审批" },
                    { value: "auto_model", label: "AIPP 模型自动审核" },
                ],
                tooltip: REVIEW_TOOLTIP,
                onChange: (value: string | boolean) => set("tool_review_mode", value, "string"),
            },
        },
        ...(reviewMode === "auto_model" && !reviewModelConfigured && missingModelHint
            ? [{
                key: "tool_review_model_hint",
                config: {
                    type: "custom" as const,
                    label: "尚未配置自动审核模型，自动审核会转为需要人工确认",
                    customRender: missingModelHint,
                },
            }]
            : []),
    ];
}

/** Agent-assistant (type 4) settings persisted to assistant model_configs. Display-only notices are excluded. */
export function isAgentAssistantField(key: string): boolean {
    return key === "cursor_auto_review" || key === "opencode_permission" || key === "claude_effort" || key === "claude_permission_mode" || ["acp_", "codex_", "pi_", "kiro_", "antigravity_"].some((prefix) => key.startsWith(prefix));
}
