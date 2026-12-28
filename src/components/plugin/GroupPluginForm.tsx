import { Checkbox } from "@/components/ui/checkbox";
import { OptionSelect } from "@/components/ui/OptionSelect";
import { useState } from "react";
import { Dialog, CompactDialogBody, CompactDialogContent, CompactDialogFooter, CompactDialogHeader } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { Button } from "@/components/ui/button";

export function GroupPluginForm({ schema, finish }: { schema: PluginFormSchema; finish: (data: Record<string, string | string[]> | null) => void }) {
    const [values,setValues] = useState<Record<string,string | string[]>>(() => Object.fromEntries(schema.fields.map(f => [
        f.key, f.type === "list" ? ["",""] : f.type === "members" ? (f.options ?? []).map(o => o.value) : "",
    ])));
    const set = (key: string, value: string | string[]) => setValues(v => ({ ...v, [key]: value }));
    const valid = schema.fields.every(f => {
        const value = values[f.key];
        if (!f.required) return true;
        return typeof value === "string" ? Boolean(value.trim()) : value.length > 0 && value.every(v => v.trim());
    });
    return <Dialog open onOpenChange={v => { if (!v) finish(null); }}>
        <CompactDialogContent className="h-[min(480px,85dvh)] sm:max-w-md"><CompactDialogHeader title={schema.title} />
            <CompactDialogBody className="space-y-4">{schema.fields.map(f => {
                const value = values[f.key];
                if (f.type === "members" || f.type === "list") {
                    const items = Array.isArray(value) ? value : [];
                    return <fieldset key={f.key} className="space-y-2 text-sm"><legend>{f.label}</legend>
                        {f.type === "members" ? (f.options ?? []).map(o => <label key={o.value} className="flex gap-2">
                            <Checkbox checked={items.includes(o.value)} onCheckedChange={next => set(f.key,next === true ? [...items,o.value] : items.filter(v => v !== o.value))}/>{o.label}
                        </label>) : <>{items.map((v,i) => <div className="flex gap-1" key={i}><Input aria-label={f.label + (i+1)} value={v}
                            onChange={e => set(f.key,items.map((text,n) => n === i ? e.target.value : text))}/>
                            <Button size="sm" variant="ghost" onClick={() => set(f.key,items.filter((_,n) => n!==i))}>移除</Button></div>)}
                            <Button size="sm" variant="outline" onClick={() => set(f.key,[...items,""])}>添加一项</Button></>}
                    </fieldset>;
                }
                const text = typeof value === "string" ? value : "";
                return <label key={f.key} className="grid gap-2 text-sm">{f.label}
                    {f.type === "textarea" ? <Textarea value={text} onChange={e => set(f.key,e.target.value)}/>
                        : f.type === "select" ? <OptionSelect className="rounded-md border bg-background p-2" value={text} onValueChange={value => set(f.key,value)}
                              options={[{ value: "", label: "请选择" }, ...(f.options ?? [])]}
                          />
                        : <Input type={f.type} value={text} onChange={e => set(f.key,e.target.value)}/>}</label>;
            })}</CompactDialogBody>
            <CompactDialogFooter><Button disabled={!valid} onClick={() => finish(values)}>{schema.submitLabel ?? "确定"}</Button></CompactDialogFooter>
        </CompactDialogContent>
    </Dialog>;
}
