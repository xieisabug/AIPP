import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { configureDesktopDev } from "./desktop-dev.mjs";

const require = createRequire(import.meta.url);
const args = process.argv.slice(2);
if (!process.env.TAURI_APP_PATH) {
    configureDesktopDev(fileURLToPath(new URL("../", import.meta.url)), process.platform, args);
}
const cli = require.resolve("@tauri-apps/cli/tauri.js");
process.argv = [process.execPath, cli, ...args];
require(cli);
