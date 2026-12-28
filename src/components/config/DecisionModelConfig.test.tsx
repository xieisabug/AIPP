import { describe, it, expect, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { useForm } from "react-hook-form";
import { mockInvokeHandler, clearAllMockHandlers } from "@/__tests__/mocks/tauri";
import { findProviderApiType } from "./providerApiTypes";
import { isDecisionRequestMode, supportsRequestModeToggle } from "./llmModelTypes";
import ModelRequestModeToggle from "./ModelRequestModeToggle";
import { SummaryConfigForm } from "./feature/forms/SummaryConfigForm";
import ButlerConfigCenter from "./butler/ButlerConfigCenter";
import { AiAutomationConfig } from "./pages/AiAutomationConfig";

describe("Decision model UI configuration (#340)", () => {
    beforeEach(() => {
        clearAllMockHandlers();
    });

    it("registers gemini and typesafe_jev providers and decision request modes", () => {
        expect(findProviderApiType("typesafe_jev")).toMatchObject({
            value: "typesafe_jev",
            kind: "http",
            defaultEndpoint: "https://api.typesafe.ai/v1/",
        });
        expect(findProviderApiType("gemini")).toMatchObject({
            value: "gemini",
            kind: "http",
            defaultEndpoint: "https://generativelanguage.googleapis.com/v1beta/",
        });

        expect(isDecisionRequestMode("jev_systemone")).toBe(true);
        expect(isDecisionRequestMode("openai_decisions")).toBe(true);
        expect(isDecisionRequestMode("gemini_decisions")).toBe(true);
        expect(isDecisionRequestMode("chat_completions")).toBe(false);
        expect(isDecisionRequestMode("responses")).toBe(false);

        expect(supportsRequestModeToggle("openai_api")).toBe(true);
        expect(supportsRequestModeToggle("gemini")).toBe(true);
        expect(supportsRequestModeToggle("typesafe_jev")).toBe(true);
    });

    it("displays decision short labels in ModelRequestModeToggle", () => {
        const { rerender } = render(
            <ModelRequestModeToggle
                requestMode="jev_systemone"
                availableModes={["jev_systemone"]}
                onToggle={() => undefined}
            />,
        );
        expect(screen.getByText("Jev")).toBeInTheDocument();

        rerender(
            <ModelRequestModeToggle
                requestMode="openai_decisions"
                availableModes={["chat_completions", "responses", "openai_decisions"]}
                onToggle={() => undefined}
            />,
        );
        expect(screen.getByText("Decisions")).toBeInTheDocument();

        rerender(
            <ModelRequestModeToggle
                requestMode="gemini_decisions"
                availableModes={["google_gemini", "gemini_decisions"]}
                onToggle={() => undefined}
            />,
        );
        expect(screen.getByText("Gemini Dec.")).toBeInTheDocument();
    });

    it("should offer OpenAI protocols when a saved protocol needs to be reselected", async () => {
        let selected = "";
        render(<ModelRequestModeToggle
            requestMode="provider_mode_mismatch"
            availableModes={["chat_completions", "responses", "openai_decisions"]}
            onToggle={mode => { selected = mode; }}
        />);
        const trigger = screen.getByRole("button", { name: "请求协议：需重选协议" });
        fireEvent.keyDown(trigger, { key: "ArrowDown" });
        const items = await screen.findAllByRole("menuitemradio");
        expect(items).toHaveLength(3);
        expect(screen.queryByRole("menuitemradio", { name: /Jev|Gemini/ })).toBeNull();
        fireEvent.click(screen.getByRole("menuitemradio", { name: /OpenAI Decisions/ }));
        expect(selected).toBe("openai_decisions");
    });

    it.each([
        ["TypeSafe / Jev Latest", "jev-latest", "jev_systemone"],
        ["OpenAI / GPT-6 Luna", "gpt-6-luna", "openai_decisions"],
        ["Vertex AI / Gemini Decision 2", "gemini-decision-2", "gemini_decisions"],
    ])("shows the review threshold and tests the selected decision model for %s", async (name, code, mode) => {
        const calls: Array<{ cmd: string; args: unknown }> = [];
        mockInvokeHandler("get_models_for_select", (args) => {
            calls.push({ cmd: "get_models_for_select", args });
            return [
                {
                    id: 1,
                    name,
                    code,
                    llm_provider_id: 9,
                    request_mode: mode,
                    is_decision: true,
                },
            ];
        });
        mockInvokeHandler("test_decision_model", (args) => {
            calls.push({ cmd: "test_decision_model", args });
            return {
                ok: true,
                protocol: mode,
                protocol_label: name,
                latency_ms: 42,
                probability: 0.99,
                input_tokens: 18,
                message: `连接成功（${name}，42ms，探针概率 99.0%）`,
            };
        });

        function Harness() {
            const form = useForm({
                defaultValues: {
                    assistant_ai_enabled: true,
                    title_summary_enabled: false,
                    title_model: "",
                    title_summary_length: "100",
                    title_prompt: "",
                    form_autofill_enabled: false,
                    form_autofill_model: "",
                    default_decision_model: `${code}%%9`,
                    auto_review_output_mode: "auto",
                    auto_review_decision_threshold: "0.90",
                    context_compaction_enabled: false,
                    context_max_input_tokens: "128000",
                    context_compaction_threshold: "0.80",
                    context_tail_ratio: "0.30",
                },
            });
            return <SummaryConfigForm form={form} onSave={async () => undefined} />;
        }

        render(<Harness />);

        expect(await screen.findByText("决策放行安全阈值")).toBeInTheDocument();
        expect(screen.queryByText("审核输出方式")).toBeNull();
        expect(calls.some((c) => c.cmd === "get_models_for_select" && (c.args as { includeDecision?: boolean })?.includeDecision === true)).toBe(true);

        fireEvent.click(screen.getByRole("button", { name: "测试决策接口" }));
        await waitFor(() => {
            expect(calls).toContainEqual({
                cmd: "test_decision_model",
                args: { providerId: 9, modelCode: code },
            });
        });
        expect(await screen.findByText(/连接成功.*99\.0%/)).toBeInTheDocument();
    });

    it("shares one model across Butler and automation and clears old overrides on save", async () => {
        const summary: Record<string, string> = {
            default_decision_model: "gpt-6-luna%%1",
            auto_review_model: "old-review",
            auto_review_provider_id: "4",
        };
        const writes: unknown[] = [];
        mockInvokeHandler("get_all_feature_config", () => [
            { id: 1, feature_code: "experimental", key: "butler_experiment_enabled", value: "true", data_type: "string" },
            { id: 2, feature_code: "experimental", key: "butler_group_dispatch_model_id", value: "old-group%%2", data_type: "string" },
            ...Object.entries(summary).map(([key, value]) => ({ feature_code: "conversation_summary", key, value })),
        ]);
        mockInvokeHandler("save_feature_config", args => {
            writes.push(args);
            if (args?.featureCode === "conversation_summary") Object.assign(summary, args.config);
        });
        mockInvokeHandler("get_experimental_summary_task_status", () => ({ mcp_running: false }));
        mockInvokeHandler("get_tool_review_output_capability", () => ({ prompt: false }));
        mockInvokeHandler("get_models_for_select", (args) => {
            if ((args as { includeDecision?: boolean })?.includeDecision) {
                return [
                    {
                        id: 2,
                        name: "OpenAI / GPT-6 Luna",
                        code: "gpt-6-luna",
                        llm_provider_id: 1,
                        request_mode: "openai_decisions",
                        is_decision: true,
                    },
                ];
            }
            return [
                { id: 1, name: "OpenAI / GPT-4o", code: "gpt-4o", llm_provider_id: 1, request_mode: "chat_completions", is_decision: false },
            ];
        });
        mockInvokeHandler("get_filtered_models_for_select", args => (args as { assistantType: number }).assistantType === 4
            ? [{ id: 0, name: "本机 Claude Code", code: "acp", llm_provider_id: 2 }]
            : [{ id: 1, name: "OpenAI / GPT-4o", code: "gpt-4o", llm_provider_id: 1 }]);
        mockInvokeHandler("get_voice_models_for_select", () => []);
        mockInvokeHandler("get_vision_models_for_select", () => []);
        mockInvokeHandler("get_butler_feishu_status", () => null);
        mockInvokeHandler("get_butler_feishu_runtime_status", () => null);
        mockInvokeHandler("get_butler_chief_avatar", () => null);
        mockInvokeHandler("get_butler_proactive_status", () => null);
        mockInvokeHandler("get_butler_proactive_config", () => null);
        mockInvokeHandler("get_platform", () => "windows");

        const view = render(<ButlerConfigCenter />);
        expect(await screen.findByText("默认决策 / 审核模型")).toBeInTheDocument();
        expect(screen.queryByText("群聊路由决策模型")).toBeNull();
        expect(await screen.findByText("OpenAI / GPT-6 Luna [决策]")).toBeInTheDocument();
        expect(screen.queryByRole("button", { name: "测试决策接口" })).not.toBeInTheDocument();
        fireEvent.keyDown(screen.getByRole("combobox", { name: "总管家主模型" }), { key: "ArrowDown" });
        expect(await screen.findByRole("option", { name: "本机 Claude Code" })).toBeInTheDocument();
        expect(screen.getByRole("option", { name: "OpenAI / GPT-4o" })).toBeInTheDocument();
        fireEvent.keyDown(screen.getByRole("listbox"), { key: "Escape" });

        async function chooseAndSave(option: string, expected: string) {
            fireEvent.keyDown(await screen.findByRole("combobox", { name: "默认决策与审核模型" }), { key: "Enter" });
            fireEvent.keyDown(await screen.findByRole("option", { name: option }), { key: "Enter" });
            fireEvent.click(screen.getByRole("button", { name: "保存配置" }));
            await waitFor(() => expect(summary.default_decision_model).toBe(expected));
            expect(writes.at(-1)).toMatchObject({
                featureCode: "conversation_summary", partial: true,
                config: { default_decision_model: expected, auto_review_model: "", auto_review_provider_id: "" },
            });
        }
        await chooseAndSave("未设置", "");
        view.rerender(<AiAutomationConfig />);
        const picker = await screen.findByRole("combobox", { name: "默认决策与审核模型" });
        expect(picker).toHaveTextContent("未设置");
        expect(screen.queryByRole("combobox", { name: "自动审核模型" })).toBeNull();
        expect(screen.queryByText("决策放行安全阈值")).toBeNull();
        await chooseAndSave("OpenAI / GPT-6 Luna [决策]", "gpt-6-luna%%1");
        expect(await screen.findByText("决策放行安全阈值")).toBeVisible();
        view.rerender(<ButlerConfigCenter />);
        expect(await screen.findByText("OpenAI / GPT-6 Luna [决策]")).toBeInTheDocument();
        expect(writes).toHaveLength(2);
    });
});
