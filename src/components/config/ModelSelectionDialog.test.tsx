import { fireEvent, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import ModelSelectionDialog from "./ModelSelectionDialog";

it("should show model names and submit recommended protocols for new selections", () => {
    const onConfirm = vi.fn();
    const onOpenChange = vi.fn();
    const common = { description: "", vision_support: true, audio_support: false, video_support: false,
        available_modes: ["anthropic_messages", "responses"], request_mode: "responses" };
    render(<ModelSelectionDialog open loading={false} onConfirm={onConfirm} onOpenChange={onOpenChange}
        modelData={{ missing_models: [], available_models: [
            { ...common, name: "MiniMax M3", code: "minimax-m3", is_selected: false },
            { ...common, name: "Existing", code: "existing", is_selected: true },
        ] }} />);
    expect(screen.getByText("MiniMax M3")).toBeVisible();
    expect(screen.queryByRole("combobox")).toBeNull();
    fireEvent.click(screen.getByRole("checkbox", { name: "MiniMax M3" }));
    fireEvent.click(screen.getByRole("button", { name: "确认更新" }));
    expect(onConfirm).toHaveBeenCalledWith([
        expect.objectContaining({ code: "minimax-m3", is_selected: true, request_mode: "anthropic_messages" }),
        expect.objectContaining({ code: "existing", is_selected: true, request_mode: "responses" }),
    ]);
    expect(onOpenChange).not.toHaveBeenCalled();
});

it("should hide unsupported MOSS models from refresh, totals and selection", () => {
    const onConfirm = vi.fn();
    const common = { vision_support: false, audio_support: false, video_support: false };
    render(<ModelSelectionDialog open apiType="moss" loading={false} onConfirm={onConfirm} onOpenChange={vi.fn()}
        modelData={{ missing_models: [], available_models: [
            { ...common, name: "ASR", code: "moss-transcribe-diarize-pro", description: "语音识别",
                request_mode: "audio_transcriptions", audio_support: true, is_selected: true },
            { ...common, name: "TTS", code: "moss-tts-1.5-flash", description: "语音合成",
                request_mode: "unsupported", is_selected: false },
        ] }} />);
    expect(screen.getByRole("checkbox", { name: "ASR" })).toBeChecked();
    expect(screen.queryByText("TTS")).toBeNull();
    expect(screen.queryByRole("button", { name: "MOSS 模型用途" })).toBeNull();
    expect(screen.getByText("已选择 1 / 1 个模型")).toBeVisible();
    expect(screen.getByRole("img", { name: "语音识别" })).toBeVisible();
    expect(screen.queryByRole("img", { name: "音频输入" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "全选" }));
    fireEvent.click(screen.getByRole("button", { name: "确认更新" }));
    expect(onConfirm).toHaveBeenCalledWith([
        expect.objectContaining({ code: "moss-transcribe-diarize-pro", is_selected: true }),
    ]);
});
