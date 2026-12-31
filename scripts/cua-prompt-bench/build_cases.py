# Build benchmark cases from real recorded CUA requests (local DPAPI traces).
import json, pathlib, re, tempfile
import dump_records as d

ROOT = pathlib.Path(__file__).resolve().parent
CASES = ROOT / "cases"

PICKS = [
    # Original 8 base cases
    ("switch_screen_third_display", "1798605135930-47752-1", 14, "base"),
    ("switch_screen_display1_draw", "1798708369882-9496-1", 14, "base"),
    ("open_site_from_desktop", "1798599302590-50888-1", 21, "base"),
    ("answer_what_game", "1798459468005-73056-1", 15, "base"),
    ("answer_what_is_screen", "1798455301640-44968-1", 22, "base"),
    ("annotate_draw_spongebob", "1798505764992-77592-5", 35, "base"),
    ("operate_open_app", "1798442537316-49492-1", 14, "base"),
    ("operate_like_video", "1798455301640-44968-1", 126, "base"),
    # 6 real hard failure cases captured from real CUA sessions
    ("real_arrived_display1_draw", "1798708369882-9496-1", 26, "real_hard"),
    ("real_after_switch_describe_n3", "1798455301640-44968-1", 74, "real_hard"),
    ("real_password_blocked_ask", "1798599302590-50888-1", 266, "real_hard"),
    ("real_feishu_exited_done", "1798459468005-73056-2", 407, "real_hard"),
    ("real_hover_tooltip_no_wait", "1798459468005-73056-1", 81, "real_hard"),
    ("real_redraw_spongebob", "1798459468005-73056-2", 682, "real_hard"),
]


def clean_history(messages):
    """Match vision.rs + progress::clean_commands for historical assistant replies."""
    for message in messages:
        if message["role"] == "assistant":
            for part in message["parts"]:
                if "text" in part:
                    part["text"] = re.split(r"(?m)^[ \t]*(?:\[执行反馈\]|本机执行记录)", part["text"], 1)[0].rstrip("\n")
    return messages


def redact(text):
    # Conservative first pass. User input, window text and pixels still need review.
    text = text.replace("密码框需要手动操作", "[MANUAL_FIELD]")
    text = re.sub(r'(?im)^([ \t]*(?:type|write|input)\b).*$', r'\1 "[已隐藏]"', text)
    text = re.sub(r'(?i)(密码|口令|password|token|[a-z]*api[_ -]?key)[^\n；，]*', r'\1[已隐藏]', text)
    text = re.sub(r'(?i)[\w.+-]+@[\w.-]+\.\w+|\b(?:\d{1,3}\.){3}\d{1,3}\b|\b1\d{10}\b', '[已隐藏]', text)
    return text.replace("[MANUAL_FIELD]", "密码框需要手动操作")


def main():
    from PIL import Image
    # Deliberately never overwrite a manually reviewed image.
    dest = ROOT / "review"
    for cid, session, seq, suite in PICKS:
        folder = dest / cid
        if folder.exists():
            raise SystemExit(f"Refusing to overwrite {folder}")
        with tempfile.TemporaryDirectory() as tmp:
            rows = d.read(session, ["vision_request"], seq=seq, export=tmp)
            if not rows:
                raise SystemExit(f"missing {cid}")
            data = rows[0]["data"]
            folder.mkdir(parents=True)
            files = []
            for i, src in enumerate(data.get("media", [])):
                name = f"frame-{i}.jpg"
                with Image.open(src) as image:
                    image.convert("RGB").save(folder/name, quality=95)
                files.append(name)
            messages = []
            for m in data["messages"]:
                parts = []
                for part in m["parts"]:
                    if "text" in part:
                        parts.append({"text": redact(part["text"])})
                    elif "media" in part:
                        parts.append({"media": files[part["media"]]})
                messages.append({"role": m["role"].lower(), "parts": parts})
            record = dict(id=cid, suite=suite, platform="windows", messages=clean_history(messages))
            (folder/"request.json").write_text(json.dumps(record, ensure_ascii=False, indent=2), encoding="utf8")
            print(f"{cid}: inspect text and manually redact {len(files)} image(s) in {folder}")


if __name__ == "__main__":
    main()
