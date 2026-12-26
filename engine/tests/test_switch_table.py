"""The switch table (gpu/vk/switches.def, switches.h) against the source, and its report of what a run set.

Every RX_, HOS_ and CLAYSONG_ name the source reads from the environment has a row, every row is read somewhere, and a removed name (GONE)
is read nowhere: a switch added without a row, a row left behind by a deleted read and a removal that left a read all
fail here. A read is a whole string literal "RX_...", "HOS_..." or "CLAYSONG_..." in code under gpu/, host/ or game/ (not in a comment, not part of a
longer string), the like in the game's Rust (game/**/*.rs, outside its tests and host-sys's fake host), and a system mod's mod.toml
switches: the reads go through getenv, env_on and helpers that are handed the name, so the literal is what they
share. A name the builder (builder/crates/build-compile) hands a C file as a macro (-DNAME="RX_...") is a read too, and
so is a row's name in the builder's code that gives the game its environment (build-core, build-driver: the file of
switches, the sandbox's own switches), which needs no row of its own there. PREFIXES are the literals that are no switch themselves: the start of a family, matched against the names the
environment holds.

Then switches.h itself, compiled alone: find() on the sorted table, and report() on made-up environments (a switch set,
a removed one, a name that is none, nothing set).

    python -I -B tests/test_switch_table.py [--cxx g++]
"""
import argparse
import re
import subprocess
import sys
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]
VK = ROOT / "gpu" / "vk"
KINDS = ("diag", "tune", "kill", "attempt", "hw", "player")
TYPES = ("bool", "int", "float", "string", "enum")
# (literals that start a family of switches and are matched against the environment's names, not read themselves:
#  the program cache's stamp in gpu/vk/vk_shader.cpp hashes every set switch that begins with one, and
#  build_core::env_own's OWN_PREFIX names those only the real environment sets)
PREFIXES = {
    "CLAYSONG_SANDBOX_", "RX_VK_FOLLOW", "RX_VK_FP16_", "RX_VK_GP_", "RX_VK_MARKERS", "RX_VK_MESH", "RX_VK_MMA",
    "RX_VK_NAN", "RX_VK_NATIVE", "RX_VK_NETWORK", "RX_VK_VPC_", "RX_VK_W69_", "RX_VK_W72_", "RX_VK_W73_",
    "RX_VK_W74_", "RX_VK_W75_", "RX_VK_W76_", "RX_VK_W78_", "RX_VK_W90_", "RX_VK_W91_", "RX_VK_W92_", "RX_VK_W93_",
}
SKIP_DIRS = {"third_party", "tests", "build-linux", "build-windows"}

ROW = re.compile(r'^SW\(((?:RX|HOS|CLAYSONG)_[A-Z0-9_]+), (\w+), (\w+), "((?:[^"\\]|\\.)*)", "((?:[^"\\]|\\.)*)"\)$')
SETTING = re.compile(r'^SETTING\(((?:RX|HOS|CLAYSONG)_[A-Z0-9_]+), "(system/[a-z0-9-]+):([a-z0-9_:]+)"\)$')
GONE = re.compile(r'^GONE\(((?:RX|HOS|CLAYSONG)_[A-Z0-9_]+), "(\d{4}-\d{2}-\d{2})", "((?:[^"\\]|\\.)*)"\)$')
SWITCH_NAME = re.compile(r'(?:RX|HOS|CLAYSONG)_[A-Z0-9_]+')
LITERAL = re.compile(r'"((?:RX|HOS|CLAYSONG)_[A-Z0-9_]+)"')
BUILD_DEFINE = re.compile(r'-D[A-Z0-9_]+=\\"((?:RX|HOS|CLAYSONG)_[A-Z0-9_]+)\\"')   # (in a Rust string: -DNAME=\"RX_...\")


def code_of(line):
    """The line up to a // comment that is not inside a string"""
    quoted, i = False, 0
    while i < len(line):
        c = line[i]
        if c == '"' and (i == 0 or line[i - 1] != "\\"):
            quoted = not quoted
        elif not quoted and line.startswith("//", i):
            return line[:i]
        i += 1
    return line


def table():
    rows, gone, bad = [], [], []
    table.settings = []
    for n, line in enumerate((VK / "switches.def").read_text(encoding="utf-8").splitlines(), 1):
        line = line.strip()
        if not line or line.startswith("//"):
            continue
        m = ROW.match(line)
        if m:
            rows.append(m.groups())
            continue
        m = GONE.match(line)
        if m:
            gone.append(m.groups())
            continue
        m = SETTING.match(line)
        if m:
            table.settings.append(m.groups())
            continue
        bad.append("switches.def:%d is neither SW(name, kind, type, \"unset\", \"summary\"), GONE(name, \"date\", \"became\") nor "
                   "SETTING(name, \"mod:key\")" % n)
    return rows, gone, bad


def switch_settings():
    """{switch name: [(mod id, key), ...]} of the system mods' settings that a switch sets (a setting's "switch")"""
    found = {}
    for toml in sorted((ROOT / "game" / "mods").glob("*/mod.toml")):
        text = toml.read_text(encoding="utf-8")
        mid = re.search(r'^id = "([^"]+)"', text, re.M).group(1)
        for block in text.split("[[settings]]")[1:]:
            sw = re.search(r'^switch = "([^"]+)"', block, re.M)
            if sw:
                key = re.search(r'^id = "([^"]+)"', block, re.M).group(1)
                found.setdefault(sw.group(1), []).append((mid, key))
    return found


def literals():
    """{name: ["file:line", ...]} of the whole "RX_...", "HOS_..." and "CLAYSONG_..." literals in code"""
    found = {}
    for base in ("gpu", "host", "game"):
        for path in sorted((ROOT / base).rglob("*")):
            if path.suffix not in (".c", ".cpp", ".h", ".inc") or SKIP_DIRS & set(path.relative_to(ROOT).parts):
                continue
            for n, line in enumerate(path.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
                if '"RX_' not in line and '"HOS_' not in line and '"CLAYSONG_' not in line:
                    continue
                if line.lstrip().startswith(("//", "*", "/*")):
                    continue
                for m in LITERAL.finditer(code_of(line)):
                    found.setdefault(m.group(1), []).append("%s:%d" % (path.relative_to(ROOT).as_posix(), n))
    # (the game's Rust: a whole literal in code, not in a comment and not in a test module (a file's code from its first
    #  column-0 #[cfg(test)] over a mod on, or a tests.rs); the schema crate, the site tables' reader (site-table, which
    #  reads the tables' keys) and build scripts hold names as data, not reads)
    for path in sorted((ROOT / "game").rglob("*.rs")):
        rel = path.relative_to(ROOT)
        if SKIP_DIRS & set(rel.parts) or path.name in ("build.rs", "tests.rs") or rel.parts[:3] in (("game", "crates", "schema"), ("game", "crates", "site-table")) or rel.parts[:2] == ("game", "tools"):
            continue
        lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
        for n, line in enumerate(lines, 1):
            if line.startswith("#[cfg(test)]") and n < len(lines) and lines[n].startswith("mod "):
                break
            if line.lstrip().startswith("//"):
                continue
            # (a line host-sys's fake feature alone compiles, the tests' stand-in for the host: CLAYSONG_FAKE_ASPECT, the
            #  shape a test's host started at, is the tests', no switch of a run)
            if n >= 2 and lines[n - 2].strip() == '#[cfg(feature = "fake")]':
                continue
            for m in LITERAL.finditer(code_of(line)):
                found.setdefault(m.group(1), []).append("%s:%d" % (rel.as_posix(), n))
    # (a name the build hands a C file as a macro is read there: -DPGO_ENV="RX_VK_PGO_FILE" for the renderer's copy of
    #  host/pgo_rt.c, whose getenv(PGO_ENV) holds no literal of its own)
    for path in sorted((ROOT / "builder" / "crates" / "build-compile" / "src").rglob("*.rs")):
        for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            for m in BUILD_DEFINE.finditer(line.split("//")[0]):
                found.setdefault(m.group(1), []).append("%s:%d" % (path.relative_to(ROOT).as_posix(), n))
    return found


def builder_literals():
    """{name: ["file:line", ...]} of the same literals in the builder's code that hands the game its environment
    (build-core, build-driver: the file of switches' lines, build_core::game_env; the sandbox's own and the path names a
    file never sets, build_core::env_own), outside its tests. A read of a row's switch, never a name that needs a row: the
    builder has variables of its own"""
    found = {}
    for crate in ("build-core", "build-driver"):
        for path in sorted((ROOT / "builder" / "crates" / crate / "src").rglob("*.rs")):
            if path.name == "tests.rs" or "tests" in path.relative_to(ROOT).parts:
                continue
            lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
            for n, line in enumerate(lines, 1):
                if line.startswith("#[cfg(test)]") and n < len(lines) and lines[n].startswith("mod "):
                    break
                if line.lstrip().startswith("//"):
                    continue
                for m in LITERAL.finditer(code_of(line)):
                    found.setdefault(m.group(1), []).append("%s:%d" % (path.relative_to(ROOT).as_posix(), n))
    return found


FIXTURE = r"""
#include <cstdio>
#include <string>
#include <vector>
#include "switches.h"
using namespace mkwvk::switches;
static int bad;
static void need(bool ok, const char* what) { if (!ok) bad++, std::printf("FAIL: %s\n", what); }
static std::vector<std::string> run(std::vector<const char*> env, int* n_set) {
    env.push_back(nullptr);
    std::vector<std::string> lines;
    *n_set = report(env.data(), [&](const char* line) { lines.push_back(line); });
    return lines;
}
int main() {
    for (size_t i = 0; i < row_count; i++) need(find(rows[i].name) == &rows[i], rows[i].name);
    need(!find("RX_VK_NO_SUCH_SWITCH") && !find("") && !find("RX_"), "a name the table lacks is found");
    need(ours("RX_VK_X", 7) && !ours("RX_", 3) && ours("HOS_X", 5) && !ours("HOS_", 4) && !ours("CLAYSONG_X", 10) && !ours("PATH", 4), "ours()");
    need(listed_family("CLAYSONG_X", 10) && listed_family("HOS_X", 5) && !listed_family("PATH", 4), "listed_family()");
    int n_set = -1;
    auto lines = run({"PATH=/usr/bin", "CLAYSONG_NOT_THE_GAMES=1", "RXVK=1", "HOSTNAME=pc"}, &n_set);
    need(lines.size() == 1 && lines[0] == "vk: switches set: none" && n_set == 0, "nothing set");
    const std::string first = rows[0].name, kind = kind_name(rows[0].kind);
    const std::string a = first + "=1", b = "RX_VK_NO_SUCH_SWITCH=1", c = first + "=" + std::string(60, 'x');
    lines = run({"PATH=/usr/bin", a.c_str(), b.c_str()}, &n_set);
    need(n_set == 1 && lines.size() == 1, "a switch and a stranger: one line (the stranger is the builder's to say)");
    need(lines.size() == 1 && lines[0] == "vk: switches set (1): " + first + "=1 (" + kind + ")", "the set line");
    lines = run({c.c_str()}, &n_set);
    need(lines.size() == 1 && lines[0] == "vk: switches set (1): " + first + "=" + std::string(45, 'x') + "... (" + kind + ")",
         "a long value is cut at 48");
    const std::string d = first + "=/home/someone/out.csv", w = first + "=C:\\Users\\someone\\out.csv";
    lines = run({d.c_str()}, &n_set);
    need(lines.size() == 1 && lines[0] == "vk: switches set (1): " + first + "=<a path> (" + kind + ")", "a path is not said");
    lines = run({w.c_str()}, &n_set);
    need(lines.size() == 1 && lines[0] == "vk: switches set (1): " + first + "=<a path> (" + kind + ")", "a Windows path is not said");
    if (settings[0].name) {
        const std::string s = std::string(settings[0].name) + "=1";
        lines = run({s.c_str()}, &n_set);
        need(n_set == 1 && lines.size() == 1 && lines[0] == "vk: switches set (1): " + s + " (sets " + settings[0].setting + ")",
             "a switch that sets a setting");
        need(find_setting(settings[0].name) == &settings[0] && !find_setting("RX_VK_NO_SUCH_SWITCH"), "find_setting()");
    }
    if (gone[0].name) {
        const std::string g = std::string(gone[0].name) + "=1";
        lines = run({g.c_str()}, &n_set);
        need(n_set == 0 && lines.size() == 1 && lines[0] == "vk: switches set: none",
             "a removed switch is not counted as set, nor said here (the builder says it)");
    }
    std::printf("%zu rows\n", row_count);
    return bad ? 1 : 0;
}
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()
    rows, gone, bad = table()
    names = [r[0] for r in rows]
    if names != sorted(names):
        at = next(i for i in range(1, len(names)) if names[i - 1] > names[i])
        bad.append("switches.def is not sorted by name: %s comes after %s" % (names[at], names[at - 1]))
    for name in sorted(set(n for n in names if names.count(n) > 1)):
        bad.append("%s has two rows" % name)
    for name, kind, typ, unset, summary in rows:
        if kind not in KINDS:
            bad.append("%s: kind %s is none of %s" % (name, kind, ", ".join(KINDS)))
        if typ not in TYPES:
            bad.append("%s: type %s is none of %s" % (name, typ, ", ".join(TYPES)))
        if not unset.strip() or not summary.strip():
            bad.append("%s: what it does unset and what setting it does must both be said" % name)
    gone_names = [g[0] for g in gone]
    for name in gone_names:
        if name in names:
            bad.append("%s is both a switch and a removed one" % name)
    # (a switch that sets a setting: its row and its setting's "switch" name each other, one setting each, and nothing
    #  reads it where it is used: the game reads it for the setting)
    set_rows = {s[0]: (s[1], s[2]) for s in table.settings}
    set_names = [s[0] for s in table.settings]
    declared = switch_settings()
    for name in sorted({n for n in set_names if set_names.count(n) > 1}):
        bad.append("%s has two SETTING rows" % name)
    for name, (mid, key) in sorted(set_rows.items()):
        if name in names or name in gone_names:
            bad.append("%s is a SETTING row and a switch or a removed one" % name)
        if declared.get(name) != [(mid, key)]:
            bad.append("SETTING(%s, \"%s:%s\"): the system mods' settings with \"switch = \\\"%s\\\"\" are %s" % (
                name, mid, key, name, declared.get(name, "none")))
    for name in sorted(declared):
        if name not in set_rows:
            bad.append("%s sets %s (its \"switch\") and has no SETTING row in switches.def" % (name, declared[name]))
    for name in sorted({n for n in gone_names if gone_names.count(n) > 1}):
        bad.append("%s is removed twice (two GONE rows)" % name)
    read = literals()
    for name in sorted(read):
        if name in PREFIXES:
            continue
        if name in gone_names:
            bad.append("%s was removed (GONE) and is still read: %s" % (name, ", ".join(read[name][:4])))
        elif name in set_rows:
            bad.append("%s sets a setting (SETTING) and is still read: %s: read the setting" % (name, ", ".join(read[name][:4])))
        elif name not in names:
            bad.append("%s is read (%s) and has no row in gpu/vk/switches.def" % (name, ", ".join(read[name][:4])))
    by_builder = builder_literals()
    for name in names:
        if name not in read and name not in by_builder:
            bad.append("%s has a row and nothing reads it: delete the row, or make it GONE(...) if players set it" % name)
    for name in sorted(PREFIXES):
        if name not in read and name not in by_builder:
            bad.append("the test's PREFIXES names %s, which the source no longer has" % name)
        if name in names:
            bad.append("%s is in the test's PREFIXES and has a row: it is one or the other" % name)
    main_cpp = (VK / "vk_main.cpp").read_text(encoding="utf-8")
    if "switches::report(env," not in main_cpp[main_cpp.index("int start(void* hwnd) {"):]:
        bad.append("vk_main.cpp's start() does not say which switches the run has set (switches::report)")
    if bad:
        raise SystemExit("FAIL: the switch table and the source disagree:\n  " + "\n  ".join(bad))
    with tempfile.TemporaryDirectory(prefix="switch-table-") as tmp:
        tmp = Path(tmp)
        cpp, exe = tmp / "fixture.cpp", tmp / ("fixture.exe" if sys.platform == "win32" else "fixture")
        cpp.write_text(FIXTURE, encoding="utf-8")
        r = subprocess.run([args.cxx, "-std=c++20", "-O1", "-Wall", "-Werror", "-I" + str(VK), str(cpp), "-o", str(exe)],
                           capture_output=True, text=True)
        if r.returncode:
            raise SystemExit("FAIL: switches.h does not compile alone:\n" + r.stdout + r.stderr)
        r = subprocess.run([str(exe)], capture_output=True, text=True)
        print(r.stdout, end="")
        if r.returncode:
            raise SystemExit("FAIL: switches.h's find() or report()")
    kinds = {k: sum(1 for r in rows if r[1] == k) for k in KINDS}
    print("ok: %d switches (%s), %d setting a setting, %d removed, %d names read" % (
        len(rows), ", ".join("%s %d" % kv for kv in kinds.items()), len(set_rows), len(gone), len(read)))


if __name__ == "__main__":
    main()
