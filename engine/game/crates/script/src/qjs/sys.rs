//! The C declarations of QuickJS-ng 0.18.0 (`third_party/quickjs-ng/quickjs.h`) the crate calls, and of its shim
//! (`shim/qjs_shim.c`: the header's `static inline` functions and macros out of line, under the prefix `lsq_`).
//!
//! Only what the crate uses is declared, by the header's own names and shapes. [`JSValue`] mirrors the header's
//! 64-bit layout (a 16-byte struct: an 8-byte union and an `int64_t` tag, no NaN boxing); the shim's
//! `lsq_value_size` checks it, and the crate never reads its fields: every test of a value goes through the shim.
//!
//! Everything here is `unsafe` to call: the safe layer is [`super`].
#![allow(non_camel_case_types, non_snake_case, missing_docs, dead_code)]

use core::ffi::{c_char, c_int, c_void};

/// A value: the header's `JSValue` (`JSValueConst` is the same type). Copied freely; who frees it is the API's rule.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct JSValue {
    u: u64,
    tag: i64,
}

// (the layout is QuickJS's 64-bit one only: a 32-bit target would use NaN boxing, which this mirror is not)
const _: () = assert!(core::mem::size_of::<usize>() == 8 && core::mem::size_of::<JSValue>() == 16);

pub enum JSRuntime {}
pub enum JSContext {}
pub enum JSModuleDef {}
pub type JSAtom = u32;
pub type JSClassID = u32;

pub const JS_ATOM_NULL: JSAtom = 0;

pub const JS_TAG_INT: c_int = 0;

pub const JS_PROP_CONFIGURABLE: c_int = 1 << 0;
pub const JS_PROP_WRITABLE: c_int = 1 << 1;
pub const JS_PROP_ENUMERABLE: c_int = 1 << 2;
pub const JS_PROP_C_W_E: c_int = JS_PROP_CONFIGURABLE | JS_PROP_WRITABLE | JS_PROP_ENUMERABLE;
pub const JS_PROP_GETSET: c_int = 1 << 4;
pub const JS_PROP_THROW: c_int = 1 << 14;

pub const JS_EVAL_TYPE_GLOBAL: c_int = 0;
pub const JS_EVAL_TYPE_MODULE: c_int = 1;
pub const JS_EVAL_FLAG_STRICT: c_int = 1 << 3;
pub const JS_EVAL_FLAG_COMPILE_ONLY: c_int = 1 << 5;

pub const JS_GPN_STRING_MASK: c_int = 1 << 0;
pub const JS_GPN_ENUM_ONLY: c_int = 1 << 4;

pub const JS_TYPED_ARRAY_UINT8: c_int = 2;

pub const JS_PROMISE_PENDING: c_int = 0;
pub const JS_PROMISE_FULFILLED: c_int = 1;
pub const JS_PROMISE_REJECTED: c_int = 2;

#[repr(C)]
pub struct JSMallocFunctions {
    pub js_calloc: Option<unsafe extern "C" fn(opaque: *mut c_void, count: usize, size: usize) -> *mut c_void>,
    pub js_malloc: Option<unsafe extern "C" fn(opaque: *mut c_void, size: usize) -> *mut c_void>,
    pub js_free: Option<unsafe extern "C" fn(opaque: *mut c_void, ptr: *mut c_void)>,
    pub js_realloc: Option<unsafe extern "C" fn(opaque: *mut c_void, ptr: *mut c_void, size: usize) -> *mut c_void>,
    pub js_malloc_usable_size: Option<unsafe extern "C" fn(ptr: *const c_void) -> usize>,
}

#[repr(C)]
pub struct JSPropertyEnum {
    pub is_enumerable: bool,
    pub atom: JSAtom,
}

#[repr(C)]
pub struct JSPropertyDescriptor {
    pub flags: c_int,
    pub value: JSValue,
    pub getter: JSValue,
    pub setter: JSValue,
}

pub type JSClassFinalizer = unsafe extern "C" fn(rt: *mut JSRuntime, val: JSValue);

#[repr(C)]
pub struct JSClassDef {
    pub class_name: *const c_char,
    pub finalizer: Option<JSClassFinalizer>,
    pub gc_mark: *const c_void,
    pub call: *const c_void,
    pub exotic: *const c_void,
}

pub type JSInterruptHandler = unsafe extern "C" fn(ctx: *mut JSContext, opaque: *mut c_void) -> c_int;
pub type JSHostPromiseRejectionTracker =
    unsafe extern "C" fn(ctx: *mut JSContext, promise: JSValue, reason: JSValue, is_handled: bool, opaque: *mut c_void);
pub type JSModuleNormalizeFunc = unsafe extern "C" fn(
    ctx: *mut JSContext,
    base: *const c_char,
    name: *const c_char,
    opaque: *mut c_void,
) -> *mut c_char;
pub type JSModuleNormalizeFunc2 = unsafe extern "C" fn(
    ctx: *mut JSContext,
    base: *const c_char,
    name: *const c_char,
    attributes: JSValue,
    opaque: *mut c_void,
) -> *mut c_char;
pub type JSModuleLoaderFunc2 = unsafe extern "C" fn(
    ctx: *mut JSContext,
    name: *const c_char,
    opaque: *mut c_void,
    attributes: JSValue,
) -> *mut JSModuleDef;
pub type JSDynamicImportFunc = unsafe extern "C" fn(
    ctx: *mut JSContext,
    base: *const c_char,
    name: *const c_char,
    token: JSValue,
    attributes: JSValue,
    opaque: *mut c_void,
);
pub type JSModuleInitFunc = unsafe extern "C" fn(ctx: *mut JSContext, m: *mut JSModuleDef) -> c_int;
pub type JSCFunctionMagic =
    unsafe extern "C" fn(ctx: *mut JSContext, this: JSValue, argc: c_int, argv: *mut JSValue, magic: c_int) -> JSValue;
pub type JSCFunctionData = unsafe extern "C" fn(
    ctx: *mut JSContext,
    this: JSValue,
    argc: c_int,
    argv: *mut JSValue,
    magic: c_int,
    data: *mut JSValue,
) -> JSValue;
pub type JSCClosure = unsafe extern "C" fn(
    ctx: *mut JSContext,
    this: JSValue,
    argc: c_int,
    argv: *mut JSValue,
    magic: c_int,
    opaque: *mut c_void,
) -> JSValue;
pub type JSCClosureFinalizerFunc = unsafe extern "C" fn(opaque: *mut c_void);

unsafe extern "C" {
    // ---- the runtime
    pub fn JS_NewRuntime() -> *mut JSRuntime;
    pub fn JS_NewRuntime2(mf: *const JSMallocFunctions, opaque: *mut c_void) -> *mut JSRuntime;
    pub fn JS_FreeRuntime(rt: *mut JSRuntime);
    pub fn JS_SetRuntimeOpaque(rt: *mut JSRuntime, opaque: *mut c_void);
    pub fn JS_GetRuntimeOpaque(rt: *mut JSRuntime) -> *mut c_void;
    pub fn JS_SetMaxStackSize(rt: *mut JSRuntime, stack_size: usize);
    pub fn JS_UpdateStackTop(rt: *mut JSRuntime);
    pub fn JS_SetInterruptHandler(rt: *mut JSRuntime, cb: Option<JSInterruptHandler>, opaque: *mut c_void);
    pub fn JS_SetHostPromiseRejectionTracker(
        rt: *mut JSRuntime,
        cb: Option<JSHostPromiseRejectionTracker>,
        opaque: *mut c_void,
    );
    pub fn JS_SetModuleLoaderFunc2(
        rt: *mut JSRuntime,
        normalize: Option<JSModuleNormalizeFunc>,
        loader: Option<JSModuleLoaderFunc2>,
        check_attrs: *const c_void,
        opaque: *mut c_void,
    );
    pub fn JS_SetDynamicImportFunc(rt: *mut JSRuntime, func: Option<JSDynamicImportFunc>, opaque: *mut c_void);
    pub fn JS_SetModuleNormalizeFunc2(rt: *mut JSRuntime, normalize: Option<JSModuleNormalizeFunc2>);
    pub fn JS_SetCanBlock(rt: *mut JSRuntime, can_block: bool);
    pub fn JS_RunGC(rt: *mut JSRuntime);
    pub fn JS_GetGCThreshold(rt: *mut JSRuntime) -> usize;
    pub fn JS_SetGCThreshold(rt: *mut JSRuntime, threshold: usize);
    pub fn JS_NewClassID(rt: *mut JSRuntime, pclass_id: *mut JSClassID) -> JSClassID;
    pub fn JS_NewClass(rt: *mut JSRuntime, class_id: JSClassID, def: *const JSClassDef) -> c_int;
    pub fn JS_IsJobPending(rt: *mut JSRuntime) -> bool;
    pub fn JS_ExecutePendingJob(rt: *mut JSRuntime, pctx: *mut *mut JSContext) -> c_int;
    pub fn js_malloc_rt(rt: *mut JSRuntime, size: usize) -> *mut c_void;
    pub fn js_free_rt(rt: *mut JSRuntime, ptr: *mut c_void);

    // ---- the context
    pub fn JS_NewContextRaw(rt: *mut JSRuntime) -> *mut JSContext;
    pub fn JS_FreeContext(ctx: *mut JSContext);
    pub fn JS_GetRuntime(ctx: *mut JSContext) -> *mut JSRuntime;
    pub fn JS_SetContextOpaque(ctx: *mut JSContext, opaque: *mut c_void);
    pub fn JS_GetContextOpaque(ctx: *mut JSContext) -> *mut c_void;
    pub fn JS_AddIntrinsicBaseObjects(ctx: *mut JSContext) -> c_int;
    pub fn JS_AddIntrinsicDate(ctx: *mut JSContext) -> c_int;
    pub fn JS_AddIntrinsicEval(ctx: *mut JSContext) -> c_int;
    pub fn JS_AddIntrinsicRegExp(ctx: *mut JSContext) -> c_int;
    pub fn JS_AddIntrinsicJSON(ctx: *mut JSContext) -> c_int;
    pub fn JS_AddIntrinsicProxy(ctx: *mut JSContext) -> c_int;
    pub fn JS_AddIntrinsicMapSet(ctx: *mut JSContext) -> c_int;
    pub fn JS_AddIntrinsicTypedArrays(ctx: *mut JSContext) -> c_int;
    pub fn JS_AddIntrinsicPromise(ctx: *mut JSContext) -> c_int;
    pub fn JS_AddIntrinsicWeakRef(ctx: *mut JSContext) -> c_int;
    pub fn JS_AddPerformance(ctx: *mut JSContext) -> c_int;
    pub fn JS_SetClassProto(ctx: *mut JSContext, class_id: JSClassID, obj: JSValue);
    pub fn JS_GetGlobalObject(ctx: *mut JSContext) -> JSValue;
    pub fn js_malloc(ctx: *mut JSContext, size: usize) -> *mut c_void;
    pub fn js_free(ctx: *mut JSContext, ptr: *mut c_void);

    // ---- values
    pub fn JS_FreeValue(ctx: *mut JSContext, v: JSValue);
    pub fn JS_DupValue(ctx: *mut JSContext, v: JSValue) -> JSValue;
    pub fn JS_NewStringLen(ctx: *mut JSContext, s: *const c_char, len: usize) -> JSValue;
    pub fn JS_ToCStringLen2(ctx: *mut JSContext, plen: *mut usize, v: JSValue, cesu8: bool) -> *const c_char;
    pub fn JS_FreeCString(ctx: *mut JSContext, p: *const c_char);
    pub fn JS_ToFloat64(ctx: *mut JSContext, pres: *mut f64, v: JSValue) -> c_int;
    pub fn JS_ToInt32(ctx: *mut JSContext, pres: *mut i32, v: JSValue) -> c_int;
    pub fn JS_ToBool(ctx: *mut JSContext, v: JSValue) -> c_int;
    pub fn JS_IsStrictEqual(ctx: *mut JSContext, a: JSValue, b: JSValue) -> bool;
    pub fn JS_IsFunction(ctx: *mut JSContext, v: JSValue) -> bool;
    pub fn JS_IsArray(v: JSValue) -> bool;
    pub fn JS_IsProxy(v: JSValue) -> bool;
    pub fn JS_IsError(v: JSValue) -> bool;
    pub fn JS_IsPromise(v: JSValue) -> bool;
    pub fn JS_IsArrayBuffer(v: JSValue) -> bool;
    pub fn JS_GetTypedArrayType(v: JSValue) -> c_int;
    pub fn JS_GetArrayBuffer(ctx: *mut JSContext, psize: *mut usize, obj: JSValue) -> *mut u8;
    pub fn JS_GetUint8Array(ctx: *mut JSContext, psize: *mut usize, obj: JSValue) -> *mut u8;
    pub fn JS_NewArrayBufferCopy(ctx: *mut JSContext, buf: *const u8, len: usize) -> JSValue;
    pub fn JS_NewUint8ArrayCopy(ctx: *mut JSContext, buf: *const u8, len: usize) -> JSValue;
    pub fn JS_GetTypedArrayBuffer(
        ctx: *mut JSContext,
        obj: JSValue,
        pbyte_offset: *mut usize,
        pbyte_length: *mut usize,
        pbytes_per_element: *mut usize,
    ) -> JSValue;

    // ---- objects
    pub fn JS_NewObject(ctx: *mut JSContext) -> JSValue;
    pub fn JS_NewObjectProto(ctx: *mut JSContext, proto: JSValue) -> JSValue;
    pub fn JS_NewObjectProtoClass(ctx: *mut JSContext, proto: JSValue, class_id: JSClassID) -> JSValue;
    pub fn JS_NewObjectClass(ctx: *mut JSContext, class_id: JSClassID) -> JSValue;
    pub fn JS_NewArray(ctx: *mut JSContext) -> JSValue;
    pub fn JS_GetPrototype(ctx: *mut JSContext, v: JSValue) -> JSValue;
    pub fn JS_GetLength(ctx: *mut JSContext, obj: JSValue, pres: *mut i64) -> c_int;
    pub fn JS_FreezeObject(ctx: *mut JSContext, obj: JSValue) -> c_int;
    pub fn JS_SealObject(ctx: *mut JSContext, obj: JSValue) -> c_int;
    pub fn JS_GetProperty(ctx: *mut JSContext, obj: JSValue, prop: JSAtom) -> JSValue;
    pub fn JS_GetPropertyStr(ctx: *mut JSContext, obj: JSValue, prop: *const c_char) -> JSValue;
    pub fn JS_GetPropertyUint32(ctx: *mut JSContext, obj: JSValue, idx: u32) -> JSValue;
    pub fn JS_GetPropertyInt64(ctx: *mut JSContext, obj: JSValue, idx: i64) -> JSValue;
    pub fn JS_SetPropertyUint32(ctx: *mut JSContext, obj: JSValue, idx: u32, val: JSValue) -> c_int;
    pub fn JS_HasProperty(ctx: *mut JSContext, obj: JSValue, prop: JSAtom) -> c_int;
    pub fn JS_DefinePropertyValue(ctx: *mut JSContext, obj: JSValue, prop: JSAtom, val: JSValue, flags: c_int)
    -> c_int;
    pub fn JS_DefinePropertyValueStr(
        ctx: *mut JSContext,
        obj: JSValue,
        prop: *const c_char,
        val: JSValue,
        flags: c_int,
    ) -> c_int;
    pub fn JS_DefinePropertyValueUint32(
        ctx: *mut JSContext,
        obj: JSValue,
        idx: u32,
        val: JSValue,
        flags: c_int,
    ) -> c_int;
    pub fn JS_GetOwnPropertyNames(
        ctx: *mut JSContext,
        ptab: *mut *mut JSPropertyEnum,
        plen: *mut u32,
        obj: JSValue,
        flags: c_int,
    ) -> c_int;
    pub fn JS_GetOwnProperty(ctx: *mut JSContext, desc: *mut JSPropertyDescriptor, obj: JSValue, prop: JSAtom)
    -> c_int;
    pub fn JS_FreePropertyEnum(ctx: *mut JSContext, tab: *mut JSPropertyEnum, len: u32);
    pub fn JS_SetOpaque(obj: JSValue, opaque: *mut c_void) -> c_int;
    pub fn JS_GetOpaque(obj: JSValue, class_id: JSClassID) -> *mut c_void;
    pub fn JS_GetAnyOpaque(obj: JSValue, class_id: *mut JSClassID) -> *mut c_void;

    // ---- atoms
    pub fn JS_NewAtomLen(ctx: *mut JSContext, s: *const c_char, len: usize) -> JSAtom;
    pub fn JS_NewAtomUInt32(ctx: *mut JSContext, n: u32) -> JSAtom;
    pub fn JS_FreeAtom(ctx: *mut JSContext, a: JSAtom);
    pub fn JS_DupAtom(ctx: *mut JSContext, a: JSAtom) -> JSAtom;
    pub fn JS_AtomToCStringLen(ctx: *mut JSContext, plen: *mut usize, a: JSAtom) -> *const c_char;
    pub fn JS_ValueToAtom(ctx: *mut JSContext, v: JSValue) -> JSAtom;

    // ---- calls, code, exceptions
    pub fn JS_Call(ctx: *mut JSContext, f: JSValue, this: JSValue, argc: c_int, argv: *const JSValue) -> JSValue;
    pub fn JS_Eval(
        ctx: *mut JSContext,
        input: *const c_char,
        len: usize,
        filename: *const c_char,
        flags: c_int,
    ) -> JSValue;
    pub fn JS_EvalFunction(ctx: *mut JSContext, fun: JSValue) -> JSValue;
    pub fn JS_Throw(ctx: *mut JSContext, obj: JSValue) -> JSValue;
    pub fn JS_GetException(ctx: *mut JSContext) -> JSValue;
    pub fn JS_HasException(ctx: *mut JSContext) -> bool;
    pub fn JS_NewError(ctx: *mut JSContext) -> JSValue;
    pub fn JS_ThrowOutOfMemory(ctx: *mut JSContext) -> JSValue;
    pub fn JS_ParseJSON(ctx: *mut JSContext, buf: *const c_char, len: usize, filename: *const c_char) -> JSValue;
    pub fn JS_JSONStringify(ctx: *mut JSContext, obj: JSValue, replacer: JSValue, space: JSValue) -> JSValue;

    // ---- promises
    pub fn JS_NewPromiseCapability(ctx: *mut JSContext, resolving: *mut JSValue) -> JSValue;
    pub fn JS_PromiseState(ctx: *mut JSContext, p: JSValue) -> c_int;
    pub fn JS_PromiseResult(ctx: *mut JSContext, p: JSValue) -> JSValue;

    // ---- functions
    pub fn JS_NewCFunctionData(
        ctx: *mut JSContext,
        f: JSCFunctionData,
        length: c_int,
        magic: c_int,
        data_len: c_int,
        data: *const JSValue,
    ) -> JSValue;
    pub fn JS_NewCClosure(
        ctx: *mut JSContext,
        f: JSCClosure,
        name: *const c_char,
        finalize: Option<JSCClosureFinalizerFunc>,
        length: c_int,
        magic: c_int,
        opaque: *mut c_void,
    ) -> JSValue;

    // ---- modules
    pub fn JS_NewCModule(ctx: *mut JSContext, name: *const c_char, init: JSModuleInitFunc) -> *mut JSModuleDef;
    pub fn JS_AddModuleExport(ctx: *mut JSContext, m: *mut JSModuleDef, name: *const c_char) -> c_int;
    pub fn JS_SetModuleExport(ctx: *mut JSContext, m: *mut JSModuleDef, name: *const c_char, val: JSValue) -> c_int;
    pub fn JS_GetModuleNamespace(ctx: *mut JSContext, m: *mut JSModuleDef) -> JSValue;
    pub fn JS_SetModulePrivateValue(ctx: *mut JSContext, m: *mut JSModuleDef, val: JSValue) -> c_int;
    pub fn JS_GetModulePrivateValue(ctx: *mut JSContext, m: *mut JSModuleDef) -> JSValue;
    pub fn JS_ResolveModule(ctx: *mut JSContext, obj: JSValue) -> c_int;
    pub fn JS_GetImportMeta(ctx: *mut JSContext, m: *mut JSModuleDef) -> JSValue;
    pub fn JS_FinishDynamicImport(ctx: *mut JSContext, token: JSValue, promise: JSValue, exception: JSValue) -> c_int;

    // ---- Claysong's (third_party/quickjs-ng/claysong_quickjs.c): the interrupt asked at the next step, any thread
    pub fn claysong_qjs_poll_soon(ctx: *mut JSContext);
    // (the interrupt asked after this many steps, from the interpreter's own thread: the site runtime's fine budget)
    pub fn claysong_qjs_poll_every(ctx: *mut JSContext, steps: c_int);

    // ---- the shim (shim/qjs_shim.c)
    pub fn lsq_undefined() -> JSValue;
    pub fn lsq_null() -> JSValue;
    pub fn lsq_exception() -> JSValue;
    pub fn lsq_new_bool(ctx: *mut JSContext, v: c_int) -> JSValue;
    pub fn lsq_new_int32(ctx: *mut JSContext, v: i32) -> JSValue;
    pub fn lsq_new_int64(ctx: *mut JSContext, v: i64) -> JSValue;
    pub fn lsq_new_uint32(ctx: *mut JSContext, v: u32) -> JSValue;
    pub fn lsq_new_float64(ctx: *mut JSContext, v: f64) -> JSValue;
    pub fn lsq_tag(v: JSValue) -> c_int;
    pub fn lsq_is_number(v: JSValue) -> c_int;
    pub fn lsq_is_bigint(v: JSValue) -> c_int;
    pub fn lsq_is_bool(v: JSValue) -> c_int;
    pub fn lsq_is_null(v: JSValue) -> c_int;
    pub fn lsq_is_undefined(v: JSValue) -> c_int;
    pub fn lsq_is_exception(v: JSValue) -> c_int;
    pub fn lsq_is_string(v: JSValue) -> c_int;
    pub fn lsq_is_symbol(v: JSValue) -> c_int;
    pub fn lsq_is_object(v: JSValue) -> c_int;
    pub fn lsq_is_module(v: JSValue) -> c_int;
    pub fn lsq_is_int(v: JSValue) -> c_int;
    pub fn lsq_get_int(v: JSValue) -> i32;
    pub fn lsq_get_ptr(v: JSValue) -> *mut c_void;
    pub fn lsq_same_ptr(a: JSValue, b: JSValue) -> c_int;
    pub fn lsq_value_size() -> usize;
    pub fn lsq_new_cfunction_magic(
        ctx: *mut JSContext,
        f: JSCFunctionMagic,
        name: *const c_char,
        length: c_int,
        magic: c_int,
    ) -> JSValue;
    pub fn lsq_throw_type(ctx: *mut JSContext, msg: *const c_char) -> JSValue;
    pub fn lsq_throw_reference(ctx: *mut JSContext, msg: *const c_char) -> JSValue;
    pub fn lsq_throw_syntax(ctx: *mut JSContext, msg: *const c_char) -> JSValue;
    pub fn lsq_throw_range(ctx: *mut JSContext, msg: *const c_char) -> JSValue;
    pub fn lsq_throw_internal(ctx: *mut JSContext, msg: *const c_char) -> JSValue;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_value_mirror_is_the_headers_size() {
        // SAFETY: a constant of the shim's.
        assert_eq!(unsafe { lsq_value_size() }, core::mem::size_of::<JSValue>());
    }

    #[test]
    fn a_bare_runtime_evaluates_a_sum() {
        // SAFETY: a runtime and context made, used on this thread and freed in the order the header asks (values,
        // context, runtime); the source is NUL-terminated as JS_Eval reads up to its length and a NUL.
        unsafe {
            let rt = JS_NewRuntime();
            assert!(!rt.is_null());
            let cx = JS_NewContextRaw(rt);
            assert!(!cx.is_null());
            assert_eq!(JS_AddIntrinsicBaseObjects(cx), 0);
            // (a raw context has no eval until it is added: JS_Eval would throw "eval is not supported")
            assert_eq!(JS_AddIntrinsicEval(cx), 0);
            let src = c"1 + 2";
            let v = JS_Eval(cx, src.as_ptr(), 5, c"<test>".as_ptr(), JS_EVAL_TYPE_GLOBAL);
            assert_eq!(lsq_is_int(v), 1);
            assert_eq!(lsq_get_int(v), 3);
            JS_FreeValue(cx, v);
            JS_FreeContext(cx);
            JS_FreeRuntime(rt);
        }
    }
}
