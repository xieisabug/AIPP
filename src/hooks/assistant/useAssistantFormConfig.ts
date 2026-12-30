import { isAssistantExtensionConfig } from "@/utils/assistantFormSections";
import { useMemo, useCallback, useEffect, useState } from "react";
import React from "react";
import { invoke } from "@tauri-apps/api/core";
import { emit } from "@tauri-apps/api/event";
import { Button } from "@/components/ui/button";
import quickAssistantPrompt from "@/data/quick-assistant-prompt.txt?raw";
import { AssistantDetail } from "@/data/Assistant";
import { AssistantFormConfig } from "@/types/forms";
import { validateConfig } from "@/utils/validate";
import { AssistantCapabilityEntry, type SettingsNavigate } from "@/components/config/capabilities/AssistantCapabilityEntry";
import AssistantMCPFieldDisplay from "@/components/config/AssistantMCPFieldDisplay";
import AssistantSkillsFieldDisplay from "@/components/config/AssistantSkillsFieldDisplay";
import MobileSkillsManager from "@/components/config/MobileSkillsManager";
import AssistantWorkspaceFieldDisplay from "@/components/config/AssistantWorkspaceFieldDisplay";
import EnvVarEditor from "@/components/config/EnvVarEditor";
import { useFeatureConfig } from "@/hooks/feature/useFeatureConfig";
import { useFilteredProviders } from "@/hooks/useFilteredProviders";
import { useIsMobilePlatform, usePlatform } from "@/hooks/use-platform";
import type { PluginAssistantFormFieldContribution } from "@/services/PluginRuntime";
import type { AgentModelOption } from "@/utils/agentDefaults";
import AntigravityEffortSelect from "@/components/config/assistant/AntigravityEffortSelect";
import { buildCodexApprovalFields, buildNativeAgentApprovalFields, usesClaudePermissionMode, hasReviewModel } from "./nativeAgentApprovalFields";

const CLAUDE_EFFORT_LABELS: Record<string, string> = {
    default: "CLI 默认",
    low: "低",
    medium: "中",
    high: "高",
    xhigh: "极高",
    max: "最高",
};

function AutoReviewModelMissingHint() {
    return React.createElement(
        Button,
        {
            type: "button",
            variant: "outline",
            size: "sm",
            onClick: () => {
                void emit("config-navigate-to", {
                    menu: "feature-assistant-config",
                    subNav: "conversation_summary#default-models",
                });
            },
        },
        "前往配置自动审核模型",
    );
}

interface UseAssistantFormConfigProps {
    currentAssistant: AssistantDetail | null;
    assistantTypeNameMap: Map<number, string>;
    assistantTypeCustomField: Array<{ key: string; value: Record<string, any> }>;
    assistantTypeCustomLabel: Map<string, string>;
    assistantTypeCustomTips: Map<string, string>;
    assistantTypeHideField: Array<string>;
    navigateTo: SettingsNavigate;
    onConfigChange: (key: string, value: string | boolean, value_type: string) => void;
    onPromptChange: (value: string) => void;
    pluginAssistantFormFields: Array<
        PluginAssistantFormFieldContribution & {
            pluginId: number;
            pluginCode: string;
            pluginName: string;
            formKey: string;
        }
    >;
    pluginAssistantConfigValues: Record<string, string | boolean>;
    onPluginConfigChange: (formKey: string, value: string | boolean) => void;
    agentModelOptions: AgentModelOption[];
    agentModelLoading: boolean;
    agentModelError: string | null;
    onAgentProviderChange: (providerId: string, apiType?: string) => void;
    onAgentModelChange: (model: string, effort?: string) => void;
}

export const useAssistantFormConfig = ({
    currentAssistant,
    assistantTypeNameMap,
    assistantTypeCustomField,
    assistantTypeCustomLabel,
    assistantTypeCustomTips,
    assistantTypeHideField,
    navigateTo,
    onConfigChange,
    onPromptChange,
    pluginAssistantFormFields,
    pluginAssistantConfigValues,
    onPluginConfigChange,
    agentModelOptions,
    agentModelLoading,
    agentModelError,
    onAgentProviderChange,
    onAgentModelChange,
}: UseAssistantFormConfigProps) => {
    const { getConfigValue } = useFeatureConfig();

    const isAgentAssistant = currentAssistant?.assistant.assistant_type === 4;
    // 智能体助手需要知道所选提供商的 api_type，以便按通道（如 Codex）展示专用配置项
    const { providers: agentProviders } = useFilteredProviders(isAgentAssistant ? 4 : null, isAgentAssistant);

    // 读取所选 Agent 提供商的当前配置，以便「跟随提供商配置」时直接展示当前生效值
    const activeAgentProviderId = useMemo(() => {
        if (!isAgentAssistant || !currentAssistant) return null;
        const modelProviderId = currentAssistant.model[0]?.provider_id ?? 0;
        if (modelProviderId > 0) return modelProviderId;
        const legacy = currentAssistant.model_configs.find((c) => c.name === "acp_provider")?.value?.trim() ?? "";
        const id = Number(legacy);
        return /^\d+$/.test(legacy) && Number.isSafeInteger(id) && id > 0 ? id : null;
    }, [isAgentAssistant, currentAssistant]);

    const agentProvider = agentProviders.find((provider) => provider.id === activeAgentProviderId);
    const [providerConfigMap, setProviderConfigMap] = useState<Record<string, string>>({});
    useEffect(() => {
        if (!activeAgentProviderId) {
            setProviderConfigMap({});
            return;
        }
        let active = true;
        invoke<Array<{ name: string; value: string }>>("get_llm_provider_config", { id: activeAgentProviderId })
            .then((items) => {
                if (!active || !Array.isArray(items)) return;
                const map: Record<string, string> = {};
                for (const item of items) map[item.name] = item.value;
                setProviderConfigMap(map);
            })
            .catch(() => {
                if (active) setProviderConfigMap({});
            });
        return () => { active = false; };
    }, [activeAgentProviderId]);

    const resolvePluginFieldValue = useCallback(
        (
            field: PluginAssistantFormFieldContribution & {
                pluginId: number;
                pluginCode: string;
                pluginName: string;
                formKey: string;
            }
        ) => {
            const configuredValue = pluginAssistantConfigValues[field.formKey];
            if (configuredValue !== undefined) {
                return configuredValue;
            }
            if (field.defaultValue === undefined || field.defaultValue === null) {
                return field.type === "checkbox" || field.type === "switch" ? false : "";
            }
            if (field.type === "checkbox" || field.type === "switch") {
                return field.defaultValue === true || field.defaultValue === "true";
            }
            return String(field.defaultValue);
        },
        [pluginAssistantConfigValues]
    );

    // 处理配置修改
    const handleConfigChange = useCallback(
        (key: string, value: string | boolean, value_type: string) => {
            if (!currentAssistant) return;

            const { isValid, parsedValue } = validateConfig(value, value_type);
            if (!isValid) return;

            onConfigChange(key, parsedValue, value_type);
        },
        [currentAssistant, onConfigChange]
    );

    // 处理模型变化
    const handleModelChange = useCallback(
        (value: string | boolean) => {
            if (!currentAssistant) return;

            // 这里需要外部组件处理模型变化逻辑
            onConfigChange("model", value as string, "string");
        },
        [currentAssistant, onConfigChange]
    );

    // Android Skills 使用应用私有目录；本机工作区仍仅用于桌面。
    const isMobilePlatform = useIsMobilePlatform();
    const platform = usePlatform();

    // 获取 ACP 配置值的辅助函数
    const getAcpConfigValue = useCallback((configName: string, defaultValue: string) => {
        return currentAssistant?.model_configs?.find(c => c.name === configName)?.value ?? defaultValue;
    }, [currentAssistant]);

    // 生成表单配置
    const formConfig: AssistantFormConfig[] = useMemo(() => {
        if (!currentAssistant) return [];

        const dynamicEntry = {
            key: "assistant_app_entry",
            config: {
                type: "custom" as const, label: "应用",
                customRender: () => React.createElement(AssistantCapabilityEntry, {
                    assistantId: currentAssistant.assistant.id, tab: "apps", dynamic: true, navigateTo,
                }),
            },
        };
        const dynamicMcpAvailable =
            currentAssistant.assistant.assistant_type === 4 ||
            getConfigValue("experimental", "dynamic_mcp_loading_enabled") === "true" ||
            currentAssistant.model_configs.some(config => config.name === "mcp_loading_mode_explicit" && config.value === "true");
        const assistantDynamicEnabled =
            dynamicMcpAvailable &&
            (() => {
                const assistantDynamicRaw = currentAssistant.model_configs.find(
                    (config) => config.name === "dynamic_mcp_loading_enabled"
                )?.value;
                return !["false", "0", "off"].includes(assistantDynamicRaw?.trim().toLowerCase() ?? "");
            })();

        // 智能体助手类型 (assistant_type === 4) 的专用配置
        if (currentAssistant?.assistant.assistant_type === 4) {
            const currentProviderId = String(activeAgentProviderId ?? -1);
            const agentApiType = agentProvider?.api_type ?? "";
            const isCodexProvider = agentApiType === "codex_app_server";
            const isNativeAgentProvider = ["pi", "cursor", "opencode", "kiro", "antigravity"].includes(agentApiType);
            // Legacy ACP providers can launch the official CLI directly. The claude-code-acp adapter uses ACP permissions.
            const usesClaudeCli = usesClaudePermissionMode(agentApiType, providerConfigMap);
            const supportsLaunchArgs = agentApiType !== "cursor";
            const usesLegacyArgs = isCodexProvider || (agentApiType === "acp" && !usesClaudeCli);
            const workspaceHints: Record<string, string> = {
                claude_sdk: "Claude Code 启动时通过 --add-dir 载入这些目录",
                codex_app_server: "Codex 在 workspace-write 模式下将这些目录加入可写范围",
                cursor: "Cursor 从这些目录加载项目上下文、规则和 Skills",
                kiro: "Kiro 在新建或恢复会话时载入这些目录，需要 CLI 支持多工作区",
                antigravity: "Antigravity 在新建或恢复会话时载入这些目录，需要 ACP 程序支持多工作区",
                opencode: "OpenCode 可按绝对路径访问这些目录，读写仍受工具权限控制",
            };
            const workspaceHint = workspaceHints[usesClaudeCli ? "claude_sdk" : agentApiType];
            const selectedAgentModel = agentModelOptions.find(option =>
                option.code === `${currentAssistant.model[0]?.model_code}%%${currentProviderId}`
            ) ?? agentModelOptions.find(option => option.is_default);
            const inheritedClaudeEffort = CLAUDE_EFFORT_LABELS[providerConfigMap.claude_effort || "default"] ?? (providerConfigMap.claude_effort || "CLI 默认");
            const reviewModelConfigured = hasReviewModel(getConfigValue);
            const nativeAgentApprovalFields = buildNativeAgentApprovalFields(
                usesClaudeCli ? "claude_sdk" : agentApiType,
                getAcpConfigValue,
                handleConfigChange,
                reviewModelConfigured,
                () => React.createElement(AutoReviewModelMissingHint),
                agentProvider?.tool_review_mode,
            );

            return [
                {
                    key: "assistantType",
                    config: {
                        type: "static" as const,
                        label: "助手类型",
                        value: "智能体助手",
                    },
                },
                {
                    key: "acp_provider",
                    config: {
                        type: "provider-select" as const,
                        label: "选择提供商",
                        value: currentProviderId,
                        onChange: (value: string | boolean) => {
                            const providerId = String(value);
                            const apiType = agentProviders.find(
                                (provider) => provider.id.toString() === providerId
                            )?.api_type;
                            if (apiType === "antigravity" && providerId !== currentProviderId && getAcpConfigValue("antigravity_effort", "")) {
                                handleConfigChange("antigravity_effort", "", "string");
                            }
                            onAgentProviderChange(providerId, apiType);
                        },
                    },
                },
                ...(isCodexProvider || isNativeAgentProvider || agentApiType === "claude_sdk"
                    ? [
                          {
                              key: "agent_model",
                              config: {
                                  type: "select" as const,
                                  label: "默认模型",
                                  value:
                                      currentAssistant.model[0]?.model_code
                                          ? `${currentAssistant.model[0].model_code}%%${currentProviderId}`
                                          : agentModelOptions.find((option) => option.is_default)?.code ?? "",
                                  options: agentModelOptions.map((option) => ({
                                      value: option.code,
                                      label: option.name,
                                  })),
                                  disabled: agentModelLoading || agentModelOptions.length === 0,
                                  tooltip: agentModelError ?? "读取智能体当前可用模型；默认项复用本机配置",
                                  onChange: (value: string | boolean) => {
                                      const model = agentModelOptions.find((option) => option.code === value);
                                      if (agentApiType === "antigravity" && model?.code !== selectedAgentModel?.code && getAcpConfigValue("antigravity_effort", "")) {
                                          handleConfigChange("antigravity_effort", "", "string");
                                      }
                                      const claudeEffort = getAcpConfigValue("claude_effort", "");
                                      if (agentApiType === "claude_sdk" && model && claudeEffort &&
                                          !model.efforts.includes(claudeEffort)) {
                                          handleConfigChange("claude_effort", "inherit", "string");
                                      }
                                      const effort = model?.default_effort && model.efforts.includes(model.default_effort)
                                          ? model.default_effort
                                          : (model?.efforts[0] ?? "");
                                      onAgentModelChange(String(value), ["claude_sdk", "antigravity"].includes(agentApiType) ? undefined : effort);
                                  },
                              },
                          },
                          ...(agentProvider?.api_type === "antigravity" ? [{
                              key: "antigravity_effort",
                              config: {
                                  type: "custom" as const, label: "默认思考强度",
                                  value: getAcpConfigValue("antigravity_effort", ""),
                                  customRender: () => React.createElement(AntigravityEffortSelect, {
                                      assistantId: currentAssistant.assistant.id, providerId: agentProvider.id,
                                      modelCode: currentAssistant.model[0]?.model_code ?? "",
                                      value: getAcpConfigValue("antigravity_effort", ""),
                                      onChange: (value: string) => handleConfigChange("antigravity_effort", value, "string"),
                                  }),
                              },
                          }] : []),
                          ...(agentApiType === "claude_sdk" ? [{
                              key: "claude_effort",
                              config: {
                                  type: "select" as const,
                                  label: "默认思考强度",
                                  value: getAcpConfigValue("claude_effort", "") || "inherit",
                                  options: [
                                      { value: "inherit", label: `跟随提供商（当前：${inheritedClaudeEffort}）` },
                                      ...(selectedAgentModel?.efforts ?? []).map(value => ({
                                          value,
                                          label: ({ default: "CLI 默认", low: "低", medium: "中", high: "高", xhigh: "极高", max: "最高" } as Record<string, string>)[value] ?? value,
                                      })),
                                  ],
                                  disabled: agentModelLoading || !selectedAgentModel,
                                  onChange: (value: string | boolean) => handleConfigChange("claude_effort", value, "string"),
                              },
                          }] : []),
                          ...(isCodexProvider ? [{
                              key: "reasoning_effort",
                              config: {
                                  type: "select" as const,
                                  label: "默认思考强度",
                                  value: getAcpConfigValue("reasoning_effort", ""),
                                  options: (() => {
                                      const currentModel = currentAssistant.model[0]?.model_code;
                                      return agentModelOptions
                                          .find((option) => option.code.startsWith(`${currentModel}%%`))
                                          ?.efforts.map((effort) => ({ value: effort, label: ({ none: "无", minimal: "最低", low: "低", medium: "中", high: "高", xhigh: "极高", max: "最高" } as Record<string, string>)[effort] ?? effort })) ?? [];
                                  })(),
                                  disabled: agentModelLoading || agentModelOptions.length === 0,
                                  tooltip: agentModelError ?? "默认读取 Codex 当前生效的配置",
                                  onChange: (value: string | boolean) =>
                                      handleConfigChange("reasoning_effort", value, "string"),
                              },
                          }] : []),
                      ]
                    : []),
                ...(!isMobilePlatform ? [{
                    key: "workspace_config",
                    config: {
                        type: "custom" as const,
                        label: "工作区",
                        customRender: () => React.createElement(AssistantWorkspaceFieldDisplay, {
                            key: currentAssistant.assistant.id,
                            assistantId: currentAssistant.assistant.id,
                            agent: {
                                primaryPath: getAcpConfigValue("acp_working_directory", ""),
                                inheritedPath: providerConfigMap.acp_working_directory,
                                onPrimaryChange: (path: string) => handleConfigChange("acp_working_directory", path, "string"),
                                additionalHint: workspaceHint,
                            },
                        }),
                    },
                }] : []),
                {
                    key: "acp_additional_args",
                    config: {
                        label: "附加启动参数",
                        fullWidth: true,
                        ...(supportsLaunchArgs ? {
                            type: "input" as const,
                            value: getAcpConfigValue("acp_additional_args", ""),
                            tooltip: usesLegacyArgs
                                ? "传递给命令行程序的额外参数，空格分隔"
                                : "只填写额外参数，多个参数用空格分隔，含空格的值用引号包裹。保存后在下次启动助手进程时生效。",
                            onChange: (value: string | boolean) =>
                                handleConfigChange("acp_additional_args", value, "string"),
                        } : {
                            type: "static" as const,
                            value: "该类型的助手无法设置附加启动参数",
                            className: "bg-transparent! p-0!",
                        }),
                    },
                },
                {
                    key: "acp_env_vars",
                    config: {
                        type: "custom" as const,
                        label: "环境变量",
                        fullWidth: true,
                        value: getAcpConfigValue("acp_env_vars", ""),
                        tooltip: "启动该智能体助手时覆盖注入的环境变量；支持粘贴 .env 或 JSON",
                        customRender: (field?: { value?: string; onChange?: (value: string) => void }) =>
                            React.createElement(EnvVarEditor, {
                                value: field?.value ?? getAcpConfigValue("acp_env_vars", ""),
                                onChange: (next: string) => {
                                    field?.onChange?.(next);
                                    handleConfigChange("acp_env_vars", next, "string");
                                },
                                format: "dotenv",
                                ariaLabel: "智能体环境变量",
                            }),
                    },
                },
                ...(isCodexProvider ? buildCodexApprovalFields(getAcpConfigValue, handleConfigChange, providerConfigMap) : []),
                ...nativeAgentApprovalFields,
                {
                    key: "dynamic_mcp_loading_enabled",
                    config: {
                        type: "switch" as const,
                        label: "MCP 动态加载",
                        value: assistantDynamicEnabled,
                        tooltip: "开启后按需加载工具；关闭后使用手动选择的 MCP 工具",
                        onChange: (value: string | boolean) => handleConfigChange("dynamic_mcp_loading_enabled", value, "boolean"),
                    },
                },
                ...(assistantDynamicEnabled && !isMobilePlatform ? [dynamicEntry] : []),
                ...(!assistantDynamicEnabled ? [{
                    key: "mcp_config",
                    config: {
                        type: "custom" as const,
                        label: "MCP工具",
                        customRender: () => React.createElement(AssistantMCPFieldDisplay, {
                            assistantId: currentAssistant.assistant.id,
                            onConfigChange: () => {},
                            navigateTo,
                        }),
                    },
                }] : []),
                ...(!isMobilePlatform ? [{
                    key: "skills_config",
                    config: {
                        type: "custom" as const,
                        label: "技能",
                        customRender: () => React.createElement(AssistantSkillsFieldDisplay, {
                            assistantId: currentAssistant.assistant.id,
                            onConfigChange: () => {},
                            navigateTo,
                        }),
                    },
                }] : []),
            ];
        }

        // 去重：同名配置只保留最后一次（避免界面重复渲染同一字段）
        const uniqueModelConfigs = (() => {
            const map = new Map<string, typeof currentAssistant.model_configs[number]>();
            for (const cfg of currentAssistant.model_configs ?? []) {
                map.set(cfg.name, cfg);
            }
            return Array.from(map.values());
        })();

        let baseConfigs: AssistantFormConfig[] = [
            {
                key: "assistantType",
                config: {
                    type: "static" as const,
                    label: assistantTypeCustomLabel.get("assistantType") ?? "助手类型",
                    value: assistantTypeNameMap.get(currentAssistant?.assistant.assistant_type ?? 0) ?? "普通对话助手",
                },
            },
            {
                key: "model",
                config: {
                    type: "model-select" as const,
                    label: assistantTypeCustomLabel.get("model") ?? "模型",
                    value:
                        currentAssistant?.model.length ?? 0 > 0
                            ? `${currentAssistant?.model[0].model_code}%%${currentAssistant?.model[0].provider_id}`
                            : "-1",
                    onChange: handleModelChange,
                },
            },
            ...(uniqueModelConfigs ?? [])
                .filter(
                    (config) =>
                        !assistantTypeHideField.includes(config.name) &&
                        !assistantTypeCustomField.find((field) => field.key === config.name) &&
                        config.name !== "reasoning_effort" &&
                        config.name !== "dynamic_mcp_loading_enabled" &&
                        config.name !== "mcp_loading_mode_explicit" &&
                        config.name !== "use_native_toolcall" &&
                        config.name !== "tool_review_mode"
                )
                .map((config) => ({
                    key: config.name,
                    section: isAssistantExtensionConfig(config.name) ? "extension" as const : undefined,
                    config: {
                        type: config.value_type === "boolean" ? ("checkbox" as const) : ("input" as const),
                        label: assistantTypeCustomLabel.get(config.name) ?? config.name,
                        value: config.value_type === "boolean" ? config.value == "true" : config.value,
                        placeholder: config.name === "temperature" || config.name === "top_p"
                            ? "跟随模型默认值"
                            : undefined,
                        tooltip: assistantTypeCustomTips.get(config.name),
                        onChange: (value: string | boolean) =>
                            handleConfigChange(config.name, value, config.value_type),
                        onBlur: (value: string | boolean) =>
                            handleConfigChange(config.name, value as string, config.value_type),
                    },
                })),
            ...assistantTypeCustomField
                .filter((field) => !assistantTypeHideField.includes(field.key))
                .map((field) => ({
                    key: field.key,
                    section: "extension" as const,
                    config: {
                        ...field.value,
                        type: field.value.type,
                        label: assistantTypeCustomLabel.get(field.key) ?? field.value.label,
                        value: (() => {
                            const config = currentAssistant?.model_configs.find((config) => config.name === field.key);
                            if (field.value.type === "checkbox") {
                                return config?.value === "true";
                            } else if (field.value.type === "static") {
                                return config?.value;
                            } else {
                                return config?.value ?? field.value.value ?? "";
                            }
                        })(),
                        tooltip: assistantTypeCustomTips.get(field.key),
                        onChange: (value: string | boolean) =>
                            handleConfigChange(
                                field.key,
                                value,
                                field.value.type === "checkbox" ? "boolean" : "string"
                            ),
                        onBlur: (value: string | boolean) =>
                            handleConfigChange(
                                field.key,
                                value as string,
                                field.value.type === "checkbox" ? "boolean" : "string"
                            ),
                    },
                })),
        ];

        // reasoning_effort 内置字段
        if (!assistantTypeHideField.includes("reasoning_effort")) {
            const reasoningConfig = currentAssistant?.model_configs.find((c) => c.name === "reasoning_effort");
            baseConfigs.push({
                key: "reasoning_effort",
                config: {
                    type: "select" as const,
                    label: assistantTypeCustomLabel.get("reasoning_effort") ?? "思考强度",
                    value: reasoningConfig?.value || "default",
                    inheritedValue: "default",
                    options: [
                        { value: "default", label: "跟随模型默认值" },
                        { value: "minimal", label: "最低" },
                        { value: "low", label: "低" },
                        { value: "medium", label: "中" },
                        { value: "high", label: "高" },
                        { value: "xhigh", label: "极高" },
                        { value: "max", label: "最高" },
                    ],
                    tooltip: assistantTypeCustomTips.get("reasoning_effort"),
                    onChange: (value: string | boolean) =>
                        handleConfigChange("reasoning_effort", value === "default" ? "" : value, "string"),
                },
            });
        }

        if (dynamicMcpAvailable && !assistantTypeHideField.includes("dynamic_mcp_loading_enabled")) {
            baseConfigs.push({
                key: "dynamic_mcp_loading_enabled",
                config: {
                    type: "switch" as const,
                    label: "MCP 动态加载（实验）",
                    value: assistantDynamicEnabled,
                    tooltip: "开启后采用目录摘要 + 按需加载模式，并隐藏手动 MCP 选择",
                    onChange: (value: string | boolean) =>
                        handleConfigChange("dynamic_mcp_loading_enabled", value, "boolean"),
                },
            });
        }

        // 原生 ToolCall 配置：统一在表单中显示，通过保存按钮持久化
        if (assistantDynamicEnabled || !assistantTypeHideField.includes("mcp_config")) {
            const nativeToolCallValue = currentAssistant?.model_configs?.find(
                (c) => c.name === "use_native_toolcall"
            )?.value === "true";
            baseConfigs.push({
                key: "use_native_toolcall",
                config: {
                    type: "switch" as const,
                    label: "使用原生工具调用",
                    value: nativeToolCallValue,
                    tooltip: "如果模型支持且能力足够，推荐使用原生工具调用以提高准确性",
                    onChange: (value: string | boolean) =>
                        handleConfigChange("use_native_toolcall", value, "boolean"),
                },
            });

            const toolReviewMode = currentAssistant?.model_configs?.find(
                (c) => c.name === "tool_review_mode"
            )?.value === "auto_model"
                ? "auto_model"
                : "off";
            const autoReviewModelConfigured = hasReviewModel(getConfigValue);
            baseConfigs.push({
                key: "tool_review_mode",
                config: {
                    type: "select" as const,
                    label: "审核方式",
                    value: toolReviewMode,
                    options: [
                        { value: "off", label: "人工审核" },
                        { value: "auto_model", label: "模型自动审核" },
                    ],
                    tooltip:
                        "安全的内置操作和已授权的调用直接执行。其他操作按此设置审核。模型自动审核使用「设置 → AI 与自动化」中的默认决策模型。聊天中可为本会话单独切换，从下一次工具审核起生效。",
                    onChange: (value: string | boolean) =>
                        handleConfigChange("tool_review_mode", value, "string"),
                },
            });
            if (toolReviewMode === "auto_model" && !autoReviewModelConfigured) {
                baseConfigs.push({
                    key: "tool_review_model_hint",
                    config: {
                        type: "custom" as const,
                        label: "尚未配置自动审核模型，模型自动审核会转为需要人工确认",
                        customRender: () => React.createElement(AutoReviewModelMissingHint),
                    },
                });
            }
        }

        if (assistantDynamicEnabled && !isMobilePlatform && !assistantTypeHideField.includes("mcp_config")) {
            baseConfigs.push(dynamicEntry);
        }
        if (!assistantTypeHideField.includes("mcp_config") && !assistantDynamicEnabled) {
            baseConfigs.push({
                key: "mcp_config",
                config: {
                    type: "custom" as const,
                    label: "MCP工具",
                    customRender: () => {
                        return React.createElement(AssistantMCPFieldDisplay, {
                            assistantId: currentAssistant?.assistant.id ?? 0,
                            onConfigChange: () => {
                                console.log("MCP configuration changed");
                            },
                            navigateTo: navigateTo,
                        });
                    },
                },
            });
        }

        if (!assistantTypeHideField.includes("skills_config") && (!isMobilePlatform || platform === "android")) {
            baseConfigs.push({
                key: "skills_config",
                config: {
                    type: "custom" as const,
                    label: "技能",
                    customRender: () => {
                        if (platform === "android") {
                            return React.createElement(MobileSkillsManager, { assistantId: currentAssistant?.assistant.id });
                        }
                        return React.createElement(AssistantSkillsFieldDisplay, {
                            assistantId: currentAssistant?.assistant.id ?? 0,
                            onConfigChange: () => {
                                console.log("Skills configuration changed");
                            },
                            navigateTo: navigateTo,
                        });
                    },
                },
            });
        }

        // 工作区配置（信任路径）
        if (!assistantTypeHideField.includes("workspace_config") && !isMobilePlatform) {
            baseConfigs.push({
                key: "workspace_config",
                config: {
                    type: "custom" as const,
                    label: "工作区",
                    tooltip: "配置助手信任的文件路径，避免每次操作都需要确认",
                    customRender: () => {
                        return React.createElement(AssistantWorkspaceFieldDisplay, {
                            key: currentAssistant.assistant.id,
                            assistantId: currentAssistant.assistant.id,
                        });
                    },
                },
            });
        }

        if (!assistantTypeHideField.includes("prompt")) {
            baseConfigs.push({
                key: "prompt",
                config: {
                    type: "textarea" as const,
                    label: assistantTypeCustomLabel.get("prompt") ?? "提示词",
                    className: "h-64",
                    value: currentAssistant?.prompts[0]?.prompt ?? "",
                    onChange: (value: string | boolean) => onPromptChange(value as string),
                    hint: currentAssistant.assistant.id === 1 && React.createElement(Button, {
                        type: "button",
                        variant: "outline",
                        size: "sm",
                        className: "min-h-11",
                        onClick: () => onPromptChange(quickAssistantPrompt.trimEnd()),
                    }, "重置为默认提示词"),
                },
            });
        }

        const pluginGroupCount = new Set(pluginAssistantFormFields.map((field) => field.pluginId)).size;
        const shouldRenderPluginGroups = pluginGroupCount > 1;
        const renderedPluginGroups = new Set<number>();
        const pluginFieldsByPluginId = new Map<
            number,
            Array<
                PluginAssistantFormFieldContribution & {
                    pluginId: number;
                    pluginCode: string;
                    pluginName: string;
                    formKey: string;
                }
            >
        >();

        pluginAssistantFormFields.forEach((field) => {
            const existing = pluginFieldsByPluginId.get(field.pluginId) ?? [];
            existing.push(field);
            pluginFieldsByPluginId.set(field.pluginId, existing);
        });

        pluginAssistantFormFields.forEach((field) => {
            if (shouldRenderPluginGroups && !renderedPluginGroups.has(field.pluginId)) {
                renderedPluginGroups.add(field.pluginId);
                baseConfigs.push({
                    key: `plugin-group::${field.pluginId}`,
                    section: "extension",
                    config: {
                        type: "static" as const,
                        label: "插件扩展",
                        value: field.pluginName || field.pluginCode,
                        className: "border border-dashed border-border bg-muted/40 font-medium text-foreground",
                    },
                });
            }

            const resolvedValue = resolvePluginFieldValue(field);
            const pluginFields = pluginFieldsByPluginId.get(field.pluginId) ?? [];
            const enabledField = pluginFields.find(
                (item) =>
                    item.key === "enabled" &&
                    (item.type === "checkbox" || item.type === "switch")
            );
            const pluginEnabledValue = enabledField
                ? resolvePluginFieldValue(enabledField)
                : true;
            const shouldHideField =
                field.key !== "enabled" &&
                Boolean(enabledField) &&
                pluginEnabledValue !== true &&
                pluginEnabledValue !== "true";

            const fieldType = (
                ["input", "textarea", "select", "checkbox", "switch", "password"].includes(field.type)
                    ? field.type
                    : "input"
            ) as "input" | "textarea" | "select" | "checkbox" | "switch" | "password";

            baseConfigs.push({
                key: field.formKey,
                section: "extension",
                config: {
                    type: fieldType,
                    label: field.label,
                    value: resolvedValue,
                    placeholder: field.placeholder ?? undefined,
                    tooltip: field.tooltip ?? field.description ?? undefined,
                    hidden: shouldHideField,
                    options: field.options?.map((option) => ({
                        value: option.value,
                        label: option.label,
                        tooltip: option.tooltip ?? undefined,
                    })),
                    onChange: (value: string | boolean) => onPluginConfigChange(field.formKey, value),
                    onBlur: (value: string | boolean) => onPluginConfigChange(field.formKey, value),
                },
            });
        });

        return baseConfigs;
    }, [
        currentAssistant,
        assistantTypeNameMap,
        assistantTypeCustomField,
        assistantTypeCustomLabel,
        assistantTypeHideField,
        assistantTypeCustomTips,
        getConfigValue,
        handleConfigChange,
        handleModelChange,
        navigateTo,
        onPromptChange,
        onPluginConfigChange,
        agentModelOptions,
        agentModelLoading,
        agentModelError,
        onAgentProviderChange,
        onAgentModelChange,
        resolvePluginFieldValue,
        pluginAssistantConfigValues,
        pluginAssistantFormFields,
        getAcpConfigValue,
        isMobilePlatform,
        platform,
        providerConfigMap,
        activeAgentProviderId,
        agentProvider,
        agentProviders,
    ]);

    return { formConfig, agentProvider };
};
