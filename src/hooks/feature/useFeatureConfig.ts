import { useDataRefresh } from "@/hooks/useDataRefresh";
import { useState, useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { getErrorMessage } from "@/utils/error";

export type FeatureConfig = Map<string, Map<string, string>>;

interface FeatureConfigListItem {
    id: number;
    feature_code: string;
    key: string;
    value: string;
}

// 同一轮渲染的多个组件会同时读取全量配置。只合并本轮同步发起的请求，
// 不缓存结果，后续的保存和刷新仍读取最新值。
let featureRead: Promise<FeatureConfigListItem[]> | undefined;
function readFeatureRows() {
    if (!featureRead) {
        featureRead = invoke<FeatureConfigListItem[]>("get_all_feature_config");
        queueMicrotask(() => { featureRead = undefined; });
    }
    return featureRead;
}

export const useFeatureConfig = () => {
    const [featureConfig, setFeatureConfig] = useState<FeatureConfig>(new Map());
    const [loading, setLoading] = useState(true);
    const [loadFailed, setLoadFailed] = useState(false);

    // 加载功能配置
    const loadFeatureConfig = useCallback((isCurrent: () => boolean = () => true) => {
        setLoading(true);
        setLoadFailed(false);
        return readFeatureRows()
            .then((feature_config_list) => {
                const newFeatureConfig = new Map<string, Map<string, string>>();
                for (let feature_config of feature_config_list) {
                    let feature_code = feature_config.feature_code;
                    let key = feature_config.key;
                    let value = feature_config.value;
                    if (!newFeatureConfig.has(feature_code)) {
                        newFeatureConfig.set(feature_code, new Map());
                    }
                    newFeatureConfig.get(feature_code)?.set(key, value);
                }
                if (isCurrent()) setFeatureConfig(newFeatureConfig);
                return newFeatureConfig;
            })
            .catch((e) => {
                if (isCurrent()) {
                    setLoadFailed(true);
                    toast.error("获取配置失败: " + getErrorMessage(e));
                }
                throw e;
            })
            .finally(() => {
                if (isCurrent()) setLoading(false);
            });
    }, []);

    // 保存功能配置
    const saveFeatureConfig = useCallback((featureCode: string, config: Record<string, any>, partial = false) => {
        // Send both camelCase and snake_case for compatibility with Rust command arg names
        return invoke("save_feature_config", {
            featureCode,
            feature_code: featureCode,
            config,
            partial,
        }).then(() => {
            // 重新加载配置
            return loadFeatureConfig();
        });
    }, [loadFeatureConfig]);

    // 获取特定功能的配置
    const getConfigByFeature = useCallback((featureCode: string) => {
        return featureConfig.get(featureCode) || new Map();
    }, [featureConfig]);

    // 获取特定功能的特定配置项
    const getConfigValue = useCallback((featureCode: string, key: string, defaultValue: string = "") => {
        return featureConfig.get(featureCode)?.get(key) || defaultValue;
    }, [featureConfig]);

    const retry = useDataRefresh({
        events: ["feature_config_changed"],
        initial: true,
        refresh: async (isCurrent) => { await loadFeatureConfig(isCurrent); },
    });

    return {
        featureConfig,
        loading,
        loadFailed,
        retry,
        loadFeatureConfig,
        saveFeatureConfig,
        getConfigByFeature,
        getConfigValue,
    };
};
