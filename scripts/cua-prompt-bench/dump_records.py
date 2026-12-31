import json, subprocess, sys, pathlib, re

ROOT = pathlib.Path(__file__).resolve().parent
SCRIPT = ROOT.parent.parent / "scripts" / "cua-context.ps1"

def read(session, stages=None, seq=None, export=None):
    rows = []
    for stage in (stages or [None]):
        args = ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(SCRIPT), "-Session", session]
        if stage:
            args += ["-Stage", stage]
        if seq:
            args += ["-Sequence", str(seq), "-ExportMedia", str(export or (ROOT / "real"))]
        out = subprocess.run(args, capture_output=True)
        for line in out.stdout.decode("gbk", errors="replace").splitlines():
            line = line.strip()
            if line.startswith("{"):
                rows.append(json.loads(line))
    rows.sort(key=lambda r: r.get("seq", 0))
    return rows

if __name__ == "__main__":
    if sys.argv[1] == "list":
        for s in sys.argv[2:]:
            print("===", s)
            for r in read(s, ["instruction", "vision_response"]):
                d = r["data"]
                if r["stage"] == "instruction":
                    print("USER:", d["text"][:100])
                else:
                    print("  AI:", str(d.get("text", ""))[:200].replace("\n", " | "))
    elif sys.argv[1] == "export":
        session, seq = sys.argv[2], sys.argv[3]
        for r in read(session, ["vision_request"], seq):
            media = r["data"].get("media", [])
            print(r["seq"], len(media), [m[:40] for m in media])
