"""Portable synthetic renderer. Coordinates use CUA's full-frame 0..1000 scale."""
import os
import random
from functools import lru_cache
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont


@lru_cache
def font(size):
    for name in [os.getenv("CUA_FONT"), "C:/Windows/Fonts/msyh.ttc",
                 "/System/Library/Fonts/PingFang.ttc", "/System/Library/Fonts/STHeiti Light.ttc",
                 "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"]:
        if name and Path(name).is_file():
            return ImageFont.truetype(name, round(size * 4 / 3))
    raise RuntimeError("Set CUA_FONT to a Chinese .ttf/.ttc/.otf font")


def wrap(text, face, width):
    lines = []
    for paragraph in text.split("\n"):
        line = ""
        for ch in paragraph:
            if line and face.getlength(line + ch) > width:
                lines.append(line)
                line = ""
            line += ch
        lines.append(line)
    return "\n".join(lines)


def render(spec):
    im = Image.new("RGB", (1280, 720), spec.get("bg", "#1E2430"))
    draw = ImageDraw.Draw(im)
    if spec.get("taskbar", True):
        draw.rectangle((0, 680, 1280, 720), fill="#161A23")
        draw.text((410, 690), "开始   搜索   文件资源管理器   Chrome", font=font(12), fill="#CBD5E1")
    for el in spec["elements"]:
        kind = el["kind"]
        x, y = el.get("x", 0)*1.28, el.get("y", 0)*.72
        cx, cy = el.get("cx", 0)*1.28, el.get("cy", 0)*.72
        w, h = el.get("w", 0)*1.28, el.get("h", 0)*.72
        ink = el.get("color", "#F1F5F9")
        pen = dict(fill=el.get("fill"), outline=el.get("stroke"), width=el.get("width", 2))
        if kind == "rect":
            draw.rectangle((x, y, x+w, y+h), **pen)
        elif kind == "button":
            pen["fill"] = el.get("fill", "#2563EB")
            draw.rectangle((cx-w/2, cy-h/2, cx+w/2, cy+h/2), **pen)
            draw.text((cx, cy), el["label"], anchor="mm", font=font(el.get("size", 14)), fill=ink)
        elif kind == "circle":
            r = el["r"] * 1.28
            draw.ellipse((cx-r, cy-r, cx+r, cy+r), **pen)
        elif kind == "text":
            face = font(el.get("size", 15))
            text = wrap(el["text"], face, w or (1280-x))
            draw.multiline_text((x, y), text, font=face, fill=ink, spacing=5)
        elif kind == "arrow":
            a, b = el["x1"]*1.28, el["y1"]*.72
            u, v = el["x2"]*1.28, el["y2"]*.72
            draw.line((a, b, u, v), fill=ink, width=el.get("width", 4))
            dx, dy = (u-a)*.12, (v-b)*.12
            draw.polygon([(u, v), (u-dx+dy/2, v-dy-dx/2), (u-dx-dy/2, v-dy+dx/2)], fill=ink)
        elif kind == "noise_blur":
            rng = random.Random(42)
            for i in range(int(x), int(x+w), 10):
                for j in range(int(y), int(y+h), 10):
                    c = rng.randrange(60, 175)
                    draw.rectangle((i, j, i+9, j+9), fill=(c, c-15, c-15))
        else:
            raise ValueError(kind)
    im.save(spec["path"], quality=88)
