shaderc, glslang, SPIRV-Tools and SPIRV-Headers as the crate shaderc-sys 0.10.1 builds them from source (Cargo.lock,
whose build/ folder holds the sources; tools.lock's shaderc is made from them, builder/tools/), statically linked into the game's
Rust (the effect-compiler crate: a mod's screen effects compiled from GLSL when the mod asks for one) and into
longshot-builder's mod tools. No source of theirs is in this folder: only their licence notices, copied unmodified from
the crate's build/<project>/ folders:

- LICENSE.shaderc: https://github.com/google/shaderc, Apache-2.0 (build/shaderc/LICENSE)
- LICENSE.glslang: https://github.com/KhronosGroup/glslang, BSD-3-Clause, BSD-2-Clause, MIT, Apache-2.0 and, for the
  generated parser, GPL-3.0-or-later with the Bison exception (build/glslang/LICENSE.txt)
- LICENSE.spirv-tools: https://github.com/KhronosGroup/SPIRV-Tools, Apache-2.0 (build/spirv-tools/LICENSE)
- LICENSE.spirv-headers: https://github.com/KhronosGroup/SPIRV-Headers, MIT-style Khronos licence (build/spirv-headers/LICENSE)

Longshot's own shaders are compiled at build time with the pinned glslangValidator instead (builder/crates/gen-shaders), which no
build ships.

tree-sha256: 969ff5961cafad15c842507b7b1b105d8407577db39fc23ba221863002e88cbd
