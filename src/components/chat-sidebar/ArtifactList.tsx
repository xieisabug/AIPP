import React, { useCallback } from 'react';
import { Code, FileCode, FileJson, FileText, Copy } from 'lucide-react';
import type { SidebarArtifact } from './types';
import SidebarSourceButton from './SidebarSourceButton';
import { cn } from '@/utils/utils';
import { writeText } from '@tauri-apps/plugin-clipboard-manager';
import { toast } from 'sonner';
import { Button } from '@/components/ui/button';

interface ArtifactListProps<T extends SidebarArtifact> {
    onLocateSource?: (seq: number) => void;
    artifacts: T[];
    className?: string;
    mobile?: boolean;
    onArtifactClick?: (artifact: T) => void;
}

const getLanguageIcon = (language: string) => {
    const lang = language.toLowerCase();
    if (['json', 'jsonc'].includes(lang)) {
        return <FileJson className="h-4 w-4 flex-shrink-0" />;
    }
    if (['text', 'txt', 'md', 'markdown'].includes(lang)) {
        return <FileText className="h-4 w-4 flex-shrink-0" />;
    }
    if (['js', 'javascript', 'ts', 'typescript', 'jsx', 'tsx'].includes(lang)) {
        return <FileCode className="h-4 w-4 flex-shrink-0" />;
    }
    return <Code className="h-4 w-4 flex-shrink-0" />;
};

function ArtifactList<T extends SidebarArtifact>({ artifacts, className, mobile = false, onArtifactClick, onLocateSource }: ArtifactListProps<T>) {
    const handleCopy = useCallback(async (code: string, e: React.MouseEvent) => {
        e.stopPropagation();
        try {
            await writeText(code);
            toast.success('已复制到剪贴板');
        } catch (err) {
            toast.error('复制失败');
        }
    }, []);

    if (artifacts.length === 0) {
        return (
            <div className={cn("p-3 text-sm text-muted-foreground text-center", className)}>
                暂无 Artifact
            </div>
        );
    }

    return (
        <div className={cn("flex flex-col gap-1 p-2", className)}>
            {artifacts.map((artifact) => (
                <div
                    key={artifact.id}
                    className={cn(
                        "flex items-center gap-1 rounded-md transition-colors hover:bg-muted/50 group",
                        mobile && "min-h-11 active:bg-muted"
                    )}
                >
                    <button type="button" onClick={() => onArtifactClick?.(artifact)}
                        aria-label={artifact.messageSource ? `${artifact.title} ${artifact.messageSource.sender}` : artifact.title}
                        className="flex min-w-0 flex-1 items-center gap-2 rounded-md p-2 text-left">
                        <span className="shrink-0 text-muted-foreground">{getLanguageIcon(artifact.language)}</span>
                        <span className="min-w-0 flex-1">
                            <span className={cn("block text-sm", mobile ? "line-clamp-2 wrap-anywhere" : "truncate")}>{artifact.title}</span>
                            <span className="block truncate text-xs text-muted-foreground">
                                {artifact.language}
                                {artifact.versionCount !== undefined && artifact.versionCount > 1 && ` · v${artifact.version}`}
                                {artifact.messageSource && ` · ${artifact.messageSource.sender}`}
                            </span>
                        </span>
                    </button>
                    <SidebarSourceButton source={artifact.messageSource} title={artifact.title} onLocate={onLocateSource} />
                    {artifact.code !== undefined && <div className={cn(
                        "flex items-center gap-1 transition-opacity",
                        !mobile && "opacity-0 group-hover:opacity-100"
                    )}>
                        <Button
                            variant="ghost"
                            size="icon"
                            className={mobile ? "h-11 w-11" : "h-6 w-6"}
                            aria-label={`复制 ${artifact.title}`}
                            onClick={(e) => handleCopy(artifact.code ?? "", e)}
                        >
                            <Copy className={mobile ? "h-4 w-4" : "h-3 w-3"} />
                        </Button>
                    </div>}
                </div>
            ))}
        </div>
    );
};

export default React.memo(ArtifactList) as typeof ArtifactList;
