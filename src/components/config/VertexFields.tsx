import { useRef, useState, type RefObject } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Input } from "@/components/ui/input";
import { Button } from "@/components/ui/button";
import type { VaultCreateInput, VaultItem } from "@/data/Vault";
import type { useVaultItems } from "@/hooks/useVaultItems";
import VaultRefField from "./vault/VaultRefField";
import VaultPickerDialog from "./vault/VaultPickerDialog";
import { suggestKey } from "./vault/vaultHelpers";
import { formatVaultRef, parseVaultValue } from "./vault/vaultRefs";

const express = "https://aiplatform.googleapis.com/v1/publishers/google/";
const methods = { oauth: "OAuth", api_key: "API Key", service_account: "服务账号 JSON" };
export const vertexCatalogHint = "候选来自公开目录，未验证当前连接的访问权限。";

export interface VertexConnection {
    auth: keyof typeof methods;
    endpoint: string;
    api_key: string;
}

export const emptyVertex: VertexConnection = { auth: "oauth", endpoint: "", api_key: "" };

type Drafts = Partial<Record<VertexConnection["auth"], VertexConnection>>;
export function useVertexDrafts() {
    return useRef<Drafts>({});
}

function credentialError({ auth, api_key }: VertexConnection) {
    if (auth === "service_account") {
        const ref = parseVaultValue(api_key);
        return ref && formatVaultRef(ref) === api_key ? null : "请导入服务账号 JSON 或选择保险箱条目";
    }
    if (!api_key.trim()) return auth === "oauth" ? "请填写 OAuth 访问令牌" : "请填写 Vertex AI API Key";
    if (/[^!-~]/.test(api_key) || api_key.startsWith("{")) return "请移除 Bearer 前缀和空白，服务账号 JSON 请单独导入";
    return null;
}

export function vertexConnectionError(value: VertexConnection) {
    if (!Object.hasOwn(methods, value.auth)) return "请重新选择 Vertex AI 认证方式";
    if (value.auth === "api_key") {
        if (value.endpoint !== express) return "请重新选择 API Key 认证方式";
    } else {
        const error = vertexEndpointError(value.endpoint);
        if (error) return error;
    }
    return credentialError(value);
}

function VertexTokenHint({ inVault }: { inVault: boolean }) {
    if (inVault) return <span>令牌仅发送到已确认的网站。过期后，请在凭据保险箱中更新对应条目。</span>;
    return <span>登录 Google Cloud 后运行 <code>gcloud auth print-access-token</code>，只粘贴令牌。过期后需手动更新。</span>;
}

// Keep a single endpoint for autosave, sharing, sync and vault destination checks.
function vertexEndpoint(project: string, location: string) {
    const prefix = /^[a-z0-9-]+$/.test(location) && location !== "global" ? location + "-" : "";
    return "https://" + prefix + "aiplatform.googleapis.com/v1/projects/" + encodeURIComponent(project) + "/locations/" + encodeURIComponent(location) + "/";
}

function fields(value: string) {
    const parts = /^https:\/\/(?:[a-z0-9-]+-)?aiplatform\.googleapis\.com\/v1\/projects\/([^/]*)\/locations\/([^/]*)\/?$/.exec(value);
    if (parts) {
        try {
            return { project: decodeURIComponent(parts[1]), location: decodeURIComponent(parts[2]) };
        } catch {
            // Malformed imported endpoint. Show the mismatch and let the user replace it.
        }
    }
    return { project: "", location: "global" };
}

function vertexEndpointError(value: string) {
    const { project, location } = fields(value);
    if (value && vertexEndpoint(project, location) !== value.replace(/\/?$/, "/")) {
        return "Vertex AI 地址与区域不匹配，请重新填写项目 ID 和区域。";
    }
    if (!project) return "请填写 Google Cloud 项目 ID";
    if (!/^[a-z0-9][a-z0-9-]*$/.test(project)) return "项目 ID 应以小写字母或数字开头，只能包含小写字母、数字和连字符。";
    if (!/^[a-z0-9][a-z0-9-]*$/.test(location)) return "请填写区域，例如 global 或 us-central1";
    return null;
}

function ProjectFields({ value, onChange, showErrors }: {
    value: string;
    onChange: (value: string) => void;
    showErrors: boolean;
}) {
    const { project, location } = fields(value);
    const error = showErrors && vertexEndpointError(value);
    const projectError = error && !/^[a-z0-9][a-z0-9-]*$/.test(project);
    return <div className="grid min-w-0 grid-cols-1 gap-3 sm:grid-cols-[minmax(0,3fr)_minmax(0,2fr)]">
        <div className="space-y-1.5">
            <label htmlFor="vertex-project" className="text-sm font-medium">Google Cloud 项目 ID</label>
            <Input id="vertex-project" autoComplete="off" autoCapitalize="none" spellCheck={false} value={project} placeholder="my-project"
                aria-invalid={!!projectError} onChange={event => onChange(vertexEndpoint(event.target.value.trim(), location))} />
            {projectError && <p role="alert" className="text-xs text-destructive">{error}</p>}
        </div>
        <div className="space-y-1.5">
            <label htmlFor="vertex-location" className="text-sm font-medium">区域</label>
            <Input id="vertex-location" autoComplete="off" autoCapitalize="none" spellCheck={false} value={location} placeholder="global 或 us-central1"
                aria-invalid={!!error && !projectError} onChange={event => onChange(vertexEndpoint(project, event.target.value.trim()))} />
            {error && !projectError && <p role="alert" className="text-xs text-destructive">{error}</p>}
        </div>
    </div>;
}

export function VertexFields({ value, onChange, showErrors, vault, name, drafts, disabled }: {
    value: VertexConnection;
    onChange: (value: VertexConnection) => void;
    showErrors: boolean;
    vault: ReturnType<typeof useVaultItems>;
    name: string;
    drafts: RefObject<Drafts>;
    disabled?: boolean;
}) {
    const [importing, setImporting] = useState(false);
    const [picking, setPicking] = useState(false);
    const [importError, setImportError] = useState("");
    const { auth, endpoint, api_key } = value;
    const service = auth === "service_account";
    const label = auth === "oauth" ? "OAuth 访问令牌" : methods[auth];
    const suggestedName = (name.trim() || "Vertex AI") + " · " + label;
    const target = auth === "api_key" ? new URL(express).origin
        : vertexEndpointError(endpoint) ? null : new URL(endpoint).origin;
    const error = importError || (showErrors && (auth === "oauth" || service ? credentialError(value) : vertexConnectionError(value)));

    function changeAuth(next: VertexConnection["auth"]) {
        if (auth === next && next === "api_key" && endpoint !== express) {
            onChange({ ...value, endpoint: express });
            return;
        }
        if (auth === next) return;
        setImportError("");
        setPicking(false);
        drafts.current[auth] = value;
        onChange(drafts.current[next] ?? { auth: next, endpoint: next === "api_key" ? express : auth === "api_key" ? "" : endpoint, api_key: "" });
    }

    async function importAccount(file: File) {
        setImporting(true);
        setImportError("");
        try {
            if (file.size > 65536) throw new Error();
            const data = JSON.parse(await file.text());
            if (data?.type !== "service_account" || typeof data.client_email !== "string"
                || !data.client_email.endsWith(".gserviceaccount.com") || typeof data.private_key !== "string"
                || !data.private_key.trim().startsWith("-----BEGIN PRIVATE KEY-----")
                || !data.private_key.trim().endsWith("-----END PRIVATE KEY-----")
                || (data.token_uri != null && data.token_uri !== "https://oauth2.googleapis.com/token")) {
                throw new Error();
            }
            const input: VaultCreateInput = {
                name: suggestedName,
                key: suggestKey("vertex_service_account", vault.items.map(item => item.key)),
                description: "", value: JSON.stringify(data, null, 2), allowedSites: [], syncEnabled: false,
            };
            const { project, location } = fields(endpoint);
            const projectId = typeof data.project_id === "string" && /^[a-z0-9-]+$/.test(data.project_id) ? data.project_id : "";
            try {
                const item = await invoke<VaultItem>("vault_create", { input });
                await vault.reload();
                onChange({ auth, endpoint: vertexEndpoint(project || projectId, location), api_key: formatVaultRef(item) });
            } catch {
                setImportError("无法保存到本机凭据保险箱，请检查保险箱状态后重新导入。");
            }
        } catch {
            setImportError("无法读取密钥。请选择 Google Cloud 下载的服务账号 JSON 文件（最多 64 KB）。");
        } finally {
            setImporting(false);
        }
    }

    return <fieldset disabled={disabled || importing} className="min-w-0 space-y-3">
        <legend className="mb-1.5 text-sm font-medium">认证方式</legend>
        <div className="flex flex-wrap gap-1 rounded-lg bg-muted p-1">
            {(Object.keys(methods) as VertexConnection["auth"][]).map(method =>
                method === "service_account" && !vault.available && !service ? null :
                    <Button key={method} type="button" size="sm" variant={auth === method ? "outline" : "ghost"}
                        className="h-8 grow px-2" aria-pressed={auth === method} onClick={() => changeAuth(method)}>
                        {methods[method]}
                    </Button>)}
        </div>
        {auth !== "api_key" && <ProjectFields value={endpoint} showErrors={showErrors}
            onChange={next => onChange({ ...value, endpoint: next })} />}
        <div className="space-y-1.5">
            {!service && <label className="text-sm font-medium" htmlFor="vertex-credential">{label}</label>}
            {service && !parseVaultValue(api_key) ? vault.available && <div className="flex flex-wrap gap-2">
                <input id="vertex-file" type="file" accept=".json,application/json" className="sr-only peer"
                    aria-label="服务账号密钥文件" onChange={event => {
                        const file = event.currentTarget.files?.[0];
                        event.currentTarget.value = "";
                        if (file) void importAccount(file);
                    }} />
                <Button asChild size="sm" variant="outline" className="cursor-pointer peer-focus-visible:ring-2">
                    <label htmlFor="vertex-file">{importing ? "正在导入…" : "导入 JSON 文件"}</label>
                </Button>
                {vault.items.length > 0 && <Button size="sm" type="button" variant="ghost" onClick={() => setPicking(true)}>从保险箱选择</Button>}
                <VaultPickerDialog open={picking} onClose={() => setPicking(false)} items={vault.items}
                    suggestedName={suggestedName} targetHint={target} onPick={({ref}) => {
                        setImportError("");
                        onChange({ ...value, api_key: formatVaultRef(ref) });
                    }} />
            </div> : <VaultRefField key={auth} vault={vault} id="vertex-credential" ariaLabel={label}
                value={api_key} onChange={key => {
                    const ref = parseVaultValue(key);
                    if (ref && !vault.items.some(item => item.id === ref.id)) void vault.reload();
                    onChange({ ...value, api_key: key });
                }}
                suggestedName={suggestedName} targetHint={target} />}
            <p className="text-xs text-muted-foreground">
                {service ? vault.available
                    ? "导入时加密保存到本机凭据保险箱。AIPP 自动刷新访问令牌。"
                    : "此设备无法使用凭据保险箱，请切换认证方式。"
                    : auth === "api_key" ? "使用 Vertex AI Express 的 API Key，仅支持 Gemini。"
                    : <VertexTokenHint inVault={!!parseVaultValue(api_key)} />}
            </p>
            {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
        </div>
    </fieldset>;
}
