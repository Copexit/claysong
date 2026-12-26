"""Every crate of the Cargo workspace has a README.md beside its Cargo.toml: what it is, what it owns, its main types or
entry points, who uses it and how to test it (as `mod check` asks of each built-in mod, game/crates/modtool's
check_built_in). The crates are the root Cargo.toml's workspace members.

    python -I -B tests/test_crate_readmes.py
"""
from pathlib import Path
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]


def members():
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]
    for pattern in workspace["members"]:
        yield from sorted(p for p in ROOT.glob(pattern) if (p / "Cargo.toml").is_file())


class CrateReadmes(unittest.TestCase):
    def test_members_found(self):
        self.assertGreater(len(list(members())), 10)

    def test_every_crate_has_a_readme(self):
        missing = [str(d.relative_to(ROOT)) for d in members() if not (d / "README.md").is_file()]
        self.assertEqual(missing, [], "a crate lacks its README.md: what it is, owns, its main types, who uses it, its tests")


if __name__ == "__main__":
    unittest.main()
