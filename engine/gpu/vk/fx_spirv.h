/* (claysong) A mod's screen effect as SPIR-V, checked against the effect template before anything else sees it (the Modding API
   spec's 10.3; docs/modding/gfx.md is the template for authors, docs/dev/reference/architecture.md#screen-effects the renderer's
   rules). Plain C with no Vulkan. The game side checks a shader when gfx.effect() is called with its Rust port of this
   file (game/crates/api/src/spirv.rs), so the mod gets the reason as an ArgumentError, and the renderer checks the
   same bytes again with this one before it makes a pipeline (gpu/vk/vk_effects.cpp). Both are kept and both must judge
   alike: they share the cases of tests/data/spirv_cases.json (tests/spirv_cases.py makes them), which each runs, and a
   rule changed in one is changed in the other. tests/test_gfx_effects.py also feeds this one glslang's output.

   Pointers: made by a variable, an access chain or a parameter alone (never copied or chosen), and a store is refused
   by the memory its pointer points into, whatever chain it came through; every type and result type names a type.

   The template, as SPIR-V (what `glslangValidator -V -g -S frag --target-env vulkan1.0` makes of the GLSL in gfx.md):

     - SPIR-V 1.0 to 1.5, one entry point: a fragment shader named main, OriginUpperLeft, Logical GLSL450 memory;
     - capabilities Shader (and Matrix, ImageQuery, DerivativeControl), no extension, GLSL.std.450 alone;
     - resources: at most FX_INPUTS_MAX combined image samplers, each a 2D float image at set 0, bindings 0 to 3, one
       each (binding 0 the picture, `scene`; an output effect's pass reads its other inputs at 1 to 3: a screen effect of
       gfx.effect has binding 0 alone, which the game side and the renderer hold it to); at most one input,
       a vec2 at location 0 (uv), and gl_FragCoord; exactly one output, a vec4 at location 0; at most one push constant
       block of float and vec2/3/4 members (the params), in 128 bytes. Private and function variables. Nothing else: no
       uniform or storage buffer, no storage image, no other binding, no specialization constant;
     - instructions: arithmetic, logic, conversions, composites, derivatives, sampling and querying the picture, function
       calls (no recursion), structured control flow. No image write, atomic, barrier, discard or pointer cast;
     - loops: each a counted loop as glslang makes `for (int i = A; i < B; i += C)` (<, <=, >, >= or !=; ++, --, += or -=;
       A, B, C constants), at most FX_LOOP_TURNS turns each, and FX_LOOP_TURNS in all through nested loops and calls; its
       counter is changed only by the loop's own step. A branch back is only a loop's from its continue block.

   fx_spirv_check also reads the params' names, offsets and sizes from the push constant block (FxShaderInfo), which is how
   a mod's `params` reach the shader by name. And fx_spirv_source gives the GLSL that `-g` keeps in the module, which the game
   side compares with the .glsl the mod ships (a stale .spv is refused). */
#ifndef CLAYSONG_FX_SPIRV_H
#define CLAYSONG_FX_SPIRV_H

#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef __cplusplus
extern "C" {
#endif

enum {
    FX_SPIRV_MAX_WORDS = 1 << 16,   /* 256 KB of SPIR-V a shader */
    FX_SPIRV_MAX_IDS = 1 << 18,
    FX_PARAMS_MAX = 16,             /* params a shader takes */
    FX_PARAM_NAME = 64,             /* bytes of a param's name, with its NUL */
    FX_PARAM_BYTES = 128,           /* the push constant block, at most (Vulkan's least maxPushConstantsSize) */
    FX_LOOP_TURNS = 1024,           /* turns of one loop, and of loops inside each other (calls counted) */
    FX_FUNCTIONS_MAX = 256,
    FX_INPUTS_MAX = 4               /* samplers a shader reads (an output effect's pass: its inputs) */
};

typedef struct {
    char name[FX_PARAM_NAME];
    uint32_t offset;      /* bytes into the block */
    uint32_t components;  /* 1 (float) to 4 (vec4) */
} FxParam;

typedef struct {
    int nparams;
    FxParam params[FX_PARAMS_MAX];
    uint32_t push_bytes;  /* the block's size (0: no params) */
    int samples_scene;    /* it declares the picture (binding 0) */
    uint32_t inputs;      /* the samplers it declares, a bit for each binding (bit 0 the picture) */
    int has_uv;           /* it reads uv (location 0) */
    int loops;            /* counted loops */
    uint32_t loop_cost;   /* the most turns through loops inside each other */
} FxShaderInfo;

/* ---- the implementation (static: one copy in each file that includes this) ---- */

enum {
    FXS_OP_NOP = 0, FXS_OP_UNDEF = 1, FXS_OP_SOURCE_CONTINUED = 2, FXS_OP_SOURCE = 3, FXS_OP_SOURCE_EXTENSION = 4,
    FXS_OP_NAME = 5, FXS_OP_MEMBER_NAME = 6, FXS_OP_STRING = 7, FXS_OP_LINE = 8, FXS_OP_EXTENSION = 10,
    FXS_OP_EXT_INST_IMPORT = 11, FXS_OP_EXT_INST = 12, FXS_OP_MEMORY_MODEL = 14, FXS_OP_ENTRY_POINT = 15,
    FXS_OP_EXECUTION_MODE = 16, FXS_OP_CAPABILITY = 17, FXS_OP_TYPE_VOID = 19, FXS_OP_TYPE_BOOL = 20, FXS_OP_TYPE_INT = 21,
    FXS_OP_TYPE_FLOAT = 22, FXS_OP_TYPE_VECTOR = 23, FXS_OP_TYPE_MATRIX = 24, FXS_OP_TYPE_IMAGE = 25,
    FXS_OP_TYPE_SAMPLED_IMAGE = 27, FXS_OP_TYPE_ARRAY = 28, FXS_OP_TYPE_STRUCT = 30, FXS_OP_TYPE_POINTER = 32,
    FXS_OP_TYPE_FUNCTION = 33, FXS_OP_CONSTANT_TRUE = 41, FXS_OP_CONSTANT_FALSE = 42, FXS_OP_CONSTANT = 43,
    FXS_OP_CONSTANT_COMPOSITE = 44, FXS_OP_CONSTANT_NULL = 46, FXS_OP_FUNCTION = 54, FXS_OP_FUNCTION_PARAMETER = 55,
    FXS_OP_FUNCTION_END = 56, FXS_OP_FUNCTION_CALL = 57, FXS_OP_VARIABLE = 59, FXS_OP_LOAD = 61, FXS_OP_STORE = 62,
    FXS_OP_ACCESS_CHAIN = 65, FXS_OP_IN_BOUNDS_ACCESS_CHAIN = 66, FXS_OP_DECORATE = 71, FXS_OP_MEMBER_DECORATE = 72,
    FXS_OP_IADD = 128, FXS_OP_ISUB = 130, FXS_OP_PHI = 245, FXS_OP_LOOP_MERGE = 246, FXS_OP_SELECTION_MERGE = 247,
    FXS_OP_LABEL = 248, FXS_OP_BRANCH = 249, FXS_OP_BRANCH_CONDITIONAL = 250, FXS_OP_SWITCH = 251, FXS_OP_RETURN = 253,
    FXS_OP_RETURN_VALUE = 254, FXS_OP_UNREACHABLE = 255, FXS_OP_NO_LINE = 317, FXS_OP_MODULE_PROCESSED = 330
};
enum { FXS_SC_UNIFORM_CONSTANT = 0, FXS_SC_INPUT = 1, FXS_SC_OUTPUT = 3, FXS_SC_PRIVATE = 6, FXS_SC_FUNCTION = 7,
       FXS_SC_PUSH_CONSTANT = 9 };
enum { FXS_DEC_BLOCK = 2, FXS_DEC_BUILTIN = 11, FXS_DEC_LOCATION = 30, FXS_DEC_BINDING = 33, FXS_DEC_SET = 34,
       FXS_DEC_OFFSET = 35 };

/* The instructions a shader may hold besides those handled one by one in fx_spirv_check */
static inline int fxs_plain_op(uint32_t op) {
    if (op == FXS_OP_NOP || op == FXS_OP_UNDEF || op == FXS_OP_SOURCE_EXTENSION || op == FXS_OP_NO_LINE ||
        op == FXS_OP_MODULE_PROCESSED)
        return 1;
    if (op >= 77 && op <= 84) return 1;     /* vector and composite: extract, insert, shuffle, construct, copy, transpose */
    if (op == 86) return 1;                 /* OpSampledImage */
    if (op == 87 || op == 88 || op == 91 || op == 92) return 1;   /* OpImageSample(Proj)(Implicit|Explicit)Lod */
    if (op == 95 || op == 96) return 1;     /* OpImageFetch, OpImageGather */
    if (op == 100) return 1;                /* OpImage */
    if (op >= 103 && op <= 106) return 1;   /* OpImageQuerySizeLod, QuerySize, QueryLod, QueryLevels */
    if (op >= 109 && op <= 116) return 1;   /* conversions between numbers */
    if (op == 124) return 1;                /* OpBitcast (no pointers: they need capabilities that are refused) */
    if (op >= 126 && op <= 152) return 1;   /* arithmetic */
    if (op >= 154 && op <= 191) return 1;   /* relational and logical, OpSelect */
    if (op >= 194 && op <= 205) return 1;   /* bits */
    if (op >= 207 && op <= 215) return 1;   /* derivatives */
    if (op == FXS_OP_PHI || op == FXS_OP_SELECTION_MERGE || op == FXS_OP_RETURN || op == FXS_OP_RETURN_VALUE ||
        op == FXS_OP_UNREACHABLE)
        return 1;
    return 0;
}

typedef struct {
    uint16_t op;          /* the instruction that made the id (0: none yet) */
    uint8_t sc;           /* a pointer type's or a variable's storage class */
    uint8_t global;       /* a variable outside every function */
    uint32_t a, b, c;     /* by op: a type's parts, a constant's type and value, a variable's type */
    int32_t block;        /* a label's block in its function, -1 none */
    int32_t func;         /* a function's index; for a variable or a label, the function it is in */
    uint32_t location, binding, set, builtin;   /* +1 each: 0 not decorated */
    uint8_t is_block;
    uint32_t ty;          /* a value's result type (a variable's: its pointer type) */
} FxsId;

typedef struct {
    uint32_t label;
    size_t first, end;    /* word offsets: its first instruction after OpLabel, and past its terminator */
    uint32_t term_op;
    size_t term;          /* the terminator's word offset */
    uint32_t merge, cont; /* a loop header's OpLoopMerge, else 0 */
    uint32_t turns;       /* a loop header's: turns of its loop */
} FxsBlock;

typedef struct {
    uint32_t id;
    size_t first, end;    /* its words: OpFunction to past OpFunctionEnd */
    int nblocks, block0;  /* its blocks, in the module's FxsBlock list from block0 */
    int state;            /* 0 not costed, 1 being costed, 2 costed */
    uint64_t cost;
} FxsFunc;

typedef struct {
    const uint32_t *w;
    size_t n;
    FxsId *ids;
    uint32_t bound;
    FxsBlock *blocks;
    int nblocks, cap_blocks;
    FxsFunc funcs[FX_FUNCTIONS_MAX];
    int nfuncs;
    char *why;
    size_t cap;
} Fxs;

static inline int fxs_no(Fxs *s, const char *fmt, const char *arg, long long n) {
    if (s->why && s->cap) {
        char text[300];
        snprintf(text, sizeof text, fmt, arg ? arg : "", n);
        snprintf(s->why, s->cap, "%s", text);
    }
    return 0;
}

/* A literal string at word w of an instruction ending at end: its text (NUL-terminated inside the words), or NULL */
static inline const char *fxs_string(const Fxs *s, size_t w, size_t end) {
    const char *p = (const char *)(s->w + w);
    const size_t most = (end - w) * 4;
    return most && memchr(p, 0, most) ? p : NULL;
}

static inline FxsId *fxs_id(Fxs *s, uint32_t id) { return id && id < s->bound ? &s->ids[id] : NULL; }

/* Whether id names a type made before (OpTypeVoid to OpTypeFunction) */
static inline int fxs_is_type(Fxs *s, uint32_t id) {
    FxsId *t = fxs_id(s, id);
    return t && t->op >= FXS_OP_TYPE_VOID && t->op <= FXS_OP_TYPE_FUNCTION;
}

/* The storage class of the memory a pointer value points into (a variable's own, else its pointer type's), -1 when it
   is no pointer */
static inline int fxs_pointer_sc(Fxs *s, uint32_t id) {
    FxsId *p = fxs_id(s, id);
    if (!p) return -1;
    if (p->op == FXS_OP_VARIABLE) return p->sc;
    FxsId *t = fxs_id(s, p->ty);
    return t && t->op == FXS_OP_TYPE_POINTER ? t->sc : -1;
}

/* An int constant's value as a signed 64-bit number: 1, or 0 when id is not a 32-bit int constant */
static inline int fxs_int_const(Fxs *s, uint32_t id, long long *v, int *is_signed) {
    FxsId *c = fxs_id(s, id);
    if (!c || c->op != FXS_OP_CONSTANT) return 0;
    FxsId *t = fxs_id(s, c->a);
    if (!t || t->op != FXS_OP_TYPE_INT || t->a != 32) return 0;
    *is_signed = t->b != 0;
    *v = t->b ? (long long)(int32_t)c->b : (long long)c->b;
    return 1;
}

/* 1 when the value id is a float, or a vector of 2 to 4 floats, of 32 bits; its component count in *n */
static inline int fxs_float_vec(Fxs *s, uint32_t type, uint32_t *n) {
    FxsId *t = fxs_id(s, type);
    if (!t) return 0;
    if (t->op == FXS_OP_TYPE_FLOAT) return *n = 1, t->a == 32;
    if (t->op != FXS_OP_TYPE_VECTOR) return 0;
    FxsId *c = fxs_id(s, t->a);
    return c && c->op == FXS_OP_TYPE_FLOAT && c->a == 32 && (*n = t->b) >= 2 && t->b <= 4;
}

/* The block of label id in function f, or -1 */
static inline int fxs_block_of(Fxs *s, const FxsFunc *f, uint32_t id) {
    FxsId *l = fxs_id(s, id);
    if (!l || l->op != FXS_OP_LABEL || l->func != (int32_t)(f - s->funcs) || l->block < 0) return -1;
    return l->block;
}

/* The turns of the loop headed by block h (in function f), or 0 with why: the counted loop's shape (see the top) */
static inline uint32_t fxs_loop_turns(Fxs *s, FxsFunc *f, int h) {
    FxsBlock *H = &s->blocks[f->block0 + h];
    const char *const shape = "a loop is to be a for loop counted with constants, `for (int i = A; i < B; i += C)`";
    int t = h;
    if (H->term_op == FXS_OP_BRANCH) {
        t = fxs_block_of(s, f, s->w[H->term + 1]);
        if (t < 0) return fxs_no(s, "%s: its header branches out of the function", shape, 0);
    }
    FxsBlock *T = &s->blocks[f->block0 + t];
    if (T->term_op != FXS_OP_BRANCH_CONDITIONAL) return fxs_no(s, "%s (no test of its counter where it starts)", shape, 0);
    const uint32_t cond = s->w[T->term + 1], go = s->w[T->term + 2], out = s->w[T->term + 3];
    if (out != H->merge || go == H->merge) return fxs_no(s, "%s (its test does not leave it when false)", shape, 0);
    /* the test: a comparison in T of a load of the counter with a constant */
    size_t at = 0;
    for (size_t w = T->first; w < T->term; w += s->w[w] >> 16)
        if (s->w[w + 2] == cond && (s->w[w] & 0xFFFF) >= 170 && (s->w[w] & 0xFFFF) <= 179 && (s->w[w] >> 16) == 5) at = w;
    if (!at) return fxs_no(s, "%s (its test is not a comparison of whole numbers)", shape, 0);
    uint32_t cmp = s->w[at] & 0xFFFF;
    uint32_t x = s->w[at + 3], y = s->w[at + 4];
    long long bound = 0;
    int bsigned = 0, flipped = 0;
    if (!fxs_int_const(s, y, &bound, &bsigned)) {
        const uint32_t z = x;
        x = y, y = z, flipped = 1;
        if (!fxs_int_const(s, y, &bound, &bsigned)) return fxs_no(s, "%s (its bound is not a constant)", shape, 0);
    }
    /* x: a load of a function variable, in T */
    uint32_t var = 0;
    for (size_t w = T->first; w < T->term; w += s->w[w] >> 16)
        if ((s->w[w] & 0xFFFF) == FXS_OP_LOAD && s->w[w + 2] == x) var = s->w[w + 3];
    FxsId *v = fxs_id(s, var);
    if (!v || v->op != FXS_OP_VARIABLE || v->global || v->sc != FXS_SC_FUNCTION)
        return fxs_no(s, "%s (its test does not read a counter of the function's own)", shape, 0);
    /* the comparison as `i <op> bound` */
    if (flipped) {
        static const uint32_t swap[10] = {170, 171, 176, 177, 178, 179, 172, 173, 174, 175};   /* > <-> <, >= <-> <= */
        cmp = swap[cmp - 170];
    }
    /* every use of the counter in the function: loads and stores alone, never its pointer passed on */
    long long init = 0, step = 0;
    int have_init = 0, have_step = 0, init_signed = 0;
    const int m = fxs_block_of(s, f, H->merge), c = fxs_block_of(s, f, H->cont);
    if (m < 0 || c < 0 || m <= h || c <= h || c >= m) return fxs_no(s, "%s (its blocks are out of order)", shape, 0);
    for (int b = 0; b < f->nblocks; b++) {
        FxsBlock *B = &s->blocks[f->block0 + b];
        uint32_t last_store = 0;
        for (size_t w = B->first; w < B->end; w += s->w[w] >> 16) {
            const uint32_t op = s->w[w] & 0xFFFF, len = s->w[w] >> 16;
            if ((op == FXS_OP_ACCESS_CHAIN || op == FXS_OP_IN_BOUNDS_ACCESS_CHAIN) && s->w[w + 3] == var)
                return fxs_no(s, "%s (its counter is used through a pointer)", shape, 0);
            if (op == FXS_OP_FUNCTION_CALL)
                for (uint32_t k = 4; k < len; k++)
                    if (s->w[w + k] == var) return fxs_no(s, "%s (its counter is passed to a function)", shape, 0);
            if (op != FXS_OP_STORE || s->w[w + 1] != var) continue;
            last_store = s->w[w + 2];
            if (b >= h && b < m && b != c) return fxs_no(s, "%s (its counter is changed inside it)", shape, 0);
            if (b == c) {
                if (have_step) return fxs_no(s, "%s (its counter is stepped twice)", shape, 0);
                /* the step: a load of the counter in C, plus or minus a constant */
                uint32_t sop = 0, l = 0, r = 0;
                for (size_t q = B->first; q < w; q += s->w[q] >> 16)
                    if (s->w[q + 2] == last_store && ((s->w[q] & 0xFFFF) == FXS_OP_IADD || (s->w[q] & 0xFFFF) == FXS_OP_ISUB))
                        sop = s->w[q] & 0xFFFF, l = s->w[q + 3], r = s->w[q + 4];
                long long k = 0;
                int ks = 0;
                uint32_t loaded = 0;
                if (sop == FXS_OP_IADD && !fxs_int_const(s, r, &k, &ks) && fxs_int_const(s, l, &k, &ks)) loaded = r;
                else if (sop && fxs_int_const(s, r, &k, &ks)) loaded = l;
                int from_var = 0;
                for (size_t q = B->first; loaded && q < w; q += s->w[q] >> 16)
                    if ((s->w[q] & 0xFFFF) == FXS_OP_LOAD && s->w[q + 2] == loaded && s->w[q + 3] == var) from_var = 1;
                if (!from_var || !k) return fxs_no(s, "%s (its counter's step is not a constant added or taken)", shape, 0);
                step = sop == FXS_OP_IADD ? k : -k, have_step = 1;
            }
        }
        /* the start: the block before the header (it branches to it, and is not the continue block) */
        if (b != c && B->term_op == FXS_OP_BRANCH && s->w[B->term + 1] == H->label) {
            if (have_init || !last_store) return fxs_no(s, "%s (its counter is not set just before it)", shape, 0);
            if (!fxs_int_const(s, last_store, &init, &init_signed))
                return fxs_no(s, "%s (its counter does not start at a constant)", shape, 0);
            have_init = 1;
        }
    }
    if (!have_init || !have_step) return fxs_no(s, "%s (its counter's start or step is missing)", shape, 0);
    /* the turns: compared as the comparison's signedness says */
    const int unsigned_cmp = cmp == 172 || cmp == 174 || cmp == 176 || cmp == 178;
    if (unsigned_cmp) init = (long long)(uint32_t)init, bound = (long long)(uint32_t)bound;
    else init = (long long)(int32_t)init, bound = (long long)(int32_t)bound;
    long long turns = -1;
    switch (cmp) {
    case 176: case 177:   /* < */
        if (step > 0) turns = init < bound ? (bound - init + step - 1) / step : 0;
        break;
    case 178: case 179:   /* <= */
        if (step > 0) turns = init <= bound ? (bound - init) / step + 1 : 0;
        break;
    case 172: case 173:   /* > */
        if (step < 0) turns = init > bound ? (init - bound - step - 1) / -step : 0;
        break;
    case 174: case 175:   /* >= */
        if (step < 0) turns = init >= bound ? (init - bound) / -step + 1 : 0;
        break;
    case 171:             /* != */
        if ((step == 1 && init <= bound) || (step == -1 && init >= bound)) turns = init <= bound ? bound - init : init - bound;
        break;
    default:              /* == loops until it differs: never a counted loop */
        break;
    }
    if (turns < 0) return fxs_no(s, "%s (its counter steps away from its bound)", shape, 0);
    /* (the counter's last value stays a 32-bit number: no wrap-around on the way) */
    const long long last = init + turns * step;
    if (unsigned_cmp ? (last < 0 || last > 0xFFFFFFFFll) : (last < -2147483648ll || last > 2147483647ll))
        return fxs_no(s, "%s (its counter would wrap around)", shape, 0);
    if (turns > FX_LOOP_TURNS) return fxs_no(s, "a loop turns %s%lld times: at most 1024", "", turns);
    return turns ? (uint32_t)turns : 1u;   /* (0 turns: costed as 1, its test runs once) */
}

/* The most turns through f's loops inside each other, its calls' own counted at the call: 0 with why (a cycle of calls) */
static inline uint64_t fxs_cost(Fxs *s, int fi) {
    FxsFunc *f = &s->funcs[fi];
    if (f->state == 2) return f->cost;
    if (f->state == 1) return fxs_no(s, "a function calls itself%s (directly or through others): recursion is not allowed", "", 0);
    f->state = 1;
    uint64_t most = 1;
    for (int b = 0; b < f->nblocks; b++) {
        /* the loops b is inside: each header h before it whose merge is after it */
        uint64_t mult = 1;
        for (int h = 0; h <= b; h++) {
            const FxsBlock *H = &s->blocks[f->block0 + h];
            if (!H->merge) continue;
            const int m = fxs_block_of(s, f, H->merge);
            if (b < m) mult *= H->turns;
            if (mult > FX_LOOP_TURNS) break;
        }
        uint64_t inner = 1;
        const FxsBlock *B = &s->blocks[f->block0 + b];
        for (size_t w = B->first; w < B->end; w += s->w[w] >> 16) {
            if ((s->w[w] & 0xFFFF) != FXS_OP_FUNCTION_CALL) continue;
            FxsId *callee = fxs_id(s, s->w[w + 3]);
            if (!callee || callee->op != FXS_OP_FUNCTION) return fxs_no(s, "a call of something that is not a function%s", "", 0);
            const uint64_t k = fxs_cost(s, callee->func);
            if (!k) return 0;
            if (k > inner) inner = k;
        }
        if (mult * inner > most) most = mult * inner;
        if (most > FX_LOOP_TURNS)
            return fxs_no(s, "loops inside each other (calls counted) turn %s%lld times: at most 1024 in all", "", (long long)most);
    }
    f->state = 2;
    return f->cost = most;
}

/* Checks the module (nwords words) against the template: 1 with info filled, or 0 with why (one line for the mod's
   author). Allocates while it runs and frees what it allocated */
static inline int fx_spirv_check(const uint32_t *words, size_t nwords, FxShaderInfo *info, char *why, size_t cap) {
    Fxs st, *s = &st;
    memset(s, 0, sizeof st);
    memset(info, 0, sizeof *info);
    s->w = words, s->n = nwords, s->why = why, s->cap = cap;
    if (why && cap) why[0] = 0;
    if (!words || nwords < 5 || words[0] != 0x07230203u) return fxs_no(s, "not SPIR-V%s", "", 0);
    if (nwords > FX_SPIRV_MAX_WORDS) return fxs_no(s, "the shader is %s%lld words of SPIR-V: at most 65536", "", (long long)nwords);
    const uint32_t major = (words[1] >> 16) & 0xFF, minor = (words[1] >> 8) & 0xFF;
    if (major != 1 || minor > 5) return fxs_no(s, "SPIR-V 1.0 to 1.5 is taken, not this version (%s%lld)", "", (long long)words[1]);
    if (words[3] == 0 || words[3] > FX_SPIRV_MAX_IDS || words[4] != 0) return fxs_no(s, "a damaged SPIR-V header%s", "", 0);
    s->bound = words[3];
    s->ids = (FxsId *)calloc(s->bound, sizeof *s->ids);
    if (!s->ids) return fxs_no(s, "out of memory%s", "", 0);
    int ok = 0, entries = 0, models = 0, glsl_std = 0, outputs = 0, images = 0, pushes = 0, inputs = 0;
    uint32_t entry_fn = 0, push_struct = 0;
    int in_func = -1, in_block = -1;
    const uint32_t *member_names[FX_PARAMS_MAX * 4];   /* (word offsets of the push block's OpMemberName, by member) */
    size_t member_name_at[FX_PARAMS_MAX * 4], member_name_end[FX_PARAMS_MAX * 4];
    uint32_t member_offset[FX_PARAMS_MAX * 4];
    uint8_t member_has_offset[FX_PARAMS_MAX * 4];
    memset(member_names, 0, sizeof member_names);
    memset(member_has_offset, 0, sizeof member_has_offset);
    /* the decorations and names come before the types they name: kept by word offset, applied once the types are known */
    size_t *names_at = NULL;
    int nnames = 0, cap_names = 0;
    for (uint32_t i = 0; i < s->bound; i++) s->ids[i].block = -1, s->ids[i].func = -1;
    for (size_t w = 5; w < nwords;) {
        const uint32_t op = words[w] & 0xFFFF, len = words[w] >> 16;
        if (!len || w + len > nwords) { fxs_no(s, "a damaged instruction%s", "", 0); goto done; }
        const size_t end = w + len;
#define NEED(k) do { if (len < (k)) { fxs_no(s, "a damaged instruction (opcode %s%lld)", "", (long long)op); goto done; } } while (0)
#define RESULT(at) do { NEED((at) + 1); if (!fxs_id(s, words[w + (at)]) || s->ids[words[w + (at)]].op) { \
            fxs_no(s, "a damaged result id%s", "", 0); goto done; } s->ids[words[w + (at)]].op = (uint16_t)op; \
            if ((at) == 2) { if (!fxs_is_type(s, words[w + 1])) { \
                fxs_no(s, "an instruction's result type is not a type%s", "", 0); goto done; } \
                s->ids[words[w + 2]].ty = words[w + 1]; } } while (0)
        switch (op) {
        case FXS_OP_CAPABILITY:
            NEED(2);
            if (words[w + 1] > 1 && words[w + 1] != 50 && words[w + 1] != 51) {
                fxs_no(s, "the shader asks for a capability the template does not have (%s%lld): only Shader, Matrix, "
                       "ImageQuery and DerivativeControl", "", (long long)words[w + 1]);
                goto done;
            }
            break;
        case FXS_OP_EXTENSION:
            fxs_no(s, "the shader asks for an extension (%s): none is taken", fxs_string(s, w + 1, end), 0);
            goto done;
        case FXS_OP_EXT_INST_IMPORT: {
            RESULT(1);
            const char *name = fxs_string(s, w + 2, end);
            if (!name || strcmp(name, "GLSL.std.450")) {
                fxs_no(s, "the shader imports %s: only GLSL.std.450 is taken", name ? name : "?", 0);
                goto done;
            }
            s->ids[words[w + 1]].a = 1, glsl_std = 1;
            break;
        }
        case FXS_OP_EXT_INST: {
            NEED(5);
            RESULT(2);
            FxsId *set = fxs_id(s, words[w + 3]);
            const uint32_t fn = words[w + 4];
            if (!set || set->op != FXS_OP_EXT_INST_IMPORT || !set->a) { fxs_no(s, "an unknown extended instruction%s", "", 0); goto done; }
            /* (Modf and Frexp write through a pointer, the InterpolateAt ones read an input through one: not taken) */
            if (fn == 35 || fn == 51 || (fn >= 76 && fn <= 78)) {
                fxs_no(s, "the shader uses modf, frexp or interpolateAt%s (GLSL.std.450 %lld): use modf's and frexp's "
                       "other forms, without an out parameter", "", (long long)fn);
                goto done;
            }
            if (in_func < 0) { fxs_no(s, "an instruction outside a function%s", "", 0); goto done; }
            break;
        }
        case FXS_OP_MEMORY_MODEL:
            NEED(3);
            if (words[w + 1] != 0 || words[w + 2] != 1) { fxs_no(s, "the memory model is to be Logical GLSL450%s", "", 0); goto done; }
            models++;
            break;
        case FXS_OP_ENTRY_POINT: {
            NEED(4);
            const char *name = fxs_string(s, w + 3, end);
            if (words[w + 1] != 4 || !name || strcmp(name, "main")) {
                fxs_no(s, "the shader's entry point is to be a fragment shader's main%s", "", 0);
                goto done;
            }
            entries++, entry_fn = words[w + 2];
            break;
        }
        case FXS_OP_EXECUTION_MODE:
            NEED(3);
            if (words[w + 2] != 7) {
                fxs_no(s, "the shader asks for an execution mode the template does not have (%s%lld): only "
                       "origin_upper_left, which glslang gives every fragment shader", "", (long long)words[w + 2]);
                goto done;
            }
            break;
        case FXS_OP_SOURCE: case FXS_OP_SOURCE_CONTINUED: case FXS_OP_NAME: case FXS_OP_LINE:
            break;
        case FXS_OP_STRING:
            RESULT(1);
            break;
        case FXS_OP_MEMBER_NAME:
            NEED(4);
            if (nnames == cap_names) {
                cap_names = cap_names ? cap_names * 2 : 32;
                size_t *grown = (size_t *)realloc(names_at, sizeof *names_at * (size_t)cap_names);
                if (!grown) { fxs_no(s, "out of memory%s", "", 0); goto done; }
                names_at = grown;
            }
            names_at[nnames++] = w;
            break;
        case FXS_OP_DECORATE: {
            NEED(3);
            FxsId *t = fxs_id(s, words[w + 1]);
            const uint32_t d = words[w + 2];
            if (!t) { fxs_no(s, "a decoration of no id%s", "", 0); goto done; }
            /* (kept +1, 0 for none: 0xFFFFFFFF has no such number, and is refused, as the game side refuses it) */
            if ((d == FXS_DEC_LOCATION || d == FXS_DEC_BINDING || d == FXS_DEC_SET || d == FXS_DEC_BUILTIN) && len >= 4 &&
                words[w + 3] == 0xFFFFFFFFu) {
                fxs_no(s, "a decoration's value is too large (%s%lld)", "", (long long)words[w + 3]);
                goto done;
            }
            if (d == FXS_DEC_BLOCK) t->is_block = 1;
            else if (d == FXS_DEC_LOCATION && len >= 4) t->location = words[w + 3] + 1;
            else if (d == FXS_DEC_BINDING && len >= 4) t->binding = words[w + 3] + 1;
            else if (d == FXS_DEC_SET && len >= 4) t->set = words[w + 3] + 1;
            else if (d == FXS_DEC_BUILTIN && len >= 4) t->builtin = words[w + 3] + 1;
            else if (d == 1 || d == 3) {   /* SpecId, BufferBlock */
                fxs_no(s, "the shader has a specialization constant or a buffer%s: neither is in the template", "", 0);
                goto done;
            }
            break;
        }
        case FXS_OP_MEMBER_DECORATE:
            NEED(4);
            if (words[w + 3] == FXS_DEC_OFFSET && len >= 5) {
                /* (kept for every struct; only the push block's are read, once it is known) */
                if (nnames == cap_names) {
                    cap_names = cap_names ? cap_names * 2 : 32;
                    size_t *grown = (size_t *)realloc(names_at, sizeof *names_at * (size_t)cap_names);
                    if (!grown) { fxs_no(s, "out of memory%s", "", 0); goto done; }
                    names_at = grown;
                }
                names_at[nnames++] = w;
            } else if (words[w + 3] == FXS_DEC_BUILTIN) {
                fxs_no(s, "the shader declares a built-in block (gl_PerVertex)%s: a fragment shader has none", "", 0);
                goto done;
            }
            break;
        case FXS_OP_TYPE_VOID: case FXS_OP_TYPE_BOOL:
            RESULT(1);
            break;
        case FXS_OP_TYPE_INT: case FXS_OP_TYPE_FLOAT:
            RESULT(1);
            NEED(3);
            if (words[w + 2] != 32) { fxs_no(s, "numbers are 32 bits in the template, not %s%lld", "", (long long)words[w + 2]); goto done; }
            s->ids[words[w + 1]].a = 32;
            s->ids[words[w + 1]].b = op == FXS_OP_TYPE_INT && len >= 4 ? words[w + 3] : 0;
            break;
        case FXS_OP_TYPE_VECTOR: case FXS_OP_TYPE_MATRIX: case FXS_OP_TYPE_ARRAY:
            RESULT(1);
            NEED(4);
            if (!fxs_is_type(s, words[w + 2])) { fxs_no(s, "a damaged type%s", "", 0); goto done; }
            s->ids[words[w + 1]].a = words[w + 2], s->ids[words[w + 1]].b = words[w + 3];
            break;
        case FXS_OP_TYPE_IMAGE: {
            RESULT(1);
            NEED(9);
            FxsId *sampled = fxs_id(s, words[w + 2]);
            if (!sampled || sampled->op != FXS_OP_TYPE_FLOAT || words[w + 3] != 1 || words[w + 4] == 1 || words[w + 5] != 0 ||
                words[w + 6] != 0 || words[w + 7] != 1 || words[w + 8] != 0) {
                fxs_no(s, "the shader declares an image that is not the picture (a float sampler2D)%s", "", 0);
                goto done;
            }
            break;
        }
        case FXS_OP_TYPE_SAMPLED_IMAGE: {
            RESULT(1);
            NEED(3);
            FxsId *im = fxs_id(s, words[w + 2]);
            if (!im || im->op != FXS_OP_TYPE_IMAGE) { fxs_no(s, "a damaged sampler type%s", "", 0); goto done; }
            break;
        }
        case FXS_OP_TYPE_STRUCT:
            RESULT(1);
            for (uint32_t k = 2; k < len; k++)
                if (!fxs_is_type(s, words[w + k])) { fxs_no(s, "a damaged type%s", "", 0); goto done; }
            s->ids[words[w + 1]].a = (uint32_t)w;   /* (its word offset: its members) */
            break;
        case FXS_OP_TYPE_POINTER: {
            RESULT(1);
            NEED(4);
            const uint32_t sc = words[w + 2];
            if (sc != FXS_SC_UNIFORM_CONSTANT && sc != FXS_SC_INPUT && sc != FXS_SC_OUTPUT && sc != FXS_SC_PRIVATE &&
                sc != FXS_SC_FUNCTION && sc != FXS_SC_PUSH_CONSTANT) {
                fxs_no(s, "the shader declares memory of a kind the template does not have (storage class %s%lld): no "
                       "buffers, storage images or shared memory", "", (long long)sc);
                goto done;
            }
            if (!fxs_is_type(s, words[w + 3])) { fxs_no(s, "a damaged type%s", "", 0); goto done; }
            s->ids[words[w + 1]].sc = (uint8_t)sc, s->ids[words[w + 1]].a = words[w + 3];
            break;
        }
        case FXS_OP_TYPE_FUNCTION:
            RESULT(1);
            NEED(3);
            for (uint32_t k = 2; k < len; k++)
                if (!fxs_is_type(s, words[w + k])) { fxs_no(s, "a damaged type%s", "", 0); goto done; }
            break;
        case FXS_OP_CONSTANT_TRUE: case FXS_OP_CONSTANT_FALSE: case FXS_OP_CONSTANT_NULL:
            RESULT(2);
            break;
        case FXS_OP_CONSTANT:
            RESULT(2);
            NEED(4);
            s->ids[words[w + 2]].a = words[w + 1], s->ids[words[w + 2]].b = words[w + 3];
            break;
        case FXS_OP_CONSTANT_COMPOSITE:
            RESULT(2);
            break;
        case FXS_OP_VARIABLE: {
            RESULT(2);
            NEED(4);
            FxsId *pt = fxs_id(s, words[w + 1]);
            FxsId *v = &s->ids[words[w + 2]];
            const uint32_t sc = words[w + 3];
            if (!pt || pt->op != FXS_OP_TYPE_POINTER || pt->sc != sc) { fxs_no(s, "a damaged variable%s", "", 0); goto done; }
            v->sc = (uint8_t)sc, v->a = pt->a, v->global = in_func < 0, v->func = in_func;
            if (in_func >= 0 && sc != FXS_SC_FUNCTION) { fxs_no(s, "a damaged function variable%s", "", 0); goto done; }
            if (in_func < 0 && sc == FXS_SC_FUNCTION) { fxs_no(s, "a damaged global variable%s", "", 0); goto done; }
            if (len > 4 && sc != FXS_SC_PRIVATE && sc != FXS_SC_FUNCTION && sc != FXS_SC_OUTPUT) {
                fxs_no(s, "a damaged variable%s", "", 0);
                goto done;
            }
            if (sc == FXS_SC_UNIFORM_CONSTANT) images++;
            else if (sc == FXS_SC_OUTPUT) outputs++;
            else if (sc == FXS_SC_PUSH_CONSTANT) pushes++, push_struct = pt->a;
            else if (sc == FXS_SC_INPUT) inputs++;
            break;
        }
        case FXS_OP_FUNCTION:
            RESULT(2);
            NEED(5);
            if (in_func >= 0 || s->nfuncs >= FX_FUNCTIONS_MAX) { fxs_no(s, "too many functions, or one inside another%s", "", 0); goto done; }
            in_func = s->nfuncs++;
            s->funcs[in_func].id = words[w + 2], s->funcs[in_func].first = w, s->funcs[in_func].block0 = s->nblocks;
            s->ids[words[w + 2]].func = in_func;
            in_block = -1;
            break;
        case FXS_OP_FUNCTION_PARAMETER:
            RESULT(2);
            if (in_func < 0 || in_block >= 0) { fxs_no(s, "a damaged function parameter%s", "", 0); goto done; }
            break;
        case FXS_OP_FUNCTION_END:
            if (in_func < 0 || in_block >= 0) { fxs_no(s, "a function ends inside a block%s", "", 0); goto done; }
            s->funcs[in_func].end = end;
            s->funcs[in_func].nblocks = s->nblocks - s->funcs[in_func].block0;
            in_func = -1;
            break;
        case FXS_OP_LABEL:
            RESULT(1);
            if (in_func < 0 || in_block >= 0) { fxs_no(s, "a block outside a function, or inside another%s", "", 0); goto done; }
            if (s->nblocks == s->cap_blocks) {
                s->cap_blocks = s->cap_blocks ? s->cap_blocks * 2 : 64;
                FxsBlock *grown = (FxsBlock *)realloc(s->blocks, sizeof *s->blocks * (size_t)s->cap_blocks);
                if (!grown) { fxs_no(s, "out of memory%s", "", 0); goto done; }
                s->blocks = grown;
            }
            in_block = s->nblocks++;
            memset(&s->blocks[in_block], 0, sizeof s->blocks[in_block]);
            s->blocks[in_block].label = words[w + 1], s->blocks[in_block].first = end;
            s->ids[words[w + 1]].block = in_block - s->funcs[in_func].block0, s->ids[words[w + 1]].func = in_func;
            break;
        case FXS_OP_LOOP_MERGE:
            NEED(4);
            if (in_block < 0) { fxs_no(s, "a loop outside a block%s", "", 0); goto done; }
            s->blocks[in_block].merge = words[w + 1], s->blocks[in_block].cont = words[w + 2];
            info->loops++;
            break;
        case FXS_OP_BRANCH: case FXS_OP_BRANCH_CONDITIONAL: case FXS_OP_SWITCH: case FXS_OP_RETURN:
        case FXS_OP_RETURN_VALUE: case FXS_OP_UNREACHABLE:
            NEED(op == FXS_OP_BRANCH ? 2 : op == FXS_OP_BRANCH_CONDITIONAL ? 4 : op == FXS_OP_SWITCH ? 3 : 1);
            if (in_block < 0) { fxs_no(s, "a branch outside a block%s", "", 0); goto done; }
            s->blocks[in_block].term_op = op, s->blocks[in_block].term = w, s->blocks[in_block].end = end;
            in_block = -1;
            break;
        case FXS_OP_FUNCTION_CALL: case FXS_OP_LOAD: case FXS_OP_STORE: case FXS_OP_ACCESS_CHAIN:
        case FXS_OP_IN_BOUNDS_ACCESS_CHAIN:
            if (in_block < 0) { fxs_no(s, "an instruction outside a block%s", "", 0); goto done; }
            if (op != FXS_OP_STORE) RESULT(2);
            if (op == FXS_OP_STORE) {
                NEED(3);
                /* (a store into the push block, the picture or an input, through a variable or a pointer into one: not
                   writable, refused here as well as by the driver) */
                const int psc = fxs_pointer_sc(s, words[w + 1]);
                if (psc == FXS_SC_PUSH_CONSTANT || psc == FXS_SC_UNIFORM_CONSTANT || psc == FXS_SC_INPUT) {
                    fxs_no(s, "the shader writes to its params, its picture or its input%s", "", 0);
                    goto done;
                }
                if (psc < 0) { fxs_no(s, "a damaged store%s", "", 0); goto done; }
            } else if (op == FXS_OP_ACCESS_CHAIN || op == FXS_OP_IN_BOUNDS_ACCESS_CHAIN) {
                /* (a chain into the memory its base points into, as its type says) */
                NEED(4);
                FxsId *t = fxs_id(s, words[w + 1]);
                if (!t || t->op != FXS_OP_TYPE_POINTER || fxs_pointer_sc(s, words[w + 3]) != (int)t->sc) {
                    fxs_no(s, "a damaged access chain%s", "", 0);
                    goto done;
                }
            }
            break;
        default:
            if (!fxs_plain_op(op)) {
                const char *what = op == 252 || op == 4416 || op == 5380 ? "discard"
                                 : op == 99 ? "an image store" : (op >= 227 && op <= 242) ? "an atomic"
                                 : op == 224 || op == 225 ? "a barrier" : op == 63 || op == 64 ? "a memory copy"
                                 : op >= 48 && op <= 52 ? "a specialization constant" : "an instruction";
                fxs_no(s, "the shader uses %s the template does not have (opcode %lld)", what, (long long)op);
                goto done;
            }
            if (op != FXS_OP_NOP && op != FXS_OP_SOURCE_EXTENSION && op != FXS_OP_NO_LINE && op != FXS_OP_MODULE_PROCESSED &&
                op != FXS_OP_SELECTION_MERGE && op != FXS_OP_RETURN && op != FXS_OP_RETURN_VALUE && op != FXS_OP_UNREACHABLE) {
                RESULT(2);
                if (op != FXS_OP_UNDEF && in_block < 0) { fxs_no(s, "an instruction outside a block%s", "", 0); goto done; }
                /* (a pointer is made by a variable, an access chain or a parameter alone: one copied or chosen, by
                   OpCopyObject, OpSelect or OpPhi, would carry a write past the checks of the memory it points into) */
                if (fxs_id(s, words[w + 1])->op == FXS_OP_TYPE_POINTER) {
                    fxs_no(s, "the shader copies or chooses a pointer (opcode %s%lld): not in the template", "", (long long)op);
                    goto done;
                }
            }
            break;
        }
#undef NEED
#undef RESULT
        w = end;
    }
    if (in_func >= 0) { fxs_no(s, "the last function has no end%s", "", 0); goto done; }
    if (entries != 1 || models != 1) { fxs_no(s, "the shader is to have one entry point, a fragment shader's main%s", "", 0); goto done; }
    if (!glsl_std) { /* (allowed: a shader with no GLSL.std.450 call) */ }
    {
        FxsId *e = fxs_id(s, entry_fn);
        if (!e || e->op != FXS_OP_FUNCTION) { fxs_no(s, "the entry point is not a function%s", "", 0); goto done; }
    }
    /* ---- the resources ---- */
    if (outputs != 1) { fxs_no(s, "the shader is to have one output, `layout(location = 0) out vec4 color`%s", "", 0); goto done; }
    if (images > FX_INPUTS_MAX) { fxs_no(s, "the shader declares more than 4 inputs (%s%lld samplers)", "", (long long)images); goto done; }
    if (pushes > 1) { fxs_no(s, "the shader declares more than one params block%s", "", 0); goto done; }
    for (uint32_t i = 1; i < s->bound; i++) {
        FxsId *v = &s->ids[i];
        if (v->op != FXS_OP_VARIABLE || !v->global) continue;
        FxsId *t = fxs_id(s, v->a);
        uint32_t n = 0;
        if (v->sc == FXS_SC_UNIFORM_CONSTANT) {
            if (!t || t->op != FXS_OP_TYPE_SAMPLED_IMAGE || v->set != 1 || v->binding < 1 || v->binding > FX_INPUTS_MAX ||
                (info->inputs >> (v->binding - 1) & 1)) {
                fxs_no(s, "the picture is `layout(set = 0, binding = 0) uniform sampler2D scene`%s, one sampler, no array "
                          "(an output effect's pass reads its other inputs at bindings 1 to 3, one sampler each)", "", 0);
                goto done;
            }
            info->inputs |= 1u << (v->binding - 1);
            if (v->binding == 1) info->samples_scene = 1;
        } else if (v->sc == FXS_SC_OUTPUT) {
            if (v->location != 1 || v->builtin || !fxs_float_vec(s, v->a, &n) || n != 4) {
                fxs_no(s, "the output is `layout(location = 0) out vec4 color`%s", "", 0);
                goto done;
            }
        } else if (v->sc == FXS_SC_INPUT) {
            if (v->builtin == 15 + 1 && fxs_float_vec(s, v->a, &n) && n == 4) continue;   /* gl_FragCoord */
            if (v->location != 1 || v->builtin || !fxs_float_vec(s, v->a, &n) || n != 2) {
                fxs_no(s, "the inputs are `layout(location = 0) in vec2 uv` and gl_FragCoord%s", "", 0);
                goto done;
            }
            info->has_uv = 1;
        }
    }
    (void)inputs;
    /* ---- the params: the push block's members ---- */
    if (pushes) {
        FxsId *t = fxs_id(s, push_struct);
        if (!t || t->op != FXS_OP_TYPE_STRUCT || !t->is_block) { fxs_no(s, "the params are a `layout(push_constant) uniform` block%s", "", 0); goto done; }
        const size_t at = t->a;
        const uint32_t nm = (words[at] >> 16) - 2;
        if (nm > FX_PARAMS_MAX) { fxs_no(s, "the params block has more than 16 members%s", "", 0); goto done; }
        for (int k = 0; k < nnames; k++) {
            const size_t w = names_at[k];
            if (words[w + 1] != push_struct || words[w + 2] >= nm) continue;
            const uint32_t m = words[w + 2];
            if ((words[w] & 0xFFFF) == FXS_OP_MEMBER_NAME) {
                member_names[m] = words + w, member_name_at[m] = w + 3, member_name_end[m] = w + (words[w] >> 16);
            } else {
                member_offset[m] = words[w + 4], member_has_offset[m] = 1;
            }
        }
        for (uint32_t m = 0; m < nm; m++) {
            uint32_t n = 0;
            if (!fxs_float_vec(s, words[at + 2 + m], &n)) {
                fxs_no(s, "the params are floats and vec2, vec3 or vec4 (member %s%lld is not)", "", (long long)m);
                goto done;
            }
            const char *name = member_names[m] ? fxs_string(s, member_name_at[m], member_name_end[m]) : NULL;
            if (!name || !*name || strlen(name) >= FX_PARAM_NAME) {
                fxs_no(s, "a member of the params block has no name: compile with glslang's -g (docs/modding/gfx.md)%s", "", 0);
                goto done;
            }
            for (const char *p = name; *p; p++)
                if (!((*p >= 'a' && *p <= 'z') || (*p >= 'A' && *p <= 'Z') || (*p >= '0' && *p <= '9') || *p == '_')) {
                    fxs_no(s, "a param's name is letters, digits and _ (%s)", name, 0);
                    goto done;
                }
            for (int q = 0; q < info->nparams; q++)
                if (!strcmp(info->params[q].name, name)) { fxs_no(s, "two params are named %s", name, 0); goto done; }
            /* (in 64 bits: a mod's offset is any 32-bit number, and offset + 4n must not wrap past the check) */
            if (!member_has_offset[m] || member_offset[m] % 4 || (uint64_t)member_offset[m] + 4u * n > FX_PARAM_BYTES) {
                fxs_no(s, "the params block passes 128 bytes, or a member has no offset (%s)", name, 0);
                goto done;
            }
            FxParam *p = &info->params[info->nparams++];
            snprintf(p->name, sizeof p->name, "%s", name);
            p->offset = member_offset[m], p->components = n;
            if (p->offset + 4 * n > info->push_bytes) info->push_bytes = p->offset + 4 * n;
        }
    }
    /* ---- control flow: back edges only from a loop's continue block, every loop counted, no recursion ---- */
    for (int fi = 0; fi < s->nfuncs; fi++) {
        FxsFunc *f = &s->funcs[fi];
        for (int b = 0; b < f->nblocks; b++) {
            FxsBlock *B = &s->blocks[f->block0 + b];
            if (!B->end) { fxs_no(s, "a block has no end%s", "", 0); goto done; }
            /* each target of its terminator: a block of this function; one at or before it only from a continue block */
            const uint32_t op = B->term_op, len = words[B->term] >> 16;
            uint32_t targets[256];
            int nt = 0;
            if (op == FXS_OP_BRANCH) targets[nt++] = words[B->term + 1];
            else if (op == FXS_OP_BRANCH_CONDITIONAL) targets[nt++] = words[B->term + 2], targets[nt++] = words[B->term + 3];
            else if (op == FXS_OP_SWITCH) {
                targets[nt++] = words[B->term + 2];
                for (uint32_t k = 4; k < len && nt < 256; k += 2) targets[nt++] = words[B->term + k];
                if ((len - 3) / 2 + 1 > 256) { fxs_no(s, "a switch of more than 255 cases%s", "", 0); goto done; }
            }
            for (int k = 0; k < nt; k++) {
                const int to = fxs_block_of(s, f, targets[k]);
                if (to < 0) { fxs_no(s, "a branch out of its function%s", "", 0); goto done; }
                if (to > b) continue;
                FxsBlock *H = &s->blocks[f->block0 + to];
                if (!H->merge || H->cont != B->label || op != FXS_OP_BRANCH) {
                    fxs_no(s, "the shader branches back other than to a loop's start from its end (a goto, or a loop "
                           "glslang did not make)%s", "", 0);
                    goto done;
                }
            }
        }
        for (int b = 0; b < f->nblocks; b++) {
            FxsBlock *B = &s->blocks[f->block0 + b];
            if (!B->merge) continue;
            if (!(B->turns = fxs_loop_turns(s, f, b))) goto done;
        }
    }
    {
        FxsId *e = fxs_id(s, entry_fn);
        const uint64_t cost = fxs_cost(s, e->func);
        if (!cost) goto done;
        info->loop_cost = (uint32_t)cost;
        /* (the other functions too: one never called costs nothing, but a cycle of calls is refused wherever it is) */
        for (int fi = 0; fi < s->nfuncs; fi++)
            if (!fxs_cost(s, fi)) goto done;
    }
    ok = 1;
done:
    free(names_at);
    free(s->blocks);
    free(s->ids);
    if (!ok) memset(info, 0, sizeof *info);
    return ok;
}

/* The GLSL source a module made with glslang's -g keeps (OpSource and its OpSourceContinued), after the lines glslang adds
   before it (up to and with its first "#line 1"): copied into out (NUL-terminated, at most cap - 1 bytes). The length, or
   -1 when the module keeps no source, or it does not fit */
static inline long fx_spirv_source(const uint32_t *words, size_t nwords, char *out, size_t cap) {
    size_t n = 0;
    int found = 0;
    for (size_t w = 5; w < nwords;) {
        const uint32_t op = words[w] & 0xFFFF, len = words[w] >> 16;
        if (!len || w + len > nwords) return -1;
        size_t text = 0;
        if (op == FXS_OP_SOURCE && len > 4) text = w + 4, found = 1;
        else if (op == FXS_OP_SOURCE_CONTINUED && found && len > 1) text = w + 1;
        if (text) {
            const char *p = (const char *)(words + text);
            const size_t most = (w + len - text) * 4;
            const char *z = (const char *)memchr(p, 0, most);
            const size_t k = z ? (size_t)(z - p) : most;
            if (n + k >= cap) return -1;
            memcpy(out + n, p, k);
            n += k;
        }
        if (op == FXS_OP_FUNCTION) break;   /* (the debug section is over) */
        w += len;
    }
    if (!found || !cap) return -1;
    out[n] = 0;
    const char *mark = strstr(out, "#line 1\n");
    if (mark) {
        const size_t skip = (size_t)(mark - out) + 8;
        memmove(out, out + skip, n - skip + 1);
        n -= skip;
    }
    return (long)n;
}

#ifdef __cplusplus
}
#endif

#endif
