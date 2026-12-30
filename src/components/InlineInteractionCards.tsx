import { createContext, useContext, useState, useMemo, useEffect, useId } from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";
import { Button } from "@/components/ui/button";
import { CompactDialogHeader, Dialog, DialogContent, DialogTrigger } from "@/components/ui/dialog";
import UnifiedMarkdown from "@/components/UnifiedMarkdown";
import RustCodeBlock from "@/components/RustCodeBlock";
import { cn } from "@/utils/utils";
import { Check, ChevronDown, CircleCheck, FileText, Files, Globe, ImageIcon, Maximize2, MessageCircleQuestion } from "lucide-react";
import PreviewExternalResourcesDialog from "@/components/PreviewExternalResourcesDialog";
import {
    hasActionablePreviewResources,
    PreviewExternalResourcesPayload,
    PreviewResourceAuthorizationResult,
    resolvePreviewResourceUrls,
} from "@/utils/previewExternalResources";
import {
    detectOfficeExtension,
    extractPreviewRelayToken,
    openOfficePreviewModal,
} from "@/utils/officeFile";
import { OfficeFormatIcon } from "@/components/office/OfficePreviewPane";
import OfficeInlineReviewPane from "@/components/office/OfficeInlineReviewPane";
import { useIsLatestMessageTurn } from "@/components/conversation/messageTurnContext";
import RevealFileButton from "@/components/file-preview/RevealFileButton";

export interface AskUserQuestionOption {
    label: string;
    description: string;
}

export interface AskUserQuestionItem {
    question: string;
    header: string;
    options: AskUserQuestionOption[];
    multiSelect: boolean;
    isSecret?: boolean;
    isOther?: boolean;
    /**
     * 结构化来源（如 ACP elicitation）的稳定答案键。
     * 缺省时答案以 question 文本为键，保持 ask_user_question 既有行为。
     */
    answerKey?: string;
    /** 结构化值类型，缺省为 string；仅用于提交方的类型化转换，卡片本身仍按文本采集 */
    valueType?: "string" | "number" | "integer" | "boolean" | "stringArray";
    /** option label → 原始值的映射（如 oneOf 的 title → const 值），缺省时 label 即值 */
    optionValues?: Record<string, string>;
    /** 是否必填，缺省 true（保持既有行为：所有问题都必须回答） */
    required?: boolean;
}

export interface AskUserQuestionMetadata {
    source?: string;
}

export interface AskUserQuestionRequest {
    message_id?: number | null;
    call_id?: number | null;
    request_id: string;
    conversation_id?: number;
    questions: AskUserQuestionItem[];
    metadata?: AskUserQuestionMetadata;
    webRequest?: { origin: string; server: string; message: string };
    confirmationMessage?: string;
}

export interface PreviewFileItem {
    title: string;
    localPath?: string;
    type: "markdown" | "text" | "image" | "pdf" | "html" | string;
    content?: string;
    url?: string;
    language?: string;
    description?: string;
}

export interface PreviewFileMetadata {
    origin?: string;
}

export interface PreviewFileRequest {
    message_id?: number | null;
    call_id?: number | null;
    request_id: string;
    conversation_id?: number;
    files: PreviewFileItem[];
    viewMode?: "tabs" | "list" | "grid";
    metadata?: PreviewFileMetadata;
    externalResources?: PreviewExternalResourcesPayload;
}

interface AskUserQuestionCardProps {
    request: AskUserQuestionRequest | null;
    isOpen: boolean;
    viewMode?: "questionnaire" | "summary";
    completedAnswers?: Record<string, string> | null;
    readOnly?: boolean;
    /** 提交方（如 ACP elicitation 类型化转换）反馈的错误信息，展示在操作行上方 */
    errorMessage?: string | null;
    onSubmit: (requestId: string, answers: Record<string, string>) => void;
    onCancel: (requestId: string) => void;
}

interface PreviewFileCardProps {
    request: PreviewFileRequest | null;
    isOpen: boolean;
    /** 已不再调用：卡片只在内部收起/展开，不会自行关闭。保留以兼容现有调用方。 */
    onOpenChange?: (open: boolean) => void;
}

const OTHER_OPTION_VALUE = "__other__";

/**
 * 交互卡片统一外观：细边框 + 紧凑标题行，与引用消息卡片（MessagePreviewToolCall）一致，只用主题语义色。
 * 卡片会渲染在消息气泡的 `.prose` 里，typography 与 App.css 按标签名给 p/pre/img/figure/dl 加外边距，
 * 所以卡片骨架只用 div/section 等不受影响的标签，正文 markdown 才交给 prose。
 */
const CARD_CLASS = "w-full max-w-3xl overflow-hidden rounded-lg border border-border bg-card text-card-foreground";
const CARD_HEADER_CLASS = "flex min-w-0 items-center gap-2 border-b border-border/60 px-3 py-2 text-xs text-muted-foreground";
const CARD_FOOTER_CLASS = "flex items-center gap-2 border-t border-border/60 px-3 py-2";
const OPTION_ROW_CLASS = "flex items-start gap-2.5 rounded-md px-2.5 py-2 text-sm transition-colors has-data-[state=checked]:bg-muted";
const PILL_CLASS = "inline-flex h-6 shrink-0 items-center gap-1 rounded-md px-2 text-xs transition-colors";
const pillState = (active: boolean) =>
    active ? "bg-muted font-medium text-foreground" : "text-muted-foreground hover:text-foreground";

export function AskUserQuestionCard({
    request,
    isOpen,
    viewMode = "questionnaire",
    completedAnswers = null,
    readOnly = false,
    errorMessage: errorMessageProp = null,
    onSubmit,
    onCancel,
}: AskUserQuestionCardProps) {
    const [selectedAnswers, setSelectedAnswers] = useState<Record<number, string[]>>({});
    const [otherInputs, setOtherInputs] = useState<Record<number, string>>({});
    const [activeTab, setActiveTab] = useState("0");
    const errorMessage = errorMessageProp ?? null;

    useEffect(() => {
        if (!request || !isOpen) {
            setSelectedAnswers({});
            setOtherInputs({});
            setActiveTab("0");
            return;
        }
        const next: Record<number, string[]> = {};
        request.questions.forEach((_, index) => {
            next[index] = [];
        });
        setSelectedAnswers(next);
        setOtherInputs({});
        setActiveTab("0");
    }, [request, isOpen]);

    const hasAnswerValue = (index: number) => {
        if (request?.questions[index]?.options.length === 0) {
            return Boolean((otherInputs[index] ?? "").trim());
        }
        const values = selectedAnswers[index] ?? [];
        if (values.length === 0) return false;
        if (values.includes(OTHER_OPTION_VALUE)) {
            return Boolean((otherInputs[index] ?? "").trim());
        }
        return true;
    };

    const isQuestionAnswered = (index: number) => {
        // 选填问题（required === false）允许留空，其余问题维持原有必填行为
        if (request?.questions[index]?.required === false) return true;
        return hasAnswerValue(index);
    };

    const canSubmit = useMemo(() => {
        if (!request) return false;
        return request.questions.every((_, index) => isQuestionAnswered(index));
    }, [request, selectedAnswers, otherInputs]);

    const canGoNext = useMemo(() => {
        if (!request) return false;
        const currentIndex = Number.parseInt(activeTab, 10) || 0;
        return isQuestionAnswered(currentIndex);
    }, [request, activeTab, selectedAnswers, otherInputs]);

    const updateSingleSelect = (index: number, value: string) => {
        setSelectedAnswers((prev) => ({
            ...prev,
            [index]: [value],
        }));
    };

    const updateMultiSelect = (index: number, value: string, checked: boolean) => {
        setSelectedAnswers((prev) => {
            const current = prev[index] ?? [];
            const next = checked
                ? Array.from(new Set([...current, value]))
                : current.filter((item) => item !== value);
            return { ...prev, [index]: next };
        });
    };

    const handleNext = () => {
        if (!request) return;
        const currentIndex = Number.parseInt(activeTab, 10) || 0;
        if (currentIndex < request.questions.length - 1) {
            setActiveTab(`${currentIndex + 1}`);
        }
    };

    const handlePrevious = () => {
        const currentIndex = Number.parseInt(activeTab, 10) || 0;
        if (currentIndex > 0) {
            setActiveTab(`${currentIndex - 1}`);
        }
    };

    const handleSubmit = () => {
        if (!request) return;
        const answers: Record<string, string> = Object.create(null);

        request.questions.forEach((question, index) => {
            // 选填且未作答的问题不上报，由提交方决定语义（如 ACP elicitation 直接省略该字段）
            if (question.required === false && !hasAnswerValue(index)) return;
            const answerKey = question.answerKey ?? question.question;
            if (question.options.length === 0) {
                answers[answerKey] = (otherInputs[index] ?? "").trim();
                return;
            }
            const values = selectedAnswers[index] ?? [];
            const resolved = values
                .map((value) => {
                    if (value === OTHER_OPTION_VALUE) {
                        return (otherInputs[index] ?? "").trim();
                    }
                    return value;
                })
                .filter((value) => value.length > 0);
            answers[answerKey] =
                question.multiSelect ? resolved.join(", ") : (resolved[0] ?? "");
        });

        onSubmit(request.request_id, answers);
    };

    if (!request || !isOpen) return null;

    const activeQuestionIndex = Number.parseInt(activeTab, 10) || 0;
    const isLastQuestion = activeQuestionIndex >= request.questions.length - 1;
    const summaryAnswers = completedAnswers ?? {};
    const hasMultipleQuestions = request.questions.length > 1;

    const renderOptionText = (label: string, description: string) => (
        <div className="min-w-0 space-y-0.5">
            <div className="font-medium leading-5 text-foreground">{label}</div>
            {description && (
                <div className="text-xs leading-5 text-muted-foreground">{description}</div>
            )}
        </div>
    );

    const optionRowClass = cn(OPTION_ROW_CLASS, readOnly ? "cursor-default" : "cursor-pointer hover:bg-muted/60");

    const renderQuestionContent = (question: AskUserQuestionItem, index: number) => {
        const isFreeform = question.options.length === 0;
        const selected = selectedAnswers[index] ?? [];
        const includesOther = selected.includes(OTHER_OPTION_VALUE);
        const options = question.isOther === false ? question.options : [
            ...question.options,
            { label: OTHER_OPTION_VALUE, description: "" },
        ];
        const displayLabel = (label: string) => (label === OTHER_OPTION_VALUE ? "其他" : label);

        return (
            <div className="space-y-2.5">
                <div className="flex items-baseline gap-2">
                    <div className="text-sm font-medium leading-6 text-foreground">{question.question}</div>
                    {question.required === false && (
                        <span className="shrink-0 text-xs text-muted-foreground">选填</span>
                    )}
                </div>
                <div className="-mx-1 max-h-[30vh] overflow-y-auto px-1">
                    {isFreeform ? (
                        <Input
                            type={question.isSecret ? "password" : "text"}
                            value={otherInputs[index] ?? ""}
                            disabled={readOnly}
                            onChange={(event) =>
                                setOtherInputs((prev) => ({
                                    ...prev,
                                    [index]: event.target.value,
                                }))
                            }
                            placeholder="请输入答案"
                        />
                    ) : question.multiSelect ? (
                        <div className="space-y-0.5">
                            {options.map((option) => {
                                const optionValue = option.label;
                                return (
                                    <label key={optionValue} className={optionRowClass}>
                                        <Checkbox
                                            checked={selected.includes(optionValue)}
                                            disabled={readOnly}
                                            onCheckedChange={(value) =>
                                                !readOnly &&
                                                updateMultiSelect(
                                                    index,
                                                    optionValue,
                                                    value === true
                                                )
                                            }
                                            className="mt-0.5"
                                        />
                                        {renderOptionText(displayLabel(optionValue), option.description)}
                                    </label>
                                );
                            })}
                        </div>
                    ) : (
                        <RadioGroup
                            value={selected[0] ?? ""}
                            onValueChange={(value) =>
                                !readOnly && updateSingleSelect(index, value)
                            }
                            className="gap-0.5"
                        >
                            {options.map((option) => {
                                const optionValue = option.label;
                                return (
                                    <label key={optionValue} className={optionRowClass}>
                                        <RadioGroupItem
                                            value={optionValue}
                                            className="mt-0.5"
                                            disabled={readOnly}
                                        />
                                        {renderOptionText(displayLabel(optionValue), option.description)}
                                    </label>
                                );
                            })}
                        </RadioGroup>
                    )}
                </div>
                {includesOther && (
                    <Input
                        value={otherInputs[index] ?? ""}
                        disabled={readOnly}
                        onChange={(event) =>
                            setOtherInputs((prev) => ({
                                ...prev,
                                [index]: event.target.value,
                            }))
                        }
                        placeholder="请输入自定义答案"
                        autoFocus={!readOnly}
                    />
                )}
            </div>
        );
    };

    if (viewMode === "summary") {
        return (
            <div
                className="w-full flex justify-center"
                data-message-item
                data-message-type="ui_interaction_ask_user_question"
                data-request-id={request.request_id}
            >
                <section className={CARD_CLASS}>
                    <header className={CARD_HEADER_CLASS}>
                        <CircleCheck className="h-3.5 w-3.5 shrink-0" />
                        <span className="font-medium text-foreground">已回答</span>
                        {hasMultipleQuestions && (
                            <span className="ml-auto shrink-0 tabular-nums">{request.questions.length} 个问题</span>
                        )}
                    </header>
                    <div className="divide-y divide-border/60">
                        {request.questions.map((question, index) => (
                            <div key={`${question.header}-answer-${index}`} className="space-y-0.5 px-3 py-2">
                                <div className="text-xs leading-5 text-muted-foreground">{question.question}</div>
                                <div className="text-sm leading-6 text-foreground whitespace-pre-wrap break-words">
                                    {summaryAnswers[question.answerKey ?? question.question] || (
                                        <span className="text-muted-foreground">（无回答）</span>
                                    )}
                                </div>
                            </div>
                        ))}
                    </div>
                </section>
            </div>
        );
    }

    const activeQuestion = request.questions[activeQuestionIndex];
    const web = request.webRequest;

    return (
        <div
            className="w-full flex justify-center"
            data-message-item
            data-message-type="ui_interaction_ask_user_question"
            data-request-id={request.request_id}
        >
            <section data-reminder-card="" className={CARD_CLASS}>
                <header className={CARD_HEADER_CLASS}>
                    {web ? <Globe className="h-3.5 w-3.5 shrink-0" /> : <MessageCircleQuestion className="h-3.5 w-3.5 shrink-0" />}
                    {hasMultipleQuestions ? (
                        <nav className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto" aria-label="问题列表">
                            {request.questions.map((question, index) => {
                                const active = index === activeQuestionIndex;
                                return (
                                    <button
                                        key={`${question.header}-${index}`}
                                        type="button"
                                        className={cn(PILL_CLASS, pillState(active))}
                                        aria-current={active ? "step" : undefined}
                                        onClick={() => setActiveTab(`${index}`)}
                                    >
                                        {!active && hasAnswerValue(index) && <Check className="h-3 w-3" />}
                                        <span className="max-w-[140px] truncate">{question.header}</span>
                                    </button>
                                );
                            })}
                        </nav>
                    ) : (
                        <span className="min-w-0 truncate font-medium text-foreground">
                            {web ? `${web.server} 请求打开网页` : activeQuestion?.header || "需要你的确认"}
                        </span>
                    )}
                    {hasMultipleQuestions && (
                        <span className="ml-auto shrink-0 tabular-nums">
                            {activeQuestionIndex + 1} / {request.questions.length}
                        </span>
                    )}
                </header>
                <div className="px-3 py-3">
                    {web ? (
                        <div className="space-y-2 text-sm [overflow-wrap:anywhere]">
                            <div>{web.message}</div>
                            <div dir="ltr" className="rounded-md bg-muted px-2.5 py-2 font-mono text-xs">{web.origin}</div>
                            <div className="text-xs text-muted-foreground">请核对网站地址，打开后在浏览器中完成操作。</div>
                        </div>
                    ) : activeQuestion
                        ? renderQuestionContent(activeQuestion, activeQuestionIndex)
                        : <div className="text-sm">{request.confirmationMessage || "暂无可回答的问题。"}</div>}
                    {errorMessage && (
                        <div className="mt-2 text-xs text-destructive">{errorMessage}</div>
                    )}
                </div>
                <footer className={CARD_FOOTER_CLASS}>
                    {readOnly ? (
                        <span className="ml-auto text-xs text-muted-foreground">已提交，执行中</span>
                    ) : (
                        <>
                            <Button
                                variant="ghost"
                                size="sm"
                                className="mr-auto text-muted-foreground"
                                onClick={() => onCancel(request.request_id)}
                            >
                                {web ? "拒绝" : "取消"}
                            </Button>
                            {hasMultipleQuestions && activeQuestionIndex > 0 && (
                                <Button variant="ghost" size="sm" onClick={handlePrevious}>
                                    上一步
                                </Button>
                            )}
                            {!isLastQuestion ? (
                                <Button size="sm" onClick={handleNext} disabled={!canGoNext}>
                                    下一步
                                </Button>
                            ) : (
                                <Button size="sm" onClick={handleSubmit} disabled={!canSubmit}>
                                    {web ? "打开浏览器" : request.confirmationMessage ? "确认" : "提交"}
                                </Button>
                            )}
                        </>
                    )}
                </footer>
            </section>
        </div>
    );
}

const previewOfficeExtension = (file: PreviewFileItem) => {
    const type = file.type?.toLowerCase();
    if (["markdown", "text", "image", "pdf", "html"].includes(type)) return null;
    if (type === "docx" || type === "xlsx" || type === "pptx") return type;
    return detectOfficeExtension(file.title) ?? detectOfficeExtension(file.url);
};

const getOfficeSourceFromPreviewFile = (file: PreviewFileItem) => {
    const token = extractPreviewRelayToken(file.url);
    return {
        relayToken: token ?? undefined,
        localPath: !token ? file.url : undefined,
    };
};

const fileTypeIcon = (type: string, title?: string) => {
    const officeExt = detectOfficeExtension(type.startsWith(".") ? type : `file.${type}`) ?? detectOfficeExtension(title);
    if (officeExt) {
        return <OfficeFormatIcon ext={officeExt} className="h-3.5 w-3.5 shrink-0" />;
    }
    switch (type) {
        case "image":
            return <ImageIcon className="h-3.5 w-3.5 shrink-0" />;
        default:
            return <FileText className="h-3.5 w-3.5 shrink-0" />;
    }
};

const webviewPreviewUrl = (url: string): string => {
    const token = extractPreviewRelayToken(url);
    return token ? convertFileSrc(token, "aipp-preview") : url;
};

const resolveImageSrc = (file: PreviewFileItem): string | null => {
    const url = file.url?.trim();
    if (url) return webviewPreviewUrl(url);
    if (!file.content?.trim()) return null;
    if (file.content.startsWith("data:")) return file.content;
    return `data:image/png;base64,${file.content}`;
};

const LocalImageContext = createContext<{
    conversationId?: number;
    onLoaded: (file: PreviewFileItem, url: string) => void;
} | null>(null);

function LocalPreviewImage({ file, src, className }: { file: PreviewFileItem; src: string; className: string }) {
    const card = useContext(LocalImageContext);
    const [retry, setRetry] = useState<"loading" | "failed" | { url: string }>();

    async function reload() {
        setRetry("loading");
        try {
            // 只重新准备这张本地图片，保留原会话和其他文件的外部资源授权。
            // localPath 已是解码后的文件名，避免后端把字面量 %20 再解析成空格。
            const path = file.localPath?.replaceAll("%", "%25");
            const result = await invoke<PreviewFileRequest>("prepare_preview_file_request_for_ui", {
                conversationId: card?.conversationId,
                request: { files: [{ type: "image", title: file.title, url: path }] },
            });
            const refreshed = result.files[0];
            if (refreshed?.localPath !== file.localPath || !refreshed.url || !extractPreviewRelayToken(refreshed.url)) {
                setRetry("failed");
                return;
            }
            setRetry({ url: refreshed.url });
        } catch {
            setRetry("failed");
        }
    }

    if (retry === "loading") return <span role="status" className="text-sm text-muted-foreground">正在重新加载图片…</span>;
    if (retry === "failed") {
        return (
            <div role="alert" className="flex items-center gap-2 text-sm text-muted-foreground">
                无法加载图片，请检查原文件是否可用。
                <Button variant="outline" size="sm" onClick={reload}>重试</Button>
            </div>
        );
    }
    return (
        <img
            src={retry ? webviewPreviewUrl(retry.url) : src}
            alt={file.title}
            className={className}
            onError={retry ? () => setRetry("failed") : reload}
            onLoad={retry && card ? () => {
                card.onLoaded(file, retry.url);
                setRetry(undefined);
            } : undefined}
        />
    );
}

const resolvePdfSrc = (file: PreviewFileItem): string | null => {
    if (file.url?.trim()) return webviewPreviewUrl(file.url.trim());
    if (!file.content?.trim()) return null;
    if (file.content.startsWith("data:")) return file.content;
    return `data:application/pdf;base64,${file.content}`;
};

/** 文件内容贴边铺满卡片，不再套额外边框；文本类内容自带内边距。 */
export const PreviewFileContent: React.FC<{ file: PreviewFileItem; expanded?: boolean }> = ({ file, expanded }) => {
    const frameClass = cn("block w-full bg-background", expanded ? "h-full" : "h-[60vh]");
    if (file.type === "markdown") {
        return (
            <div className="prose prose-sm max-w-none px-3 py-2 dark:prose-invert [&>:first-child]:mt-0! [&>:last-child]:mb-0!">
                <UnifiedMarkdown noProseWrapper scrollTables>{file.content ?? ""}</UnifiedMarkdown>
            </div>
        );
    }

    if (file.type === "text") {
        const text = file.content ?? file.url ?? "";
        if (file.language) {
            return (
                <div className="px-3 py-2">
                    {expanded
                        ? <RustCodeBlock language={file.language} disableCollapse>{text}</RustCodeBlock>
                        : <UnifiedMarkdown noProseWrapper>{`\`\`\`${file.language}\n${text}\n\`\`\``}</UnifiedMarkdown>}
                </div>
            );
        }
        return (
            <div className="bg-muted/30 px-3 py-2 text-xs leading-5 font-mono whitespace-pre-wrap break-words">
                {text}
            </div>
        );
    }

    if (file.type === "image") {
        const src = resolveImageSrc(file);
        if (!src) {
            return <div className="px-3 py-2 text-sm text-muted-foreground">无法展示图片内容。</div>;
        }
        const className = cn("my-0! max-w-full rounded-md object-contain", expanded ? "size-full" : "max-h-[60vh]");
        return (
            <div className={cn("flex justify-center bg-muted/30 p-2", expanded && "h-full")}>
                {file.localPath && extractPreviewRelayToken(file.url)
                    ? <LocalPreviewImage key={file.localPath} file={file} src={src} className={className} />
                    : <img src={src} alt={file.title} className={className} />}
            </div>
        );
    }

    if (file.type === "pdf") {
        const src = resolvePdfSrc(file);
        if (!src) {
            return <div className="px-3 py-2 text-sm text-muted-foreground">无法展示 PDF 内容。</div>;
        }
        return <iframe src={src} title={file.title} className={frameClass} />;
    }

    if (file.type === "html") {
        if (file.content?.trim()) {
            return <iframe srcDoc={resolvePreviewResourceUrls(file.content)} title={file.title} className={frameClass} />;
        }
        const url = file.url?.trim();
        if (url && url !== "about:blank") {
            return <iframe src={webviewPreviewUrl(url)} title={file.title} className={frameClass} />;
        }
        return <div className="px-3 py-2 text-sm text-muted-foreground">
            {url ? "HTML 文件尚未加载。" : "没有可预览的 HTML 内容。"}
        </div>;
    }

    const extension = previewOfficeExtension(file);
    if (extension) {
        return (
            <OfficeInlineReviewPane
                title={file.title}
                extension={extension}
                source={getOfficeSourceFromPreviewFile(file)}
                heightClassName={expanded ? "h-full" : "h-[60vh]"}
            />
        );
    }

    return <div className="px-3 py-2 text-sm text-muted-foreground">不支持的文件类型：{file.type}</div>;
};

const FileDescription: React.FC<{ text?: string }> = ({ text }) =>
    text ? <div className="px-3 pt-2 text-xs leading-5 text-muted-foreground">{text}</div> : null;

function FilePreviewActions({ file, conversationId }: { file: PreviewFileItem; conversationId?: number }) {
    const extension = previewOfficeExtension(file);
    const reveal = file.localPath ? <RevealFileButton path={file.localPath} conversationId={conversationId} /> : null;
    const button = (
        <Button
            type="button"
            variant="ghost"
            size="sm"
            className="h-6 gap-1 px-2 text-xs has-[>svg]:px-2"
            onClick={extension ? () => openOfficePreviewModal({
                title: file.title,
                extension,
                source: getOfficeSourceFromPreviewFile(file),
                revealPath: file.localPath,
                conversationId: conversationId ?? null,
            }) : undefined}
        >
            <Maximize2 className="size-3.5" />
            窗口预览
        </Button>
    );
    if (extension) return <>{reveal}{button}</>;
    const url = file.url?.trim();
    if (file.type === "html" && !file.content?.trim() && (!url || url === "about:blank")) return reveal;
    return (
        <>
            {reveal}
            <Dialog>
                <DialogTrigger asChild>{button}</DialogTrigger>
                <DialogContent
                    aria-describedby={undefined}
                    showCloseButton={false}
                    className="flex h-[94dvh] w-[96vw] max-w-none flex-col gap-0 overflow-hidden p-0 sm:max-w-none"
                >
                    <CompactDialogHeader title={file.title} actions={reveal} />
                    <div className="min-h-0 min-w-0 flex-1 overflow-auto">
                        <PreviewFileContent file={file} expanded />
                    </div>
                </DialogContent>
            </Dialog>
        </>
    );
}

export function PreviewFileResources({ request, onChange }: {
    request: PreviewFileRequest;
    onChange: (request: PreviewFileRequest) => void;
}) {
    const [open, setOpen] = useState(false);
    if (!hasActionablePreviewResources(request.externalResources)) return null;
    return (
        <>
            <Button type="button" variant="ghost" size="sm" className="h-6 gap-1 px-2 text-xs"
                onClick={() => setOpen(true)}>
                <Globe className="size-3.5" />
                加载外部资源
            </Button>
            <PreviewExternalResourcesDialog<unknown, PreviewFileRequest>
                externalResources={request.externalResources} open={open} onOpenChange={setOpen}
                onAuthorized={(result: PreviewResourceAuthorizationResult<unknown, PreviewFileRequest>) => {
                    if (result.previewFile) onChange(result.previewFile);
                }}
            />
        </>
    );
}

export function PreviewFileCard({
    request,
    isOpen,
}: PreviewFileCardProps) {
    // 与 preview_code 一致：只有最新一轮的预览默认展开，进入新一轮后旧预览自动收起。
    const isLatestTurn = useIsLatestMessageTurn();
    const [activeTab, setActiveTab] = useState(0);
    const [collapsed, setCollapsed] = useState(!isLatestTurn);
    const [currentRequest, setCurrentRequest] = useState<PreviewFileRequest | null>(request);
    const bodyId = useId();

    useEffect(() => {
        if (request?.files.length) {
            setActiveTab(0);
        }
        setCurrentRequest(request);
    }, [request]);

    useEffect(() => {
        setCollapsed(!isLatestTurn);
    }, [isLatestTurn, request?.request_id]);

    if (!currentRequest || !isOpen) return null;

    const viewMode = currentRequest.viewMode ?? "tabs";
    const files = currentRequest.files;
    const useTabs = viewMode === "tabs" && files.length > 1;
    const activeIndex = Math.min(activeTab, Math.max(files.length - 1, 0));
    const activeFile = useTabs ? files[activeIndex] : undefined;
    const headerFile = activeFile ?? (files.length === 1 ? files[0] : undefined);
    const origin = currentRequest.metadata?.origin;

    // 只共享已经成功显示的新地址，避免把损坏的图片反复当成新请求重试。
    function rememberImage(file: PreviewFileItem, url: string) {
        setCurrentRequest(current => {
            if (!current?.files.includes(file)) return current;
            return { ...current, files: current.files.map(item => item === file ? { ...item, url } : item) };
        });
    }

    const renderHeading = () => {
        if (useTabs) {
            return (
                <nav className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto" aria-label="文件列表">
                    {files.map((file, index) => (
                        <button
                            key={`${file.title}-${index}`}
                            type="button"
                            className={cn(PILL_CLASS, pillState(index === activeIndex))}
                            aria-current={index === activeIndex ? "page" : undefined}
                            onClick={() => {
                                setActiveTab(index);
                                setCollapsed(false);
                            }}
                        >
                            {fileTypeIcon(file.type)}
                            <span className="max-w-[180px] truncate">{file.title}</span>
                        </button>
                    ))}
                </nav>
            );
        }
        if (files.length === 1) {
            return (
                <>
                    {fileTypeIcon(files[0].type)}
                    <span className="min-w-0 truncate font-medium text-foreground">{files[0].title}</span>
                </>
            );
        }
        return (
            <>
                <Files className="h-3.5 w-3.5 shrink-0" />
                <span className="font-medium text-foreground">
                    {files.length > 0 ? `${files.length} 个文件` : "文件预览"}
                </span>
            </>
        );
    };

    const renderBody = () => {
        if (activeFile) {
            return (
                <>
                    <FileDescription text={activeFile.description} />
                    <PreviewFileContent file={activeFile} />
                </>
            );
        }
        if (files.length === 0) {
            return <div className="px-3 py-3 text-sm text-muted-foreground">暂无可预览文件。</div>;
        }
        if (files.length === 1) {
            return (
                <>
                    <FileDescription text={files[0].description} />
                    <PreviewFileContent file={files[0]} />
                </>
            );
        }
        // list / grid：每个文件一个小节，用细分隔线区分，标题行与卡片标题同一层级感。
        return (
            <div
                className={cn(
                    "divide-y divide-border/60",
                    viewMode === "grid" && "lg:grid lg:grid-cols-2 lg:gap-px lg:divide-y-0 lg:bg-border/60",
                )}
            >
                {files.map((file, index) => (
                    <section key={`${file.title}-${index}`} className="min-w-0 bg-card">
                        <div className="flex min-w-0 items-center gap-1.5 px-3 pt-2 text-xs text-muted-foreground">
                            {fileTypeIcon(file.type)}
                            <span className="truncate font-medium text-foreground">{file.title}</span>
                            <div className="ml-auto flex shrink-0 items-center">
                                <FilePreviewActions file={file} conversationId={currentRequest.conversation_id} />
                            </div>
                        </div>
                        <FileDescription text={file.description} />
                        <div className="pt-1">
                            <PreviewFileContent file={file} />
                        </div>
                    </section>
                ))}
            </div>
        );
    };

    const card = (
        <LocalImageContext.Provider
            key={currentRequest.request_id}
            value={{ conversationId: currentRequest.conversation_id, onLoaded: rememberImage }}
        >
            <div className={cn(CARD_CLASS, "min-w-0 max-w-5xl")}>
                <div className={cn(CARD_HEADER_CLASS, collapsed && "border-b-0")}>
                    {renderHeading()}
                    {origin && (
                        <span className="hidden min-w-0 max-w-[40%] truncate sm:inline" title={`来源：${origin}`}>
                            {origin}
                        </span>
                    )}
                    <div className="ml-auto flex shrink-0 items-center gap-0.5">
                        {headerFile && (
                            <FilePreviewActions file={headerFile} conversationId={currentRequest.conversation_id} />
                        )}
                        <PreviewFileResources request={currentRequest} onChange={setCurrentRequest} />
                        <Button
                            type="button"
                            variant="ghost"
                            size="icon"
                            className="size-6 text-muted-foreground"
                            aria-label={collapsed ? "展开预览" : "收起预览"}
                            title={collapsed ? "展开预览" : "收起预览"}
                            aria-expanded={!collapsed}
                            aria-controls={bodyId}
                            onClick={() => setCollapsed((value) => !value)}
                        >
                            <ChevronDown className={cn("size-3.5 transition-transform", !collapsed && "rotate-180")} />
                        </Button>
                    </div>
                </div>
                <div id={bodyId} hidden={collapsed}>
                    {renderBody()}
                </div>
            </div>
        </LocalImageContext.Provider>
    );

    return (
        <div
            className="w-full flex justify-center"
            data-message-item
            data-message-type="ui_interaction_preview_file"
            data-request-id={currentRequest.request_id}
        >
            {card}
        </div>
    );
}
