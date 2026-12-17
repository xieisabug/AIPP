import React, { useEffect, useState } from "react";
import { Badge } from "./ui/badge";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "./ui/collapsible";
import { ChevronDown } from "lucide-react";

interface AskWindowPrepareProps {
    selectedText: string;
    /** 实际移动平台标志，不使用桌面窗口的窄屏状态。 */
    isMobile?: boolean;
}

const AskWindowPrepare: React.FC<AskWindowPrepareProps> = ({
    selectedText,
    isMobile = false,
}) => {
    const [currentDate, setCurrentDate] = useState(
        new Date().toLocaleDateString(),
    );
    const [currentTime, setCurrentTime] = useState(
        new Date().toLocaleTimeString(),
    );
    const [helpOpen, setHelpOpen] = useState(false);

    useEffect(() => {
        const intervalId = setInterval(() => {
            setCurrentTime(new Date().toLocaleTimeString());
        }, 1000);

        return () => clearInterval(intervalId);
    }, []);

    useEffect(() => {
        const intervalId = setInterval(() => {
            setCurrentDate(new Date().toLocaleDateString());
        }, 60000);

        return () => clearInterval(intervalId);
    }, []);

    // 移动端不需要拖动区域
    const dragProps = isMobile ? {} : { "data-tauri-drag-region": true };

    const helpContent = (
        <>
            <p {...dragProps}>
                可拖入或粘贴文件和图片
            </p>
            {isMobile ? (
                <p {...dragProps}>需要换行时可用输入框内换行；发送请点发送按钮。</p>
            ) : null}
            <p {...dragProps}>输入 ! 选择命令</p>
            <div className="mt-2.5" data-aipp-slot="ask-prepare-bang-list" {...dragProps}>
                <div className="mt-2.5 flex items-center" data-aipp-slot="ask-prepare-bang-item" {...dragProps}>
                    <Badge className="mr-2 py-1.25 px-2.5 bg-primary rounded-lg text-primary-foreground flex-none" {...dragProps}>!s</Badge>
                    <span className="text-foreground" {...dragProps}>插入选择的文字</span>
                    {selectedText && (
                        <span className="ml-2.5 bg-muted text-muted-foreground px-1 py-0.5 rounded max-w-96 overflow-hidden text-ellipsis whitespace-nowrap" {...dragProps}>
                            {selectedText}
                        </span>
                    )}
                </div>
                <div className="mt-2.5 flex items-center" data-aipp-slot="ask-prepare-bang-item" {...dragProps}>
                    <Badge className="mr-2 py-1.25 px-2.5 bg-primary rounded-lg text-primary-foreground flex-none" {...dragProps}>!cd</Badge>
                    <span className="text-foreground" {...dragProps}>插入当前日期文本</span>
                    <span className="ml-2.5 bg-muted text-muted-foreground px-1 py-0.5 rounded max-w-96 overflow-hidden text-ellipsis whitespace-nowrap" {...dragProps}>
                        {currentDate}
                    </span>
                </div>
                <div className="mt-2.5 flex items-center" data-aipp-slot="ask-prepare-bang-item" {...dragProps}>
                    <Badge className="mr-2 py-1.25 px-2.5 bg-primary rounded-lg text-primary-foreground flex-none" {...dragProps}>!ct</Badge>
                    <span className="text-foreground" {...dragProps}>插入当前时间文字</span>
                    <span className="ml-2.5 bg-muted text-muted-foreground px-1 py-0.5 rounded max-w-96 overflow-hidden text-ellipsis whitespace-nowrap" {...dragProps}>
                        {currentTime}
                    </span>
                </div>
                <div className="mt-2.5 flex items-center" data-aipp-slot="ask-prepare-bang-item" {...dragProps}>
                    <Badge className="mr-2 py-1.25 px-2.5 bg-primary rounded-lg text-primary-foreground flex-none" {...dragProps}>!w(url)</Badge>
                    <span className="text-foreground" {...dragProps}>插入网页内容</span>
                </div>
                <div className="mt-2.5 flex items-center" data-aipp-slot="ask-prepare-bang-item" {...dragProps}>
                    <Badge className="mr-2 py-1.25 px-2.5 bg-primary rounded-lg text-primary-foreground flex-none" {...dragProps}>!wm(url)</Badge>
                    <span className="text-foreground" {...dragProps}>
                        插入网页内容并转换为Markdown
                    </span>
                </div>
                <div className="mt-2.5 flex items-center" data-aipp-slot="ask-prepare-bang-item" {...dragProps}>
                    <Badge className="mr-2 py-1.25 px-2.5 bg-primary rounded-lg text-primary-foreground flex-none" {...dragProps}>!file(path)</Badge>
                    <span className="text-foreground" {...dragProps}>
                        读取文本文件内容
                    </span>
                </div>
            </div>
        </>
    );

    return (
        <div className="text-xs text-foreground select-none" data-aipp-slot="ask-prepare-content" {...dragProps}>
            <p className={isMobile ? "text-sm text-foreground" : undefined} {...dragProps}>
                {isMobile
                    ? "输入内容后点击发送，开始与助手交流"
                    : "回车发送，Shift + 回车换行"}
            </p>

            <Collapsible open={helpOpen} onOpenChange={setHelpOpen} className={isMobile ? "mt-4 text-left" : "mt-1"}>
                <CollapsibleTrigger asChild>
                    <button
                        type="button"
                        className={`inline-flex items-center gap-1 text-muted-foreground hover:text-foreground ${isMobile ? "min-h-11" : "h-7"}`}
                        data-aipp-slot="ask-prepare-help-toggle"
                    >
                        <ChevronDown className={`h-3.5 w-3.5 transition-transform ${helpOpen ? "rotate-180" : ""}`} />
                        {isMobile ? "高级提示（拖拽 / 回车 / !bang）" : "快捷命令"}
                    </button>
                </CollapsibleTrigger>
                <CollapsibleContent className="mt-2 max-h-[40vh] space-y-2 overflow-y-auto text-left">
                    {helpContent}
                </CollapsibleContent>
            </Collapsible>
        </div>
    );
};

export default AskWindowPrepare;
