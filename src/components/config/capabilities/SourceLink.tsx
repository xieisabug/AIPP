import { openUrl } from "@tauri-apps/plugin-opener";
import { ArrowUpRight } from "lucide-react";
import { toast } from "sonner";

export function githubUrl(repo?: string | null, revision?: string, path?: string) {
    if (!repo || !/^[\w-]+\/[\w.-]+$/.test(repo) || /\/\.{1,2}$/.test(repo)) return;
    const root = "https://github.com/" + repo;
    if (!revision || !path) return root;
    const segments = [revision, ...path.split("/")];
    if (segments.some(part => !part || part === "." || part === "..")) return root;
    return root + "/tree/" + segments.map(encodeURIComponent).join("/");
}

export default function SourceLink({ url, children }: { url?: string | null; children: string }) {
    if (!url?.startsWith("https://") || !URL.canParse(url)) return children;
    const link = new URL(url);
    if (link.username || link.password) return children;
    return <a href={link.href} title={link.href} className="inline-flex max-w-full cursor-pointer items-center gap-1 text-left text-xs underline underline-offset-4 hover:text-muted-foreground"
        onClick={event => {
            event.preventDefault();
            void openUrl(link.href).catch(error => toast.error(String(error)));
        }}>
        <span className="min-w-0 [overflow-wrap:anywhere] [word-break:normal]">{children}</span><ArrowUpRight className="size-3.5 shrink-0" />
    </a>;
}
