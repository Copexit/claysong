"""What the translator's stamp holds (translator_stamp, gpu/vk/vk_shader.cpp): the stamp drops every player's translated
programs when it moves, so it holds what can change a record and nothing else.

Checked here, from the source:
  - no sizeof of a type that a record does not hold as it lies: sizeof(Program) was one, and any member added to Program made
    every player prepare every shader again (#1510);
  - the C++ library's version for each of the three libraries;
  - the static_asserts over what is written as it lies are the ones kProgramCacheFormat was set for: a changed layout without a
    new format number read an old cache as the new layout;
  - every header of gpu/vk the stamped files include is either stamped or listed here with why it cannot change a record.

No compiler, Vulkan, GPU or game. python -I -B tests/test_translator_stamp_inputs.py
"""
from pathlib import Path
import hashlib
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
VK = ROOT / "gpu" / "vk"

# (the types a record holds as they lie)
WRITTEN_WHOLE = {"Shader::Info", "std::vector<uint32_t>"}

# (kProgramCacheFormat, and the SHA-256 of the static_asserts beside it, spaces and comments aside)
FORMAT = (4, "2f5b0c6609d8ee6605ceab2b7bdb73564b2f2440a3ace00257d105ffd4d4732d")

# (headers of gpu/vk, outside the stamped folders, that a stamped file includes: why a change there changes no record)
UNSTAMPED = {
    "flat_map.h": "a container: what is looked up in it, not what is emitted",
    "menu/sim_turf.h": "declarations; whether the turf pass runs is the setting's, carried by the program it is run for",
    "mesh_mode.h": "what translation takes of it goes into translator_stamp by value: dev's mesh facts, the record layout",
    "switches.h": "which switch names are gone, read by the stamp itself",
    "vk_api.h": "the host's interface (a menu, input or audio change moves it): what translation reads of it is stamped by value",
    "vk_draw.h": "declarations of the draw side, which takes programs and makes none",
    "vk_internal.h": "declarations; the device's facts translation reads are in translator_stamp by value",
    "vk_jobs.h": "the worker threads",
    "vk_menu.h": "declarations of the menu",
    "vk_new.h": "how a refused allocation ends",
    "vk_paths.h": "where files are",
    "vk_progcache.h": "the cache's reads and writes, under kProgramCacheFormat",
    "vk_program_hooks.h": "declarations; a mod's hook is mixed into its program's own key",
    "vk_shader_runtime.h": "declarations; what it defines (the seed's reading, variant matching in play, diagnostics) makes no record",
    "vk_shader.h": "the structs; what is written of them as it lies is under the static_asserts and kProgramCacheFormat",
}


def need(ok, why):
    if not ok:
        raise SystemExit("FAIL: " + why)


def code(text):
    return re.sub(r"//[^\n]*|/\*.*?\*/", "", text, flags=re.S)


def body(text, marker):
    need(text.count(marker) == 1, "expected one %r" % marker)
    at = text.index("{", text.index(marker)) + 1
    start, depth = at, 1
    while depth:
        depth += (text[at] == "{") - (text[at] == "}")
        at += 1
    return text[start:at]


def stamped_files():
    return ["vk_shader.cpp", "vk_bank.cpp", "vk_state.h"]


def asserts():
    cache = (VK / "vk_progcache.cpp").read_text(encoding="utf-8")
    start = cache.index("constexpr uint32_t kProgramCacheFormat")
    block = code(cache[start:cache.index("\nuint64_t program_cache_stamp", start)])
    number = int(re.search(r"kProgramCacheFormat = (\d+);", block).group(1))
    held = "".join("".join(a.split()) for a in re.findall(r"static_assert\(.*?;", block, re.S))
    return number, hashlib.sha256(held.encode()).hexdigest()


def includes():
    found = set()
    for name in stamped_files():
        for inc in re.findall(r'^#include "([^"]+)"', (VK / name).read_text(encoding="utf-8"), re.M):
            if (VK / inc).is_file() and inc not in stamped_files():
                found.add(inc)
    return found


def main():
    stamp = code(body((VK / "vk_shader.cpp").read_text(encoding="utf-8"), "uint64_t translator_stamp()"))
    types = {t for t in re.findall(r"sizeof\(([^()]+)\)", stamp) if "::" in t or t[0].isupper()}
    need(types <= WRITTEN_WHOLE, "translator_stamp() takes the size of %s, which no record holds as it lies" % sorted(types - WRITTEN_WHOLE))
    for macro in ("_LIBCPP_VERSION", "_MSVC_STL_VERSION", "_GLIBCXX_RELEASE"):
        need("(uint32_t)" + macro in stamp, "translator_stamp() does not hold " + macro)
    need("mesh_fallback_layout()" in stamp, "translator_stamp() does not hold the compute mesh path's record layout")
    now = asserts()
    need(now == FORMAT, "the static_asserts over what is written as it lies, or kProgramCacheFormat, changed: (%d, %r). A changed "
         "layout takes a new kProgramCacheFormat; then write both here" % now)
    found = includes()
    need(found <= set(UNSTAMPED), "a stamped file includes %s: stamp it (shader_stamp.rs FILES) or list it here with why a change "
         "there changes no record" % sorted(found - set(UNSTAMPED)))
    need(set(UNSTAMPED) <= found, "listed but no longer included: %s" % sorted(set(UNSTAMPED) - found))
    print("PASS: the translator's stamp holds what can change a record, and nothing only the running game reads")
    return 0


if __name__ == "__main__":
    sys.exit(main())
