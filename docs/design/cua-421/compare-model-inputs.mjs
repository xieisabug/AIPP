// Offline comparison only. Neither reads user settings nor sends model IDs anywhere.
import { readFile, writeFile } from "node:fs/promises";

const [catalogPath, provider, modelCode] = process.argv.slice(2);
if (!catalogPath || Boolean(provider) !== Boolean(modelCode)) {
    throw new Error("用法：node compare-model-inputs.mjs catalog.json [提供商ID 模型ID]");
}
const { providers } = JSON.parse(await readFile(catalogPath, "utf8"));
// Refresh only the allowlisted fallback providers. The online directory covers other endpoints.
if (provider === "--bundle") {
    if (!/^\d{4}-\d{2}-\d{2}$/.test(modelCode)) throw new Error("请指定目录获取日期 YYYY-MM-DD");
    const path = new URL("../../../src-tauri/src/onboarding/model-inputs.json", import.meta.url);
    const snapshot = JSON.parse(await readFile(path, "utf8"));
    for (const [id, target] of Object.entries(snapshot.providers)) {
        if (!providers[id]?.models) throw new Error(`缺少提供商 ${id}`);
        const models = {};
        for (const code of Object.keys(providers[id].models).sort()) {
            const offer = providers[id].models[code];
            const inputs = offer.modalities?.input?.filter(kind => ["image", "audio", "video"].includes(kind));
            if (!inputs?.length) continue;
            models[code] = { inputs, endpoint: offer.provider?.api };
        }
        if (!Object.keys(models).length) throw new Error(`${id} 未提供输入能力`);
        target.models = models;
    }
    snapshot.retrieved = modelCode;
    await writeFile(path, JSON.stringify(snapshot, null, 2) + "\n");
    process.exit(0);
}
const bundled = JSON.parse(await readFile(
    new URL("../../../src-tauri/src/onboarding/recommendation-catalog.json", import.meta.url), "utf8",
)).providers;
const rows = [];
const imageByCode = new Map();
for (const [id, entry] of Object.entries(providers)) {
    for (const [code, model] of Object.entries(entry.models ?? {})) {
        const input = model.modalities?.input;
        const row = {
            provider: id, code, input: Array.isArray(input) ? input : null,
            exact: Object.hasOwn(bundled[id]?.models ?? {}, code),
        };
        rows.push(row);
        if (row.input) {
            if (!imageByCode.has(code)) imageByCode.set(code, new Set());
            imageByCode.get(code).add(row.input.includes("image"));
        }
    }
}
function count(items) {
    return {
        entries: items.length,
        image: items.filter(r => r.input?.includes("image")).length,
        audio: items.filter(r => r.input?.includes("audio")).length,
    };
}
const result = {
    providers: Object.keys(providers).length,
    upstream: count(rows),
    bundled: Object.values(bundled).reduce((sum, entry) => sum + Object.keys(entry.models).length, 0),
    exact: count(rows.filter(row => row.exact)),
    conflictingImageCodes: [...imageByCode.values()].filter(values => values.size > 1).length,
};
if (provider) {
    const sameCode = rows.filter(row => row.code === modelCode);
    result.sameCode = count(sameCode);
    // No inference from another provider even when all the names look alike.
    const match = sameCode.find(row => row.provider === provider);
    result.candidate = match?.input ? {
        provider, code: modelCode, inputs: match.input,
        suggestedFlags: {
            vision_support: match.input.includes("image"),
            audio_support: match.input.includes("audio"),
            video_support: match.input.includes("video"),
        },
    } : null;
}
console.log(JSON.stringify(result, null, 2));
