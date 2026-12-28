import React, { useCallback } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";

interface MessageWebContentProps {
    url: string;
}

const MessageWebContent: React.FC<MessageWebContentProps> = (props) => {
    const { url } = props;

    const handleClick = useCallback((e: React.MouseEvent) => {
        e.preventDefault();
        if (url) {
            openUrl(url).catch(console.error);
        }
    }, [url]);

    return (
        <button type="button"
            className="py-3 px-4 bg-muted text-foreground border border-border rounded-lg inline-block text-left break-all cursor-pointer mt-2 text-xs transition-all duration-200 hover:bg-accent hover:border-ring hover:-translate-y-0.5 hover:shadow-lg"
            onClick={handleClick}
        >
            <span>URL：{url}</span>
        </button>
    );
};

export default MessageWebContent;
