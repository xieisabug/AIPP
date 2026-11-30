import React from "react";
import type { AssistantFormConfig } from "@/types/forms";
import {
    ANTIGRAVITY_MODES,
    CLAUDE_PERMISSION_MODES,
    KIRO_AUTOPILOT,
    PI_APPROVAL,
    permissionSelectOptions,
    type PermissionChoice,
} from "@/data/agentPermissions";

type ConfigGetter = (name: string, defaultValue: string) => string;
type ConfigSetter = (key: string, value: string | boolean, valueType: string) => void;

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
    if (apiType === "cursor") {
        return [{
            key: "cursor_approval_notice",
            config: {
                type: "static" as const,
                label: "权限模式",
                value: "Cursor 默认使用「自动审核」：由 Cursor 判断风险，安全的直接执行，有风险的拦下。Cursor SDK 不支持逐项询问你；可以在聊天输入框改成「跳过审核」。",
            },
        }];
    }
    if (!["pi", "opencode", "kiro", "antigravity", "acp", "claude_sdk", "anthropic"].includes(apiType)) return [];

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
        opencode: [{
            key: "opencode_approval_notice",
            config: {
                type: "static" as const,
                label: "权限模式",
                value: "默认「沿用本机配置」，按本机 opencode.json 的规则运行（未配置时 OpenCode 几乎全部允许）。可以在聊天输入框改成「每次询问」或「跳过审核」，单独为某个工具写的规则仍然生效。",
            },
        }],
    }[apiType === "anthropic" ? "claude_sdk" : apiType] ?? [];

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
    return key === "claude_effort" || key === "claude_permission_mode" || ["acp_", "codex_", "pi_", "kiro_", "antigravity_"].some((prefix) => key.startsWith(prefix));
}
