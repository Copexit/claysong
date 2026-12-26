"""Every symbol the game module imports is the runtime's (RX_GAME_MODULE), without a game: the module's own C (the lift's
runtime builder/rt, but a64_fp.c, and the guest libc's hooks host/nn_libc.c, which RX_GAME_MODULE=1 puts in it)
linked with stand-ins of the lift's gen/ files as build-compile links game.so (-fPIC, -fvisibility=hidden,
-DA64_GAME_MODULE, ls_game_module its one export), and each of its strong imports that is not the C library's must be
defined by the runtime's sources: host/ or game/'s C, or a #[no_mangle] function of the game's Rust.

The build checks the same on the linked executable (build-compile linking::missing_exports, "the game module needs N
symbol(s) the game's executable does not export"), after a game's lift and compile; this check catches a hook the
module's own C needs (a64_unimplemented, which only a64_rt.c's weak default defined) before any game build. The lifted
units' own imports (the HLE functions they call) are a game's, and only the build sees them.

python -I -B tests/test_game_module_imports.py [--cc clang]
"""
import argparse
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cc", "{clang}"]
RUN_ALL_SKIP = {"windows": "the game module is linked on Linux only for now"}

ROOT = Path(__file__).resolve().parents[1]

# build-compile's MODULE_C_FLAGS and linking::MODULE_VERSION_SCRIPT, as the build has them
MODULE_C_FLAGS = ["-fPIC", "-fvisibility=hidden", "-DA64_GAME_MODULE"]
VERSION_SCRIPT = "{\n  global: ls_game_module;\n  local: *;\n};\n"
# linking::CRT_WEAK: the C runtime's start files' weak references, in any shared object
CRT_WEAK = {"_ITM_deregisterTMCloneTable", "_ITM_registerTMCloneTable", "__gmon_start__"}

# Stand-ins of the lift's gen/ files (builder/crates/lift whole/files.rs): an empty function table and PtrHash index, a
# zero image, no named locations, and imports.c as the lift writes it, one stub of each kind (an unimplemented import,
# an NVN one)
GEN = {
    "table.c": '#include "a64.h"\nconst uint32_t a64_fn_count = 0;\nconst uint32_t a64_fn_addr[1];\n'
               'const A64Fn a64_fn_ptr[1];\n'
               # (no PtrHash index: as files.rs writes an empty one)
               'const uint32_t a64_ph_bucket_shift = 0;\nconst uint32_t a64_ph_num_slots = 0;\n'
               'const uint8_t a64_ph_pilots[] = { 0 };\nconst uint32_t a64_ph_addr[] = { 0 };\n'
               'const A64Fn a64_ph_ptr[] = { 0 };\n',
    "image.c": '#include "a64.h"\nconst A64Image a64_image;\n',
    "locations.c": '#include "a64.h"\nconst char *const *a64_locations_resolved(const uint64_t **at) '
                   '{ *at = 0; return 0; }\n',
    "imports.c": '#include "a64.h"\n'
                 'void a64_unimplemented(Ctx *A64_NOESC c, const char *sym, int *seen);\n'
                 'void nvn2_dispatch(Ctx *c, const char *name, void **cache);\n'
                 'void stub_0(Ctx *A64_NOESC c) { static void *k[2]; nvn2_dispatch(c, "nvnDeviceInitialize", k); }\n'
                 'void stub_1(Ctx *A64_NOESC c) { static int seen; a64_unimplemented(c, "nn::x", &seen); }\n'
                 'void *volatile keep_stubs[] = {(void *)stub_0, (void *)stub_1};\n'
}


def runtime_definitions():
    """The names the runtime's sources define at file scope: host/ and game/'s C functions and data, not static, and
    the game's Rust's #[no_mangle] functions and statics."""
    names = set()
    c_fn = re.compile(r"^(?!static\b|extern\b|typedef\b|#)[A-Za-z_][\w \t\*]*?\b([A-Za-z_]\w*)\s*\([^;{]*\)\s*\{",
                      re.M)
    c_data = re.compile(r"^(?!static\b|extern\b|typedef\b|#|return\b)[A-Za-z_][\w \t\*]*?\b([A-Za-z_]\w*)\s*"
                        r"(?:\[[^\]]*\])*\s*(?:=|;)", re.M)
    for d in ("host", "game"):
        for f in sorted((ROOT / d).rglob("*.c")):
            text = f.read_text(encoding="utf-8", errors="replace")
            names.update(m.group(1) for m in c_fn.finditer(text))
            names.update(m.group(1) for m in c_data.finditer(text))
    rust = re.compile(r"#\[(?:unsafe\()?no_mangle\)?\][^\n]*\n(?:\s*#\[[^\n]*\n)*\s*pub\s+(?:unsafe\s+)?"
                      r"(?:extern\s+\"C\"\s+fn|static(?:\s+mut)?)\s+([A-Za-z_]\w*)")
    for d in ("game", "longshot-rs"):
        for f in sorted((ROOT / d).rglob("*.rs")):
            names.update(m.group(1) for m in rust.finditer(f.read_text(encoding="utf-8", errors="replace")))
    return names


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--cc", default="clang")
    a = p.parse_args()
    if os.name == "nt" or sys.platform == "darwin":
        print("PASS (skipped: the game module is linked on Linux only for now)")
        return
    with tempfile.TemporaryDirectory(prefix="game-module-imports-") as tmp:
        tmp = Path(tmp)
        gen = tmp / "gen"
        gen.mkdir()
        for name, text in GEN.items():
            (gen / name).write_text(text, encoding="utf-8")
        rt = ROOT / "builder" / "rt"
        # (the lift's C as plan.rs compiles it: against gen/rt alone, -O1; rt/a64_fp.c stays in the runtime)
        lift = ["-I", str(rt), "-Wno-everything", "-fno-strict-aliasing", "-mcx16", "-O1", "-g0", "-ffunction-sections",
                *MODULE_C_FLAGS]
        # (host/nn_libc.c in the module: the host's flags without -DA64_RUNTIME, and the module's)
        host = ["-I", str(ROOT / "host" / "posix"), "-D_GNU_SOURCE", "-I", str(ROOT / "host"), "-I", str(rt),
                "-I", str(ROOT / "third_party" / "opus" / "include"), "-Wno-everything", "-O2", "-g0", "-mcx16",
                *MODULE_C_FLAGS]
        units = [(rt / "a64_rt.c", lift), (rt / "a64_module.c", lift), (ROOT / "host" / "nn_libc.c", host)]
        units += [(gen / n, lift) for n in GEN]
        objs = []
        for src, flags in units:
            obj = tmp / (src.stem + ".o")
            subprocess.run([a.cc, "-c", *flags, str(src), "-o", str(obj)], check=True)
            objs.append(str(obj))
        (tmp / "game.ver").write_text(VERSION_SCRIPT, encoding="utf-8")
        so = tmp / "game.so"
        subprocess.run([a.cc, "-fuse-ld=lld", "-shared", "-Wl,--version-script=%s" % (tmp / "game.ver"),
                        "-Wl,-Bsymbolic", *objs, "-lm", "-o", str(so)], check=True)
        nm = subprocess.run(["nm", "-D", "--undefined-only", str(so)], capture_output=True, text=True, check=True)
        imports = []
        for line in nm.stdout.splitlines():
            kind, _, name = line.strip().partition(" ")
            name = name.strip()
            # (a versioned name is the C library's; a weak one may stay unbound)
            if kind == "U" and "@" not in name and name not in CRT_WEAK:
                imports.append(name)
        if not imports:
            raise SystemExit("FAIL: the module's C imports nothing of the runtime: the check reads nothing\n" + nm.stdout)
        defined = runtime_definitions()
        missing = sorted(n for n in imports if n not in defined)
        if missing:
            raise SystemExit("FAIL: the game module imports %d symbol(s) the runtime does not define: %s"
                             % (len(missing), ", ".join(missing)))
    print("PASS: the game module's C imports %d symbols, each defined by the runtime: %s"
          % (len(imports), ", ".join(sorted(imports))))


if __name__ == "__main__":
    main()
