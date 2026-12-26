# Reverse engineering: finding a hook site

Three tools take a behaviour of the game ("the text box's letters appear one by one", "Hero's sword charge") to the
function and instruction a [hook site](hooks.md) goes on, then to the site's signature or fingerprint:

| Tool | What it answers | Where |
|---|---|---|
| The **code index** | who calls what, what refers to an address, a string, a constant or a float, the vtables a function is in, the call paths between two functions, a function's instructions and lifted IR | `scripts/re.py` over `longshot-builder dev facts` (the lift's own discovery) |
| The **function-hit trace** | which functions ran in a window of play, and which ran in one window but not in another | the guest profile's counters (`--guest-profile generate`), windows marked through the [control bridge](control-bridge.md)'s `trace` |
| The **write-watch** | which functions, at which instructions, wrote an address, with which values and at which frames | `CLAYSONG_WATCH_STORES=1`'s lift, the bridge's `watch` |

**Nothing they make leaves the PC.** The index, the traces, the watches and everything `re.py` prints are made from the
game: they live under `~/.cache/claysong-dev/re` (the index by build, `runs/` for the windows) and never go into a
commit, an issue, a pull request or the chat. The [site table](hooks.md#what-a-table-may-hold) gets only what a site
needs: a function's name, offsets and a few masked words.

## The code index

```sh
cargo build -p longshot-builder                     # (or any longshot-builder of this checkout)
python -I scripts/re.py --builder <longshot-builder> index --image <work>/image --work <work>
```

`<work>` is a work folder with a game read into it: your runtime's (`work/<checkout>-<hash>` in the [development
folder](build.md#where-dev-data-lives), `python -I scripts/dev.py paths`). `index` runs `longshot-builder dev facts`
(discovery as the lift runs it: about 40 s in a debug build, then a minute to load) and writes
`~/.cache/claysong-dev/re/<build id>/index.sqlite` (about 300 MB for the game), which the other commands use from then
on (`--db` names another). Index again only for another game build: the facts are the game's code, not Claysong's.

| Command | What it prints |
|---|---|
| `fn F` | a function: its size, module, instructions' runs, callers' count, its calls (vcalls with their slot), the strings it uses, the vtables it is in |
| `callers F [--depth N]`, `callees F [--depth N]` | the call graph around F (`bl` and tail calls; a function's own `blr`s as `vcall slot N`) |
| `xrefs ADDR` | every call to ADDR, every `adrp`+`add`/load/store of it, every data word that holds it |
| `strings TEXT [--regex]` | the strings the code makes the address of, and the functions that do |
| `const VALUE` | the functions with that constant: a `mov`/`movk` sequence, an immediate (`add`, `cmp`, logical), or a 4- or 8-byte datum the code loads |
| `float VALUE` | the same for a float, as its 32-bit and 64-bit bits (an `fmov` immediate, a loaded constant, a `mov`) |
| `vtable ADDR` | the function pointers from ADDR on, by slot |
| `vslot F` | the tables F is in and at which slot, with how many virtual calls use that slot |
| `vcalls SLOT` | the virtual calls through that slot |
| `path A B [--depth N]` | the shortest call paths from A to B |
| `dis F` | F's instructions, each branch's target named, each string's address with its text |
| `ir F` | F's lifted IR from the work folder's gen/ (written only by `CLAYSONG_KEEP_IR=1` or `longshot-builder dev lift`) |

F is `f_80123450`, `0x80123450`, `80123450` or an export's name; addresses and slots are hex, with or without `0x`;
`const` takes decimal or `0x` hex. Every command takes `--json`: one JSON document, for scripts and agents.

Under it are two builder commands, usable on their own: `longshot-builder dev facts --image <dir> --out <dir>` writes the
facts as tab-separated files (`functions`, `calls`, `refs`, `consts`, `strings`, `pointers`, `symbols`, `stores`: each
file's columns are in `builder/crates/longshot-builder/src/dev/facts.rs`), and `longshot-builder dev disasm --image
<dir> <from>-<to> | <from>:<count> ...` prints a range's instructions, each branch with its target (`dis` runs it).

The facts are what the lift itself found: its functions (the units' `f_<entry>`), its calls followed past PLT stubs,
`adrp` pairs as the lift's anchors read them ([`point.string`](hooks.md#anchors)), and `blr` slots as `vcall` anchors
read them. Its limits: a register's `adrp` page or `mov` value is followed only in straight code (a write of the register
ends it), a `blr` whose register is loaded more than four instructions before it is an `icall`, and a vtable is a run of
data words that are function entries (an Itanium vtable's slot 0 is the first function after its address point).

## The function-hit trace

The trace is the guest profile's instrumented build: every unit counts its blocks' entries. It runs slower than a
normal build (each block adds a counter) and is never measured. A window's counts are a function's `entries` (its entry
block's count) and `weight` (all its blocks').

```sh
python -I scripts/dev.py rt --re          # build-linux/rt-<checkout>-re: the trace and the write-watch, its own work folder
CTL="python -I scripts/longshot_ctl.py"
$CTL --json launch build-linux/rt-<checkout>-re --profile test --run ~/.cache/claysong-dev/re/run1 --ready play \
     --env HOS_CONTROL_MEM=ro
python -I scripts/re.py trace start --run ~/.cache/claysong-dev/re/run1
# ... the behaviour: press, replay a recording, wait ...
python -I scripts/re.py trace stop with_x --run ~/.cache/claysong-dev/re/run1
python -I scripts/re.py trace start --run ~/.cache/claysong-dev/re/run1
# ... the same, without the behaviour ...
python -I scripts/re.py trace stop without_x --run ~/.cache/claysong-dev/re/run1
python -I scripts/re.py trace diff with_x without_x --top 30
```

`trace diff A B` lists the functions that ran in A and never in B (most entered first), then those that ran in both,
by how many times more they ran in A. `trace hits A` lists one window's. `start` clears the counters; `stop NAME`
writes them (the game stages the file in its user folder's `temp/`, `re.py` moves it to
`~/.cache/claysong-dev/re/runs/NAME.trace`). The map from counters to functions is the runtime's work folder's
`gen/profile_map.txt` (`--map` names another; index with `--work <the -re work folder>` and it is found).

Two windows compare best when the game does the same in both but the behaviour: [replay a
recording](../developing.md#replay-a-recording) for each (`play` on the bridge), the second with the behaviour's input
left out, or two recordings from the same save. Background work (streaming, audio, the other actors) runs in both and
drops out of the diff; what is left is usually a few dozen functions.

Both tools are driven through the control bridge's `trace` and `watch` commands ([the
commands](control-bridge.md#commands)), which `re.py` sends for you; any bridge client can send them.

## The write-watch

A lift with `CLAYSONG_WATCH_STORES=1` (`dev.py rt --re` sets it; `longshot-builder dev lift --watch-stores`) gives each
unit a watched range and tests each store to guest memory it lifts against it: two loads, two compares and a branch the
CPU predicts per store while nothing is watched; a store that overlaps the range calls the host, which keeps the first
65536 hits of a window (its function, its guest block and its place among the block's stores, the address, size, value
and frame). `watch` needs guest memory reads on (`HOS_CONTROL_MEM=ro`), as `mem_read` does.

```sh
python -I scripts/re.py watch start 0x10012345678 4 --run <run>    # [addr, addr + 4)
# ... the behaviour ...
python -I scripts/re.py watch stop hp --run <run>
python -I scripts/re.py watch show hp                               # each writer: function, instruction, count, frames, values
```

`show` names each writer's instruction: the lift's block and the store's place in it, found in the index's
`stores.tsv` (a pair is two stores; a SIMD structure store has no known count, and a writer after one in its block shows
only its block). The place is counted as the lift wrote the block: in a block that holds a hook site's own stores, or
a guest block a split function cut between two pieces, the instruction named can be off; the function and block are
right. `trace`'s `entries` is the entry block's count: an entry block that is also a loop's head counts each turn. Use `status`, `subscribe` or `mem_read` to find the address first (an actor's field: its pointer
plus the field's offset); a heap address moves from run to run, so watch it in the run that found it.

**What it sees, and why it is done in the lift.** The other way, the host write-protecting the watched page and
catching each fault, needs no special build, but it stops every store to the whole 4 KB page (other fields, other
objects) and can name only the host code that faulted, an address inside a compiled unit with many guest functions
inlined, not a guest instruction; the GPU's mirror of the page and the host's own writes would fault too. The lift's
test is exact (each store of the watched bytes, named by guest function and block), costs nothing in a normal build (off,
the IR is as without it), and its cost when on is a predicted branch per store. What it does not see: the host's own
writes into guest memory (an HLE function's copy, a file read, the bridge's `mem_write`), plain stores through SP (the
guest stack; a release store `stlr` through SP is seen), exclusive and atomic stores (`stxr`, `cas`, `ldadd`), and the GPU's writes.

## From a behaviour to a confirmed site

1. **Index** the game build once (above).
2. **Narrow by data** when the behaviour has a value you can see: find the field (`status`, `mem_read`), `watch` it,
   do the behaviour; the writers are the candidates, with their instructions.
3. **Narrow by time** otherwise: two `trace` windows, with and without the behaviour, and `trace diff`.
4. **Read the candidates**: `fn`, `callers`, `callees`, `dis`, the strings they use (`strings`), the constants they
   compare against (`const`, `float`), and for a virtual function the vtables it is in (`vslot`) and who calls its slot
   (`vcalls`). `path` from a known function (a frame's update, a site of the core's) says whether a candidate is on the
   path you expect.
5. **Confirm**: a site on the candidate, with a callback that changes the outcome, run once ([adding a
   site](hooks.md#adding-a-site): `longshot-builder dev sites` places it without a lift), or a `watch` showing the
   value it writes is the one you saw.
6. **Write the site**: the function with a short [signature](hooks.md#signatures) (a few words with branch targets and
   `adrp` pages masked: `dis` shows the words), its point with an `offset` or an [anchor](hooks.md#anchors) (`call`,
   `vcall` from `dis`'s slot, `string` from `strings`), and, for a second game build, a
   [fingerprint](hooks.md#fingerprints) from what `fn` shows (its calls, strings and size).

### A worked example (synthetic)

`tests/test_re.py` builds the index over a made-up program and runs each query on it; the example follows it. The
program: `nnMain` calls `a` (0x80002000) and `b` (0x80003000); `a` makes "Hello"'s address and tail-calls `c`
(0x80004000); `b` calls through vtable slot 0x18; `c` is slot 8 of the table at 0x90000000, loads the float 1.0,
compares with 0x123 and writes a structure's fields.

Say the behaviour is "the greeting appears", and the greeting's text is "Hello":

```console
$ re.py strings Hello
addr=90001000  text=Hello  functions=['f_80002000']
$ re.py callees f_80002000
depth=1  function=f_80004000  from=f_80002000  pc=80002008  kind=tail
$ re.py float 1.0
function=f_80004000  pc=80004000  kind=data4  bits=3f800000  as=f32 1.0
$ re.py path nnMain f_80004000
nnMain -> f_80002000 -> f_80004000
```

`c` is the candidate: reached from the greeting's function, and it uses the 1.0 the greeting's scale starts at. A
`watch` of the greeting's scale field in a run shows `c` writing it (`watch show`: `function=f_80004000 pc=80004010
count=2 ...`, the `stp` at +0x10). The site goes `after` that `stp` in `c`, found by a signature of `c`'s words around it,
its branch targets masked, or by `within` the greeting's site and `point = { call = ... }` when `c` is reached through a
call another site already finds.

## Files

| What | Where |
|---|---|
| The facts | `builder/crates/longshot-builder/src/dev/facts.rs` (`dev facts`, `dev disasm`; tests over a synthetic image) |
| The index and the commands | `scripts/re.py`; `tests/test_re.py` |
| The trace's window | `host/guest_profile.c` (`hos_re_trace`) |
| The write-watch | `builder/crates/llvm` (`Options::watch_stores`), `host/re_watch.c` (`hos_re_watch`, `hos_watch_hit`); `tests/test_re_dev.py`, `tests/re_dev_test.c` |
| The bridge's `trace` and `watch` | `host/control.c`; `tests/control_test.c` |
| The build | `python -I scripts/dev.py rt --re` (`--guest-profile generate`, `CLAYSONG_WATCH_STORES=1`, its own work folder) |
