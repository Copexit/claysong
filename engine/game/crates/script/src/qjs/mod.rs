//! QuickJS-ng behind a safe layer: the only module of the crate with `unsafe` (each block with its `SAFETY:` line).
//!
//! [`sys`] declares the C; this module wraps it in types whose use cannot break QuickJS's rules:
//!
//! - [`Context`]: one interpreter (a `JSRuntime` and its one `JSContext`), counted: every [`Val`] holds a reference to
//!   it, so the context is freed only after the last value made in it (and the runtime after the context);
//! - [`Val`]: one value, owned: dropping it frees it, cloning it duplicates it;
//! - [`Atom`]: one atom, owned the same way;
//! - native functions ([`Context::new_function`]) are Rust closures; a closure never holds a [`Val`] (it would keep
//!   its own context alive): what it needs of the runtime it reaches through a `Weak` it captures;
//! - the runtime's own callbacks (the interrupt, unhandled rejections, module names and loads) go to the [`Hooks`]
//!   the runtime is given, held weakly.
//!
//! An allocation of the interpreter is charged to a [`HeapCounter`] (our allocator: [`alloc`]), so a mod's heap and
//! its workers' are one budget. Every function here is for the thread that holds the context; [`Detached`] moves a
//! worker's runtime between the pool's threads, one at a time.

mod alloc;
pub(crate) mod lend;
pub mod sys;

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use crate::heap::HeapCounter;

pub(crate) use alloc::AllocState;

/// An exception is pending in the context (the C API's `JS_EXCEPTION`): the caller gives it on, or takes it with
/// [`Context::take_exception`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Thrown;

/// What a call into the interpreter gives: the value, or a pending exception.
pub type JsResult<T> = Result<T, Thrown>;

/// The runtime's callbacks, which the interpreter calls on its own thread.
pub(crate) trait Hooks {
    /// The interrupt's poll: `true` stops the running code with an uncatchable error.
    fn interrupt(&self) -> bool;
    /// A promise was rejected with nothing to handle it (`handled` false), or a handler came for one later (true).
    fn rejection(&self, cx: &Context, promise: &Val, reason: &Val, handled: bool);
    /// An import's specifier, from the module `base`, as the module's name (or the exception thrown).
    fn normalize(&self, cx: &Context, base: &str, name: &str) -> JsResult<String>;
    /// The module of that (normalized) name, with the import's `with { ... }` attributes (undefined for none).
    fn load(&self, cx: &Context, name: &str, attributes: &Val) -> JsResult<ModuleDef>;
}

/// A module the context keeps (its pointer is the context's).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ModuleDef(*mut sys::JSModuleDef);

/// What the context's handle class keeps inside a handle's object: its type, id and generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub(crate) struct HandleData {
    pub ty: u32,
    pub id: u32,
    pub generation: u32,
}

/// A promise's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PromiseState {
    /// Not settled.
    Pending,
    /// Resolved.
    Fulfilled,
    /// Rejected.
    Rejected,
    /// Not a promise.
    NotAPromise,
}

/// What running one queued job did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Job {
    /// No job was queued.
    None,
    /// One ran.
    Ran,
    /// One threw: its exception is pending.
    Threw,
}

/// How a module made by the host gives its exports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModuleKind {
    /// The private value's own enumerable members, each an export, and the value itself as `default` (the API's
    /// modules, the JavaScript ones the host ships).
    Members,
    /// The private value as `default` alone (a JSON module, `claysong/testing`'s run).
    Default,
    /// The private value's own enumerable members, each an export, and nothing more (the mod tool's synthetic modules,
    /// whose maker names `default` itself when it wants one).
    Own,
}

struct RtInner {
    rt: *mut sys::JSRuntime,
    alloc: Box<AllocState>,
    hooks: RefCell<Option<Weak<dyn Hooks>>>,
}

impl Drop for RtInner {
    fn drop(&mut self) {
        // SAFETY: the runtime's only context was freed before (CxInner holds this Rc and drops it last); the collector
        // runs first so cycles are given back, as the C's modrt_destroy did.
        unsafe {
            sys::JS_RunGC(self.rt);
            sys::JS_FreeRuntime(self.rt);
        }
    }
}

struct CxInner {
    cx: *mut sys::JSContext,
    rt: Rc<RtInner>,
    handle_class: sys::JSClassID,
}

impl Drop for CxInner {
    fn drop(&mut self) {
        // SAFETY: the last Rc of the context is going: no value of it is left (each holds an Rc), so it is freed.
        unsafe {
            sys::JS_SetContextOpaque(self.cx, std::ptr::null_mut());
            sys::JS_FreeContext(self.cx);
        }
    }
}

/// One interpreter: a QuickJS-ng runtime and its one context, shared by every value made in it.
#[derive(Clone)]
pub(crate) struct Context {
    inner: Rc<CxInner>,
}

/// One value of a context, owned.
pub(crate) struct Val {
    cx: Rc<CxInner>,
    v: sys::JSValue,
}

impl Drop for Val {
    fn drop(&mut self) {
        // SAFETY: the value is owned by this Val and its context is alive (this Val holds it).
        unsafe { sys::JS_FreeValue(self.cx.cx, self.v) }
    }
}

impl Clone for Val {
    fn clone(&self) -> Self {
        // SAFETY: a new reference to a live value of a live context.
        let v = unsafe { sys::JS_DupValue(self.cx.cx, self.v) };
        Self { cx: Rc::clone(&self.cx), v }
    }
}

impl std::fmt::Debug for Val {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // SAFETY: a tag test of a live value.
        write!(f, "Val(tag {})", unsafe { sys::lsq_tag(self.v) })
    }
}

/// One atom (an interned property name) of a context, owned.
pub(crate) struct Atom {
    cx: Rc<CxInner>,
    a: sys::JSAtom,
}

impl Drop for Atom {
    fn drop(&mut self) {
        // SAFETY: the atom is owned by this Atom and its context is alive.
        unsafe { sys::JS_FreeAtom(self.cx.cx, self.a) }
    }
}

impl Clone for Atom {
    fn clone(&self) -> Self {
        // SAFETY: a new reference to a live atom.
        let a = unsafe { sys::JS_DupAtom(self.cx.cx, self.a) };
        Self { cx: Rc::clone(&self.cx), a }
    }
}

/// An own property's name: its atom, and its text (`Err` with the bytes when it is not UTF-8: a lone surrogate).
pub(crate) struct Key {
    pub atom: Atom,
    pub name: Result<String, Vec<u8>>,
}

/// An own property as `Object.getOwnPropertyDescriptor` gives it.
pub(crate) enum Own {
    /// A data property and its value.
    Value(Val),
    /// A getter or setter.
    Accessor,
}

fn text(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: QuickJS hands its callbacks NUL-terminated strings that live for the call; copied at once.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

/// A Rust string as a C string, with interior NULs dropped (a name never holds one on purpose).
fn cstring(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

/// The context behind a callback's raw pointer, as a counted handle.
///
/// # Safety
/// `cx` must be a context made by [`Context::new`] that is alive (the callback runs inside it).
unsafe fn context_of(cx: *mut sys::JSContext) -> Option<Context> {
    // SAFETY: the opaque is the CxInner the context's Context made (Rc::as_ptr), alive while the context is.
    let p = unsafe { sys::JS_GetContextOpaque(cx) }.cast::<CxInner>().cast_const();
    if p.is_null() {
        return None;
    }
    // SAFETY: p came from Rc::as_ptr of a live Rc<CxInner>: a new strong reference is made and owned here.
    unsafe {
        Rc::increment_strong_count(p);
        Some(Context { inner: Rc::from_raw(p) })
    }
}

fn hooks_of(rt: *mut sys::JSRuntime) -> Option<Rc<dyn Hooks>> {
    // SAFETY: the runtime's opaque is its RtInner (set at Context::new), alive while the runtime is.
    let inner = unsafe { sys::JS_GetRuntimeOpaque(rt) }.cast::<RtInner>().cast_const();
    if inner.is_null() {
        return None;
    }
    // SAFETY: as above; only a shared borrow, and the RefCell is borrowed for the clone alone.
    let weak = unsafe { &*inner }.hooks.borrow().clone();
    weak.and_then(|w| w.upgrade())
}

unsafe extern "C" fn on_interrupt(_cx: *mut sys::JSContext, opaque: *mut c_void) -> c_int {
    // (opaque is the runtime's pointer: hooks_of reads its RtInner)
    hooks_of(opaque.cast()).is_some_and(|h| h.interrupt()).into()
}

unsafe extern "C" fn on_rejection(
    cx: *mut sys::JSContext,
    promise: sys::JSValue,
    reason: sys::JSValue,
    handled: bool,
    opaque: *mut c_void,
) {
    // SAFETY: the callback runs inside the context.
    let Some(c) = (unsafe { context_of(cx) }) else { return };
    let Some(h) = hooks_of(opaque.cast()) else { return };
    let promise = c.dup(promise);
    let reason = c.dup(reason);
    h.rejection(&c, &promise, &reason, handled);
}

unsafe extern "C" fn on_normalize(
    cx: *mut sys::JSContext,
    base: *const c_char,
    name: *const c_char,
    _opaque: *mut c_void,
) -> *mut c_char {
    // SAFETY: the callback runs inside the context.
    let Some(c) = (unsafe { context_of(cx) }) else { return std::ptr::null_mut() };
    // SAFETY: the context's runtime, alive.
    let Some(h) = hooks_of(unsafe { sys::JS_GetRuntime(cx) }) else { return std::ptr::null_mut() };
    match h.normalize(&c, &text(base), &text(name)) {
        // SAFETY: the callback's own context.
        Ok(n) => unsafe { js_cstring(cx, &n) },
        Err(Thrown) => std::ptr::null_mut(),
    }
}

/// A normalizer's result: the name copied into memory of the context's (`js_malloc`), as QuickJS frees it with
/// `js_free`; null when it could not be had.
///
/// # Safety
/// `cx` must be a live context, on its thread.
unsafe fn js_cstring(cx: *mut sys::JSContext, s: &str) -> *mut c_char {
    let n = cstring(s);
    let bytes = n.as_bytes_with_nul();
    // SAFETY: the block is the length of the copy; the caller's contract for cx.
    unsafe {
        let p = sys::js_malloc(cx, bytes.len()).cast::<u8>();
        if p.is_null() {
            return std::ptr::null_mut();
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        p.cast()
    }
}

unsafe extern "C" fn on_load(
    cx: *mut sys::JSContext,
    name: *const c_char,
    _opaque: *mut c_void,
    attributes: sys::JSValue,
) -> *mut sys::JSModuleDef {
    // SAFETY: the callback runs inside the context.
    let Some(c) = (unsafe { context_of(cx) }) else { return std::ptr::null_mut() };
    // SAFETY: the context's runtime, alive.
    let Some(h) = hooks_of(unsafe { sys::JS_GetRuntime(cx) }) else { return std::ptr::null_mut() };
    let attributes = c.dup(attributes);
    match h.load(&c, &text(name), &attributes) {
        Ok(ModuleDef(p)) => p,
        Err(Thrown) => std::ptr::null_mut(),
    }
}

/// `import()`: refused, always. A mod's modules are its static imports (spec 7.2), read before its entry runs; a
/// dynamic import would read and compile a file in a job, in native code that no budget interrupts.
unsafe extern "C" fn on_dynamic_import(
    cx: *mut sys::JSContext,
    base: *const c_char,
    name: *const c_char,
    token: sys::JSValue,
    _attributes: sys::JSValue,
    _opaque: *mut c_void,
) {
    let msg = cstring(&format!(
        "import(\"{}\") in {}: a mod's modules are its static imports; import() is not available",
        text(name),
        text(base)
    ));
    // SAFETY: the callback runs inside the context; the token's ownership is ours to give to JS_FinishDynamicImport
    // with the exception just thrown, as the header asks.
    unsafe {
        sys::lsq_throw_type(cx, msg.as_ptr());
        let exc = sys::JS_GetException(cx);
        sys::JS_FinishDynamicImport(cx, token, sys::lsq_exception(), exc);
    }
}

unsafe extern "C" fn handle_finalizer(rt: *mut sys::JSRuntime, obj: sys::JSValue) {
    // SAFETY: the object is of the handle class (the finalizer is the class's); its opaque, when set, is the block
    // js_malloc'd by set_handle. Read without the runtime's RtInner, which JS_FreeRuntime may be running this from
    // inside of (its drop holds it as &mut).
    unsafe {
        let mut class: sys::JSClassID = 0;
        let p = sys::JS_GetAnyOpaque(obj, &raw mut class);
        if !p.is_null() {
            sys::js_free_rt(rt, p);
        }
    }
}

/// A native function: a Rust closure the interpreter calls with `this` and its arguments.
type NativeFn = dyn Fn(&Context, &Val, &[Val]) -> JsResult<Val>;

unsafe extern "C" fn closure_trampoline(
    cx: *mut sys::JSContext,
    this: sys::JSValue,
    argc: c_int,
    argv: *mut sys::JSValue,
    _magic: c_int,
    opaque: *mut c_void,
) -> sys::JSValue {
    // SAFETY: the closure runs inside its context.
    let Some(c) = (unsafe { context_of(cx) }) else {
        // (a function of a context disposed since: an error thrown, never an exception with nothing pending)
        // SAFETY: cx is the live context the call runs in; the message is NUL-terminated.
        return unsafe {
            sys::lsq_throw_reference(cx, c"this context was disposed: its functions do nothing".as_ptr())
        };
    };
    // SAFETY: opaque is the Box<Box<NativeFn>> made by new_function, alive until the function object's finalizer.
    let f = unsafe { &*opaque.cast::<Box<NativeFn>>() };
    let this = c.dup(this);
    let n = usize::try_from(argc).unwrap_or(0);
    let args: Vec<Val> = (0..n)
        // SAFETY: argv holds argc values for the length of the call.
        .map(|i| c.dup(unsafe { *argv.add(i) }))
        .collect();
    match f(&c, &this, &args) {
        Ok(v) => v.into_raw(),
        // SAFETY: a constant.
        Err(Thrown) => unsafe { sys::lsq_exception() },
    }
}

unsafe extern "C" fn closure_finalize(opaque: *mut c_void) {
    if !opaque.is_null() {
        // SAFETY: the Box new_function leaked, given back once by QuickJS when the function object goes.
        drop(unsafe { Box::from_raw(opaque.cast::<Box<NativeFn>>()) });
    }
}

unsafe extern "C" fn module_init_members(cx: *mut sys::JSContext, m: *mut sys::JSModuleDef) -> c_int {
    // SAFETY: the module's init runs inside its context.
    let Some(c) = (unsafe { context_of(cx) }) else { return -1 };
    // SAFETY: m is the module being evaluated; its private value is the object new_module gave it.
    let obj = c.own(unsafe { sys::JS_GetModulePrivateValue(cx, m) });
    let Ok(keys) = c.own_keys(&obj) else { return -1 };
    for k in keys {
        let Ok(name) = k.name else { return -1 };
        let Ok(v) = c.get_atom(&obj, &k.atom) else { return -1 };
        if c.set_module_export(ModuleDef(m), &name, v).is_err() {
            return -1;
        }
    }
    if c.set_module_export(ModuleDef(m), "default", obj).is_err() {
        return -1;
    }
    0
}

unsafe extern "C" fn module_init_default(cx: *mut sys::JSContext, m: *mut sys::JSModuleDef) -> c_int {
    // SAFETY: as module_init_members.
    let Some(c) = (unsafe { context_of(cx) }) else { return -1 };
    // SAFETY: as module_init_members.
    let v = c.own(unsafe { sys::JS_GetModulePrivateValue(cx, m) });
    if c.set_module_export(ModuleDef(m), "default", v).is_err() { -1 } else { 0 }
}

unsafe extern "C" fn module_init_own(cx: *mut sys::JSContext, m: *mut sys::JSModuleDef) -> c_int {
    // SAFETY: as module_init_members.
    let Some(c) = (unsafe { context_of(cx) }) else { return -1 };
    // SAFETY: as module_init_members.
    let obj = c.own(unsafe { sys::JS_GetModulePrivateValue(cx, m) });
    let Ok(keys) = c.own_keys(&obj) else { return -1 };
    for k in keys {
        let Ok(name) = k.name else { return -1 };
        let Ok(v) = c.get_atom(&obj, &k.atom) else { return -1 };
        if c.set_module_export(ModuleDef(m), &name, v).is_err() {
            return -1;
        }
    }
    0
}

/// A raw context of `rt` with the intrinsics a mod has (see [`Context::new`]); null when it could not be made.
///
/// # Safety
/// `rt` must be a live runtime of this module's, on its thread.
unsafe fn context_with_intrinsics(rt: *mut sys::JSRuntime) -> *mut sys::JSContext {
    // SAFETY: the caller's contract; on failure the context is freed here.
    unsafe {
        let cx = sys::JS_NewContextRaw(rt);
        if cx.is_null() {
            return cx;
        }
        let failed = sys::JS_AddIntrinsicBaseObjects(cx) != 0
            || sys::JS_AddIntrinsicDate(cx) != 0
            || sys::JS_AddIntrinsicEval(cx) != 0
            || sys::JS_AddIntrinsicRegExp(cx) != 0
            || sys::JS_AddIntrinsicJSON(cx) != 0
            || sys::JS_AddIntrinsicProxy(cx) != 0
            || sys::JS_AddIntrinsicMapSet(cx) != 0
            || sys::JS_AddIntrinsicTypedArrays(cx) != 0
            || sys::JS_AddIntrinsicPromise(cx) != 0
            || sys::JS_AddIntrinsicWeakRef(cx) != 0;
        if failed {
            sys::JS_FreeContext(cx);
            return std::ptr::null_mut();
        }
        cx
    }
}

/// The interpreter's handle for the watchdog's thread: asks it to poll its interrupt at its next step.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PollTarget(*mut sys::JSContext);

// SAFETY: the pointer is only ever given to claysong_qjs_poll_soon, which any thread may call on a live context (a
// relaxed store into its step count); the watchdog drops the target (under its registry's lock) before the context
// is freed (crate::watchdog).
unsafe impl Send for PollTarget {}
// SAFETY: as above.
unsafe impl Sync for PollTarget {}

impl PollTarget {
    /// Has the interpreter ask its interrupt handler at its next step instead of after the rest of its 10,000.
    pub fn poll_soon(self) {
        // SAFETY: see the Send impl: the context is alive while the watchdog holds its target.
        unsafe { sys::claysong_qjs_poll_soon(self.0) }
    }

    /// Has the interpreter ask its interrupt handler after `steps` more steps (each ask resets the count to 10,000,
    /// so a fine budget sets it again in each ask). The interpreter's own thread only, on a live context.
    pub fn poll_every(self, steps: i32) {
        // SAFETY: the context is alive (the caller's, on its thread).
        unsafe { sys::claysong_qjs_poll_every(self.0, steps) }
    }
}

/// A worker's runtime, which the pool moves between its threads (one at a time, under the pool's lock).
pub(crate) struct Detached<T>(pub T);

// SAFETY: only crate::worker makes one, around a worker's whole runtime: every Rc of its context and state belongs to
// that runtime's own object graph (its state and the closures of its own heap), and no clone of one is kept outside
// it, so the graph moves whole; the pool hands it to one thread at a time under a mutex, which orders the moves.
unsafe impl<T> Send for Detached<T> {}

impl Context {
    /// A new interpreter: its heap charged to `heap` (and `refused` marked on this runtime when an allocation is
    /// refused), its stack check at `stack` bytes, its callbacks given to `hooks`; the intrinsics of
    /// `JS_NewContext` but `performance`, `atob`/`btoa` and `DOMException` (the language and nothing of a host). Eval
    /// stays an intrinsic, since modules are compiled through it: the prelude takes it from the script. `None` when
    /// it could not be made (out of memory).
    pub fn new(heap: Arc<HeapCounter>, stack: usize) -> Option<Self> {
        let alloc = Box::new(AllocState::new(heap));
        let mf = alloc::functions();
        // SAFETY: the malloc functions are copied by the runtime; their opaque is the AllocState, boxed so its address
        // stays while the runtime lives (RtInner owns both, and frees the runtime first).
        let rt = unsafe { sys::JS_NewRuntime2(&raw const mf, (&raw const *alloc).cast_mut().cast()) };
        if rt.is_null() {
            return None;
        }
        let rt_inner = Rc::new(RtInner { rt, alloc, hooks: RefCell::new(None) });
        // SAFETY: a new runtime of ours, configured before any context: its opaque is its RtInner (alive while the
        // runtime is: RtInner frees it), the callbacks are this module's.
        unsafe {
            sys::JS_SetRuntimeOpaque(rt, Rc::as_ptr(&rt_inner).cast_mut().cast());
            sys::JS_SetMaxStackSize(rt, stack);
            sys::JS_UpdateStackTop(rt);
            sys::JS_SetInterruptHandler(rt, Some(on_interrupt), rt.cast());
            sys::JS_SetHostPromiseRejectionTracker(rt, Some(on_rejection), rt.cast());
            sys::JS_SetModuleLoaderFunc2(rt, Some(on_normalize), Some(on_load), std::ptr::null(), std::ptr::null_mut());
            sys::JS_SetDynamicImportFunc(rt, Some(on_dynamic_import), std::ptr::null_mut());
            sys::JS_SetCanBlock(rt, false);
        }
        // the handle class, registered once a runtime
        let mut class: sys::JSClassID = 0;
        let def = sys::JSClassDef {
            class_name: c"Handle".as_ptr(),
            finalizer: Some(handle_finalizer),
            gc_mark: std::ptr::null(),
            call: std::ptr::null(),
            exotic: std::ptr::null(),
        };
        // SAFETY: a class id made and registered on the runtime, before any context, as the header asks.
        let ok =
            unsafe { sys::JS_NewClassID(rt, &raw mut class) != 0 && sys::JS_NewClass(rt, class, &raw const def) >= 0 };
        if !ok {
            return None;
        }
        // SAFETY: a raw context with the intrinsics a mod has, of the runtime just made; on failure it is freed before
        // the runtime (rt_inner drops after).
        let cx = unsafe { context_with_intrinsics(rt) };
        if cx.is_null() {
            return None;
        }
        let inner = Rc::new(CxInner { cx, rt: rt_inner, handle_class: class });
        // SAFETY: the opaque is the CxInner, alive while the context is (CxInner frees it, clearing this first).
        unsafe { sys::JS_SetContextOpaque(cx, Rc::as_ptr(&inner).cast_mut().cast()) };
        Some(Self { inner })
    }

    /// The runtime's callbacks from now on (held weakly: a runtime never keeps its owner alive).
    pub fn set_hooks(&self, hooks: Weak<dyn Hooks>) {
        *self.inner.rt.hooks.borrow_mut() = Some(hooks);
    }

    /// The watchdog's handle on this interpreter.
    pub fn poll_target(&self) -> PollTarget {
        PollTarget(self.inner.cx)
    }

    /// Whether an allocation was refused since the last look (cleared when `take`).
    pub fn heap_refused(&self, take: bool) -> bool {
        self.inner.rt.alloc.refused(take)
    }

    /// The counter this interpreter's allocations are charged to.
    pub fn heap(&self) -> &Arc<HeapCounter> {
        self.inner.rt.alloc.counter()
    }

    // ---- the runtime's controls

    /// The stack check anchored here (at each entry from the host: the thread or its depth may differ).
    pub fn update_stack_top(&self) {
        // SAFETY: a live runtime, on its thread.
        unsafe { sys::JS_UpdateStackTop(self.inner.rt.rt) }
    }

    /// The garbage collector run now.
    pub fn run_gc(&self) {
        // SAFETY: a live runtime, on its thread, outside a callback of the collector.
        unsafe { sys::JS_RunGC(self.inner.rt.rt) }
    }

    /// QuickJS-ng's own collector threshold.
    pub fn gc_threshold(&self) -> usize {
        // SAFETY: a read of a live runtime's field.
        unsafe { sys::JS_GetGCThreshold(self.inner.rt.rt) }
    }

    /// QuickJS-ng's own collector threshold set.
    pub fn set_gc_threshold(&self, n: usize) {
        // SAFETY: a write of a live runtime's field.
        unsafe { sys::JS_SetGCThreshold(self.inner.rt.rt, n) }
    }

    /// Whether a job (a promise reaction, a module's evaluation) is queued.
    pub fn job_pending(&self) -> bool {
        // SAFETY: a live runtime.
        unsafe { sys::JS_IsJobPending(self.inner.rt.rt) }
    }

    /// One queued job run.
    pub fn run_job(&self) -> Job {
        let mut pctx: *mut sys::JSContext = std::ptr::null_mut();
        // SAFETY: a live runtime with this one context: a job that threw leaves its exception on it.
        match unsafe { sys::JS_ExecutePendingJob(self.inner.rt.rt, &raw mut pctx) } {
            0 => Job::None,
            r if r > 0 => Job::Ran,
            _ => Job::Threw,
        }
    }

    // ---- values

    fn own(&self, v: sys::JSValue) -> Val {
        Val { cx: Rc::clone(&self.inner), v }
    }

    fn dup(&self, v: sys::JSValue) -> Val {
        // SAFETY: a new reference to a value of this context the caller holds.
        self.own(unsafe { sys::JS_DupValue(self.inner.cx, v) })
    }

    fn wrap(&self, v: sys::JSValue) -> JsResult<Val> {
        // SAFETY: a tag test.
        if unsafe { sys::lsq_is_exception(v) } != 0 { Err(Thrown) } else { Ok(self.own(v)) }
    }

    fn status(r: c_int) -> JsResult<()> {
        if r < 0 { Err(Thrown) } else { Ok(()) }
    }

    /// `undefined`.
    pub fn undefined(&self) -> Val {
        // SAFETY: a constant.
        self.own(unsafe { sys::lsq_undefined() })
    }

    /// `null`.
    pub fn null(&self) -> Val {
        // SAFETY: a constant.
        self.own(unsafe { sys::lsq_null() })
    }

    /// A boolean.
    pub fn bool(&self, b: bool) -> Val {
        // SAFETY: a value made from a C int.
        self.own(unsafe { sys::lsq_new_bool(self.inner.cx, c_int::from(b)) })
    }

    /// A number held as an int32.
    pub fn int32(&self, n: i32) -> Val {
        // SAFETY: a value made from an int.
        self.own(unsafe { sys::lsq_new_int32(self.inner.cx, n) })
    }

    /// A number from an `i64` (an int32 when it fits, else a float64, as `JS_NewInt64`).
    pub fn int64(&self, n: i64) -> Val {
        // SAFETY: a value made from an int.
        self.own(unsafe { sys::lsq_new_int64(self.inner.cx, n) })
    }

    /// A number from a `u32`.
    pub fn uint32(&self, n: u32) -> Val {
        // SAFETY: a value made from an int.
        self.own(unsafe { sys::lsq_new_uint32(self.inner.cx, n) })
    }

    /// A float64.
    pub fn float64(&self, n: f64) -> Val {
        // SAFETY: a value made from a double.
        self.own(unsafe { sys::lsq_new_float64(self.inner.cx, n) })
    }

    /// A string of UTF-8 text.
    pub fn string(&self, s: &str) -> JsResult<Val> {
        // SAFETY: the bytes and length of a str.
        self.wrap(unsafe { sys::JS_NewStringLen(self.inner.cx, s.as_ptr().cast(), s.len()) })
    }

    /// A new plain object.
    pub fn new_object(&self) -> JsResult<Val> {
        // SAFETY: a live context.
        self.wrap(unsafe { sys::JS_NewObject(self.inner.cx) })
    }

    /// A new object of that prototype (`null` for none).
    pub fn new_object_proto(&self, proto: &Val) -> JsResult<Val> {
        // SAFETY: proto is a value of this context, borrowed.
        self.wrap(unsafe { sys::JS_NewObjectProto(self.inner.cx, proto.v) })
    }

    /// A new array.
    pub fn new_array(&self) -> JsResult<Val> {
        // SAFETY: a live context.
        self.wrap(unsafe { sys::JS_NewArray(self.inner.cx) })
    }

    /// A new `ArrayBuffer` holding a copy of `b`.
    pub fn array_buffer(&self, b: &[u8]) -> JsResult<Val> {
        // SAFETY: the slice's bytes, copied by QuickJS.
        self.wrap(unsafe { sys::JS_NewArrayBufferCopy(self.inner.cx, b.as_ptr(), b.len()) })
    }

    /// A new `Uint8Array` over a new buffer holding a copy of `b`.
    pub fn uint8_array(&self, b: &[u8]) -> JsResult<Val> {
        // SAFETY: the slice's bytes, copied by QuickJS.
        self.wrap(unsafe { sys::JS_NewUint8ArrayCopy(self.inner.cx, b.as_ptr(), b.len()) })
    }

    /// A new plain `Error`.
    pub fn new_error(&self) -> JsResult<Val> {
        // SAFETY: a live context.
        self.wrap(unsafe { sys::JS_NewError(self.inner.cx) })
    }

    /// The global object.
    pub fn global(&self) -> Val {
        // SAFETY: a new reference to the global.
        self.own(unsafe { sys::JS_GetGlobalObject(self.inner.cx) })
    }

    // ---- tests of a value (no code runs)

    /// Whether it is `undefined`.
    pub fn is_undefined(&self, v: &Val) -> bool {
        // SAFETY: a tag test.
        unsafe { sys::lsq_is_undefined(v.v) != 0 }
    }
    /// Whether it is `null`.
    pub fn is_null(&self, v: &Val) -> bool {
        // SAFETY: a tag test.
        unsafe { sys::lsq_is_null(v.v) != 0 }
    }
    /// Whether it is a boolean.
    pub fn is_bool(&self, v: &Val) -> bool {
        // SAFETY: a tag test.
        unsafe { sys::lsq_is_bool(v.v) != 0 }
    }
    /// Whether it is a number (an int or a float64).
    pub fn is_number(&self, v: &Val) -> bool {
        // SAFETY: a tag test.
        unsafe { sys::lsq_is_number(v.v) != 0 }
    }
    /// Whether it is a number the engine holds as an int32.
    pub fn as_int(&self, v: &Val) -> Option<i32> {
        // SAFETY: a tag test, then the int of an int-tagged value.
        unsafe { (sys::lsq_is_int(v.v) != 0).then(|| sys::lsq_get_int(v.v)) }
    }
    /// Whether it is a string.
    pub fn is_string(&self, v: &Val) -> bool {
        // SAFETY: a tag test.
        unsafe { sys::lsq_is_string(v.v) != 0 }
    }
    /// Whether it is a symbol.
    pub fn is_symbol(&self, v: &Val) -> bool {
        // SAFETY: a tag test.
        unsafe { sys::lsq_is_symbol(v.v) != 0 }
    }
    /// Whether it is a BigInt.
    pub fn is_bigint(&self, v: &Val) -> bool {
        // SAFETY: a tag test.
        unsafe { sys::lsq_is_bigint(v.v) != 0 }
    }
    /// Whether it is an object (functions included).
    pub fn is_object(&self, v: &Val) -> bool {
        // SAFETY: a tag test.
        unsafe { sys::lsq_is_object(v.v) != 0 }
    }
    /// Whether it is a function.
    pub fn is_function(&self, v: &Val) -> bool {
        // SAFETY: a class test of a live value.
        unsafe { sys::JS_IsFunction(self.inner.cx, v.v) }
    }
    /// Whether it is an array.
    pub fn is_array(&self, v: &Val) -> bool {
        // SAFETY: a class test.
        unsafe { sys::JS_IsArray(v.v) }
    }
    /// Whether it is a Proxy.
    pub fn is_proxy(&self, v: &Val) -> bool {
        // SAFETY: a class test.
        unsafe { sys::JS_IsProxy(v.v) }
    }
    /// Whether it is an Error.
    pub fn is_error(&self, v: &Val) -> bool {
        // SAFETY: a class test.
        unsafe { sys::JS_IsError(v.v) }
    }
    /// Whether it is a Promise.
    pub fn is_promise(&self, v: &Val) -> bool {
        // SAFETY: a class test.
        unsafe { sys::JS_IsPromise(v.v) }
    }
    /// Whether it is an `ArrayBuffer`.
    pub fn is_array_buffer(&self, v: &Val) -> bool {
        // SAFETY: a class test.
        unsafe { sys::JS_IsArrayBuffer(v.v) }
    }
    /// Whether it is a `Uint8Array`.
    pub fn is_uint8_array(&self, v: &Val) -> bool {
        // SAFETY: a class test.
        unsafe { sys::JS_GetTypedArrayType(v.v) == sys::JS_TYPED_ARRAY_UINT8 }
    }
    /// Whether it is a typed array of any kind.
    pub fn is_typed_array(&self, v: &Val) -> bool {
        // SAFETY: a class test.
        unsafe { sys::JS_GetTypedArrayType(v.v) >= 0 }
    }
    /// `a === b`.
    pub fn strict_eq(&self, a: &Val, b: &Val) -> bool {
        // SAFETY: two live values, borrowed.
        unsafe { sys::JS_IsStrictEqual(self.inner.cx, a.v, b.v) }
    }
    /// Whether both are the same object.
    pub fn same_object(&self, a: &Val, b: &Val) -> bool {
        // SAFETY: tag tests and a pointer compare.
        unsafe { sys::lsq_is_object(a.v) != 0 && sys::lsq_is_object(b.v) != 0 && sys::lsq_same_ptr(a.v, b.v) != 0 }
    }

    // ---- conversions (they may run the script's code: valueOf, toString)

    /// The value as text (`String(v)`): `Ok(Err(bytes))` when it is not UTF-8 (a lone surrogate, as WTF-8).
    pub fn to_text(&self, v: &Val) -> JsResult<Result<String, Vec<u8>>> {
        let mut len = 0usize;
        // SAFETY: the string is the context's until JS_FreeCString; copied before.
        unsafe {
            let p = sys::JS_ToCStringLen2(self.inner.cx, &raw mut len, v.v, false);
            if p.is_null() {
                return Err(Thrown);
            }
            let bytes = std::slice::from_raw_parts(p.cast::<u8>(), len).to_vec();
            sys::JS_FreeCString(self.inner.cx, p);
            Ok(String::from_utf8(bytes).map_err(std::string::FromUtf8Error::into_bytes))
        }
    }

    /// The value as text, lossy for a lone surrogate.
    pub fn to_string_lossy(&self, v: &Val) -> JsResult<String> {
        Ok(match self.to_text(v)? {
            Ok(s) => s,
            Err(b) => String::from_utf8_lossy(&b).into_owned(),
        })
    }

    /// `+v` as a double.
    pub fn to_f64(&self, v: &Val) -> JsResult<f64> {
        let mut d = 0.0;
        // SAFETY: a live value; d is written.
        Self::status(unsafe { sys::JS_ToFloat64(self.inner.cx, &raw mut d, v.v) })?;
        Ok(d)
    }

    /// `v | 0`.
    pub fn to_i32(&self, v: &Val) -> JsResult<i32> {
        let mut n = 0;
        // SAFETY: a live value; n is written.
        Self::status(unsafe { sys::JS_ToInt32(self.inner.cx, &raw mut n, v.v) })?;
        Ok(n)
    }

    /// `!!v`.
    pub fn to_bool(&self, v: &Val) -> JsResult<bool> {
        // SAFETY: a live value.
        let r = unsafe { sys::JS_ToBool(self.inner.cx, v.v) };
        if r < 0 { Err(Thrown) } else { Ok(r > 0) }
    }

    /// A copy of an `ArrayBuffer`'s bytes (whole) or a `Uint8Array`'s, `None` when it is neither, `Err` when it is
    /// detached.
    pub fn bytes_of(&self, v: &Val) -> JsResult<Option<Vec<u8>>> {
        let whole = self.is_array_buffer(v);
        if !whole && !self.is_uint8_array(v) {
            return Ok(None);
        }
        let mut size = 0usize;
        // SAFETY: the buffer's bytes are read while the value is held and no code runs; copied at once.
        unsafe {
            let p = if whole {
                sys::JS_GetArrayBuffer(self.inner.cx, &raw mut size, v.v)
            } else {
                sys::JS_GetUint8Array(self.inner.cx, &raw mut size, v.v)
            };
            if p.is_null() {
                if sys::JS_HasException(self.inner.cx) {
                    return Err(Thrown);
                }
                return Ok(Some(Vec::new()));
            }
            Ok(Some(std::slice::from_raw_parts(p, size).to_vec()))
        }
    }

    // ---- properties

    /// `obj[name]`.
    pub fn get(&self, obj: &Val, name: &str) -> JsResult<Val> {
        let n = cstring(name);
        // SAFETY: a live object and a NUL-terminated name.
        self.wrap(unsafe { sys::JS_GetPropertyStr(self.inner.cx, obj.v, n.as_ptr()) })
    }

    /// `obj[atom]`.
    pub fn get_atom(&self, obj: &Val, a: &Atom) -> JsResult<Val> {
        // SAFETY: a live object and atom.
        self.wrap(unsafe { sys::JS_GetProperty(self.inner.cx, obj.v, a.a) })
    }

    /// `obj[i]`.
    pub fn get_index(&self, obj: &Val, i: i64) -> JsResult<Val> {
        // SAFETY: a live object.
        self.wrap(unsafe { sys::JS_GetPropertyInt64(self.inner.cx, obj.v, i) })
    }

    /// `obj[i] = v` (a set: setters run).
    pub fn set_index(&self, obj: &Val, i: u32, v: Val) -> JsResult<()> {
        // SAFETY: the value's ownership passes to QuickJS.
        Self::status(unsafe { sys::JS_SetPropertyUint32(self.inner.cx, obj.v, i, v.into_raw()) })
    }

    /// `name in obj` by atom.
    pub fn has_atom(&self, obj: &Val, a: &Atom) -> JsResult<bool> {
        // SAFETY: a live object and atom.
        let r = unsafe { sys::JS_HasProperty(self.inner.cx, obj.v, a.a) };
        if r < 0 { Err(Thrown) } else { Ok(r > 0) }
    }

    /// A property defined with `flags` (`sys::JS_PROP_*`).
    pub fn define(&self, obj: &Val, name: &str, v: Val, flags: i32) -> JsResult<()> {
        let n = cstring(name);
        // SAFETY: the value's ownership passes to QuickJS (also on failure).
        Self::status(unsafe { sys::JS_DefinePropertyValueStr(self.inner.cx, obj.v, n.as_ptr(), v.into_raw(), flags) })
    }

    /// A property defined by atom.
    pub fn define_atom(&self, obj: &Val, a: &Atom, v: Val, flags: i32) -> JsResult<()> {
        // SAFETY: the value's ownership passes to QuickJS (also on failure).
        Self::status(unsafe { sys::JS_DefinePropertyValue(self.inner.cx, obj.v, a.a, v.into_raw(), flags) })
    }

    /// An array element defined.
    pub fn define_index(&self, obj: &Val, i: u32, v: Val, flags: i32) -> JsResult<()> {
        // SAFETY: the value's ownership passes to QuickJS (also on failure).
        Self::status(unsafe { sys::JS_DefinePropertyValueUint32(self.inner.cx, obj.v, i, v.into_raw(), flags) })
    }

    /// The object's own enumerable string keys, in order.
    pub fn own_keys(&self, obj: &Val) -> JsResult<Vec<Key>> {
        let mut tab: *mut sys::JSPropertyEnum = std::ptr::null_mut();
        let mut n = 0u32;
        // SAFETY: the table QuickJS allocates is read, each atom duplicated, then the table freed.
        unsafe {
            let flags = sys::JS_GPN_STRING_MASK | sys::JS_GPN_ENUM_ONLY;
            Self::status(sys::JS_GetOwnPropertyNames(self.inner.cx, &raw mut tab, &raw mut n, obj.v, flags))?;
            let mut out = Vec::with_capacity(n as usize);
            for i in 0..n as usize {
                let a = (*tab.add(i)).atom;
                let atom = Atom { cx: Rc::clone(&self.inner), a: sys::JS_DupAtom(self.inner.cx, a) };
                let name = self.atom_text(&atom);
                out.push(Key { atom, name });
            }
            sys::JS_FreePropertyEnum(self.inner.cx, tab, n);
            Ok(out)
        }
    }

    /// An own property's descriptor, `None` when there is none.
    pub fn own_property(&self, obj: &Val, a: &Atom) -> JsResult<Option<Own>> {
        let mut d = sys::JSPropertyDescriptor {
            flags: 0,
            // SAFETY: constants, written over by QuickJS when it finds the property.
            value: unsafe { sys::lsq_undefined() },
            // SAFETY: as above.
            getter: unsafe { sys::lsq_undefined() },
            // SAFETY: as above.
            setter: unsafe { sys::lsq_undefined() },
        };
        // SAFETY: on 1 the descriptor's three values are ours to free (owned here as Vals).
        let r = unsafe { sys::JS_GetOwnProperty(self.inner.cx, &raw mut d, obj.v, a.a) };
        if r < 0 {
            return Err(Thrown);
        }
        if r == 0 {
            return Ok(None);
        }
        let value = self.own(d.value);
        drop(self.own(d.getter));
        drop(self.own(d.setter));
        Ok(Some(if d.flags & sys::JS_PROP_GETSET != 0 { Own::Accessor } else { Own::Value(value) }))
    }

    /// `Object.getPrototypeOf(v)`.
    pub fn prototype(&self, v: &Val) -> JsResult<Val> {
        // SAFETY: a live value; the result is a new reference.
        self.wrap(unsafe { sys::JS_GetPrototype(self.inner.cx, v.v) })
    }

    /// `ToLength(obj.length)`.
    pub fn length(&self, obj: &Val) -> JsResult<i64> {
        let mut n = 0i64;
        // SAFETY: a live object; n is written.
        Self::status(unsafe { sys::JS_GetLength(self.inner.cx, obj.v, &raw mut n) })?;
        Ok(n)
    }

    /// `Object.freeze(obj)` (shallow).
    pub fn freeze(&self, obj: &Val) -> JsResult<()> {
        // SAFETY: a live object.
        Self::status(unsafe { sys::JS_FreezeObject(self.inner.cx, obj.v) })
    }

    /// `Object.seal(obj)`.
    pub fn seal(&self, obj: &Val) -> JsResult<()> {
        // SAFETY: a live object.
        Self::status(unsafe { sys::JS_SealObject(self.inner.cx, obj.v) })
    }

    // ---- atoms

    /// The atom of a name.
    pub fn atom(&self, name: &str) -> JsResult<Atom> {
        // SAFETY: a live context; the bytes are read for their length only.
        let a = unsafe { sys::JS_NewAtomLen(self.inner.cx, name.as_ptr().cast(), name.len()) };
        if a == sys::JS_ATOM_NULL { Err(Thrown) } else { Ok(Atom { cx: Rc::clone(&self.inner), a }) }
    }

    /// The atom of an index.
    pub fn atom_index(&self, i: u32) -> JsResult<Atom> {
        // SAFETY: a live context.
        let a = unsafe { sys::JS_NewAtomUInt32(self.inner.cx, i) };
        if a == sys::JS_ATOM_NULL { Err(Thrown) } else { Ok(Atom { cx: Rc::clone(&self.inner), a }) }
    }

    /// The atom of a value (a symbol's own atom: `Symbol.dispose`).
    pub fn atom_of(&self, v: &Val) -> JsResult<Atom> {
        // SAFETY: a live value.
        let a = unsafe { sys::JS_ValueToAtom(self.inner.cx, v.v) };
        if a == sys::JS_ATOM_NULL { Err(Thrown) } else { Ok(Atom { cx: Rc::clone(&self.inner), a }) }
    }

    /// An atom's text (`Err` with its bytes when they are not UTF-8).
    pub fn atom_text(&self, a: &Atom) -> Result<String, Vec<u8>> {
        let mut len = 0usize;
        // SAFETY: the string is the context's until JS_FreeCString; copied before.
        unsafe {
            let p = sys::JS_AtomToCStringLen(self.inner.cx, &raw mut len, a.a);
            if p.is_null() {
                if sys::JS_HasException(self.inner.cx) {
                    drop(self.own(sys::JS_GetException(self.inner.cx)));
                }
                return Err(Vec::new());
            }
            let bytes = std::slice::from_raw_parts(p.cast::<u8>(), len).to_vec();
            sys::JS_FreeCString(self.inner.cx, p);
            String::from_utf8(bytes).map_err(std::string::FromUtf8Error::into_bytes)
        }
    }

    // ---- calls and code

    /// `f.call(this, ...args)`.
    pub fn call(&self, f: &Val, this: &Val, args: &[Val]) -> JsResult<Val> {
        let raw: Vec<sys::JSValue> = args.iter().map(|a| a.v).collect();
        let argc = c_int::try_from(raw.len()).unwrap_or(c_int::MAX);
        // SAFETY: the arguments are borrowed for the call (JSValueConst).
        self.wrap(unsafe { sys::JS_Call(self.inner.cx, f.v, this.v, argc, raw.as_ptr()) })
    }

    fn eval(&self, src: &str, name: &str, flags: c_int) -> JsResult<Val> {
        // (QuickJS reads a source up to its length and a NUL after it)
        let mut bytes = Vec::with_capacity(src.len() + 1);
        bytes.extend_from_slice(src.as_bytes());
        bytes.push(0);
        let n = cstring(name);
        // SAFETY: the source is src.len() bytes with a NUL after them; the name is NUL-terminated.
        self.wrap(unsafe { sys::JS_Eval(self.inner.cx, bytes.as_ptr().cast(), src.len(), n.as_ptr(), flags) })
    }

    /// A module compiled from source (not run): its value, which [`Context::module_def`] reads. QuickJS loads and
    /// resolves its imports as it compiles it (the hooks' normalize and load), all the way down.
    pub fn compile_module(&self, src: &str, name: &str) -> JsResult<Val> {
        self.eval(src, name, sys::JS_EVAL_TYPE_MODULE | sys::JS_EVAL_FLAG_COMPILE_ONLY)
    }

    /// Global code run, in strict mode when asked.
    pub fn eval_global(&self, src: &str, name: &str, strict: bool) -> JsResult<Val> {
        let flags = sys::JS_EVAL_TYPE_GLOBAL | if strict { sys::JS_EVAL_FLAG_STRICT } else { 0 };
        self.eval(src, name, flags)
    }

    /// The module of a compiled module's value.
    pub fn module_def(&self, compiled: &Val) -> Option<ModuleDef> {
        // SAFETY: a tag test, then the pointer of a module-tagged value (the context keeps the module).
        unsafe { (sys::lsq_is_module(compiled.v) != 0).then(|| ModuleDef(sys::lsq_get_ptr(compiled.v).cast())) }
    }

    /// A compiled module (or script) run: a module's evaluation gives a promise.
    pub fn eval_function(&self, compiled: Val) -> JsResult<Val> {
        // SAFETY: the compiled value's ownership passes to QuickJS.
        self.wrap(unsafe { sys::JS_EvalFunction(self.inner.cx, compiled.into_raw()) })
    }

    /// A module's namespace object.
    pub fn module_namespace(&self, m: ModuleDef) -> JsResult<Val> {
        // SAFETY: a module of this context.
        self.wrap(unsafe { sys::JS_GetModuleNamespace(self.inner.cx, m.0) })
    }

    /// A module made by the host, named `name`, whose exports come from `private` (as `kind` says), with `exports`
    /// named now (before the importers hero): every name the private value's members give, for [`ModuleKind::Members`].
    pub fn new_module(&self, name: &str, kind: ModuleKind, private: Val, exports: &[String]) -> JsResult<ModuleDef> {
        let n = cstring(name);
        let init: sys::JSModuleInitFunc = match kind {
            ModuleKind::Members => module_init_members,
            ModuleKind::Default => module_init_default,
            ModuleKind::Own => module_init_own,
        };
        // SAFETY: a module made in this context; its export names are NUL-terminated; the private value's ownership
        // passes to the module.
        unsafe {
            let m = sys::JS_NewCModule(self.inner.cx, n.as_ptr(), init);
            if m.is_null() {
                return Err(Thrown);
            }
            for e in exports {
                let e = cstring(e);
                Self::status(sys::JS_AddModuleExport(self.inner.cx, m, e.as_ptr()))?;
            }
            if kind != ModuleKind::Own {
                Self::status(sys::JS_AddModuleExport(self.inner.cx, m, c"default".as_ptr()))?;
            }
            Self::status(sys::JS_SetModulePrivateValue(self.inner.cx, m, private.into_raw()))?;
            Ok(ModuleDef(m))
        }
    }

    fn set_module_export(&self, m: ModuleDef, name: &str, v: Val) -> JsResult<()> {
        let n = cstring(name);
        // SAFETY: the value's ownership passes to the module.
        Self::status(unsafe { sys::JS_SetModuleExport(self.inner.cx, m.0, n.as_ptr(), v.into_raw()) })
    }

    /// A native function, `name` with `length`.
    pub fn new_function<F>(&self, name: &str, length: i32, f: F) -> JsResult<Val>
    where
        F: Fn(&Context, &Val, &[Val]) -> JsResult<Val> + 'static,
    {
        let boxed: Box<Box<NativeFn>> = Box::new(Box::new(f));
        let opaque = Box::into_raw(boxed).cast::<c_void>();
        let n = cstring(name);
        // SAFETY: the closure's box is the function's opaque, given back by closure_finalize when the function goes
        // (or here when it was not made).
        let v = unsafe {
            sys::JS_NewCClosure(
                self.inner.cx,
                closure_trampoline,
                n.as_ptr(),
                Some(closure_finalize),
                length,
                0,
                opaque,
            )
        };
        // SAFETY: a tag test.
        if unsafe { sys::lsq_is_exception(v) } != 0 {
            // SAFETY: the function was not made: the box is still ours.
            unsafe { closure_finalize(opaque) };
            return Err(Thrown);
        }
        Ok(self.own(v))
    }

    // ---- exceptions

    /// `throw v`.
    pub fn throw(&self, v: Val) -> Thrown {
        // SAFETY: the value's ownership passes to the context's pending exception.
        unsafe { sys::JS_Throw(self.inner.cx, v.into_raw()) };
        Thrown
    }

    /// A `TypeError` thrown.
    pub fn throw_type(&self, msg: &str) -> Thrown {
        let m = cstring(msg);
        // SAFETY: a NUL-terminated message, used as text ("%s").
        unsafe { sys::lsq_throw_type(self.inner.cx, m.as_ptr()) };
        Thrown
    }

    /// A `ReferenceError` thrown.
    pub fn throw_reference(&self, msg: &str) -> Thrown {
        let m = cstring(msg);
        // SAFETY: as throw_type.
        unsafe { sys::lsq_throw_reference(self.inner.cx, m.as_ptr()) };
        Thrown
    }

    /// A `SyntaxError` thrown.
    pub fn throw_syntax(&self, msg: &str) -> Thrown {
        let m = cstring(msg);
        // SAFETY: as throw_type.
        unsafe { sys::lsq_throw_syntax(self.inner.cx, m.as_ptr()) };
        Thrown
    }

    /// An `InternalError` thrown.
    pub fn throw_internal(&self, msg: &str) -> Thrown {
        let m = cstring(msg);
        // SAFETY: as throw_type.
        unsafe { sys::lsq_throw_internal(self.inner.cx, m.as_ptr()) };
        Thrown
    }

    /// The pending exception, taken (`undefined`... `null` when none: QuickJS's own).
    pub fn take_exception(&self) -> Val {
        // SAFETY: a new reference to the pending exception, which is cleared.
        self.own(unsafe { sys::JS_GetException(self.inner.cx) })
    }

    /// Whether an exception is pending.
    pub fn has_exception(&self) -> bool {
        // SAFETY: a live context.
        unsafe { sys::JS_HasException(self.inner.cx) }
    }

    /// A pending exception, if any, dropped.
    pub fn clear_exception(&self) {
        if self.has_exception() {
            drop(self.take_exception());
        }
    }

    // ---- JSON

    /// `JSON.parse(text)`.
    pub fn parse_json(&self, json: &str, filename: &str) -> JsResult<Val> {
        let mut bytes = Vec::with_capacity(json.len() + 1);
        bytes.extend_from_slice(json.as_bytes());
        bytes.push(0);
        let n = cstring(filename);
        // SAFETY: the text has a NUL after its length, as JS_ParseJSON reads up to one.
        self.wrap(unsafe { sys::JS_ParseJSON(self.inner.cx, bytes.as_ptr().cast(), json.len(), n.as_ptr()) })
    }

    /// `JSON.stringify(v)` (`undefined` for what JSON has no text of).
    pub fn stringify(&self, v: &Val) -> JsResult<Val> {
        let u = self.undefined();
        // SAFETY: borrowed values.
        self.wrap(unsafe { sys::JS_JSONStringify(self.inner.cx, v.v, u.v, u.v) })
    }

    // ---- promises

    /// A new promise and its resolve and reject functions.
    pub fn promise_capability(&self) -> JsResult<(Val, Val, Val)> {
        // SAFETY: constants, written over by QuickJS.
        let mut funcs = unsafe { [sys::lsq_undefined(), sys::lsq_undefined()] };
        // SAFETY: on success the two functions are new references, ours to own.
        let p = unsafe { sys::JS_NewPromiseCapability(self.inner.cx, funcs.as_mut_ptr()) };
        let p = self.wrap(p)?;
        Ok((p, self.own(funcs[0]), self.own(funcs[1])))
    }

    /// A promise's state.
    pub fn promise_state(&self, p: &Val) -> PromiseState {
        // SAFETY: a live value.
        match unsafe { sys::JS_PromiseState(self.inner.cx, p.v) } {
            sys::JS_PROMISE_PENDING => PromiseState::Pending,
            sys::JS_PROMISE_FULFILLED => PromiseState::Fulfilled,
            sys::JS_PROMISE_REJECTED => PromiseState::Rejected,
            _ => PromiseState::NotAPromise,
        }
    }

    /// A settled promise's value or reason.
    pub fn promise_result(&self, p: &Val) -> Val {
        // SAFETY: a new reference.
        self.own(unsafe { sys::JS_PromiseResult(self.inner.cx, p.v) })
    }

    // ---- the handle class

    /// A new object of the handle class, of `proto` (`None`: the class's own prototype), holding `data`.
    pub fn new_handle(&self, proto: Option<&Val>, data: HandleData) -> JsResult<Val> {
        let class = self.inner.handle_class;
        // SAFETY: an object of the runtime's handle class; its opaque is a js_malloc'd copy of data, freed by the
        // class's finalizer (handle_finalizer).
        unsafe {
            let obj = match proto {
                Some(p) => sys::JS_NewObjectProtoClass(self.inner.cx, p.v, class),
                None => sys::JS_NewObjectClass(self.inner.cx, class),
            };
            let obj = self.wrap(obj)?;
            let block = sys::js_malloc(self.inner.cx, std::mem::size_of::<HandleData>()).cast::<HandleData>();
            if block.is_null() {
                return Err(Thrown);
            }
            block.write(data);
            sys::JS_SetOpaque(obj.v, block.cast());
            Ok(obj)
        }
    }

    /// The data of a handle object, `None` for any other value.
    pub fn handle_of(&self, v: &Val) -> Option<HandleData> {
        // SAFETY: JS_GetOpaque checks the class; the block is a HandleData written by new_handle.
        unsafe {
            let p = sys::JS_GetOpaque(v.v, self.inner.handle_class).cast::<HandleData>();
            (!p.is_null()).then(|| p.read())
        }
    }

    /// The handle class's own prototype set (taken).
    pub fn set_handle_class_proto(&self, proto: Val) {
        // SAFETY: the value's ownership passes to the class.
        unsafe { sys::JS_SetClassProto(self.inner.cx, self.inner.handle_class, proto.into_raw()) }
    }
}

impl Val {
    /// The raw value, its ownership given up.
    fn into_raw(self) -> sys::JSValue {
        let v = self.v;
        // (the context's Rc is dropped; the value is not freed)
        let me = std::mem::ManuallyDrop::new(self);
        // SAFETY: the Rc field is moved out once and dropped; the struct itself is never dropped.
        drop(unsafe { std::ptr::read(&raw const me.cx) });
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cx() -> Context {
        Context::new(HeapCounter::new(64 << 20), 1 << 20).expect("a context")
    }

    #[test]
    fn values_round_trip_and_are_freed_with_their_context() {
        let c = cx();
        let v = c.eval_global("({a: 1, b: 'x'})", "<t>", true).unwrap();
        let a = c.get(&v, "a").unwrap();
        assert_eq!(c.as_int(&a), Some(1));
        let b = c.get(&v, "b").unwrap();
        assert_eq!(c.to_text(&b).unwrap(), Ok("x".to_string()));
        let keys: Vec<String> = c.own_keys(&v).unwrap().into_iter().map(|k| k.name.unwrap()).collect();
        assert_eq!(keys, ["a", "b"]);
        assert!(c.heap().used() > 0);
    }

    #[test]
    fn a_native_function_is_called_with_its_arguments() {
        let c = cx();
        let f = c
            .new_function("add", 2, |cx, _this, args| {
                let a = cx.to_f64(&args[0])?;
                let b = cx.to_f64(&args[1])?;
                Ok(cx.float64(a + b))
            })
            .unwrap();
        let g = c.global();
        c.define(&g, "add", f, sys::JS_PROP_C_W_E).unwrap();
        let r = c.eval_global("add(2, 3.5)", "<t>", true).unwrap();
        assert_eq!(c.to_f64(&r).unwrap(), 5.5);
    }

    #[test]
    fn a_throw_from_rust_is_the_scripts_exception() {
        let c = cx();
        let f = c.new_function("boom", 0, |cx, _, _| Err(cx.throw_type("no"))).unwrap();
        let g = c.global();
        c.define(&g, "boom", f, sys::JS_PROP_C_W_E).unwrap();
        let r = c.eval_global("try { boom(); 'no throw' } catch (e) { e.message }", "<t>", true).unwrap();
        assert_eq!(c.to_text(&r).unwrap(), Ok("no".to_string()));
    }

    #[test]
    fn handles_keep_their_data() {
        let c = cx();
        let h = c.new_handle(None, HandleData { ty: 2, id: 7, generation: 9 }).unwrap();
        assert_eq!(c.handle_of(&h), Some(HandleData { ty: 2, id: 7, generation: 9 }));
        let o = c.new_object().unwrap();
        assert_eq!(c.handle_of(&o), None);
    }

    #[test]
    fn an_own_module_exports_its_members_and_no_default() {
        struct Names;
        impl Hooks for Names {
            fn interrupt(&self) -> bool {
                false
            }
            fn rejection(&self, _: &Context, _: &Val, _: &Val, _: bool) {}
            fn normalize(&self, _: &Context, _: &str, name: &str) -> JsResult<String> {
                Ok(name.to_string())
            }
            fn load(&self, cx: &Context, name: &str, _: &Val) -> JsResult<ModuleDef> {
                Err(cx.throw_reference(&format!("no module {name}")))
            }
        }
        let c = cx();
        let hooks: Rc<dyn Hooks> = Rc::new(Names);
        c.set_hooks(Rc::downgrade(&hooks));
        let obj = c.eval_global("({ a: 1, b: 2 })", "<t>", true).unwrap();
        c.new_module("own", ModuleKind::Own, obj, &["a".into(), "b".into()]).unwrap();
        // (imported by a module that checks what it gets: no default, two names)
        let src = "import * as ns from 'own'; globalThis.seen = Object.keys(ns).sort().join(',');";
        let compiled = c.compile_module(src, "importer").unwrap();
        let promise = c.eval_function(compiled).unwrap();
        while c.job_pending() {
            assert_ne!(c.run_job(), Job::Threw);
        }
        assert_eq!(c.promise_state(&promise), PromiseState::Fulfilled);
        let seen = c.eval_global("globalThis.seen", "<t>", true).unwrap();
        assert_eq!(c.to_text(&seen).unwrap(), Ok("a,b".to_string()));
    }

    #[test]
    fn a_heap_too_small_refuses_and_says_so() {
        let c = Context::new(HeapCounter::new(4 << 20), 1 << 20).expect("a context");
        let r = c.eval_global("let a = []; for (;;) a.push(new Array(1000).fill(1));", "<t>", true);
        assert!(r.is_err());
        c.clear_exception();
        assert!(c.heap_refused(true));
    }

    /// limits.rs's heap: past the cap a script's out-of-memory error is uncatchable (the callback faults), as the
    /// vendored QuickJS-ng (0.18) has it. A newer QuickJS-ng that let `catch` take it fails here.
    #[test]
    fn an_out_of_memory_error_cannot_be_caught() {
        let c = Context::new(HeapCounter::new(4 << 20), 1 << 20).expect("a context");
        let r = c.eval_global(
            "function f() { let a = []; for (;;) a.push(new Array(1000).fill(1)); }\n\
             try { f(); 'no throw' } catch (e) { 'caught' }",
            "<t>",
            true,
        );
        assert!(r.is_err(), "the script's catch took the out-of-memory error");
        c.clear_exception();
        assert!(c.heap_refused(true));
    }
}
