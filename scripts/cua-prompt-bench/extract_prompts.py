# Extract the current prompt straight from Rust source so it can never drift.
import pathlib, re
ROOT = pathlib.Path(__file__).resolve().parent
REPO = ROOT.parent.parent
VISION = REPO / "src-tauri/src/cua/vision.rs"
DRAW = REPO / "src-tauri/src/cua/draw_commands.rs"


def raw_string(path, marker):
    text = path.read_text(encoding="utf-8")
    start = text.index(marker)
    start = text.index('r#"', start) + 3
    end = text.index('"#', start)
    return text[start:end]


def current_prompt():
    body = raw_string(VISION, "const OPERATE_PROMPT")
    grammar = raw_string(DRAW, "pub const PROMPT")
    grammar = grammar.split("\n", 1)[1]
    tail = "\n仅绘图时以 annotate 开头，后续行遵守以下格式。重画时保留原主题，除非用户要求换主题。\n" + grammar
    return body + tail


if __name__ == "__main__":
    (ROOT / "prompts").mkdir(exist_ok=True)
    p = ROOT / "prompts" / "current.txt"
    p.write_text(current_prompt(), encoding="utf-8")
    print("wrote", p, len(current_prompt()), "chars")
