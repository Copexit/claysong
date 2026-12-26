"""Game-free: a mod's resource size table and the button prompts' (host/prompts_sizes.c). The game reads one size table, and the
prompts' fonts are larger than the game's: before, a mod that shipped its own table won and the prompts switched their font
off (the Switch's icons in every text while a randomizer seed was loaded). Now the mod's table is served with the prompts'
entries merged into it. On made-up tables, no game data:

- hos_prompts_merge_restbl (host/prompts_sizes.c, compiled as it is): the mod's entries with the prompts' larger ones and
  those it lacks, hashed and named, sorted as the game's; tables it cannot merge refused (not a RESTBL, a wrong length,
  other name fields, out of order).
- the game's table with the font's entry raised (#1109, #1192: a table not the game's crashed the start), as own_sizes
  makes it: host/prompts_sizes.c's hos_prompts_font_need (what hos_prompts_font_entry asks) over a made-up game folder,
  and host/restbl.c's parse, raise and write: the entry grows by what the prompts' font is larger than the game's, stays
  when it has room, and no font of the prompts' or of the game's raises nothing.

What the game is served for the size table, the font and a mod's file (and the documented file-mod example of
docs/dev/reference/mods.md) was checked here over game/mods.c's RomFS index; that index is the game side's Rust now
(content::layers, through longshot-game's hos_mods_romfs and hos_mods_file), with its own tests.

python -I -B tests/test_mods_size_table.py [--cc gcc]
"""
import argparse
import os
import struct
import subprocess
import tempfile
import zlib
from pathlib import Path

RUN_ALL_ARGS = ["--cc", "{cc}"]

ROOT = Path(__file__).resolve().parents[1]
TABLE = "System/Resource/ResourceSizeTable.Product.111.Nin_Ounce_NVN2.rsizetable.zs"
OTHER = "System/Resource/ResourceSizeTable.Product.110.Nin_Ounce_NVN2.rsizetable.zs"
FONT = "Font2/Scalable/External.Nin_Ounce_NVN2.bfotf.zs"
GROWN = "Banc/Test/Test_Static.bcett.byml.zs"
ZSTD = ROOT / "third_party/zstd/lib"
ZSTD_SOURCES = ["common/debug.c", "common/entropy_common.c", "common/error_private.c", "common/fse_decompress.c",
                "common/xxhash.c", "common/zstd_common.c", "decompress/huf_decompress.c", "decompress/zstd_ddict.c",
                "decompress/zstd_decompress.c", "decompress/zstd_decompress_block.c"]


def check(cond, what):
    if not cond:
        raise SystemExit("FAIL: " + what)


def restbl(hashed, named=(), name_size=160, magic=b"RESTBL"):
    """a size table as the game's: hashed (CRC, size) and named (path, size) entries, in the order given"""
    out = struct.pack("<6sIIII", magic, 1, name_size, len(hashed), len(named))
    out += b"".join(struct.pack("<II", c, s) for c, s in hashed)
    return out + b"".join(n.encode().ljust(name_size, b"\0") + struct.pack("<I", s) for n, s in named)


def merged(a, b):
    """the table host/prompts.c should make of a mod's (a) and ours (b), from their entries: each the larger, sorted"""
    def entries(t):
        ns, nh, nn = struct.unpack_from("<III", t, 10)
        hashed = dict(struct.unpack_from("<II", t, 22 + 8 * i) for i in range(nh))
        at = 22 + 8 * nh
        named = {t[at + (ns + 4) * i:at + (ns + 4) * i + ns].rstrip(b"\0").decode():
                 struct.unpack_from("<I", t, at + (ns + 4) * i + ns)[0] for i in range(nn)}
        return ns, hashed, named
    ns, ah, an = entries(a)
    _, bh, bn = entries(b)
    hashed = {k: max(ah.get(k, 0), bh.get(k, 0)) for k in set(ah) | set(bh)}
    named = {k: max(an.get(k, 0), bn.get(k, 0)) for k in set(an) | set(bn)}
    return restbl(sorted(hashed.items()), sorted(named.items(), key=lambda e: e[0].encode()), ns)


def frame(data):
    """data as a zstd frame of raw blocks of 128 KB, as host/prompts.c writes them (no zstandard needed)"""
    out = struct.pack("<IBBI", 0xFD2FB528, 0x80, 7 << 3, len(data))
    at = 0
    while True:
        k = min(len(data) - at, 131072)
        out += ((k << 3) | (at + k == len(data))).to_bytes(3, "little") + data[at:at + k]
        at += k
        if at == len(data):
            return out


def unframe(data):
    """the content of a frame of raw blocks (frame)"""
    check(data[:4] == b"\x28\xb5\x2f\xfd" and data[4] == 0x80, "the merged table is not a frame as write_zstd_raw writes")
    size, = struct.unpack_from("<I", data, 6)
    out, at = b"", 10
    while True:
        bh = int.from_bytes(data[at:at + 3], "little")
        check((bh >> 1) & 3 == 0, "a block that is not raw")
        out += data[at + 3:at + 3 + (bh >> 3)]
        at += 3 + (bh >> 3)
        if bh & 1:
            check(len(out) == size and at == len(data), "the frame's size or end")
            return out


# made-up tables: the game's (the font's entry: FONT_CRC, for the RomFS's font of GAME_FONT bytes); ours (the prompts': the
# game's with the font's entry raised to fit OUR_FONT, as host/prompts.c makes it at the start); two mods' (the first raises
# 0x10; the second a grown placement file's 0x20, a new file 0x50 and a named entry)
FONT_CRC = zlib.crc32(FONT[:-3].encode())   # (the table's key: the path without .zs)
OUR_FONT = struct.pack("<I", 0x18029A7F) + bytes(28)   # (prompts/External.bfotf, every face's: one font)
GAME_FONT = 16
NEED = len(OUR_FONT) + 300 - GAME_FONT   # (our font's size with the game's allowance over its own font)
GAME = [(0x10, 100), (0x20, 200), (0x40, 400), (FONT_CRC, 300)], [("Collide/A", 50), ("Collide/B", 60)]
OURS = restbl([(0x10, 100), (0x20, 200), (0x40, 400), (FONT_CRC, NEED)], GAME[1])
MOD_A = restbl([(0x10, 111), (0x20, 200), (0x40, 400), (FONT_CRC, 300)], GAME[1])
MOD_B = restbl([(0x10, 100), (0x20, 250), (0x40, 400), (0x50, 500), (FONT_CRC, 300)], [("Collide/A", 50), ("Collide/B", 70)])


def merge_checks(cc, host, tmp):
    harness = "\n".join([
        "#include <stdint.h>", "#include <stdio.h>", "#include <stdlib.h>", "#include <string.h>", '#include "prompts_parts.h"',
        "uint64_t hos_zs_romfs_content_size(const char *rel) { (void)rel; return 0; }",
        "static uint8_t *load(const char *path, size_t *n) {",
        "    FILE *f = fopen(path, \"rb\");",
        "    static uint8_t buf[2][1 << 16];",
        "    static int k;",
        "    *n = fread(buf[k], 1, sizeof buf[k], f);",
        "    fclose(f);",
        "    return buf[k++];",
        "}",
        "int main(int argc, char **argv) {",
        "    if (argc != 4) return 2;",
        "    size_t an, bn, n;",
        "    int raised;",
        "    const uint8_t *a = load(argv[1], &an), *b = load(argv[2], &bn);",
        "    uint8_t *t = hos_prompts_merge_restbl(a, an, b, bn, &n, &raised);",
        "    if (!t) { puts(\"refused\"); return 0; }",
        "    FILE *f = fopen(argv[3], \"wb\");",
        "    fwrite(t, 1, n, f);",
        "    fclose(f);",
        "    printf(\"%d\\n\", raised);",
        "    free(t);",
        "    return 0;",
        "}", ""])
    c, exe = tmp / "merge.c", tmp / ("merge.exe" if os.name == "nt" else "merge")
    c.write_text(harness, encoding="utf-8")
    subprocess.run([cc, "-std=c11", "-Wall", "-Wextra", "-Werror", "-I", str(host), str(c), str(host / "prompts_sizes.c"), "-o",
                    str(exe)], check=True)

    def run(a, b):
        (tmp / "a").write_bytes(a)
        (tmp / "b").write_bytes(b)
        out = subprocess.run([str(exe), str(tmp / "a"), str(tmp / "b"), str(tmp / "out")], check=True, capture_output=True,
                             text=True).stdout.strip()
        return None if out == "refused" else (int(out), (tmp / "out").read_bytes())

    raised, got = run(MOD_B, OURS)
    check(got == merged(MOD_B, OURS), "the mod's table with ours merged in")
    check(raised == 1, "%d of our entries went in, not 1 (the font's)" % raised)
    check(struct.unpack_from("<II", got, 22 + 8 * 4) == (FONT_CRC, NEED), "the font's entry is not ours")
    check(struct.unpack_from("<II", got, 22 + 8 * 1) == (0x20, 250), "the mod's grown entry was lowered")
    # entries only on one side, both ways, and named ones: each the larger, sorted
    a = restbl([(5, 1), (0x20, 999), (0xFFFFFFF0, 7)], [("B", 9), ("D", 1)])
    b = restbl([(1, 3), (0x20, 10), (0x30, 4)], [("A", 2), ("B", 10), ("C", 3)])
    raised, got = run(a, b)
    check(got == merged(a, b) and raised == 5, "entries on one side only, named ones (%d raised)" % raised)
    raised, got = run(restbl([]), b)
    check(got == b and raised == 6, "an empty mod table takes all of ours")
    # tables it cannot merge
    for what, mod, ours in (("not a RESTBL", restbl([(1, 1)], magic=b"RESTBX"), OURS),
                            ("a wrong length", MOD_B + b"\0", OURS),
                            ("a short table", b"RESTBL" + bytes(10), OURS),
                            ("other name fields", restbl([(1, 1)], name_size=128), OURS),
                            ("hashed entries out of order", restbl([(2, 1), (1, 1)]), OURS),
                            ("a hashed entry twice", restbl([(1, 1), (1, 2)]), OURS),
                            ("named entries out of order", MOD_B, restbl([], [("B", 1), ("A", 1)]))):
        check(run(mod, ours) is None, "%s was merged" % what)
    print("ok: merge_restbl: the larger entry of each file, entries of one side kept, sorted; 7 unmergeable tables refused")


FONT_HARNESS = r"""
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "restbl.h"
#include "prompts_parts.h"
#define FONT_ROMFS "Font2/Scalable/External.Nin_Ounce_NVN2.bfotf.zs"
static char dir[4096];   /* (the made-up game folder, with its separator) */
static uint64_t game_font;   /* (the RomFS's font, decompressed: 0 none) */
uint64_t hos_zs_romfs_content_size(const char *rel) { return strcmp(rel, FONT_ROMFS) ? 0 : game_font; }
static uint8_t buf[1 << 16];
int main(int argc, char **argv) {   /* dir game-font table-in table-out: the font's entry before and after */
    if (argc != 5) return 2;
    snprintf(dir, sizeof dir, "%s/", argv[1]), game_font = strtoull(argv[2], NULL, 10);
    FILE *f = fopen(argv[3], "rb");
    const size_t n = fread(buf, 1, sizeof buf, f);
    fclose(f);
    Restbl *t = restbl_parse(buf, n);
    char key[256];
    uint32_t entry = 0;
    if (!t || !restbl_get(t, restbl_key(FONT_ROMFS, key, sizeof key), &entry)) { puts("no entry"); return 0; }
    const uint32_t need = hos_prompts_font_need(dir, entry);
    size_t wn = 0;
    uint8_t *w = need && need != entry && restbl_raise(t, key, need) ? restbl_write(t, &wn) : NULL;
    if (w) { f = fopen(argv[4], "wb"); fwrite(w, 1, wn, f); fclose(f); free(w); }
    printf("%u %u\n", entry, need);
    restbl_free(t);
    return 0;
}
"""


def font_entry_checks(cc, host, tmp):
    harness = FONT_HARNESS
    c, exe = tmp / "font.c", tmp / ("font.exe" if os.name == "nt" else "font")
    c.write_text(harness, encoding="utf-8")
    # (gcc's -Wformat-truncation sees the host's paths cut at their cap, as the host means them to be: not this check's)
    quiet = ["-Wno-format-truncation"] if "gcc" in Path(cc).name else []
    subprocess.run([cc, "-std=c11", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function", *quiet, "-I", str(host), str(c),
                    str(host / "restbl.c"), str(host / "prompts_sizes.c"), "-o", str(exe)], check=True)
    game = tmp / "game"
    (game / "prompts").mkdir(parents=True, exist_ok=True)
    table_in, table_out = tmp / "t.in", tmp / "t.out"

    def run(ours, game_font, font_entry):
        ours_path = game / "prompts" / "External.bfotf"
        if ours is None:
            ours_path.unlink(missing_ok=True)
        else:
            ours_path.write_bytes(bytes(ours))
        table_out.unlink(missing_ok=True)
        table_in.write_bytes(restbl(sorted([(0x10, 100), (FONT_CRC, font_entry), (0xFFFFFFF0, 7)])))
        out = subprocess.run([str(exe), str(game), str(game_font), str(table_in), str(table_out)], check=True,
                             capture_output=True, text=True).stdout.split()
        raised = table_out.read_bytes() if table_out.exists() else None
        return [int(x) for x in out], raised

    # (the prompts' font 400 bytes, the game's 300, its entry 360: the entry grows by 100, and nothing else changes)
    (before, need), raised = run(400, 300, 360)
    check((before, need) == (360, 460), "the font's entry for a larger font: %d, not 460" % need)
    check(raised == restbl(sorted([(0x10, 100), (FONT_CRC, 460), (0xFFFFFFF0, 7)])), "the table written with it raised")
    (_, need), raised = run(250, 300, 360)
    check(need == 360 and raised is None, "a font that fits the game's entry raises nothing")
    (_, need), raised = run(None, 300, 360)
    check(need == 0 and raised is None, "no prompts' font: none served, nothing raised")
    (_, need), raised = run(400, 0, 360)
    check(need == 0 and raised is None, "no font in the RomFS: nothing raised")
    print("ok: the game's size table with the prompts' font entry raised by what it needs, and only then")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cc", default="gcc")
    p.add_argument("--source", type=Path, default=ROOT / "host", help="host source directory to exercise")
    a = p.parse_args()
    with tempfile.TemporaryDirectory(prefix="mods-size-table-") as tmp:
        merge_checks(a.cc, a.source, Path(tmp))
        font_entry_checks(a.cc, a.source, Path(tmp))


if __name__ == "__main__":
    main()
