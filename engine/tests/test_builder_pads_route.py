"""A game's controller reads go to the builder's pads whenever the builder serves them (every start it makes, confined
or not); ordinary SDL reads stay local. So do the pads' outputs beyond the motors (#2822 B12): HD rumble and a
DualSense's effects (SDL's effect call), an Xbox pad's trigger motors, the vibration's HID reports (a DualSense's
Bluetooth haptics, a Steam Controller's grips) and a DualSense's headphone jack go to the builder, which checks each
against the pad's kind (build_core::pads Out, its Rust tests); none is dropped there.

Cuts host/hos_sdl.c's real axis wrapper and its PAD_REMOTE macro, with a native backend that sees no input and the
builder's client (game/game.h game_builder_pad_axis, builder_connection/pads.rs; its own logic is that module's Rust unit
tests) stubbed to see a held stick. Run: python -I tests/test_builder_pads_route.py --cc clang
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from srccut import block

ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cc', default=os.environ.get('CC') or shutil.which('clang') or 'cc')
    args = parser.parse_args()
    # (the pads are the builder's whenever it gives the game the slot, confined or not: every start it makes; the game's
    # own SDL then opens no controller, so none is read twice)
    pads_rs = (ROOT / 'game/crates/longshot-game/src/builder_connection/pads.rs').read_text(encoding='utf-8')
    remote = block(pads_rs, 'pub extern "C" fn game_builder_pads_remote() -> c_int {')
    if 'confined()' in remote or 's = if g.remote() { 2 } else { 1 };' not in remote:
        raise SystemExit('FAIL: game_builder_pads_remote hinges on confinement, not on the builder serving the slot')
    # (#2822 Q8: a greeting that got no answer is tried again after a backoff, not remembered as "no" for the run)
    if 'if g == Greeting::NoAnswer {' not in remote or 'c.x.failed();' not in remote:
        raise SystemExit('FAIL: a greeting without an answer is not retried with a backoff')
    pad_sdl = (ROOT / 'host/pad_sdl.c').read_text(encoding='utf-8')
    start = block(pad_sdl, 'static int pads_start(void) {')
    if start.index('if (game_builder_pads_remote())') > start.index('hos_sdl_hint('):
        raise SystemExit('FAIL: pad_sdl.c sets its SDL controller up before it asks whether the builder reads the pads')
    # (the Switch 2 Pro Controller's reader is the builder's: a scan is unavailable only without the builder's pads)
    nfp = (ROOT / 'host/nn_nfp.c').read_text(encoding='utf-8')
    scan = block(nfp, 'int hos_nfc_scan(int start) {\n    if (!game_builder_pads_remote())')
    if 'if (!game_builder_pads_remote()) return 7;' not in scan:
        raise SystemExit('FAIL: nn_nfp.c hos_nfc_scan is not unavailable (7) exactly when the builder serves no pads')
    sys_rs = (ROOT / 'builder/crates/build-core/src/sys.rs').read_text(encoding='utf-8')
    if 'crate::sandbox_linux::pads_slot(cmd)' not in sys_rs or 'crate::sandbox_windows::pipes_unconfined(cmd)' not in sys_rs:
        raise SystemExit('FAIL: the builder does not give every start it makes the pads slot (Linux and Windows)')
    text = (ROOT / 'host/hos_sdl.c').read_text(encoding='utf-8')
    source = block(text, 'int16_t hos_sdl_pad_axis(')
    macro = next(line for line in text.splitlines() if line.startswith('#define PAD_REMOTE(value)'))
    fixture = r'''
#include <stdint.h>
#include <stdio.h>
static int remote, native_calls;
int game_builder_pads_remote(void) { return remote; }
int16_t game_builder_pad_axis(void *pad, int axis) { (void)pad; return axis == 0 ? 24000 : 0; }
static int16_t native_axis(void *pad, int axis) { (void)pad; (void)axis; native_calls++; return 0; }
#define CALL(type, fn) native_axis
MACRO
SOURCE
int main(void) {
    if (hos_sdl_pad_axis((void *)1, 0) != 0 || native_calls != 1) return 1;
    remote = 1;
    if (hos_sdl_pad_axis((void *)1, 0) != 24000 || native_calls != 1) {
        fputs("FAIL: a confined pad did not read the builder's stick\n", stderr); return 1;
    }
    puts("ok: the builder's input when remote, SDL's otherwise");
    return 0;
}
'''.replace('MACRO', macro).replace('SOURCE', source)
    outputs = '\n'.join(block(text, m) for m in (
        'int hos_sdl_pad_has_effect(void) {', 'int hos_sdl_pad_effect(void *pad,', 'int hos_sdl_pad_rumble_triggers(',
        'int hos_sdl_hid_can(void) {', 'void *hos_sdl_hid_open(const char *path) {', 'int hos_sdl_pad_hid_can(void *pad) {',
        'void *hos_sdl_pad_hid_open(void *pad) {', 'int hos_sdl_hid_write(void *hid,', 'void hos_sdl_hid_close(void *hid) {'))
    void_macro = next(line for line in text.splitlines() if line.startswith('#define PAD_REMOTE_VOID('))
    outputs_fixture = r'''
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL %d %s\n", __LINE__, #x); return 1; } } while (0)
static int remote, version = 3, native, builder;
static char last[16];
int game_builder_pads_remote(void) { return remote; }
int game_builder_pad_effect(void *pad, const void *data, int size) { (void)pad, (void)data; builder++; strcpy(last, "effect"); return size == 10; }
int game_builder_pad_rumble_triggers(void *pad, uint16_t l, uint16_t r, uint32_t ms) { (void)pad; builder++; strcpy(last, "triggers"); return l == 1 && r == 2 && ms == 200; }
int game_builder_pad_hid_write(void *pad, const void *data, int size) { (void)data; builder++; strcpy(last, "write"); return pad == (void *)3 ? size : -1; }
void game_builder_pad_hid_close(void *pad) { (void)pad; builder++; strcpy(last, "close"); }
static int native_bool(void) { native++; return 1; }
static void *native_open(void) { native++; return (void *)99; }
static struct { void *PadEffect, *PadTriggers, *HidOpenPath, *HidWrite, *HidClose; } f = {
    (void *)native_bool, (void *)native_bool, (void *)native_open, (void *)native_bool, (void *)native_bool};
#define CALL(type, fn) ((type)f.fn)
static const char *hos_sdl_pad_path(void *pad) { (void)pad; return "path"; }
MACRO
VOID_MACRO
SOURCE
int main(void) {
    const unsigned char packet[10] = {0x10};
    remote = 1;
    CHECK(hos_sdl_pad_has_effect());
    CHECK(hos_sdl_pad_effect((void *)3, packet, 10) == 1 && !strcmp(last, "effect"));
    CHECK(hos_sdl_pad_rumble_triggers((void *)3, 1, 2, 200) == 1 && !strcmp(last, "triggers"));
    CHECK(hos_sdl_pad_hid_can((void *)3) && !hos_sdl_pad_hid_can(NULL));
    void *hid = hos_sdl_pad_hid_open((void *)3);
    CHECK(hid == (void *)3);   /* (no path: the pad's own handle, its reports the builder's to write) */
    CHECK(hos_sdl_hid_write(hid, packet, 10) == 10 && !strcmp(last, "write"));
    hos_sdl_hid_close(hid);
    CHECK(!strcmp(last, "close") && builder == 4 && native == 0);
    remote = 0;   /* (the game's own SDL: as before) */
    CHECK(hos_sdl_pad_effect((void *)3, packet, 10) == 1 && hos_sdl_pad_hid_open((void *)3) == (void *)99);
    CHECK(builder == 4 && native == 2);
    puts("ok: the pads' outputs go to the builder when it reads the pads");
    return 0;
}
'''.replace('VOID_MACRO', void_macro).replace('MACRO', macro).replace('SOURCE', outputs)
    with tempfile.TemporaryDirectory(prefix='builder-pads-route-') as tmp:
        for name, code in (('check', fixture), ('outputs', outputs_fixture)):
            c, exe = Path(tmp) / (name + '.c'), Path(tmp) / (name + '.exe')
            c.write_text(code, encoding='utf-8')
            subprocess.run([args.cc, '-std=c11', '-Wall', '-Wextra', '-Wno-cast-function-type', str(c), '-o', str(exe)],
                           check=True)
            subprocess.run([str(exe)], check=True)


if __name__ == '__main__':
    main()
