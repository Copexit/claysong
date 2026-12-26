"""The hook site tables (game/sites/sites.toml and the built-in mods' game/mods/<name>/sites.toml, each site with its
place in each supported build, its builds.<id> entry) as the site tests read them, and the checks a feature's hook
sites (docs/dev/reference/hooks.md) make of them, game-free.
Standard library only. The builder's own reader and its every rule of the format are game/crates/site-table; here a site
is only what a check needs of it: its name, form and place. Its hook as the lifted code runs it is tests/sitehooks.py's
(the real lowering, through longshot-builder dev site-hooks).

    sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
    from sitecheck import site

load(build): the build's sites (each row with its entry for the build over it, in the rows' order), None for a build no
site of the core's names; host_sites(), engine_sites(), engine_callback(ident), host_values(): what the host gives the
sites, read from the rows (a flag and a slot for each row that is not a rule, its engine callback, `engine`) and the core's
[[value]]s. site(name, function, at, offset=None, can_return=False): the supported build's site of that name, at that
place and of that form, with its host slot; the Site. slot(x, on=1): C defining the site's flag (on or off) and its
slot, holding the engine's callback its row names (a fixture defines the callback before it); engine_fn(x): that
callback's name. run(cc, code): a fixture's C with hooks in it, compiled with cc and the hooks' object, run: its output.
(callback(), hooked(), looks() and hands() cut the host's C callbacks from host/render_sites.c; they went with it: those
callbacks are Rust now, game/crates/game-core/src/render.rs, tested there.)

A failed check stops with SystemExit("FAIL: ...").
"""
import re
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(Path(__file__).resolve().parent))
import sitehooks  # noqa: E402
from compiler_command import parse_compiler  # noqa: E402

BUILD = sitehooks.BUILD   # (the supported dump's build: the one table)
DEFS = ROOT / "game" / "sites" / "sites.toml"   # (each site's row: its definition and its builds.<id> entries)

__all__ = ["BUILD", "ROOT", "check", "site", "slot", "engine_fn", "load", "host_sites", "engine_sites", "engine_callback",
           "host_values", "ident", "Site", "run"]


WORD = re.compile(r"^(?:(?P<nibbles>[0-9a-f?]{8})|(?P<value>[0-9a-f]{8})/(?P<mask>[0-9a-f]{8}))$")


def parse_signature(text):
    """A signature's text (instruction words as 8 hex digits, ? a masked nibble, value/mask masked bits): ((value, mask),
    ...)"""
    out = []
    for w in text.lower().split():
        m = WORD.match(w)
        if not m:
            raise ValueError("%r is not a signature's word" % w)
        if m.group("nibbles"):
            n = m.group("nibbles")
            out.append((int(n.replace("?", "0"), 16), int("".join("0" if ch == "?" else "f" for ch in n), 16)))
        else:
            out.append((int(m.group("value"), 16), int(m.group("mask"), 16)))
    return tuple(out)


class Anchor:
    """A site's point found by what is there (docs/dev/reference/hooks.md#anchors): kind (words, call, vcall or string),
    words and at (words), target (call, vcall, string), start and end (from and to: a site's name, or an Anchor), ordinal,
    of (with ordinal: how many matches the slice must hold), shift"""
    KINDS = ("words", "call", "vcall", "string")

    def __init__(self, raw):
        self.kind = next(k for k in self.KINDS if k in raw)
        self.words = parse_signature(raw["words"]) if self.kind == "words" else None
        self.at = raw.get("at", 0)
        self.target = None if self.kind == "words" else raw[self.kind]
        self.start, self.end = (raw.get(k) if not isinstance(raw.get(k), dict) else Anchor(raw[k]) for k in ("from", "to"))
        self.ordinal, self.of, self.shift = raw.get("ordinal"), raw.get("of"), raw.get("shift", 0)

    def describe(self):
        return "%s %r%s%s" % (self.kind, self.words if self.kind == "words" else self.target,
                              "" if self.ordinal is None else " (number %d%s)" % (
                                  self.ordinal, "" if self.of is None else " of %d" % self.of),
                              ", %+d instructions" % self.shift if self.shift else "")


def ident(name):
    """A site's C identifier: its name with each dot an underscore (hos_site_on_<ident>, hos_site_fn_<ident>)"""
    return name.replace(".", "_")


class Site:
    """One site of a build: its row with its entry for the build over it"""
    __slots__ = ("name", "kind", "doc", "function", "at", "offset", "signature", "signature_offset", "shape", "thread",
                 "args", "returns", "module", "vtable", "slot", "can_return", "rule", "value", "to", "guards", "inside",
                 "point", "fingerprint", "require")

    def __init__(self, raw):
        self.name, self.kind, self.doc = raw["name"], raw.get("kind", "code"), raw.get("doc")
        self.function, self.at = raw.get("function"), raw.get("at", "entry")
        self.offset = raw.get("offset", 0 if "point" not in raw else None)
        sig = raw.get("signature")
        self.signature = parse_signature(sig) if sig is not None else None
        self.guards = tuple((g["offset"], parse_signature(g["signature"])) for g in raw.get("guards", ()))
        self.signature_offset = raw.get("signature_offset", 0)
        self.shape, self.thread = raw.get("shape"), raw.get("thread")
        self.args, self.returns, self.module = tuple(raw.get("args", ())), raw.get("returns", "void"), raw.get("module", "main")
        self.vtable, self.slot = raw.get("vtable"), raw.get("slot")
        self.can_return, self.rule, self.value = bool(raw.get("can_return", False)), raw.get("rule"), raw.get("value")
        self.to, self.inside, self.fingerprint = raw.get("to"), raw.get("within"), raw.get("fingerprint")
        self.point = Anchor(raw["point"]) if "point" in raw else None
        self.require = raw.get("require", True)

    @property
    def ident(self):
        return ident(self.name)

    def __repr__(self):
        return "Site(%s)" % self.name


def _sites(path):
    with open(path, "rb") as f:
        return tomllib.load(f).get("site", [])


def definitions(path=DEFS):
    """[raw row, ...] in the file's order; for the core's file, then each built-in mod's own
    (game/mods/<name>/sites.toml, by folder name), as the lifter reads them (game/crates/site-table Tables::folders)"""
    out = _sites(path)
    if Path(path) == DEFS:
        for own in sorted((ROOT / "game" / "mods").glob("*/sites.toml")):
            out += _sites(own)
    return out


def entry(row, build_id):
    """The row's builds entry for the build (its key a prefix of the build's id), or None"""
    return next((e for k, e in row.get("builds", {}).items() if build_id.startswith(k)), None)


def load(build_id, defs=DEFS):
    """The build's sites, in the rows' order (the order of several hooks at one instruction); None when no site of the
    core's names the build. A required site with no entry for a build the core names raises ValueError (the lifter
    would find one with a signature in any other build: not these checks')"""
    build_id = (build_id or "").lower()[:40]
    rows = definitions(defs)
    if not build_id or not any(entry(r, build_id) is not None for r in _sites(defs)):
        return None
    out = []
    for r in rows:
        e = entry(r, build_id)
        if e is None:
            if r.get("require", True):
                raise ValueError("%s: %s is required and has no entry for %s" % (defs, r["name"], build_id))
            continue
        merged = {k: v for k, v in r.items() if k != "builds"}
        merged.update({("function" if k == "fn" else k): v for k, v in e.items()})
        out.append(Site(merged))
    return out


def site_lines(path=DEFS):
    """[(ident, name, engine callback or None)] of the sites the host gives a flag and a slot: every row that is not a
    rule, in the rows' order (definitions())"""
    return [(ident(r["name"]), r["name"], r.get("engine")) for r in definitions(path) if "rule" not in r]


def host_sites(path=DEFS):
    """{ident: name} of the sites the host gives a flag and a slot"""
    return {i: n for i, n, _ in site_lines(path)}


def engine_sites(path=DEFS):
    """The names of the sites the engine's own features own (the rows with engine)"""
    return {n for _, n, fn in site_lines(path) if fn}


def engine_callback(ident, path=DEFS):
    """The engine's callback the row of the site of this identifier names, or None"""
    return next((fn for i, _, fn in site_lines(path) if i == ident and fn), None)


def host_values(path=DEFS):
    """{name: (ident, C type, symbol)} of the values the host gives the rules (the core's [[value]]s)"""
    with open(path, "rb") as f:
        return {v["name"]: (ident(v["name"]), v["type"], v["symbol"]) for v in tomllib.load(f).get("value", [])}


def check(cond, what):
    if not cond:
        raise SystemExit("FAIL: " + what)


def site(name, function, at="entry", offset=None, can_return=False):
    x = {s.name: s for s in load(BUILD)}.get(name)
    check(x is not None, "the table has no site %s" % name)
    check((x.function, x.at) == (function, at), "%s is not at %s's %s (%s, %s)" % (name, function, at, x.function, x.at))
    check(offset is None or x.offset == offset, "%s is not at %s+%#x" % (name, function, offset or 0))
    check(bool(x.can_return) == bool(can_return), "%s %s return from the function" % (name, "cannot" if can_return else "can"))
    if not x.rule:
        check(host_sites().get(x.ident) == name, "the host has no slot for %s" % name)
    return x


def engine_fn(x):
    fn = engine_callback(x.ident)
    check(fn is not None, "%s's row names no engine callback (engine = ...)" % x.name)
    return fn


def slot(x, on=1):
    return ("volatile uint8_t hos_site_on_%s = %d;\nint (*volatile hos_site_fn_%s)(Ctx *) = %s;\n"
            % (x.ident, on, x.ident, engine_fn(x)))


def run(cc, code, prefix="site-fixture-"):
    """code (a fixture's C, its hooks sitehooks.line's) compiled with cc and the hooks' object (sitehooks.objects), and
    run: its standard output. A fixture that does not build, or that exits non-zero, stops the check"""
    with tempfile.TemporaryDirectory(prefix=prefix) as tmp:
        src, exe = Path(tmp) / "fixture.c", Path(tmp) / "fixture.exe"
        src.write_text(code, encoding="utf-8")
        made = subprocess.run([*parse_compiler(cc), "-std=gnu11", "-Wall", "-Wextra", "-Werror", "-Wno-unused-label", str(src),
                               *sitehooks.objects(tmp, code), "-o", str(exe)], capture_output=True, text=True)
        check(made.returncode == 0, "the fixture does not build:\n" + made.stderr)
        ran = subprocess.run([str(exe)], capture_output=True, text=True)
        check(ran.returncode == 0, "the fixture failed:\n" + ran.stdout + ran.stderr)
        return ran.stdout
