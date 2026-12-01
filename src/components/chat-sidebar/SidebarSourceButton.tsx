import { CornerUpLeft } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { SidebarMessageSource } from "./types";

export default function SidebarSourceButton({ source, title, onLocate }: {
    source?: SidebarMessageSource;
    title: string;
    onLocate?: (seq: number) => void;
}) {
    if (!source || !onLocate) return null;
    return <Button variant="ghost" size="icon" className="size-7 shrink-0" title={`定位到消息：${source.sender} · ${title}`}
        onClick={() => onLocate(source.seq)}><CornerUpLeft className="size-3.5" /></Button>;
}
