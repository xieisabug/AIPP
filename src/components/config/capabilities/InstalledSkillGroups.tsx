import { useState, type ReactNode } from "react";
import { ChevronRight } from "lucide-react";
import { orderedSkillGroups } from "@/data/Skill";
import { cn } from "@/utils/utils";
import type { InstalledSkillRow } from "./installedModel";

interface Props {
    skills: InstalledSkillRow[];
    searching: boolean;
    children: (row: InstalledSkillRow) => ReactNode;
}

export default function InstalledSkillGroups({ skills, searching, children }: Props) {
    const groups = orderedSkillGroups(skills);
    const [collapsed, setCollapsed] = useState(new Set<string>());
    const allCollapsed = groups.every(group => collapsed.has(group.key));

    function toggle(key: string) {
        const next = new Set(collapsed);
        if (next.has(key)) next.delete(key);
        else next.add(key);
        setCollapsed(next);
    }

    if (!groups.length) return <p className="py-10 text-center text-sm text-muted-foreground">没有匹配的技能</p>;

    return <div className="space-y-3">
        {groups.length > 1 && !searching && (
            <div className="flex items-center justify-between text-xs text-muted-foreground">
                <span>{groups.length} 个来源</span>
                <button type="button" className="rounded px-2 py-1 hover:bg-muted hover:text-foreground"
                    onClick={() => setCollapsed(allCollapsed ? new Set() : new Set(groups.map(group => group.key)))}>
                    {allCollapsed ? "全部展开" : "全部收起"}
                </button>
            </div>
        )}
        {groups.map(group => {
            const expanded = searching || !collapsed.has(group.key);
            const label = <>
                <span className="truncate">{group.label}</span>
                <span className="text-xs font-normal tabular-nums text-muted-foreground">{group.skills.length}</span>
            </>;
            return <section key={group.key} className="rounded-xl border">
                <h4 className="sticky top-0 z-10 rounded-xl bg-background text-sm font-medium">
                    {searching ? <span className="flex items-center gap-2 px-4 py-2.5">{label}</span> : (
                        <button type="button" aria-expanded={expanded} onClick={() => toggle(group.key)}
                            className={cn("flex w-full items-center gap-2 rounded-xl px-4 py-2.5 text-left hover:bg-muted",
                                expanded && "rounded-b-none bg-muted/50")}>
                            <ChevronRight className={cn("size-4 shrink-0 text-muted-foreground motion-safe:transition-transform", expanded && "rotate-90")} />
                            {label}
                        </button>
                    )}
                </h4>
                {expanded && <ul className="divide-y overflow-hidden rounded-b-xl border-t">{group.skills.map(children)}</ul>}
            </section>;
        })}
    </div>;
}
