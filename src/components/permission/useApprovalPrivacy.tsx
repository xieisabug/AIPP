import { useAntiLeakage } from "@/contexts/AntiLeakageContext";

// 部分工具卡片也用于独立预览，那里不一定有聊天的防泄露设置。
export function useApprovalPrivacy() {
    const privacy = useAntiLeakage(true);
    if (!privacy?.enabled || privacy.isRevealed) return null;
    return <button type="button" className="py-2 text-xs text-primary hover:underline"
        onClick={privacy.toggleReveal}>临时显示详情并处理</button>;
}
