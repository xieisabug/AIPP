import { describe, expect, it, vi } from "vitest";
import { buildExperimentalConfigFormValues, saveExperimentalConfigValues } from "./experimentalConfigShared";

describe("butler capability rollout settings", () => {
    it("saves only edited Feishu access rules and binds the edit to the displayed application", async () => {
        const save = vi.fn();
        const baseline = { ...buildExperimentalConfigFormValues(new Map()), butler_feishu_app_id: "cli_current" };
        await saveExperimentalConfigValues(save, { ...baseline, butler_feishu_receive_group: false }, "butler", baseline);
        const changes = save.mock.calls[0][1];
        expect(changes.expected_feishu_app_id).toBe("cli_current");
        expect(changes.butler_feishu_receive_group).toBe("false");
        expect(changes).not.toHaveProperty("butler_feishu_allowed_open_ids");
        expect(changes).not.toHaveProperty("butler_feishu_app_id");
    });
    it("should preserve explicit disabled capabilities while defaulting old installs to enabled", () => {
        const values = buildExperimentalConfigFormValues(new Map([
            ["experimental", new Map([["butler_peer_collaboration_enabled", "false"]])],
        ]));
        expect(values.butler_peer_collaboration_enabled).toBe("false");
        expect(values).not.toHaveProperty("butler_task_dispatch_enabled");
        expect(values.butler_work_continuation_enabled).toBe("true");
    });
    it("should persist disabled capabilities without changing unrelated configuration", async () => {
        const save = vi.fn();
        const values = buildExperimentalConfigFormValues(new Map());
        await saveExperimentalConfigValues(save, { ...values, butler_peer_collaboration_enabled: false });
        expect(save.mock.calls[0][1]).not.toHaveProperty("butler_task_dispatch_enabled");
        expect(save).toHaveBeenCalledWith("experimental", expect.objectContaining({
            butler_peer_collaboration_enabled: "false",
            butler_work_continuation_enabled: "true",
        }), true);
    });
});

describe("conversation summary model selection", () => {
    it.each(["experimental", "conversation_summary"])("should load split and combined selections from %s", (group) => {
        for (const [model, provider] of [["shared", "7"], ["shared%%7", ""]]) {
            const config = new Map([[group, new Map([
                ["conversation_summary_model", model], ["conversation_summary_provider_id", provider],
            ])]]);
            expect(buildExperimentalConfigFormValues(config).conversation_summary_model).toBe("shared%%7");
        }
    });

    it("should require a new selection when the active configuration has lost its provider", () => {
        const config = new Map([
            ["experimental", new Map([["conversation_summary_model", "shared"]])],
            ["conversation_summary", new Map([["conversation_summary_model", "shared%%9"]])],
        ]);
        expect(buildExperimentalConfigFormValues(config).conversation_summary_model).toBe("");
    });

    it("should reload the selected provider when the experimental form saves a model", async () => {
        const save = vi.fn();
        const form = buildExperimentalConfigFormValues(new Map());
        await saveExperimentalConfigValues(save, { ...form, conversation_summary_model: "shared%%7" });
        const [group, changes] = save.mock.calls[0];
        expect(changes.conversation_summary_model).toBe("shared");
        expect(changes.conversation_summary_provider_id).toBe("7");
        const saved = new Map([[group, new Map(Object.entries(changes as Record<string, string>))]]);
        expect(buildExperimentalConfigFormValues(saved).conversation_summary_model).toBe("shared%%7");
    });

    it("should omit the summary selection when saving Butler settings", async () => {
        const save = vi.fn();
        await saveExperimentalConfigValues(save, buildExperimentalConfigFormValues(new Map()), "butler");
        const [group, changes, partial] = save.mock.calls[0];
        expect(group).toBe("experimental");
        expect(partial).toBe(true);
        expect(changes).not.toHaveProperty("conversation_summary_model");
        expect(changes).not.toHaveProperty("conversation_summary_provider_id");
    });
});

it("should save and clear duplex and vision selections independently of the helper model", async () => {
    const save = vi.fn();
    const settings = buildExperimentalConfigFormValues(new Map([["experimental", new Map([
        ["butler_helper_model_id", "normal%%12"],
        ["butler_duplex_model_id", "MiniCPM-o-5.5%%22"],
        ["butler_cua_vision_model_id", "deepseek-vl%%7"],
    ])]]));
    expect(settings.default_light_model).toBe("");
    expect(settings.butler_duplex_model_id).toBe("MiniCPM-o-5.5%%22");
    expect(settings.butler_cua_vision_model_id).toBe("deepseek-vl%%7");
    for (const value of ["MiniCPM-o-5.5%%33", ""]) {
        await saveExperimentalConfigValues(save, { ...settings, butler_duplex_model_id: value }, "butler");
        expect(save).toHaveBeenLastCalledWith("experimental", expect.objectContaining({
            butler_duplex_model_id: value,
            butler_cua_vision_model_id: "deepseek-vl%%7",
        }), true);
    }
    for (const value of ["qwen-vl%%9", ""]) {
        await saveExperimentalConfigValues(save, { ...settings, butler_cua_vision_model_id: value }, "butler");
        expect(save).toHaveBeenLastCalledWith("experimental", expect.objectContaining({
            butler_duplex_model_id: "MiniCPM-o-5.5%%22",
            butler_cua_vision_model_id: value,
        }), true);
    }
    for (const [, config] of save.mock.calls) {
        expect(config).not.toHaveProperty("butler_helper_model_id");
        expect(config).not.toHaveProperty("default_light_model");
    }
});
