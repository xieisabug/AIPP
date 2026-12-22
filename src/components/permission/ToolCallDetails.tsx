import { memo, type ReactNode } from "react";
import { ChevronDown, CodeXml, FileText, Folder, Info, Shield, Terminal } from "lucide-react";
import { Prism } from "react-syntax-highlighter";
import { oneDark, oneLight } from "react-syntax-highlighter/dist/esm/styles/prism";
import { useCodeTheme } from "@/hooks/useCodeTheme";
import { FileChangeDetails } from "./FileChangeDetails";
import { argumentLabel, argumentLanguage, isCodeArgument, type ToolCallView } from "./toolCallView";

export function PendingMcpDetails({ view, parameters }: { view: ToolCallView; parameters: string }) {
    return <ToolCallDetails view={view}>
        <RawRequestDetails>
            <RawText text={parameters} />
        </RawRequestDetails>
    </ToolCallDetails>;
}

const codeBlockClassName =
    "max-h-56 w-full max-w-full overflow-auto overscroll-contain rounded-md bg-muted/50 px-3 py-2 font-mono text-[13px] text-foreground leading-relaxed whitespace-pre-wrap [overflow-wrap:anywhere]";

// 普通文本同样限制高度，避免超长说明或参数把审批卡撑满。
const textBlockClassName = "block max-h-48 overflow-y-auto overscroll-contain whitespace-pre-wrap [overflow-wrap:anywhere]";

// 只使用 Prism 的语法配色，保留审批卡的背景、等宽字体和长命令换行。
const lightTokens = { ...oneLight, 'pre[class*="language-"]': {} };
const darkTokens = { ...oneDark, 'pre[class*="language-"]': {} };

const HighlightedArgument = memo(function HighlightedArgument({ language, text }: { language: string; text: string }) {
    const { resolvedTheme } = useCodeTheme();
    return <Prism language={language} style={resolvedTheme === "dark" ? darkTokens : lightTokens}
        className={codeBlockClassName} CodeTag="span" codeTagProps={{ style: { whiteSpace: "inherit" } }}>
        {text}
    </Prism>;
});

export function ApprovalFields({ children }: { children: ReactNode }) {
    return <dl className="grid grid-cols-1 items-baseline gap-x-4 gap-y-2.5 p-3.5 text-[13px] @xs:grid-cols-[fit-content(35%)_minmax(0,1fr)]">
        {children}
    </dl>;
}

export function Row({ label, children }: { label: string; children: ReactNode }) {
    return <div className="contents">
        <dt className="pt-px text-muted-foreground [overflow-wrap:anywhere]">{label}</dt>
        <dd className="min-w-0 text-foreground [overflow-wrap:anywhere]">{children}</dd>
    </div>;
}

function ArgumentValue({ view, name, value }: { view: ToolCallView; name: string; value: unknown }) {
    if (typeof value === "boolean") return <>{value ? "是" : "否"}</>;
    if (typeof value === "number") return <>{value}</>;
    if (typeof value === "string") {
        if (!value) return <code>""</code>;
        if (!isCodeArgument(name, value)) return <span className={textBlockClassName}>{value}</span>;
        const language = argumentLanguage(view, name, value);
        if (language && Prism.supportedLanguages.includes(language)) {
            return <HighlightedArgument language={language} text={value} />;
        }
        return <RawText text={value} />;
    }
    return <RawText text={JSON.stringify(value, null, 2)} />;
}

function toolIcon(kind: string) {
    if (kind === "list_directory") return Folder;
    if (kind.endsWith("_file")) return FileText;
    if (kind === "superadmin_execute") return Shield;
    if (["Bash", "bash", "execute_bash", "run_command", "执行命令"].includes(kind)) return Terminal;
    return CodeXml;
}

export function ToolPanel({ title, kind, children }: { title: ReactNode; kind: string; children: ReactNode }) {
    const Icon = toolIcon(kind);
    return <div className="@container min-w-0 overflow-hidden rounded-lg border text-foreground">
        <div className="flex items-start gap-2 border-b bg-muted/45 px-3.5 py-2.5 text-sm">
            <Icon className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden />
            <div data-tool-title="" className="max-h-[4.5rem] min-w-0 overflow-y-auto overscroll-contain font-semibold [overflow-wrap:anywhere]">{title}</div>
        </div>
        {children}
    </div>;
}

export function ToolCallDetails({ view, labels, children }: {
    view: ToolCallView;
    /** 工具自带的参数显示名，优先于内置译名。 */
    labels?: Map<string, string>;
    /** 附在参数后的补充信息，如折叠的原始请求。 */
    children?: ReactNode;
}) {
    const aside = [view.server, view.label ? view.name : undefined].filter(Boolean).join(" · ");
    const title = <>
        <span>{view.label || view.name || "未提供工具名"}</span>
        {aside && <span className="ml-2 text-xs font-normal text-muted-foreground">{aside}</span>}
    </>;
    const context = view.context?.map(([label, value]) =>
        <Row key={label} label={label}><span className={textBlockClassName}>{value}</span></Row>);
    return <div className="min-w-0 space-y-2 text-[13px] text-foreground">
        {view.changes ? <>
            {view.server && <p>{view.server} · {view.name}</p>}
            {view.purpose && <span className={textBlockClassName}>{view.purpose}</span>}
            {!!context?.length && <div className="@container rounded-lg border"><ApprovalFields>{context}</ApprovalFields></div>}
            <FileChangeDetails changes={view.changes} />
        </> : <ToolPanel kind={view.name} title={title}>
            {(view.purpose || view.args.length > 0 || !!context?.length) && <ApprovalFields>
                {view.purpose && <Row label="用途"><span className={textBlockClassName}>{view.purpose}</span></Row>}
                {view.args.map(([key, value]) => key === "command" || key === "CommandLine"
                    ? <div key={key} className="col-span-full min-w-0">
                        <dt className="sr-only">命令</dt>
                        <dd><ArgumentValue view={view} name={key} value={value} /></dd>
                    </div>
                    : <Row key={key} label={argumentLabel(key, labels)}>
                        <ArgumentValue view={view} name={key} value={value} />
                    </Row>)}
                {context}
            </ApprovalFields>}
        </ToolPanel>}
        {children}
    </div>;
}

export function RawRequestDetails({ summary = "请求详情", open, notice, children }: {
    summary?: string; open?: boolean; notice?: ReactNode; children: ReactNode;
}) {
    return <details open={open} className="group/raw text-xs text-muted-foreground">
        <summary className="flex cursor-pointer list-none items-center gap-1.5 py-1.5 select-none hover:text-foreground pointer-coarse:min-h-11">
            {notice && <><Info className="size-4 shrink-0" aria-hidden />{notice}</>}
            <span className="ml-auto shrink-0">{summary}</span>
            <ChevronDown className="size-3.5 shrink-0 group-open/raw:rotate-180" aria-hidden />
        </summary>
        <div className="mt-1 space-y-1.5 [overflow-wrap:anywhere]">{children}</div>
    </details>;
}

export function RawText({ text }: { text: string }) {
    return <pre className={codeBlockClassName}>{text}</pre>;
}
