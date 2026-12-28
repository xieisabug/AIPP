/// <reference types="node" />
import { expect, it } from "vitest";
import { readFileSync } from "node:fs";

const css = readFileSync("src/mobile/mobile.css", "utf8");

it("should wrap HSL channels in a color function for mobile surfaces", () => {
    expect(css).toContain("dialog-footer");
    expect(css).not.toMatch(/(?:background|border-top):[^;{}]*?(?<!hsl\()var\(--(?:background|border)\)/);
});
