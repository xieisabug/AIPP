import ButlerAvatar from "./ButlerAvatar";
import type { ButlerGroupMember } from "@/data/ButlerGroup";

/** 群头像：最多拼四位成员的头像，优先展示正在回复或有未读发言的成员。 */
export default function ButlerGroupAvatar({ members, size = 36, unreadMember, typingMembers }: { members: ButlerGroupMember[]; size?: number; unreadMember?: number | null; typingMembers?: number[] }) {
    const shown = members.slice(0, 4);
    const typingSet = new Set(typingMembers ?? []);
    const activeMember = members.find(member => typingSet.has(member.id));
    if (activeMember && !shown.includes(activeMember) && shown.length > 0) shown[shown.length - 1] = activeMember;
    const speaker = members.find(member => member.id === unreadMember);
    if (speaker && !shown.includes(speaker) && shown.length > 0) {
        const slot = shown.length > 1 && shown[shown.length - 1] === activeMember ? shown.length - 2 : shown.length - 1;
        shown[slot] = speaker;
    }
    const cell = Math.floor((size - 6) / 2);
    return <span aria-hidden="true" data-aipp-slot="butler-group-avatar"
        className="grid shrink-0 grid-cols-2 place-content-center place-items-center gap-0.5 rounded-xl bg-muted p-[2px]"
        style={{ width: size, height: size }}>
        {shown.map(member => {
            const typing = typingSet.has(member.id);
            const alerting = !typing && member === speaker;
            return <span key={member.id} className={typing ? "inline-flex items-center justify-center rounded-[4px] ring-1 ring-primary/70" : "inline-flex items-center justify-center"}>
                <ButlerAvatar id={member.assistant_id} chief={member.is_chief} size={cell} compact figure animated={typing || alerting} state={typing ? "streaming" : alerting ? "alerting" : "idle"} />
            </span>;
        })}
    </span>;
}
