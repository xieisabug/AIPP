import type { ReactNode } from 'react';
import { Search, type LucideIcon } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { cn } from '@/utils/utils';

export function MobileCatalogNav({ section, navigateTo }: {
    section: 'mcp-config' | 'plugins-config';
    navigateTo?: (menu: string) => void;
}) {
    return <nav className="flex items-center gap-4" aria-label="设置目录">
        {([['mcp-config', '应用与工具'], ['plugins-config', '插件']] as const).map(([id, name]) =>
            <button key={id} type="button" aria-current={section === id ? 'page' : undefined}
                disabled={!navigateTo && section !== id} onClick={() => { if (section !== id) navigateTo?.(id); }}
                className={cn('min-h-11 border-b-2 text-sm', section === id ? 'border-foreground font-medium' : 'border-transparent text-muted-foreground')}>
                {name}
            </button>)}
    </nav>;
}

export function CatalogFilterToggle({ open, onClick }: { open: boolean; onClick: () => void }) {
    return <Button type="button" variant="ghost" size="icon" aria-label="搜索与筛选" aria-expanded={open} onClick={onClick}><Search /></Button>;
}

export function CatalogRowAction({ icon: Icon, label, onClick, busy, disabled }: {
    icon: LucideIcon; label: string; onClick: () => void; busy?: boolean; disabled?: boolean;
}) {
    return <Button type="button" size="icon" variant="ghost" className="size-11 text-muted-foreground"
        aria-label={label} onClick={onClick} disabled={disabled || busy} aria-busy={busy}>
        <Icon className={busy ? 'animate-spin' : undefined} />
    </Button>;
}

export function MobileCatalogRow({ icon, name, description, onOpen, trailing }: {
    icon: ReactNode; name: string; description?: string | null; onOpen: () => void; trailing?: ReactNode;
}) {
    return <div className="flex min-w-0 items-center gap-2">
        <button type="button" onClick={onOpen} className="flex min-h-16 min-w-0 flex-1 items-center gap-3 rounded-md py-2 text-left focus-visible:ring-2 focus-visible:ring-ring">
            {icon}
            <span className="min-w-0 flex-1">
                <span className="block truncate text-sm font-medium">{name}</span>
                {description && <span className="mt-0.5 block truncate text-xs text-muted-foreground">{description}</span>}
            </span>
        </button>
        {trailing && <div className="flex size-11 shrink-0 items-center justify-center">{trailing}</div>}
    </div>;
}
