import { useEffect, useMemo, useState, type ReactNode } from "react";
import ReactMarkdown from "react-markdown";
import { useIsLatestMessageTurn } from "@/components/conversation/messageTurnContext";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import {
    ArrowLeftRight,
    BookmarkPlus,
    Check,
    ChevronDown,
    CircleCheck,
    Columns2,
    Copy,
    Diff,
    ExternalLink,
    FileText,
    Globe,
    ImageIcon,
    Layers,
    LayoutGrid,
    Loader2,
    Maximize2,
    Monitor,
    Package,
    PanelRightOpen,
    PanelTop,
    RefreshCw,
    Smartphone,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Checkbox } from "@/components/ui/checkbox";
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { CompactDialogHeader, Dialog, DialogContent } from "@/components/ui/dialog";
import { useIsMobilePlatform } from "@/hooks/use-platform";
import { useIsMobile } from "@/hooks/use-mobile";
import { cn } from "@/utils/utils";
import { toast } from "sonner";
import type { McpToolComponentProps } from "@/services/mcpToolComponentRegistry";
import {
    diffChoices,
    partialChoices,
    type ChoiceCard,
    type ChoiceDecision,
    type ChoiceRequest,
    type Candidate,
} from "@/utils/presentChoices";
import { ChoicePreview, previewReference, type PreviewSizing } from "./ChoicePreview";
import { ChoiceIconButton, ChoiceSegmented, ChoiceToggle, type SegmentOption } from "./ChoiceControls";
import SaveArtifactDialog from "@/components/SaveArtifactDialog";

type Layout = ChoiceRequest["layout"];
const LAYOUTS: SegmentOption<Layout>[] = [
    { value: "tabs", label: "标签页", icon: <PanelTop /> },
    { value: "split", label: "并排", icon: <Columns2 /> },
    { value: "grid", label: "网格", icon: <LayoutGrid /> },
];
const VIEWPORTS: SegmentOption<"desktop" | "phone">[] = [
    { value: "desktop", label: "桌面宽度", icon: <Monitor /> },
    { value: "phone", label: "手机宽度", icon: <Smartphone /> },
];

/** 与 PreviewFileCard / AskUserQuestionCard 统一的外观：细边框 + 紧凑两栏结构，避免 .prose 标签样式干扰。 */
const CARD_CLASS =
    "my-2 w-full max-w-5xl min-w-0 overflow-hidden rounded-lg border border-border bg-card text-card-foreground";
const CARD_HEADER_CLASS =
    "space-y-1.5 border-b border-border/60 px-3 py-2 text-xs text-muted-foreground";
const CARD_FOOTER_CLASS = "flex flex-wrap items-center gap-2 border-t border-border/60 px-3 py-2";
const PILL_CLASS = "inline-flex shrink-0 items-center rounded-md text-xs transition-colors";
const pillState = (active: boolean) =>
    active
        ? "bg-background font-medium text-foreground shadow-2xs"
        : "text-muted-foreground hover:bg-background/50 hover:text-foreground";
const MULTI_GRID_CLASS =
    "grid grid-cols-2 gap-0 bg-card [&>*:nth-child(odd)]:border-r [&>*:nth-child(odd)]:border-border/60 [&>*:nth-child(n+3)]:border-t [&>*:nth-child(n+3)]:border-border/60";
const INLINE_ERROR_MAX_LEN = 24;
const LONG_TAB_TITLE_LEN = 14;

function candidateTypeIcon(type?: Candidate["type"]) {
    switch (type) {
        case "image":
            return <ImageIcon className="size-3.5 shrink-0" />;
        case "html":
            return <Globe className="size-3.5 shrink-0" />;
        case "artifact":
            return <Package className="size-3.5 shrink-0" />;
        default:
            return <FileText className="size-3.5 shrink-0" />;
    }
}

type ChoicesCardProps = McpToolComponentProps & { requestId?: string };

export default function InlineChoicesCard(props: ChoicesCardProps) {
    const cid = props.conversationId ?? props.currentToolCall?.conversation_id;
    const callId = props.callId ?? props.currentToolCall?.call_id;
    // 首次登记只补上编号；同一位置换成另一条调用时，整张卡及其中的预览都要重置。
    const [binding, setBinding] = useState({ callId, generation: 0 });
    if (callId !== binding.callId) {
        const generation = binding.callId === undefined ? binding.generation : binding.generation + 1;
        setBinding({ callId, generation });
    }
    const key = JSON.stringify([cid, props.requestId, props.llmCallId, binding.generation]);
    return <ChoicesCard key={key} {...props} conversationId={cid} callId={callId} />;
}

/** 单选作答时候选列表即单选组，候选头部的 RadioGroupItem 依赖它提供选中状态。 */
function CandidateList({
    className,
    radio,
    value,
    onValueChange,
    children,
}: {
    className: string;
    radio: boolean;
    value: string;
    onValueChange: (id: string) => void;
    children: ReactNode;
}) {
    // 始终用同一个容器元素：作答前后（流式 → 可选）切换时不能重挂候选，否则预览 iframe 会重新加载。
    // 不作单选时去掉 radiogroup 语义（Radix 让传入的 role 覆盖默认值）。
    return (
        <RadioGroup className={className || "block gap-0"} value={value} onValueChange={onValueChange}
            role={radio ? undefined : "presentation"}>
            {children}
        </RadioGroup>
    );
}

function ChoicesCard(props: ChoicesCardProps) {
    const cid = props.conversationId;
    const callId = props.callId;
    const [record, setRecord] = useState<ChoiceCard | null>(null);
    const [error, setError] = useState("");
    const [busy, setBusy] = useState(false);
    const [selected, setSelected] = useState<string[]>([]);
    const [feedback, setFeedback] = useState("");
    const latestTurn = useIsLatestMessageTurn(false);
    const [expanded, setExpanded] = useState(latestTurn);
    useEffect(() => setExpanded(latestTurn), [latestTurn, record?.request_id]);
    const [active, setActive] = useState(0);
    const [other, setOther] = useState(1);
    const [layout, setLayout] = useState<Layout>();
    const [diff, setDiff] = useState(false);
    const [large, setLarge] = useState(false);
    const [phone, setPhone] = useState(false);
    const [save, setSave] = useState<Candidate>();
    const mobile = useIsMobilePlatform(),
        narrow = useIsMobile();
    const raw = props.parameters ?? props.currentToolCall?.parameters ?? "";
    const partial = useMemo(() => partialChoices(raw), [raw]);
    useEffect(() => {
        let live = true,
            revision = 0;
        if (!cid || (!callId && !props.requestId)) return;
        const refresh = async () => {
            const ticket = ++revision;
            try {
                const value = await invoke<ChoiceCard | null>("get_present_choices", {
                    conversationId: cid,
                    requestId: props.requestId,
                    callId,
                });
                if (live && ticket === revision) setRecord(value);
            } catch (e) {
                if (live) setError(String(e));
            }
        };
        const off = listen<number>("present-choices-changed", (e) => {
            if (e.payload === cid) void refresh();
        });
        void off.then(refresh).catch((e) => {
            if (live) setError(String(e));
        });
        return () => {
            live = false;
            void off.then((fn) => fn()).catch(console.error);
        };
    }, [cid, callId, props.requestId]);
    const req = record?.request ?? partial;
    const candidates = Array.isArray(req.candidates) ? req.candidates : [];
    const chosen = record?.decision?.selected_ids ?? selected;
    const done = record?.decision;
    const planned = req.expected_count || req.candidate_titles?.length;
    const count = record
        ? candidates.length
        : Math.min(
              6,
              Math.max(
                  candidates.length,
                  planned ?? 0,
                  !planned && props.isStreaming && partial.completedCount === candidates.length
                      ? candidates.length + 1
                      : 0
              )
          );
    const title = (i: number) => candidates[i]?.title || req.candidate_titles?.[i] || "候选 " + (i + 1);
    const callState = callId ? props.mcpToolCallStates?.get(callId) : undefined;
    const terminal = record
        ? record.error
        : props.error ||
          callState?.error ||
          props.currentToolCall?.error ||
          ((callState?.status ?? props.status) === "failed"
              ? "工具调用在候选快照登记前结束，执行记录未提供错误原因。"
              : undefined);
    const mode = narrow ? "tabs" : (layout ?? req.layout ?? "tabs");
    const current = candidates[active];
    const second = candidates[other];
    const actions = Boolean(record && !done && !terminal);
    const unready = candidates.some((c) => c.content == null);
    const touch = mobile ? "min-h-11" : undefined;
    const differs =
        current &&
        second &&
        active !== other &&
        [current, second].every((c) => ["text", "markdown"].includes(c.type));
    const diffRows = useMemo(() => diff && differs ? diffChoices(current.content ?? "", second.content ?? "") : [],
        [diff, differs, current?.content, second?.content]);
    async function submit(status: ChoiceDecision["status"]) {
        if (!record || busy) return;
        setBusy(true);
        setError("");
        try {
            await invoke("submit_present_choices_response", {
                conversationId: cid,
                requestId: record.request_id,
                decision: {
                    status,
                    selected_ids: status === "selected" ? selected : [],
                    feedback: req.allow_feedback && status !== "cancelled" ? feedback : undefined,
                },
            });
            const r = await invoke<ChoiceCard>("get_present_choices", {
                conversationId: cid,
                requestId: record.request_id,
            });
            setRecord(r);
            setLarge(false);
            setDiff(false);
        } catch (e) {
            setError(String(e));
        } finally {
            setBusy(false);
        }
    }
    function select(id: string) {
        if (req.selection_mode === "multiple")
            setSelected((prev) => (prev.includes(id) ? prev.filter((v) => v !== id) : [...prev, id]));
        else setSelected([id]);
    }
    const run = async (fn: () => Promise<unknown>, message?: string) => {
        try {
            await fn();
            if (message) toast.success(message);
        } catch (e) {
            setError(String(e));
        }
    };
    /** 单个候选的连带动作，候选卡片头部与已选摘要共用。 */
    function candidateActions(c: Candidate) {
        if (!record || c.content == null) return null;
        const ref = { conversationId: cid!, requestId: record.request_id, candidateId: c.id };
        return (
            <div className="flex shrink-0 items-center gap-0.5">
                <ChoiceIconButton
                    label={c.type === "artifact" ? "复制入口源码" : "复制"}
                    onClick={() => void run(() => writeText(c.content!), "已复制")}
                >
                    <Copy />
                </ChoiceIconButton>
                {["html", "markdown"].includes(c.type) && (
                    <ChoiceIconButton label="收藏" onClick={() => setSave(c)}>
                        <BookmarkPlus />
                    </ChoiceIconButton>
                )}
                {c.type === "artifact" && (
                    <ChoiceIconButton
                        label="发布到侧边栏"
                        onClick={() => void run(() => invoke("publish_choice_project", ref), "已发布到侧边栏")}
                    >
                        <PanelRightOpen />
                    </ChoiceIconButton>
                )}
                {!mobile && (
                    <ChoiceIconButton
                        label="独立窗口打开"
                        onClick={() =>
                            void run(() =>
                                invoke("run_artifacts", {
                                    lang: "html",
                                    inputStr: previewReference(ref),
                                    conversationId: cid,
                                })
                            )
                        }
                    >
                        <ExternalLink />
                    </ChoiceIconButton>
                )}
            </div>
        );
    }
    const canDiff = candidates.filter((c) => ["markdown", "text"].includes(c.type)).length >= 2;
    const visual = candidates.some((c) => c.type !== "text");
    const showInlineComparison = (!done || expanded) && !large;
    const splitRight = active === other && count > 1 ? (active + 1) % count : other;
    const shownIndices =
        mode === "grid"
            ? Array.from({ length: count }, (_, i) => i)
            : mode === "split"
              ? count > 1
                  ? [active, splitRight]
                  : count === 1
                    ? [0]
                    : []
              : [active];
    const errorMessage = error || terminal || "";
    const inlineError = Boolean(
        errorMessage && errorMessage.length <= INLINE_ERROR_MAX_LEN && !errorMessage.includes("\n"),
    );
    const blockError = Boolean(errorMessage && !inlineError);

    function pickLeft(n: number) {
        if (mode === "split" && n === splitRight) setOther(active);
        setActive(n);
    }
    function pickRight(n: number) {
        if (mode === "split" && n === active) setActive(splitRight);
        setOther(n);
    }
    function swapSides() {
        const right = mode === "split" ? splitRight : other;
        setActive(right);
        setOther(active);
    }

    function picker(label: string, value: number, change: (n: number) => void, className?: string) {
        return (
            <Select value={String(value)} onValueChange={(v) => change(Number(v))}>
                <SelectTrigger
                    aria-label={label}
                    size={mobile ? "default" : "sm"}
                    className={cn(
                        "max-w-48 border-border/70 bg-background px-2 text-xs shadow-none",
                        mobile ? "data-[size=default]:h-11 text-sm" : "data-[size=sm]:h-6",
                        className,
                    )}
                >
                    <SelectValue />
                </SelectTrigger>
                <SelectContent>
                    {Array.from({ length: count }, (_, i) => (
                        <SelectItem key={i} value={String(i)}>
                            {title(i)}
                        </SelectItem>
                    ))}
                </SelectContent>
            </Select>
        );
    }

    function candidateAt(i: number, slot: number, inDialog: boolean) {
        const c = candidates[i];
        const previewSizing: PreviewSizing = !inDialog ? "inline" : mode === "grid" ? "grow" : "fill";
        const isFill = previewSizing === "fill";
        if (!c)
            return (
                <div
                    key={i}
                    className={cn(
                        "flex min-h-24 items-center justify-center gap-1.5 bg-card px-3 py-6 text-xs text-muted-foreground",
                        isFill && "min-h-0 flex-1",
                    )}
                >
                    <Loader2 className="size-3.5 animate-spin" />
                    <span>{title(i)} · 等待生成…</span>
                </div>
            );
        const ref = { conversationId: cid!, requestId: record?.request_id ?? "", candidateId: c.id };
        const picked = chosen.includes(c.id);
        // 正式快照稍后才分配 request_id；流式阶段和快照使用同一工具调用下的候选身份。
        const candidateKey = JSON.stringify([c.id, c.type]);
        const fullTitle = title(i);
        const showFullTitleInCaption = mode === "tabs" && fullTitle.length > LONG_TAB_TITLE_LEN;
        const showColumnHeader = mode !== "tabs";
        const isSplit = mode === "split";
        const previewFlex = isFill ? "min-h-0 flex-1" : "flex-auto";
        return (
            <article key={candidateKey} className={cn("flex min-w-0 flex-col bg-card", isFill && "min-h-0 flex-1")}>
                {showColumnHeader && (
                    <div
                        className={cn(
                            "flex shrink-0 min-w-0 items-center gap-2 border-b border-border/60 px-3 py-1.5 text-xs text-muted-foreground transition-colors",
                            picked && "bg-muted/45",
                        )}
                    >
                        {isSplit ? (
                            <div className="flex min-w-0 flex-1 items-center gap-1.5">
                                {actions &&
                                    (req.selection_mode === "multiple" ? (
                                        <Checkbox
                                            aria-label={"选择 " + fullTitle}
                                            checked={picked}
                                            onCheckedChange={() => select(c.id)}
                                        />
                                    ) : (
                                        <RadioGroupItem aria-label={"选择 " + fullTitle} value={c.id} />
                                    ))}
                                {picker(
                                    slot === 0 ? "版本" : "对照版本",
                                    slot === 0 ? active : splitRight,
                                    slot === 0 ? pickLeft : pickRight,
                                    "min-w-0 max-w-56 font-medium text-foreground",
                                )}
                                {slot === 0 && count > 1 && (
                                    <ChoiceIconButton label="交换两侧版本" onClick={swapSides}>
                                        <ArrowLeftRight />
                                    </ChoiceIconButton>
                                )}
                                {picked && !actions && (
                                    <span className="inline-flex shrink-0 items-center gap-0.5 rounded bg-muted px-1.5 py-0.5 text-[11px] font-medium text-foreground">
                                        <Check className="size-3" />
                                        已选
                                    </span>
                                )}
                            </div>
                        ) : (
                            <label className={cn("flex min-w-0 flex-1 items-center gap-2", actions && "cursor-pointer")}>
                                {actions &&
                                    (req.selection_mode === "multiple" ? (
                                        <Checkbox
                                            aria-label={"选择 " + fullTitle}
                                            checked={picked}
                                            onCheckedChange={() => select(c.id)}
                                        />
                                    ) : (
                                        <RadioGroupItem aria-label={"选择 " + fullTitle} value={c.id} />
                                    ))}
                                {!actions && candidateTypeIcon(c.type)}
                                <span className="min-w-0 truncate font-medium text-foreground">{fullTitle}</span>
                                {picked && !actions && (
                                    <span className="inline-flex shrink-0 items-center gap-0.5 rounded bg-muted px-1.5 py-0.5 text-[11px] font-medium text-foreground">
                                        <Check className="size-3" />
                                        已选
                                    </span>
                                )}
                            </label>
                        )}
                        {candidateActions(c)}
                    </div>
                )}
                <div className={cn("flex min-w-0 flex-col", previewFlex, phone ? "bg-muted/25 p-3" : "w-full")}>
                    <div
                        className={cn(
                            "flex min-w-0 flex-col",
                            previewFlex,
                            phone
                                ? "mx-auto w-full max-w-[390px] overflow-hidden rounded-md border border-border/60 bg-background shadow-2xs"
                                : "w-full",
                        )}
                    >
                        {record ||
                        (i < (partial.completedCount ?? 0) && c.content != null && c.type !== "artifact") ? (
                            <ChoicePreview candidate={c} reference={ref} sizing={previewSizing} />
                        ) : c.type === "markdown" ? (
                            <div
                                className={cn(
                                    "prose prose-sm max-w-none overflow-auto px-3 py-2.5 dark:prose-invert [&>:first-child]:mt-0! [&>:last-child]:mb-0!",
                                    previewFlex,
                                )}
                            >
                                <ReactMarkdown
                                    skipHtml
                                    components={{
                                        img: ({ alt }) => <span>{alt}</span>,
                                        a: ({ children }) => <span>{children}</span>,
                                    }}
                                >
                                    {c.content ?? ""}
                                </ReactMarkdown>
                            </div>
                        ) : (
                            <div
                                className={cn(
                                    "overflow-auto bg-muted/20 px-3 py-2.5 text-sm leading-6 whitespace-pre-wrap break-words text-muted-foreground",
                                    previewFlex,
                                    !inDialog && "max-h-72",
                                )}
                            >
                                {c.type === "image" || c.type === "artifact"
                                    ? "正在准备候选…"
                                    : c.content || "生成中…"}
                            </div>
                        )}
                    </div>
                </div>
                {(c.summary || showFullTitleInCaption) && (
                    <div className="shrink-0 border-t border-border/50 px-3 py-2 text-xs leading-5 text-muted-foreground">
                        {showFullTitleInCaption && (
                            <span className="font-medium text-foreground">
                                {fullTitle}
                                {c.summary ? " — " : ""}
                            </span>
                        )}
                        {c.summary}
                    </div>
                )}
            </article>
        );
    }

    function candidateTabsBar() {
        const pending = (i: number) => !record && !terminal && i >= (partial.completedCount ?? 0);
        return (
            <div className="flex shrink-0 min-w-0 items-center gap-2 border-b border-border/60 bg-muted/20 px-3 py-1.5">
                <div
                    role="tablist"
                    aria-label="候选版本"
                    className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto"
                >
                    {Array.from({ length: count }, (_, i) => {
                        const c = candidates[i];
                        const id = c?.id;
                        const isActive = i === active;
                        const picked = Boolean(id && chosen.includes(id));
                        return (
                            <div
                                key={i}
                                className={cn(PILL_CLASS, mobile ? "h-9" : "h-6", pillState(isActive))}
                            >
                                {actions && c && (
                                    <span className="inline-flex shrink-0 items-center pl-1.5">
                                        {req.selection_mode === "multiple" ? (
                                            <Checkbox
                                                aria-label={"选择 " + title(i)}
                                                checked={picked}
                                                onCheckedChange={() => select(c.id)}
                                                className="size-3.5"
                                            />
                                        ) : (
                                            <RadioGroupItem
                                                aria-label={"选择 " + title(i)}
                                                value={c.id}
                                                className="size-3.5"
                                            />
                                        )}
                                    </span>
                                )}
                                <button
                                    type="button"
                                    role="tab"
                                    aria-selected={isActive}
                                    onClick={() => setActive(i)}
                                    className={cn(
                                        "inline-flex h-full items-center gap-1 text-xs",
                                        actions && c ? "pl-1.5 pr-2" : "px-2",
                                    )}
                                >
                                    {pending(i) ? (
                                        <Loader2 className="size-3 animate-spin" />
                                    ) : !actions && picked ? (
                                        <Check className="size-3" />
                                    ) : !actions ? (
                                        candidateTypeIcon(c?.type)
                                    ) : null}
                                    <span className="max-w-[180px] truncate">{title(i)}</span>
                                </button>
                            </div>
                        );
                    })}
                </div>
                {current && candidateActions(current)}
            </div>
        );
    }

    function toolbar(inDialog: boolean) {
        const hasLayout = !narrow;
        const hasViewport = Boolean(record && visual);
        const hasDiff = Boolean(record && canDiff);
        const hasFullscreen = Boolean(record && !inDialog);
        if (!hasLayout && !hasViewport && !hasDiff && !hasFullscreen) return null;
        return (
            <div className="flex flex-wrap items-center gap-3">
                {hasLayout && (
                    <ChoiceSegmented label="视图布局" value={mode} options={LAYOUTS} onChange={setLayout} />
                )}
                {hasViewport && (
                    <ChoiceSegmented
                        label="预览宽度"
                        value={phone ? "phone" : "desktop"}
                        options={VIEWPORTS}
                        onChange={(v) => setPhone(v === "phone")}
                    />
                )}
                {hasDiff && (
                    <ChoiceToggle label="对比差异" pressed={diff} onPressedChange={setDiff}>
                        <Diff />
                    </ChoiceToggle>
                )}
                {hasFullscreen && (
                    <ChoiceIconButton label="全屏对比" onClick={() => setLarge(true)}>
                        <Maximize2 />
                    </ChoiceIconButton>
                )}
            </div>
        );
    }

    function comparisonBody(inDialog: boolean) {
        const showDialogIntro = inDialog && Boolean(blockError || req.prompt || (record?.recovered && actions));
        const isMulti = mode !== "tabs" && shownIndices.length > 1;
        const dialogGridScrolls = inDialog && !diff && mode === "grid";
        const listContainerClass = inDialog
            ? isMulti
                ? dialogGridScrolls
                    ? cn(MULTI_GRID_CLASS, "flex-1")
                    : cn(MULTI_GRID_CLASS, "min-h-0 flex-1 grid-rows-[minmax(0,1fr)]")
                : "flex min-h-0 flex-1 flex-col"
            : isMulti
              ? MULTI_GRID_CLASS
              : "block";
        return (
            <div
                className={cn(
                    "min-w-0",
                    inDialog && (dialogGridScrolls ? "flex min-h-full flex-col" : "flex min-h-0 flex-1 flex-col"),
                )}
            >
                {showDialogIntro && (
                    <div className="shrink-0 space-y-1 border-b border-border/60 px-4 py-2 text-xs leading-5 text-muted-foreground">
                        {blockError && (
                            <div role="alert" className="text-destructive">
                                {errorMessage}
                            </div>
                        )}
                        {req.prompt && <div>{req.prompt}</div>}
                        {record?.recovered && actions && (
                            <div>这是重启前的请求。提交后，管家将按本次回答继续。</div>
                        )}
                    </div>
                )}
                {diff && (
                    <div className="flex shrink-0 flex-wrap items-center gap-1.5 border-b border-border/60 bg-muted/20 px-3 py-1.5 text-xs">
                        {picker("版本", active, setActive)}
                        <ChoiceIconButton label="交换两侧版本" onClick={swapSides}>
                            <ArrowLeftRight />
                        </ChoiceIconButton>
                        {picker("对照版本", other, setOther)}
                    </div>
                )}
                {diff ? (
                    differs ? (
                        <div
                            className={cn(
                                "overflow-auto bg-muted/20 py-1 font-mono text-xs leading-5 whitespace-pre-wrap break-words text-foreground",
                                inDialog ? "min-h-0 flex-1" : "max-h-[65vh]",
                            )}
                        >
                            {diffRows.map((r, i) => (
                                <div
                                    key={i}
                                    className={cn(
                                        "px-3 py-0.5",
                                        r.kind === "add"
                                            ? "bg-emerald-500/12"
                                            : r.kind === "remove"
                                              ? "bg-rose-500/12"
                                              : "",
                                    )}
                                >
                                    <span className="select-none text-muted-foreground">
                                        {r.kind === "add" ? "+ " : r.kind === "remove" ? "− " : "  "}
                                    </span>
                                    {r.parts
                                        ? r.parts.map((part, j) =>
                                              part.kind === "remove" ? (
                                                  <del key={j} className="rounded-[2px] bg-rose-500/25 px-0.5 no-underline">
                                                      {part.text}
                                                  </del>
                                              ) : part.kind === "add" ? (
                                                  <ins key={j} className="rounded-[2px] bg-emerald-500/25 px-0.5 no-underline">
                                                      {part.text}
                                                  </ins>
                                              ) : (
                                                  part.text
                                              ),
                                          )
                                        : r.text}
                                </div>
                            ))}
                        </div>
                    ) : (
                        <div className="px-3 py-4 text-xs text-muted-foreground">请选择两个不同的文本版本。</div>
                    )
                ) : (
                    <CandidateList
                        className={
                            inDialog
                                ? dialogGridScrolls
                                    ? "flex flex-1 flex-col gap-0"
                                    : "flex min-h-0 flex-1 flex-col gap-0"
                                : "block gap-0"
                        }
                        radio={actions && req.selection_mode !== "multiple"}
                        value={chosen[0] ?? ""}
                        onValueChange={select}
                    >
                        {mode === "tabs" && candidateTabsBar()}
                        <div className={listContainerClass}>
                            {shownIndices.map((idx, slot) => candidateAt(idx, slot, inDialog))}
                        </div>
                    </CandidateList>
                )}
                {!record && !terminal && (
                    <div className="flex shrink-0 items-center gap-1.5 border-t border-border/60 px-3 py-2 text-xs text-muted-foreground">
                        <Loader2 className="size-3 animate-spin" />
                        <span>
                            {!props.isStreaming
                                ? "正在准备候选…"
                                : req.expected_count || req.candidate_titles?.length
                                  ? `已生成 ${partial.completedCount ?? 0} / ${count}`
                                  : "正在生成下一个方案…"}
                        </span>
                    </div>
                )}
            </div>
        );
    }

    function actionsFooter(className?: string) {
        return (
            <footer className={cn(CARD_FOOTER_CLASS, className)}>
                {req.allow_feedback && (
                    <Input
                        className={cn("h-8 min-w-48 flex-1 text-xs", mobile && "h-11 text-sm")}
                        aria-label="补充意见"
                        placeholder="补充意见（选填）"
                        value={feedback}
                        onChange={(e) => setFeedback(e.target.value)}
                    />
                )}
                <div className="ml-auto flex flex-wrap items-center gap-1.5">
                    <Button
                        size="sm"
                        className={cn("text-muted-foreground", touch)}
                        variant="ghost"
                        disabled={busy}
                        onClick={() => void submit("cancelled")}
                    >
                        取消
                    </Button>
                    <Button
                        size="sm"
                        className={touch}
                        variant="outline"
                        disabled={busy || unready}
                        onClick={() => void submit("rejected")}
                    >
                        <RefreshCw className="size-3.5" />
                        重新生成
                    </Button>
                    <Button
                        size="sm"
                        className={touch}
                        disabled={busy || !selected.length || unready}
                        onClick={() => void submit("selected")}
                    >
                        <Check className="size-3.5" />
                        确认选择{selected.length > 1 ? `（${selected.length}）` : ""}
                    </Button>
                </div>
            </footer>
        );
    }

    const hasBodyBelowHeader = Boolean(done || showInlineComparison);

    return (
        <section className={CARD_CLASS} aria-label="候选方案对比">
            <header className={cn(CARD_HEADER_CLASS, !hasBodyBelowHeader && "border-b-0")}>
                <div className="flex min-w-0 flex-wrap items-center gap-2">
                    <div className="flex min-w-0 flex-1 items-center gap-2">
                        {done?.status === "selected" ? (
                            <CircleCheck className="size-3.5 shrink-0" />
                        ) : (
                            <Layers className="size-3.5 shrink-0" />
                        )}
                        <span className="min-w-0 truncate font-medium text-foreground">
                            {req.title || "选择方案"}
                        </span>
                        {inlineError && (
                            <span
                                role="alert"
                                title={errorMessage}
                                className="inline-flex max-w-full shrink-0 items-center truncate rounded-full bg-destructive/10 px-2 py-0.5 text-[11px] font-medium text-destructive"
                            >
                                {errorMessage}
                            </span>
                        )}
                    </div>
                    <div className="ml-auto flex shrink-0 items-center gap-2.5">
                        {showInlineComparison && toolbar(false)}
                        {done && (
                            <ChoiceIconButton
                                label={expanded ? "收起候选" : `展开全部候选（${count}）`}
                                onClick={() => setExpanded(!expanded)}
                            >
                                <ChevronDown className={cn("transition-transform", expanded && "rotate-180")} />
                            </ChoiceIconButton>
                        )}
                    </div>
                </div>
                {blockError && (
                    <div role="alert" className="text-xs leading-5 text-destructive">
                        {errorMessage}
                    </div>
                )}
                {showInlineComparison && req.prompt && (
                    <div className="text-xs leading-5 text-muted-foreground">{req.prompt}</div>
                )}
                {showInlineComparison && record?.recovered && actions && (
                    <div className="text-xs leading-5 text-muted-foreground">
                        这是重启前的请求。提交后，管家将按本次回答继续。
                    </div>
                )}
            </header>
            {done && (
                <div
                    className={cn(
                        "space-y-1 px-3 py-2 text-xs",
                        showInlineComparison && "border-b border-border/60 bg-muted/20",
                    )}
                >
                    {done.status === "selected" ? (
                        <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1">
                            <span className="text-muted-foreground">已选择</span>
                            {candidates
                                .filter((c) => chosen.includes(c.id))
                                .map((c) => (
                                    <span
                                        key={c.id}
                                        className="inline-flex min-w-0 items-center gap-1 rounded-md bg-muted/60 px-2 py-0.5 text-foreground"
                                    >
                                        <span className="truncate font-medium">{c.title}</span>
                                        {!expanded && candidateActions(c)}
                                    </span>
                                ))}
                        </div>
                    ) : (
                        <div className="text-muted-foreground">
                            {done.status === "rejected" ? "已要求重新生成" : "已取消"}
                        </div>
                    )}
                    {done.feedback && (
                        <div className="leading-5 text-muted-foreground">补充意见：{done.feedback}</div>
                    )}
                </div>
            )}
            {showInlineComparison && (
                <>
                    {comparisonBody(false)}
                    {actions && actionsFooter()}
                </>
            )}
            {large && (
                <Dialog open onOpenChange={setLarge}>
                    <DialogContent
                        aria-describedby={undefined}
                        showCloseButton={false}
                        className="flex h-[94dvh] w-[96vw] max-w-none flex-col gap-0 overflow-hidden p-0 sm:max-w-none"
                    >
                        <CompactDialogHeader
                            icon={
                                done?.status === "selected" ? (
                                    <CircleCheck className="size-4" />
                                ) : (
                                    <Layers className="size-4" />
                                )
                            }
                            title={req.title || "选择方案"}
                            subtitle={
                                inlineError ? (
                                    <span
                                        role="alert"
                                        title={errorMessage}
                                        className="inline-flex items-center rounded-full bg-destructive/10 px-2 py-0.5 text-[11px] font-medium text-destructive"
                                    >
                                        {errorMessage}
                                    </span>
                                ) : undefined
                            }
                            actions={toolbar(true)}
                        />
                        <div
                            className={cn(
                                "min-h-0 min-w-0 flex-1",
                                !diff && mode === "grid" ? "overflow-y-auto" : "flex flex-col overflow-hidden",
                            )}
                        >
                            {comparisonBody(true)}
                        </div>
                        {actions && actionsFooter("shrink-0 bg-card px-4 py-2.5")}
                    </DialogContent>
                </Dialog>
            )}
            {save && (
                <SaveArtifactDialog
                    isOpen
                    onClose={() => setSave(undefined)}
                    artifactType={save.type}
                    code={save.content ?? ""}
                />
            )}
        </section>
    );
}
