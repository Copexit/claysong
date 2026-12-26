"""An incomplete dump's damaged textures are read as a whole texture of their kind, whoever unpacked the romfs
(host/nn_fs.c OpenFile, game/crates/game-core's fixes/damaged_files.rs, exported as game.h's hos_stand_in_damaged).

The 23.3 GB dumps hold three .zs textures that start with zeros instead of a zstd frame. The builder points each at a
stand-in (builder/crates/game-files romfs.rs stand_ins), but only in a .nup's index; a romfs another tool unpacked kept them,
and the game asked for the model that uses the Great Fairy Fountain's floor about 15 times a second for as long as Hero
stood in ForestFolk or the Market.

What OpenFile does with a stand-in is the game side's Rust now (its tests: game_core::fixes::damaged_files, a frame told from
zeros, another file left as it is, the table's paths). Here, from the source: the table names the three damaged textures
and their stand-ins, OpenFile asks hos_stand_in_damaged for a read and not for a write, and longshot-game exports it over
game_core::fixes::damaged_files::stand_in.

python -I -B tests/test_damaged_rom_files.py
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

FAIRY = "Tex/CmnTex_Map_Soil_FairyFountain_Floor_D_Nrm.bntx.zs"
FAIRY_STAND_IN = "Tex/CmnTex_Map_Sand_FairyFountain_Sand_A_Nrm.bntx.zs"
GATE = "Tex/Rock_WaterTemple_Gate_M_01_Nrm.bntx.zs"
# (labels: the game's paths are kept by hash, layout/fixes.rs PINNED_TEX)
STAGE = "Tex/RBake_Scene_ShadowKingStage_G_2_1_d0_t0.bntx.zs"
STAGE_STAND_IN = "Tex/RBake_Scene_ShadowKingStage_G_2_2_d0_t0.bntx.zs"


def text(*parts):
    return ROOT.joinpath(*parts).read_text(encoding="utf-8")


def main():
    failures = []

    def check(what, ok):
        if not ok:
            failures.append(what)

    layout = text("game", "crates", "game-core", "src", "layout", "fixes.rs")
    pairs = dict(re.findall(r'\(\s*"(Tex/[^"]+)",\s*"(Tex/[^"]+)",?\s*\)', layout))
    check("the table names the three damaged textures of the 23.3 GB dumps (%r)" % sorted(pairs),
          sorted(pairs) == sorted((FAIRY, GATE, STAGE)))
    check("the Fairy Fountain's floor stands in from its sand, the last stage from its next part",
          pairs.get(FAIRY) == FAIRY_STAND_IN and pairs.get(STAGE) == STAGE_STAND_IN)

    fs = text("host", "nn_fs.c")
    open_file = fs[fs.index("HLE(_ZN2nn2fs8OpenFileEPNS0_10FileHandleEPKci) {"):]
    open_file = open_file[:open_file.index("\n}\n")]
    check("OpenFile asks for a stand-in of a file it reads, not of one it writes",
          "if (!want_write) hos_stand_in_damaged(g, path, sizeof path);" in open_file)

    exports = text("game", "crates", "claysong-game", "src", "romfs.rs")
    check("longshot-game exports hos_stand_in_damaged over game_core::fixes::damaged_files::stand_in",
          'pub unsafe extern "C" fn hos_stand_in_damaged(' in exports and "damaged_files::stand_in(" in exports)
    check("game.h declares hos_stand_in_damaged",
          "int hos_stand_in_damaged(const char *guest, char *path, size_t cap);" in text("game", "game.h"))

    if failures:
        for failure in failures:
            print("FAIL: " + failure)
        sys.exit("an incomplete dump's damaged textures are not read as their stand-ins")
    print("ok: the table's three damaged textures and their stand-ins; OpenFile asks the game side for a read")


if __name__ == "__main__":
    main()
