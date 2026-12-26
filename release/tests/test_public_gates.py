#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Tests of the leak gates as the published tree runs them: no private map, generic checks only."""

from __future__ import annotations

import base64
import sys
import tempfile
import unittest
from pathlib import Path

RELEASE_DIR = Path(__file__).resolve().parents[1]
if str(RELEASE_DIR) not in sys.path:
    sys.path.insert(0, str(RELEASE_DIR))

import leak_audit_b
import leak_scan_a

NO_MAP = RELEASE_DIR / "no-such-map.json"
TOOL = base64.b64decode("Y2xhdWRl").decode()  # (an AI tool name; spelled out, this file would fail the gate)


def _tree(root: Path, files: dict) -> Path:
    for rel, body in files.items():
        (root / rel).parent.mkdir(parents=True, exist_ok=True)
        if isinstance(body, bytes):
            (root / rel).write_bytes(body)
        else:
            (root / rel).write_text(body, encoding="utf-8")
    return root


CLEAN = {
    "LICENSE": "GNU GENERAL PUBLIC LICENSE\nVersion 3, 29 June 2007\n",
    "ATTRIBUTION.md": "# Attribution\n\n- ContributorOne\n",
    "a.kt": "// SPDX-License-Identifier: GPL-3.0-or-later\nval url = \"https://example.org\" // /" + "home/alice/x\n",
}


class TestPublicGateA(unittest.TestCase):
    def _scan(self, files: dict) -> dict:
        with tempfile.TemporaryDirectory() as tmp:
            report = leak_scan_a.scan_directory(_tree(Path(tmp), files), map_path=NO_MAP)
        self.assertEqual(report["mode"], "public")
        return report

    def test_clean_tree_passes(self) -> None:
        report = self._scan(CLEAN)
        self.assertTrue(report["passed"], report["findings"])

    def test_generic_checks(self) -> None:
        cases = {
            "personal_path": {"p.txt": "/" + "home/someuser/x\n"},
            "private_key_material": {"k.txt": "-----" + "BEGIN PRIVATE" + " KEY-----\n"},
            "private_key_file": {"r.keystore": b"ks"},
            "forbidden_extension": {"g.nup": b"PFS0"},
            "game_derived_library": {"lib/libclaysong.so": b"\x7fELF"},
            "large_unknown_binary": {"blob.bin": b"\x00" * (600 * 1024)},
            "em_dash": {"e.md": "a \u2014 b\n"},
            "forbidden_term:ai_tool_names": {"n.md": f"made with {TOOL.capitalize()}\n"},
            "private_dictionary_file": {"release/scrub_map.json": "{}\n"},
        }
        for rule, files in cases.items():
            with self.subTest(rule=rule):
                self.assertIn(rule, {f["rule"] for f in self._scan(files)["findings"]})

    def test_tool_names_are_whole_words_only(self) -> None:
        report = self._scan({"w.txt": f"x{TOOL}x {TOOL}ia\n"})
        self.assertTrue(report["passed"], report["findings"])

    def test_gates_do_not_flag_their_own_source(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("leak_scan_a.py", "leak_audit_b.py"):
                (root / name).write_bytes((RELEASE_DIR / name).read_bytes())
            report = leak_scan_a.scan_directory(root, map_path=NO_MAP)
            self.assertTrue(report["passed"], report["findings"])


class TestPublicAuditB(unittest.TestCase):
    def test_runs_without_the_map(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            report = leak_audit_b.audit_directory(_tree(Path(tmp), CLEAN), map_path=NO_MAP, require_attribution=True)
            self.assertTrue(report["passed"], report["issues"])

    def test_nested_archive_checks(self) -> None:
        import zipfile

        with tempfile.TemporaryDirectory() as tmp:
            root = _tree(Path(tmp), CLEAN)
            with zipfile.ZipFile(root / "b.zip", "w") as zf:
                zf.writestr("x/asset.nup", b"PFS0data")
                zf.writestr("x/readme.txt", f"by {TOOL}\n")
            report = leak_audit_b.audit_directory(root, map_path=NO_MAP)
            checks = {i["check"] for i in report["issues"]}
            self.assertIn("archive_nested_forbidden_ext", checks)
            self.assertIn("archive_nested_forbidden_term", checks)


if __name__ == "__main__":
    unittest.main()
