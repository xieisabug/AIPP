import { Skeleton } from "@/components/ui/skeleton";
import { Button } from "@/components/ui/button";

export function SettingsListLoading({ label }: { label: string }) {
    return (
        <div role="status" aria-label={label}>
            {[0, 1, 2, 3].map(index => (
                <div key={index} className="flex h-11 items-center gap-2 px-3">
                    <Skeleton className="size-8 rounded-full" />
                    <Skeleton className="h-3.5 w-24" />
                </div>
            ))}
        </div>
    );
}

/** 只占用还在读取的区域，保留页面标题、导航和工具栏。 */
export function SettingsLoading({ title, retry }: { title?: string; retry?: () => void }) {
    if (retry) {
        return <div role="alert" className="flex flex-wrap items-center gap-3 p-4 text-sm">
            {title ?? "读取设置失败"}
            <Button type="button" variant="outline" size="sm" onClick={retry}>重试</Button>
        </div>;
    }
    return (
        <div role="status" aria-label="正在读取设置" className="space-y-5 rounded-xl border bg-card p-6">
            {title ? <h3 className="truncate text-lg font-semibold">{title}</h3> : <Skeleton className="h-5 w-32" />}
            {[0, 1, 2].map(index => (
                <div key={index} className="flex items-center justify-between gap-4">
                    <div className="min-w-0 flex-1 space-y-2">
                        <Skeleton className="h-4 w-1/3 max-w-32" />
                        <Skeleton className="h-3 w-4/5 max-w-72" />
                    </div>
                    <Skeleton className="h-9 w-1/3 max-w-52" />
                </div>
            ))}
        </div>
    );
}
