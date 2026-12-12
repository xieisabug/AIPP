import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { NetworkProxyConfig } from "./pages/NetworkProxyConfig";
import SkillsConfig from "./SkillsConfig";
import LLMProviderConfig from "./LLMProviderConfig";

vi.mock("@/hooks/use-platform", () => ({ usePlatform: () => "windows", useIsMobilePlatform: () => false }));

afterEach(() => {
    clearAllMockHandlers();
    vi.unstubAllGlobals();
});

it("shows the page heading immediately and only enables the form after successfully reading its saved values", async () => {
    mockInvokeHandler("get_all_feature_config", () => { throw new Error("offline"); });
    render(<NetworkProxyConfig />);
    expect(screen.getByRole("heading", { name: "网络与代理" })).toBeVisible();
    expect(screen.getByRole("status", { name: "正在读取设置" })).toBeVisible();
    const retry = await screen.findByRole("button", { name: "重试" });
    expect(screen.queryByLabelText("请求超时时间（秒）")).toBeNull();
    mockInvokeHandler("get_all_feature_config", () => [
        { feature_code: "network_config", key: "request_timeout", value: "345" },
    ]);
    fireEvent.click(retry);
    expect(await screen.findByLabelText("请求超时时间（秒）")).toHaveValue(345);
    expect(screen.queryByText("未保存")).toBeNull();
});

it("keeps the provider creation wizard open when the first list response arrives", async () => {
    let finish!: () => void;
    const pending = new Promise<never[]>(resolve => { finish = () => resolve([]); });
    mockInvokeHandler("get_llm_providers", () => pending);
    mockInvokeHandler("vault_capability", () => ({ available: false }));
    render(<LLMProviderConfig />);
    expect(screen.queryByText("还没有配置提供商")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "添加提供商" }));
    expect(await screen.findByTestId("wizard-step")).toHaveTextContent("选择 API 类型");
    await act(async () => finish());
    expect(screen.getByTestId("wizard-step")).toHaveTextContent("选择 API 类型");
});

it("shows skill search before scanning finishes and discards a late response for the previous selection", async () => {
    vi.stubGlobal("innerWidth", 1440);
    const skills = ["Alpha", "Beta"].map(name => ({
        identifier: name, display_name: name, source_type: "agents", source_display_name: "Agents",
        file_path: name + "/SKILL.md", metadata: { tags: [], requires_files: [] },
    }));
    let finishScan!: () => void;
    let finishFirst!: () => void;
    const pending = new Promise<typeof skills>(resolve => { finishScan = () => resolve(skills); });
    const first = new Promise<{ content: string }>(resolve => { finishFirst = () => resolve({ content: "Alpha preview" }); });
    const getContent = vi.fn((args?: Record<string, unknown>) =>
        args?.identifier === "Alpha" ? first : { content: "Beta preview" });
    mockInvokeHandler("scan_skills", () => pending);
    mockInvokeHandler("get_skill_content", getContent);
    render(<SkillsConfig />);
    expect(screen.getByPlaceholderText("搜索Skills...")).toBeVisible();
    expect(screen.queryByText("暂无Skills")).toBeNull();
    expect(screen.queryByText("没有匹配的 Skills")).toBeNull();
    await act(async () => finishScan());
    await waitFor(() => expect(getContent).toHaveBeenCalledWith({ identifier: "Alpha" }));
    fireEvent.click(screen.getByText("Beta"));
    expect(await screen.findByText("Beta preview")).toBeVisible();
    await act(async () => finishFirst());
    expect(screen.queryByText("Alpha preview")).toBeNull();
    expect(screen.getByText("Beta preview")).toBeVisible();
});
