/* The script crate's shim over QuickJS-ng (game/crates/script/src/qjs/sys.rs declares each): what quickjs.h has only as
   `static inline` functions or macros, which Rust cannot call, given out-of-line under the prefix lsq_; and the throws,
   whose C functions are printf-like, given a plain message (the Rust side formats it, so a mod's text is never a format).

   Nothing here keeps state or adds behaviour: each function is the header's own, called once. */
#include "quickjs.h"

/* ---- values: the special ones, and the header's constructors ---- */

JSValue lsq_undefined(void) { return JS_UNDEFINED; }
JSValue lsq_null(void) { return JS_NULL; }
JSValue lsq_exception(void) { return JS_EXCEPTION; }
JSValue lsq_new_bool(JSContext *ctx, int v) { return JS_NewBool(ctx, v != 0); }
JSValue lsq_new_int32(JSContext *ctx, int32_t v) { return JS_NewInt32(ctx, v); }
JSValue lsq_new_int64(JSContext *ctx, int64_t v) { return JS_NewInt64(ctx, v); }
JSValue lsq_new_uint32(JSContext *ctx, uint32_t v) { return JS_NewUint32(ctx, v); }
JSValue lsq_new_float64(JSContext *ctx, double v) { return JS_NewFloat64(ctx, v); }

/* ---- the tag tests (JS_Is*, JS_VALUE_GET_*) ---- */

int lsq_tag(JSValue v) { return JS_VALUE_GET_TAG(v); }
int lsq_is_number(JSValue v) { return JS_IsNumber(v); }
int lsq_is_bigint(JSValue v) { return JS_IsBigInt(v); }
int lsq_is_bool(JSValue v) { return JS_IsBool(v); }
int lsq_is_null(JSValue v) { return JS_IsNull(v); }
int lsq_is_undefined(JSValue v) { return JS_IsUndefined(v); }
int lsq_is_exception(JSValue v) { return JS_IsException(v); }
int lsq_is_string(JSValue v) { return JS_IsString(v); }
int lsq_is_symbol(JSValue v) { return JS_IsSymbol(v); }
int lsq_is_object(JSValue v) { return JS_IsObject(v); }
int lsq_is_module(JSValue v) { return JS_IsModule(v); }
/* (a whole number the engine holds as an int32: JS_TAG_INT) */
int lsq_is_int(JSValue v) { return JS_VALUE_GET_TAG(v) == JS_TAG_INT; }
int32_t lsq_get_int(JSValue v) { return JS_VALUE_GET_INT(v); }
/* (a compiled module's JSModuleDef: the value JS_Eval gives with JS_EVAL_FLAG_COMPILE_ONLY) */
void *lsq_get_ptr(JSValue v) { return JS_VALUE_GET_PTR(v); }
/* (two values the same object: JS_VALUE_GET_PTR compared) */
int lsq_same_ptr(JSValue a, JSValue b) { return JS_VALUE_GET_PTR(a) == JS_VALUE_GET_PTR(b); }

/* (sizeof(JSValue), for the Rust side's check of its mirror) */
size_t lsq_value_size(void) { return sizeof(JSValue); }

/* ---- functions with a magic number (JS_NewCFunctionMagic's cast) ---- */

JSValue lsq_new_cfunction_magic(JSContext *ctx, JSCFunctionMagic *fn, const char *name, int length, int magic) {
    return JS_NewCFunctionMagic(ctx, fn, name, length, JS_CFUNC_generic_magic, magic);
}

/* ---- throws: a message that is text, never a format ---- */

JSValue lsq_throw_type(JSContext *ctx, const char *msg) { return JS_ThrowTypeError(ctx, "%s", msg); }
JSValue lsq_throw_reference(JSContext *ctx, const char *msg) { return JS_ThrowReferenceError(ctx, "%s", msg); }
JSValue lsq_throw_syntax(JSContext *ctx, const char *msg) { return JS_ThrowSyntaxError(ctx, "%s", msg); }
JSValue lsq_throw_range(JSContext *ctx, const char *msg) { return JS_ThrowRangeError(ctx, "%s", msg); }
JSValue lsq_throw_internal(JSContext *ctx, const char *msg) { return JS_ThrowInternalError(ctx, "%s", msg); }
