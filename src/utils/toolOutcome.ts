// 工具记录沿用 failed 状态。区分执行器写入的用户决定与可重试的执行错误。
export function toolDecisionLabel(error?: string | null) {
    if (error === "Stopped by user" || error === "用户已停止") return "已停止";
    if (error === "用户拒绝执行" || error?.startsWith("用户拒绝执行：")) return "已拒绝";
    return undefined;
}
