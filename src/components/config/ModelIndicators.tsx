import { Eye, Mic, Speech, Video, type LucideIcon } from "lucide-react";
import type { ModelForSelection, ModelTagItem } from "./llmModelTypes";

function Indicator({ icon: Icon, label }: { icon: LucideIcon; label: string }) {
    return (
        <span role="img" aria-label={label} title={label} className="inline-flex shrink-0 text-muted-foreground">
            <Icon aria-hidden="true" className="size-3.5" />
        </span>
    );
}

export function ModelIndicators({ model }: { model: ModelForSelection | ModelTagItem }) {
    if (model.request_mode === "audio_transcriptions") {
        return <Indicator icon={Mic} label="语音识别" />;
    }
    const duplex = model.request_mode === "fc_duplex";
    if (!("vision_support" in model)) {
        return duplex ? <Indicator icon={Speech} label="全双工" /> : null;
    }
    return (
        <span className="flex shrink-0 items-center gap-1">
            {duplex && <Indicator icon={Speech} label="全双工" />}
            {model.vision_support && <Indicator icon={Eye} label="图片输入" />}
            {model.audio_support && <Indicator icon={Mic} label="音频输入" />}
            {model.video_support && <Indicator icon={Video} label="视频输入" />}
        </span>
    );
}
