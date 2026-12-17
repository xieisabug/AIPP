import { useEffect, useState } from "react";
import type { UseFormReturn } from "react-hook-form";
import { invoke } from "@tauri-apps/api/core";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { AppUpdateDetails } from "@/components/AppUpdateNotice";
import { ReleaseDialog, ReleaseText } from "@/components/ReleaseNotes";
import { installedRelease } from "@/data/releaseNotes";
import { useAppUpdater } from "@/hooks/useAppUpdater";

export function AboutConfigForm(_props: { form: UseFormReturn<any> }) {
    const { available, status, readError, canRestart } = useAppUpdater();
    const [version, setVersion] = useState("加载中…");
    const [showHighlights, setShowHighlights] = useState(false);
    const current = available && installedRelease?.version === version ? installedRelease : null;
    useEffect(() => {
        void invoke<string>("get_app_version").then(setVersion).catch(error => setVersion(`读取版本失败：${error}`));
    }, []);

    return <Card className="shadow-none border-border" data-aipp-config-section>
        <CardHeader>
            <CardTitle className="text-lg font-semibold">关于 AIPP</CardTitle>
        </CardHeader>
        <CardContent className="space-y-6">
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-muted p-4">
                <div className="space-y-1">
                    <div className="text-sm text-muted-foreground">当前版本</div>
                    <div className="text-2xl font-bold">{version}</div>
                </div>
                {current?.highlights && <>
                    <Button type="button" variant="outline" size="sm" onClick={() => setShowHighlights(true)}>查看亮点</Button>
                    <ReleaseDialog open={showHighlights} onOpenChange={setShowHighlights} />
                </>}
            </div>
            {available && readError && <p role="alert" className="text-sm text-destructive">{readError}</p>}
            {available && status && <AppUpdateDetails status={status} canRestart={canRestart} />}
            {current && !status?.version && <div className="border-t pt-5">
                <ReleaseText notes={current.notes} />
            </div>}
        </CardContent>
    </Card>;
}

export default AboutConfigForm;
