"""Render local review sheets on a blank canvas. Do not copy source desktop images."""
import argparse
import json
import re
from pathlib import Path

from PIL import Image, ImageDraw
from grading import FREE_DRAW, SHAPE, parse, coords, shape_valid
from render import font


def sheet(reply):
    im = Image.new("RGB", (1280, 720), "#f5f5f5")
    draw = ImageDraw.Draw(im)
    for kind, args in parse(reply):
        if kind == "clear":
            draw.rectangle((0, 0, 1280, 720), fill="#f5f5f5")
        if kind not in SHAPE or not shape_valid(kind, args):
            continue
        style = dict(re.findall(r"\b(color|width|size|fill)=([^\s]+)", args))
        ink = style.get("color", "#dc2626")
        fill = style.get("fill")
        if fill == "none":
            fill = None
        xy = [v*(1.28 if i%2 == 0 else .72) for i, v in enumerate(coords(args))]
        x, y = xy[:2]
        try:
            width = max(1, min(40, int(float(style.get("width", 3)))))
            if kind in {"box", "ellipse", "circle"}:
                if kind == "circle":
                    r = xy[2]
                    rect = (x-r, y-r, x+r, y+r)
                else:
                    rect = (x, y, x+xy[2], y+xy[3])
                op = draw.rectangle if kind == "box" else draw.ellipse
                op(rect, fill=fill, outline=ink, width=width)
            elif kind == "polygon":
                draw.polygon(xy, fill=fill, outline=ink, width=width)
            elif kind in {"text", "point"}:
                draw.text((x, y), args.split('"')[1], fill=ink, font=font(14))
            else:
                draw.line(xy, fill=ink, width=width)
        except (OverflowError, ValueError):
            continue
    return im


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("path", type=Path)
    args = parser.parse_args()
    data = json.loads(args.path.read_text(encoding="utf8"))
    out = args.path.with_suffix(".review")
    out.mkdir(exist_ok=False)
    for index, row in enumerate(data if isinstance(data, list) else data["results"]):
        if row["case"] in FREE_DRAW and "reply" in row:
            sheet(row["reply"]).save(out / f"{index:03d}-{row['case']}.png")
    print("Review subject, placement, repetition and legibility in", out)
