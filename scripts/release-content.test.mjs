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
