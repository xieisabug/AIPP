import React, { useCallback, useEffect, useRef, useState } from "react";
import { MessageSquarePlus, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import {
    detectOfficeExtension,
    isModernOfficeExtension,
    type OfficeExtension,
    type OfficePreviewSource,
} from "@/utils/officeFile";
import {
    describeSelectionLocation,
    hasSelectionContent,
    type OfficeSelection,
} from "@/utils/officeSelection";
import OfficePreviewPane, { type OfficeLoadedFile } from "./OfficePreviewPane";
import { useChatSelectionComposer } from "@/components/conversation/chatSelectionContext";
import { useAnimatedOverlay } from "@/components/conversation/ChatSelectionReview";
import "@/styles/ChatSelectionReview.css";

const VIEWER_EDIT_PROTOCOL = 2;

type LocalPoint = { x: number; y: number };

interface InlineDraft {
    selection: OfficeSelection;
    loadedFile: OfficeLoadedFile;
    comment: string;
    point: LocalPoint;
}

function officeSelectionPreviewText(selection: OfficeSelection): string {
    switch (selection.format) {
        case "docx":
            return selection.selectedText;
        case "xlsx": {
            const text = selection.cells.map((row) => row.join("\t")).join("\n");
            return (text.trim() ? text : "（选区内没有显示值）") + (selection.truncated ? "\n…" : "");
        }
        case "pptx":
            return selection.selectedText || selection.shapeText || "（这张幻灯片没有文字）";
    }
}

export interface OfficeInlineReviewPaneProps {
    title: string;
    extension?: OfficeExtension | null;
    source: OfficePreviewSource;
    heightClassName?: string;
    className?: string;
}

/**
 * 聊天内嵌（非大窗口）Office 预览面板：
 * - 在预览内框选文字/表格/幻灯片时，先在选区附近浮出「提意见」按钮（不抢焦点、不影响复制）；
 * - 点击按钮弹出意见输入框，确认后直接以建议徽章加入当前聊天输入框，与正文或其他建议一并发给 AI。
 */
export const OfficeInlineReviewPane: React.FC<OfficeInlineReviewPaneProps> = ({
    title,
    extension,
    source,
    heightClassName = "h-[60vh]",
    className = "",
}) => {
    const composer = useChatSelectionComposer();
    const areaRef = useRef<HTMLDivElement>(null);
    const [loadedFile, setLoadedFile] = useState<OfficeLoadedFile | null>(null);
    const [protocol, setProtocol] = useState(0);
    const [selection, setSelection] = useState<OfficeSelection | null>(null);
    const [selectionPoint, setSelectionPoint] = useState<LocalPoint | null>(null);
    const [draft, setDraft] = useState<InlineDraft | null>(null);

    const ext = loadedFile?.format ?? extension ?? detectOfficeExtension(title) ?? detectOfficeExtension(source.localPath);
    const editable = isModernOfficeExtension(ext);
    const canReview = Boolean(composer) && editable;
    const supportsSelection = protocol >= VIEWER_EDIT_PROTOCOL;

    useEffect(() => {
        if (!draft) return;
        const onKeyDown = (event: KeyboardEvent) => {
            if (event.key === "Escape") {
                event.preventDefault();
                setDraft(null);
            }
        };
        document.addEventListener("keydown", onKeyDown);
        return () => document.removeEventListener("keydown", onKeyDown);
    }, [draft]);

    const handleSelectionChange = useCallback(
        (value: OfficeSelection | null, point?: { x: number; y: number }) => {
            setSelection(value);
            if (!value || !hasSelectionContent(value)) {
                setSelectionPoint(null);
                return;
            }
            const rect = areaRef.current?.getBoundingClientRect();
            if (point && rect) {
                setSelectionPoint({ x: point.x - rect.left, y: point.y - rect.top });
            } else {
                setSelectionPoint(null);
            }
        },
        [],
    );

    const openDraft = useCallback(
        (triggerPoint?: LocalPoint) => {
            if (!loadedFile || !hasSelectionContent(selection)) return;
            const rect = areaRef.current?.getBoundingClientRect();
            const fallback: LocalPoint = rect
                ? { x: Math.max(16, rect.width - 320), y: Math.max(16, rect.height - 200) }
                : { x: 16, y: 16 };
            setDraft({
                selection,
                loadedFile,
                comment: "",
                point: triggerPoint ?? selectionPoint ?? fallback,
            });
            setSelectionPoint(null);
        },
        [loadedFile, selection, selectionPoint],
    );

    const confirmDraft = useCallback(() => {
        if (!composer || !draft || !draft.comment.trim()) return;
        composer.addOfficeSuggestion({
            kind: "office_suggestion",
            source,
            fileName: draft.loadedFile.fileName,
            format: draft.loadedFile.format,
            sha256: draft.loadedFile.sha256,
            selection: draft.selection,
            comment: draft.comment.trim(),
        });
        setDraft(null);
    }, [composer, draft, source]);

    const activeTrigger = canReview && supportsSelection && loadedFile && !draft && hasSelectionContent(selection)
        ? { selection, point: selectionPoint }
        : null;
    const triggerOverlay = useAnimatedOverlay(activeTrigger);
    const draftOverlay = useAnimatedOverlay(draft);

    const areaHeight = areaRef.current?.clientHeight ?? 0;

    return (
        <div
            ref={areaRef}
            className="relative"
            data-aipp-no-selection-toolbar="true"
            data-testid="office-inline-review-pane"
        >
            <OfficePreviewPane
                title={title}
                extension={extension}
                source={source}
                heightClassName={heightClassName}
                className={className}
                mode="view"
                requireEdit={canReview}
                onSelectionChange={handleSelectionChange}
                onFileLoaded={setLoadedFile}
                onViewerProtocol={setProtocol}
            />

            {triggerOverlay.rendered && (
                <div
                    role="toolbar"
                    aria-label="Office 选区操作"
                    data-testid="inline-office-selection-toolbar"
                    data-state={triggerOverlay.state}
                    className="aipp-selection-float absolute z-20 flex items-center rounded-full border border-border bg-popover/95 px-1.5 py-1 text-popover-foreground shadow-lg backdrop-blur-sm"
                    style={
                        triggerOverlay.rendered.point
                            ? {
                                  left: `clamp(8px, ${triggerOverlay.rendered.point.x - 42}px, calc(100% - 104px))`,
                                  top: triggerOverlay.rendered.point.y > 48
                                      ? triggerOverlay.rendered.point.y - 40
                                      : triggerOverlay.rendered.point.y + 12,
                              }
                            : { right: 12, bottom: 12 }
                    }
                    onMouseDown={(event) => event.preventDefault()}
                >
                    <Button
                        type="button"
                        size="sm"
                        variant="ghost"
                        className="h-7 gap-1 rounded-full px-2.5 text-xs font-medium"
                        data-testid="inline-office-suggest-btn"
                        onClick={() => openDraft(triggerOverlay.rendered?.point ?? undefined)}
                    >
                        <MessageSquarePlus className="size-3.5" />
                        提意见
                    </Button>
                </div>
            )}

            {draftOverlay.rendered && (
                <form
                    role="dialog"
                    aria-label={`添加 ${draftOverlay.rendered.loadedFile.fileName} 修改意见`}
                    data-testid="inline-office-suggestion-popover"
                    data-state={draftOverlay.state}
                    onSubmit={(event) => {
                        event.preventDefault();
                        confirmDraft();
                    }}
                    className="aipp-selection-float absolute z-30 flex max-h-[calc(100%-16px)] w-72 max-w-[calc(100%-16px)] flex-col gap-2 overflow-auto rounded-lg border border-border bg-popover p-3 text-popover-foreground shadow-xl"
                    style={{
                        left: `clamp(8px, ${draftOverlay.rendered.point.x + 6}px, calc(100% - min(18rem, 100% - 16px) - 8px))`,
                        ...(draftOverlay.rendered.point.y < areaHeight / 2
                            ? { top: Math.max(8, draftOverlay.rendered.point.y + 6) }
                            : { bottom: Math.max(8, areaHeight - draftOverlay.rendered.point.y + 6) }),
                    }}
                >
                    <div className="flex items-center justify-between gap-2">
                        <div className="min-w-0 truncate text-xs font-medium">
                            {describeSelectionLocation(draftOverlay.rendered.selection)}
                        </div>
                        <button
                            type="button"
                            aria-label="关闭"
                            onClick={() => setDraft(null)}
                            className="aipp-icon-button inline-flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground hover:text-foreground"
                        >
                            <X className="size-3.5" />
                        </button>
                    </div>
                    <pre className="max-h-16 overflow-auto whitespace-pre-wrap break-words border-l-2 border-border pl-2 font-sans text-xs text-muted-foreground">
                        {officeSelectionPreviewText(draftOverlay.rendered.selection)}
                    </pre>
                    <Textarea
                        autoFocus={draftOverlay.state === "open"}
                        aria-label="调整意见"
                        placeholder="写下这处的调整意见（确定后添加到聊天输入框）"
                        value={draftOverlay.rendered.comment}
                        onChange={(event) => setDraft((prev) => (prev ? { ...prev, comment: event.target.value } : null))}
                        onKeyDown={(event) => {
                            if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                                event.preventDefault();
                                confirmDraft();
                            }
                        }}
                        className="min-h-14 max-h-24 resize-none text-xs"
                    />
                    <div className="flex justify-end gap-1.5">
                        <Button type="button" size="sm" variant="ghost" className="h-7 px-2.5 text-xs" onClick={() => setDraft(null)}>
                            取消
                        </Button>
                        <Button type="submit" size="sm" className="h-7 px-3 text-xs" disabled={!draftOverlay.rendered.comment.trim()}>
                            确定
                        </Button>
                    </div>
                </form>
            )}
        </div>
    );
};

export default OfficeInlineReviewPane;
