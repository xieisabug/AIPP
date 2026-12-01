import React from "react";
import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { normalizeAcpSessionState, useConversationEvents } from "@/hooks/useConversationEvents";
import { agentSessionRestoreUnsupported } from "@/utils/agentCapabilities";
import type { AcpConversationSessionState } from "@/data/Conversation";
import { clearAllMockHandlers, mockInvokeHandler } from "@/__tests__/mocks/tauri";

function createDeferred<T>() {
    let resolve!: (value: T) => void;
    const promise = new Promise<T>((promiseResolve) => {
        resolve = promiseResolve;
    });
    return { promise, resolve };
}

function baseAcpSessionState(
    overrides: Partial<AcpConversationSessionState> = {},
): AcpConversationSessionState {
    return {
        conversation_id: 42,
        session_id: "session-resume",
        title: null,
        updated_at: null,
        load_session_supported: false,
        session_resume_supported: true,
        restored_session_method: "resume",
        prompt_capabilities: {
            image: true,
            audio: false,
            embedded_context: true,
        },
        current_mode_id: null,
        modes: [],
        config_options: [
            {
                id: "model",
                name: "Model",
                category: "model",
                current_value: "sonnet",
                options: [{ value: "sonnet", name: "Sonnet" }],
            },
        ],
        plan: [],
        available_commands: [],
        has_active_prompt: false,
        context_tokens_used: 2048,
        context_window_size: 8192,
        session_cost_amount: 1.25,
        session_cost_currency: "USD",
        ...overrides,
    };
}

const HookHarness = () => {
    const { acpSessionState, applyAcpSessionState } = useConversationEvents({
        conversationId: 42,
    });

    return (
        <div>
            <div data-testid="session-id">{acpSessionState?.session_id ?? "none"}</div>
            <div data-testid="config-count">
                {acpSessionState?.config_options.length ?? 0}
            </div>
            <div data-testid="context-used">
                {acpSessionState?.context_tokens_used ?? "none"}
            </div>
            <div data-testid="context-size">
                {acpSessionState?.context_window_size ?? "none"}
            </div>
            <button
                type="button"
                onClick={() => applyAcpSessionState(baseAcpSessionState())}
            >
                apply session
            </button>
        </div>
    );
};

describe("useConversationEvents ACP session state", () => {
    it("should show an active prompt while a native bridge reports busy", () => {
        expect(normalizeAcpSessionState({ agent_kind: "pi", is_busy: true })?.has_active_prompt).toBe(true);
        expect(normalizeAcpSessionState({ agent_kind: "pi", is_busy: false })?.has_active_prompt).toBe(false);
    });
    const restoreNotice = (snapshot: Record<string, unknown>) =>
        agentSessionRestoreUnsupported(normalizeAcpSessionState({ session_id: "saved", ...snapshot }));

    it.each(["pi", "cursor", "opencode", "kiro", "antigravity", "claude_sdk", "codex_app_server"])(
        "should suppress the unsupported notice when %s declares native resume",
        agent_kind => {
            expect(restoreNotice({ agent_kind, load_session_supported: false, session_resume_supported: false,
                agent_capabilities: { sessions: { load: { support: "unsupported" }, resume: { support: "supported" } } },
            })).toBe(false);
        },
    );

    it("should warn only when both negotiated capabilities are explicitly unsupported", () => {
        const snapshot = (load: string, resume: string) => ({
            agentCapabilities: { sessions: { load: { support: load }, resume: { support: resume } } },
        });
        expect(restoreNotice(snapshot("supported", "unsupported"))).toBe(false);
        expect(restoreNotice(snapshot("unknown", "unsupported"))).toBe(false);
        expect(restoreNotice(snapshot("unsupported", "unsupported"))).toBe(true);
        expect(restoreNotice({ ...snapshot("unsupported", "unsupported"), session_id: null })).toBe(false);
    });

    it("should preserve missing legacy flags and honor explicit ACP handshake results", () => {
        expect(restoreNotice({ agent_kind: "pi" })).toBe(false);
        expect(restoreNotice({ loadSessionSupported: false })).toBe(false);
        expect(restoreNotice({ loadSessionSupported: true, sessionResumeSupported: false })).toBe(false);
        expect(restoreNotice({ loadSessionSupported: false, sessionResumeSupported: false })).toBe(true);
    });

    afterEach(() => {
        clearAllMockHandlers();
        vi.clearAllMocks();
    });

    it.each(["warmup", "event"])("keeps newer %s state when an older null sync resolves later", async source => {
        const staleAcpSync = createDeferred<AcpConversationSessionState | null>();

        mockInvokeHandler("get_conversation_runtime_state", () => ({
            conversation_id: 42,
            is_running: false,
            phase: "idle",
            epoch: 0,
            revision: 0,
        }));
        mockInvokeHandler("get_conversation_shine_state", () => ({
            conversation_id: 42,
            epoch: 0,
            revision: 0,
            primary_target: { target_type: "none" },
        }));
        mockInvokeHandler("get_acp_session_state", () => staleAcpSync.promise);

        render(<HookHarness />);

        if (source === "warmup") fireEvent.click(screen.getByText("apply session"));
        else await act(() => emit("conversation_event_42", { type: "acp_session_state_snapshot", data: { state: baseAcpSessionState() } }));
        expect(screen.getByTestId("session-id")).toHaveTextContent("session-resume");
        expect(screen.getByTestId("config-count")).toHaveTextContent("1");
        expect(screen.getByTestId("context-used")).toHaveTextContent("2048");
        expect(screen.getByTestId("context-size")).toHaveTextContent("8192");

        await act(async () => {
            staleAcpSync.resolve(null);
            await Promise.resolve();
        });

        expect(screen.getByTestId("session-id")).toHaveTextContent("session-resume");
        expect(screen.getByTestId("config-count")).toHaveTextContent("1");
        expect(screen.getByTestId("context-used")).toHaveTextContent("2048");
        expect(screen.getByTestId("context-size")).toHaveTextContent("8192");
    });
});


describe("normalizeAcpSessionState capability compatibility", () => {
    it("should keep capability absence unknown when reading a legacy snapshot", () => {
        const normalized = normalizeAcpSessionState(baseAcpSessionState());
        expect(normalized?.agent_capabilities).toBeNull();
        expect(normalized?.prompt_capabilities.image).toBe(true);
        expect(normalized?.config_options[0].current_value).toBe("sonnet");
    });

    it("should preserve live capability evidence and opaque choices when normalizing", () => {
        const capabilities = {
            schema_version: 1,
            driver_id: "vendor-agent",
            discovery: "session",
            configuration: {
                source: "session",
                complete: true,
                options: [{ id: "vendor/model:v2", current_value: "", options: [{ value: " opaque value " }] }],
            },
            operations: { set_config_option: { support: "unknown", source: "unknown" } },
        };
        const normalized = normalizeAcpSessionState({
            conversationId: 42,
            sessionId: "native-session",
            agentCapabilities: capabilities,
            configOptions: [{ id: "vendor/model:v2", currentValue: "", options: [{ value: " opaque value ", groupName: "vendor" }] }],
        });
        expect(normalized?.agent_capabilities).toBe(capabilities);
        expect(normalized?.agent_capabilities?.operations.set_config_option.support).toBe("unknown");
        expect(normalized?.config_options[0].options[0].value).toBe(" opaque value ");
        expect(normalized?.config_options[0].options[0].group_name).toBe("vendor");
        expect(normalized?.config_options[0].current_value).toBe("");
    });

    it("should replace capability data when a new session snapshot arrives", () => {
        const first = normalizeAcpSessionState({ ...baseAcpSessionState(), agent_capabilities: { driver_id: "provider-a" } });
        const second = normalizeAcpSessionState({ ...baseAcpSessionState(), agent_capabilities: { driver_id: "provider-b" } });
        expect(first?.agent_capabilities?.driver_id).toBe("provider-a");
        expect(second?.agent_capabilities?.driver_id).toBe("provider-b");
        expect(normalizeAcpSessionState(null)).toBeNull();
    });
});
