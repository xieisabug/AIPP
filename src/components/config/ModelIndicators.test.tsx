import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { ModelIndicators } from "./ModelIndicators";
import ModelTagBadge from "./ModelTagBadge";

it("should show chat input indicators as icons with hover labels", () => {
    const { container } = render(<ModelIndicators model={{
        code: "nex-n2.6", name: "nex-n2.6", description: "", request_mode: "chat_completions",
        vision_support: true, audio_support: false, video_support: true, is_selected: false,
    }} />);
    expect(container.textContent).toBe("");
    for (const label of ["图片输入", "视频输入"]) {
        expect(screen.getByRole("img", { name: label })).toHaveAttribute("title", label);
    }
});

it.each([["audio_transcriptions", "语音识别"], ["fc_duplex", "全双工"]])(
    "should keep only the model name and icon on a saved %s tag", (mode, label) => {
        const { container } = render(<ModelTagBadge model={{ code: "demo", name: "Demo", request_mode: mode }} />);
        expect(container.textContent).toBe("Demo");
        expect(screen.getByRole("img", { name: label })).toHaveAttribute("title", label);
    },
);
