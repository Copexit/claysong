"""Game-free contracts for the pinned CRT imports, the CRT filter mod's fragment ports and their SPIR-V.

Checks every imported byte against its pinned SHA-256, the complete adapted filter
math against the upstream sections, defaults and the output effect's fragment ABI (the
template's binding 0, the renderer's SourceSize and OutputSize, the mod's style), the
area-box formula and its rational reference cases, and that each .glsl.spv the build compiles
(gen/shaders, gen-shaders) keeps its .glsl as the source it was compiled from
(glslang's -g, as the game compares them).
These are source checks, not GPU execution: tests/test_output_fx_parity.py runs them.

    python -I -B tests/test_crt_shaders.py
"""
import argparse
from fractions import Fraction
import hashlib
import re
import runpy
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
IMPORTS = ROOT / "third_party/crt_shaders"
SHADERS = ROOT / "game/mods/crt/effects"
COMPILED = ROOT / "gen/shaders/mods/crt/effects"
COMMIT = "2345ee91602a7404d3a1a6a5df6108d7305fdad4"
PINNED = {
    "crt/shaders/crt-lottes.slang": "e382eec413c2acf5d03cce65d447347553032acf2e550826d0142a9c51d559ef",
    "crt/shaders/hyllian/crt-hyllian-fast.slang": "4b8dc17d092440d6e1edd31aaea41165bc491e82e112ddb974f1db2d450be11e",
    "crt/shaders/zfast_crt/zfast_crt_finemask.slang": "0214419beed4c08d991288e90f8a73700fd7da567a454ad2ffe725b3b6eea366",
    "crt/shaders/zfast_crt/zfast_crt_impl.inc": "e1006274577b85f18ed793856b46f92d5cd6f6207a98af398004644006907bf1",
}
NAMES = ("lottes", "hyllian", "zfast", "downsample")


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def tokens(text):
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    text = re.sub(r"//[^\n]*", "", text)
    return re.sub(r"\s+", "", text)


def same(expected, actual, label):
    require(tokens(expected) == tokens(actual), label + ": differs from the pinned math/declared adapter changes")


def body(text, marker="void main()"):
    start = text.index("{", text.index(marker)) + 1
    end, depth = start, 1
    while depth:
        depth += (text[end] == "{") - (text[end] == "}")
        end += 1
    return text[start:end - 1]


def defaults(upstream, adapter, exceptions=()):
    original = dict(re.findall(r'^#pragma parameter (\w+) "[^"]*" ([-0-9.]+)', upstream, re.M))
    fixed = dict(re.findall(r"^const float (\w+) = ([-0-9.]+);", adapter, re.M))
    expected = {key: value for key, value in original.items() if key not in exceptions}
    require(set(expected) == set(fixed), "fixed parameter names differ from the upstream defaults")
    for key, value in expected.items():
        require(Fraction(value) == Fraction(fixed[key]), f"{key}: not the upstream default {value}")


def check_imports():
    manifest = (IMPORTS / "SHA256SUMS").read_text(encoding="utf-8")
    expected = "".join(f"{digest}  {path}\n" for path, digest in PINNED.items())
    require(manifest == expected, "SHA256SUMS does not name exactly the four pinned originals")
    provenance = (IMPORTS / "PROVENANCE.md").read_text(encoding="utf-8")
    require(COMMIT in provenance and "libretro/slang-shaders" in provenance, "provenance lost its upstream commit")
    policy = runpy.run_path(str(ROOT / "scripts/check_third_party.py"))
    require(policy["recorded"](provenance) == policy["tree_hash"](str(ROOT), "crt_shaders"),
            "CRT import tree differs from its provenance under the repository's third-party rule")
    for text in ("Timothy Lottes", "PUBLIC DOMAIN", "Hyllian", "cgwg", "DariusG", "hunterk", "MIT",
                 "Greg Hogan", "SoltanGris42", "GPL-2.0-or-later", "Inigo Quilez", ".gitattributes"):
        require(text in provenance, f"provenance missing {text}")
    present = {p.relative_to(IMPORTS).as_posix() for p in IMPORTS.rglob("*") if p.is_file()}
    require(present == set(PINNED) | {"PROVENANCE.md", "SHA256SUMS", ".gitattributes"},
            "unexpected import or missing packaging file")
    attributes = (IMPORTS / ".gitattributes").read_text(encoding="utf-8")
    require("*.slang -text" in attributes and "*.inc -text" in attributes, "Git must preserve original bytes")
    source = {}
    for path, digest in PINNED.items():
        data = (IMPORTS / path).read_bytes()
        require(hashlib.sha256(data).hexdigest() == digest, f"{path}: changed upstream bytes (including line endings)")
        require(path in provenance and digest in provenance, f"{path}: missing provenance hash/path")
        source[path] = data.decode("utf-8").replace("\r\n", "\n")
    return source


def check_abi(adapter, name):
    code = tokens(adapter)
    require(code.startswith("#version450"), f"{name}: not GLSL 450")
    require("local_size" not in code and "imageStore" not in code and "image2D" not in code, f"{name}: not a fragment pass")
    sampler = "src" if name == "downsample" else "Source"
    out = "color" if name == "downsample" else "FragColor"
    require(f"layout(set=0,binding=0)uniformsampler2D{sampler};" in code, f"{name}: missing the template's binding 0")
    require(f"layout(location=0)outvec4{out};" in code, f"{name}: the output is one vec4 at location 0")
    require(len(re.findall(r"layout\(set=", code)) == 1, f"{name}: unexpected descriptor")
    require(not re.search(r"\btexture\s*\(", adapter), f"{name}: samples must use explicit LOD 0")
    if name == "downsample":
        require("layout(push_constant)uniformP{vec4OutputSize;}pc;" in code, "downsample: OutputSize, the renderer's, alone")
        require("constivec2pixel=ivec2(gl_FragCoord.xy);" in code, "downsample: missing output-pixel coordinates")
    else:
        require("layout(push_constant)uniformP{vec4SourceSize;vec4OutputSize;floatstyle;}pc;" in code,
                f"{name}: expected exactly the SourceSize/OutputSize (the renderer's) and style (the mod's) params")
        require("vec2vTexCoord=gl_FragCoord.xy*pc.OutputSize.zw;" in code, f"{name}: missing pixel-centre UVs")


def check_lottes(upstream, adapter):
    notice = upstream[upstream.index("// PUBLIC DOMAIN"):upstream.index("#pragma stage fragment")]
    require(notice in adapter, "Lottes dedication/attribution changed")
    defaults(upstream, adapter, ("warpX", "warpY", "shadowMask"))
    for macro in ("#define warpX (pc.style == 1.0 ? 0.0 : 0.031)",
                  "#define warpY (pc.style == 1.0 ? 0.0 : 0.041)",
                  "#define shadowMask (pc.style == 1.0 ? 2.0 : 1.0)"):
        require(macro in adapter, "Lottes style 1 must be flat grille and style 2 the original curved TV mask")
    require("#define DO_BLOOM 1" in adapter, "Lottes bloom disabled")
    require(not re.search(r"^\s*#define SIMPLE_LINEAR_GAMMA", adapter, re.M), "Lottes default gamma changed")
    original_fragment = upstream[upstream.index("#pragma stage fragment"):]
    expected = original_fragment[original_fragment.index("//Uncomment"):original_fragment.index("void main()")]
    expected = expected.replace("params.", "").replace("global.", "pc.")
    expected = expected.replace("texture(Source,pos.xy)", "textureLod(Source,pos.xy,0.0)")
    actual = adapter[adapter.index("//Uncomment"):adapter.index("void main()")]
    same(expected, actual, "Lottes transfer/filter/beam/bloom/warp/mask functions")
    expected = body(original_fragment).replace("params.", "").replace("global.", "pc.")
    expected = re.sub(r"#ifdef GL_ES.*?#endif", "", expected, flags=re.S)
    actual = body(adapter)
    same(expected, actual[actual.index("vec2 pos = Warp"):], "Lottes composition")


def check_hyllian(upstream, adapter):
    notice = upstream[upstream.index("/*"):upstream.index("*/") + 2]
    require(notice in adapter, "Hyllian full MIT notice/credits changed")
    defaults(upstream, adapter)
    for macro in ("#define SourceSize pc.SourceSize", "#define TextureSize SourceSize.xy",
                  "#define COMPAT_TEXTURE(tex, coord) textureLod(tex, coord, 0.0)"):
        require(macro in adapter, "Hyllian source sampling contract changed")
    for name in ("GAMMA_IN", "GAMMA_OUT"):
        original = re.search(r"^#define " + name + r"[^\n]*", upstream, re.M).group(0)
        require(original in adapter, f"Hyllian {name} changed")
    for expression in ("vec2 tex_size = vec2(TextureSize.x, TextureSize.y);", "vec2 ps = 1.0/tex_size;",
                       "vTexCoord.xy += ps * vec2(-0.49999, 0.0);"):
        require(tokens(expression) in tokens(body(adapter)), "Hyllian lost its vertex ps/coordinate offset")
    require("TexCoord.xy + ps * vec2(-0.49999, 0.0)" in upstream, "pinned Hyllian vertex formula changed")
    expected = body(upstream[upstream.index("#pragma stage fragment"):])
    expected = expected.replace("vec2 dy = vec2(0.0, ps.y);", "")
    expected = expected.replace("color = GAMMA_IN(color);", "color = max(color, vec3(0.0)); color = GAMMA_IN(color);")
    expected = expected.replace("global.OutputSize", "pc.OutputSize")
    actual = body(adapter)
    same(expected, actual[actual.index("vec2 dx ="):], "Hyllian cubic/gamma/scanline/dotmask math")


def check_zfast(wrapper, upstream, adapter):
    notice = upstream[:upstream.index("*/") + 2]
    require(notice in adapter, "zfast full GPL notice/credits changed")
    defaults(upstream, adapter)
    require('#include "zfast_crt_impl.inc"' in wrapper, "zfast wrapper no longer includes the pinned implementation")
    for source in (wrapper, adapter):
        require(re.search(r"^#define FINEMASK$", source, re.M), "zfast must select FINEMASK")
    for expression in ("float maskFade = 0.3333*MASK_FADE;", "vec2 invDims = 1.0/pc.SourceSize.xy;"):
        require(tokens(expression) in tokens(body(adapter)), "zfast lost its vertex maskFade/invDims")
    require("maskFade = 0.3333*MASK_FADE;" in upstream and "invDims = 1.0/params.SourceSize.xy;" in upstream,
            "pinned zfast vertex formulas changed")
    expected = body(upstream[upstream.index("#pragma stage fragment"):])
    expected = re.sub(r"#if defined\(BLACK_OUT_BORDER\).*?#endif", "", expected, flags=re.S)
    expected = expected.replace("params.", "pc.").replace("texture(Source, p)", "textureLod(Source, p, 0.0)")
    expected = expected.replace("FragColor.rgb =", "vec3 outColor =")
    expected += "\nFragColor = vec4(outColor, 1.0);"
    actual = body(adapter)
    same(expected, actual[actual.index("vec2 p ="):], "zfast scaling/finemask/scanline/fade math and opaque alpha")


# The whole box body is pinned here so the reference below describes the shader's
# actual footprint, loop bounds, texelFetch weights and normalization, not a bilinear stand-in.
# The loops are the effect template's counted ones, at most 32 texels each way, each stopping
# at the footprint's end (the compute shader's bound): the same sums in the same order.
BOX_BODY = """
    const ivec2 pixel = ivec2(gl_FragCoord.xy);
    const ivec2 targetSize = ivec2(pc.OutputSize.xy);
    const ivec2 sourceSize = textureSize(src, 0);
    const vec2 scale = vec2(sourceSize) / vec2(targetSize);
    const vec2 firstEdge = vec2(pixel) * scale;
    const vec2 lastEdge = min(vec2(pixel + ivec2(1)) * scale, vec2(sourceSize));
    const ivec2 first = ivec2(floor(firstEdge));
    const ivec2 end = min(ivec2(ceil(lastEdge)), sourceSize);
    vec3 sum = vec3(0.0);
    for (int dy = 0; dy < 32; ++dy) {
        const int y = first.y + dy;
        if (y >= end.y) break;
        const float wy = max(0.0, min(lastEdge.y, float(y + 1)) - max(firstEdge.y, float(y)));
        for (int dx = 0; dx < 32; ++dx) {
            const int x = first.x + dx;
            if (x >= end.x) break;
            const float wx = max(0.0, min(lastEdge.x, float(x + 1)) - max(firstEdge.x, float(x)));
            sum += texelFetch(src, ivec2(x, y), 0).rgb * (wx * wy);
        }
    }
    const vec2 extent = lastEdge - firstEdge;
    color = vec4(sum / (extent.x * extent.y), 1.0);
"""


def axis_weights(source, target, pixel):
    first_edge = Fraction(pixel * source, target)
    last_edge = Fraction((pixel + 1) * source, target)
    first = first_edge.numerator // first_edge.denominator
    end = min(-(-last_edge.numerator // last_edge.denominator), source)
    return [(i, max(Fraction(0), min(last_edge, i + 1) - max(first_edge, i)) / (last_edge - first_edge))
            for i in range(first, end)]


def box_reference(source, width, height):
    return [[sum(source[sy][sx] * wx * wy
                 for sy, wy in axis_weights(len(source), height, y)
                 for sx, wx in axis_weights(len(source[0]), width, x))
             for x in range(width)] for y in range(height)]


def check_box(adapter):
    same(BOX_BODY, body(adapter), "area box footprint/weights/normalization")
    require(not re.search(r"\btextureLod\s*\(", adapter), "box filter must use source texels, not bilinear guesses")
    for source in range(1, 10):
        for target in range(1, 13):
            for pixel in range(target):
                weights = axis_weights(source, target, pixel)
                require(all(0 <= i < source and w > 0 for i, w in weights), "box taps outside the source")
                require(sum(w for _, w in weights) == 1, "box weights do not preserve constant colour")
    require(box_reference([[0, 1, 0]], 2, 1) == [[Fraction(1, 3), Fraction(1, 3)]], "noninteger reduction")
    require(box_reference([[0, 1]], 3, 2) == [[0, Fraction(1, 2), 1]] * 2, "source smaller than virtual raster")
    require(box_reference([[0, 0, 0], [0, 1, 0], [0, 0, 0]], 2, 2) == [[Fraction(1, 9)] * 2] * 2,
            "two-dimensional overlap weights")
    require(box_reference([[0, 1, 0], [1, 0, 1]], 1, 3) == [[Fraction(1, 3)], [Fraction(1, 2)], [Fraction(2, 3)]],
            "one shrinking axis and one growing axis")
    require(box_reference([[1]], 5, 7) == [[1] * 5] * 7, "single-texel source")


def spirv_source(data):
    """The GLSL a SPIR-V module keeps (glslang's -g: OpSource's string, then OpSourceContinued's), or None"""
    words = [int.from_bytes(data[i:i + 4], "little") for i in range(0, len(data) - len(data) % 4, 4)]
    require(len(words) > 5 and words[0] == 0x07230203, "not SPIR-V")

    def text(ws):
        raw = b"".join(w.to_bytes(4, "little") for w in ws)
        return raw[:raw.index(b"\0")].decode("utf-8") if b"\0" in raw else raw.decode("utf-8")
    out, at = None, 5
    while at < len(words):
        n, op = words[at] >> 16, words[at] & 0xFFFF
        require(n > 0, "damaged SPIR-V")
        if op == 3 and n > 4:   # (OpSource: language, version, file, source)
            out = text(words[at + 4:at + n])
        elif op == 2 and out is not None:   # (OpSourceContinued)
            out += text(words[at + 1:at + n])
        at += n
    # (glslang's own lines before the source, up to "#line 1", as api::spirv::source drops them)
    if out is not None and "#line 1\n" in out:
        out = out[out.index("#line 1\n") + 8:]
    return out


def check_spirv():
    # (nothing compiled is checked in: gen-shaders compiles each into gen/shaders at every build, with the
    # pinned glslang; the build installs it beside the .glsl)
    for name in NAMES:
        glsl = SHADERS / (name + ".glsl")
        require(not (SHADERS / (name + ".glsl.spv")).exists(), f"{name}.glsl.spv is checked in: the build compiles it")
        spv = COMPILED / (name + ".glsl.spv")
        require(spv.is_file(), f"gen/shaders has no {spv.name}: mise run shaders (cargo run -q --locked -p gen-shaders -- all --pinned)")
        kept = spirv_source(spv.read_bytes())
        require(kept is not None and kept.replace("\r\n", "\n") == glsl.read_text(encoding="utf-8").replace("\r\n", "\n"),
                f"gen/shaders' {spv.name}: not compiled from {glsl.name} as it is; mise run shaders")
    # (the TypeScript mod names each shader in its effect's passes; the game reads the .glsl.spv the build put beside it)
    passes = (ROOT / "game/mods/crt/src/crt.ts").read_text(encoding="utf-8")
    for name in NAMES:
        require(f'"effects/{name}.glsl"' in passes, f"the CRT mod's effect does not use effects/{name}.glsl")
    require(not (ROOT / "gpu/vk/shaders/crt_lottes.comp").exists(), "the renderer's own CRT shaders are back")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.parse_args()
    source = check_imports()
    ports = {name: (SHADERS / (name + ".glsl")).read_text(encoding="utf-8") for name in NAMES}
    for name, adapter in ports.items():
        check_abi(adapter, name)
    check_lottes(source["crt/shaders/crt-lottes.slang"], ports["lottes"])
    check_hyllian(source["crt/shaders/hyllian/crt-hyllian-fast.slang"], ports["hyllian"])
    check_zfast(source["crt/shaders/zfast_crt/zfast_crt_finemask.slang"],
                source["crt/shaders/zfast_crt/zfast_crt_impl.inc"], ports["zfast"])
    check_box(ports["downsample"])
    check_spirv()
    print("PASS: four byte-identical CRT imports, provenance, defaults, complete filter math, fragment ABI and area-box contracts")
    print("PASS: the CRT mod's four compiled effects keep their .glsl as their source, and the mod uses them")


if __name__ == "__main__":
    main()
