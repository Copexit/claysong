"""Every package of the tree's Cargo.locks is crates.io's, with a checksum, or a path in the tree; a git source is refused,
so no build needs git (a crate not published is copied into third_party/, docs/dev/standards.md).

    python -I -B tests/test_cargo_lock_sources.py
"""
from pathlib import Path
import re
import subprocess
import unittest

ROOT = Path(__file__).resolve().parents[1]
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"


def locks():
    out = subprocess.run(["git", "-C", str(ROOT), "ls-files", "*Cargo.lock"], capture_output=True, text=True)
    files = [ROOT / f for f in out.stdout.split()] if out.returncode == 0 and out.stdout.strip() else []
    return files or [p for p in ROOT.rglob("Cargo.lock") if "target" not in p.parts]


def refused(text):
    """(name, source) of each package of a Cargo.lock's text that is neither crates.io's with a checksum nor a path"""
    out = []
    for block in text.split("[[package]]")[1:]:
        f = dict(re.findall(r'^(name|source|checksum) = "([^"]*)"', block, re.M))
        if "source" in f and not (f["source"] == CRATES_IO and re.fullmatch(r"[0-9a-f]{64}", f.get("checksum", ""))):
            out.append((f.get("name"), f["source"]))
    return out


class CargoLockSources(unittest.TestCase):
    def test_every_crate_is_crates_io_s_or_a_path(self):
        found = locks()
        self.assertIn(ROOT / "Cargo.lock", found)
        for lock in found:
            with self.subTest(lock=str(lock.relative_to(ROOT))):
                self.assertEqual(refused(lock.read_text(encoding="utf-8")), [],
                                 "use a crates.io release, or copy the crate into third_party/ with its PROVENANCE.md")

    def test_what_is_refused(self):
        def package(source, checksum=None):
            return '[[package]]\nname = "a"\nversion = "1.0.0"\n' + (source and 'source = "%s"\n' % source) \
                + ('checksum = "%s"\n' % checksum if checksum else "")
        commit = "f799f174b5db10f1fa9e136594e53de82d4f4f83"
        for ok in (package(CRATES_IO, "1" * 64), package("")):
            with self.subTest(ok=ok):
                self.assertEqual(refused(ok), [])
        for source, checksum in ((CRATES_IO, None), (CRATES_IO, "1" * 63),
                                 ("registry+https://example.invalid/index", "1" * 64),
                                 ("git+https://github.com/x/y?rev=%s#%s" % (commit, commit), None),
                                 ("git+https://github.com/x/y?tag=v1#%s" % commit, None)):
            with self.subTest(source=source, checksum=checksum):
                self.assertEqual(refused(package(source, checksum)), [("a", source)])


if __name__ == "__main__":
    unittest.main()
