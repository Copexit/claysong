"""Every host function the lifted game names itself, a wrap site's wrapper (`wrapper = "..."` in game/sites/sites.toml and the
built-in mods' game/mods/<name>/sites.toml; these were the builder's hand patches' host calls), is defined in host/, game/ or gpu/vk/: in C or C++, or in the game side's Rust as an exported
`extern "C" fn` (`#[unsafe(no_mangle)]`, in liblongshot_rs.a). #2617 took hos_disable_camera_centering out of host/mouse_native.c while the patch still called it: every
build of main then failed at the linking (undefined symbol), which no source check saw. (The sites' callbacks are slots,
found at run time: game-sites' build.rs makes those symbols.)
python -I -B tests/test_patch_hooks_defined.py
"""
import re
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def main():
    # (each wrap site's host function, by its row's wrapper)
    tables = [ROOT / "game" / "sites" / "sites.toml", *sorted((ROOT / "game" / "mods").glob("*/sites.toml"))]
    names = sorted({row["wrapper"] for t in tables for row in tomllib.loads(t.read_text(encoding="utf-8")).get("site", [])
                    if "wrapper" in row})
    if not names:
        raise SystemExit("FAIL: no wrap site's wrapper in the site tables (hud.screenUpdate's hos_gameplay_hud_screen)")
    sources, rust = [], []
    for d in ("host", "game", "gpu/vk"):
        for p in (ROOT / d).rglob("*"):
            if p.suffix in (".c", ".cpp") and p.is_file():
                sources.append(p.read_text(encoding="utf-8", errors="replace"))
            elif p.suffix == ".rs" and d == "game" and "target" not in p.parts and p.is_file():
                rust.append(p.read_text(encoding="utf-8", errors="replace"))
    text, rust_text = "\n".join(sources), "\n".join(rust)
    missing = []
    for n in names:
        # (a definition: the name, its parameter list, then a body's brace, at the start of a line; or a Rust function
        # exported unmangled under that name, its body's brace after its parameters and return type)
        if not re.search(r"^[\w \*]*\b" + n + r"\s*\([^;{]*\)\s*\{", text, re.M) and not re.search(
                r"^#\[(?:unsafe\()?no_mangle\)?\]\s*(?:#\[[^\n]*\]\s*)*pub (?:unsafe )?extern \"C\" fn " + n + r"\s*\([^;{]*\)[^;{]*\{",
                rust_text, re.M):
            missing.append(n)
    if missing:
        raise SystemExit("FAIL: a wrap site's wrapper defined nowhere in host/, game/ or gpu/vk/: " + ", ".join(missing))
    print("PASS: the %d wrap sites' host functions are all defined" % len(names))


if __name__ == "__main__":
    main()
