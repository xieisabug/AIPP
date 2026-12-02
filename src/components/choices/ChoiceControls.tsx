import type { ReactNode } from "react";
import { Button } from "@/components/ui/button";
import { Toggle } from "@/components/ui/toggle";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useIsMobilePlatform } from "@/hooks/use-platform";
import { cn } from "@/utils/utils";

/** 触屏端保持 44px 点击区，桌面端对齐 PreviewFileCard 标题栏的紧凑尺寸。 */
function useControlSize() {
    return useIsMobilePlatform() ? "size-11 [&_svg]:size-4" : "size-6 [&_svg]:size-3.5";
}

function useSegmentItemSize() {
    return useIsMobilePlatform()
        ? "size-10 min-w-10 px-0 rounded-[5px] first:rounded-[5px] last:rounded-[5px] [&_svg]:size-4"
        : "size-5 min-w-5 px-0 rounded-[4px] first:rounded-[4px] last:rounded-[4px] [&_svg]:size-3.5";
}

/**
 * TooltipTrigger 以 asChild 合并属性时会把自身的 data-state 盖到 Toggle 上，
 * 所以开关的选中态改用 aria-checked / aria-pressed 着色。
 */
const TOGGLE_ACTIVE = "aria-pressed:bg-muted aria-pressed:text-foreground";
const SEGMENT_ACTIVE = "aria-checked:bg-background aria-checked:text-foreground aria-checked:shadow-2xs";

function Hint({ label, children }: { label: string; children: ReactNode }) {
    return (
        <Tooltip>
            <TooltipTrigger asChild>{children}</TooltipTrigger>
            <TooltipContent>{label}</TooltipContent>
        </Tooltip>
    );
}

/** 单个动作：仅图标，名称放在 aria-label 与悬浮提示里。 */
export function ChoiceIconButton({
    label,
    onClick,
    disabled,
    className,
    children,
}: {
    label: string;
    onClick: () => void;
    disabled?: boolean;
    className?: string;
    children: ReactNode;
}) {
    const size = useControlSize();
    return (
        <Hint label={label}>
            <Button
                type="button"
                variant="ghost"
                size="icon"
                className={cn(size, "text-muted-foreground hover:bg-muted/70 hover:text-foreground", className)}
                aria-label={label}
                disabled={disabled}
                onClick={onClick}
            >
                {children}
            </Button>
        </Hint>
    );
}

/** 独立的开/关状态，例如文本差异。 */
export function ChoiceToggle({
    label,
    pressed,
    onPressedChange,
    children,
}: {
    label: string;
    pressed: boolean;
    onPressedChange: (pressed: boolean) => void;
    children: ReactNode;
}) {
    const size = useControlSize();
    return (
        <Hint label={label}>
            <Toggle
                variant="default"
                size="sm"
                className={cn(
                    "aipp-icon-button min-w-0 rounded-md px-0 text-muted-foreground hover:bg-muted/70 hover:text-foreground",
                    size,
                    TOGGLE_ACTIVE,
                )}
                aria-label={label}
                pressed={pressed}
                onPressedChange={onPressedChange}
            >
                {children}
            </Toggle>
        </Hint>
    );
}

export type SegmentOption<T extends string> = { value: T; label: string; icon: ReactNode };

/** 互斥选项合成一组，例如视图布局、预览宽度。 */
export function ChoiceSegmented<T extends string>({
    label,
    value,
    options,
    onChange,
}: {
    label: string;
    value: T;
    options: SegmentOption<T>[];
    onChange: (value: T) => void;
}) {
    const itemSize = useSegmentItemSize();
    return (
        <ToggleGroup
            type="single"
            variant="default"
            size="sm"
            aria-label={label}
            value={value}
            onValueChange={(next) => next && onChange(next as T)}
            className="gap-0.5 rounded-md bg-muted/55 p-0.5"
        >
            {options.map((option) => (
                <Hint key={option.value} label={option.label}>
                    <ToggleGroupItem
                        value={option.value}
                        aria-label={option.label}
                        className={cn(
                            "aipp-icon-button flex-none text-muted-foreground hover:bg-transparent hover:text-foreground",
                            itemSize,
                            SEGMENT_ACTIVE,
                        )}
                    >
                        {option.icon}
                    </ToggleGroupItem>
                </Hint>
            ))}
        </ToggleGroup>
    );
}
