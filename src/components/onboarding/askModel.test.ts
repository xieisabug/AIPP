import { beforeEach, expect, it, vi } from "vitest";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";
import { askModel } from "./onboardingService";

vi.mock("@tauri-apps/api/core", async () => import("@/__tests__/mocks/tauri"));

beforeEach(() => {
    clearAllMockHandlers();
    mockInvokeHandler("onboarding_provider_endpoints", () => ({}));
});

it.each([
    [4, "codex_app_server", "", true, "测试提供商"],
    [4, "codex_app_server", "agent-model", true, "测试提供商 / agent-model"],
    [4, "codex_app_server", "", false, null],
    [0, "codex_app_server", "agent-model", true, null],
    [0, "ollama", "api-model", true, "测试提供商 / api-model"],
    [0, "ollama", "missing", true, null],
] as const)("resolves the Ask binding for type %s, provider %s, model %s, enabled %s", async (kind, api, code, enabled, expected) => {
    mockInvokeHandler("get_assistant", ({ assistantId } = {}) => {
        expect(assistantId).toBe(1);
        return { assistant: { assistant_type: kind }, model: [{ provider_id: 9, model_code: code }] };
    });
    mockInvokeHandler("get_llm_providers", () => [{ id: 9, name: "测试提供商", api_type: api, is_enabled: enabled }]);
    mockInvokeHandler("get_filtered_models_for_select", () => [{ llm_provider_id: 9, code: "api-model" }]);
    expect(await askModel()).toBe(expected);
});
