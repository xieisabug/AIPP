import { existsSync, linkSync, lstatSync, mkdirSync, readFileSync, readdirSync, realpathSync, renameSync, statSync, symlinkSync, unlinkSync, watch, writeFileSync } from "node:fs";
import { join } from "node:path";
import { randomUUID } from "node:crypto";

function isDefaultDesktopDev(args) {
    const [cli, cargo = []] = splitArguments(args);
    const command = cli.find(arg => !/^-v+$|^--verbose$/.test(arg));
    return command === "dev"
        && !cli.some(arg => /^(?:--release$|--help$|-h$|--(?:runner|target)(?:=|$)|-[rt])/.test(arg))
        && !cargo.some(arg => /^(?:--(?:profile|manifest-path|target)(?:=|$)|--release$|-r$)/.test(arg));
}

export function configureDesktopDev(repo, platform, args) {
    if (!isDefaultDesktopDev(args)) return;
    if (platform === "win32") return useDesktopDev(repo, args);
    if (platform !== "darwin") return;
    const runner = join(repo, "scripts", "macos-dev-runner.sh");
    addCargoArgs(args, "--config", `target.'cfg(target_os = "macos")'.runner = ${JSON.stringify(["/bin/sh", runner])}`);
}

function addCargoArgs(args, ...options) {
    let separator = args.indexOf("--");
    if (separator < 0) separator = args.push("--") - 1;
    args.splice(separator + 1, 0, ...options);
}

function splitArguments(args) {
    const first = args.indexOf("--");
    if (first < 0) return [args];
    const rest = args.slice(first + 1);
    const second = rest.indexOf("--");
    return [args.slice(0, first), second < 0 ? rest : rest.slice(0, second)];
}

const rootInput = /^(?:Cargo\.(?:toml|lock)|build\.rs|(?:tauri(?:\.[\w-]+)?\.conf\.json5?|Tauri\.toml)|Info\.plist|\.mbx\.toml|\.taurignore)$/;

function syncInput(source, dest, name) {
    const src = join(source, name);
    const out = join(dest, name);
    if (!existsSync(src)) {
        if (existsSync(out)) unlinkSync(out);
        return;
    }
    // Cargo updates its lockfile in place. Share the same file so resolving
    // dependencies in desktop dev also updates the lock used for releases.
    if (name === "Cargo.lock") {
        const original = statSync(src, { bigint: true });
        const linked = statSync(out, { bigint: true, throwIfNoEntry: false });
        if (linked?.ino === original.ino && linked.dev === original.dev) return;
        const tmp = out + "." + randomUUID() + ".tmp";
        linkSync(src, tmp);
        renameSync(tmp, out);
        return;
    }
    let data = readFileSync(src);
    if (name === "Cargo.toml") {
        const manifest = data.toString();
        const libTypes = /(^\[lib\][^\[]*?^crate-type\s*=\s*)\[[^\]]*\]/m;
        if (!libTypes.test(manifest)) throw new Error("Missing [lib] crate-type in " + src);
        data = Buffer.from(manifest.replace(libTypes, '$1["rlib"]'));
    }
    if (existsSync(out) && readFileSync(out).equals(data)) return;
    const tmp = out + "." + randomUUID() + ".tmp";
    writeFileSync(tmp, data);
    renameSync(tmp, out);
}

// Keep the package beside src-tauri so paths such as ../dist and ../plugin
// resolve exactly as they do for the original package. Directory junctions
// expose live sources on Windows without requiring symlink privileges.
export function prepareDesktopDev(repo) {
    const source = join(repo, "src-tauri");
    const dest = join(repo, ".aipp-desktop-dev");
    mkdirSync(dest, { recursive: true });
    if (lstatSync(dest).isSymbolicLink()) throw new Error("Expected a local directory at " + dest);
    for (const entry of readdirSync(source, { withFileTypes: true })) {
        if (rootInput.test(entry.name)) {
            syncInput(source, dest, entry.name);
        } else if (entry.isDirectory() && entry.name !== "target" && entry.name !== ".git") {
            const src = join(source, entry.name);
            const out = join(dest, entry.name);
            if (!lstatSync(out, { throwIfNoEntry: false })) {
                try {
                    symlinkSync(src, out, "junction");
                } catch (error) {
                    if (error.code !== "EEXIST") throw error;
                }
            }
            if (realpathSync.native(out) !== realpathSync.native(src)) {
                throw new Error("Unexpected desktop dev directory: " + out);
            }
        }
    }
    // Remove a previously copied optional config if it was deleted between runs.
    for (const name of readdirSync(dest)) {
        if (rootInput.test(name) && !existsSync(join(source, name))) syncInput(source, dest, name);
    }
    return { source, dest };
}

function useDesktopDev(repo, args) {
    const { source, dest } = prepareDesktopDev(repo);
    process.env.MBX_INCREMENTAL ??= "1";
    process.env.CARGO_TARGET_DIR ??= join(source, "target");
    // Keep Tauri and the running application in the canonical backend. Only
    // Cargo reads the desktop manifest. Its flags precede application arguments.
    addCargoArgs(args, "--manifest-path", join(dest, "Cargo.toml"));
    const watcher = watch(source, { persistent: false }, (_, name) => {
        if (name && rootInput.test(name)) syncInput(source, dest, name);
    });
    return watcher;
}
