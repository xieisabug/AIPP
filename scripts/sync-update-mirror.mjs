import { setTimeout as sleep } from "node:timers/promises";

const tag = process.argv[2];
const token = process.env.AIPP_UPDATE_HOOK_TOKEN;
if (!/^v\d+\.\d+\.\d+$/.test(tag)) throw new Error("Expected vX.Y.Z");
if (!token) throw new Error("Missing AIPP_UPDATE_HOOK_TOKEN");

const hook = "https://aipp-helper.xiejingyang.com/api/updates/sync";
let failures = 0;
for (let batch = 1; batch <= 32; batch++) {
    let response;
    try {
        response = await fetch(hook, {
            method: "POST",
            redirect: "error",
            headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" },
            body: JSON.stringify({ version: tag }),
            signal: AbortSignal.timeout(180_000),
        });
        const result = await response.json();
        if (response.status === 200 && result.complete === true && result.tag) {
            console.log("Mirror active:", result.tag);
            process.exit(0);
        }
        if (response.status !== 202 || result.complete !== false || result.tag !== tag) {
            throw new Error(result.error || "Invalid mirror response");
        }
        console.log(tag, "verified batch", batch);
        failures = 0;
    } catch (error) {
        const status = response?.status;
        console.error("Mirror sync failed:", status ?? "network", error.message);
        if ((status >= 400 && status < 500 && status !== 429) || ++failures >= 4) throw error;
        await sleep(5000 * failures);
    }
}
throw new Error("Mirror did not finish within the batch limit");
