import { render, screen, fireEvent } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { OptionSelect } from "./OptionSelect";

it("should allow clearing a numeric selection without leaking internal values", async () => {
    const change = vi.fn();
    render(<OptionSelect aria-label="参数" value={0} options={[
        { value: "", label: "不引用" }, { value: 0, label: "编号零" },
    ]} onValueChange={change} />);
    const trigger = screen.getByRole("combobox", { name: "参数" });
    expect(trigger).toHaveTextContent("编号零");
    fireEvent.keyDown(trigger, { key: "Enter" });
    fireEvent.click(await screen.findByRole("option", { name: "不引用" }));
    expect(change).toHaveBeenCalledWith("");
});
