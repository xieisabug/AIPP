import { useState, useEffect, useMemo } from "react";
import { AssistantType } from "@/types/assistant";

export const useAssistantTypePlugin = (pluginList: any[]) => {
    // 插件实例
    const [assistantTypePluginMap, setAssistantTypePluginMap] = useState<Map<number, AippAssistantTypePlugin>>(
        new Map()
    );

    // 插件名称
    const [assistantTypeNameMap, setAssistantTypeNameMap] = useState<Map<number, string>>(new Map<number, string>());

    // 插件自定义字段
    const [assistantTypeCustomField, setAssistantTypeCustomField] = useState<
        Array<{ key: string; value: Record<string, any> }>
    >([]);

    // 插件自定义label
    const [assistantTypeCustomLabel, setAssistantTypeCustomLabel] = useState<Map<string, string>>(
        new Map<string, string>()
    );

    // 插件自定义tips
    const [assistantTypeCustomTips, setAssistantTypeCustomTips] = useState<Map<string, string>>(
        new Map<string, string>()
    );

    // 插件隐藏字段
    const [assistantTypeHideField, setAssistantTypeHideField] = useState<Array<string>>([]);

    // 助手类型
    const [assistantTypes, setAssistantTypes] = useState<AssistantType[]>([
        { code: 0, name: "普通对话助手" },
        { code: 4, name: "智能体助手" },
    ]);

    // 使用 useMemo 缓存 assistantTypeApi
    const assistantTypeApi: AssistantTypeApi = useMemo(
        () => ({
            typeRegist: (_: number, code: number, label: string, pluginInstance: AippAssistantTypePlugin) => {
                // 检查是否已存在相同的 code
                setAssistantTypes((prev) => {
                    if (!prev.some((type) => type.code === code)) {
                        return [...prev, { code: code, name: label }];
                    } else {
                        return prev;
                    }
                });

                setAssistantTypePluginMap((prev) => {
                    const newMap = new Map(prev);
                    newMap.set(code, pluginInstance);
                    return newMap;
                });
                setAssistantTypeNameMap((prev) => {
                    const newMap = new Map(prev);
                    newMap.set(code, label);
                    return newMap;
                });
            },
            subTaskRegist: async (_options: SubTaskRegistOptions) => {
                // Feature removed
            },
            markdownRemarkRegist: (_: any) => { },
            changeFieldLabel: (fieldName: string, label: string) => {
                setAssistantTypeCustomLabel((prev) => {
                    const newMap = new Map(prev);
                    newMap.set(fieldName, label);
                    return newMap;
                });
            },
            addField: (options: AddFieldOptions) => {
                const { fieldName, label, type, fieldConfig } = options;
                setAssistantTypeCustomField((prev) => {
                    const newField = {
                        key: fieldName,
                        value: Object.assign(
                            {
                                type: type,
                                label: label,
                                value: "",
                            },
                            fieldConfig
                        ),
                    };
                    return [...prev, newField];
                });
            },
            hideField: (fieldName: string) => {
                setAssistantTypeHideField((prev) => {
                    return [...prev, fieldName];
                });
            },
            addFieldTips: (fieldName: string, tips: string) => {
                setAssistantTypeCustomTips((prev) => {
                    const newMap = new Map(prev);
                    newMap.set(fieldName, tips);
                    return newMap;
                });
            },
            runLogic: (_: (assistantRunApi: AssistantRunApi) => void) => { },
            forceFieldValue: function (_: string, __: string): void { },
        }),
        []
    );

    // 给默认的字段增加Label和Tips
    useEffect(() => {
        assistantTypeApi.changeFieldLabel("max_tokens", "最大输出词元数");
        assistantTypeApi.changeFieldLabel("temperature", "温度");
        assistantTypeApi.changeFieldLabel("top_p", "核采样概率");
        assistantTypeApi.changeFieldLabel("stream", "流式输出");
        assistantTypeApi.changeFieldLabel("reasoning_effort", "思考强度");
        assistantTypeApi.addFieldTips("max_tokens", "最大输出词元数，影响回复的长度");
        assistantTypeApi.addFieldTips("temperature", "控制生成的随机性，越高越随机");
        assistantTypeApi.addFieldTips("top_p", "控制生成的多样性，越高越多样");
        assistantTypeApi.addFieldTips("stream", "开启后，回复内容会随生成进度逐步显示。关闭后，等待完整回复生成再显示。");
        assistantTypeApi.addFieldTips("reasoning_effort", "支持的强度因模型而异。选择「跟随模型默认值」时，助手不指定思考强度。");
        assistantTypeApi.hideField("use_native_toolcall");
    }, [assistantTypeApi]);

    // 加载助手类型的插件
    useEffect(() => {
        pluginList
            .filter((plugin: any) => plugin.pluginType.includes("assistantType"))
            .forEach((plugin: any) => {
                // 为每个插件创建一个包含插件ID的assistantTypeApi
                const pluginAwareApi = {
                    ...assistantTypeApi,
                    subTaskRegist: async (_options: SubTaskRegistOptions) => {
                        // Feature removed
                    }
                };
                plugin?.instance?.onAssistantTypeInit(pluginAwareApi);
            });
    }, [pluginList, assistantTypeApi]);

    return {
        assistantTypes,
        assistantTypePluginMap,
        assistantTypeNameMap,
        assistantTypeCustomField,
        setAssistantTypeCustomField,
        assistantTypeCustomLabel,
        assistantTypeCustomTips,
        assistantTypeHideField,
        assistantTypeApi,
    };
};
