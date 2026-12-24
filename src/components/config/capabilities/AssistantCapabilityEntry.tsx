import { Plus } from "lucide-react";
import { Button } from "@/components/ui/button";

export type SettingsNavigate = (menu: string, subNav?: string) => void;

export function AssistantCapabilityEntry({ assistantId, tab, navigateTo, dynamic }: {
    assistantId: number;
    tab: "apps" | "skills";
    navigateTo: SettingsNavigate;
    dynamic?: boolean;
}) {
    if (assistantId <= 0) return null;
    const button = <Button type="button" variant="outline" size="sm"
        onClick={() => navigateTo("capabilities-config", `discover-${tab}#assistant-${assistantId}`)}>
        <Plus className="size-4" />{tab === "apps" ? "添加应用" : "添加技能"}
    </Button>;
    if (!dynamic) return button;
    return <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="min-w-0 flex-1 text-xs leading-5 text-muted-foreground">工具按需加载，添加应用可为此助手授权连接。</p>
        {button}
    </div>;
}
