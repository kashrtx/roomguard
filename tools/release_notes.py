"""Prints the CHANGELOG.md section for one version, for the release page."""
import pathlib
import re
import sys

version = sys.argv[1] if len(sys.argv) > 1 else ""
text = pathlib.Path(__file__).resolve().parent.parent.joinpath("CHANGELOG.md").read_text(encoding="utf-8")
sections = re.split(r"(?m)^## ", text)
for section in sections:
    lines = section.splitlines()
    if not lines:
        continue
    heading = re.match(r"^\[([^\]]+)\](?:\s|$)", lines[0])
    if heading and heading[1] == version:
        body = "\n".join(lines[1:]).strip()
        if body:
            print(body)
            print()
            print("Download RoomGuard for Windows (.exe), macOS (.dmg for Apple Silicon and Intel), Linux (x86_64), or Android (signed .apk). See the README for first launch instructions.")
            break
else:
    sys.exit(f"Missing release notes for {version!r} in CHANGELOG.md")
