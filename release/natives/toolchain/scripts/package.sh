#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Based on Recompia tools/android/ondevice/package.sh (GPL-3.0-or-later), credited in ../NOTICE.
# Modified for Claysong, 2026-12-11 (GPL-3 section 5a): toolchain + the game build's kit (no Python or driver), a .zip
# (java.util.zip unpacks it on the phone; AAPT stores .zip as is), our NOTICE/THIRD_PARTY inside, names claysong-*.
# Packs the on-device game build for the APK (run build-llvm.sh and make-sysroot.sh first):
# Laid out as the app's Gradle takes it (build.gradle.kts, property ondeviceToolchainDir, default this out/):
#   $OUT/jniLibs/arm64-v8a/libllvm_exec.so   clang + lld + llvm-ar (one multicall executable, picked by argv[0])
#   $OUT/assets/claysong-toolchain.zip       unpacked by the app to <filesDir>/toolchain:
#                                       sysroot/, lib/clang/19/            (the compiler's target files)
#                                       runtime/libclaysong_{host,tp,rs}.a (the engine, linked into the game library)
#                                       tree/host/*.c, tree/game/...       (what the lift reads of the engine tree)
#                                       pgo/lifted.profdata, lifted_order.txt, hot_units.txt (the measured profile
#                                         of "Optimize for this phone", from $PGO; +9.0 MB in the zip, 65 MB unpacked)
#   $OUT/assets/claysong-toolchain.version   sha256 of the archive (the app re-unpacks when it changes)
#   D=<scratch dir> OUT=<out dir> RUNTIME=<dir with the 3 archives> TREE=<claysong source tree> [PGO=<dir>] ./package.sh
#   (PGO: a folder with the measured profile of the lifted units the phone's lift makes; unset: no optimized build)
set -euo pipefail
: "${D:?set D}" "${RUNTIME:?set RUNTIME}" "${TREE:?set TREE}"
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${OUT:-$D/out}
T=$D/stage/toolchain
for f in "$D/llvm/bin/llvm" "$T/sysroot/usr/include/stdio.h" "$T/lib/clang/19/include/stddef.h" \
  "$RUNTIME/libclaysong_host.a" "$RUNTIME/libclaysong_tp.a" "$RUNTIME/libclaysong_rs.a" "$TREE/game/sites/sites.toml"; do
  [ -e "$f" ] || { echo "missing $f: run the build scripts first" >&2; exit 1; }
done
mkdir -p "$OUT/jniLibs/arm64-v8a" "$OUT/assets"
cp "$D/llvm/bin/llvm" "$OUT/jniLibs/arm64-v8a/libllvm_exec.so"
cp "$HERE/../NOTICE" "$HERE/../THIRD_PARTY.md" "$T/"
rm -rf "$T/runtime" "$T/tree" "$T/pgo"
mkdir -p "$T/runtime"
# (the Rust archive without its debug info: the linker strips it anyway, the output is the same)
cp -L "$RUNTIME/libclaysong_host.a" "$RUNTIME/libclaysong_tp.a" "$T/runtime/"
"${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-strip" --strip-debug \
  -o "$T/runtime/libclaysong_rs.a" "$RUNTIME/libclaysong_rs.a"
[ -f "$RUNTIME/lifted_order.txt" ] && cp "$RUNTIME/lifted_order.txt" "$T/runtime/"
if [ -n "${PGO:-}" ]; then
  mkdir -p "$T/pgo"
  cp "$PGO/lifted.profdata" "$PGO/lifted_order.txt" "$PGO/hot_units.txt" "$T/pgo/"
fi
# the lift's tree data (lift::whole::host::Host::read and sites::Tables): host/*.c, game/*.c, the site tables, locations.rs
(cd "$TREE" && find host game -maxdepth 1 -name '*.c'; find game/sites game/mods -name sites.toml 2>/dev/null
 echo game/crates/game-core/src/locations.rs) | sort | while read -r f; do mkdir -p "$T/tree/$(dirname "$f")"; cp "$TREE/$f" "$T/tree/$f"; done
# (runtime/ is checked by the engine build: libclaysong_rs.a carries the cargo registry paths that libclaysong.so has too)
if grep -rlaE --exclude-dir=runtime "$HOME/" "$T" | head -5 | grep .; then echo "error: a home path is in the files above" >&2; exit 1; fi
# reproducible: fixed times, sorted names, no extra fields
find "$T" -exec touch -h -d @1700000000 {} +
Z=$OUT/assets/claysong-toolchain.zip
rm -f "$Z"
(cd "$T" && find . -type f -o -type l | sed 's|^\./||' | LC_ALL=C sort | zip -q -X -9 "$Z" -@)
sha256sum "$Z" | cut -d' ' -f1 > "$OUT/assets/claysong-toolchain.version"
ls -lR "$OUT"
echo "unpacked toolchain: $(du -sh "$T" | cut -f1)"
