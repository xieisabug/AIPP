import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { isWindowsDesktopDev, useDesktopDev } from "./desktop-dev.mjs";

const require = createRequire(import.meta.url);
const args = process.argv.slice(2);
if (!process.env.TAURI_APP_PATH && isWindowsDesktopDev(process.platform, args)) {
    useDesktopDev(fileURLToPath(new URL("../", import.meta.url)), args);
}
const cli = require.resolve("@tauri-apps/cli/tauri.js");
process.argv = [process.execPath, cli, ...args];
require(cli);
