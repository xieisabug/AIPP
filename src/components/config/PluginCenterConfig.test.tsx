import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { pluginRuntime, type LoadedPlugin } from "@/services/PluginRuntime";
import PluginCenterConfig from "./PluginCenterConfig";
import { ConfirmHost } from "@/components/common/ConfirmHost";
import { __resetPlatformCacheForTests } from "@/hooks/use-platform";

vi.mock("@/services/PluginRuntime", () => ({ pluginRuntime: { reloadPlugins: vi.fn(), listThemeVariablesOf: vi.fn(() => []) } }));

const plugin: LoadedPlugin = {
    pluginId: 1, name: "朱砂", code: "theme", version: "1", pluginType: ["themeType"], instance: null,
};
const officialSource = { folderName: "theme", kind: "official", officialId: "theme", sourceLabel: "x", installedAt: "2026-11-24T00:00:00Z" };
const installed = { ...plugin, isActive: true, isInstalled: true, installSource: officialSource };
const catalogEntry = {
    id: "dir", code: "dir", name: "目录速查", description: "!dir 快捷命令", version: "0.1.0", pluginTypes: ["toolType", "applicationType"],
    permissions: ["bang.register"], source: { type: "zip", url: "https://example.com/dir.zip" }, dirs: [{ from: ".", to: "dir" }], sha256: "abc",
};

const openMine = async () => {
    fireEvent.mouseDown(await screen.findByRole("tab", { name: /我的插件/ }));
    fireEvent.click(screen.getByRole("tab", { name: /我的插件/ }));
};
const openRow = async (name: string) => {
    await openMine();
    fireEvent.click(await screen.findByRole("button", { name: new RegExp(`^${name}`) }));
    return screen.findByRole("dialog");
};

describe("插件页", () => {
    beforeEach(() => {
        __resetPlatformCacheForTests();
        const storage = new Map<string, string>();
        vi.stubGlobal("localStorage", {
            getItem: (key: string) => storage.get(key) ?? null,
            setItem: (key: string, value: string) => storage.set(key, value),
        });
        mockInvokeHandler("get_platform", () => "macos");
        mockInvokeHandler("list_plugins", () => [installed]);
        mockInvokeHandler("fetch_official_plugins", () => []);
        mockInvokeHandler("get_plugin_detail", () => null);
        vi.stubGlobal("innerWidth", 1440);
        for (const cmd of ["get_plugin_config", "get_plugin_hook_registrations", "list_plugin_hook_audit_logs"]) {
            mockInvokeHandler(cmd, () => []);
        }
        vi.mocked(pluginRuntime.reloadPlugins).mockReset().mockResolvedValue([]);
        vi.mocked(invoke).mockClear();
    });

    it("should show a load failure in the detail sheet and clear it after retry", async () => {
        const reload = vi.mocked(pluginRuntime.reloadPlugins);
        reload.mockResolvedValueOnce([{ ...plugin, loadError: "WebView 未能加载插件脚本" }]);
        reload.mockResolvedValueOnce([{ ...plugin, instance: {} as AippPlugin }]);
        render(<PluginCenterConfig pluginList={[]} />);
        const sheet = await openRow("朱砂");
        expect(within(sheet).getByRole("alert")).toHaveTextContent("WebView 未能加载插件脚本");
        expect(within(sheet).queryByRole("button", { name: "打开插件文件夹" })).toBeNull();
        fireEvent.click(within(sheet).getByRole("button", { name: "重试加载" }));
        await waitFor(() => expect(within(sheet).queryByRole("alert")).toBeNull());
        expect(within(sheet).getByText("已启用")).toBeVisible();
    });

    it("should guide the user to file permissions when the OS denies directory access", async () => {
        mockInvokeHandler("list_plugins", () => [{ ...installed, entryAccessError: "/theme/plugin.json: Permission denied" }]);
        vi.mocked(pluginRuntime.reloadPlugins).mockResolvedValue([]);
        render(<PluginCenterConfig pluginList={[]} />);
        const sheet = await openRow("朱砂");
        expect(within(sheet).getByRole("alert")).toHaveTextContent("显示简介 → 共享与权限");
        expect(within(sheet).getByRole("button", { name: "打开插件文件夹" })).toBeVisible();
        expect(within(sheet).getByText(/\/theme\/plugin.json/)).toBeVisible();
    });

    it("should show a persistent error when scanning the plugin root is denied", async () => {
        mockInvokeHandler("list_plugins", () => Promise.reject("PLUGIN_FILE_PERMISSION_DENIED: /plugins: Permission denied"));
        render(<PluginCenterConfig pluginList={[]} />);
        expect(await screen.findByRole("alert")).toHaveTextContent("/plugins: Permission denied");
        expect(screen.getByRole("button", { name: "重新扫描插件" })).toBeVisible();
    });

    it("should preview declarative avatar and accessory plugins without requiring a JS view", async () => {
        mockInvokeHandler("list_plugins", () => [{
            pluginId: 2, name: "萌宠包", code: "cute-pets", version: "0.1.0", pluginType: ["avatarType"],
            runtime: { type: "declarative", entry: "plugin.json" },
            contributions: { avatars: ["avatars/cat.json"], accessories: ["accessories/hat.json"] },
            isActive: true, isInstalled: true,
        }]);
        mockInvokeHandler("get_plugin_avatar_assets", () => ({
            avatars: [{
                id: "cute-pets:cat", localId: "cat", pluginCode: "cute-pets", pluginName: "萌宠包", label: "小猫",
                vectorParts: [{ type: "circle", cx: 255, cy: 255, r: 150, fill: "secondary" }],
                face: { x: 255, y: 240, scale: 1 }, crown: { x: 255, y: 80, scale: 1 }, headphones: { x: 255, y: 80, scale: 1 },
                clip: { x: 140, y: 100, scale: 1 }, propDock: { x: 400, y: 350, scale: 0.8 }, colorLabels: { secondary: "身体" }, capabilities: ["eyes", "headwear"],
            }],
            accessories: [{
                id: "cute-pets:hat", localId: "hat", pluginCode: "cute-pets", pluginName: "萌宠包", label: "魔法帽", slot: "head", anchor: "crown",
                followGaze: false, action: "hat", previewViewBox: "-100 -100 200 200", layers: [{ type: "circle", cx: 0, cy: 0, r: 40, fill: "#3B3E82" }],
            }],
        }));
        vi.mocked(pluginRuntime.reloadPlugins).mockResolvedValue([]);
        render(<PluginCenterConfig pluginList={[]} />);
        const sheet = await openRow("萌宠包");
        expect(await within(sheet).findByText("包含的助手形象（1）")).toBeVisible();
        expect(within(sheet).getByText("小猫")).toBeVisible();
        expect(within(sheet).getByText("包含的配饰（1）")).toBeVisible();
        expect(within(sheet).getByText("魔法帽")).toBeVisible();
        expect(within(sheet).queryByRole("tab", { name: "设置" })).toBeNull();
    });

    it("should open as the market and install official plugins through the verified official path", async () => {
        mockInvokeHandler("fetch_official_plugins", () => [catalogEntry, { ...catalogEntry, id: "ui", code: "ui", name: "仪表盘", pluginTypes: ["interfaceType"] }]);
        mockInvokeHandler("install_plugin_archive_source", () => ({ installedPlugins: [] }));
        vi.mocked(pluginRuntime.reloadPlugins).mockResolvedValue([]);
        render(<PluginCenterConfig pluginList={[]} />);
        const card = await screen.findByRole("button", { name: /目录速查/ });
        expect(within(card).getByText("官方")).toBeVisible();
        expect(within(card).getByText("快捷命令")).toBeVisible();
        expect(within(card).getByText("未安装")).toBeVisible();
        const chips = screen.getByRole("toolbar", { name: "插件分类" });
        expect(chips).toHaveTextContent("快捷命令1");
        expect(chips).toHaveTextContent("界面1");
        fireEvent.click(card);
        const sheet = await screen.findByRole("dialog");
        expect(within(sheet).getByText("在输入框添加 ! 快捷命令")).toBeVisible();
        fireEvent.click(within(sheet).getByRole("button", { name: "安装" }));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("install_plugin_archive_source", expect.objectContaining({
            officialId: "dir", expectedSha256: "abc", selections: [{ from: ".", to: "dir" }],
        })));
    });

    it("should preserve the disabled version when an update permission is declined", async () => {
        mockInvokeHandler("list_plugins", () => [{...installed,isActive:false,permissions:["plugin.storage"]}]);
        mockInvokeHandler("fetch_official_plugins", () => [{...catalogEntry, id:"theme",code:"theme",name:"朱砂",version:"2",
            dirs:[{from:".",to:"theme"}], permissions:["plugin.storage","conversation.read"]}]);
        mockInvokeHandler("install_plugin_archive_source", () => ({installedPlugins:[]}));
        render(<><PluginCenterConfig pluginList={[]} /><ConfirmHost /></>);
        const sheet = await openRow("朱砂");
        fireEvent.click(within(sheet).getByRole("button",{name:/更新到/}));
        const question = await screen.findByRole("alertdialog");
        expect(question).toHaveTextContent("新增权限：读取对话内容");
        expect(question).toHaveTextContent("保持停用");
        fireEvent.click(within(question).getByText("暂不更新"));
        expect(invoke).not.toHaveBeenCalledWith("install_plugin_archive_source",expect.anything());
        fireEvent.click(within(sheet).getByRole("button",{name:/更新到/}));
        fireEvent.click(within(await screen.findByRole("alertdialog")).getByText("同意新增权限并更新"));
        await waitFor(()=>expect(invoke).toHaveBeenCalledWith("install_plugin_archive_source",expect.objectContaining({
            approvedPermissions:{theme:["conversation.read"]},
        })));
    });

    it.each([false,true])("should uninstall with the selected data choice (%s)", async clearData => {
        mockInvokeHandler("list_plugins", () => [{...installed,isInstalled:false}]);
        mockInvokeHandler("uninstall_plugin", () => null);
        render(<PluginCenterConfig pluginList={[]} />);
        const sheet = await openRow("朱砂");
        fireEvent.click(within(sheet).getByRole("button",{name:"卸载"}));
        const dialog = await screen.findByRole("alertdialog");
        expect(within(dialog).getByRole("checkbox")).not.toBeChecked();
        if (clearData) fireEvent.click(within(dialog).getByRole("checkbox"));
        fireEvent.click(within(dialog).getByRole("button",{name: clearData ? "卸载并清除数据" : "卸载并保留数据"}));
        await waitFor(()=>expect(invoke).toHaveBeenCalledWith("uninstall_plugin",{pluginId:1,clearData}));
    });

    it("should show the saved catalog immediately and replace it when the background request completes", async () => {
        mockInvokeHandler("fetch_official_plugins", () => [catalogEntry]);
        const first = render(<PluginCenterConfig pluginList={[]} />);
        await screen.findByRole("button", { name: /目录速查/ });
        first.unmount();

        let finish!: (items: typeof catalogEntry[]) => void;
        mockInvokeHandler("fetch_official_plugins", () => new Promise(resolve => { finish = resolve; }));
        const second = render(<PluginCenterConfig pluginList={[]} />);
        expect(screen.getByRole("button", { name: /目录速查/ })).toBeVisible();
        expect(screen.getByRole("button", { name: "刷新插件市场和已安装插件" })).toBeDisabled();
        finish([{ ...catalogEntry, name: "新版目录速查" }]);
        await screen.findByRole("button", { name: /新版目录速查/ });
        second.unmount();

        mockInvokeHandler("fetch_official_plugins", () => []);
        render(<PluginCenterConfig pluginList={[]} />);
        expect(screen.getByRole("button", { name: /新版目录速查/ })).toBeVisible();
        expect(await screen.findByText("没有匹配的插件。")).toBeVisible();
    });

    it("should keep the cached list available after a refresh failure and allow a proxy retry", async () => {
        mockInvokeHandler("fetch_official_plugins", () => [catalogEntry]);
        const first = render(<PluginCenterConfig pluginList={[]} />);
        await screen.findByRole("button", { name: /目录速查/ });
        first.unmount();

        mockInvokeHandler("fetch_official_plugins", args => {
            if (args?.useProxy) return [{ ...catalogEntry, name: "更新后的插件" }];
            throw new Error("网络连接失败");
        });
        render(<PluginCenterConfig pluginList={[]} />);
        const warning = await screen.findByRole("alert");
        expect(warning).toHaveTextContent("网络连接失败");
        expect(warning).toHaveTextContent("正在显示上次获取的插件目录");
        expect(screen.getByRole("button", { name: /目录速查/ })).toBeVisible();
        fireEvent.click(within(warning).getByRole("button", { name: "使用代理重试" }));
        expect(await screen.findByRole("button", { name: /更新后的插件/ })).toBeVisible();
        expect(screen.queryByRole("alert")).toBeNull();
    });

    it("should recover from an unreadable cache through the normal market retry", async () => {
        localStorage.setItem("aipp.officialPlugins.v1", "{");
        mockInvokeHandler("fetch_official_plugins", () => { throw new Error("请求超时"); });
        render(<PluginCenterConfig pluginList={[]} />);
        const warning = await screen.findByRole("alert");
        expect(warning).toHaveTextContent("无法获取插件市场");
        expect(warning).toHaveTextContent("请求超时");
        mockInvokeHandler("fetch_official_plugins", () => [catalogEntry]);
        fireEvent.click(within(warning).getByRole("button", { name: "重试" }));
        expect(await screen.findByRole("button", { name: /目录速查/ })).toBeVisible();
    });

    it("should label third-party installs as unofficial", async () => {
        mockInvokeHandler("list_plugins", () => [{ ...installed, installSource: { ...officialSource, kind: "github", officialId: null, sourceLabel: "someone/theme#main" } }]);
        vi.mocked(pluginRuntime.reloadPlugins).mockResolvedValue([]);
        render(<PluginCenterConfig pluginList={[]} />);
        await openMine();
        const row = await screen.findByRole("button", { name: /^朱砂/ });
        expect(within(row).queryByText("官方")).toBeNull();
        expect(within(row).getByText(/来自 GitHub · someone\/theme#main/)).toBeVisible();
        fireEvent.click(row);
        const sheet = await screen.findByRole("dialog");
        expect(within(sheet).getByRole("note")).toHaveTextContent("非官方插件");
    });

    it("should show an installed action only after the mobile quick install succeeds", async () => {
        mockInvokeHandler("get_platform", () => "android");
        mockInvokeHandler("fetch_official_plugins", () => [{ ...catalogEntry, permissions: [] }]);
        let finished = false;
        let complete!: () => void;
        mockInvokeHandler("list_plugins", () => finished ? [{ ...installed, name: catalogEntry.name, code: catalogEntry.code }] : []);
        mockInvokeHandler("install_plugin_archive_source", () => new Promise(resolve => {
            complete = () => { finished = true; resolve({ installedPlugins: [] }); };
        }));
        render(<PluginCenterConfig pluginList={[]} />);
        fireEvent.click(await screen.findByRole("button", { name: "安装 目录速查" }));
        expect(await screen.findByRole("button", { name: "正在安装 目录速查" })).toBeDisabled();
        expect(screen.queryByRole("dialog")).toBeNull();
        complete();
        fireEvent.click(await screen.findByRole("button", { name: "管理 目录速查" }));
        expect(await screen.findByRole("dialog")).toBeVisible();
    });

    it("should present the requested permissions before a mobile list install", async () => {
        mockInvokeHandler("get_platform", () => "android");
        mockInvokeHandler("fetch_official_plugins", () => [catalogEntry]);
        mockInvokeHandler("install_plugin_archive_source", () => { throw new Error("下载失败"); });
        render(<><PluginCenterConfig pluginList={[]} /><ConfirmHost /></>);
        const add = await screen.findByRole("button", { name: "安装 目录速查" });
        fireEvent.click(add);
        let confirmation = await screen.findByRole("alertdialog");
        expect(confirmation).toHaveTextContent("所需权限");
        fireEvent.click(within(confirmation).getByText("取消"));
        expect(invoke).not.toHaveBeenCalledWith("install_plugin_archive_source", expect.anything());
        fireEvent.click(add);
        confirmation = await screen.findByRole("alertdialog");
        fireEvent.click(within(confirmation).getByText("同意并安装"));
        expect(await screen.findByText("安装失败")).toBeVisible();
        fireEvent.click(screen.getByRole("button", { name: "查看 目录速查" }));
        expect(within(await screen.findByRole("dialog")).getByRole("button", { name: "重试" })).toBeVisible();
    });

    it("should toggle an installed mobile plugin independently of opening its detail", async () => {
        mockInvokeHandler("get_platform", () => "android");
        mockInvokeHandler("disable_plugin", () => null);
        render(<PluginCenterConfig pluginList={[]} />);
        fireEvent.click(await screen.findByRole("button", { name: "搜索与筛选" }));
        await openMine();
        const toggle = await screen.findByRole("switch", { name: "停用 朱砂" });
        fireEvent.click(toggle);
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("disable_plugin", { pluginId: 1, approvedPermissions: [] }));
        expect(screen.queryByRole("dialog")).toBeNull();
        fireEvent.click(screen.getByRole("button", { name: /^朱砂/ }));
        expect(within(await screen.findByRole("dialog")).getByRole("heading", { name: /朱砂/ })).toBeVisible();
    });
});
