import { Button } from "@/components/ui/button";
import { DatePicker } from "@/components/ui/date-picker";
import { TimePicker } from "@/components/ui/time-picker";

// 弹层挂载在授权弹窗外，需要高于定位层并接管滚动，否则外层 Dialog 会拦截滚轮。
const pickerProps = {
    modal: true,
    className: "h-8 px-2 text-sm",
    contentClassName: "z-[201] max-h-[var(--radix-popover-content-available-height)] overflow-y-auto",
};

/** 按本机时间保存到分钟。空值沿用各入口原有的授权期限。 */
export function GrantExpiryPicker({ value, onChange }: { value: string; onChange: (value: string) => void }) {
    const [date, time = ""] = value.split("T");
    return (
        <div className="flex flex-wrap items-center gap-2">
            <DatePicker
                {...pickerProps}
                aria-label="到期日期"
                value={date}
                disabledDates={{ before: new Date() }}
                onChange={day => onChange(`${day}T${time || "23:59"}`)}
            />
            <TimePicker
                {...pickerProps}
                aria-label="到期时刻"
                placeholder="选择时间"
                disabled={!date}
                value={time}
                onChange={next => onChange(`${date}T${next}`)}
            />
            {value && (
                <Button type="button" size="sm" variant="ghost" onClick={() => onChange("")}>
                    清除
                </Button>
            )}
        </div>
    );
}
