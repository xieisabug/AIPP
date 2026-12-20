import { createPortal } from "react-dom";
import { Check, ChevronDown, Plus, X } from "lucide-react";
import { isMobileExecutableAssistantType } from "@/lib/mobileUnsupported";
import { Button } from "./ui/button";
import {
    DropdownMenu, DropdownMenuTrigger, DropdownMenuContent, DropdownMenuItem,
    DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuSeparator,
} from "./ui/dropdown-menu";
import { Sheet, SheetClose, SheetContent, SheetTitle, SheetTrigger } from "./ui/sheet";

interface PickerProps {
    assistants: { id: number; name: string; assistant_type?: number }[];
    selectedAssistant: number;
    onSelect: (id: number) => void;
    onCreate: () => void;
    mobile: boolean;
    mobileTarget?: HTMLElement | null;
}

export default function NewChatAssistantPicker({
    assistants, selectedAssistant, onSelect, onCreate, mobile, mobileTarget,
}: PickerProps) {
    const name = assistants.find(assistant => assistant.id === selectedAssistant)?.name ?? "选择一个助手";
    const trigger = (
        <Button
            type="button"
            variant="ghost"
            title={name}
            className={mobile
                ? "min-h-11 max-w-full px-2 text-base font-semibold has-[>svg]:px-2"
                : "h-9 min-w-0 max-w-full shrink gap-1.5 text-[15px] font-semibold has-[>svg]:px-2"}
            data-aipp-slot="chat-new-conversation-assistant-select"
        >
            <span className="truncate">{name}</span>
            <ChevronDown className="size-3.5 text-muted-foreground" />
        </Button>
    );
    if (mobile) {
        const picker = (
            <Sheet>
                <SheetTrigger asChild>{trigger}</SheetTrigger>
                <SheetContent side="bottom" hideCloseButton aria-describedby={undefined}
                    className="safe-bottom max-h-[80dvh] gap-1 rounded-t-2xl px-3 pt-2">
                    <div className="flex items-center justify-between pl-3">
                        <SheetTitle>选择助手</SheetTitle>
                        <SheetClose asChild>
                            <Button variant="ghost" size="icon" className="size-11" aria-label="关闭"><X /></Button>
                        </SheetClose>
                    </div>
                    <div className="min-h-0 overflow-y-auto">
                        {assistants.map(assistant => {
                            const available = isMobileExecutableAssistantType(assistant.assistant_type);
                            const selected = assistant.id === selectedAssistant;
                            return (
                                <SheetClose key={assistant.id} asChild>
                                    <Button
                                        variant="ghost"
                                        className="min-h-11 w-full justify-start px-3 font-normal aria-pressed:bg-muted"
                                        disabled={!available}
                                        aria-pressed={selected}
                                        onClick={() => onSelect(assistant.id)}
                                    >
                                        <span className="min-w-0 flex-1 truncate text-left">{assistant.name}</span>
                                        {!available && <span className="text-xs">此设备不可执行</span>}
                                        {selected && <Check />}
                                    </Button>
                                </SheetClose>
                            );
                        })}
                    </div>
                    <SheetClose asChild>
                        <Button variant="ghost" className="mb-2 min-h-11 justify-start" onClick={onCreate}>
                            <Plus /> 创建助手
                        </Button>
                    </SheetClose>
                </SheetContent>
            </Sheet>
        );
        return mobileTarget ? createPortal(picker, mobileTarget) : picker;
    }

    return (
        <DropdownMenu>
            <DropdownMenuTrigger asChild>{trigger}</DropdownMenuTrigger>
            <DropdownMenuContent align="start" className="flex w-64 max-w-[calc(100vw-1rem)] flex-col overflow-hidden">
                {assistants.length > 0 && <>
                    <DropdownMenuRadioGroup value={String(selectedAssistant)} onValueChange={value => onSelect(Number(value))}
                        className="min-h-0 overflow-y-auto">
                        {assistants.map(assistant => (
                            <DropdownMenuRadioItem key={assistant.id} value={String(assistant.id)} textValue={assistant.name}>
                                <span className="truncate" title={assistant.name}>{assistant.name}</span>
                            </DropdownMenuRadioItem>
                        ))}
                    </DropdownMenuRadioGroup>
                    <DropdownMenuSeparator className="shrink-0" />
                </>}
                <DropdownMenuItem onSelect={onCreate} className="shrink-0">
                    <Plus /> 创建助手
                </DropdownMenuItem>
            </DropdownMenuContent>
        </DropdownMenu>
    );
}
