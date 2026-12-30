import { invoke } from "@tauri-apps/api/core";

// These fields are machine-local. They are intentionally separate from synced acp_env_vars.
function directory(variable: string, fallback: string, label = "配置目录", note?: string) {
    return {
        key: "agent_dir_" + variable,
        config: {
            type: "folder-picker" as const,
            label,
            value: "",
            placeholder: "留空使用 " + fallback,
            tooltip: variable + " · 仅在本机生效，优先于同名环境变量。" + (note ?? ""),
        },
    };
}

const claude = directory("CLAUDE_CONFIG_DIR", "~/.claude");
const xdgNote = "请选择 opencode 文件夹的上级目录。";
const directories: Record<string, ReturnType<typeof directory>[]> = {
    codex_app_server: [directory("CODEX_HOME", "~/.codex")],
    claude_sdk: [claude],
    "claude-code-acp": [claude],
    pi: [directory("PI_CODING_AGENT_DIR", "~/.pi/agent")],
    kiro: [directory("KIRO_HOME", "~/.kiro")],
    antigravity: [directory("GEMINI_HOME", "agy 默认目录")],
    kimi: [directory("KIMI_CODE_HOME", "~/.kimi-code")],
    "dsh-acp-server": [directory("DSH_HOME", "~/.dsh")],
    opencode: [
        directory("XDG_CONFIG_HOME", "~/.config", "配置根目录", xdgNote),
        directory("XDG_DATA_HOME", "~/.local/share", "数据根目录", xdgNote + "凭据与会话保存在这里。"),
        directory("XDG_CACHE_HOME", "~/.cache", "缓存根目录", xdgNote),
        directory("XDG_STATE_HOME", "~/.local/state", "状态根目录", xdgNote),
    ],
};

export function agentDirectories(type: string, cli?: string) {
    const driver = type === "acp" ? cli ?? "" : type;
    return Object.hasOwn(directories, driver) ? directories[driver] : [];
}

export function openCodeDirectories(values: Record<string, string>) {
    return Object.fromEntries(directories.opencode.map(({ key }) => [key, values[key]?.trim() ?? ""]));
}

export function saveOpenCodeDirectories(llmProviderId: number, values: Record<string, string>) {
    return invoke<void>("save_opencode_directories", { llmProviderId, directories: openCodeDirectories(values) });
}
