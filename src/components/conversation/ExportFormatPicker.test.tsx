import { render, screen, fireEvent } from "@testing-library/react";
import { it, vi, expect } from "vitest";
import { ExportFormatPicker } from "./ExportFormatPicker";

it("should preserve the Android print action and block duplicate exports", () => {
    const onExport = vi.fn();
    const { rerender } = render(<ExportFormatPicker android exporting={null} onExport={onExport} />);
    fireEvent.click(screen.getByText("打印 / PDF"));
    expect(onExport).toHaveBeenCalledWith("pdf");
    rerender(<ExportFormatPicker android exporting="pdf" onExport={onExport} />);
    expect(screen.getAllByRole("button")).toHaveLength(4);
    for (const button of screen.getAllByRole("button")) expect(button).toBeDisabled();
});
