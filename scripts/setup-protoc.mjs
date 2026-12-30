// Install the host compiler for this GitHub Actions job, including cross-builds.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, mkdtempSync, readFileSync } from "node:fs";
import { join } from "node:path";

const version = "26.1";
const archives = {
    "linux-x86_64": "a7be2928c0454f132c599e25b79b7ad1b57663f2337d7f7e468a1d59b98ec1b0",
    "osx-universal_binary": "15e7f530f3cb05e8a2751a8e3c5bff4ab88379ee0debc4be582c64ee88fe7ac4",
    win64: "9090d135a1159042b13b4e51b210e40cb820d85a5032a6eca5f9b3ca3bdfb539",
};
const platform = { linux: "linux-x86_64", darwin: "osx-universal_binary", win32: "win64" }[process.platform];
if (!platform || (process.platform !== "darwin" && process.arch !== "x64")) {
    throw new Error(`Unsupported protoc host: ${process.platform}/${process.arch}`);
}

const { RUNNER_TEMP, GITHUB_PATH, GITHUB_ENV } = process.env;
if (!RUNNER_TEMP || !GITHUB_PATH || !GITHUB_ENV) throw new Error("Missing GitHub Actions environment");
const dir = mkdtempSync(join(RUNNER_TEMP, "protoc-"));
const zip = join(dir, "protoc.zip");
const url = `https://github.com/protocolbuffers/protobuf/releases/download/v${version}/protoc-${version}-${platform}.zip`;
execFileSync("curl", ["--fail", "--silent", "--show-error", "--location", "--retry", "3", "--max-time", "120", "-o", zip, url]);
if (createHash("sha256").update(readFileSync(zip)).digest("hex") !== archives[platform]) {
    throw new Error(`Unexpected SHA-256 for ${url}`);
}

const windows = process.platform === "win32";
if (windows) execFileSync("tar", ["-xf", zip, "-C", dir]);
else execFileSync("unzip", ["-q", zip, "-d", dir]);
const bin = join(dir, "bin");
const protoc = join(bin, windows ? "protoc.exe" : "protoc");
const actual = execFileSync(protoc, ["--version"], { encoding: "utf8" }).trim();
if (actual !== `libprotoc ${version}`) throw new Error(`Unexpected protoc version: ${actual}`);
appendFileSync(GITHUB_PATH, bin + "\n");
appendFileSync(GITHUB_ENV, `PROTOC=${protoc}\n`);
console.log(actual);
