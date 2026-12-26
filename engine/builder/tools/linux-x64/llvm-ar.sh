# shellcheck shell=bash disable=SC2034   # (PACK and VERSION: make.sh reads them)
# linux-x64/llvm-ar (builder/tools/make.sh): LLVM's release's llvm-ar, stripped, and its license: the archiver of a builder
# compiled from source (its crates' C). An archive apart from llvm's, which a release's builder carries and the compiler
# stamp is of.
fetch "https://github.com/llvm/llvm-project/releases/download/llvmorg-$LLVM_VER/LLVM-$LLVM_VER-Linux-X64.tar.xz" llvm.tar.xz "$LLVM_SHA256"
rm -rf "$DEPS/llvm-ar" "$DEPS/llvm-x" && mkdir -p "$DEPS/llvm-ar/bin" "$DEPS/llvm-x"
tar -xJf "$DL/llvm.tar.xz" -C "$DEPS/llvm-x" --strip-components=1 --wildcards '*/bin/llvm-ar' '*/bin/llvm-objcopy'
"$DEPS/llvm-x/bin/llvm-objcopy" --strip-all "$DEPS/llvm-x/bin/llvm-ar" "$DEPS/llvm-ar/bin/llvm-ar"
rm -rf "$DEPS/llvm-x"
fetch "https://raw.githubusercontent.com/llvm/llvm-project/llvmorg-$LLVM_VER/llvm/LICENSE.TXT" "llvm-$LLVM_VER-LICENSE.TXT" \
    "$LLVM_LICENSE_SHA256"
cp "$DL/llvm-$LLVM_VER-LICENSE.TXT" "$DEPS/llvm-ar/LICENSE.TXT"
PACK=$DEPS/llvm-ar
VERSION=$LLVM_VER
