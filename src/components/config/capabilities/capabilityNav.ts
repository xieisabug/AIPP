/**
 * 能力页（需求 306）的位置：`subNav` 写成 `视图` 或 `视图-标签页`，可带 `#anchor`。
 * 例：`discover`（发现首页）、`discover-apps`、`installed-skills#update`。
 */
export type CapabilityView = "discover" | "installed";
export type CapabilityTab = "apps" | "skills";

export interface CapabilityRoute {
    view: CapabilityView;
    /** 发现视图不带标签页时是首页；已安装视图不带标签页时显示全部。 */
    tab?: CapabilityTab;
    anchor?: string;
}

const VIEWS = new Set<string>(["discover", "installed"]);
const TABS = new Set<string>(["apps", "skills"]);

export const DEFAULT_CAPABILITY_ROUTE: CapabilityRoute = { view: "discover" };

export function parseCapabilityRoute(subNav?: string): CapabilityRoute {
    if (!subNav) return DEFAULT_CAPABILITY_ROUTE;
    const [path, anchor] = subNav.split("#", 2);
    const [view, tab] = path.split("-", 2);
    const route: CapabilityRoute = VIEWS.has(view) ? { view: view as CapabilityView } : { ...DEFAULT_CAPABILITY_ROUTE };
    if (VIEWS.has(view) && tab && TABS.has(tab)) route.tab = tab as CapabilityTab;
    if (anchor) route.anchor = anchor;
    return route;
}

export function formatCapabilityRoute(route: CapabilityRoute): string {
    const path = route.tab ? `${route.view}-${route.tab}` : route.view;
    return route.anchor ? `${path}#${route.anchor}` : path;
}
