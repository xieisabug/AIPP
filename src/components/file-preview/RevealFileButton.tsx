import { invoke } from "@tauri-apps/api/core";
import { FolderOpen } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { useFeatureAvailableOnPlatform } from "@/lib/mobileUnsupported";

export default function RevealFileButton({ path, conversationId }: { path: string; conversationId?: number | null }) {
    const available = useFeatureAvailableOnPlatform("reveal_file");
    if (!available) return null;
    return (
        <Button
            type="button"
            variant="ghost"
            size="icon"
            className="size-7"
            iconLabel="在文件夹中显示"
            onClick={() => void invoke("reveal_chat_file", { path, conversationId }).catch(error => toast.error(String(error)))}
        >
            <FolderOpen className="size-3.5" />
        </Button>
    );
}
