// Keep the legacy read order aligned with api/ai/config.rs. A former
// group-only choice must never enable automatic review of tool calls.
export function readDecisionModel(read: (key: string) => string | undefined): string {
    const shared = read("default_decision_model")?.trim();
    if (shared) return shared;
    const code = read("auto_review_model")?.trim();
    const provider = read("auto_review_provider_id")?.trim();
    return code && provider && /^[1-9]\d*$/.test(provider) ? `${code}%%${provider}` : "";
}

export function decisionModelPatch(value: string) {
    // Clear legacy fields in the same save so clearing the shared model sticks.
    return { default_decision_model: value, auto_review_model: "", auto_review_provider_id: "" };
}
