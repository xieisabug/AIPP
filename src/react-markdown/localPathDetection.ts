import { parseLocalFileLink } from "./localFileLink";

export interface DetectedLocalPath {
    /** 原始展示文本（含可选的行号后缀）。 */
    raw: string;
    /** 归一化后的本地路径（用于后端存在性检查与打开预览）。 */
    path: string;
    /** 是否为相对路径（依赖会话工作区目录解析）。 */
    isRelative: boolean;
}

export interface MatchedBareLocalPath extends DetectedLocalPath {
    start: number;
    end: number;
}

const MAX_PATH_LENGTH = 512;
const CONTROL_CHAR_REGEX = /[\u0000-\u001f\u007f]/;
const INVALID_PATH_CHAR_REGEX = /[<>"|?*]/;
const NON_FILE_SCHEME_REGEX = /^[a-z][a-z\d+.-]*:/i;
const WINDOWS_DRIVE_REGEX = /^[A-Za-z]:[\\/]/;
const HOME_TILDE_REGEX = /^~[\\/]/;
const EXPLICIT_RELATIVE_REGEX = /^\.\.?[\\/]/;
const POSIX_KNOWN_ROOT_REGEX =
    /^\/(?:Users|home|Volumes|tmp|var|opt|etc|mnt|root|workspace|Applications|Library|private)(?:\/|$)/;
const VERSION_LIKE_REGEX = /^v?\d+(?:\.\d+)+$/i;
const RELATIVE_DISALLOWED_CHAR_REGEX = /[;|&$={}()<>?*`"'\s]/;

// 裸文本里的路径匹配：Windows 盘符、~/、常见 POSIX 根目录、显式 ./ 或 ../
const BARE_PATH_CHAR = `[^\\s<>"{}|^\`\\u0000-\\u001f，。、；：！？（）【】《》「」『』“”‘’]`;
const BARE_LOCAL_PATH_REGEX = new RegExp(
    `(?:` +
        `[A-Za-z]:[\\\\/]${BARE_PATH_CHAR}*` +
        `|~[\\\\/]${BARE_PATH_CHAR}+` +
        `|\\/(?:Users|home|Volumes|tmp|var|opt|etc|mnt|root|workspace|Applications|Library|private)\\/${BARE_PATH_CHAR}+` +
        `|\\.\\.?[\\\\/]${BARE_PATH_CHAR}+` +
    `)`,
    "g",
);

const TRAILING_PUNCTUATION = new Set([",", ".", ";", ":", "!", "?"]);

function stripLocationSuffix(raw: string): string {
    return raw
        .replace(/#L\d+(?:-L?\d+)?$/i, "")
        .replace(/(\.[a-z\d]+):\d+(?::\d+|-\d+)?$/i, "$1");
}

function hasExtraColon(normalized: string): boolean {
    const startIdx = WINDOWS_DRIVE_REGEX.test(normalized) ? 2 : 0;
    return normalized.indexOf(":", startIdx) !== -1;
}

function normalizeCandidatePath(raw: string): string | null {
    const trimmed = raw.trim();
    if (!trimmed || trimmed.length > MAX_PATH_LENGTH || CONTROL_CHAR_REGEX.test(trimmed)) {
        return null;
    }

    if (/^file:/i.test(trimmed)) {
        const parsed = parseLocalFileLink(stripLocationSuffix(trimmed));
        return parsed ? parsed.path : null;
    }

    const withoutLocation = stripLocationSuffix(trimmed);
    if (!withoutLocation || INVALID_PATH_CHAR_REGEX.test(withoutLocation)) {
        return null;
    }

    if (NON_FILE_SCHEME_REGEX.test(withoutLocation) && !WINDOWS_DRIVE_REGEX.test(withoutLocation)) {
        return null;
    }

    const slashNormalized = withoutLocation.replace(/\\/g, "/");
    if (slashNormalized.startsWith("//") || hasExtraColon(slashNormalized)) {
        return null;
    }

    return slashNormalized;
}

/**
 * 识别行内代码（`...`）里的整段本地文件或文件夹路径。
 * 命中后仍需后端 `inspect_chat_file_paths` 校验真实存在才会渲染为链接。
 */
export function extractLocalPathFromInlineCode(raw: string): DetectedLocalPath | null {
    const trimmed = raw.trim();
    if (!trimmed || trimmed.length > MAX_PATH_LENGTH || /[\r\n\t]/.test(trimmed)) {
        return null;
    }

    // 1. file:// URL
    if (/^file:/i.test(trimmed)) {
        const normalized = normalizeCandidatePath(trimmed);
        if (!normalized) return null;
        return { raw: trimmed, path: normalized, isRelative: false };
    }

    // 2. Windows 绝对路径：E:\workspace\...\file.md 或 E:\workspace\dir\
    if (WINDOWS_DRIVE_REGEX.test(trimmed)) {
        const normalized = normalizeCandidatePath(trimmed);
        if (!normalized || normalized.length <= 3) return null;
        return { raw: trimmed, path: normalized, isRelative: false };
    }

    // 3. Home 目录路径：~/Documents/report.md
    if (HOME_TILDE_REGEX.test(trimmed)) {
        const normalized = normalizeCandidatePath(trimmed);
        if (!normalized || normalized.length <= 2) return null;
        return { raw: trimmed, path: normalized, isRelative: false };
    }

    // 4. POSIX 绝对路径：至少两级（如 /Users/alice/a.md）或常见根目录（如 /tmp/）
    if (trimmed.startsWith("/") && !trimmed.startsWith("//")) {
        const normalized = normalizeCandidatePath(trimmed);
        if (!normalized) return null;
        const segments = normalized.split("/").filter(Boolean);
        if (segments.length < 2 && !POSIX_KNOWN_ROOT_REGEX.test(normalized)) {
            return null;
        }
        return { raw: trimmed, path: normalized, isRelative: false };
    }

    // 5. 显式相对路径：./... 或 ../...（允许路径中带空格）
    if (EXPLICIT_RELATIVE_REGEX.test(trimmed)) {
        const normalized = normalizeCandidatePath(trimmed);
        if (!normalized || normalized === "./" || normalized === "../") return null;
        return { raw: trimmed, path: normalized, isRelative: true };
    }

    // 6. 工作区相对路径：src/App.tsx、docs/guide.md、README.md 等
    if (RELATIVE_DISALLOWED_CHAR_REGEX.test(trimmed) || VERSION_LIKE_REGEX.test(trimmed)) {
        return null;
    }

    const normalized = normalizeCandidatePath(trimmed);
    if (!normalized) return null;

    if (normalized.includes("/")) {
        // 避免匹配纯符号或空段，如 "a/" 以外的 "/" 或 "1/2" 这类简单分数
        const segments = normalized.split("/").filter(Boolean);
        if (segments.length === 0) return null;
        if (segments.every((seg) => /^\d+$/.test(seg))) return null;
        return { raw: trimmed, path: normalized, isRelative: true };
    }

    // 单文件名（无斜杠）：仅当能识别为明确文件类型（非泛化的 reveal）时作为候选
    const parsed = parseLocalFileLink(normalized);
    if (!parsed || parsed.kind === "reveal" || parsed.kind === "directory") {
        return null;
    }
    return { raw: trimmed, path: normalized, isRelative: true };
}

function isValidLeadingBoundary(input: string, index: number): boolean {
    if (index <= 0) return true;
    const prev = input[index - 1];
    // 不在 URL、单词、路径内部截断匹配
    return !/[A-Za-z0-9_:/\\~.]/.test(prev);
}

function trimTrailingPunctuation(raw: string): string {
    let result = raw;
    while (result.length > 0) {
        const last = result[result.length - 1];
        if (TRAILING_PUNCTUATION.has(last)) {
            result = result.slice(0, -1);
            continue;
        }
        if (last === ")") {
            const opens = (result.match(/\(/g) || []).length;
            const closes = (result.match(/\)/g) || []).length;
            if (closes > opens) {
                result = result.slice(0, -1);
                continue;
            }
        }
        if (last === "]") {
            const opens = (result.match(/\[/g) || []).length;
            const closes = (result.match(/\]/g) || []).length;
            if (closes > opens) {
                result = result.slice(0, -1);
                continue;
            }
        }
        break;
    }
    return result;
}

/**
 * 在普通正文里查找裸本地路径（不带反引号、不在链接或代码块内）。
 */
export function findBareLocalPaths(input: string): MatchedBareLocalPath[] {
    if (!input || (!input.includes("/") && !input.includes("\\"))) {
        return [];
    }

    const matches: MatchedBareLocalPath[] = [];
    BARE_LOCAL_PATH_REGEX.lastIndex = 0;

    let match: RegExpExecArray | null;
    while ((match = BARE_LOCAL_PATH_REGEX.exec(input)) !== null) {
        const start = match.index;
        if (!isValidLeadingBoundary(input, start)) {
            continue;
        }

        const raw = trimTrailingPunctuation(match[0]);
        if (!raw) continue;

        const isRelative = EXPLICIT_RELATIVE_REGEX.test(raw);
        const normalized = normalizeCandidatePath(raw);
        if (!normalized) continue;

        // 单独盘符根目录如 C:\ 或 ./ 不自动变链，减少噪音
        if (
            (WINDOWS_DRIVE_REGEX.test(normalized) && normalized.length <= 3) ||
            normalized === "./" ||
            normalized === "../"
        ) {
            continue;
        }

        matches.push({
            raw,
            path: normalized,
            isRelative,
            start,
            end: start + raw.length,
        });
    }

    return matches;
}
