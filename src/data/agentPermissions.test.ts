import { describe, expect, it } from "vitest";
import {
    ANTIGRAVITY_MODES,
    CLAUDE_PERMISSION_MODES,
    CODEX_APPROVAL_POLICIES,
    CURSOR_AUTO_REVIEW,
    KIRO_AUTOPILOT,
    OPENCODE_PERMISSION,
    PI_APPROVAL,
    SESSION_PERMISSION_OPTIONS,
    isRiskyPermission,
    permissionLabel,
} from "./agentPermissions";

// 权限档位只能用这些名字：同名必须同义，换 Agent 时看名字就知道行为
const SHARED_VOCABULARY = new Set([
    "每次询问", "只读免审", "按需询问", "自动接受编辑", "自动审核", "不问询", "跳过审核", "规划",
    // OpenCode 独有
    "沿用本机配置", "全部拒绝",
]);

describe("agent permission vocabulary", () => {
    it("should only use the shared names for permission levels", () => {
        const levels = [ANTIGRAVITY_MODES, CLAUDE_PERMISSION_MODES, CODEX_APPROVAL_POLICIES, CURSOR_AUTO_REVIEW, KIRO_AUTOPILOT, OPENCODE_PERMISSION, PI_APPROVAL];
        for (const choices of levels) {
            for (const choice of choices) expect(SHARED_VOCABULARY, `${choice.value} → ${choice.label}`).toContain(choice.label);
        }
    });

    it("should give the same name to levels that behave the same across agents", () => {
        // 「只读放行、其余询问」：Pi read_only 与 Codex untrusted
        expect(permissionLabel(PI_APPROVAL, "read_only")).toBe(permissionLabel(CODEX_APPROVAL_POLICIES, "untrusted"));
        // 「不弹确认、不允许的直接失败」：Claude Code dontAsk 与 Codex never
        expect(permissionLabel(CLAUDE_PERMISSION_MODES, "dontAsk")).toBe(permissionLabel(CODEX_APPROVAL_POLICIES, "never"));
        // 「全部直接执行」在每个 Agent 都叫跳过审核
        for (const [choices, value] of [[CLAUDE_PERMISSION_MODES, "bypassPermissions"], [ANTIGRAVITY_MODES, "yolo"], [KIRO_AUTOPILOT, "on"],
            [PI_APPROVAL, "none"], [CURSOR_AUTO_REVIEW, "off"], [OPENCODE_PERMISSION, "allow"]] as const) {
            expect(permissionLabel(choices, value)).toBe("跳过审核");
        }
    });

    it("should mark every level that skips all confirmation as risky", () => {
        for (const [optionId, choices] of Object.entries(SESSION_PERMISSION_OPTIONS)) {
            for (const choice of choices) {
                if (choice.label === "跳过审核") expect(isRiskyPermission(optionId, choice.value), `${optionId}.${choice.value}`).toBe(true);
            }
        }
        expect(isRiskyPermission("sandbox", "danger-full-access")).toBe(true);
        expect(isRiskyPermission("approval_policy", "on-request")).toBe(false);
        expect(isRiskyPermission("unknown_option", "anything")).toBe(false);
    });

    it("should fall back to the raw value for unknown choices", () => {
        expect(permissionLabel(CODEX_APPROVAL_POLICIES, "on-failure")).toBe("on-failure");
    });
});
