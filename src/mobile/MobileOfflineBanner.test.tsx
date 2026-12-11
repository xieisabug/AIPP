import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import MobileOfflineBanner from "./MobileOfflineBanner";

afterEach(() => vi.restoreAllMocks());

it("shows initial offline state and follows connection changes", () => {
    const online = vi.spyOn(navigator, "onLine", "get").mockReturnValue(false);
    render(<MobileOfflineBanner />);
    expect(screen.getByRole("status")).toHaveTextContent("当前无网络");
    online.mockReturnValue(true);
    fireEvent(window, new Event("online"));
    expect(screen.queryByRole("status")).toBeNull();
    online.mockReturnValue(false);
    fireEvent(window, new Event("offline"));
    expect(screen.getByRole("status")).toHaveTextContent("当前无网络");
});
