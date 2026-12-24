import { useState } from "react";
import { ChevronRight } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/utils/utils";
import InstalledSkillGroups from "./InstalledSkillGroups";
import AppIcon from "../apps/AppIcon";
import AppStatusBadge from "../apps/AppStatusBadge";
import type { InstalledAppRow, InstalledIcon, InstalledModel, InstalledSkillRow, NeedItem } from "./installedModel";

type Tab = "apps" | "skills";

interface Props {
    model: InstalledModel;
    skillsAvailable?: boolean;
    searching?: boolean;
    initialTab?: Tab;
    /** 正在处理的需要处理项（例如更新中），按钮禁用。 */
    busyKey?: string | null;
    onOpenApp: (row: InstalledAppRow) => void;
    onOpenSkill: (row: InstalledSkillRow) => void;
    onNeed: (item: NeedItem) => void;
    /** 空状态跳到「发现」。 */
    onBrowse?: (tab: Tab) => void;
}

const Icon = ({ item }: { item: InstalledIcon }) =>
    <AppIcon size="sm" icon={item.icon ?? undefined} builtinCommand={item.builtinCommand} official={item.official} />;

function Row({ icon, name, badge, children, onOpen }: { icon: React.ReactNode; name: string; badge: string | null; children: React.ReactNode; onOpen: () => void }) {
    return (
        <li>
            <button type="button" onClick={onOpen} aria-label={`查看 ${name}`}
                className="flex w-full min-w-0 items-center gap-3 px-4 py-3 text-left transition-colors hover:bg-muted/40 focus-visible:outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50">
                {icon}
                <span className="min-w-0 flex-1">
                    <span className="flex min-w-0 items-center gap-2">
                        <span className="truncate font-medium">{name}</span>
                        {badge && <span className="shrink-0 rounded border px-1.5 text-[11px] leading-4 text-muted-foreground">{badge}</span>}
                    </span>
                    <span className="mt-0.5 block truncate text-xs text-muted-foreground">{children}</span>
                </span>
                <ChevronRight className="h-4 w-4 shrink-0 text-muted-foreground" />
            </button>
        </li>
    );
}

/** 能力页「已安装」视图（设计稿 §4.6）。只负责展示；数据由页面层用 buildInstalledModel 算好传入。 */
export default function CapabilityInstalledView({ model, searching = false, skillsAvailable = true, initialTab = "apps", busyKey, onOpenApp, onOpenSkill, onNeed, onBrowse }: Props) {
    const [tab, setTab] = useState<Tab>(skillsAvailable ? initialTab : "apps");
    const tabs: { id: Tab; name: string; count: number }[] = [
        { id: "apps", name: "应用", count: model.apps.length },
        ...(skillsAvailable ? [{ id: "skills" as const, name: "技能", count: model.skills.length }] : []),
    ];
    const empty = tab === "apps" ? model.apps.length === 0 : model.skills.length === 0;

    return (
        <div className="space-y-6" data-aipp-slot="capability-installed">
            <p className="text-sm text-muted-foreground">在这里连接、更新和卸载。点开的详情页和「发现」里是同一个。</p>

            {model.needs.length > 0 && (
                <section aria-labelledby="capability-needs" className="space-y-3">
                    <h3 id="capability-needs" className="text-sm font-medium">需要处理 {model.needs.length}</h3>
                    <ul className="grid gap-2 md:grid-cols-2">
                        {model.needs.map((item) => (
                            <li key={item.key} className="flex min-w-0 items-center gap-3 rounded-xl border px-4 py-3">
                                <Icon item={item} />
                                <span className="min-w-0 flex-1">
                                    <span className="block truncate font-medium">{item.name}</span>
                                    <span className="block truncate text-xs text-muted-foreground">{item.label}</span>
                                </span>
                                <Button size="sm" variant="outline" disabled={busyKey === item.key} onClick={() => onNeed(item)}>{item.action}</Button>
                            </li>
                        ))}
                    </ul>
                </section>
            )}

            <section className="space-y-3">
                {tabs.length > 1 && (
                    <div role="tablist" aria-label="已安装" className="flex gap-1">
                        {tabs.map((t) => (
                            <button key={t.id} type="button" role="tab" aria-selected={tab === t.id} onClick={() => setTab(t.id)}
                                className={cn("rounded-md px-3 py-1.5 text-sm transition-colors",
                                    tab === t.id ? "bg-muted font-medium text-foreground" : "text-muted-foreground hover:text-foreground")}>
                                {t.name} <span className="tabular-nums text-muted-foreground">{t.count}</span>
                            </button>
                        ))}
                    </div>
                )}
                {tab === "skills" && (!empty || searching) ? (
                    <InstalledSkillGroups skills={model.skills} searching={searching}>
                        {row => <li key={row.identifier}>
                            <button type="button" aria-label={`查看 ${row.name}`} onClick={() => onOpenSkill(row)}
                                className="flex w-full items-center gap-3 px-4 py-2 text-left text-sm hover:bg-muted/40 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring">
                                <AppIcon size="sm" catalogId={row.catalogId ?? "skill"} icon={row.icon} official={row.official} />
                                <span className="min-w-0 flex-1 truncate font-medium">{row.name}</span>
                                <span className="shrink-0 text-xs text-muted-foreground">
                                    {row.inUse > 0 ? `${row.inUse} 个助手在用` : "还没有助手在用"}
                                </span>
                                <ChevronRight className="size-4 shrink-0 text-muted-foreground" />
                            </button>
                        </li>}
                    </InstalledSkillGroups>
                ) : empty ? (
                    <div className="rounded-xl border border-dashed px-4 py-10 text-center text-sm text-muted-foreground">
                        <p>{tab === "apps" ? "还没有安装应用。" : "还没有安装技能。"}</p>
                        {onBrowse && <Button variant="link" className="mt-1" onClick={() => onBrowse(tab)}>去「发现」看看</Button>}
                    </div>
                ) : (
                    <ul className="divide-y overflow-hidden rounded-xl border">
                        {model.apps.map((row) => (
                            <Row key={row.key} icon={<Icon item={row} />} name={row.name} badge={row.badge} onOpen={() => onOpenApp(row)}>
                                {row.status.attention ? <AppStatusBadge status={row.status} /> : row.builtinCommand ?
                                    `${row.status.label} · ${row.inUse} 个助手显式启用` : row.summary}
                            </Row>
                        ))}
                    </ul>
                )}
            </section>
        </div>
    );
}
