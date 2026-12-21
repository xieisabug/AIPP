export interface ReleaseNotes {
    title: string;
    intro: string[];
    sections: { heading: string; paragraphs: string[]; items: string[] }[];
}

// 发布稿只使用一级标题、引言、小标题和列表。远端说明始终按文字展示，不执行 HTML 或加载资源。
export function parseReleaseNotes(body: string): ReleaseNotes {
    const notes: ReleaseNotes = { title: "", intro: [], sections: [] };
    const seen = new Set<string>();
    let section: ReleaseNotes["sections"][number] | undefined;
    for (const raw of body.split(/\r?\n/)) {
        const line = raw.trim();
        if (!line) continue;
        const heading = /^(#{1,6})\s+(.+)$/.exec(line);
        if (heading) {
            const label = heading[2].replace(/^[\p{Extended_Pictographic}\uFE0F\s]+/u, "");
            if (/^Release\s+v?\d/i.test(label)) continue;
            if (heading[1] === "#" && !notes.title) {
                notes.title = label;
            } else {
                section = { heading: label === "Bug 修复" ? "问题修复" : label, paragraphs: [], items: [] };
                notes.sections.push(section);
            }
            continue;
        }
        if (!/^[-*+]\s/.test(line)) {
            (section?.paragraphs ?? notes.intro).push(line);
            continue;
        }
        // 兼容旧发布流程自动生成的提交清单，同一条提交可能出现在多个分组。
        const item = line.replace(/^[-*+]\s+/, "")
            .replace(/\s+\([0-9a-f]{7,40}\)$/i, "")
            .replace(/^(?:feat|fix|chore|refactor|docs|perf|test|build|ci|style)(?:\([^)]+\))?!?[:：]\s*/i, "");
        if (!item || /^bump app version to /i.test(item) || seen.has(item)) continue;
        seen.add(item);
        if (!section) {
            section = { heading: "更新内容", paragraphs: [], items: [] };
            notes.sections.push(section);
        }
        section.items.push(item);
    }
    notes.sections = notes.sections.filter(group => group.items.length || group.paragraphs.length);
    return notes;
}

interface ReleaseContent {
    version: string;
    notes: string;
    highlights?: { version: string; date?: string; body: string; cover: string };
    patches?: { version: string; date: string; notes: string }[];
}

export function prepareRelease(content?: ReleaseContent | null) {
    if (!content) return null;
    const { version, notes, highlights } = content;
    return {
        version,
        notes: parseReleaseNotes(notes),
        patches: (content.patches ?? []).map(patch => ({
            version: patch.version,
            date: patch.date,
            notes: parseReleaseNotes(patch.notes),
        })),
        highlights: highlights && {
            label: highlights.version === version ? `v${version}` : `v${highlights.version.slice(0, -2)} 系列`,
            date: highlights.date,
            notes: parseReleaseNotes(highlights.body),
            cover: `data:image/webp;base64,${highlights.cover}`,
        },
    };
}

export const installedRelease = prepareRelease(import.meta.env.AIPP_RELEASE);
