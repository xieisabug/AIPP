import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { readRelease } from "./release-content.mjs";

function snapshot(t, data) {
    const dir = mkdtempSync(join(tmpdir(), "aipp-release-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const file = join(dir, "release.json");
    writeFileSync(file, JSON.stringify(data));
    return file;
}

const routine = { version: "1.9.2", notes: "- 修复重复提醒。" };

test("local builds need no snapshot, legacy releases may have only notes", t => {
    assert.equal(readRelease(undefined), null);
    assert.deepEqual(readRelease(snapshot(t, routine), "1.9.2"), routine);
});

test("the snapshot preserves dated history and accepts the previous undated format", t => {
    const cover = Buffer.from("RIFF\x0c\0\0\0WEBPVP8 1234").toString("base64");
    const highlights = { version: "2.1.0", body: "# 工具授权", cover };
    const old = { version: "2.1.3", notes: "- 修复提醒。", highlights };
    const read = data => readRelease(snapshot(t, data), old.version);
    assert.deepEqual(read(old), old);
    const current = { version: old.version, notes: old.notes, date: "2026-12-21" };
    const previous = { version: "2.1.1", notes: "- 支持提醒。", date: "2026-12-20" };
    const release = { ...old, highlights: { ...highlights, date: "2026-12-18" }, patches: [current, previous] };
    assert.deepEqual(read(release), release);
    assert.throws(() => read({ ...release, highlights: { ...highlights, date: "2026-02-30" } }), /首发日期/);
    for (const patches of [[], [previous], [current, current], [current, { ...previous, date: "无" }],
        [current, { ...previous, version: "2.0.1" }], [current, { ...previous, version: "2.1.4" }],
        [current, { ...previous, version: "2.1.0" }], [{ ...current, notes: "另一份说明" }]]) {
        assert.throws(() => read({ ...release, patches }), /更新记录/);
    }
});

test("the wrong version or an incomplete highlight cannot be bundled", t => {
    assert.throws(() => readRelease(snapshot(t, routine), "1.9.3"), /版本不匹配/);
    const patch = { ...routine, version: "2.1.3" };
    assert.throws(() => readRelease(snapshot(t, patch), patch.version), /系列更新亮点/);
    const highlights = { version: "2.0.0", body: "# 工具授权" };
    assert.throws(() => readRelease(snapshot(t, { ...patch, highlights }), patch.version), /系列更新亮点/);
    highlights.version = "2.1.0";
    assert.throws(() => readRelease(snapshot(t, { ...patch, highlights }), patch.version), /不完整/);
    highlights.cover = Buffer.from("not a webp").toString("base64");
    assert.throws(() => readRelease(snapshot(t, { ...patch, highlights }), patch.version), /WebP/);
});
