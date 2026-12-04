import { act, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { QuotaDetailsList, type QuotaWindow } from "./quotaVisuals";

it("should compare remaining quota with remaining time and move the marker without a new reading", () => {
    vi.useFakeTimers();
    const now = Date.UTC(2026, 11, 4, 3);
    vi.setSystemTime(now);
    const hour = 3_600_000;
    const windows = [
        { label: "每周", remainingPercent: 47.91, resetsAt: new Date(now + 84 * hour).toISOString() },
        { label: "5 小时", remainingPercent: 71.61, resetsAt: new Date(now + 1.5 * hour).toISOString() },
    ];
    const view = render(<QuotaDetailsList windows={windows} compact />);
    try {
        const weekly = screen.getByRole("progressbar", { name: "每周" });
        const short = screen.getByRole("progressbar", { name: "5 小时" });
        expect(weekly.querySelector("[aria-hidden]")).toHaveStyle({ left: "50%" });
        expect(short.querySelector("[aria-hidden]")).toHaveStyle({ left: "30%" });
        act(() => vi.advanceTimersByTime(0.5 * hour));
        expect(short).toHaveAttribute("aria-valuetext", "剩余 71.61%，按时间进度应剩 20%");
        expect(short.querySelector("[aria-hidden]")).toHaveStyle({ left: "20%" });
        act(() => vi.advanceTimersByTime(hour));
        expect(short.querySelector("[aria-hidden]")).toBeNull();
    } finally {
        view.unmount();
        vi.useRealTimers();
    }
});

it("should omit markers when the current window cannot be determined", () => {
    const future = new Date(Date.now() + 600_000).toISOString();
    const windows: QuotaWindow[] = [
        { label: "每周", resetsAt: null, remainingPercent: 100 },
        { label: "每周", resetsAt: "invalid", remainingPercent: 100 },
        { label: "5 小时", resetsAt: "1970-01-01T00:00:00Z", remainingPercent: 100 },
        { label: "Codex · 1 分钟", resetsAt: future, remainingPercent: 100 },
        { label: "本账期 · 总额度", resetsAt: future, remainingPercent: 30 },
        { label: "每周", resetsAt: future, remainingPercent: null, remainingAmount: 20 },
    ];
    render(<QuotaDetailsList windows={windows} />);
    const bars = screen.getAllByRole("progressbar");
    expect(bars).toHaveLength(5);
    for (const bar of bars) expect(bar.querySelector("[aria-hidden]")).toBeNull();
});
