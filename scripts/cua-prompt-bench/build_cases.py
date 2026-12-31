# Build benchmark cases from real recorded CUA requests (local DPAPI traces).
import base64, json, pathlib, re, sys
import dump_records as d

ROOT = pathlib.Path(__file__).resolve().parent
CASES = ROOT / "cases"

PICKS = [
    ("switch_screen_third_display", "1798605135930-47752-1", 14),
    ("switch_screen_display1_draw", "1798708369882-9496-1", 14),
    ("open_site_from_desktop", "1798599302590-50888-1", 21),
    ("answer_what_game", "1798459468005-73056-1", 15),
    ("answer_what_is_screen", "1798455301640-44968-1", 22),
    ("annotate_draw_spongebob", "1798505764992-77592-5", 35),
    ("operate_open_app", "1798442537316-49492-1", 14),
    ("operate_like_video", "1798455301640-44968-1", 126),
]


def parse_media(data_url):
    comma = data_url.index(",")
    return data_url[:comma], base64.b64decode(data_url[comma + 1:])


def main():
    for cid, session, seq in PICKS:
        folder = CASES / cid
        folder.mkdir(parents=True, exist_ok=True)
        for old in folder.glob("*"):
            old.unlink()
        rows = d.read(session, ["vision_request"], seq=seq, export=folder)
        if not rows:
            raise SystemExit(f"missing {cid}")
        data = rows[0]["data"]
        files = []
        for i, path in enumerate(data.get("media", [])):
            p = pathlib.Path(path)
            files.append({"file": p.name, "mime": "image/jpeg" if p.suffix == ".jpg" else "image/png"})
        messages = []
        for m in data["messages"]:
            parts = []
            for p in m["parts"]:
                if "text" in p:
                    parts.append({"text": p["text"]})
                elif "media" in p:
                    parts.append({"media": files[p["media"]]["file"]})
            messages.append({"role": m["role"].lower(), "parts": parts})
        last_text = "\n".join(p.get("text", "") for p in messages[-1]["parts"] if "text" in p)
        goal = re.search(r"用户目标：(.*)", last_text)
        record = {
            "id": cid, "source": {"session": session, "seq": seq},
            "goal": goal.group(1) if goal else "",
            "messages": messages,
        }
        (folder / "request.json").write_text(json.dumps(record, ensure_ascii=False, indent=1), encoding="utf-8")
        print(cid, "->", len(files), "image(s)", len(last_text), "chars")


if __name__ == "__main__":
    main()
