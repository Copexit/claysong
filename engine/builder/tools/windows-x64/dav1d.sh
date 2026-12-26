#!/bin/bash
# dav1d for the Windows game: <folder>/include/dav1d, lib/libdav1d.a and dav1d-COPYING.
# The Windows FFmpeg (windows-x64/ffmpeg.sh) has no AV1 decoder, so without it the game's AV1 movies go to Media Foundation, the software decoder of
# Microsoft's AV1 Video Extension (a Store download where it is missing), and stutter behind their sound. With
# it, host/dav1d_av1.c decodes them, as dav1d does on Linux. Built with llvm-mingw (the builder's own compiler: CLAYSONG_MINGW),
# static, from the same dav1d release and source tree as linux-x64/ffmpeg (pins.sh). Runs on Linux or in MSYS2.
#
#   CLAYSONG_MINGW=<llvm-mingw folder> builder/tools/windows-x64/dav1d.sh <folder>
#
# Part of windows-x64/ffmpeg, which runs it (builder/tools/make.sh windows-x64/ffmpeg). CI builds no dav1d: the Windows
# builder gets it from tools.lock's ffmpeg, and the release's Windows build checks that package's dav1d under Wine.
#
# Needs meson, ninja and nasm 2.15 or newer (--reproducible: no time stamps in its objects). Prints the SHA-256 of the library
# it made: the same pins, llvm-mingw and nasm give the same file.
set -euo pipefail
cd "$(dirname "$0")/../../.."
MINGW=${CLAYSONG_MINGW:?set CLAYSONG_MINGW to an llvm-mingw folder (the ucrt-x86_64 build)}
OUT=${1:?usage: builder/tools/windows-x64/dav1d.sh <folder>}
# (the pins and lib.sh's tree_is, which pins a tag archive by what it unpacks to: one copy of each)
# shellcheck source=builder/tools/pins.sh
. builder/tools/pins.sh
# shellcheck source=builder/tools/lib.sh
. builder/tools/lib.sh
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
for t in meson ninja nasm; do command -v "$t" >/dev/null || { echo "dav1d.sh: $t is needed"; exit 1; }; done
CC=$MINGW/bin/x86_64-w64-mingw32-clang
[ -x "$CC" ] || [ -x "$CC.exe" ] || { echo "dav1d.sh: no x86_64-w64-mingw32-clang in $MINGW/bin"; exit 1; }

# (VideoLAN's GitLab first, then its GitHub mirror of the same tag when GitLab cannot be reached: the check below pins what
# either unpacks to, and both unpack to the same files. --retry-all-errors: a refused connection is retried too)
fetch_dav1d() { curl -fL --retry 5 --retry-all-errors --retry-delay 5 --proto '=https' -o "$WORK/dav1d.tar.gz" "$1"; }
fetch_dav1d "https://code.videolan.org/videolan/dav1d/-/archive/$DAV1D_VER/dav1d-$DAV1D_VER.tar.gz" ||
    { echo "dav1d.sh: code.videolan.org failed: trying the GitHub mirror"
      fetch_dav1d "https://github.com/videolan/dav1d/archive/refs/tags/$DAV1D_VER.tar.gz"; }
mkdir -p "$WORK/src" && tar -xzf "$WORK/dav1d.tar.gz" -C "$WORK/src" --strip-components=1
# (GitLab's tag archives are made on demand: pinned by what they unpack to. tree_is removes $DL/<download> when it differs)
DL=$WORK tree_is "$WORK/src" "$DAV1D_TREE" dav1d.tar.gz

# (no time stamps in the objects, so the same pins make the same library: clang's with -mno-incremental-linker-compatible,
# nasm's with --reproducible. nasm through a wrapper: dav1d's meson.build finds it with find_program, which keeps the
# program of a cross file's list and drops its arguments)
printf '#!/bin/sh\nexec "%s" --reproducible "$@"\n' "$(command -v nasm)" > "$WORK/nasm"
chmod +x "$WORK/nasm"
cat > "$WORK/cross.txt" <<EOF
[binaries]
c = '$CC'
ar = '$MINGW/bin/llvm-ar'
strip = '$MINGW/bin/llvm-strip'
windres = '$MINGW/bin/x86_64-w64-mingw32-windres'
nasm = '$WORK/nasm'

[built-in options]
c_args = ['-mno-incremental-linker-compatible']

[host_machine]
system = 'windows'
cpu_family = 'x86_64'
cpu = 'x86_64'
endian = 'little'
EOF
(cd "$WORK/src" && meson setup build --cross-file "$WORK/cross.txt" --prefix="$WORK/prefix" --libdir=lib \
    --buildtype=release --default-library=static -Denable_tools=false -Denable_tests=false -Denable_examples=false \
    -Db_ndebug=true && ninja -C build install)

mkdir -p "$OUT/lib" "$OUT/include"
cp -r "$WORK/prefix/include/dav1d" "$OUT/include/"
cp "$WORK/prefix/lib/libdav1d.a" "$OUT/lib/libdav1d.a"
cp "$WORK/src/COPYING" "$OUT/dav1d-COPYING"   # (BSD 2-clause: shipped with the library)
echo "dav1d $DAV1D_VER for Windows: $OUT"
sha256sum "$OUT/lib/libdav1d.a"
