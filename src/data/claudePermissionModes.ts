export const claudePermissionModes = [
    { value: "default", label: "默认（default）" },
    { value: "acceptEdits", label: "接受编辑（acceptEdits）" },
    { value: "auto", label: "自动审核（auto）" },
    { value: "bypassPermissions", label: "跳过审核（bypassPermissions）" },
    { value: "dontAsk", label: "不问询（dontAsk）" },
];

/** 输入框审核方式胶囊用的短名与一句话说明（设置页仍用上面带原值的完整名称） */
export const claudePermissionModeDetails: Record<string, { short: string; description: string }> = {
    default: { short: "每次询问", description: "改文件、跑命令前都先问你" },
    acceptEdits: { short: "自动接受编辑", description: "改文件直接放行，跑命令仍会问" },
    auto: { short: "自动审核", description: "由模型判断风险，低风险自动放行" },
    bypassPermissions: { short: "跳过审核", description: "所有操作直接执行，不做任何确认" },
    dontAsk: { short: "不问询", description: "不弹确认，未预先允许的操作直接拒绝" },
};
