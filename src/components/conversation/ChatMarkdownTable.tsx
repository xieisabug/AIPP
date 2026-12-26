import { createContext, lazy, Suspense, useContext, useRef, useState, type ComponentPropsWithoutRef, type ReactNode } from "react";
import { Maximize2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { readChatTable, type ChatTableSnapshot } from "./chatTableData";

const ChatTablePreview = lazy(() => import("./ChatTablePreview"));
interface PreviewRequest {
    snapshot: ChatTableSnapshot;
    trigger: HTMLButtonElement;
}
const OpenPreview = createContext<(request: PreviewRequest) => void>(() => {});

// 流式输出从尾块变为已完成的 Markdown 块时，原表格会重新挂载。预览跟随整条消息。
export function ChatTableScope({ children }: { children: ReactNode }) {
    const [preview, setPreview] = useState<PreviewRequest | null>(null);
    return (
        <OpenPreview.Provider value={setPreview}>
            {children}
            {preview && (
                <Suspense fallback={null}>
                    <ChatTablePreview
                        snapshot={preview.snapshot}
                        onClose={() => setPreview(null)}
                        returnFocus={() => preview.trigger.focus({ preventScroll: true })}
                    />
                </Suspense>
            )}
        </OpenPreview.Provider>
    );
}

export default function ChatMarkdownTable(props: ComponentPropsWithoutRef<"table">) {
    const table = useRef<HTMLTableElement>(null);
    const open = useContext(OpenPreview);

    return (
        <div className="aipp-chat-table-frame group/table relative" data-no-action-toggle>
            <div data-aipp-slot="chat-table-tools" className="pointer-events-none sticky top-1 z-10 h-0">
                <Button
                    type="button"
                    variant="outline"
                    size="icon"
                    iconLabel="全屏预览表格"
                    aria-haspopup="dialog"
                    className="absolute top-1 right-1 size-7 bg-background opacity-0 shadow-sm transition-opacity group-hover/table:pointer-events-auto group-hover/table:opacity-100 focus-visible:pointer-events-auto focus-visible:opacity-100 pointer-coarse:pointer-events-auto pointer-coarse:opacity-100"
                    onClick={event => {
                        if (table.current) open({ trigger: event.currentTarget, snapshot: readChatTable(table.current) });
                    }}
                >
                    <Maximize2 />
                </Button>
            </div>
            <div className="aipp-markdown-table-scroll aipp-chat-table" data-no-action-toggle>
                <table {...props} ref={table} />
            </div>
        </div>
    );
}
