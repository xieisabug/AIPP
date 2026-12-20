const shortcuts = [
    ["@", "选择助手"],
    ["/", "使用技能"],
    ["!", "快捷命令"],
];

const keyStyle = "inline-flex size-6 items-center justify-center rounded-md border bg-muted/60 font-mono text-[13px] text-foreground";

export default function AskWindowPrepare({ isMobile }: { isMobile: boolean }) {
    if (isMobile) {
        return (
            <p className="text-sm text-muted-foreground [@media(max-height:440px)]:hidden" data-aipp-slot="ask-prepare-content">
                点 <kbd className={keyStyle}>+</kbd> 添加文件或拍照
            </p>
        );
    }

    return (
        <div className="text-center text-muted-foreground" data-aipp-slot="ask-prepare-content" data-tauri-drag-region>
            <div className="flex flex-wrap justify-center gap-2 text-xs @min-[360px]:gap-6 @min-[360px]:text-[13px]" data-tauri-drag-region>
                {shortcuts.map(([key, label]) => (
                    <span key={key} className="inline-flex items-center gap-1 @min-[360px]:gap-1.5" data-tauri-drag-region>
                        <kbd className={keyStyle} data-tauri-drag-region>{key}</kbd>
                        {label}
                    </span>
                ))}
            </div>
            <p className="mt-4 text-xs" data-tauri-drag-region>可直接拖入或粘贴文件和图片</p>
        </div>
    );
}
