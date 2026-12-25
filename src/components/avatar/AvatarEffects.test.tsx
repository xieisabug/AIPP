import { act, render } from "@testing-library/react";
import { motionValue } from "motion/react";
import { describe, expect, it, vi } from "vitest";
import { MorphParts } from "./AvatarEffects";

describe("AvatarEffects MorphParts DOM caching", () => {
    it("caches [data-piece] nodes per kind instead of calling querySelectorAll every frame", () => {
        const time = motionValue(0);
        const weight = motionValue(1);
        const { container, rerender } = render(
            <svg>
                <MorphParts kind="dots" time={time} weight={weight} color="#000000" />
            </svg>,
        );

        const group = container.querySelector('[data-avatar-effect="dots"]') as SVGGElement;
        expect(group).toBeTruthy();
        const querySpy = vi.spyOn(group, "querySelectorAll");

        // Advance time across 60 frames: cached node references must avoid querySelectorAll.
        act(() => {
            for (let i = 1; i <= 60; i++) {
                time.set(i * 0.033);
            }
        });
        expect(querySpy).not.toHaveBeenCalled();

        // Switching morph kind refreshes the cached nodes exactly once.
        rerender(
            <svg>
                <MorphParts kind="alert" time={time} weight={weight} color="#000000" />
            </svg>,
        );
        expect(querySpy).toHaveBeenCalledTimes(1);
        querySpy.mockClear();
        act(() => {
            time.set(2.5);
            time.set(2.533);
        });
        expect(querySpy).not.toHaveBeenCalled();
    });
});
