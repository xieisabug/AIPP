import { useImperativeHandle, useRef, useState, type Ref } from "react";
import { invoke } from "@tauri-apps/api/core";
import { createPortal } from "react-dom";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import type { ArtifactVersionRef } from "@/data/ArtifactCollection";
import DrawioPreview from "./DrawioPreview";

export interface DrawioGuard {
    dirty: () => boolean;
    version: () => ArtifactVersionRef | undefined;
    beforeLeave: (next: () => void) => void;
}

interface Props {
    xml: string;
    version?: ArtifactVersionRef;
    latest?: number;
    collectionId?: number;
    windowName?: string;
    guard?: Ref<DrawioGuard>;
    toolbar?: HTMLElement | null;
    onChange?: (xml: string) => void;
    onSaved?: (version: number | null, xml: string) => void;
    onSelect?: (version: number) => void;
    onExport: (xml: string) => void;
}

interface Draft {
    xml: string;
    version?: number;
    original?: string;
}

function readDraft(key: string, xml: string) {
    try {
        const draft = JSON.parse(localStorage.getItem(key) ?? "null") as Draft | null;
        if (typeof draft?.xml === "string" && draft.xml !== xml) return draft;
    } catch {
        // 本机存储不可用时仍可手动保存。
    }
    return null;
}

function errorText(error: unknown) {
    return error instanceof Error ? error.message : String(error);
}

// 每次打开由 contentKey 创建新的编辑会话。保存后保留 iframe 和撤销记录。
export default function DrawioEditor({
    xml, version, latest, collectionId, windowName, guard, toolbar, onChange, onSaved, onSelect, onExport,
}: Props) {
    const key = "drawio-draft:" + JSON.stringify([windowName, version?.conversation_id, version?.artifact_key, collectionId]);
    const [draft, setDraft] = useState(() => readDraft(key, xml));
    const savedXml = useRef(xml);
    const current = useRef(xml);
    const base = useRef(version);
    const saving = useRef(false);
    const [busy, setBusy] = useState(false);
    const [status, setStatus] = useState("");
    const [failure, setFailure] = useState("");
    const [draftError, setDraftError] = useState("");
    const [leave, setLeave] = useState<(() => void) | null>(null);
    const dirty = () => current.current !== savedXml.current;
    const outdated = latest !== undefined && version && latest > version.version;
    const staleDraft = draft && (version ? draft.version !== version.version : draft.original !== savedXml.current);

    useImperativeHandle(guard, () => ({
        dirty: () => dirty() || saving.current,
        version: () => base.current,
        beforeLeave(next) {
            if (dirty() || saving.current) setLeave(() => next);
            else next();
        },
    }));

    function storeDraft(remove = false) {
        try {
            if (remove || !dirty()) localStorage.removeItem(key);
            else {
                const data: Draft = { xml: current.current };
                if (base.current) data.version = base.current.version;
                else data.original = savedXml.current;
                localStorage.setItem(key, JSON.stringify(data));
            }
            setDraftError("");
        } catch (error) {
            setDraftError(`本地草稿未能${remove ? "清除" : "保存"}，请导出备份。 ${errorText(error)}`);
        }
    }

    function change(value: string) {
        if (value === current.current) return;
        current.current = value;
        onChange?.(value);
        setStatus(dirty() ? "未保存" : "");
        storeDraft();
    }

    async function save(value: string, next?: () => void) {
        if (saving.current) return;
        change(value);
        setLeave(null);
        saving.current = true;
        setBusy(true);
        setFailure("");
        try {
            const target = base.current
                ? { kind: "version", base: base.current }
                : { kind: "collection", id: collectionId, original: savedXml.current };
            const number = await invoke<number | null>("save_drawio", { target, xml: value });
            if (base.current) {
                if (number == null) throw new Error("保存后未收到版本号");
                base.current = { ...base.current, version: number };
            }
            onSaved?.(number, value);
            savedXml.current = value;
            storeDraft();
            if (dirty()) setStatus("仍有未保存的修改");
            else {
                setStatus(number == null ? "已保存到收藏" : `已保存 · v${number}`);
                saving.current = false;
                next?.();
            }
        } catch (error) {
            setFailure(`保存失败 · ${errorText(error)}`);
        } finally {
            saving.current = false;
            setBusy(false);
        }
    }

    if (!version && collectionId === undefined) {
        return <DrawioPreview xml={xml} onChange={onChange} />;
    }
    if (draft) {
        return (
            <div className="m-auto flex max-w-sm flex-col gap-3 p-5 text-sm">
                <strong>发现未保存的图表草稿</strong>
                {staleDraft && <p>原图已有变化。恢复后再次保存会把草稿作为当前内容，请先核对。</p>}
                <div className="flex flex-wrap gap-2">
                    <Button size="sm" onClick={() => { change(draft.xml); setDraft(null); }}>恢复草稿</Button>
                    <Button size="sm" variant="outline" onClick={() => onExport(draft.xml)}>导出草稿</Button>
                    <Button size="sm" variant="ghost" onClick={() => { storeDraft(true); setDraft(null); }}>放弃草稿</Button>
                </div>
            </div>
        );
    }
    const notice = failure || draftError || (outdated ? `已有新版 v${latest}，当前图表未被替换` : "");
    const controls = (
        <>
            {status && !busy && !notice && (
                <span role="status" className="text-xs text-muted-foreground @max-[720px]/diagram:sr-only">{status}</span>
            )}
            <Button size="sm" className="h-7 gap-1 px-3 text-xs" disabled={busy || !dirty() || !!outdated}
                title={collectionId === undefined ? "保存到当前 Artifact" : "保存到当前收藏"}
                onClick={() => void save(current.current)}>
                {busy ? "保存中…" : !dirty() && status ? (
                    <><span className="@max-[720px]/diagram:hidden">保存</span><span className="hidden @max-[720px]/diagram:inline">已保存</span></>
                ) : "保存"}
            </Button>
        </>
    );
    return (
        <>
            {toolbar ? createPortal(controls, toolbar) : controls}
            {notice && (
                <div className="flex flex-wrap items-center gap-2 border-b bg-muted/40 px-3 py-1 text-xs">
                    <span role={failure || draftError ? "alert" : "status"} className="min-w-0 flex-1 [overflow-wrap:anywhere]">
                        {notice}
                    </span>
                    {failure && !outdated && <Button size="sm" variant="outline" disabled={busy} onClick={() => void save(current.current)}>重试</Button>}
                    {(outdated || failure || draftError) && <Button size="sm" variant="ghost" onClick={() => onExport(current.current)}>导出副本</Button>}
                    {outdated && <Button size="sm" variant="outline" disabled={busy} onClick={() => onSelect?.(latest)}>打开最新版</Button>}
                </div>
            )}
            <DrawioPreview xml={current.current} onChange={change} onSave={(value) => void save(value)} />
            <Dialog open={!!leave} onOpenChange={(open) => { if (!open) setLeave(null); }}>
                <DialogContent>
                    <DialogHeader>
                        <DialogTitle>保存图表修改？</DialogTitle>
                        <DialogDescription>放弃修改会同时清除本地草稿。</DialogDescription>
                    </DialogHeader>
                    <DialogFooter>
                        <Button variant="ghost" onClick={() => setLeave(null)}>取消</Button>
                        <Button variant="outline" disabled={busy} onClick={() => {
                            current.current = savedXml.current;
                            storeDraft(true);
                            setLeave(null);
                            leave?.();
                        }}>放弃修改</Button>
                        <Button disabled={busy} onClick={() => void save(current.current, leave ?? undefined)}>保存</Button>
                    </DialogFooter>
                </DialogContent>
            </Dialog>
        </>
    );
}

export function DrawioHistory({ xml, version, latest, onSelect }: Props) {
    const [busy, setBusy] = useState(false);
    const [failure, setFailure] = useState("");
    if (!version || !latest || latest <= version.version || !onSelect) return null;
    async function restore(base: ArtifactVersionRef) {
        setBusy(true);
        try {
            const next = await invoke<number>("save_drawio", { target: { kind: "version", base }, xml });
            onSelect?.(next);
        } catch (error) {
            setFailure(errorText(error));
        } finally {
            setBusy(false);
        }
    }
    return (
        <div className="flex flex-wrap items-center gap-2 border-b px-3 py-1">
            <Button size="sm" variant="outline" disabled={busy} onClick={() => onSelect(latest)}>打开最新版 v{latest}</Button>
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => void restore({ ...version, version: latest })}>恢复为新版本</Button>
            {failure && <span role="alert" className="text-xs text-destructive">{failure}</span>}
        </div>
    );
}
