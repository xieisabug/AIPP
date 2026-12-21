import { randomUUID } from "node:crypto";
import { appendFileSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const { version: appVersion } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));

function validDate(date) {
    if (typeof date !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(date)) return false;
    const day = new Date(date);
    return !Number.isNaN(day.getTime()) && day.toISOString().slice(0, 10) === date;
}

function readHistory(version, notes, patches) {
    const prefix = version.slice(0, version.lastIndexOf(".") + 1);
    const current = Number(version.slice(prefix.length));
    if (!Array.isArray(patches) || (current > 0 && (patches[0]?.version !== version || patches[0]?.notes !== notes))) {
        throw new Error(`AIPP ${version} 的更新记录与本版说明不一致`);
    }
    let previous = current + 1;
    return patches.map(entry => {
        const { version: tag, date, notes: body } = entry ?? {};
        const suffix = typeof tag === "string" && tag.startsWith(prefix) ? tag.slice(prefix.length) : "";
        if (!/^[1-9]\d*$/.test(suffix) || Number(suffix) >= previous ||
            !validDate(date) || typeof body !== "string" || !body.trim()) {
            throw new Error(`AIPP ${version} 的更新记录应包含同系列修订版的日期和说明，并按版本号降序排列`);
        }
        previous = Number(suffix);
        return { version: tag, date, notes: body };
    });
}

// CI 在创建 Release 之前校验一次，Vite 读取同一份快照时再确认版本。
export function readRelease(file, version = appVersion) {
    if (!file) return null;
    const { version: actual, notes, highlights, patches } = JSON.parse(readFileSync(file, "utf8"));
    if (actual !== version || typeof notes !== "string" || !notes.trim()) {
        throw new Error(`helper 缺少 AIPP ${version} 的更新说明，或版本不匹配`);
    }
    const first = version.replace(/\.\d+$/, ".0");
    if (first === "1.9.0" && highlights == null) return { version, notes };
    if (highlights?.version !== first) {
        throw new Error(`AIPP ${version} 需要 ${first} 的系列更新亮点`);
    }
    const { body, cover } = highlights;
    if (typeof body !== "string" || !body.trim().startsWith("# ") ||
        typeof cover !== "string" || !/^[A-Za-z0-9+/]+={0,2}$/.test(cover)) {
        throw new Error(`AIPP ${version} 的更新亮点或封面不完整`);
    }
    const bytes = Buffer.from(cover, "base64");
    if (bytes.length < 20 || bytes.toString("ascii", 0, 4) !== "RIFF" ||
        bytes.toString("ascii", 8, 12) !== "WEBP" || bytes.readUInt32LE(4) + 8 !== bytes.length) {
        throw new Error(`AIPP ${version} 的封面不是有效的 WebP 文件`);
    }
    const release = { version, notes, highlights: { version: first, body, cover } };
    // 早期离线快照没有日期和历史，仍可按原样预览。
    if (highlights.date === undefined && patches === undefined) return release;
    if (!validDate(highlights.date)) throw new Error(`AIPP ${first} 的首发日期无效`);
    release.highlights.date = highlights.date;
    release.patches = readHistory(version, notes, patches);
    return release;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
    const [file, tag] = process.argv.slice(2);
    if (!file || (tag && tag !== `v${appVersion}`)) throw new Error(`请提供与 AIPP ${appVersion} 匹配的版本文件和标签`);
    const release = readRelease(file);
    if (process.env.GITHUB_OUTPUT) {
        const end = randomUUID();
        appendFileSync(process.env.GITHUB_OUTPUT, `changelog<<${end}\n${release.notes}\n${end}\n`);
    }
    console.log(appVersion, release.highlights ? "含更新亮点" : "仅短说明");
}
