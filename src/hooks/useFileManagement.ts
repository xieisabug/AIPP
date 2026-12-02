import { useCallback, useEffect, useMemo, useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { toast } from "sonner";
import { isAndroid, mobileFileAction, fileErrorMessage } from "@/services/mobileFileService";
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
    const fileInfoList = useMemo(() => composerAttachments?.filter((file): file is FileInfo => !("pending" in file)) ?? null, [composerAttachments]);
    useEffect(() => {
        // A Butler draft owns its imports until they finish, even while its chat is closed.
        if (sharedDraft) return;
        return () => { draft.activeImports.clear(); draft.revision++; };
    }, [draft, sharedDraft]);

    const clearFileInfoList = useCallback(() => {
        draft.revision++;
        draft.editedSinceRestore = true;
        draft.activeImports.clear();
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
        const revision = draft.revision;
        const filePromises = paths.map(async (path) => {
            const name = path.split(/[\\/]/).pop() || path;

            const result = await invoke<AddAttachmentResponse>("add_attachment", { fileUrl: path });
            if (result.attachment_id <= 0) throw new Error("附件登记未返回有效 ID");
            return {
                id: result.attachment_id,
                name,
                path,
                thumbnail: result.thumbnail,
                type: result.attachment_type ?? getAttachmentType("", name),
            };
        });

        const results = await Promise.allSettled(filePromises);
        if (revision !== draft.revision) return;
        const newFiles = results.flatMap((result) => result.status === "fulfilled" ? [result.value] : []);
        results.forEach((result) => { if (result.status === "rejected") toast.error("文件上传失败: " + fileErrorMessage(result.reason)); });
        if (newFiles.length) draft.editedSinceRestore = true;
        setFileInfoList((prev) => [...(prev || []), ...newFiles]);
        if (onFileSelect) {
            onFileSelect(newFiles);
        }
    }, [draft, setFileInfoList, getAttachmentType, onFileSelect]);

    const handleChooseFile = useCallback(async () => {
        const revision = draft.revision;
        console.log("trigger handleChooseFile");

        try {
            if (await isAndroid()) {
                const result = await mobileFileAction("pick");
                if (result.status === "cancelled" || revision !== draft.revision) return;
                result.errors?.forEach((error) => toast.error(`文件导入失败: ${error}`));
                const newFiles: FileInfo[] = [];
                for (const file of result.files ?? []) {
                    try {
                        const res = await invoke<AddAttachmentResponse>("add_attachment", { fileUrl: file.path });
                        if (res.attachment_id <= 0) throw new Error("附件登记未返回有效 ID");
                        newFiles.push({
                            id: res.attachment_id,
                            name: file.name,
                            path: file.path,
                            type: res.attachment_type ?? getAttachmentType(file.mime, file.name),
                            thumbnail: file.thumbnail,
                        });
                    } catch (error) {
                        toast.error(`附件 ${file.name} 登记失败: ${fileErrorMessage(error)}`);
                    }
                }
                if (revision !== draft.revision) return;
                if (newFiles.length) draft.editedSinceRestore = true;
                setFileInfoList((prev) => [...(prev ?? []), ...newFiles]);
                if (newFiles.length) onFileSelect?.(newFiles);
                return;
            }
            const selected = await open({
                multiple: true,
            });

            if (selected && revision === draft.revision) await addLocalPaths(Array.isArray(selected) ? selected : [selected]);
        } catch (error) {
            toast.error("文件选择失败: " + fileErrorMessage(error));
        }
    }, [draft, setFileInfoList, onFileSelect, getAttachmentType, addLocalPaths]);

    const handleDeleteFile = useCallback((fileId: number) => {
        draft.editedSinceRestore = true;
        draft.activeImports.delete(fileId);
        setFileInfoList((prevList) =>
            prevList ? prevList.filter((file) => file.id !== fileId) : null,
        );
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
        handleChooseFile,
        handleDeleteFile,
        handlePaste,
        handleDropFiles,
        addLocalPaths,
    };
};

export default useFileManagement;
