#!/usr/bin/env python3
"""The screen-effect template's shared cases (B: the review of #2822's Renderer suggestion): hand-made SPIR-V modules,
each with what the check says of it, written to tests/data/spirv_cases.json. Both checks read that one file and must say
the same of every case: the renderer's C (gpu/vk/fx_spirv.h, tests/test_gfx_effects.py) and the game side's Rust port
(game/crates/api/src/spirv.rs, its tests). `ok` for a module taken, else the refusal's words, whole.

python -I -B tests/spirv_cases.py          writes the file
python -I -B tests/spirv_cases.py --check  says whether the file is this script's (exit 1 when not)
"""
import json
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "tests/data/spirv_cases.json"

# opcodes
CAPABILITY, MEMORY_MODEL, ENTRY_POINT, EXECUTION_MODE, EXTENSION = 17, 14, 15, 16, 10
MEMBER_NAME, DECORATE, MEMBER_DECORATE = 6, 71, 72
TYPE_VOID, TYPE_BOOL, TYPE_INT, TYPE_FLOAT, TYPE_VECTOR, TYPE_STRUCT, TYPE_POINTER, TYPE_FUNCTION = 19, 20, 21, 22, 23, 30, 32, 33
CONSTANT, FUNCTION, FUNCTION_END, VARIABLE, LOAD, STORE, ACCESS_CHAIN = 43, 54, 56, 59, 61, 62, 65
COPY_OBJECT, IADD, SLESS, LOOP_MERGE, LABEL, BRANCH, BRANCH_COND, RETURN = 83, 128, 177, 246, 248, 249, 250, 253
OUTPUT, FUNCTION_SC, PUSH = 3, 7, 9
LOCATION, BLOCK, OFFSET = 30, 2, 35


def text(s):
    b = s.encode() + b"\0"
    b += b"\0" * (-len(b) % 4)
    return list(struct.unpack("<%dI" % (len(b) // 4), b))


def ins(op, *operands):
    return [((1 + len(operands)) << 16) | op, *operands]


def module(offset=4, location=0, vector_of=3, debug=(), types=(), body=(), header=(0x07230203, 0x00010000, 0, 100, 0)):
    """The least module the template takes (a fragment main that returns, `out vec4` at location 0, a params block of
    one float `a` at byte `offset`), with more debug instructions, types and constants, and a body"""
    m = list(header)
    m += ins(CAPABILITY, 1)
    m += ins(MEMORY_MODEL, 0, 1)
    m += ins(ENTRY_POINT, 4, 10, *text("main"))
    m += ins(EXECUTION_MODE, 10, 7)
    for d in debug:
        m += d
    m += ins(MEMBER_NAME, 7, 0, *text("a"))
    m += ins(DECORATE, 6, LOCATION, location)
    m += ins(MEMBER_DECORATE, 7, 0, OFFSET, offset)
    m += ins(DECORATE, 7, BLOCK)
    m += ins(TYPE_VOID, 1)
    m += ins(TYPE_FUNCTION, 2, 1)
    m += ins(TYPE_FLOAT, 3, 32)
    m += ins(TYPE_VECTOR, 4, vector_of, 4)
    m += ins(TYPE_POINTER, 5, OUTPUT, 4)
    m += ins(VARIABLE, 5, 6, OUTPUT)
    m += ins(TYPE_STRUCT, 7, 3)
    m += ins(TYPE_POINTER, 8, PUSH, 7)
    m += ins(VARIABLE, 8, 9, PUSH)
    for t in types:
        m += t
    m += ins(FUNCTION, 1, 10, 0, 2)
    m += ins(LABEL, 11)
    for b in body:
        m += b
    if not body or body[-1][0] & 0xFFFF not in (BRANCH, RETURN):
        m += ins(RETURN)
    m += ins(FUNCTION_END)
    return m


INT = [ins(TYPE_INT, 20, 32, 1), ins(CONSTANT, 20, 21, 0), ins(CONSTANT, 20, 26, 4), ins(CONSTANT, 20, 27, 1),
       ins(TYPE_POINTER, 22, FUNCTION_SC, 20), ins(TYPE_BOOL, 28)]


def loop(reset_in_header):
    """`for (int i = 0; i < 4; i++) {}` as glslang lays it out, its counter set again in its header when asked"""
    return module(types=INT, body=[
        ins(VARIABLE, 22, 30, FUNCTION_SC), ins(STORE, 30, 21), ins(BRANCH, 12),
        ins(LABEL, 12), ins(LOOP_MERGE, 14, 13, 0), *([ins(STORE, 30, 21)] if reset_in_header else []), ins(BRANCH, 15),
        ins(LABEL, 15), ins(LOAD, 20, 31, 30), ins(SLESS, 28, 32, 31, 26), ins(BRANCH_COND, 32, 16, 14),
        ins(LABEL, 16), ins(BRANCH, 13),
        ins(LABEL, 13), ins(LOAD, 20, 33, 30), ins(IADD, 20, 34, 33, 27), ins(STORE, 30, 34), ins(BRANCH, 12),
        ins(LABEL, 14), ins(RETURN)])


SHAPE = "a loop is to be a for loop counted with constants, `for (int i = A; i < B; i += C)`"
PUSH_FLOAT = [ins(TYPE_INT, 20, 32, 1), ins(CONSTANT, 20, 21, 0), ins(TYPE_POINTER, 22, PUSH, 3),
              ins(CONSTANT, 3, 24, 0x3F800000)]

CASES = [
    ("the least module", module(), "ok"),
    ("a counted loop", loop(False), "ok"),
    ("not SPIR-V", [0x12345678, 0x00010000, 0, 100, 0], "not SPIR-V"),
    ("an extension", module(debug=[ins(EXTENSION, *text("SPV_x"))]),
     "the shader asks for an extension (SPV_x): none is taken"),
    # (the C added 4n to a 32-bit offset, which wrapped past the check)
    ("an offset that wraps", module(offset=0xFFFFFFFC), "the params block passes 128 bytes, or a member has no offset (a)"),
    # (the C kept a decoration +1, which wrapped to "none")
    ("a location too large", module(location=0xFFFFFFFF), "a decoration's value is too large (4294967295)"),
    # (the C and the port looked only at a store into a variable itself)
    ("a store through a chain into the params",
     module(types=PUSH_FLOAT, body=[ins(ACCESS_CHAIN, 22, 23, 9, 21), ins(STORE, 23, 24)]),
     "the shader writes to its params, its picture or its input"),
    ("a pointer copied", module(body=[ins(COPY_OBJECT, 8, 25, 9)]),
     "the shader copies or chooses a pointer (opcode 83): not in the template"),
    # (the loop's scan of its counter's stores left its header out)
    ("a counter set again in its loop's header", loop(True), SHAPE + " (its counter is changed inside it)"),
    # (types and ids were not checked)
    ("a vector of no type", module(vector_of=99), "a damaged type"),
    ("a result type that is not a type", module(types=[ins(TYPE_INT, 20, 32, 1), ins(CONSTANT, 20, 21, 0),
                                                         ins(CONSTANT, 21, 24, 0)]),
     "an instruction's result type is not a type"),
]


def cases():
    return [{"name": n, "expect": e, "words": w} for n, w, e in CASES]


def text_of():
    return json.dumps(cases(), indent=1) + "\n"


def main():
    if "--check" in sys.argv[1:]:
        ok = OUT.is_file() and OUT.read_text(encoding="utf-8") == text_of()
        print("ok" if ok else "tests/data/spirv_cases.json is not this script's: python -I -B tests/spirv_cases.py")
        return 0 if ok else 1
    OUT.write_text(text_of(), encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
