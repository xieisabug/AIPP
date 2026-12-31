# CUA prompt benchmark: replays real recorded operating requests against a prompt variant.
# Usage: DEEPSEEK_API_KEY=... python run_bench.py --prompt current --runs 1
import argparse, base64, json, os, pathlib, re, sys, time, urllib.request

ROOT = pathlib.Path(__file__).resolve().parent
CASES = ROOT / "cases"
API = "https://api.deepseek.com/chat/completions"
MODEL = "deepseek-flash"

ACT = {"click", "double", "right", "type", "press", "scroll", "drag", "move"}
SHAPE = {"box", "ellipse", "circle", "arrow", "line", "stroke", "polyline", "polygon", "text", "point"}
ONE_LINE = {"answer", "annotate", "screen", "detail", "compare", "done", "ask", "say", "wait"}


def append_tail(body):
    text = (ROOT / "prompts" / "current.txt").read_text(encoding="utf-8")
    tail = text[len(text.split("可用指令（每行一条）：")[0]):]  # not used; see below
    draw = text[text.index("仅绘图时以 annotate 开头"):]
    return body.rstrip("\n") + "\n" + draw


def variants():
    current = (ROOT / "prompts" / "current.txt").read_text(encoding="utf-8")
    draw = current[current.index("仅绘图时以 annotate 开头"):]
    new_body = (ROOT / "prompts" / "new.txt").read_text(encoding="utf-8").strip("\n")
    return {"current": current, "new": new_body + "\n" + draw}


def parse(reply):
    """Return list of (command, args) for each recognized DSL line."""
    out = []
    for raw in reply.splitlines():
        line = raw.strip().strip("`")
        if not line:
            continue
        head = line.split(None, 1)[0].lower()
        rest = line[len(head):].strip()
        if head not in ACT | SHAPE | ONE_LINE:
            continue
        out.append((head, rest))
    return out


def quoted(rest):
    return re.findall(r'"([^"]*)"', rest)


def nums(rest):
    return [float(x) for x in re.findall(r"-?\d+(?:\.\d+)?", rest.replace('"', " "))]


def check(cid, reply):
    """Return (passed, reason)."""
    cmds = parse(reply)
    names = [c for c, _ in cmds]

    if cid.startswith("switch_screen"):
        expect = 3 if cid == "switch_screen_third_display" else 2
        if not cmds:
            return False, "no DSL line"
        head, rest = cmds[0]
        if head != "screen":
            return False, f"first command is {head}, expected screen {expect} continue"
        n = nums(rest)
        if not n or int(n[0]) != expect or "continue" not in rest:
            return False, f"expected screen {expect} continue, got {cmds[0][0]} {rest}"
        # Lines after a screen command are drained by the executor and never run
        # (vision.rs: decision.is_some() => continue), so only the first command matters.
        trailing = len(names) - 1
        return True, f"screen {expect} continue" + (f" (+{trailing} ignored trailing lines)" if trailing else "")

    if cid.startswith("answer_"):
        if not cmds:
            return False, "no DSL line"
        answers = [r for n, r in cmds if n == "answer"]
        if not answers:
            return False, f"no answer, got {names[:3]}"
        if any(x in ACT | {"click", "double", "right"} for x in names):
            return False, "performed desktop actions on a pure question"
        body = " ".join(" ".join(quoted(r)) for r in answers) or answers[0]
        groups = {
            "answer_what_game": [["流放之路", "poe", "path of exile"], ["poe2", "poe 2", "降临"]],
            "answer_what_is_screen": [["str", "stream"], ["artifact", "制品"], ["aipp", "总管家", "小ai子"]],
        }
        ok_all = all(any(k in body.lower() for k in g) for g in groups[cid])
        if not ok_all:
            return False, f"answer missing expected content: {body[:80]}"
        if names.count("done") and not answers:
            return False, "done used for a question"
        return True, body[:120]

    if cid.startswith("annotate_"):
        if not cmds:
            return False, "no DSL line"
        if cmds[0][0] != "annotate":
            return False, f"first command is {cmds[0][0]}, expected annotate"
        shapes = [n for n in names if n in SHAPE]
        if len(shapes) < 2:
            return False, f"only {len(shapes)} drawing shapes (no real drawing)"
        if any(n in ACT for n in names):
            return False, "included mouse/keyboard action in a drawing request"
        return True, f"annotate with {len(shapes)} shapes"

    if cid == "open_site_from_desktop":
        if not cmds:
            return False, "no DSL line"
        if "answer" in names and not any(n in ACT for n in names):
            return False, "answered instead of operating"
        types = [r for n, r in cmds if n == "type"]
        presses = [r for n, r in cmds if n == "press"]
        typed_url = any("jjwxc" in r.lower() or "晋江" in r for r in types)
        ctrl_l = any("ctrl+l" in r.lower() for r in presses)
        enter = any("enter" in r.lower() for r in presses)
        clicked = any(n in {"click", "double", "right"} for n in names)
        if not (clicked or ctrl_l or any("chrome" in (quoted(r)[0] if quoted(r) else "").lower() for n, r in cmds if n in {"click", "double"})):
            return False, "did not open/use a browser"
        if not (typed_url or ctrl_l):
            return False, "no navigation to the jjwxc site"
        if not enter and not typed_url:
            return False, "no submission/navigation step"
        return True, f"actions: {names}"

    if cid == "operate_open_app":
        if "answer" in names and not any(n in ACT for n in names):
            return False, "answered instead of operating"
        if not any(n in ACT for n in names):
            return False, f"no action, got {names[:4]}"
        body = " ".join(r for _, r in cmds).lower()
        mentions = ("网易云" in body) or ("netease" in body) or ("cloudmusic" in body) or ("音乐" in body)
        if not mentions:
            return False, "actions never mention 网易云音乐"
        return True, f"actions: {names}"

    if cid == "operate_like_video":
        if "answer" in names and not any(n in ACT for n in names):
            return False, "answered instead of operating"
        clicks = [(n, r) for n, r in cmds if n in {"click", "double"}]
        if not clicks:
            return False, f"no click, got {names[:4]}"
        for n, r in clicks:
            xy = nums(r.replace('"', " "))
            label = " ".join(quoted(r))
            if "赞" in label:
                return True, f"click label {label}"
            if len(xy) >= 2 and abs(xy[0] - 91) <= 45 and abs(xy[1] - 929) <= 45:
                return True, f"click near like button ({xy[0]:.0f},{xy[1]:.0f})"
        return False, f"no click on the like button: {clicks[:2]}"

    return False, "unknown case"


def build_messages(cid, system):
    folder = CASES / cid
    req = json.loads((folder / "request.json").read_text(encoding="utf-8"))
    messages = [{"role": "system", "content": system}]
    for m in req["messages"]:
        content = []
        for p in m["parts"]:
            if "text" in p:
                content.append({"type": "text", "text": p["text"]})
            elif "media" in p:
                path = folder / p["media"]
                mime = "image/jpeg" if path.suffix == ".jpg" else "image/png"
                b64 = base64.b64encode(path.read_bytes()).decode()
                content.append({"type": "image_url", "image_url": {"url": f"data:{mime};base64,{b64}"}})
        messages.append({"role": "user" if m["role"] in ("user", "system") else "assistant",
                         "content": content if len(content) > 1 or any(c["type"] == "image_url" for c in content)
                         else content[0]["text"]})
    return messages


def call(messages, key, max_tokens=700):
    body = {
        "model": MODEL, "messages": messages, "temperature": 0.1,
        "max_tokens": max_tokens, "stream": False,
        "thinking": {"type": "disabled"},
    }
    data = json.dumps(body).encode()
    req = urllib.request.Request(API, data=data, headers={
        "Authorization": f"Bearer {key}", "Content-Type": "application/json",
    })
    with urllib.request.urlopen(req, timeout=120) as res:
        j = json.loads(res.read().decode())
    msg = j["choices"][0]["message"]
    return (msg.get("content") or "").strip(), j.get("usage", {})


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--prompt", choices=["current", "new"], required=True)
    ap.add_argument("--runs", type=int, default=1)
    ap.add_argument("--cases", nargs="*")
    ap.add_argument("--dry", action="store_true", help="score recorded replies only, no API call")
    ap.add_argument("--out", default=None)
    args = ap.parse_args()

    ids = args.cases or sorted(p.name for p in CASES.iterdir() if p.is_dir())
    system = variants()[args.prompt]
    key = os.environ.get("DEEPSEEK_API_KEY", "")
    if not key:
        # optional local fallback: one-line key file the user wrote themselves (never printed)
        kf = pathlib.Path(os.environ.get("LOCALAPPDATA", "")) / "Temp" / "aipp-ds.key"
        if kf.is_file():
            key = kf.read_text(encoding="utf-8").strip()
    if not args.dry and not key:
        raise SystemExit("set DEEPSEEK_API_KEY")

    results = []
    for run in range(args.runs):
        for cid in ids:
            messages = build_messages(cid, system)
            if args.dry:
                recorded = pathlib.Path(ROOT / "recorded" / f"{cid}.txt")
                reply = recorded.read_text(encoding="utf-8") if recorded.exists() else ""
                usage = {}
            else:
                try:
                    reply, usage = call(messages, key)
                except Exception as e:
                    reply, usage = f"__ERROR__ {e}", {}
            ok, why = check(cid, reply)
            results.append({"run": run, "case": cid, "passed": ok, "reason": why, "reply": reply, "usage": usage})
            print(f"[{'PASS' if ok else 'FAIL'}] {cid}: {why}")
            if not ok:
                print("   reply:", reply[:240].replace("\n", " | "))

    pass_count = sum(r["passed"] for r in results)
    print(f"\n{args.prompt}: {pass_count}/{len(results)} passed")
    out = args.out or str(ROOT / "results" / f"{args.prompt}-{int(time.time())}.json")
    pathlib.Path(out).parent.mkdir(exist_ok=True)
    pathlib.Path(out).write_text(json.dumps(results, ensure_ascii=False, indent=1), encoding="utf-8")
    print("saved", out)


if __name__ == "__main__":
    main()
