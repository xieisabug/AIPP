import { useCallback, useEffect, useMemo, useRef, useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { toast } from "sonner";
import {
    captureMobilePhoto,
    fileErrorMessage,
    isAndroid,
    mobileFileAction,
    type ImportedMobileFile,
} from "@/services/mobileFileService";
import {
    MOBILE_IMPORT_CANCEL_EVENT,
    MOBILE_IMPORT_START_EVENT,
    cleanupImportedMobileFile,
    type MobileImportCancelDetail,
    type MobileImportStartDetail,
    type PendingMobileImportItem,
} from "@/services/mobileNativeService";
import {
    AddAttachmentResponse,
    AttachmentType,
    FileInfo,
    type PendingAttachment,
} from "../data/Conversation";

import { createFileDraft } from "./composerDraft";

type FileSelectCallback = (files: FileInfo[]) => void;

const useFileManagement = (onFileSelect?: FileSelectCallback, sharedDraft?: ReturnType<typeof createFileDraft>) => {
    const draft = useMemo(() => sharedDraft ?? createFileDraft(), [sharedDraft]);
    const composerAttachments = useSyncExternalStore(draft.attachments.subscribe, draft.attachments.get);
    const setFileInfoList = draft.attachments.set;
    const awaitingNativePickRef = useRef(false);
    const fileInfoList = useMemo(() => composerAttachments?.filter((file): file is FileInfo => !("pending" in file)) ?? null, [composerAttachments]);
    useEffect(() => {
        // A Butler draft owns its imports until they finish, even while its chat is closed.
        if (sharedDraft) return;
        return () => {
            draft.activeImports.clear();
            draft.pendingBatches.clear();
            draft.revision++;
        };
    }, [draft, sharedDraft]);

    const clearFileInfoList = useCallback(() => {
        draft.revision++;
        draft.editedSinceRestore = true;
        draft.activeImports.clear();
        draft.pendingBatches.clear();
        setFileInfoList(null);
    }, [draft, setFileInfoList]);

    const getOfficeAttachmentTypeByName = useCallback((nameOrMime: string): AttachmentType | null => {
        const lower = nameOrMime.toLowerCase();
        if (lower.endsWith(".docx") || lower.includes("wordprocessingml.document")) {
            return AttachmentType.Word;
        }
        if (lower.endsWith(".xlsx") || lower.includes("spreadsheetml.sheet")) {
            return AttachmentType.Excel;
        }
        if (lower.endsWith(".pptx") || lower.includes("presentationml.presentation")) {
            return AttachmentType.PowerPoint;
        }
        return null;
    }, []);

    const getAttachmentType = useCallback((mime: string, name: string) =>
        getOfficeAttachmentTypeByName(name) ?? getOfficeAttachmentTypeByName(mime) ??
        (mime.startsWith("image/") ? AttachmentType.Image : mime === "application/pdf" ? AttachmentType.PDF :
            mime.startsWith("text/") ? AttachmentType.Text : AttachmentType.File), [getOfficeAttachmentTypeByName]);

    const removePendingIds = useCallback((ids: number[]) => {
        if (!ids.length) return;
        const removeSet = new Set(ids);
        for (const id of ids) draft.activeImports.delete(id);
        setFileInfoList((current) => {
            if (!current) return null;
            const next = current.filter((item) => !removeSet.has(item.id));
            return next.length ? next : null;
        });
    }, [draft, setFileInfoList]);

    const beginMobilePendingBatch = useCallback(
        (batchId: string, items: PendingMobileImportItem[]) => {
            if (!batchId || !items.length || draft.pendingBatches.has(batchId)) return;
            const currentCount = draft.attachments.get()?.length ?? 0;
            const remainingSlots = Math.max(0, 10 - currentCount);
            if (remainingSlots <= 0) return;

            const placeholders: PendingAttachment[] = items.slice(0, remainingSlots).map((item) => ({
                id: draft.nextPendingId--,
                name: item.name || "附件",
                type: getAttachmentType(item.mime ?? "", item.name || "附件"),
                pending: true,
            }));
            const ids = placeholders.map((item) => item.id);
            for (const id of ids) draft.activeImports.add(id);
            draft.pendingBatches.set(batchId, ids);
            draft.editedSinceRestore = true;
            setFileInfoList((current) => [...(current ?? []), ...placeholders]);
        },
        [draft, getAttachmentType, setFileInfoList],
    );

    const cancelMobilePendingBatch = useCallback(
        (batchId: string) => {
            const ids = draft.pendingBatches.get(batchId);
            if (!ids) return;
            draft.pendingBatches.delete(batchId);
            removePendingIds(ids);
        },
        [draft, removePendingIds],
    );

    // Immediately show loading placeholders when Android picker/camera returns RESULT_OK.
    useEffect(() => {
        const onStart = (event: Event) => {
            if (!awaitingNativePickRef.current) return;
            const detail = (event as CustomEvent<MobileImportStartDetail>).detail;
            if (!detail?.batchId || !Array.isArray(detail.items) || !detail.items.length) return;
            beginMobilePendingBatch(detail.batchId, detail.items);
        };
        const onCancel = (event: Event) => {
            const detail = (event as CustomEvent<MobileImportCancelDetail>).detail;
            if (!detail?.batchId) return;
            cancelMobilePendingBatch(detail.batchId);
        };
        window.addEventListener(MOBILE_IMPORT_START_EVENT, onStart);
        window.addEventListener(MOBILE_IMPORT_CANCEL_EVENT, onCancel);
        return () => {
            window.removeEventListener(MOBILE_IMPORT_START_EVENT, onStart);
            window.removeEventListener(MOBILE_IMPORT_CANCEL_EVENT, onCancel);
        };
    }, [beginMobilePendingBatch, cancelMobilePendingBatch]);

    const processFiles = useCallback(
        async (files: File[]) => {
            if (!files.length) return;
            const placeholders = files.map((file): PendingAttachment => ({
                id: draft.nextPendingId--, name: file.name,
                type: getAttachmentType(file.type, file.name), pending: true,
            }));
            const imports = draft.activeImports;
            for (const item of placeholders) imports.add(item.id);
            draft.editedSinceRestore = true;
            setFileInfoList(current => [...(current ?? []), ...placeholders]);

            const registerFile = async (file: File, placeholder: PendingAttachment): Promise<FileInfo | undefined> => {
                if (!imports.has(placeholder.id)) return;
                const path = (file as File & { path?: string }).path;
                let dataUrl: string | undefined;
                if (!path) {
                    dataUrl = await new Promise<string>((resolve, reject) => {
                        const reader = new FileReader();
                        reader.onerror = () => reject(reader.error);
                        reader.onload = () => resolve(String(reader.result));
                        reader.readAsDataURL(file);
                    });
                }
                if (!imports.has(placeholder.id)) return;
                const res = await invoke<AddAttachmentResponse>("add_attachment",
                    path ? { fileUrl: path } : { fileName: file.name, fileDataUrl: dataUrl });
                if (res.attachment_id <= 0) throw new Error("附件登记未返回有效 ID");
                const registered = { id: res.attachment_id, name: file.name, path: res.path ?? path ?? file.name,
                    type: res.attachment_type ?? placeholder.type,
                    thumbnail: res.thumbnail ?? (file.type.startsWith("image/") ? dataUrl : undefined) };
                if (!imports.delete(placeholder.id)) return;
                setFileInfoList(current => current?.map(item => item.id === placeholder.id ? registered : item) ?? null);
                return registered;
            };

            try {
                const exceedsMobileLimit = files.length > 10 || files.some(file => file.size > 20 * 1024 * 1024)
                    || files.reduce((total, file) => total + file.size, 0) > 50 * 1024 * 1024;
                if (exceedsMobileLimit && await isAndroid()) {
                    toast.error("附件超过移动端限制：最多 10 个、单文件 20 MiB、总计 50 MiB");
                    return;
                }
                const results = await Promise.all(files.map(async (file, index) => {
                    const placeholder = placeholders[index];
                    try {
                        return await registerFile(file, placeholder);
                    } catch (error) {
                        if (imports.delete(placeholder.id)) {
                            setFileInfoList(current => current?.filter(item => item.id !== placeholder.id) ?? null);
                            toast.error(`添加附件 ${file.name} 失败：${fileErrorMessage(error)}`);
                        }
                    }
                }));
                onFileSelect?.(results.filter(file => file !== undefined));
            } catch (error) {
                toast.error("文件处理失败: " + fileErrorMessage(error));
            } finally {
                const remaining = new Set(placeholders.filter(item => imports.delete(item.id)).map(item => item.id));
                if (remaining.size) setFileInfoList(current => current?.filter(item => !remaining.has(item.id)) ?? null);
            }
        },
        [draft, setFileInfoList, getAttachmentType, onFileSelect],
    );

    const addLocalPaths = useCallback(async (paths: string[]) => {
        if (!paths.length) return;
        const revision = draft.revision;
        const placeholders: PendingAttachment[] = paths.map((path) => {
            const name = path.split(/[\\/]/).pop() || path;
            return {
                id: draft.nextPendingId--,
                name,
                type: getAttachmentType("", name),
                pending: true,
            };
        });
        const imports = draft.activeImports;
        for (const placeholder of placeholders) imports.add(placeholder.id);
        draft.editedSinceRestore = true;
        setFileInfoList((prev) => [...(prev ?? []), ...placeholders]);

        try {
            const results = await Promise.all(paths.map(async (path, index) => {
                const placeholder = placeholders[index];
                if (!imports.has(placeholder.id)) return undefined;
                try {
                    const result = await invoke<AddAttachmentResponse>("add_attachment", { fileUrl: path });
                    if (result.attachment_id <= 0) throw new Error("附件登记未返回有效 ID");
                    const registered: FileInfo = {
                        id: result.attachment_id,
                        name: placeholder.name,
                        path,
                        thumbnail: result.thumbnail,
                        type: result.attachment_type ?? placeholder.type,
                    };
                    if (revision !== draft.revision || !imports.delete(placeholder.id)) {
                        return undefined;
                    }
                    setFileInfoList((current) =>
                        current?.map((item) => (item.id === placeholder.id ? registered : item)) ?? null,
                    );
                    return registered;
                } catch (error) {
                    if (imports.delete(placeholder.id)) {
                        setFileInfoList((current) => {
                            const next = current?.filter((item) => item.id !== placeholder.id) ?? [];
                            return next.length ? next : null;
                        });
                        toast.error("文件上传失败: " + fileErrorMessage(error));
                    }
                    return undefined;
                }
            }));
            const newFiles = results.filter((item): item is FileInfo => item !== undefined);
            if (revision === draft.revision && newFiles.length && onFileSelect) {
                onFileSelect(newFiles);
            }
        } finally {
            const remaining = placeholders.filter((item) => imports.has(item.id)).map((item) => item.id);
            removePendingIds(remaining);
        }
    }, [draft, setFileInfoList, getAttachmentType, onFileSelect, removePendingIds]);

    const registerImportedMobileFiles = useCallback(
        async (
            imported: ImportedMobileFile[],
            expectedRevision?: number,
            batchId?: string,
        ): Promise<FileInfo[]> => {
            const preAllocated = batchId ? draft.pendingBatches.get(batchId) : undefined;
            if (batchId) {
                draft.pendingBatches.delete(batchId);
            }
            const livePreAllocated = (preAllocated ?? []).filter((id) => draft.activeImports.has(id));
            const stalePreAllocated = (preAllocated ?? []).filter((id) => !draft.activeImports.has(id));
            if (stalePreAllocated.length) {
                removePendingIds(stalePreAllocated);
            }

            if (!imported.length) {
                if (livePreAllocated.length) removePendingIds(livePreAllocated);
                return [];
            }

            const totalItems = draft.attachments.get()?.length ?? 0;
            const otherCount = Math.max(0, totalItems - livePreAllocated.length);
            const remainingSlots = Math.max(0, 10 - otherCount);
            if (remainingSlots <= 0) {
                if (livePreAllocated.length) removePendingIds(livePreAllocated);
                toast.error("附件数量已达移动端上限（最多 10 个），已保留原有草稿附件");
                for (const file of imported) {
                    void cleanupImportedMobileFile(file.path);
                }
                return [];
            }

            const accepted = imported.slice(0, remainingSlots);
            const overflow = imported.slice(remainingSlots);
            if (overflow.length > 0) {
                toast.error(`最多支持 10 个附件，已跳过超出的 ${overflow.length} 个文件`);
                for (const file of overflow) {
                    void cleanupImportedMobileFile(file.path);
                }
            }

            // Drop any surplus pre-allocated placeholders (e.g., when some files failed native copy).
            if (livePreAllocated.length > accepted.length) {
                removePendingIds(livePreAllocated.slice(accepted.length));
            }

            const extraPlaceholders: PendingAttachment[] = [];
            const assignedIds: number[] = accepted.map((file, index) => {
                if (index < livePreAllocated.length) {
                    return livePreAllocated[index];
                }
                const placeholder: PendingAttachment = {
                    id: draft.nextPendingId--,
                    name: file.name,
                    type: getAttachmentType(file.mime, file.name),
                    pending: true,
                };
                draft.activeImports.add(placeholder.id);
                extraPlaceholders.push(placeholder);
                return placeholder.id;
            });

            if (extraPlaceholders.length) {
                draft.editedSinceRestore = true;
                setFileInfoList((current) => [...(current ?? []), ...extraPlaceholders]);
            }

            // Sync resolved file names/types onto pre-allocated placeholders immediately.
            if (livePreAllocated.length > 0) {
                const updates = new Map<number, { name: string; type: AttachmentType }>();
                accepted.forEach((file, index) => {
                    if (index < livePreAllocated.length) {
                        updates.set(livePreAllocated[index], {
                            name: file.name,
                            type: getAttachmentType(file.mime, file.name),
                        });
                    }
                });
                if (updates.size > 0) {
                    setFileInfoList((current) =>
                        current?.map((item) => {
                            const patch = updates.get(item.id);
                            return patch && "pending" in item ? { ...item, ...patch } : item;
                        }) ?? null,
                    );
                }
            }

            const imports = draft.activeImports;
            const results = await Promise.all(
                accepted.map(async (file, index): Promise<FileInfo | undefined> => {
                    const placeholderId = assignedIds[index];
                    if (
                        (expectedRevision !== undefined && expectedRevision !== draft.revision) ||
                        !imports.has(placeholderId)
                    ) {
                        void cleanupImportedMobileFile(file.path);
                        removePendingIds([placeholderId]);
                        return undefined;
                    }
                    try {
                        const res = await invoke<AddAttachmentResponse>("add_attachment", { fileUrl: file.path });
                        if (res.attachment_id <= 0) throw new Error("附件登记未返回有效 ID");
                        const registered: FileInfo = {
                            id: res.attachment_id,
                            name: file.name,
                            path: file.path,
                            type: res.attachment_type ?? getAttachmentType(file.mime, file.name),
                            thumbnail: file.thumbnail ?? res.thumbnail,
                        };
                        if (
                            (expectedRevision !== undefined && expectedRevision !== draft.revision) ||
                            !imports.delete(placeholderId)
                        ) {
                            void cleanupImportedMobileFile(file.path);
                            return undefined;
                        }
                        draft.editedSinceRestore = true;
                        setFileInfoList((current) =>
                            current?.map((item) => (item.id === placeholderId ? registered : item)) ?? null,
                        );
                        return registered;
                    } catch (error) {
                        void cleanupImportedMobileFile(file.path);
                        if (imports.delete(placeholderId)) {
                            setFileInfoList((current) => {
                                const next = current?.filter((item) => item.id !== placeholderId) ?? [];
                                return next.length ? next : null;
                            });
                            toast.error(`附件 ${file.name} 登记失败: ${fileErrorMessage(error)}`);
                        }
                        return undefined;
                    }
                }),
            );

            const newFiles = results.filter((item): item is FileInfo => item !== undefined);
            if (
                (expectedRevision === undefined || expectedRevision === draft.revision) &&
                newFiles.length
            ) {
                onFileSelect?.(newFiles);
            }
            return newFiles;
        },
        [draft, setFileInfoList, onFileSelect, getAttachmentType, removePendingIds],
    );

    const handleChooseFile = useCallback(async () => {
        const revision = draft.revision;
        console.log("trigger handleChooseFile");

        try {
            if (await isAndroid()) {
                awaitingNativePickRef.current = true;
                let result;
                try {
                    result = await mobileFileAction("pick");
                } finally {
                    awaitingNativePickRef.current = false;
                }
                if (result.status === "cancelled" || revision !== draft.revision) {
                    if (result.batchId) cancelMobilePendingBatch(result.batchId);
                    return;
                }
                result.errors?.forEach((error) => toast.error(`文件导入失败: ${error}`));
                await registerImportedMobileFiles(result.files ?? [], revision, result.batchId);
                return;
            }
            const selected = await open({
                multiple: true,
            });

            if (selected && revision === draft.revision) await addLocalPaths(Array.isArray(selected) ? selected : [selected]);
        } catch (error) {
            awaitingNativePickRef.current = false;
            toast.error("文件选择失败: " + fileErrorMessage(error));
        }
    }, [draft, registerImportedMobileFiles, cancelMobilePendingBatch, addLocalPaths]);

    const handleCapturePhoto = useCallback(async () => {
        const revision = draft.revision;
        try {
            if (!(await isAndroid())) {
                return;
            }
            awaitingNativePickRef.current = true;
            let result;
            try {
                result = await captureMobilePhoto();
            } finally {
                awaitingNativePickRef.current = false;
            }
            if (result.status === "cancelled" || revision !== draft.revision) {
                if (result.batchId) cancelMobilePendingBatch(result.batchId);
                if (revision !== draft.revision) {
                    for (const file of result.files ?? []) {
                        void cleanupImportedMobileFile(file.path);
                    }
                }
                return;
            }
            if (result.status === "error") {
                if (result.batchId) cancelMobilePendingBatch(result.batchId);
                toast.error(result.message || "拍照失败，请改用「从文件选择」添加图片");
                return;
            }
            result.errors?.forEach((error) => toast.error(`照片导入失败: ${error}`));
            await registerImportedMobileFiles(result.files ?? [], revision, result.batchId);
        } catch (error) {
            awaitingNativePickRef.current = false;
            toast.error("拍照添加图片失败: " + fileErrorMessage(error));
        }
    }, [draft, registerImportedMobileFiles, cancelMobilePendingBatch]);

    const handleDeleteFile = useCallback((fileId: number) => {
        draft.editedSinceRestore = true;
        draft.activeImports.delete(fileId);
        setFileInfoList((prevList) => {
            if (!prevList) return null;
            const next = prevList.filter((file) => file.id !== fileId);
            return next.length ? next : null;
        });
    }, [draft, setFileInfoList]);

    const handlePaste = useCallback(
        async (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
            if (e.clipboardData.files.length > 0) {
                e.preventDefault(); // Prevent default paste behavior
                const files = Array.from(e.clipboardData.files);
                await processFiles(files);
            }
        },
        [processFiles],
    );

    const handleDropFiles = useCallback(
        (files: File[]) => {
            void processFiles(files);
        },
        [processFiles],
    );

    const restoreFiles = useCallback((files: FileInfo[]) => {
        draft.revision++;
        draft.editedSinceRestore = false;
        draft.activeImports.clear();
        draft.pendingBatches.clear();
        setFileInfoList(files.length ? files : null);
    }, [draft, setFileInfoList]);

    // 发送失败时放回这次带走的附件；期间用户又选了新附件就保留新的，和文字的「输入框空着才放回」一致。
    const returnFiles = useCallback((files: FileInfo[]) => {
        if (files.length) setFileInfoList(current => current?.length ? current : files);
    }, [setFileInfoList]);

    // Draft reads can resolve after the picker, paste or removal action. A newer
    // user selection (even an empty one) wins over the stored attachment list.
    const restoreDraftFiles = useCallback((files: FileInfo[]) => {
        if (!draft.editedSinceRestore) setFileInfoList(files.length ? files : null);
    }, [draft, setFileInfoList]);

    return {
        composerAttachments,
        fileInfoList,
        clearFileInfoList,
        restoreFiles,
        returnFiles,
        restoreDraftFiles,
        beginMobilePendingBatch,
        cancelMobilePendingBatch,
        handleChooseFile,
        handleCapturePhoto,
        registerImportedMobileFiles,
        handleDeleteFile,
        handlePaste,
        handleDropFiles,
        addLocalPaths,
    };
};

export default useFileManagement;
