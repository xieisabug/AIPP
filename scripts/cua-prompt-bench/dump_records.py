import json, subprocess, sys, pathlib, re

ROOT = pathlib.Path(__file__).resolve().parent
SCRIPT = ROOT.parent.parent / "scripts" / "cua-context.ps1"

def read(session, stages=None, seq=None, export=None):
    rows = []
    for stage in (stages or [None]):
        ps_parts = [
            "[Console]::OutputEncoding = [Text.Encoding]::UTF8;",
            f"& '{SCRIPT}' -Session '{session}'",
        ]
        if stage:
            ps_parts.append(f"-Stage '{stage}'")
        if seq:
            exp = export or (ROOT / "real")
            ps_parts.append(f"-Sequence {int(seq)} -ExportMedia '{exp}'")
        args = ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", " ".join(ps_parts)]
        out = subprocess.run(args, capture_output=True, check=True)
        for line in out.stdout.decode("utf-8", errors="replace").splitlines():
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
                    print("USER", len(d["text"]), "chars")
                else:
                    print("  AI", len(str(d.get("text", ""))), "chars")
    elif sys.argv[1] == "export":
        session, seq = sys.argv[2], sys.argv[3]
        for r in read(session, ["vision_request"], seq):
            media = r["data"].get("media", [])
            print(r["seq"], len(media), "files")
