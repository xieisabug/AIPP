import { useState, useCallback, useEffect, useMemo, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { toast } from "sonner";
import { isAndroid, mobileFileAction, fileErrorMessage } from "@/services/mobileFileService";
import {
    AddAttachmentResponse,
    AttachmentType,
    type ComposerAttachment,
    FileInfo,
    type PendingAttachment,
} from "../data/Conversation";

type FileSelectCallback = (files: FileInfo[]) => void;

const useFileManagement = (onFileSelect?: FileSelectCallback) => {
    const [composerAttachments, setFileInfoList] = useState<ComposerAttachment[] | null>(null);
    const fileInfoList = useMemo(() => composerAttachments?.filter((file): file is FileInfo => !("pending" in file)) ?? null, [composerAttachments]);
    const nextPendingId = useRef(-1);
    const attachmentRevision = useRef(0);
    const activeImports = useRef(new Set<number>());
    useEffect(() => {
        const imports = activeImports.current;
        return () => { imports.clear(); attachmentRevision.current++; };
    }, []);

    const editedSinceRestore = useRef(false);

    const clearFileInfoList = useCallback(() => {
        attachmentRevision.current++;
        editedSinceRestore.current = true;
        activeImports.current.clear();
        setFileInfoList(null);
    }, []);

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
                id: nextPendingId.current--, name: file.name,
                type: getAttachmentType(file.type, file.name), pending: true,
            }));
            const imports = activeImports.current;
            for (const item of placeholders) imports.add(item.id);
            editedSinceRestore.current = true;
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
        [getAttachmentType, onFileSelect],
    );

    const addLocalPaths = useCallback(async (paths: string[]) => {
        const revision = attachmentRevision.current;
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
        if (revision !== attachmentRevision.current) return;
        const newFiles = results.flatMap((result) => result.status === "fulfilled" ? [result.value] : []);
        results.forEach((result) => { if (result.status === "rejected") toast.error("文件上传失败: " + fileErrorMessage(result.reason)); });
        if (newFiles.length) editedSinceRestore.current = true;
        setFileInfoList((prev) => [...(prev || []), ...newFiles]);
        if (onFileSelect) {
            onFileSelect(newFiles);
        }
    }, [getAttachmentType, onFileSelect]);

    const handleChooseFile = useCallback(async () => {
        const revision = attachmentRevision.current;
        console.log("trigger handleChooseFile");

        try {
            if (await isAndroid()) {
                const result = await mobileFileAction("pick");
                if (result.status === "cancelled" || revision !== attachmentRevision.current) return;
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
                if (revision !== attachmentRevision.current) return;
                if (newFiles.length) editedSinceRestore.current = true;
                setFileInfoList((prev) => [...(prev ?? []), ...newFiles]);
                if (newFiles.length) onFileSelect?.(newFiles);
                return;
            }
            const selected = await open({
                multiple: true,
            });

            if (selected && revision === attachmentRevision.current) await addLocalPaths(Array.isArray(selected) ? selected : [selected]);
        } catch (error) {
            toast.error("文件选择失败: " + fileErrorMessage(error));
        }
    }, [onFileSelect, getAttachmentType, addLocalPaths]);

    const handleDeleteFile = useCallback((fileId: number) => {
        editedSinceRestore.current = true;
        activeImports.current.delete(fileId);
        setFileInfoList((prevList) =>
            prevList ? prevList.filter((file) => file.id !== fileId) : null,
        );
    }, []);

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
        attachmentRevision.current++;
        editedSinceRestore.current = false;
        activeImports.current.clear();
        setFileInfoList(files.length ? files : null);
    }, []);

    // 发送失败时放回这次带走的附件；期间用户又选了新附件就保留新的，和文字的「输入框空着才放回」一致。
    const returnFiles = useCallback((files: FileInfo[]) => {
        if (files.length) setFileInfoList(current => current?.length ? current : files);
    }, []);

    // Draft reads can resolve after the picker, paste or removal action. A newer
    // user selection (even an empty one) wins over the stored attachment list.
    const restoreDraftFiles = useCallback((files: FileInfo[]) => {
        if (!editedSinceRestore.current) setFileInfoList(files.length ? files : null);
    }, []);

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
