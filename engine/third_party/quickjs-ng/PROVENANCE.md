QuickJS-ng 0.18.0, from https://github.com/quickjs-ng/quickjs (tag v0.18.0, the tag's source archive
quickjs-0.18.0.tar.gz, sha256 28bcd89aa3683fd2a946537e5ce3f11cc46b5cbf3383c7561aaef3df5ff9f1dd), unmodified: the
interpreter and what it includes, quickjs.c, quickjs.h, quickjs-atom.h, quickjs-opcode.h, quickjs-c-atomics.h,
libregexp.c/.h, libregexp-opcode.h, libunicode.c/.h, libunicode-table.h, dtoa.c/.h, cutils.h, list.h and the three
builtin-*.h files quickjs.c includes (Array.fromAsync and the Iterator.zip helpers, as the release ships them compiled),
and LICENSE. MIT license (LICENSE).

Longshot's own, beside upstream's files (local: below; none of upstream's is changed): longshot_quickjs.c, the
interpreter's translation unit as nx2/build.py compiles it, which includes quickjs.c whole and adds two functions after
it that only quickjs.c's own layout reaches: longshot_qjs_poll_soon (the interpreter asks its interrupt handler at its next
step: it stores 0 into the context's step count) and longshot_qjs_poll_every (it asks again after a given number of steps,
for the site runtime's fine budget). Built in place of quickjs.c.

Not taken: quickjs-libc (the std and os modules: files, processes, timers), qjs and qjsc, the tests and the build files.
The modding API spec (sections 7.2 and 12.3) gives a mod's script the language and `longshot` only.

The script runtime of script mods (host/modapi/runtime.c, host/modapi/bindings.c; the Modding API Plan's M4 piece 3 and
its spike S6). Built by nx2/build.py (QUICKJS_SOURCES, QUICKJS_FLAGS) into every game, and used only when a script mod is
on: with none, no runtime is created. How it is held in (docs/modding/scripting.md#what-a-script-cannot-do):

- one JSRuntime per mod, made with JS_NewRuntime2 and an allocator of Longshot's that charges one counter per mod (the
  heap limit, workers included once there are workers); out of memory cannot be caught by the script from 0.18 on;
- the context gets the base objects, Date, RegExp, JSON, Proxy, Map/Set, typed arrays, Promise and WeakRef; not
  `performance`, `atob`/`btoa` or DOMException. The eval intrinsic stays (modules are compiled through it), and a prelude
  takes `eval`, the Function constructors, `SharedArrayBuffer` and `Atomics` away and freezes the built-ins before the
  mod's code runs;
- an interrupt handler, polled by the interpreter every 10,000 ticks (and by regular expressions), stops a callback past its
  budget, and a watchdog thread of Longshot's has the interpreter poll at its next tick once a call's budget has passed
  (longshot_qjs_poll_soon), so a loop of slow builtins is stopped after the builtin it is in; that builtin itself, the
  garbage collector and Longshot's own bindings are not polled, so an overrun there is counted when they return. Array.prototype's methods walk ToLength(this.length) without polling, so the prelude refuses
  lengths above 2^22 before they start, and does the searches and sorts whose C is quadratic (string_indexof, the default
  sort's comparisons) in steps the interrupt sees past a size; BigInt maths up to the engine's million bits is not capped (a fault on return);
- Error.prepareStackTrace and Error.stackTraceLimit, accessors that Object.freeze leaves working, are fixed as plain values;
- import() is refused (a dynamic import reads and compiles in a job no budget interrupts);
- modules are read as source from the mod's own folder only; bytecode (JS_ReadObject) is never read from a mod.

upstream: https://github.com/quickjs-ng/quickjs/archive/refs/tags/v0.18.0.tar.gz
upstream-sha256: 28bcd89aa3683fd2a946537e5ce3f11cc46b5cbf3383c7561aaef3df5ff9f1dd
upstream-root: quickjs-0.18.0
local: longshot_quickjs.c

tree-sha256: 95f9e4d25451c9a64fc7c7d46c7ee002c3ab1a8ddb123711aee636d4f82882e8
