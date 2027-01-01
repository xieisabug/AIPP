import type { ReactNode } from "react";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "./select";
import { cn } from "@/utils/utils";

interface OptionSelectProps {
    id?: string;
    "aria-label"?: string;
    className?: string;
    contentClassName?: string;
    value: string | number;
    options: readonly { value: string | number; label: ReactNode }[];
    disabled?: boolean;
    onValueChange: (value: string) => void;
}

/** Radix 将空字符串保留给清空动作。所有选项统一加前缀，允许用户选回空值。 */
export function OptionSelect({ value, options, disabled, onValueChange, className, contentClassName, ...trigger }: OptionSelectProps) {
    const prefix = "v:";
    return (
        <Select value={prefix + value} disabled={disabled} onValueChange={next => onValueChange(next.slice(prefix.length))}>
            <SelectTrigger {...trigger} className={cn("w-full min-w-0 pointer-coarse:min-h-11", className)}>
                <SelectValue />
            </SelectTrigger>
            <SelectContent className={contentClassName}>
                {options.map(option => (
                    <SelectItem key={option.value} value={prefix + option.value}>{option.label}</SelectItem>
                ))}
            </SelectContent>
        </Select>
    );
}
