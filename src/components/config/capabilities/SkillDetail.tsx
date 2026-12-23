import { useEffect, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Check, Loader2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import type { ScannedSkill } from "@/data/Skill";
import ConfirmDialog from "../../ConfirmDialog";
import { CatalogSkills } from "../apps/CatalogCapabilities";
import AppIcon from "../apps/AppIcon";
import CapabilityDetail, { ManageItem, ManageNote, type DetailBlock } from "./CapabilityDetail";
import SkillBindingEditor, { type AssistantBinding } from "./SkillBindingEditor";
import { catalogFallback, installedSkillSource } from "./catalogFallbacks";
import SourceLink, { githubUrl } from "./SourceLink";
import type { Receipt } from "../apps/AgentPluginsConfig";
import type { OfficialSkill } from "./cardState";
import type { StoreCard } from "./storeTypes";

export interface SkillDetailProps {
    /** 本机已安装的技能；没有时按目录条目显示未安装状态。 */
    skill?: ScannedSkill;
    card?: StoreCard;
    receipts?: Receipt[];
    officialSkills?: OfficialSkill[] | null;
    onBack: () => void;
    onInstall?: () => void;
    installing?: boolean;
    /** 删除完成后回调（返回列表并刷新）。 */
    onDeleted?: () => void;
    /** 能力包带来的技能：打开它所属的能力包详情。 */
    onOpenPack?: () => void;
}

export const isPackSkill = (skill?: ScannedSkill) => skill?.source_type === "agent_plugin" || !!skill?.identifier.startsWith("agent_plugin:");

export default function SkillDetail({ skill, card, receipts, officialSkills, onBack, onInstall, installing = false, onDeleted, onOpenPack }: SkillDetailProps) {
    const [content, setContent] = useState<string>();
    const [compatibility, setCompatibility] = useState<string>();
    const [bindings, setBindings] = useState<AssistantBinding[]>();
    const [confirmDelete, setConfirmDelete] = useState(false);
    const [deleting, setDeleting] = useState(false);
    const identifier = skill?.identifier;

    useEffect(() => {
        setContent(undefined); setCompatibility(undefined); setBindings(undefined);
        if (!identifier) return;
        let alive = true;
        invoke<{ content: string }>("get_skill_content", { identifier })
            .then((result) => { if (alive) setContent(result.content); })
            .catch((e) => { if (alive) setContent(`（读取失败：${e}）`); });
        invoke<string>("get_mobile_skill_compatibility", { identifier })
            .then((result) => { if (alive) setCompatibility(result); })
            .catch(() => { if (alive) setCompatibility(undefined); });
        return () => { alive = false; };
    }, [identifier]);

    const name = skill?.display_name ?? card?.name ?? "技能";
    const description = skill?.metadata.description ?? card?.description ?? "";
    const source = skill ? skill.source_display_name : card?.publisher || "官方技能";
    const version = skill?.metadata.version ?? card?.version;
    const pack = isPackSkill(skill);
    const inUse = bindings?.filter((row) => row.enabled) ?? [];

    const { preview, catalogId } = installedSkillSource(identifier ?? "", receipts);
    const id = card?.id ?? catalogId;
    const fallback = catalogFallback(id);
    const official = officialSkills?.find(item => item.id === id);
    const repo = preview?.source.repo ?? card?.source?.repo ?? official?.source?.repo ?? fallback?.repo;
    const url = githubUrl(repo, preview?.revision ?? card?.source?.git_ref, preview?.source.path ?? card?.source?.path)
        ?? official?.source_url;
    const actions: ReactNode = skill
        ? <Button size="sm" variant="ghost" className="pointer-events-none text-muted-foreground"><Check className="h-4 w-4" />已安装</Button>
        : onInstall && <Button size="sm" disabled={installing} onClick={onInstall}>{installing && <Loader2 className="h-4 w-4 animate-spin" />}{installing ? "正在安装…" : "安装"}</Button>;

    const contents = card?.skill_contents && Object.keys(card.skill_contents).length ? card.skill_contents : fallback?.skill_contents;
    const entries = Object.entries(contents ?? {}).map(([id, description]) => ({ id, name: id, description }));
    const examples = skill ? [] : card?.examples?.length ? card.examples : fallback?.examples ?? [];
    const blocks: DetailBlock[] = [
        {
            id: "intro", title: examples.length ? "可以这样问" : "简介",
            content: examples.length ? <ul className="space-y-2">
                {examples.map(text => <li key={text} className="rounded-lg bg-muted/50 px-4 py-3 text-sm leading-6">{text}</li>)}
            </ul> : description && <p className="text-sm leading-7">{description}</p>,
        },
        {
            id: "includes",
            content: !skill && entries.length > 0 && <div className="space-y-3">
                <CatalogSkills title="包含的技能" entries={entries} />
                {entries.length > 1 && <p className="text-xs leading-5 text-muted-foreground">安装时可以勾选技能，实际清单以安装预览为准。</p>}
            </div>,
        },
        {
            id: "usage", title: "使用情况",
            content: identifier && <SkillBindingEditor identifiers={[identifier]} onLoaded={setBindings} />,
        },
        {
            id: "settings", title: "说明文件",
            content: identifier && (content === undefined
                ? <div className="h-24 animate-pulse rounded-lg bg-muted" aria-label="正在读取说明文件" />
                : <details className="rounded-lg border px-4 py-3">
                    <summary className="cursor-pointer text-sm">查看 SKILL.md</summary>
                    <pre role="region" aria-label="SKILL.md" tabIndex={0} className="mt-3 max-h-[min(36dvh,17.5rem)] overflow-auto overscroll-contain rounded-md border bg-muted/40 p-3 whitespace-pre-wrap break-words font-mono text-xs leading-5 text-foreground">{content || "（无内容）"}</pre>
                </details>),
        },
    ];

    const info: [string, ReactNode][] = [
        ["类型", pack ? "技能（能力包）" : "技能"],
        ["来源", source],
        ...(url ? [[skill && !pack && !card ? "相关仓库" : repo ? "仓库" : "网站",
            <SourceLink url={url}>{repo || "访问网站"}</SourceLink>] as [string, ReactNode]] : []),
        ...(version ? [["版本", version] as [string, ReactNode]] : []),
        ...(card?.published_at && card.published_at !== version ? [["更新于", card.published_at] as [string, ReactNode]] : []),
        ...(compatibility ? [["兼容", <span className="text-xs leading-5">{compatibility}</span>] as [string, ReactNode]] : []),
    ];

    const manage: ReactNode = !skill
        ? null
        : pack
            ? <>
                <ManageNote>由「{skill.source_display_name.replace(/^插件 · /, "")}」管理，跟着它一起更新和卸载。</ManageNote>
                {onOpenPack && <ManageItem onClick={onOpenPack}>打开能力包</ManageItem>}
            </>
            : <>
                <ManageItem onClick={() => void invoke("open_skill_parent_folder", { filePath: skill.file_path }).catch((e) => toast.error(`打开文件夹失败：${e}`))}>打开目录</ManageItem>
                <ManageItem danger disabled={deleting || !bindings} onClick={() => setConfirmDelete(true)}
                    hint={inUse.length ? `${inUse.length} 个助手在用` : undefined}>删除</ManageItem>
            </>;

    const remove = async () => {
        if (!skill) return;
        setDeleting(true);
        try {
            await invoke("delete_skill", { identifier: skill.identifier });
            toast.success(`已删除「${name}」`);
            setConfirmDelete(false);
            onDeleted?.();
        } catch (e) {
            toast.error(`删除失败：${e}`);
        } finally {
            setDeleting(false);
        }
    };

    return (
        <>
            <CapabilityDetail
                icon={<AppIcon size="xl" catalogId={id ?? "skill"} official={card ?? preview} />}
                name={name}
                tagline={examples.length ? description : undefined}
                meta={["技能", source].filter(Boolean).join(" · ")}
                actions={actions}
                onBack={onBack}
                blocks={blocks}
                info={info}
                manage={manage}
            />
            <ConfirmDialog
                isOpen={confirmDelete}
                title="删除技能"
                confirmText={inUse.length
                    ? `「${name}」正在被 ${inUse.map((row) => row.name).join("、")} 使用。删除后这些助手将不能再使用它，此操作不可恢复。`
                    : `确定要删除技能「${name}」吗？此操作不可恢复。`}
                confirmLabel="删除"
                busy={deleting}
                onConfirm={() => void remove()}
                onCancel={() => { if (!deleting) setConfirmDelete(false); }}
            />
        </>
    );
}
