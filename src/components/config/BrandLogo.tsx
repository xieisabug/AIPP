import { Box } from "lucide-react";

const providerMarks = new Map(Object.entries({
    openai: "openai", openai_api: "openai", anthropic: "anthropic", gemini: "gemini", vertex: "vertexai",
    typesafe_jev: "typesafeai", deepseek: "deepseek", ollama: "ollama", cohere: "cohere",
    modelbest: "modelbest", moss: "moss",
    opencode_go: "opencode", magpie: "magpie", github_copilot: "githubcopilot", acp: "acp",
    codex_app_server: "codex", claude_sdk: "claudecode", pi: "pi", cursor: "cursor",
    opencode: "opencode", kiro: "kiro", antigravity: "antigravity",
}));

const acpMarks = new Map(Object.entries({
    "claude-code-acp": "claudecode", gemini: "geminicli", kimi: "kimi", "dsh-acp-server": "deepseek",
}));

interface ProviderLogoProps {
    apiType: string;
    cli?: string;
    size?: 18 | 24;
}

export function ProviderLogo({ apiType, cli, size = 24 }: ProviderLogoProps) {
    const product = apiType === "acp" && cli ? acpMarks.get(cli) : undefined;
    const mark = product ?? providerMarks.get(apiType);
    const dimensions = { width: size, height: size };
    if (!mark) return <Box aria-hidden="true" className="shrink-0" style={dimensions} />;
    const mask = `url("${import.meta.env.BASE_URL}brand-logos/${mark}.svg") center / contain no-repeat`;
    return <span aria-hidden="true" className="inline-block shrink-0 bg-current" style={{ ...dimensions, mask, WebkitMask: mask }} />;
}
