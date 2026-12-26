# shellcheck shell=bash disable=SC2034   # (PACK and VERSION: make.sh reads them)
# windows-x64/ffmpeg (builder/tools/make.sh): dav1d (windows-x64/dav1d.sh) and FFmpeg's libavcodec, libswscale,
# libswresample and libavutil, static and LGPL, VP8 and VP9 (AV1 is dav1d's, host/dav1d_av1.c), with their licenses, in one
# prefix as linux-x64/ffmpeg's: cross-built with llvm-mingw's Linux build for the GNU ABI the game links with: lib*.a, no
# MSVC runtime asked for. Their objects carry no time stamps, so the same pins give the same archive.
W=$WINDOWS_DEPS
mingw_linux   # (MINGW)
F=$W/ffmpeg
rm -rf "$F" && mkdir -p "$F"
CLAYSONG_MINGW=$MINGW "$TOOLS/windows-x64/dav1d.sh" "$F"
fetch "https://ffmpeg.org/releases/ffmpeg-$FFMPEG_VER.tar.xz" ffmpeg.tar.xz "$FFMPEG_SHA256"
rm -rf "$W/src-ffmpeg" && mkdir -p "$W/src-ffmpeg"
tar -xJf "$DL/ffmpeg.tar.xz" -C "$W/src-ffmpeg" --strip-components=1
# (nasm through a wrapper with --reproducible: its COFF objects' time stamps, else each build's libraries differ)
printf '#!/bin/sh\nexec "%s" --reproducible "$@"\n' "$(command -v nasm)" > "$W/nasm"
chmod +x "$W/nasm"
# (as linux-x64/ffmpeg's, for x86_64-w64-mingw32: the decoders the game uses and nothing that finds a library by
# itself; w32threads named, as --disable-autodetect drops it, so VP9 decodes on several threads. No stripping: llvm-strip
# -x, which FFmpeg runs on each nasm object, takes their global symbols from a win64 one, and the game's linking misses
# every x86 function of swscale)
(cd "$W/src-ffmpeg" && ./configure --prefix="$F" --target-os=mingw32 --arch=x86_64 --enable-cross-compile \
    --cc="$MINGW/bin/x86_64-w64-mingw32-clang" --cxx="$MINGW/bin/x86_64-w64-mingw32-clang++" --ar="$MINGW/bin/llvm-ar" \
    --ranlib="$MINGW/bin/llvm-ranlib" --nm="$MINGW/bin/llvm-nm" --disable-stripping \
    --extra-cflags=-mno-incremental-linker-compatible --x86asmexe="$W/nasm" \
    --enable-static --disable-shared --disable-programs --disable-doc --disable-network --disable-autodetect \
    --disable-everything --disable-avformat --disable-avfilter --disable-avdevice \
    --enable-avcodec --enable-swscale --enable-swresample --enable-avutil --enable-w32threads \
    --enable-decoder=vp8,vp9 --enable-parser=vp8,vp9,av1 \
    && make -j"$JOBS" && make install)
rm -rf "$F/share" "$F/lib/pkgconfig" "$W/src-ffmpeg"
for l in avcodec swscale swresample avutil; do
    [ -f "$F/lib/lib$l.a" ] || { echo "windows-x64/ffmpeg: FFmpeg made no lib$l.a"; exit 1; }
done
# (FFmpeg's licenses at its tag, checked by their SHA-256 as every download: pins.sh)
fetch "https://raw.githubusercontent.com/FFmpeg/FFmpeg/n$FFMPEG_VER/COPYING.LGPLv2.1" "ffmpeg-$FFMPEG_VER-COPYING.LGPLv2.1" \
    "$FFMPEG_LGPL_SHA256"
fetch "https://raw.githubusercontent.com/FFmpeg/FFmpeg/n$FFMPEG_VER/LICENSE.md" "ffmpeg-$FFMPEG_VER-LICENSE.md" \
    "$FFMPEG_LICENSE_SHA256"
cp "$DL/ffmpeg-$FFMPEG_VER-COPYING.LGPLv2.1" "$F/FFmpeg-COPYING.LGPLv2.1"
cp "$DL/ffmpeg-$FFMPEG_VER-LICENSE.md" "$F/FFmpeg-LICENSE.md"
PACK=$F
VERSION=$FFMPEG_VER-dav1d-$DAV1D_VER
