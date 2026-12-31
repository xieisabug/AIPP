"""Read production prompts without overwriting historical snapshots."""
import argparse
import pathlib
import re

ROOT = pathlib.Path(__file__).resolve().parent
CUA = ROOT.parents[1] / "src-tauri/src/cua"
VISION = CUA / "vision.rs"
DRAW = CUA / "draw_commands.rs"
PLATFORMS = ("windows", "macos", "x11")


def raw_string(path, marker):
    text = path.read_text(encoding="utf-8")
    start = text.index('r#"', text.index(marker)) + 3
    return text[start:text.index('"#', start)]


def platform_note(platform):
    if platform not in PLATFORMS:
        raise ValueError(platform)
    source = VISION.read_text(encoding="utf-8")
    return re.search(rf'const {platform.upper()}_PROMPT: &str = "([^"]+)";', source)[1]


def current_prompt(platform="windows"):
    body = raw_string(VISION, "const OPERATE_PROMPT")
    grammar = raw_string(DRAW, "pub const PROMPT").split("\n", 1)[1]
    source = VISION.read_text(encoding="utf-8")
    template = re.search(r'format!\("(\{OPERATE_PROMPT\}[^"]+)"\)', source)[1]
    return template.replace("\\n", "\n").format(
        OPERATE_PROMPT=body, grammar=grammar, platform=platform_note(platform))


def variants(platform="windows"):
    old = (ROOT / "prompts/current.txt").read_text(encoding="utf-8").rstrip("\n")
    draw = old[old.index("仅绘图时以 annotate 开头"):]
    new = (ROOT / "prompts/new.txt").read_text(encoding="utf-8").strip("\n")
    note = "\n" + platform_note(platform)
    return {"current": old + note, "new": new + "\n" + draw + note,
            "live": current_prompt(platform)}


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--platform", choices=PLATFORMS, default="windows")
    ap.add_argument("--out", type=pathlib.Path)
    args = ap.parse_args()
    prompt = current_prompt(args.platform)
    if args.out:
        with args.out.open("x", encoding="utf-8") as f:
            f.write(prompt)
    else:
        print(prompt)
