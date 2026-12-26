"""Reverse-engineering tools for finding hook sites (docs/dev/reference/reverse-engineering.md): a queryable index of the
game's code built from the lift's own discovery, a differential function-hit trace and a write-watch over windows marked
through the control bridge. Python's standard library only.

    python -I scripts/re.py index --image <work>/image [--work <work>] [--builder <exe>]
    python -I scripts/re.py fn F | callers F | callees F [--depth N] | xrefs ADDR | strings TEXT [--regex]
    python -I scripts/re.py const VALUE | float VALUE | vtable ADDR | vslot F | vcalls SLOT | path A B [--depth N]
    python -I scripts/re.py dis F | ir F
    python -I scripts/re.py trace start|stop NAME --run <run folder>; trace hits NAME; trace diff A B [--top N]
    python -I scripts/re.py watch start ADDR SIZE --run <run>; watch stop NAME --run <run>; watch show NAME

F is a function: `f_80123450`, `0x80123450`, `80123450` or an exported symbol's name. Every command takes `--json`
(one JSON document on stdout) and `--db FILE` (default: the index built last). Everything these tools write is made
from the game and stays on this PC: the index and the runs' files go under ~/.cache/claysong-dev/re (XDG_CACHE_HOME),
never into the repository.
"""
import argparse
import json
import os
import re
import shutil
import signal
import sqlite3
import struct
import subprocess
import sys
from collections import deque
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent


def data_root():
    base = os.environ.get("XDG_CACHE_HOME") or os.path.join(os.path.expanduser("~"), ".cache")
    return Path(base) / "claysong-dev" / "re"


class Failed(Exception):
    pass


# ---- the index ------------------------------------------------------------------------------------------------------

SCHEMA = """
CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT);
CREATE TABLE functions(entry INTEGER PRIMARY KEY, insns INTEGER, labels INTEGER, module TEXT, runs TEXT);
CREATE TABLE calls(caller INTEGER, pc INTEGER, kind TEXT, target INTEGER, slot INTEGER);
CREATE TABLE refs(fn INTEGER, pc INTEGER, kind TEXT, target INTEGER);
CREATE TABLE consts(fn INTEGER, pc INTEGER, kind TEXT, value INTEGER);
CREATE TABLE strings(addr INTEGER PRIMARY KEY, text TEXT);
CREATE TABLE pointers(addr INTEGER, fn INTEGER, tbl INTEGER, slot INTEGER);
CREATE TABLE symbols(addr INTEGER, name TEXT);
CREATE TABLE stores(fn INTEGER, pc INTEGER, slots INTEGER);
"""
INDEXES = """
CREATE INDEX calls_target ON calls(target);
CREATE INDEX calls_caller ON calls(caller);
CREATE INDEX calls_slot ON calls(slot) WHERE kind = 'vcall';
CREATE INDEX refs_target ON refs(target);
CREATE INDEX refs_fn ON refs(fn);
CREATE INDEX consts_value ON consts(value);
CREATE INDEX pointers_fn ON pointers(fn);
CREATE INDEX pointers_tbl ON pointers(tbl);
CREATE INDEX symbols_name ON symbols(name);
CREATE INDEX symbols_addr ON symbols(addr);
CREATE INDEX stores_fn ON stores(fn, pc);
"""
# (each file's columns: h hex, i decimal, s text, j a JSON string; a hex value past 2^63 is kept as SQLite's signed 64)
FILES = {
    "functions": "hiisx",
    "calls": "hhshh",
    "refs": "hhsh",
    "consts": "hhsh",
    "strings": "hj",
    "pointers": "hhhh",
    "symbols": "hs",
    "stores": "hhi",
}


def s64(v):
    return v - (1 << 64) if v >= 1 << 63 else v


def u64(v):
    return v + (1 << 64) if v < 0 else v


def rows(path, kinds):
    with open(path, encoding="utf-8") as f:
        for line in f:
            cols = line.rstrip("\n").split("\t")
            out = []
            for k, c in zip(kinds, cols):
                if k == "h":
                    out.append(s64(int(c, 16)))
                elif k == "i":
                    out.append(int(c))
                elif k == "j":
                    out.append(json.loads(c))
                else:
                    out.append(c)
            yield out


def load(facts, db_path, meta):
    """The facts' files (`longshot-builder dev facts`) in `facts` loaded into a new SQLite file at `db_path`."""
    db_path = Path(db_path)
    db_path.parent.mkdir(parents=True, exist_ok=True)
    tmp = db_path.with_suffix(".tmp")
    if tmp.exists():
        tmp.unlink()
    db = sqlite3.connect(tmp)
    db.executescript(SCHEMA)
    for table, kinds in FILES.items():
        n = len(kinds)
        marks = ",".join("?" * n)
        db.executemany(f"INSERT INTO {table} VALUES ({marks})", rows(Path(facts) / f"{table}.tsv", kinds))
    db.executemany("INSERT INTO meta VALUES (?, ?)", sorted(meta.items()))
    db.executescript(INDEXES)
    db.commit()
    db.close()
    os.replace(tmp, db_path)
    return db_path


def build_id(image):
    """The main module's build id, from the image's image.json"""
    info = json.loads((Path(image) / "image.json").read_text(encoding="utf-8"))
    for m in info.get("modules", []):
        if m.get("name") == "main":
            return m.get("build_id", "unknown")
    return "unknown"


def find_builder(given):
    for b in [given, os.environ.get("CLAYSONG_RE_BUILDER"), shutil.which("longshot-builder")]:
        if b and Path(b).is_file():
            return str(b)
    raise Failed("no longshot-builder: give --builder <exe> (or CLAYSONG_RE_BUILDER), such as this checkout's "
                 "`cargo build -p longshot-builder` output")


def default_db():
    current = data_root() / "current"
    if current.is_file():
        return Path(current.read_text(encoding="utf-8").strip())
    raise Failed("no index yet: `re.py index --image <work>/image` first, or --db <file>")


class Index:
    def __init__(self, path):
        if not Path(path).is_file():
            raise Failed(f"{path}: no index there")
        self.db = sqlite3.connect(f"file:{path}?mode=ro", uri=True)
        self.meta = dict(self.db.execute("SELECT key, value FROM meta"))
        self._names = None

    def q(self, sql, *args):
        return self.db.execute(sql, args).fetchall()

    def name(self, addr):
        """A function's or a datum's name: its export's, else f_<addr>"""
        r = self.q("SELECT name FROM symbols WHERE addr = ? LIMIT 1", s64(addr))
        return r[0][0] if r else f"f_{addr:08x}"

    def function(self, text):
        """The entry `text` names (f_, 0x, bare hex, or an export), checked against the index"""
        t = str(text)
        sym = self.q("SELECT addr FROM symbols WHERE name = ?", t) if not t.startswith(("f_", "0x")) else []
        m = None if sym else re.fullmatch(r"(?:f_|0x)?([0-9a-fA-F]{1,16})", t)
        if sym:
            a = u64(sym[0][0])
        elif m:
            a = int(m.group(1), 16)
        else:
            r = self.q("SELECT addr FROM symbols WHERE name = ?", t)
            if not r:
                raise Failed(f"{t}: no function or export of that name")
            a = u64(r[0][0])
        if not self.q("SELECT 1 FROM functions WHERE entry = ?", s64(a)):
            holder = self.q("SELECT entry, runs FROM functions WHERE entry <= ? ORDER BY entry DESC LIMIT 8", s64(a))
            for e, runs in holder:
                if any(lo <= a < hi for lo, hi in parse_runs(runs)):
                    raise Failed(f"{t}: not an entry; it is inside f_{u64(e):08x}")
            raise Failed(f"{t}: no function of the lift starts there")
        return a

    def holder(self, pc):
        for e, runs in self.q("SELECT entry, runs FROM functions WHERE entry <= ? ORDER BY entry DESC LIMIT 8", s64(pc)):
            if any(lo <= pc < hi for lo, hi in parse_runs(runs)):
                return u64(e)
        return None


def parse_runs(runs):
    out = []
    for r in runs.split(","):
        if r:
            a, b = r.split("-")
            out.append((int(a, 16), int(b, 16)))
    return out


def address(text):
    """An address or a slot: hex, with or without 0x (as every output prints them)"""
    t = str(text).strip().lower()
    t = t[2:] if t.startswith("0x") else t
    if t.startswith("f_"):
        t = t[2:]
    try:
        return int(t, 16)
    except ValueError:
        raise Failed(f"{text}: not a hex address") from None


def number(text):
    t = str(text).strip().lower()
    neg = t.startswith("-")
    t = t.lstrip("-")
    try:
        v = int(t, 16) if t.startswith("0x") else int(t, 10)
    except ValueError:
        raise Failed(f"{text}: not a number (decimal, or hex with 0x)") from None
    return -v if neg else v


# ---- queries (each returns plain data: dicts and lists) ------------------------------------------------------------


def q_fn(ix, f):
    e, insns, labels, module, runs = ix.q("SELECT * FROM functions WHERE entry = ?", s64(f))[0]
    callers = ix.q("SELECT COUNT(*) FROM calls WHERE target = ?", s64(f))[0][0]
    callees = ix.q("SELECT kind, target, slot FROM calls WHERE caller = ? ORDER BY pc", s64(f))
    strings = ix.q("SELECT DISTINCT s.addr, s.text FROM refs r JOIN strings s ON s.addr = r.target WHERE r.fn = ?",
                   s64(f))
    tables = ix.q("SELECT tbl, slot FROM pointers WHERE fn = ?", s64(f))
    return {
        "function": ix.name(f), "entry": f"{f:x}", "instructions": insns, "labels": labels, "module": module,
        "runs": runs, "callers": callers,
        "calls": [{"kind": k, "target": ix.name(u64(t)) if t else None, "slot": f"{u64(s):x}" if k == "vcall" else None}
                  for k, t, s in callees],
        "strings": [{"addr": f"{u64(a):x}", "text": t} for a, t in strings],
        "in_tables": [{"table": f"{u64(t):x}", "slot": f"{u64(s):x}"} for t, s in tables],
    }


def edges(ix, f, up):
    if up:
        return [(u64(c), u64(pc), k) for c, pc, k in ix.q(
            "SELECT caller, pc, kind FROM calls WHERE target = ? AND kind IN ('bl', 'tail')", s64(f))]
    return [(u64(t), u64(pc), k) for t, pc, k in ix.q(
        "SELECT target, pc, kind FROM calls WHERE caller = ? AND kind IN ('bl', 'tail')", s64(f))]


def q_calls(ix, f, up, depth):
    seen, out, todo = {f}, [], deque([(f, 0)])
    while todo:
        g, d = todo.popleft()
        if d >= depth:
            continue
        for h, pc, kind in edges(ix, g, up):
            out.append({"depth": d + 1, "function": ix.name(h), "from": ix.name(g), "pc": f"{pc:x}", "kind": kind})
            if h not in seen:
                seen.add(h)
                todo.append((h, d + 1))
    # (vcalls are listed as such for the function itself: their targets are not known statically)
    if not up and depth >= 1:
        for pc, slot in ix.q("SELECT pc, slot FROM calls WHERE caller = ? AND kind = 'vcall'", s64(f)):
            out.append({"depth": 1, "function": None, "from": ix.name(f), "pc": f"{u64(pc):x}",
                        "kind": f"vcall slot {u64(slot):x}"})
    return out


def q_xrefs(ix, a):
    out = []
    for c, pc, k in ix.q("SELECT caller, pc, kind FROM calls WHERE target = ?", s64(a)):
        out.append({"kind": k, "function": ix.name(u64(c)), "pc": f"{u64(pc):x}"})
    for f, pc, k in ix.q("SELECT fn, pc, kind FROM refs WHERE target = ?", s64(a)):
        out.append({"kind": k, "function": ix.name(u64(f)), "pc": f"{u64(pc):x}"})
    for addr, t, s in ix.q("SELECT addr, tbl, slot FROM pointers WHERE fn = ?", s64(a)):
        out.append({"kind": "pointer", "addr": f"{u64(addr):x}", "table": f"{u64(t):x}", "slot": f"{u64(s):x}"})
    return out


def q_strings(ix, text, regex):
    if regex:
        rx = re.compile(text)
        found = [(a, t) for a, t in ix.q("SELECT addr, text FROM strings") if rx.search(t)]
    else:
        found = ix.q("SELECT addr, text FROM strings WHERE instr(text, ?) > 0", text)
    out = []
    for a, t in found[:500]:
        users = sorted({ix.name(u64(f)) for (f,) in ix.q("SELECT fn FROM refs WHERE target = ?", a)})
        out.append({"addr": f"{u64(a):x}", "text": t, "functions": users})
    return out


def q_values(ix, values, label):
    out = []
    for v in values:
        for f, pc, k in ix.q("SELECT fn, pc, kind FROM consts WHERE value = ?", s64(v & (2**64 - 1))):
            out.append({"function": ix.name(u64(f)), "pc": f"{u64(pc):x}", "kind": k, "bits": f"{v & (2**64 - 1):x}",
                        "as": label(v)})
    return out


def float_bits(x):
    f32 = struct.unpack("<I", struct.pack("<f", x))[0]
    f64 = struct.unpack("<Q", struct.pack("<d", x))[0]
    return {f32: "f32", f64: "f64"}


def q_vtable(ix, a):
    t = ix.q("SELECT tbl FROM pointers WHERE addr = ?", s64(a))
    if not t:
        raise Failed(f"{a:x}: no function pointer there")
    return [{"slot": f"{u64(s):x}", "addr": f"{u64(addr):x}", "function": ix.name(u64(f))}
            for addr, f, s in ix.q("SELECT addr, fn, slot FROM pointers WHERE tbl = ? AND addr >= ? ORDER BY addr",
                                   t[0][0], s64(a))]


def q_vslot(ix, f):
    out = []
    for t, s in ix.q("SELECT tbl, slot FROM pointers WHERE fn = ?", s64(f)):
        callers = ix.q("SELECT COUNT(*) FROM calls WHERE kind = 'vcall' AND slot = ?", s)[0][0]
        out.append({"table": f"{u64(t):x}", "slot": f"{u64(s):x}", "vcalls_of_slot": callers})
    return out


def q_vcalls(ix, slot):
    return [{"function": ix.name(u64(f)), "pc": f"{u64(pc):x}"}
            for f, pc in ix.q("SELECT caller, pc FROM calls WHERE kind = 'vcall' AND slot = ?", s64(slot))]


def q_path(ix, a, b, depth, most=10):
    """The shortest call paths from a to b (bl and tail calls), breadth first, at most `most` of them"""
    prev = {a: []}
    frontier = [a]
    for _ in range(depth):
        nxt = []
        for g in frontier:
            for h, _, _ in edges(ix, g, False):
                if h not in prev:
                    prev[h] = [g]
                    nxt.append(h)
                elif h in nxt and g not in prev[h]:
                    prev[h].append(g)
        if b in prev or not nxt:
            break
        frontier = nxt
    if b not in prev:
        return []
    paths = []

    def walk(node, tail):
        if len(paths) >= most:
            return
        if node == a:
            paths.append([a] + tail)
            return
        for p in prev[node]:
            walk(p, [node] + tail)

    walk(b, [])
    return [[ix.name(n) for n in p] for p in paths]


def disasm(ix, builder, ranges):
    image = ix.meta.get("image")
    if not image:
        raise Failed("the index names no image")
    args = [find_builder(builder), "dev", "disasm", "--image", image] + [f"{lo:x}-{hi:x}" for lo, hi in ranges]
    run = subprocess.run(args, capture_output=True, text=True)
    if run.returncode:
        raise Failed(run.stderr.strip() or "longshot-builder dev disasm failed")
    return run.stdout.splitlines()


def annotate(ix, lines):
    """Each line's target named, and each line that makes a string's address with the string"""
    out = []
    for line in lines:
        m = re.search(r"-> ([0-9a-f]+)$", line)
        if m:
            line += f" <{ix.name(int(m.group(1), 16))}>"
        pc = line.split(" ", 1)[0]
        try:
            for t, s in ix.q("SELECT r.target, s.text FROM refs r LEFT JOIN strings s ON s.addr = r.target "
                             "WHERE r.pc = ?", s64(int(pc, 16))):
                line += f"  ; {u64(t):x}" + (f" {json.dumps(s)}" if s is not None else "")
        except ValueError:
            pass
        out.append(line)
    return out


def q_ir(ix, f):
    work = ix.meta.get("work")
    if not work:
        raise Failed("the index names no work folder: index again with --work <work>")
    gen = Path(work) / "gen"
    unit = None
    listing = gen / "functions.txt"
    if listing.is_file():
        want = f"{f:x}"
        with open(listing, encoding="utf-8") as fl:
            for line in fl:
                p = line.split()
                if p and p[0] == want:
                    unit = p[2]
                    break
    if not unit:
        raise Failed(f"f_{f:08x}: not in {listing}")
    ll = gen / unit
    if not ll.is_file():
        raise Failed(f"{ll} is not written: lift with its texts kept (CLAYSONG_KEEP_IR=1, or `longshot-builder dev "
                     f"lift --work {work}`)")
    out, inside = [], False
    head = re.compile(rf"^define .*@f_1?{f:08x}\(")
    with open(ll, encoding="utf-8") as fl:
        for line in fl:
            if not inside and head.match(line):
                inside = True
            if inside:
                out.append(line.rstrip("\n"))
                if line.startswith("}"):
                    inside = False
    if not out:
        raise Failed(f"f_{f:08x}: not defined in {ll}")
    return out


# ---- the trace -------------------------------------------------------------------------------------------------------


def parse_map(text):
    """profile_map.txt: each unit's counters, index to (entry, kind, pc)"""
    units, unit, entry = {}, None, None
    for line in text.splitlines():
        t = line.split()
        if not t or t[0] == "build":
            continue
        if t[0] == "u":
            unit = units.setdefault(t[1], {})
        elif t[0] == "f":
            entry = int(t[1], 16)
        elif t[0] in ("b", "t"):
            unit[int(t[2])] = (entry, t[0], int(t[1], 16))
    return units


def trace_hits(raw_text, units):
    """A window's raw counts as each function's: `entries` (its entry block's count) and `weight` (all its blocks')"""
    hits, unit = {}, None
    for line in raw_text.splitlines():
        t = line.split()
        if not t:
            continue
        if t[0] == "unit":
            unit = units.get(t[1], {})
            continue
        if unit is None or len(t) != 2:
            raise Failed(f"not a trace's line: {line!r}")
        c = unit.get(int(t[0]))
        if not c:
            continue
        entry, kind, pc = c
        h = hits.setdefault(entry, {"entries": 0, "weight": 0})
        if kind == "b":
            h["weight"] += int(t[1])
            if pc == entry:
                h["entries"] += int(t[1])
    return hits


def trace_diff(a, b, top):
    """The functions that ran in window a and not in b, most entered first; then those that ran in both, by how many
    times more they ran in a"""
    only = sorted(((e, h) for e, h in a.items() if e not in b), key=lambda x: (-x[1]["entries"], -x[1]["weight"], x[0]))
    both = []
    for e, h in a.items():
        if e in b and b[e]["weight"]:
            both.append((h["weight"] / b[e]["weight"], e, h, b[e]))
    both.sort(key=lambda x: (-x[0], x[1]))
    return ([{"entry": e, **h} for e, h in only[:top]],
            [{"entry": e, "ratio": round(r, 2), "a": ha, "b": hb} for r, e, ha, hb in both[:top] if r > 1.0])


# ---- the write-watch -----------------------------------------------------------------------------------------------


def parse_watch(text):
    lines = text.splitlines()
    head = lines[0].split() if lines else []
    if len(head) != 6 or head[0] != "claysong-watch" or head[1] != "1":
        raise Failed("not a write-watch's file")
    info = {"addr": int(head[2], 16), "size": int(head[3], 16), "hits": int(head[4]), "kept": int(head[5])}
    hits = []
    for line in lines[1:]:
        t = line.split()
        if len(t) != 7:
            continue
        hits.append({"frame": int(t[0]), "fn": int(t[1], 16), "block": int(t[2], 16), "nth": int(t[3]),
                     "addr": int(t[4], 16), "bytes": int(t[5]), "value": int(t[6], 16)})
    return info, hits


def store_pc(ix, fn, block, nth):
    """The instruction of the nth guest store from the block at `block` in fn (stores.tsv), or None when a store of no
    known count (a SIMD structure store) comes first"""
    n = 0
    for pc, slots in ix.q("SELECT pc, slots FROM stores WHERE fn = ? AND pc >= ? ORDER BY pc", s64(fn), s64(block)):
        if slots < 0:
            return None
        if nth < n + slots:
            return u64(pc)
        n += slots
    return None


def watch_rows(ix, hits):
    by = {}
    for h in hits:
        key = (h["fn"], h["block"], h["nth"])
        r = by.get(key)
        if not r:
            pc = store_pc(ix, *key) if ix else None
            r = by[key] = {"function": ix.name(h["fn"]) if ix else f"f_{h['fn']:08x}", "block": f"{h['block']:x}",
                           "nth": h["nth"], "pc": f"{pc:x}" if pc is not None else None, "count": 0,
                           "first_frame": h["frame"], "last_frame": h["frame"], "values": []}
        r["count"] += 1
        r["last_frame"] = h["frame"]
        if len(r["values"]) < 8:
            r["values"].append({"frame": h["frame"], "addr": f"{h['addr']:x}", "bytes": h["bytes"],
                                "value": f"{h['value']:x}"})
    return sorted(by.values(), key=lambda r: (r["first_frame"], -r["count"]))


# ---- the bridge -----------------------------------------------------------------------------------------------------


def bridge_request(run, cmd, **args):
    sys.path.insert(0, str(SCRIPTS))
    import claysong_bridge  # noqa: E402  (the bridge's client, beside this script)

    s = claysong_bridge.Session.attach(run)
    try:
        return s.request(cmd, **args)
    except claysong_bridge.Failed as e:
        raise Failed(str(e)) from None


def take(reply, name, ext):
    """The window's file, staged by the game in its user folder, moved under the data root"""
    src = Path(reply["game_path"])
    dest = data_root() / "runs" / f"{name}.{ext}"
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.move(str(src), dest)
    return dest


def run_file(name, ext):
    p = Path(name)
    if p.is_file():
        return p
    p = data_root() / "runs" / f"{name}.{ext}"
    if not p.is_file():
        raise Failed(f"{name}: no {ext} file of that name in {p.parent}")
    return p


def profile_map(ix, given):
    if given:
        return Path(given)
    work = ix.meta.get("work") if ix else None
    if not work:
        raise Failed("give --map <work>/gen/profile_map.txt (or index with --work)")
    return Path(work) / "gen" / "profile_map.txt"


# ---- the command line ------------------------------------------------------------------------------------------------


def show(value, as_json):
    if as_json:
        json.dump(value, sys.stdout, indent=1)
        sys.stdout.write("\n")
        return
    if isinstance(value, dict):
        for k, v in value.items():
            if isinstance(v, list):
                print(f"{k}:")
                for x in v:
                    print("  " + (" ".join(f"{a}={b}" for a, b in x.items() if b is not None)
                                  if isinstance(x, dict) else str(x)))
            else:
                print(f"{k}: {v}")
    elif isinstance(value, list):
        for x in value:
            if isinstance(x, dict):
                print("  ".join(f"{a}={b}" for a, b in x.items() if b is not None))
            elif isinstance(x, list):
                print(" -> ".join(map(str, x)))
            else:
                print(x)
    else:
        print(value)


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--json", action="store_true")
    p.add_argument("--db")
    p.add_argument("--builder")
    sub = p.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("index")
    s.add_argument("--image", required=True)
    s.add_argument("--work")
    s.add_argument("--facts", help="facts already written (longshot-builder dev facts --out): load these")
    for name in ("fn", "dis", "ir", "vslot"):
        sub.add_parser(name).add_argument("f")
    for name in ("callers", "callees"):
        s = sub.add_parser(name)
        s.add_argument("f")
        s.add_argument("--depth", type=int, default=1)
    sub.add_parser("xrefs").add_argument("addr")
    s = sub.add_parser("strings")
    s.add_argument("text")
    s.add_argument("--regex", action="store_true")
    sub.add_parser("const").add_argument("value")
    sub.add_parser("float").add_argument("value", type=float)
    sub.add_parser("vtable").add_argument("addr")
    sub.add_parser("vcalls").add_argument("slot")
    s = sub.add_parser("path")
    s.add_argument("a")
    s.add_argument("b")
    s.add_argument("--depth", type=int, default=8)
    for name in ("trace", "watch"):
        s = sub.add_parser(name)
        s.add_argument("action", choices=["start", "stop", "hits", "diff", "show"])
        s.add_argument("args", nargs="*")
        s.add_argument("--run", help="the run folder (longshot_ctl.py launch, claysong_bridge.start_session)")
        s.add_argument("--map", help="the trace's profile_map.txt (default: the index's work folder's gen/)")
        s.add_argument("--top", type=int, default=50)
    for k, v in (("--json", "json"), ("--db", "db"), ("--builder", "builder")):
        for a in sub.choices.values():
            if k == "--json":
                a.add_argument(k, action="store_true", dest=v, default=argparse.SUPPRESS)
            else:
                a.add_argument(k, dest=v, default=argparse.SUPPRESS)
    a = p.parse_args(argv)
    try:
        return run(a)
    except Failed as e:
        print(f"re.py: {e}", file=sys.stderr)
        return 1


def run(a):
    if a.cmd == "index":
        bid = build_id(a.image)
        dest = data_root() / bid[:16]
        facts = Path(a.facts) if a.facts else dest / "facts"
        if not a.facts:
            done = subprocess.run([find_builder(a.builder), "dev", "facts", "--image", a.image, "--out", str(facts)])
            if done.returncode:
                raise Failed("longshot-builder dev facts failed")
        meta = {"image": str(Path(a.image).resolve()), "build": bid}
        if a.work:
            meta["work"] = str(Path(a.work).resolve())
        db = load(facts, dest / "index.sqlite", meta)
        (data_root() / "current").write_text(str(db), encoding="utf-8")
        ix = Index(db)
        counts = {t: ix.q(f"SELECT COUNT(*) FROM {t}")[0][0] for t in FILES}
        ix.db.close()
        show({"index": str(db), "build": bid, **counts}, a.json)
        return 0

    trace_or_watch = a.cmd in ("trace", "watch")
    needs_index = not (trace_or_watch and a.action in ("start", "stop"))
    ix = None
    if needs_index:
        try:
            ix = Index(a.db or default_db())
        except Failed:
            if not trace_or_watch:
                raise
    if a.cmd == "fn":
        out = q_fn(ix, ix.function(a.f))
    elif a.cmd in ("callers", "callees"):
        out = q_calls(ix, ix.function(a.f), a.cmd == "callers", a.depth)
    elif a.cmd == "xrefs":
        out = q_xrefs(ix, address(a.addr))
    elif a.cmd == "strings":
        out = q_strings(ix, a.text, a.regex)
    elif a.cmd == "const":
        v = number(a.value)
        out = q_values(ix, sorted({v & (2**64 - 1), v & 0xffffffff}), lambda x: str(v))
    elif a.cmd == "float":
        bits = float_bits(a.value)
        out = q_values(ix, sorted(bits), lambda x: f"{bits[x]} {a.value}")
    elif a.cmd == "vtable":
        out = q_vtable(ix, address(a.addr))
    elif a.cmd == "vslot":
        out = q_vslot(ix, ix.function(a.f))
    elif a.cmd == "vcalls":
        out = q_vcalls(ix, address(a.slot))
    elif a.cmd == "path":
        out = q_path(ix, ix.function(a.a), ix.function(a.b), a.depth)
    elif a.cmd == "dis":
        f = ix.function(a.f)
        runs = parse_runs(ix.q("SELECT runs FROM functions WHERE entry = ?", s64(f))[0][0])
        out = annotate(ix, disasm(ix, a.builder, runs))
    elif a.cmd == "ir":
        out = q_ir(ix, ix.function(a.f))
    elif a.cmd == "trace":
        out = cmd_trace(a, ix)
    else:
        out = cmd_watch(a, ix)
    if ix:
        # (closed here: the connection's own statement cache keeps it open past `ix` until a collection, and Windows
        # deletes or replaces no file that is open)
        ix.db.close()
    show(out, a.json)
    return 0


def want(a, n, usage):
    if len(a.args) != n:
        raise Failed(f"usage: re.py {a.cmd} {a.action} {usage}")
    return a.args


def cmd_trace(a, ix):
    if a.action == "start":
        want(a, 0, "--run <run>")
        return bridge_request(a.run, "trace", action="start")
    if a.action == "stop":
        (name,) = want(a, 1, "NAME --run <run>")
        reply = bridge_request(a.run, "trace", action="stop", name=name)
        reply["path"] = str(take(reply, name, "trace"))
        return reply
    units = parse_map(profile_map(ix, a.map).read_text(encoding="utf-8"))

    def hits(name):
        return trace_hits(run_file(name, "trace").read_text(encoding="utf-8"), units)

    def named(rows_):
        for r in rows_:
            r["function"] = ix.name(r["entry"]) if ix else f"f_{r['entry']:08x}"
            r["entry"] = f"{r['entry']:x}"
        return rows_

    if a.action == "hits":
        (name,) = want(a, 1, "NAME")
        h = hits(name)
        ranked = sorted(h.items(), key=lambda x: (-x[1]["entries"], -x[1]["weight"], x[0]))[:a.top]
        return {"functions": len(h), "top": named([{"entry": e, **v} for e, v in ranked])}
    if a.action == "diff":
        x, y = want(a, 2, "A B")
        only, more = trace_diff(hits(x), hits(y), a.top)
        return {"only_in_" + x: named(only), "more_in_" + x: named(more)}
    raise Failed("trace: start, stop, hits or diff")


def cmd_watch(a, ix):
    if a.action == "start":
        addr, size = want(a, 2, "ADDR SIZE --run <run>")
        return bridge_request(a.run, "watch", action="start", addr=hex(address(addr)), size=number(size))
    if a.action == "stop":
        (name,) = want(a, 1, "NAME --run <run>")
        reply = bridge_request(a.run, "watch", action="stop", name=name)
        reply["path"] = str(take(reply, name, "watch"))
        return reply
    if a.action == "show":
        (name,) = want(a, 1, "NAME")
        info, hits = parse_watch(run_file(name, "watch").read_text(encoding="utf-8"))
        return {"addr": f"{info['addr']:x}", "size": info["size"], "hits": info["hits"], "kept": info["kept"],
                "writers": watch_rows(ix, hits)}
    raise Failed("watch: start, stop or show")


if __name__ == "__main__":
    if hasattr(signal, "SIGPIPE"):
        signal.signal(signal.SIGPIPE, signal.SIG_DFL)   # (a reader that stops early, `| head`, ends it quietly)
    sys.exit(main())
