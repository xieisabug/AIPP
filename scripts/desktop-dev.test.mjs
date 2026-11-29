import assert from "node:assert/strict";
import { once } from "node:events";
import { mkdtempSync, mkdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { isWindowsDesktopDev, prepareDesktopDev, useDesktopDev } from "./desktop-dev.mjs";

test("only Windows desktop dev uses the rlib manifest", () => {
    assert.ok(isWindowsDesktopDev("win32", ["dev"]));
    assert.ok(isWindowsDesktopDev("win32", ["-vv", "dev", "--", "--bin", "Aipp", "--", "--release"]));
    for (const args of [["android", "dev"], ["build"], ["dev", "--release"], ["dev", "--help"],
        ["dev", "-t", "custom"], ["dev", "--runner=cargo"], ["dev", "--", "--profile", "release"],
        ["dev", "--", "--manifest-path=Cargo.toml"]]) {
        assert.equal(isWindowsDesktopDev("win32", args), false);
    }
    assert.equal(isWindowsDesktopDev("linux", ["dev"]), false);
});

test("Rust edits are live and Cargo receives the desktop manifest before application arguments", async t => {
    const repo = mkdtempSync(join(tmpdir(), "aipp-dev-test-"));
    t.after(() => rmSync(repo, { recursive: true, force: true }));
    const source = join(repo, "src-tauri");
    mkdirSync(join(source, "src"), { recursive: true });
    const manifest = '[lib]\nname = "aipp_lib"\ncrate-type = ["staticlib", "cdylib", "rlib"]\n';
    writeFileSync(join(source, "Cargo.toml"), manifest);
    writeFileSync(join(source, "Cargo.lock"), "first");
    const { dest } = prepareDesktopDev(repo);
    const derived = join(dest, "Cargo.toml");
    assert.equal(readFileSync(derived, "utf8"), manifest.replace('"staticlib", "cdylib", ', ""));
    assert.equal(readFileSync(join(source, "Cargo.toml"), "utf8"), manifest);
    const mtime = statSync(derived).mtimeMs;
    prepareDesktopDev(repo);
    assert.equal(statSync(derived).mtimeMs, mtime);
    writeFileSync(join(source, "src", "lib.rs"), "pub fn edited() {}");
    assert.equal(readFileSync(join(dest, "src", "lib.rs"), "utf8"), "pub fn edited() {}");
    const args = ["dev", "--", "--bin", "Aipp", "--", "--flag"];
    const watcher = useDesktopDev(repo, args);
    t.after(() => watcher.close());
    assert.deepEqual(args, ["dev", "--", "--manifest-path", derived, "--bin", "Aipp", "--", "--flag"]);
    watcher.ref();
    writeFileSync(join(dest, "Cargo.lock"), "resolved by Cargo");
    assert.equal(readFileSync(join(source, "Cargo.lock"), "utf8"), "resolved by Cargo");
    const changed = once(watcher, "change");
    writeFileSync(join(repo, "replacement.lock"), "updated");
    renameSync(join(repo, "replacement.lock"), join(source, "Cargo.lock"));
    await changed;
    assert.equal(readFileSync(join(dest, "Cargo.lock"), "utf8"), "updated");
});
