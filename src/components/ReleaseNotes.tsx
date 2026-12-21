import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Gift } from "lucide-react";
import { installedRelease, type ReleaseNotes } from "@/data/releaseNotes";
import { useColdStartHolding } from "@/hooks/useColdStartReveal";
import { useFocusedWindow } from "@/hooks/useFocusedWindow";
import { usePlatformKind } from "@/hooks/use-platform";
import { CompactDialogBody, CompactDialogContent, CompactDialogHeader, Dialog } from "./ui/dialog";

export function ReleaseText({ notes, featured = false, inHistory = false }: {
    notes: ReleaseNotes;
    featured?: boolean;
    inHistory?: boolean;
}) {
    return <div className={featured
        ? "space-y-6 px-1 pt-5 pb-4 text-[15px] leading-7 wrap-anywhere sm:px-3"
        : "space-y-4 text-sm leading-6 wrap-anywhere"}>
        {(notes.intro.length > 0 || (!featured && notes.title)) && <div className={featured ? "text-base leading-7" : "space-y-1"}>
            {!featured && notes.title && <h3 className="text-base font-semibold">{notes.title}</h3>}
            {notes.intro.map((line, index) => <p key={index}>{line}</p>)}
        </div>}
        {notes.sections.map(({ heading, paragraphs, items }, index) => (
            <section key={index} className={featured ? "space-y-2 not-first:border-t not-first:pt-5" : "space-y-1"}>
                {!(inHistory && heading === "更新内容") &&
                    <h3 className={featured ? "text-lg font-semibold" : "font-semibold"}>{heading}</h3>}
                {paragraphs.map((line, i) => <p key={i} className="text-foreground/80">{line}</p>)}
                {items.length > 0 && <ul className="list-disc space-y-1 pl-5 text-foreground/80 marker:text-muted-foreground/60">
                    {items.map(item => <li key={item} className="pl-1">{item}</li>)}
                </ul>}
            </section>
        ))}
    </div>;
}

export function ReleaseDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
    const body = useRef<HTMLDivElement>(null);
    if (!installedRelease?.highlights) return null;
    const { version, patches } = installedRelease;
    const { label, date, notes, cover } = installedRelease.highlights;
    return <Dialog open={open} onOpenChange={onOpenChange}>
        <CompactDialogContent className="rounded-xl sm:max-w-[750px]" aria-describedby={undefined}
            onOpenAutoFocus={event => {
                event.preventDefault();
                body.current?.focus({ preventScroll: true });
            }}>
            <CompactDialogHeader
                title="AIPP 更新亮点"
                icon={<Gift className="size-[18px] max-[380px]:hidden" />}
                className="max-[380px]:gap-1 max-[380px]:px-2"
                actions={date && (
                    <time dateTime={date} className="text-xs text-muted-foreground tabular-nums sm:mr-2 sm:text-sm">
                        {date}
                    </time>
                )}
            />
            <CompactDialogBody ref={body} className="outline-none sm:px-4" tabIndex={0}>
                <div className="flex min-h-40 flex-col items-start justify-end gap-3 rounded-lg bg-black bg-cover bg-center p-[5%] text-white sm:aspect-[2.73]"
                    style={{ backgroundImage: `linear-gradient(20deg, rgb(0 0 0 / 50%), transparent 70%), url(${cover})` }}>
                    <span className="rounded-full border border-white/30 bg-white/5 px-2.5 py-1 font-mono text-xs tracking-wide">{label}</span>
                    <h2 className="text-[clamp(1.75rem,6vw,3.25rem)] leading-[1.15] font-normal tracking-tight text-balance wrap-anywhere">
                        {notes.title || "AIPP 新变化"}
                    </h2>
                </div>
                <ReleaseText notes={notes} featured />
                {patches.length > 0 && (
                    <section className="mx-1 mt-2 border-t pt-5 pb-4 sm:mx-3" aria-label="版本更新记录">
                        <h3 className="text-lg font-semibold">版本更新记录</h3>
                        <ol className="divide-y">
                            {patches.map(patch => (
                                <li key={patch.version} className="space-y-2 py-4 last:pb-0">
                                    <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                                        <h4 className="font-semibold">v{patch.version}</h4>
                                        {patch.version === version && (
                                            <span className="rounded bg-muted px-1.5 py-0.5 text-xs text-muted-foreground">当前版本</span>
                                        )}
                                        <time dateTime={patch.date} className="ml-auto text-sm text-muted-foreground tabular-nums">
                                            {patch.date}
                                        </time>
                                    </div>
                                    <ReleaseText notes={patch.notes} inHistory />
                                </li>
                            ))}
                        </ol>
                    </section>
                )}
            </CompactDialogBody>
        </CompactDialogContent>
    </Dialog>;
}

export default function ReleaseNotice() {
    const focused = useFocusedWindow();
    const holding = useColdStartHolding();
    const platform = usePlatformKind();
    const [open, setOpen] = useState(false);
    const checked = useRef(false);

    useEffect(() => {
        if (!installedRelease?.highlights || platform !== "desktop" || holding || !focused || checked.current) return;
        checked.current = true;
        void invoke<boolean>("claim_app_release").then(setOpen).catch(error => {
            checked.current = false;
            console.warn("读取更新亮点状态失败", error);
        });
    }, [focused, holding, platform]);

    return <ReleaseDialog open={open} onOpenChange={setOpen} />;
}
