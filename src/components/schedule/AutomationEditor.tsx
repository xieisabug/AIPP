import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { ArrowDown, ArrowUp, Copy, FolderOpen, GripVertical, Plus, Trash2, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { kindLabel, newStep, parseCommand, type CommandSpec, type Step } from "./automation";

const select = "h-8 w-full min-w-0 rounded-md border bg-background px-2 text-sm";
const label = "flex min-w-0 flex-col gap-1 text-xs";
type Property = { type?: string; description?: string; enum?: unknown[] };
type Tool = {
    name: string;
    description?: string;
    fields: string[];
    schema?: { properties?: Record<string, Property>; required?: string[] };
};
type Catalog = { servers: { id: number; name: string; tools: Tool[] }[] };
export function CommandFields({ value, onChange }: { value: CommandSpec; onChange: (spec: CommandSpec) => void }) {
    const set = (patch: Partial<CommandSpec>) => onChange({ ...value, ...patch });
    const [error, setError] = useState("");
    async function pick(field: "program" | "cwd" | "args") {
        try {
            const path = await open({ multiple: false, directory: field === "cwd" });
            if (typeof path === "string") set(field === "args" ? { args: [...value.args, path] } : { [field]: path });
        } catch (e) {
            setError(String(e));
        }
    }
    return (
        <div className="space-y-2">
            {(["program", "cwd"] as const).map((field) => (
                <label key={field} className={label}>
                    {field === "program" ? "程序" : "工作目录"}
                    <span className="flex gap-1">
                        <Input
                            className="h-8 font-mono text-xs"
                            aria-label={field === "program" ? "程序" : "工作目录"}
                            placeholder={field === "program" ? "程序名或完整路径，可粘贴单条命令" : "完整目录路径"}
                            value={value[field]}
                            onChange={(e) => set({ [field]: e.target.value })}
                            onPaste={(e) => {
                                if (field !== "program" || value.args.length) return;
                                const text = e.clipboardData.getData("text");
                                if (!text.trim().startsWith('"') && /^[A-Za-z]:.*\.exe$/i.test(text.trim())) return;
                                const result = parseCommand(text);
                                if (result?.args.length) {
                                    e.preventDefault();
                                    set({ program: result.program, args: result.args });
                                }
                            }}
                        />
                        <Button
                            type="button"
                            size="icon"
                            variant="outline"
                            className="size-8"
                            title={field === "cwd" ? "选择目录" : "选择程序"}
                            onClick={() => void pick(field)}
                        >
                            <FolderOpen />
                        </Button>
                    </span>
                </label>
            ))}
            <div className="flex items-center gap-2 text-xs">
                参数
                <Button size="sm" type="button" variant="ghost" onClick={() => set({ args: [...value.args, ""] })}>
                    <Plus />
                    添加参数
                </Button>
                <Button size="sm" type="button" variant="ghost" onClick={() => void pick("args")}>
                    <FolderOpen />
                    选择文件
                </Button>
            </div>
            {value.args.map((arg, i) => (
                <div key={i} className="flex gap-1">
                    <Input
                        aria-label={"参数 " + (i + 1)}
                        value={arg}
                        className="h-8 font-mono text-xs"
                        placeholder="一个参数，无需额外引号"
                        onChange={(e) => set({ args: value.args.map((a, j) => (i === j ? e.target.value : a)) })}
                    />
                    <Button
                        variant="ghost"
                        type="button"
                        size="icon"
                        className="size-8"
                        title="移除参数"
                        onClick={() => set({ args: value.args.filter((_, j) => i !== j) })}
                    >
                        <X />
                    </Button>
                </div>
            ))}
            {error && <p role="alert">{error}</p>}
        </div>
    );
}

function JsonField({ value, update, title }: { value: unknown; update: (v: unknown) => void; title: string }) {
    const [raw, setRaw] = useState(() => JSON.stringify(value, null, 2));
    const [bad, setBad] = useState(false);
    return (
        <label className={label}>
            {title}
            <Textarea
                required
                className="min-h-16 font-mono text-xs"
                value={raw}
                onChange={(e) => {
                    setRaw(e.target.value);
                    try {
                        const val = JSON.parse(e.target.value);
                        update(val);
                        setBad(false);
                        e.target.setCustomValidity("");
                    } catch {
                        setBad(true);
                        e.target.setCustomValidity("JSON 格式不正确");
                    }
                }}
            />
            {bad && (
                <span role="alert" className="text-destructive">
                    JSON 格式不正确
                </span>
            )}
        </label>
    );
}

function ToolParameters({
    tool,
    step,
    update,
}: {
    tool?: Tool;
    step: Step;
    update: (params: Record<string, unknown>) => void;
}) {
    const values = step.params ?? {};
    const fields = tool?.schema?.properties;
    const canEdit =
        fields &&
        Object.keys(fields).length > 0 &&
        Object.keys(values).every((k) => Object.hasOwn(fields, k)) &&
        Object.values(fields).every((f) => ["string", "number", "integer", "boolean"].includes(f?.type ?? ""));
    if (!canEdit)
        return (
            <JsonField title="固定参数（JSON）" value={values} update={(v) => update(v as Record<string, unknown>)} />
        );
    return (
        <div className="grid gap-2">
            {Object.entries(fields).map(([key, field]) => {
                const current = values[key];
                const required = tool.schema?.required?.includes(key);
                const numeric = field.type === "integer" || field.type === "number";
                const options = field.enum ?? (field.type === "boolean" ? [true, false] : undefined);
                const set = (value: unknown) => {
                    const next = { ...values, [key]: value };
                    if (value === undefined) delete next[key];
                    update(next);
                };
                if (key === step.input?.field && current === undefined)
                    return (
                        <p key={key} className="text-xs">
                            {key} 将使用前序结果
                        </p>
                    );
                return (
                    <label key={key} className={label}>
                        {key}
                        {required ? "（必填）" : ""}
                        {options ? (
                            <select
                                className={select}
                                value={current === undefined ? "" : JSON.stringify(current)}
                                onChange={(e) => set(e.target.value === "" ? undefined : JSON.parse(e.target.value))}
                            >
                                <option value="">未设置</option>
                                {options.map((v) => (
                                    <option key={JSON.stringify(v)} value={JSON.stringify(v)}>
                                        {String(v)}
                                    </option>
                                ))}
                            </select>
                        ) : (
                            <Input
                                className="h-8"
                                value={current == null ? "" : String(current)}
                                type={numeric ? "number" : "text"}
                                step={field.type === "number" ? "any" : undefined}
                                onChange={(e) =>
                                    set(
                                        e.target.value === ""
                                            ? undefined
                                            : numeric
                                            ? Number(e.target.value)
                                            : e.target.value
                                    )
                                }
                            />
                        )}
                        {field.description && <span className="text-muted-foreground">{field.description}</span>}
                    </label>
                );
            })}
        </div>
    );
}

export function AutomationEditor({
    steps,
    onChange,
    ai,
}: {
    steps: Step[];
    onChange: (steps: Step[]) => void;
    ai: boolean;
}) {
    const [servers, setServers] = useState<Catalog["servers"]>([]);
    const [error, setError] = useState("");
    const [drag, setDrag] = useState<number>();
    const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
    const hasTools = steps.some((s) => s.kind === "mcp");
    useEffect(() => {
        if (!hasTools) return;
        void invoke<Catalog>("tool_grant_catalog")
            .then((c) => setServers(c.servers.filter((s) => s.tools.length)))
            .catch((e) => setError(String(e)));
    }, [hasTools]);
    function move(from: number, to: number) {
        const next = [...steps];
        const [item] = next.splice(from, 1);
        next.splice(to, 0, item);
        onChange(next);
    }
    return (
        <div className="space-y-2" data-steps>
            <div className="flex flex-wrap items-center gap-1">
                <strong className="mr-auto text-sm">{ai ? "必需操作" : "执行步骤"}</strong>
                {(["command", "mcp", "wait"] as const)
                    .filter((k) => !ai || k !== "wait")
                    .map((kind) => (
                        <Button
                            key={kind}
                            size="sm"
                            variant="outline"
                            type="button"
                            disabled={steps.length >= 64}
                            onClick={() => onChange([...steps, newStep(kind)])}
                        >
                            <Plus />
                            {kindLabel[kind]}
                        </Button>
                    ))}
            </div>
            {steps.map((step, i) => {
                const set = (patch: Partial<Step>) => onChange(steps.map((s, j) => (j === i ? { ...s, ...patch } : s)));
                const tools = servers.find((s) => s.id === step.serverId)?.tools ?? [];
                const selected = tools.find((t) => t.name === step.tool);
                const sources = steps.slice(0, i).filter((s) => s.kind !== "wait");
                return (
                    <div
                        key={step.id}
                        className="space-y-3 rounded-lg border p-3"
                        onDragOver={(e) => e.preventDefault()}
                        onDrop={(e) => {
                            e.preventDefault();
                            if (drag !== undefined) move(drag, i);
                            setDrag(undefined);
                        }}
                    >
                        <div className="flex items-center gap-1">
                            <span draggable onDragStart={() => setDrag(i)} onDragEnd={() => setDrag(undefined)}>
                                <GripVertical className="size-4 shrink-0 cursor-grab text-muted-foreground" />
                            </span>
                            <Button
                                size="sm"
                                type="button"
                                variant="ghost"
                                className="shrink-0 px-1"
                                aria-expanded={!collapsed.has(step.id)}
                                onClick={() => {
                                    const next = new Set(collapsed);
                                    if (next.has(step.id)) next.delete(step.id);
                                    else next.add(step.id);
                                    setCollapsed(next);
                                }}
                            >
                                {collapsed.has(step.id) ? "▸" : "▾"} {i + 1}. {kindLabel[step.kind]}
                            </Button>
                            <Input
                                className="mx-1 h-7 min-w-0 border-0 bg-muted/40 text-xs shadow-none"
                                value={step.name}
                                aria-label="步骤名称"
                                maxLength={100}
                                placeholder="步骤名称（可选）"
                                onChange={(e) => set({ name: e.target.value })}
                            />
                            <Button
                                type="button"
                                size="icon"
                                variant="ghost"
                                className="size-7"
                                disabled={!i}
                                title="上移"
                                onClick={() => move(i, i - 1)}
                            >
                                <ArrowUp />
                            </Button>
                            <Button
                                type="button"
                                size="icon"
                                variant="ghost"
                                className="size-7"
                                disabled={i === steps.length - 1}
                                title="下移"
                                onClick={() => move(i, i + 1)}
                            >
                                <ArrowDown />
                            </Button>
                            <Button
                                type="button"
                                size="icon"
                                variant="ghost"
                                className="size-7"
                                title="复制步骤"
                                disabled={steps.length >= 64}
                                onClick={() =>
                                    onChange([
                                        ...steps.slice(0, i + 1),
                                        { ...step, id: crypto.randomUUID() },
                                        ...steps.slice(i + 1),
                                    ])
                                }
                            >
                                <Copy />
                            </Button>
                            <Button
                                type="button"
                                size="icon"
                                variant="ghost"
                                className="size-7"
                                title="删除步骤"
                                onClick={() => onChange(steps.filter((s) => s.id !== step.id))}
                            >
                                <Trash2 />
                            </Button>
                        </div>
                        {collapsed.has(step.id) && (
                            <p className="truncate text-xs text-muted-foreground">
                                {step.command?.program || step.tool || step.seconds + " 秒"}
                            </p>
                        )}
                        {step.input && !sources.some((s) => s.id === step.input?.step) && (
                            <div role="alert" className="text-destructive">
                                引用已失效，请重新选择来源
                            </div>
                        )}
                        <div hidden={collapsed.has(step.id)} className="space-y-3">
                            {step.command && (
                                <CommandFields value={step.command} onChange={(command) => set({ command })} />
                            )}
                            {step.kind === "mcp" && (
                                <>
                                    <div className="grid grid-cols-2 gap-2">
                                        <label className={label}>
                                            应用连接
                                            <select
                                                className={select}
                                                value={step.serverId ?? ""}
                                                onChange={(e) =>
                                                    set({
                                                        serverId: Number(e.target.value),
                                                        tool: undefined,
                                                        params: {},
                                                        input: undefined,
                                                    })
                                                }
                                            >
                                                <option value="">选择已连接的应用</option>
                                                {servers.map((s) => (
                                                    <option key={s.id} value={s.id}>
                                                        {s.name}
                                                    </option>
                                                ))}
                                            </select>
                                        </label>
                                        <label className={label}>
                                            工具
                                            <select
                                                className={select}
                                                value={step.tool ?? ""}
                                                onChange={(e) =>
                                                    set({ tool: e.target.value, params: {}, input: undefined })
                                                }
                                            >
                                                <option value="">选择工具</option>
                                                {tools.map((t) => (
                                                    <option key={t.name}>{t.name}</option>
                                                ))}
                                            </select>
                                        </label>
                                    </div>
                                    {selected && (
                                        <p className="text-xs text-muted-foreground">{selected.description}</p>
                                    )}
                                    <ToolParameters
                                        key={String(step.serverId) + step.tool}
                                        tool={selected}
                                        step={step}
                                        update={(params) => set({ params })}
                                    />
                                    {error && <div role="alert">{error}</div>}
                                </>
                            )}
                            <div className="flex flex-wrap items-center gap-3 text-xs">
                                <label className="flex items-center gap-2">
                                    {step.kind === "wait" ? "等待" : "超时"}
                                    <Input
                                        type="number"
                                        required
                                        min={1}
                                        max={3000}
                                        className="h-7 w-20"
                                        value={step.seconds || ""}
                                        onChange={(e) => set({ seconds: Number(e.target.value) })}
                                    />
                                    秒
                                </label>
                                {!ai && (
                                    <label className="flex items-center gap-1">
                                        <input
                                            type="checkbox"
                                            checked={!!step.continueOnError}
                                            onChange={(e) => set({ continueOnError: e.target.checked })}
                                        />
                                        失败后继续独立步骤
                                    </label>
                                )}
                            </div>
                            {!ai && step.kind !== "wait" && (sources.length > 0 || step.input) && (
                                <label className={label}>
                                    引用前序结果
                                    <select
                                        className={select}
                                        value={step.input?.step ?? ""}
                                        onChange={(e) =>
                                            set({
                                                input: e.target.value
                                                    ? {
                                                          step: e.target.value,
                                                          pointer:
                                                              sources.find((s) => s.id === e.target.value)?.kind ===
                                                              "mcp"
                                                                  ? "/text"
                                                                  : "/stdout",
                                                          field:
                                                              step.kind === "command"
                                                                  ? "stdin"
                                                                  : selected?.fields.find((f) =>
                                                                        ["text", "message", "content", "body"].includes(
                                                                            f
                                                                        )
                                                                    ) ?? "text",
                                                      }
                                                    : undefined,
                                            })
                                        }
                                    >
                                        <option value="">不引用</option>
                                        {sources.map((s) => (
                                            <option key={s.id} value={s.id}>
                                                {steps.indexOf(s) + 1}. {s.name || kindLabel[s.kind]}
                                            </option>
                                        ))}
                                    </select>
                                </label>
                            )}
                            {step.input && (
                                <>
                                    <div className="grid grid-cols-2 gap-2">
                                        <Input
                                            aria-label="来源字段"
                                            value={step.input.pointer}
                                            placeholder="/json/count"
                                            onChange={(e) =>
                                                set({ input: { ...step.input!, pointer: e.target.value } })
                                            }
                                        />
                                        <Input
                                            aria-label="接收字段"
                                            value={step.input.field}
                                            disabled={step.kind === "command"}
                                            onChange={(e) => set({ input: { ...step.input!, field: e.target.value } })}
                                        />
                                    </div>
                                </>
                            )}
                            {step.kind !== "wait" && (
                                <details className="space-y-2 text-xs">
                                    <summary className="cursor-pointer">
                                        成功条件 · {step.kind === "command" ? "退出码为 0" : "工具调用成功"}
                                        {step.contains?.length || step.condition ? "，另有条件" : ""}
                                    </summary>
                                    <label className={label}>
                                        输出必须包含（每行一项）
                                        <Textarea
                                            value={step.contains?.join("\n") ?? ""}
                                            onChange={(e) =>
                                                set({ contains: e.target.value ? e.target.value.split("\n") : [] })
                                            }
                                        />
                                    </label>
                                    <label className={label}>
                                        校验结果字段
                                        <Input
                                            placeholder="/json/count"
                                            value={step.condition?.pointer ?? ""}
                                            onChange={(e) =>
                                                set({
                                                    condition: e.target.value
                                                        ? {
                                                              pointer: e.target.value,
                                                              equals: step.condition?.equals ?? 0,
                                                          }
                                                        : undefined,
                                                })
                                            }
                                        />
                                    </label>
                                    {step.condition && (
                                        <JsonField
                                            title="等于（JSON 值）"
                                            value={step.condition.equals}
                                            update={(equals) => set({ condition: { ...step.condition!, equals } })}
                                        />
                                    )}
                                </details>
                            )}
                        </div>
                    </div>
                );
            })}
        </div>
    );
}
