import { render, screen, waitFor } from "@testing-library/react";
import { it, expect, vi } from "vitest";
import { Toaster } from "./sonner";

vi.mock("sonner", () => ({
    Toaster: ({ theme }: { theme: string }) => <output>{theme}</output>,
}));

it("should follow the app root even when system appearance differs", async () => {
    document.documentElement.classList.add("dark");
    try {
        render(<Toaster richColors />);
        expect(screen.getByRole("status")).toHaveTextContent("dark");
        document.documentElement.classList.remove("dark");
        await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("light"));
    } finally {
        document.documentElement.classList.remove("dark");
    }
});
