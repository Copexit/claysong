"""MkwVkHost's members (gpu/vk/vk_api.h) and what host/rx_backend.c's vk_host sets each to, and the other way round
MkwVkRenderer's members and the names gpu/vk/vk_replay.cpp's mkwvk_init sets, for the checks that pin where a version's
members are and what fills them. Standard library only.

    sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
    from vk_host_members import host_members, host_table, in_order, renderer_members, renderer_table

The rule the checks follow (vk_api.h's MKWVK_API_VERSION note): a version's members go in together, after the versions
before them; since version 54 each version's are appended last. So a check names a version's members and the versions'
that came right after it, and asks that they are there together in that order (in_order) in MkwVkHost; never that they
are last, which the next version's members change. vk_host sets each member by name (.member = function), so
host_table is the member-to-function mapping, and a check asks that each member it names is set to its function.
MkwVkRenderer follows the same rule; the renderer sets its members by name too (t.member = ...), so renderer_table is
the set of names set, and a check asks that each of a version's members is in it.
"""
import re

__all__ = ["host_members", "host_table", "host_sets", "renderer_members", "renderer_table", "in_order", "api_version"]


def host_members(api):
    """MkwVkHost's function members in order, from vk_api.h's text"""
    host = api[api.index("typedef struct MkwVkHost {"):api.index("} MkwVkHost;")]
    return re.findall(r"\(\*(\w+)\)", host)


def host_table(backend, windows=True):
    """{member: function} of host/rx_backend.c's vk_host, from its text (comments left out), in its order: what it sets
    on Windows (an #ifdef _WIN32's first branch), or with windows=False on the other systems (its #else)"""
    start = backend.index("static const MkwVkHost vk_host = {")
    table = re.sub(r"/\*.*?\*/", "", backend[start:backend.index("};", start)], flags=re.S)
    table = re.sub(r"#ifdef _WIN32\s*\n(.*?)#else\s*\n(.*?)#endif", lambda m: m.group(1 if windows else 2), table, flags=re.S)
    out = {}
    for member, function in re.findall(r"^\s*\.(\w+)\s*=\s*(\w+)\s*,", table, flags=re.M):
        if member in out:
            raise SystemExit("host/rx_backend.c: vk_host sets .%s twice" % member)
        out[member] = function
    return out


def host_sets(table, pairs):
    """The (member, function) pairs of `pairs` vk_host does not set so (host_table's table): none when all are"""
    return [(m, f, table.get(m)) for m, f in pairs if table.get(m) != f]


def renderer_members(api):
    """MkwVkRenderer's function members in order, from vk_api.h's text"""
    table = api[api.index("typedef struct MkwVkRenderer {"):api.index("} MkwVkRenderer;")]
    return re.findall(r"\(\*(\w+)\)", table)


def renderer_table(replay):
    """The MkwVkRenderer members gpu/vk/vk_replay.cpp's mkwvk_init sets (t.member = ...), from its text"""
    return set(re.findall(r"^\s*t\.(\w+)\s*=", replay, flags=re.M))


def in_order(names, run):
    """Whether run is in names together, in its order (one place, nothing between)"""
    n = len(run)
    return any(names[i:i + n] == run for i in range(len(names) - n + 1))


def api_version(api):
    """MKWVK_API_VERSION"""
    return int(re.search(r"#define MKWVK_API_VERSION (\d+)", api).group(1))
