import { openUrl } from '@tauri-apps/plugin-opener';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { PasswordInput } from '@/components/ui/password-input';
import { Label } from '@/components/ui/label';
import { Switch } from '@/components/ui/switch';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { AppDefinition, visibleAppFields, isInstanceUrlField } from '@/data/ConnectedApp';
import { Textarea } from '@/components/ui/textarea';

export function ConnectionFields({ app, values, locked, update }: {
    app: AppDefinition;
    values: Record<string, string>;
    locked: boolean;
    update: (key: string, value: string) => void;
}) {
    return <>
        {visibleAppFields(app.fields, values).map(field => {
            const id = `app-field-${field.key}`;
            const rule = app.form?.rules?.[field.key];
            const common = { id, disabled: locked, required: field.required, placeholder: rule?.placeholder || undefined };
            const selected = (values[field.key] || '').split(',').filter(Boolean);
            return <div key={field.key} className="space-y-2">
                {field.kind === 'boolean'
                    ? <div className="flex items-center justify-between gap-4">
                        <Label htmlFor={id}>{field.label}</Label>
                        <Switch id={id} checked={values[field.key] === 'true'} onCheckedChange={checked => update(field.key, String(checked))} disabled={locked} />
                    </div>
                    : <Label id={id + '-label'} htmlFor={id}>{field.label}{field.required ? ' *' : ''}</Label>}
                {field.kind === 'select'
                    ? <Select disabled={locked} required={field.required} value={values[field.key] ?? ''} onValueChange={value => update(field.key, value)}>
                        <SelectTrigger id={id} className="w-full"><SelectValue placeholder="请选择" /></SelectTrigger>
                        <SelectContent>
                            {/* Radix 不允许空值选项；空值即未选择，由占位文字表示。 */}
                            {field.options?.filter(option => option.value !== '').map(option => <SelectItem key={option.value} value={option.value}>{option.label}</SelectItem>)}
                        </SelectContent>
                    </Select>
                    : field.kind === 'multiselect'
                        ? <div role="group" aria-labelledby={id + '-label'} className="flex flex-wrap gap-3">
                            {field.options?.map(o => <label className="flex items-center gap-2 text-sm" key={o.value}>
                                <input type="checkbox" disabled={locked} checked={selected.includes(o.value)}
                                    onChange={e => update(field.key, (e.target.checked ? [...selected, o.value] : selected.filter(v => v !== o.value)).join(','))} />
                                {o.label}
                            </label>)}
                        </div>
                    : field.kind === 'textarea'
                        ? <Textarea {...common} value={values[field.key] ?? ''} onChange={e => update(field.key, e.target.value)} />
                    : field.kind === 'boolean' ? null
                        : field.secret || field.kind === 'password'
                            ? <PasswordInput {...common} value={values[field.key] ?? ''} onChange={e => update(field.key, e.target.value)} autoComplete="off" />
                            : <Input {...common} min={rule?.min} max={rule?.max} step="any" type={field.kind === 'number' ? 'number' : field.kind === 'url' || isInstanceUrlField(field) ? 'url' : 'text'} value={values[field.key] ?? ''} onChange={e => update(field.key, e.target.value)} autoComplete="off" />}
                {rule?.help_url && <Button type="button" variant="link" size="sm" className="h-auto p-0" onClick={() => void openUrl(rule.help_url!)}>获取{field.label}</Button>}
                {rule?.env && <p className="text-xs text-muted-foreground">传给本机程序的环境变量 {rule.env}</p>}
                {rule?.argument && <p className="text-xs text-muted-foreground">本机启动参数 --{rule.argument}</p>}
                {field.help && <p className="text-xs text-muted-foreground">{field.help}</p>}
            </div>;
        })}
    </>;
}
