"""The Insert menu's About page lists every third-party part Claysong ships (game/mods/menu/src/credits.ts): one entry
for each folder of third_party/ but Tracy's (developer builds alone have it), each licence word found in that folder's
PROVENANCE.md, so a part added or a licence changed cannot leave the page behind. No game.

    python -I -B tests/test_menu_credits.py
"""
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEFT_OUT = {"tracy"}
# (a credit's licence words as the PROVENANCE files may write them)
SPELLINGS = {"BSD-3-Clause": ("BSD",), "GPL-2.0": ("GPLv2", "GPL"), "GPL-2.0-or-later": ("GPL",), "zlib": ("zlib",),
             "SIL Open Font License 1.1": ("Open Font License",), "CC0": ("CC0",), "MIT": ("MIT",),
             "Apache-2.0": ("Apache",), "Public domain": ("public domain", "Public domain")}


def main():
    src = (ROOT / "game/mods/menu/src/credits.ts").read_text(encoding="utf-8")
    credits = re.findall(r'\{ folder: "([^"]+)", name: "[^"]+", licence: "([^"]+)", url: "https?://[^"]+" \}', src)
    folders = sorted(p.parent.name for p in (ROOT / "third_party").glob("*/PROVENANCE.md"))
    failures = []
    listed = [f for f, _ in credits]
    if sorted(listed) != sorted(set(folders) - LEFT_OUT):
        failures.append("credits.ts lists %s; third_party has %s (but %s)" % (sorted(listed), folders, sorted(LEFT_OUT)))
    for folder, licence in credits:
        text = (ROOT / "third_party" / folder / "PROVENANCE.md").read_text(encoding="utf-8", errors="replace")
        for part in re.split(r",? and |, | OR ", licence):
            words = SPELLINGS.get(part)
            if words is None:
                failures.append("%s: %r is no licence this check knows (add its spellings)" % (folder, part))
            elif not any(w.lower() in text.lower() for w in words):
                failures.append("%s: its PROVENANCE.md does not say %s" % (folder, part))
    if failures:
        raise SystemExit("FAIL: " + "; ".join(failures))
    print("PASS: %d credits, one a third_party folder, each licence its PROVENANCE.md's" % len(credits))


if __name__ == "__main__":
    main()
