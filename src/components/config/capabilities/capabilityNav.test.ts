import { describe, expect, it } from "vitest";
import { formatCapabilityRoute, parseCapabilityRoute } from "./capabilityNav";
import { resolveAvailableNavigation, resolveConfigNavigation } from "@/lib/settingsNavigation";
import { searchSettings } from "@/lib/settingsSearchIndex";

const desktop = new Set(["assistant-config", "capabilities-config", "plugins-config"]);
const mobile = new Set(["assistant-config", "mcp-config", "skills-config", "plugins-config"]);

describe("capability routes", () => {
    it("parses view, tab and anchor and falls back to the discover home", () => {
        expect(parseCapabilityRoute()).toEqual({ view: "discover" });
        expect(parseCapabilityRoute("discover-apps")).toEqual({ view: "discover", tab: "apps" });
        expect(parseCapabilityRoute("installed-skills#update")).toEqual({ view: "installed", tab: "skills", anchor: "update" });
        expect(parseCapabilityRoute("installed-assistants")).toEqual({ view: "installed" });
        expect(parseCapabilityRoute("bogus-apps")).toEqual({ view: "discover" });
    });

    it("round-trips formatted routes", () => {
        for (const raw of ["discover", "discover-skills", "installed", "installed-apps#auth"]) {
            expect(formatCapabilityRoute(parseCapabilityRoute(raw))).toBe(raw);
        }
    });
});

describe("legacy capability entries", () => {
    it("maps old apps and Skills entries onto the desktop capability page", () => {
        expect(resolveAvailableNavigation("mcp-config", undefined, desktop)).toEqual({ menu: "capabilities-config", subNav: "discover-apps" });
        expect(resolveAvailableNavigation("apps", undefined, desktop)).toEqual({ menu: "capabilities-config", subNav: "discover-apps" });
        expect(resolveAvailableNavigation("skills-config", "x", desktop)).toEqual({ menu: "capabilities-config", subNav: "installed-skills" });
        expect(resolveAvailableNavigation("capabilities", "installed", desktop)).toEqual({ menu: "capabilities-config", subNav: "installed" });
        expect(resolveConfigNavigation("capabilities-config")).toEqual({ menu: "capabilities-config", subNav: undefined });
    });

    it("keeps the old menus where they still exist and rejects unavailable ones", () => {
        expect(resolveAvailableNavigation("mcp-config", "y", mobile)).toEqual({ menu: "mcp-config", subNav: "y" });
        expect(resolveAvailableNavigation("capabilities-config", undefined, mobile)).toBeNull();
        expect(resolveAvailableNavigation("vault-config", undefined, desktop)).toBeNull();
    });

    it("settings search still finds apps and Skills on desktop and opens the capability page", () => {
        const apps = searchSettings("应用与工具", { isMobilePlatform: false, availableMenus: desktop });
        expect(apps[0]).toMatchObject({ id: "apps-tools", menu: "capabilities-config", subNav: "discover-apps" });
        const skills = searchSettings("skills", { isMobilePlatform: false, availableMenus: desktop });
        expect(skills[0]).toMatchObject({ id: "skills", menu: "capabilities-config", subNav: "installed-skills" });
        const onMobile = searchSettings("skills", { isMobilePlatform: true, availableMenus: mobile });
        expect(onMobile[0]).toMatchObject({ id: "skills", menu: "skills-config" });
    });
});
