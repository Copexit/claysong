# shellcheck shell=bash disable=SC2034   # (PACK and VERSION: make.sh reads them)
# linux-x64/shaderc (builder/tools/make.sh): libshaderc_combined.a, compiled by tools.lock's clang against its sysroot
# (glibc 2.35, GCC 13's libstdc++), as the builder and the game it is linked into are.
build_tools install "$DEPS/shaderc-tools" --system linux-x64 --only llvm sysroot --cache "$DEPS/tools-cache"
CLANG=$DEPS/shaderc-tools/tools/llvm/bin/clang
# (the bundle's llvm has clang alone: clang++ is clang under that name)
mkdir -p "$DEPS/shaderc-tools/bin" && ln -sf "$CLANG" "$DEPS/shaderc-tools/bin/clang++"
build_shaderc "$DEPS/src-shaderc" "$DEPS/shaderc" -DCMAKE_SYSROOT="$DEPS/shaderc-tools/tools/sysroot" \
    -DCMAKE_C_COMPILER="$CLANG" -DCMAKE_CXX_COMPILER="$DEPS/shaderc-tools/bin/clang++" \
    -DCMAKE_AR="$(command -v ar)" -DCMAKE_RANLIB="$(command -v ranlib)"
PACK=$DEPS/shaderc
VERSION=$SHADERC_SYS_VER
