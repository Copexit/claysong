"""The controller speaker's sounds (host/audio_source.h): which asset a wave buffer plays, and its route.

Compiles host/audio_source.h as it is over archives made up here (no game file): a BARS table with AMTA and BWAV
blocks in the layout the game's have, wave buffers at their channels' samples, and routes over made-up names.

python -I -B tests/test_audio_source.py [--cc gcc]
"""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

RUN_ALL_ARGS = []
ROOT = Path(__file__).resolve().parents[1]

FIXTURE = r"""
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include "audio_source.h"

static void put32(uint8_t *p, uint32_t v) { p[0] = (uint8_t)v, p[1] = (uint8_t)(v >> 8), p[2] = (uint8_t)(v >> 16), p[3] = (uint8_t)(v >> 24); }
static void put16(uint8_t *p, uint16_t v) { p[0] = (uint8_t)v, p[1] = (uint8_t)(v >> 8); }

/* A BWAV at b: its channels' samples follow the tables, 0x40-aligned, `each` bytes a channel. Its size. */
static size_t bwav(uint8_t *b, uint32_t crc, unsigned channels, size_t each) {
    memcpy(b, "BWAV", 4), put16(b + 4, 0xfeff), put16(b + 6, 1), put32(b + 8, crc), put16(b + 0x0c, 1), put16(b + 0x0e, (uint16_t)channels);
    size_t data = (0x10 + channels * 0x4c + 0x3f) & ~(size_t)0x3f;
    for (unsigned ch = 0; ch < channels; ch++, data += each) {
        uint8_t *info = b + 0x10 + ch * 0x4c;
        put16(info, 1), put32(info + 4, 48000), put32(info + 0x30, (uint32_t)data), put32(info + 0x34, (uint32_t)data);
        memset(b + data, 0x5a, each);
    }
    return data;
}
/* An AMTA at b with junk and the name inside. Its size. */
static size_t amta(uint8_t *b, const char *name, int junk) {
    memcpy(b, "AMTA", 4), put16(b + 4, 0xfeff), put16(b + 6, 5);
    size_t at = 0x34;
    if (junk) memcpy(b + at, "8wRA", 4), at += 4;   /* (bytes of the block that read as name characters, before the name) */
    else b[at++] = 0;
    memcpy(b + at, name, strlen(name) + 1), at += strlen(name) + 1;
    at = (at + 3) & ~(size_t)3;
    put32(b + 8, (uint32_t)at);
    return at;
}

/* The routes, as a mod's patterns would give them (game.h game_pad_route_of; made-up names: the host knows no sound's) */
enum { R_CALL = 1, R_RUN = 2, R_ANY = 7 };
static int route_of(const char *archive, const char *asset) {
    if (strcmp(archive, "Npc_Fox")) return 0;
    if (strstr(asset, "SE_Fox_Call")) return R_CALL;
    return strstr(asset, "SE_Fox_") ? R_RUN : 0;   /* (not the cutscene's bed) */
}
static int route_wild(const char *archive, const char *asset) { (void)archive, (void)asset; return 999; }

int main(void) {
    /* ---- an archive: four assets, one with no wave, as the game's are laid out */
    enum { N = 0x20000 };
    uint8_t *bars = calloc(1, N);
    static const char *const names[] = {"SE_Fox_Call", "SE_Fox_RunAway", "SE_Dm_Fox_Bed_02", "SE_Fox_Emote00"};
    const uint32_t crcs[] = {0xb2db631e, 0x7da57872, 0xa4a6a6ef, 0x62e5b743};
    const unsigned channels[] = {1, 2, 6, 0};
    memcpy(bars, "BARS", 4), put16(bars + 8, 0xfeff), put16(bars + 0x0a, 0x102), put32(bars + 0x0c, 4);
    size_t at = 0x10 + 4 * 4 + 4 * 8, wave[4], data[4][8];
    uint32_t amtas[4];
    for (int i = 0; i < 4; i++) amtas[i] = (uint32_t)at, at += amta(bars + at, names[i], i == 1);
    for (int i = 0; i < 4; i++) {
        put32(bars + 0x10 + 16 + 8 * i, amtas[i]);
        if (!channels[i]) { put32(bars + 0x10 + 16 + 8 * i + 4, 0xffffffffu); continue; }
        at = (at + 0x3f) & ~(size_t)0x3f;
        wave[i] = at;
        put32(bars + 0x10 + 16 + 8 * i + 4, (uint32_t)at);
        const size_t first = (0x10 + channels[i] * 0x4c + 0x3f) & ~(size_t)0x3f;
        for (unsigned ch = 0; ch < channels[i]; ch++) data[i][ch] = at + first + ch * 0x1c40;
        at += bwav(bars + at, crcs[i], channels[i], 0x1c40);
    }
    assert(at <= N);
    put32(bars + 4, (uint32_t)at);
    assert(data[0][0] == wave[0] + 0x80 && data[1][0] == wave[1] + 0xc0 && data[2][0] == wave[2] + 0x200);   /* the game's offsets */

    char name[128];
    audio_source_asset_name(bars + amtas[1], audio_source_u32(bars + amtas[1] + 8), name, sizeof name);
    assert(strstr(name, "SE_Fox_RunAway"));
    audio_source_asset_name(bars + amtas[0], audio_source_u32(bars + amtas[0] + 8), name, sizeof name);
    assert(!strcmp(name, "SE_Fox_Call"));
    audio_source_asset_name(bars + amtas[0], audio_source_u32(bars + amtas[0] + 8), name, 5);
    assert(!strcmp(name, "SE_F"));

    static AudioSourceTable table;
    assert(audio_source_add_bars(&table, "Npc_Fox", bars, at, route_of) == 2);   /* the cutscene's is not routed; one has no wave */
    assert(table.count == 2 && !table.full);
    assert(audio_source_get(&table, crcs[0]) == R_CALL);
    assert(audio_source_get(&table, crcs[1]) == R_RUN);
    assert(audio_source_get(&table, crcs[2]) == AUDIO_SOURCE_NONE && audio_source_get(&table, crcs[3]) == AUDIO_SOURCE_NONE);
    assert(audio_source_get(&table, 0) == AUDIO_SOURCE_NONE);
    assert(audio_source_add_bars(&table, "Npc_Fox", bars, at, route_of) == 2 && table.count == 2);   /* read twice: no second entry */
    assert(audio_source_add_bars(&table, "Tree", bars, at, route_of) == 0);   /* another archive: no route */
    static AudioSourceTable wild;
    assert(audio_source_add_bars(&wild, "Npc_Fox", bars, at, route_wild) == 0 && wild.count == 0);   /* past the routes: none */

    /* ---- a wave buffer -> its asset: every channel's start, and nothing else */
    uint32_t crc = 0;
    for (int i = 0; i < 3; i++)
        for (unsigned ch = 0; ch < channels[i]; ch++) {
            crc = 0;
            assert(audio_source_find(bars + data[i][ch], data[i][ch], &crc) && crc == crcs[i]);
        }
    assert(!audio_source_find(bars + data[0][0] + 0x40, data[0][0] + 0x40, &crc));    /* the middle of the samples */
    assert(!audio_source_find(bars + data[2][1] - 0x40, data[2][1] - 0x40, &crc));
    assert(!audio_source_find(bars + data[0][0] + 1, data[0][0] + 1, &crc));          /* off the alignment */
    assert(!audio_source_find(bars + data[0][0], 0x40, &crc));                        /* the header may not be read */
    assert(!audio_source_find(bars + data[0][0], 0, &crc));
    uint8_t *stream = calloc(1, 0x20000);                                             /* a streamed sound's buffer: no header at all */
    assert(!audio_source_find(stream + 0x20000 - 0x100, 0x20000 - 0x100, &crc));
    assert(audio_source_get(&table, crcs[0]) == R_CALL);

    /* ---- a wave the game keeps as a prefetch (most of its stereo menu sounds, the clayflute's): the archive holds each
       channel's first samples and the rest is streamed. A channel's +0x30 is where its samples are in the whole wave,
       its +0x34 where they are in this one. Both channels are found where the game plays them from (issue 2725: the
       second one was not, and a menu sound's right side stayed on the TV while its left went to the controller) */
    uint8_t *pre = calloc(1, 0x8000);
    const size_t pre_at = 0x40, pre_first = 0xc0;
    bwav(pre + pre_at, 0x5eed2725, 2, 0x2000);
    put32(pre + pre_at + 0x10 + 0x4c + 0x30, (uint32_t)(pre_first + 0x9880));   /* (channel 1 in the whole wave: past this one) */
    for (unsigned ch = 0; ch < 2; ch++) {
        const size_t s = pre_at + pre_first + ch * 0x2000;
        crc = 0;
        assert(audio_source_find(pre + s, s, &crc) && crc == 0x5eed2725);
    }
    free(pre);

    /* ---- bytes that are not such an archive add nothing */
    static AudioSourceTable none;
    uint8_t *bad = malloc(at);
    memcpy(bad, bars, at), bad[0] = 'X';
    assert(audio_source_add_bars(&none, "Npc_Fox", bad, at, route_of) == -1);
    memcpy(bad, bars, at), put32(bad + 0x0c, 0x7fffffff);                             /* a count past the file */
    assert(audio_source_add_bars(&none, "Npc_Fox", bad, at, route_of) == -1);
    memcpy(bad, bars, at), put32(bad + 0x10 + 16 + 4, (uint32_t)at + 0x1000);         /* a wave past the file */
    assert(audio_source_add_bars(&none, "Npc_Fox", bad, at, route_of) == -1);
    memcpy(bad, bars, at), put32(bad + 0x10 + 16 + 8, 0x18);                          /* metadata that is not AMTA */
    assert(audio_source_add_bars(&none, "Npc_Fox", bad, at, route_of) == -1);
    memcpy(bad, bars, at), put16(bad + wave[1] + 0x0e, 200);                          /* a wave with 200 channels */
    assert(audio_source_add_bars(&none, "Npc_Fox", bad, at, route_of) == -1);
    assert(audio_source_add_bars(&none, "Npc_Fox", bars, 8, route_of) == -1);
    assert(none.count == 0);

    /* ---- a full table leaves assets out and says so; what is in stays found */
    static AudioSourceTable full;
    for (uint32_t i = 1; i <= AUDIO_SOURCE_MAX + 10; i++) audio_source_put(&full, i * 0x9e3779b1u, R_ANY);
    assert(full.count == AUDIO_SOURCE_MAX && full.full == 10);
    for (uint32_t i = 1; i <= AUDIO_SOURCE_MAX; i++) assert(audio_source_get(&full, i * 0x9e3779b1u) == R_ANY);
    assert(audio_source_get(&full, (AUDIO_SOURCE_MAX + 1) * 0x9e3779b1u) == AUDIO_SOURCE_NONE);
    audio_source_put(&full, 5, AUDIO_SOURCE_NONE), audio_source_put(&full, 5, AUDIO_SOURCE_ROUTES + 1);
    assert(full.full == 10);
    free(bars), free(stream), free(bad);
    puts("audio source: ok");
    return 0;
}
"""


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--cc", default=os.environ.get("CC", "cc"))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        source = Path(tmp) / "audio_source_test.c"
        source.write_text(FIXTURE, encoding="utf-8")
        exe = Path(tmp) / ("audio_source_test.exe" if os.name == "nt" else "audio_source_test")
        subprocess.run([args.cc, "-std=c11", "-Wall", "-Wextra", "-Werror", "-fsanitize=address,undefined" if os.name != "nt" else "-O1",
                        "-I", str(ROOT / "host"), str(source), "-o", str(exe)], check=True)
        subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    main()
