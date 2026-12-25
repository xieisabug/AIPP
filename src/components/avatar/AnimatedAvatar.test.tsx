import { render, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { accessoriesOf, accessoryDefinitions } from "./avatarDefinition";
import AnimatedAvatar from "./AnimatedAvatar";
import { defaultAppearance } from "@/components/butler/butlerAppearance";

describe("avatar rendering", () => {
    it("should scale the alert dot independently of the avatar and its accessories", async () => {
        const outfits = [
            ...accessoriesOf("eyes").map(eyes => ({ eyes, head: null })),
            ...accessoriesOf("head").map(head => ({ eyes: null, head })),
            { eyes: "eyepatch", head: "crown" } as const,
        ];
        const { container } = render(<>{outfits.map(accessories => (
            <AnimatedAvatar key={`${accessories.eyes}-${accessories.head}`} animated compact size={36} state="alerting"
                appearance={{ ...defaultAppearance, shape: "whale", accessories }} />
        ))}</>);
        await waitFor(() => {
            const cores = container.querySelectorAll<SVGGElement>("[data-avatar-core]");
            expect(cores).toHaveLength(outfits.length);
            for (const core of cores) expect(core.style.transform).toContain("scaleX");
        });
        const avatars = container.querySelectorAll("svg");
        outfits.forEach(({ eyes, head }, index) => {
            const avatar = avatars[index];
            const core = avatar.querySelector("[data-avatar-core]")!;
            // SVG fill-box 会把透明的配饰也算进去，缩放圆点的组不能同时缩放头像。
            expect(core.parentElement).toHaveAttribute("transform", "translate(255 255)");
            expect(core.querySelector("circle")).toBeInTheDocument();
            expect(avatar.querySelector('[data-avatar-effect="alert"]')).toBeInTheDocument();
            for (const id of [eyes, head]) {
                if (!id) continue;
                const item = avatar.querySelector<SVGElement>(`[data-avatar-accessory="${id}"]`);
                expect(item).toBeInTheDocument();
                expect(core).not.toContainElement(item);
            }
        });
    });

    it("should keep the same accessories mounted when entering and leaving a morph", async () => {
        const appearance = { ...defaultAppearance, shape: "pebble", accessories: { eyes: "eyepatch", head: "baseball-cap" } } as const;
        const { container, rerender } = render(<AnimatedAvatar animated size={90} appearance={appearance} />);
        const accessories = Array.from(container.querySelectorAll("[data-avatar-accessory]"));
        expect(accessories).toHaveLength(2);

        rerender(<AnimatedAvatar animated size={90} appearance={appearance} state="computing" />);
        await waitFor(() => expect(container.querySelector("[data-avatar-core]")).toBeInTheDocument());
        for (const item of accessories) expect(item).toBeInTheDocument();

        rerender(<AnimatedAvatar animated size={90} appearance={appearance} state="idle" />);
        await waitFor(() => expect(container.querySelector("[data-avatar-core]")).toBeNull());
        for (const item of accessories) expect(item).toBeInTheDocument();
    });

    it("should show the terminal expression only while the blossom is coding", () => {
        const appearance = { ...defaultAppearance, shape: "blossom" as const };
        const { container, rerender } = render(<AnimatedAvatar animated appearance={appearance} state="coding" />);
        const expression = container.querySelector('[data-avatar-expression="coding"]');
        expect(expression).toHaveAttribute("opacity", "1");
        rerender(<AnimatedAvatar animated appearance={appearance} state="idle" />);
        expect(expression).toHaveAttribute("opacity", "0");
        rerender(<AnimatedAvatar animated appearance={appearance} actionRequest={{ action: "smile", sequence: 1 }} />);
        expect(container.firstChild).toHaveAttribute("data-avatar-action", "smile");
        expect(expression).toHaveAttribute("opacity", "0");
    });

    it("should tilt the equipped crown in place and settle it upright", async () => {
        const { container } = render(<AnimatedAvatar animated size={160}
            appearance={{ ...defaultAppearance, accessories: { eyes: null, head: "crown" } }}
            actionRequest={{ action: accessoryDefinitions.crown.action, sequence: 1 }} />);
        const crown = container.querySelector('[data-avatar-accessory="crown"]')!.firstElementChild;
        await waitFor(() => expect(crown).toHaveAttribute("transform", "translate(0 0) rotate(30) scale(1 1)"));
        const gaze = container.querySelector('[data-avatar-gaze="crown"]');
        await waitFor(() => expect(gaze).toHaveAttribute("transform", "translate(13 -18) rotate(0) scale(1 1)"));
        expect(crown).toHaveAttribute("transform", "translate(0 0) rotate(30) scale(1 1)");
        await waitFor(() => expect(container.firstChild).toHaveAttribute("data-avatar-action", "none"), { timeout: 2200 });
        expect(crown).toHaveAttribute("transform", "translate(0 0) rotate(0) scale(1 1)");
    });

    it("should serve rice for a whale smile and put the bowl away when the meal finishes", async () => {
        const { container } = render(<AnimatedAvatar animated size={200}
            appearance={{ ...defaultAppearance, shape: "whale" }} actionRequest={{ action: "smile", sequence: 1 }} />);
        const bowl = () => container.querySelector('[data-avatar-prop="rice-meal"]');
        expect(bowl()).toBeInTheDocument();
        await waitFor(() => expect(bowl()).toBeNull(), { timeout: 3300 });
        expect(container.firstChild).toHaveAttribute("data-avatar-action", "none");
    });

    it.each(["#4D6BFE", "#000000", "#D87855"])("should keep both eyes white on the whale when its body is %s", color => {
        const { container } = render(<AnimatedAvatar appearance={{ ...defaultAppearance, shape: "whale",
            colors: { ...defaultAppearance.colors, secondary: color }, accessories: { eyes: "blush", head: "flower" } }} />);
        expect(container.querySelectorAll(`path[fill="#FFFFFF"][stroke="${color}"]`)).toHaveLength(2);
        expect(container.querySelectorAll("[data-avatar-accessory]")).toHaveLength(2);
    });

    it("should render both original avatars in their selected solid colors", () => {
        const colors = { primary: "#CEF3DF", secondary: "#193B68" };
        const { container } = render(<><AnimatedAvatar appearance={{ ...defaultAppearance, colors }} />
            <AnimatedAvatar appearance={{ ...defaultAppearance, shape: "pebble", colors, accessories: { eyes: "round-glasses", head: "beret" } }} /></>);
        for (const avatar of container.querySelectorAll("svg")) {
            expect(avatar.querySelector(`path[fill="${colors.primary}"]`)).toBeInTheDocument();
            expect(avatar.querySelector(`path[fill="${colors.secondary}"]`)).toBeInTheDocument();
            expect(avatar.querySelector('[fill^="url("]')).toBeNull();
        }
        expect(container.querySelectorAll('[data-avatar-accessory="round-glasses"]')).toHaveLength(1);
        expect(container.querySelectorAll('[data-avatar-accessory="beret"]')).toHaveLength(1);
        expect(container.querySelectorAll('[data-avatar-active="false"]')).toHaveLength(2);
    });

    it("should keep compact viewBox at 48px when compact is set", () => {
        const { container } = render(<>
            <AnimatedAvatar size={48} appearance={defaultAppearance} />
            <AnimatedAvatar size={48} compact appearance={defaultAppearance} />
            <AnimatedAvatar size={48} compact appearance={{ ...defaultAppearance, accessories: { eyes: "blush", head: "beret" } }} />
        </>);
        const svgs = container.querySelectorAll("svg");
        expect(svgs[0]).toHaveAttribute("viewBox", "-55 -100 620 620");
        expect(svgs[1]).toHaveAttribute("viewBox", "-12 -12 534 534");
        expect(svgs[2]).toHaveAttribute("viewBox", svgs[1].getAttribute("viewBox"));
    });
});
