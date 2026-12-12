import React from "react";
import ButlerConfigCenter from "@/components/config/butler/ButlerConfigCenter";

interface ButlerPageConfigProps {
    onPageReady?: () => void;
    subNav?: string;
    onSubNavConsumed?: () => void;
    navigateTo?: (menuKey: string, subNav?: string) => void;
}

export const ButlerPageConfig: React.FC<ButlerPageConfigProps> = ({
    onPageReady,
    subNav,
    onSubNavConsumed,
    navigateTo,
}) => {
    return (
        <ButlerConfigCenter
            onPageReady={onPageReady}
            enableLeaveGuard
            subNav={subNav}
            onSubNavConsumed={onSubNavConsumed}
            navigateTo={navigateTo}
        />
    );
};

export default ButlerPageConfig;
