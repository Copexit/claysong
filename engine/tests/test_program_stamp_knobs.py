"""Every switch the shader translation reads is in the program cache's stamp.

longshot_programs.bin keeps translated programs; vk_shader.cpp translator_stamp hashes the environment variables whose names
start with one of its prefixes, so changing one translates the programs again. A switch that changes the translation but
is left out of the list does nothing for the programs already cached (RX_VK_NO_INVARIANT and the NaN guard were
such a case once, and several of the storage buffer pass's switches until this check). Read every
RX_VK_ name the translator (gpu/vk/eden/shader_recompiler) reads, and the translation's own switches in vk_shader.cpp,
and check each against the stamp's list. A name that is no longer a switch (a GONE row of gpu/vk/switches.def) is passed
over by the stamp, so a run that still sets one keeps its cache. No game or GPU is needed.
"""
import argparse
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

# The translator's switches that only log: they change no program
LOG_ONLY = {
    "RX_VK_LOG_BRX": "logs the indirect branch tables it finds",
    "RX_VK_PTR_DIAG": "counts the pointer pass's outcomes for the log",
}
# The switches vk_shader.cpp reads that change what the translator is given
SHADER_SWITCHES = ("RX_VK_ALL_GLOBAL_PROGS", "RX_VK_MESH_NOCULL")


def block(text, marker):
    start = text.index(marker)
    opening = text.index("{", start)
    depth = 0
    for at in range(opening, len(text)):
        depth += text[at] == "{"
        depth -= text[at] == "}"
        if depth == 0:
            return text[start:at + 1]
    raise SystemExit("unterminated block: " + marker)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=ROOT)
    args = parser.parse_args()
    shader = (args.source / "gpu" / "vk" / "vk_shader.cpp").read_text(encoding="utf-8")
    canon = (args.source / "gpu" / "vk" / "cache_key_canon.h").read_text(encoding="utf-8")
    stamp = block(shader, "uint64_t translator_stamp(")
    if "cache_key_canon::hash_resolved_switches(" not in stamp:
        raise SystemExit("translator_stamp: must call cache_key_canon::hash_resolved_switches()")
    canon_names = set(re.findall(r'put_[ibs]\("([A-Z0-9_]+)"', canon))
    if len(canon_names) < 20:
        raise SystemExit("cache_key_canon.h: canonical switch list not found")

    names = {}
    for path in sorted((args.source / "gpu" / "vk" / "eden" / "shader_recompiler").rglob("*")):
        if path.suffix not in (".cpp", ".h"):
            continue
        for name in re.findall(r'(?:getenv|env_on)\("(RX_VK_[A-Z0-9_]+)"\)', path.read_text(encoding="utf-8", errors="replace")):
            names.setdefault(name, path.relative_to(args.source).as_posix())
    for name in SHADER_SWITCHES:
        if 'getenv("%s")' % name not in shader and 'env_on("%s")' % name not in shader:
            raise SystemExit("vk_shader.cpp no longer reads %s: update this check" % name)
        names.setdefault(name, "gpu/vk/vk_shader.cpp")
    if len(names) < 10:
        raise SystemExit("found only %d of the translator's switches: has it moved?" % len(names))

    # RX_VK_GP_TABLE is folded via graphics_table_loads in translator_stamp() flags
    extra_folded = {"RX_VK_GP_TABLE"}
    missing = [(name, where) for name, where in sorted(names.items())
               if name not in LOG_ONLY and name not in extra_folded and name not in canon_names]
    if missing:
        raise SystemExit("switches that change the translation but not the program cache's stamp (cache_key_canon.h):\n" +
                         "\n".join("  %s (%s)" % m for m in missing))
    gone = set(re.findall(r'^GONE\((RX_VK_[A-Z0-9_]+),', (args.source / "gpu" / "vk" / "switches.def").read_text(encoding="utf-8"), re.M))
    listed_gone = sorted(gone & canon_names)
    if listed_gone:
        raise SystemExit("cache_key_canon.h names removed switches: " + ", ".join(listed_gone))
    stale = [name for name in LOG_ONLY if name not in names]
    if stale:
        raise SystemExit("LOG_ONLY names a switch the translator no longer reads: " + ", ".join(stale))
    print("PASS: the %d switches the translation reads are all in the canonical cache_key (%d log only)" %
          (len(names) - len(LOG_ONLY), len(LOG_ONLY)))


if __name__ == "__main__":
    main()
