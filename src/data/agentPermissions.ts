/**
 * Agent 权限选项的统一词表：设置页、聊天标题栏面板、输入框权限胶囊都从这里取名称和说明。
 * 后端会话选项（claude_sdk.rs / codex_app_server.rs / native_agents/*.mjs）使用同一套文案，改动时一起改。
 *
 * 用词约定：需要你或 AIPP 点同意的叫「审批」，模型自动判断的叫「审核」；同名必须同义——
 * 每次询问 / 只读免审 / 按需询问 / 自动接受编辑 / 自动审核 / 不问询 / 跳过审核 / 规划。
 */

export interface PermissionChoice {
    value: string;
    label: string;
    description: string;
    /** 高风险档位：界面加粗并带小圆点 */
    risk?: boolean;
}

const choice = (value: string, label: string, description: string, risk = false): PermissionChoice =>
    risk ? { value, label, description, risk } : { value, label, description };

export const PLAN_CHOICE = choice("plan", "规划", "只读分析，先出方案，你确认后再执行");

export const CLAUDE_PERMISSION_MODES: PermissionChoice[] = [
    choice("default", "每次询问", "改文件、跑命令前都先问你"),
    choice("acceptEdits", "自动接受编辑", "改文件直接放行，跑命令仍会问"),
    choice("auto", "自动审核", "由模型判断风险，低风险自动放行"),
    choice("dontAsk", "不问询", "不弹确认，未预先允许的操作直接拒绝"),
    choice("bypassPermissions", "跳过审核", "所有操作直接执行，不做任何确认", true),
];

export const ANTIGRAVITY_MODES: PermissionChoice[] = [
    choice("default", "每次询问", "每个操作都先问你"),
    choice("auto_edit", "自动接受编辑", "改文件直接放行，其余仍会问"),
    choice("auto", "自动审核", "自动放行，高风险操作仍需确认"),
    choice("plan", "规划", "先分析并制定计划"),
    choice("yolo", "跳过审核", "所有操作直接执行，不做任何确认", true),
];

export const KIRO_AUTOPILOT: PermissionChoice[] = [
    choice("off", "每次询问", "每次权限请求都交给审批处理"),
    choice("on", "跳过审核", "开启 Kiro Autopilot，自动执行，不再请求审批", true),
];

export const PI_APPROVAL: PermissionChoice[] = [
    choice("all", "每次询问", "所有工具调用都先审批"),
    choice("read_only", "只读免审", "read、grep、find、ls 直接执行，其余先审批"),
    choice("none", "跳过审核", "全部直接执行，不审批", true),
];

/** Cursor SDK 没有人工审批回调：自动审核把有风险的调用拦下，而不是来问你 */
export const CURSOR_AUTO_REVIEW: PermissionChoice[] = [
    choice("on", "自动审核", "由 Cursor 判断风险，安全的直接执行，有风险的拦下（不会询问你）"),
    choice("off", "跳过审核", "所有工具调用直接执行", true),
];

/** 「沿用本机配置」的实际规则由桥接读取后写在会话选项的说明里 */
export const OPENCODE_PERMISSION: PermissionChoice[] = [
    choice("default", "沿用本机配置", "按本机 opencode.json 的权限规则；未配置时 OpenCode 默认几乎全部允许"),
    choice("ask", "每次询问", "需要权限的操作都先问你"),
    choice("allow", "跳过审核", "所有操作直接执行，不做任何确认", true),
    choice("deny", "全部拒绝", "需要权限的操作一律拒绝"),
];

export const CODEX_APPROVAL_POLICIES: PermissionChoice[] = [
    choice("untrusted", "只读免审", "只读等可信命令直接执行，其余先问你"),
    choice("on-request", "按需询问", "在沙箱内直接执行，需要越出沙箱时由模型决定是否问你"),
    choice("never", "不问询", "从不弹确认，超出沙箱的操作直接失败"),
];

export const CODEX_SANDBOX_MODES: PermissionChoice[] = [
    choice("read-only", "只读", "只能读取文件，不能修改"),
    choice("workspace-write", "工作区可写", "可以修改工作目录内的文件"),
    choice("danger-full-access", "完全访问", "不限制文件和网络访问", true),
];

export const CODEX_APPROVALS_REVIEWERS: PermissionChoice[] = [
    choice("user", "人工审批", "审批请求交给你处理"),
    choice("auto_review", "自动审核", "由 Codex 的审核子代理决定是否放行"),
];

/** 会话配置项 id → 词表。输入框权限胶囊只展示这些（加上 category = permission 的通用 ACP 选项）。 */
export const SESSION_PERMISSION_OPTIONS: Record<string, PermissionChoice[]> = {
    permission_mode: CLAUDE_PERMISSION_MODES,
    antigravity_mode: ANTIGRAVITY_MODES,
    autopilot: KIRO_AUTOPILOT,
    pi_approval: PI_APPROVAL,
    cursor_auto_review: CURSOR_AUTO_REVIEW,
    opencode_permission: OPENCODE_PERMISSION,
    approval_policy: CODEX_APPROVAL_POLICIES,
    sandbox: CODEX_SANDBOX_MODES,
};

export function findPermissionChoice(choices: readonly PermissionChoice[], value: string | null | undefined) {
    return choices.find(item => item.value === value);
}

export function permissionLabel(choices: readonly PermissionChoice[], value: string | null | undefined) {
    return findPermissionChoice(choices, value)?.label ?? value ?? "";
}

export function isRiskyPermission(optionId: string, value: string | null | undefined) {
    return Boolean(findPermissionChoice(SESSION_PERMISSION_OPTIONS[optionId] ?? [], value)?.risk);
}

/** 设置页下拉：名称 + 灰字说明 */
export function permissionSelectOptions(choices: readonly PermissionChoice[]) {
    return choices.map(({ value, label, description }) => ({ value, label, description }));
}
