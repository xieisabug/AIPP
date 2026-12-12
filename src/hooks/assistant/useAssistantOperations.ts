import { useState, useCallback, useEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { AssistantDetail, AssistantListItem } from "@/data/Assistant";
import { migrateLegacyContactOrder } from "@/services/contactOrder";

export const useAssistantOperations = () => {
    const [assistants, setAssistants] = useState<AssistantListItem[]>([]);
    const [currentAssistant, setCurrentAssistant] = useState<AssistantDetail | null>(null);

    // 仅在本页复用最近的数据库快照和在途请求，不把编辑中的对象写回缓存。
    const details = useRef(new Map<number, { read: Promise<AssistantDetail>; expires: number }>());
    const invalidateDetails = useCallback(() => details.current.clear(), []);
    useEffect(() => {
        window.addEventListener("blur", invalidateDetails);
        return () => window.removeEventListener("blur", invalidateDetails);
    }, [invalidateDetails]);

    const saveAssistant = useCallback(async (assistant: AssistantDetail) => {
        await invoke<void>("save_assistant", { assistantDetail: assistant });
        details.current.delete(assistant.assistant.id);
    }, []);

    // 复制助手
    const copyAssistant = useCallback(() => {
        if (!currentAssistant) return Promise.reject("No current assistant");

        return invoke<AssistantDetail>("copy_assistant", {
            assistantId: currentAssistant.assistant.id,
        })
            .then((assistantDetail: AssistantDetail) => {
                setAssistants((prev) => [
                    ...prev,
                    {
                        id: assistantDetail.assistant.id,
                        name: assistantDetail.assistant.name,
                        assistant_type: assistantDetail.assistant.assistant_type,
                    },
                ]);
                toast.success("复制助手成功");
                return assistantDetail;
            })
            .catch((error) => {
                toast.error("复制助手失败: " + error);
                throw error;
            });
    }, [currentAssistant]);

    // 删除助手
    const deleteAssistant = useCallback(() => {
        if (!currentAssistant) return Promise.reject("No current assistant");

        return invoke("delete_assistant", {
            assistantId: currentAssistant.assistant.id,
        })
            .then(() => {
                details.current.delete(currentAssistant.assistant.id);
                const newAssistants = assistants.filter(
                    (assistant) => assistant.id !== currentAssistant.assistant.id,
                );
                setAssistants(newAssistants);
                if (newAssistants.length > 0) {
                    // 选择第一个助手，这里需要外部处理
                    return { assistants: newAssistants, shouldSelectFirst: true };
                } else {
                    setCurrentAssistant(null);
                    return { assistants: newAssistants, shouldSelectFirst: false };
                }
            })
            .then((result) => {
                toast.success("删除助手成功");
                return result;
            })
            .catch((error) => {
                toast.error("删除助手失败: " + error);
                throw error;
            });
    }, [currentAssistant, assistants]);

    // 获取助手列表
    const loadAssistants = useCallback(async (isCurrent: () => boolean = () => true) => {
        await migrateLegacyContactOrder().catch(error => toast.error(`迁移助手顺序失败：${String(error)}`));
        if (!isCurrent()) return [];
        return invoke<Array<AssistantListItem>>("get_assistants")
            .then((assistantList) => {
                if (isCurrent()) setAssistants(assistantList);
                return assistantList;
            })
            .catch((error) => {
                toast.error("获取助手列表失败: " + error);
                throw error;
            });
    }, []);

    const loadAssistantDetail = useCallback((assistantId: number) => {
        const cache = details.current;
        const existing = cache.get(assistantId);
        if (existing && existing.expires > Date.now()) return existing.read;
        cache.delete(assistantId);
        const read = invoke<AssistantDetail>("get_assistant", { assistantId });
        cache.set(assistantId, { read, expires: Date.now() + 30_000 });
        if (cache.size > 8) cache.delete(cache.keys().next().value!);
        void read.catch(() => {
            if (cache.get(assistantId)?.read === read) cache.delete(assistantId);
        });
        return read;
    }, []);

    // 分享助手
    const shareAssistant = useCallback(() => {
        if (!currentAssistant) return Promise.reject("No current assistant");

        return invoke<string>('export_assistant', { 
            assistantId: currentAssistant.assistant.id 
        }).catch((error) => {
            toast.error('分享失败: ' + error);
            throw error;
        });
    }, [currentAssistant]);

    // 导入助手
    const importAssistant = useCallback(async (
        shareCode: string, 
        _password?: string, 
        newName?: string
    ): Promise<void> => {
        await invoke('import_assistant', {
            shareCode,
            newName
        });
    }, []);

    // 更新助手信息
    const updateAssistantInfo = useCallback(
        (updatedAssistant: AssistantDetail) => {
            details.current.delete(updatedAssistant.assistant.id);
            setCurrentAssistant(updatedAssistant);
            const index = assistants.findIndex(
                (assistant) => assistant.id === updatedAssistant.assistant.id,
            );
            if (index >= 0) {
                const newAssistants = [...assistants];
                newAssistants[index] = {
                    id: updatedAssistant.assistant.id,
                    name: updatedAssistant.assistant.name,
                    assistant_type: updatedAssistant.assistant.assistant_type,
                };
                setAssistants(newAssistants);
            }
        },
        [assistants],
    );

    // 添加新助手
    const addAssistant = useCallback((assistantDetail: AssistantDetail) => {
        // 新增助手时列表刷新事件可能已先把它加进来，按 id 去重
        setAssistants((prev) => [
            ...prev.filter((assistant) => assistant.id !== assistantDetail.assistant.id),
            {
                id: assistantDetail.assistant.id,
                name: assistantDetail.assistant.name,
                assistant_type: assistantDetail.assistant.assistant_type,
            },
        ]);
    }, []);

    return {
        assistants,
        currentAssistant,
        setAssistants,
        setCurrentAssistant,
        saveAssistant,
        copyAssistant,
        deleteAssistant,
        loadAssistants,
        loadAssistantDetail,
        invalidateDetails,
        shareAssistant,
        importAssistant,
        updateAssistantInfo,
        addAssistant,
    };
};
