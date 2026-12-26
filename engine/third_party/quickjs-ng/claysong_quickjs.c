/* (Claysong's, not upstream's: PROVENANCE.md names it with `local:`) The interpreter's translation unit as the game builds
   it: upstream's quickjs.c, unmodified, with one function of Claysong's after it, which needs the context's layout that only
   quickjs.c sees. nx2/build.py and the runtime's tests compile this file in place of quickjs.c.

   claysong_qjs_poll_soon: the interpreter asks the interrupt handler at its next step (a call, or a jump back in a loop)
   instead of after the rest of its 10,000-step count. QuickJS-ng counts steps, not time, and a call of a builtin is one
   step however long it runs, so a loop of slow builtins (a big TypedArray's fill) would run for seconds between two
   asks. host/modapi/worker.c's watchdog calls this from its own thread once a mod's call has run past its budget, and the
   worker pool when it stops a worker (host/modapi/modrt_internal.h, "time").

   The count is a plain int that the interpreter's thread decrements; this stores 0 into it from another thread. A store
   that lands between the decrement's load and its store is lost, so the watchdog stores again at each of its ticks until
   the handler has answered; the handler itself decides, by the call's deadline, so an ask too many costs one look at the
   clock.

   claysong_qjs_poll_every: the interpreter asks the interrupt handler after `steps` more steps (from its own thread: the
   site runtime's fine budget, which sets it before each handler's call and again in each ask, since an ask resets the
   count to upstream's 10,000). */
#include "quickjs.c"

void claysong_qjs_poll_soon(JSContext *ctx) {
    if (ctx) __atomic_store_n(&ctx->interrupt_counter, 0, __ATOMIC_RELAXED);
}

void claysong_qjs_poll_every(JSContext *ctx, int steps) {
    if (ctx && steps > 0) __atomic_store_n(&ctx->interrupt_counter, steps, __ATOMIC_RELAXED);
}
