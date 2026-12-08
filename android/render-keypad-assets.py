#!/usr/bin/env python3
"""Package the desktop renderer's faces, touch targets, LED sprites and LCD font."""
import argparse
import json
import math
from pathlib import Path
import re

from PIL import Image, ImageChops

parser = argparse.ArgumentParser()
parser.add_argument("renders", type=Path, help="output of roomguard --export-keypads")
parser.add_argument("--theme", choices=("wall-day", "wall-night", "compact-day"), help="theme used for this export")
args = parser.parse_args()
root = Path(__file__).resolve().parent
out = root / "keypad-art"
out.mkdir(exist_ok=True)

models = ("Pc1550", "Pc1832", "Vista20p")
for model_index, model in enumerate(models):
    for door in range(2):
        if args.theme == "compact-day" and (door != 0 or model == "Pc1550"):
            continue
        stage = model_index * 4 + door * 2
        variant = model + (".open" if door == 0 else ".closed")
        if args.theme:
            variant = args.theme + "." + variant
        metadata = json.loads((args.renders / f"panel-{stage:02}.json").read_text())
        base = Image.open(args.renders / f"panel-{stage:02}.png").convert("RGB")
        on = Image.open(args.renders / f"panel-{stage + 1:02}.png").convert("RGB")
        assert base.size == on.size
        x, y, right, bottom = tuple(math.floor(n) if i < 2 else math.ceil(n) for i, n in enumerate(metadata["bounds"]))
        x, y = max(0, x), max(0, y)
        right, bottom = min(base.width, right), min(base.height, bottom)
        crop = (x, y, right, bottom)
        base.crop(crop).save(out / f"{variant}.png", optimize=True)
        strip = Image.new("RGBA", (right - x, bottom - y))
        rects = []
        halos = []

        def shift(rect):
            return [round(n - (x if i % 2 == 0 else y), 3) for i, n in enumerate(rect)]

        for (cx, cy), halo in zip(metadata["lights"], metadata["light_halos"], strict=True):
            if halo:
                radius, rgb = halo
                halos.append([round(cx - x, 3), round(cy - y, 3), round(radius, 3), rgb])
            else:
                halos.append(None)
            scale = metadata["scale"]
            neighbor_y = sorted(py for px, py in metadata["lights"] if abs(px - cx) < scale * 2 and py != cy)
            top_limit = max(((cy + py) / 2 for py in neighbor_y if py < cy), default=cy - 16 * scale)
            bottom_limit = min(((cy + py) / 2 for py in neighbor_y if py > cy), default=cy + 16 * scale)
            box = (max(x, int(cx - 17 * scale)), max(y, int(top_limit)),
                   min(right, math.ceil(cx + 17 * scale)), min(bottom, math.ceil(bottom_limit)))
            dim = base.crop(box)
            lit = on.crop(box)
            delta = ImageChops.difference(dim, lit).getbbox()
            if delta is None:
                rects.append([0, 0, 0, 0])
                continue
            box = [box[i % 2] + delta[i] for i in range(4)]
            px, py, rx, by = list(map(int, shift(box)))
            patch = on.crop(tuple(box)).convert("RGBA")
            if halo:
                # Keep the clear space between strokes transparent over the live bloom.
                channels = ImageChops.difference(base.crop(tuple(box)), patch.convert("RGB")).split()
                alpha = ImageChops.lighter(ImageChops.lighter(channels[0], channels[1]), channels[2])
                patch.putalpha(alpha.point(lambda value: 255 if value else 0))
            strip.paste(patch, (px, py))
            rects.append([px, py, rx, by])
        strip.save(out / f"{variant}.lights.png", optimize=True)
        data = {"size": [right - x, bottom - y], "scale": metadata["scale"], "face": shift(metadata["face"]),
                "lcd": shift(metadata["lcd"]) if metadata["lcd"] else None, "lights": rects,
                "keys": [[key, shift(rect)] for key, rect in metadata["keys"]]}
        if any(halos):
            data["halos"] = halos
        if args.theme in ("wall-day", "wall-night") and metadata.get("controls"):
            data["controls"] = shift(metadata["controls"])
        count = {"Pc1550": (15, 0), "Pc1832": (22, 0), "Vista20p": (16, 4)}[model][door]
        assert len(data["keys"]) == count, (model, door, data["keys"])
        (out / f"{variant}.json").write_text(json.dumps(data, separators=(",", ":")) + "\n")

font = (root.parent / "src/lcd_font.rs").read_text().split("= [", 1)[1].split("];", 1)[0]
glyphs = bytes(int(hex_value, 16) for hex_value in re.findall(r"0x([0-9A-Fa-f]{2})", re.sub(r"//[^\n]*", "", font)))
assert len(glyphs) == 95 * 5
(out / "glyphs.bin").write_bytes(glyphs)
