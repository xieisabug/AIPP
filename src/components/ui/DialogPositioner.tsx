import type { ReactElement, Ref } from "react";
import { Slot } from "@radix-ui/react-slot";
import { cn } from "@/utils/utils";

// WebKit 会把上下贴边、height: fit-content 的 fixed 网格拉高到整个视口。
// 只定位外层，弹窗在 Flex 布局中通过自动外边距居中，保留内容自身的网格和高度。
export function DialogPositioner({ children, className, ref }: {
    children: ReactElement;
    className?: string;
    ref?: Ref<HTMLElement>;
}) {
    return (
        <div
            data-slot="dialog-positioner"
            className={cn("pointer-events-none fixed inset-0 z-50 flex items-start", className)}
        >
            {/* Portal 通过这个 ref 监听内容的退出动画，不能指向静止的定位层。 */}
            <Slot ref={ref}>{children}</Slot>
        </div>
    );
}
