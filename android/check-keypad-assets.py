"""Verify the actual packaged touchscreen artwork, including wall and compact modes."""
import itertools
import json
import struct
import sys
import zipfile


def require(condition, message):
    if not condition:
        raise ValueError(message)


def check_layout(apk, theme, model, cover):
    name = f"assets/{theme}{model}.{cover}"
    layout = json.loads(apk.read(name + ".json"))
    width, height = layout["size"]
    for suffix in (".png", ".lights.png"):
        with apk.open(name + suffix) as image:
            header = image.read(24)
        require(header[:8] == b"\x89PNG\r\n\x1a\n", name + " invalid PNG")
        require(struct.unpack(">II", header[16:]) == (width, height), name + " mismatched image bounds")

    expected = {"Pc1550": range(15), "Pc1832": range(22), "Vista20p": [*range(15), 18]}[model]
    if cover == "closed":
        expected = [12, 13, 14, 18] if model == "Vista20p" else []
    targets = layout["keys"]
    require(sorted(key for key, _ in targets) == list(expected), name + " missing or duplicate keys")
    if theme.startswith("wall"):
        # The long-press target must never intercept a digit or emergency button.
        controls = layout.get("controls") or layout["lcd"]
        require(controls, name + " missing menu target")
        targets = [*targets, ("menu", controls)]
    for key, (left, top, right, bottom) in targets:
        require(0 <= left < right <= width and 0 <= top < bottom <= height, f"{name} {key} out of bounds")
    for (a, x), (b, y) in itertools.combinations(targets, 2):
        overlap = min(x[2], y[2]) > max(x[0], y[0]) and min(x[3], y[3]) > max(x[1], y[1])
        require(not overlap, f"{name} overlapping targets {a} and {b}")
    count = {"Pc1550": 11, "Pc1832": 4, "Vista20p": 3}[model]
    require(len(layout["lights"]) == count, name + " missing LED locations")


def main(path):
    with zipfile.ZipFile(path) as apk:
        require(len(apk.read("assets/glyphs.bin")) == 95 * 5, "Incomplete LCD font")
        for model in ("Pc1550", "Pc1832", "Vista20p"):
            for theme in ("", "wall-day.", "wall-night."):
                for cover in ("open", "closed"):
                    check_layout(apk, theme, model, cover)
            if model != "Pc1550":
                check_layout(apk, "compact-day.", model, "open")
    print("Verified 20 keypad layouts and LCD font in the APK")


if __name__ == "__main__":
    main(sys.argv[1])
