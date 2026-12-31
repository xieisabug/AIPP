"""Offline preflight and rescoring by default. Only --send contacts a provider."""
import argparse
import base64
import concurrent.futures
import hashlib
import json
import os
from pathlib import Path
import tempfile
import time
import urllib.request

import build_hard_cases as synthetic
import flows
from build_cases import PICKS, clean_history
from extract_prompts import CUA, PLATFORMS, ROOT, variants
from grading import FREE_DRAW, grade, validator

API = "https://api.deepseek.com/chat/completions"
MODEL = "deepseek-flash"
REAL = {cid: suite for cid, _, _, suite in PICKS}
SETTINGS = dict(model=MODEL, temperature=0.1, stream=False, thinking={"type": "disabled"})


def digest(value):
    data = json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(data.encode()).hexdigest()


def grader_hash():
    return digest([p.read_text(encoding="utf8") for p in [
        ROOT/"grading.py", ROOT/"validate.rs", ROOT/"run_bench.py", ROOT/"flows.py", CUA/"dsl.rs", CUA/"shortcuts.rs"]])


def select(platform, suite, cases):
    known = {cid: "hard" for cid, *_ in synthetic.platform_specs(platform)}
    known.update({cid: "flow" for cid in flows.FLOWS})
    if platform == "windows":
        known.update(REAL)
    if cases and (len(set(cases)) != len(cases) or set(cases) - known.keys()):
        raise ValueError("Duplicate, unknown or incompatible case IDs")
    if suite == "all" and platform != "windows":
        raise ValueError("all includes Windows captures. Use --suite hard on this target.")
    ids = sorted(cases or (cid for cid, s in known.items() if s == suite or suite == "all"))
    if not ids:
        raise ValueError("No cases for target")
    return ids


def load_case(folder, cid, platform):
    req = json.loads((folder/"request.json").read_text(encoding="utf8"))
    if (req["id"], req["suite"], req["platform"]) != (cid, REAL.get(cid, "hard"), platform):
        raise ValueError(f"Case identity mismatch: {cid}")
    messages = []
    for msg in clean_history(req["messages"]):
        if msg["role"] not in ("user", "assistant"):
            raise ValueError("Unexpected role")
        parts = []
        for part in msg["parts"]:
            if "text" in part:
                parts.append(dict(type="text", text=part["text"]))
            else:
                path = folder / part["media"]
                if path.resolve().parent != folder.resolve() or path.suffix != ".jpg":
                    raise ValueError("Unexpected media path")
                raw = path.read_bytes()
                if not raw.startswith(b"\xff\xd8"):
                    raise ValueError("Expected JPEG")
                url = "data:image/jpeg;base64," + base64.b64encode(raw).decode()
                parts.append(dict(type="image_url", image_url=dict(url=url)))
        content = parts[0]["text"] if len(parts) == 1 and "text" in parts[0] else parts
        messages.append(dict(role=msg["role"], content=content))
    if not messages or messages[-1]["role"] != "user" or not parts or parts[-1]["type"] != "image_url":
        raise ValueError(f"Missing current screenshot: {cid}")
    return messages


def prepare(ids, platform, renderer):
    # No untrusted cases directory or recorded screenshot can masquerade as synthetic data.
    with tempfile.TemporaryDirectory() as tmp:
        if any(cid not in REAL and cid not in flows.FLOWS for cid in ids):
            synthetic.generate(platform, Path(tmp), renderer)
        return {cid: flows.frames(cid, platform) if cid in flows.FLOWS else load_case((ROOT/"review" if cid in REAL else Path(tmp))/cid, cid, platform)
                for cid in ids}


def check_review(ids, fingerprints, supplied, sending):
    real = {cid: fingerprints[cid] for cid in ids if cid in REAL}
    if not real:
        return
    sha = digest(real)
    if sending and sha != supplied:
        raise ValueError("Review and redact review/ first. Supply the offline --review-sha256 value.")
    if not sending:
        print("Review fingerprint (manual text and image inspection required):", sha)


def call(messages, limit, key):
    data = json.dumps(dict(SETTINGS, messages=messages, max_tokens=limit)).encode()
    req = urllib.request.Request(API, data=data, headers={
        "Authorization": f"Bearer {key}", "Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=120) as response:
        result = json.load(response)
    choice = result["choices"][0]
    return (choice["message"].get("content") or "").strip(), choice.get("finish_reason"), result.get("usage", {})


class ProviderError(Exception):
    pass


def evaluate(job, inputs, prompts, args, key):
    variant, run, cid = job
    limit = args.draw_tokens if cid in FREE_DRAW or cid.startswith("hard_annotate") else args.tokens
    row = dict(case=cid, suite=REAL.get(cid, "hard"), run=run, prompt=variant, max_tokens=limit)
    start = time.monotonic()

    def request(batch):
        for attempt in range(3):
            try:
                return call(batch, limit, key)
            except (OSError, KeyError, ValueError, IndexError, TypeError) as error:
                if attempt == 2:
                    raise ProviderError(type(error).__name__) from error
                time.sleep(1.5 * (attempt + 1))

    try:
        if cid in flows.FLOWS:
            row["suite"] = "flow"
            row.update(flows.simulate(cid, inputs[cid], args.platform, prompts[variant], request))
            return dict(row, elapsed_ms=round((time.monotonic()-start)*1000))
        reply, finish, usage = request([dict(role="system", content=prompts[variant]), *inputs[cid]])
    except ProviderError as error:
        return dict(row, passed=None, reason=str(error), diag={})
    row.update(finish_reason=finish, usage=usage, elapsed_ms=round((time.monotonic()-start)*1000))
    if cid not in REAL:
        row["reply"] = reply
    row.update(grade(cid, reply, args.platform, finish))
    if cid in FREE_DRAW and getattr(args, "draw_dir", None):
        from review_drawings import sheet
        path = args.draw_dir / f"{variant}-{run}-{cid}.png"
        with path.open("xb") as f:
            sheet(reply).save(f, format="PNG")
    if finish not in {"stop", "length"}:
        row.update(passed=None, reason="incomplete_response")
    return row


def report(rows):
    for variant in sorted({r["prompt"] for r in rows}):
        subset = [r for r in rows if r["prompt"] == variant]
        for suite in ("base", "real_hard", "hard", "flow", "total"):
            group = [r for r in subset if suite == "total" or r["suite"] == suite]
            if not group:
                continue
            scored = [r for r in group if r["passed"] is not None]
            print(variant, suite, f"{sum(r['passed'] for r in scored)}/{len(scored)}",
                  "unscored", len(group)-len(scored))
        diagnostics = [r["diag"] for r in subset if r["passed"] is not None]
        print("diagnostics", {name: sum(bool(d.get(name)) for d in diagnostics)
                              for name in sorted({k for d in diagnostics for k in d})})
    if len({r["prompt"] for r in rows}) > 1:
        print("Matched case deltas (excluding unpaired/error rows)")
        pairs = {}
        for row in rows:
            if row["passed"] is not None:
                pairs.setdefault((row["case"], row["run"]), {})[row["prompt"]] = row["passed"]
        names = list(dict.fromkeys(row["prompt"] for row in rows))
        for variant in names[1:]:
            changes = {}
            for (cid, _), pair in pairs.items():
                if variant in pair and names[0] in pair:
                    changes[cid] = changes.get(cid, 0) + pair[variant] - pair[names[0]]
            print(variant, "vs", names[0], {k: v for k, v in changes.items() if v})


def replay(path, platform):
    data = json.loads(path.read_text(encoding="utf8"))
    legacy = isinstance(data, list)
    if (legacy and platform != "windows") or (not legacy and data["meta"]["platform"] != platform):
        raise ValueError("Wrong replay platform")
    rows = []
    for old in data if legacy else data["results"]:
        cid = old["case"]
        row = dict(case=cid, suite=old["suite"], run=old["run"], prompt=old.get("prompt", "legacy"))
        reply = old.get("reply")
        if cid in flows.FLOWS and old.get("steps") and old.get("passed") is not None:
            for index, step in enumerate(old["steps"][:3]):
                row.update(flows.score_step(cid, index, step["reply"], platform, step["finish_reason"]))
                if not row["passed"]:
                    break
            if row["passed"] and len(old["steps"]) != 3:
                row.update(passed=None, reason="incomplete_flow")
        elif reply is None or reply.startswith("__ERROR__") or (not legacy and old.get("passed") is None):
            row.update(passed=None, reason="no_replayable_response", diag={})
        else:
            finish = old.get("finish_reason")
            row.update(grade(cid, reply, platform, finish))
            if legacy:
                row["diag"]["possible_cutoff"] = old.get("usage", {}).get("completion_tokens") == 1600
                if cid in {"hard_capability_question", "hard_multi_turn_loop_break"}:
                    row.update(passed=None, reason="changed_question", diag={})
        rows.append(row)
    print(path.name, "Offline scoring only. No prompt comparison against regenerated inputs.")
    report(rows)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--platform", choices=PLATFORMS, default="windows")
    parser.add_argument("--prompt", nargs="+", choices=["current", "new", "live"], default=["live"])
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--suite", choices=["all", "hard", "base", "real_hard", "flow"])
    group.add_argument("--cases", nargs="+")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--dry", action="store_true", help="offline preflight (default)")
    mode.add_argument("--replay", type=Path)
    mode.add_argument("--send", action="store_true", help="send selected cases to DeepSeek")
    parser.add_argument("--renderer", choices=["gdi", "pillow"], default="pillow")
    parser.add_argument("--runs", type=int, default=1)
    parser.add_argument("--workers", type=int, default=4)
    parser.add_argument("--tokens", type=int, default=1600)
    parser.add_argument("--draw-tokens", type=int, default=4096)
    parser.add_argument("--review-sha256")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--draw-dir", type=Path, help="local free-drawing review images")
    args = parser.parse_args()
    if args.replay:
        if args.cases or args.suite:
            parser.error("Replay reads the entire result file. Do not specify --suite or --cases.")
        return replay(args.replay, args.platform)
    if min(args.runs, args.workers, args.tokens, args.draw_tokens) < 1 or len(set(args.prompt)) != len(args.prompt):
        parser.error("Expected positive counts and distinct prompt names")
    ids = select(args.platform, args.suite or "hard", args.cases)
    if args.send and any(cid in REAL for cid in ids) and not args.review_sha256:
        parser.error("Captured cases require a reviewed fingerprint. No requests sent.")
    inputs = prepare(ids, args.platform, args.renderer)
    prompts = {k: v for k, v in variants(args.platform).items() if k in args.prompt}
    fingerprints = {cid: digest(messages) for cid, messages in inputs.items()}
    check_review(ids, fingerprints, args.review_sha256, args.send)
    validator()
    meta = dict(platform=args.platform, renderer=args.renderer, settings=SETTINGS, endpoint=API,
                tokens=args.tokens, draw_tokens=args.draw_tokens, runs=args.runs, workers=args.workers,
                prompts={k: digest(v) for k, v in prompts.items()}, cases=fingerprints,
                grader=grader_hash(), schema=3)
    print(args.platform, len(ids), "cases", args.prompt, "manifest", digest(meta))
    if len(set(meta["prompts"].values())) != len(prompts):
        parser.error("Prompt contents are identical")
    if not args.send:
        print("Offline preflight only. No requests sent.")
        return
    key = os.environ.get("DEEPSEEK_API_KEY")
    if not key:
        parser.error("Set DEEPSEEK_API_KEY")
    out = args.out or ROOT / "results" / f"{args.platform}-{time.time_ns()}.json"
    if out.exists():
        parser.error("Refusing to overwrite results")
    if args.draw_dir:
        args.draw_dir.mkdir(parents=True, exist_ok=False)
    jobs = [(variant, run, cid) for run in range(args.runs) for cid in ids for variant in args.prompt]
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as pool:
        rows = list(pool.map(lambda job: evaluate(job, inputs, prompts, args, key), jobs))
    report(rows)
    out.parent.mkdir(parents=True, exist_ok=True)
    with out.open("x", encoding="utf8") as f:
        json.dump(dict(meta=meta, results=rows), f, ensure_ascii=False, indent=2)
    print("saved", out)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, FileNotFoundError) as exc:
        raise SystemExit(str(exc))
