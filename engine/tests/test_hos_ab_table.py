"""The vk_host table wires the keyboard policy (version 81, #2434: MkwVkHost's keyboard_counts, right after
game_settings_changed, version 77's), and tolerates a later append.

Reads the real `static const MkwVkHost vk_host` initializer and `MkwVkHost` declaration. No compiler or game required.
    python -I -B tests/test_hos_ab_table.py
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))   # (python -I leaves the check's own folder off the path)
from vk_host_members import host_members, host_table  # noqa: E402


def block(text, head):
    start = text.index(head)
    end = text.index('{', start) + 1
    depth = 1
    while depth:
        depth += (text[end] == '{') - (text[end] == '}')
        end += 1
    return text[start:end]


def check(api, backend, when=""):
    table = host_table(backend)
    if list(table.values()).count("hos_keyboard_counts") != 1 or table.get("keyboard_counts") != "hos_keyboard_counts":
        raise AssertionError("vk_host must set keyboard_counts, and it alone, to hos_keyboard_counts" + when)
    if "int (*keyboard_counts)(int key);" not in api:
        raise AssertionError("MkwVkHost must declare keyboard_counts" + when)
    if "keyboard_counts" not in host_members(api):
        raise AssertionError("vk_host sets keyboard_counts, which MkwVkHost lacks" + when)
    version = int(re.search(r"#define MKWVK_API_VERSION (\d+)", api).group(1))
    if version < 81:
        raise AssertionError("keyboard_counts requires MKWVK_API_VERSION 81 or later" + when)
    # (the struct keeps the version's members together, after the versions before them: tests/vk_host_members.py)
    host = re.sub(r"/\*.*?\*/", "", block(api, "typedef struct MkwVkHost {"), flags=re.S)
    if not re.search(r"\(\*game_settings_changed\)\(char \*out, size_t cap\);\s*int \(\*keyboard_counts\)\(int key\);", host):
        raise AssertionError("keyboard_counts must immediately follow game_settings_changed in MkwVkHost" + when)
    return table


def main():
    api = (ROOT / "gpu/vk/vk_api.h").read_text()
    backend = (ROOT / "host/rx_backend.c").read_text()
    check(api, backend)

    # a callback appended after the row (a later version) is allowed: the row is not required to stay last
    table = block(backend, "static const MkwVkHost vk_host = {")
    later = backend.replace(table, table[:-1] + "    .later_callback = host_later_callback,\n}")
    later_api = api.replace("} MkwVkHost;", "    void (*later_callback)(void);\n} MkwVkHost;")
    later_api = re.sub(r"(#define MKWVK_API_VERSION )(\d+)", lambda m: m[1] + str(int(m[2]) + 1), later_api)
    names = check(later_api, later, " (a later callback)")
    if names.get("later_callback") != "host_later_callback":
        raise AssertionError("the appended callback was not read")

    # miswirings are refused: the row's function replaced, set on another member, or its declaration changed or moved
    moved = api.replace("    int (*keyboard_counts)(int key);\n", "", 1).replace(
        "    void (*game_settings_changed)(", "    int (*keyboard_counts)(int key);\n    void (*game_settings_changed)(", 1)
    if "int (*keyboard_counts)(int key);\n    void (*game_settings_changed)(" not in moved:
        raise AssertionError("the declaration was not moved")
    for broken_api, broken_table, why in (
        (api, backend.replace(".keyboard_counts = hos_keyboard_counts,", ".keyboard_counts = wrong_callback,"),
         "a wrong callback"),
        (api, backend.replace(".turf_actor_position = game_turf_actor_position,", ".turf_actor_position = hos_keyboard_counts,"),
         "the callback on another member too"),
        (api.replace("int (*keyboard_counts)(int key);", "int (*keyboard_counts)(long key);"), backend,
         "a changed signature"),
        (api.replace("    int (*keyboard_counts)(int key);\n", ""), backend, "a row with no declaration"),
        (moved, backend, "a declaration moved before game_settings_changed"),
    ):
        if (broken_api, broken_table) == (api, backend):
            raise AssertionError("the miswiring was not made: " + why)
        try:
            check(broken_api, broken_table)
        except AssertionError:
            pass
        else:
            raise AssertionError("miswired table accepted: " + why)
    print("PASS: vk_host sets the keyboard callback and later interface versions may append fields")


if __name__ == "__main__":
    main()
