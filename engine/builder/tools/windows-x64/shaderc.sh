# shellcheck shell=bash disable=SC2034   # (PACK and VERSION: make.sh reads them)
# windows-x64/shaderc (builder/tools/make.sh): libshaderc_combined.a for x86-64 Windows, cross-built with llvm-mingw's Linux
# build (libc++, the UCRT), as the builder and the game it is linked into are. No time stamps in its objects.
mingw_linux   # (MINGW)
SHADERC_FLAGS=-mno-incremental-linker-compatible
build_shaderc "$WINDOWS_DEPS/src-shaderc" "$WINDOWS_DEPS/shaderc" -DCMAKE_SYSTEM_NAME=Windows \
    -DCMAKE_SYSTEM_PROCESSOR=x86_64 -DCMAKE_C_COMPILER="$MINGW/bin/x86_64-w64-mingw32-clang" \
    -DCMAKE_CXX_COMPILER="$MINGW/bin/x86_64-w64-mingw32-clang++" -DCMAKE_AR="$MINGW/bin/llvm-ar" \
    -DCMAKE_RANLIB="$MINGW/bin/llvm-ranlib" -DCMAKE_RC_COMPILER="$MINGW/bin/x86_64-w64-mingw32-windres"
PACK=$WINDOWS_DEPS/shaderc
VERSION=$SHADERC_SYS_VER
