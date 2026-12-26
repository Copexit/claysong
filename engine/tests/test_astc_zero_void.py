"""RX_VK_ASTC_ZERO_VOID's block rewrite (astc_zero_void_copy in vk_texture.cpp, cut out with tests/srccut.py and compiled against
gpu/vk/texdecode):
  - every all-zero 16-byte block, and only those, is copied as the void-extent block FC FD FF FF FF FF FF FF 00 x8; the count comes back;
  - that block is a legal one and decodes to 00000000 for every texel, linear and sRGB, at the 4x4 .. 12x12 footprints, where an
    all-zero block is an illegal one (the GPU's error colour);
  - its cost: MB/s of the copy, printed (the staging copy native ASTC uploads now take).
Run with --cxx clang++ or g++."""
import argparse
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'tests'))
from srccut import block

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

HARNESS = r"""
#include <cassert>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <vector>
#include "texdecode/texdecode.h"
namespace texdecode = mkwvk::texdecode;
@FN@
int main() {
    static const uint8_t legal[16] = {0xbe, 0x87, 0xd5, 0x47, 0x3e, 0xb6, 0x10, 0xa8, 0xd2, 0xc3, 0xf6, 0xea, 0x00, 0xe6, 0x5e, 0x8d};
    static const uint8_t want[16] = {0xFC, 0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0};
    std::vector<uint8_t> in(5 * 16, 0), out(5 * 16, 0x5A);
    memcpy(&in[16], legal, 16);
    in[3 * 16 + 15] = 1;   // (zero but its last byte)
    in[4 * 16] = 1;        // (zero but its first byte)
    assert(astc_zero_void_copy(out.data(), in.data(), in.size()) == 2);
    assert(!memcmp(&out[0], want, 16) && !memcmp(&out[2 * 16], want, 16));
    assert(!memcmp(&out[16], &in[16], 16) && !memcmp(&out[3 * 16], &in[3 * 16], 32));
    uint8_t px[12 * 12 * 4];
    const uint8_t zero[16] = {};
    for (uint32_t f : {4u, 5u, 6u, 8u, 10u, 12u})
        for (bool srgb : {false, true}) {
            memset(px, 0x5A, sizeof px);
            assert(texdecode::astc_decode_block(want, f, f, srgb, px));   // (legal)
            for (uint32_t i = 0; i < f * f * 4; i++) assert(px[i] == 0);
            assert(!texdecode::astc_decode_block(zero, f, f, srgb, px));   // (illegal: the error colour)
        }
    std::vector<uint8_t> big(64u << 20, 0), dst(big.size());
    for (size_t i = 0; i < big.size(); i += 32) big[i] = 7;   // (half the blocks zero)
    astc_zero_void_copy(dst.data(), big.data(), big.size());
    const auto t0 = std::chrono::steady_clock::now();
    const uint64_t n = astc_zero_void_copy(dst.data(), big.data(), big.size());
    const double s = std::chrono::duration<double>(std::chrono::steady_clock::now() - t0).count();
    assert(n == big.size() / 32);
    printf("astc_zero_void_copy: %.0f MB/s, %.3f ms per MB\n", 64 / s, s * 1e3 / 64);
}
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="c++")
    args = parser.parse_args()
    source = (ROOT / 'gpu/vk/vk_texture.cpp').read_text()
    text = HARNESS.replace('@FN@', block(source, 'uint64_t astc_zero_void_copy('))
    with tempfile.TemporaryDirectory() as folder:
        cpp = Path(folder) / 'zv.cpp'
        exe = Path(folder) / 'zv.exe'
        cpp.write_text(text)
        subprocess.run([args.cxx, '-std=c++20', '-O2', '-Wall', '-Wextra', '-Werror', '-I', ROOT / 'gpu/vk', cpp,
                        ROOT / 'gpu/vk/texdecode/astc.cpp', '-o', exe], check=True)
        subprocess.run([exe], check=True)
    print("PASS")


if __name__ == '__main__':
    main()
