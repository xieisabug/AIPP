import { render } from "@testing-library/react";
import { expect, it } from "vitest";
import { ProviderLogo } from "./BrandLogo";
import { ACP_CLI_OPTIONS, PROVIDER_API_TYPES } from "./providerApiTypes";

const assets = import.meta.glob("/public/brand-logos/*.svg", { query: "?url" });

function expectMark(element: Element | null, mark: string) {
    expect(element).toHaveAttribute("aria-hidden", "true");
    expect(element?.getAttribute("style")).toContain(`brand-logos/${mark}.svg`);
    expect(assets[`/public/brand-logos/${mark}.svg`]).toBeTypeOf("function");
}

it("ships a local brand mark for every provider and ACP CLI option", () => {
    const { container, rerender } = render(<ProviderLogo apiType="acp" />);
    for (const type of PROVIDER_API_TYPES) {
        rerender(<ProviderLogo apiType={type.value} />);
        const url = container.firstElementChild?.getAttribute("style")?.match(/brand-logos\/([\w-]+)\.svg/);
        expect(url, type.label).toBeTruthy();
        expectMark(container.firstElementChild, url![1]);
    }
    const cliMarks = ["claudecode", "geminicli", "kimi", "deepseek"];
    ACP_CLI_OPTIONS.forEach((cli, index) => {
        rerender(<ProviderLogo apiType="acp" cli={cli.value} />);
        expectMark(container.firstElementChild, cliMarks[index]);
    });
});

it("uses the requested size for both branded and unknown providers", () => {
    const { container, rerender } = render(<ProviderLogo apiType="pi" />);
    expect(container.firstElementChild).toHaveStyle({ width: "24px", height: "24px" });
    for (const apiType of ["pi", "unknown"]) {
        rerender(<ProviderLogo apiType={apiType} size={18} />);
        expect(container.firstElementChild).toHaveStyle({ width: "18px", height: "18px" });
    }
});
