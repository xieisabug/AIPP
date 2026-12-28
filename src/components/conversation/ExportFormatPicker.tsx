import { File, FileImage, FileText, FileType, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";

const formats = [
    { id: "markdown", label: "Markdown", icon: FileText },
    { id: "word", label: "Word", icon: FileType },
    { id: "pdf", label: "PDF", icon: File },
    { id: "png", label: "图片", icon: FileImage },
] as const;

export type ExportFormat = typeof formats[number]["id"];

interface Props {
    android: boolean;
    exporting: ExportFormat | null;
    onExport: (format: ExportFormat) => void;
}

export function ExportFormatPicker({ android, exporting, onExport }: Props) {
    return (
        <div className="grid grid-cols-4 gap-2">
            {formats.map(({ id, label, icon: Icon }) => (
                <Button key={id} type="button" variant="outline" onClick={() => onExport(id)}
                    disabled={exporting !== null} className="flex h-auto flex-col items-center gap-1 py-3">
                    {exporting === id ? <Loader2 className="size-4 animate-spin" /> : <Icon className="size-4" />}
                    <span className="text-xs">{android && id === "pdf" ? "打印 / PDF" : label}</span>
                </Button>
            ))}
        </div>
    );
}
