#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Claysong, 2026-12-11. Host-side smoke test of the on-device toolchain.
# 1. ELF checks of $OUT/libllvm_exec.so (aarch64, bionic linker64, no libc++_shared, 16 KiB page alignment).
# 2. If QEMU (qemu-aarch64) is given: runs $D/llvm-static (the SAME objects relinked -static, relinked below on first use,
#    because a dynamic bionic binary needs /system/bin/linker64 which the host lacks) as clang / ld.lld / llvm-ar with
#    the unpacked claysong-toolchain.zip: C -> .o, LLVM IR (-x ir) -> .o, llvm-ar, a .so linked. The tools are wrappers
#    named clang / ld.lld / llvm-ar that run it with argv[0] = their own path, as the app's symlinks do on the phone
#    (clang execs ld.lld by that path, no binfmt needed).
#   D=<scratch dir> OUT=<out dir> QEMU=<qemu-aarch64> ./smoke.sh
set -euo pipefail
: "${D:?set D}"
OUT=${OUT:-$D/out}
B=$OUT/jniLibs/arm64-v8a/libllvm_exec.so
file "$B"
readelf -h "$B" | grep -q 'AArch64' && echo "ok: AArch64"
readelf -l "$B" | grep -q '/system/bin/linker64' && echo "ok: interpreter /system/bin/linker64"
echo "NEEDED: $(readelf -d "$B" | awk '/NEEDED/{gsub(/[\[\]]/,"",$5); printf "%s ", $5}')"
readelf -d "$B" | grep -q 'libc++_shared' && { echo "FAIL: libc++_shared.so is needed"; exit 1; }
readelf -lW "$B" | awk '$1=="LOAD" && $NF!="0x4000"{bad=1} END{exit bad}' && echo "ok: LOAD segments 16 KiB aligned"
grep -c 'clang version 19.1.7' <(strings "$B") >/dev/null && echo "ok: clang 19.1.7 string present"
[ -n "${QEMU:-}" ] || { echo "QEMU not set: ELF checks only"; exit 0; }

if [ ! -x "$D/llvm-static" ]; then
  cmd=$(cd "$D/llvm-android" && "${NINJA:-ninja}" -t commands bin/llvm | tail -1)
  cmd=${cmd/-o bin\/llvm /-static -o $D/llvm-static }
  (cd "$D/llvm-android" && nice -n 10 bash -c "$cmd")
fi
W=$D/smoke; rm -rf "$W"; mkdir -p "$W/tc" "$W/bin"
unzip -q "$OUT/assets/claysong-toolchain.zip" -d "$W/tc"
for t in clang ld.lld llvm-ar; do printf '#!/bin/sh\nexec "%s" -0 "$0" "%s" "$@"\n' "$QEMU" "$D/llvm-static" > "$W/bin/$t"; chmod +x "$W/bin/$t"; done
run() { "$@"; }
# same trick as the app: resource dir and linker forced, sysroot explicit
export CCC_OVERRIDE_OPTIONS="# +-resource-dir=$W/tc/lib/clang/19 +--ld-path=$W/bin/ld.lld"
CF=(--target=aarch64-linux-android30 --sysroot="$W/tc/sysroot" -fPIC -O1 -march=armv8.2-a)
run "$W/bin/clang" --version | head -1
cat > "$W/a.c" <<'C'
#include <stdint.h>
#include <stdio.h>
#include <arm_neon.h>
int64_t add_c(int64_t a, int64_t b) { return a + b; }
int hello(void) { uint8x16_t v = vdupq_n_u8(1); return printf("%d\n", (int)vaddvq_u8(v)); }
C
cat > "$W/b.ll" <<'L'
target triple = "aarch64-unknown-linux-android30"
declare i64 @add_c(i64, i64)
define i64 @f_ir(i64 %x) {
  %r = call i64 @add_c(i64 %x, i64 41)
  %q = udiv i64 %r, 3
  ret i64 %q
}
L
run "$W/bin/clang" "${CF[@]}" -c "$W/a.c" -o "$W/a.o"
run "$W/bin/clang" "${CF[@]}" -x ir -c "$W/b.ll" -o "$W/b.o"
run "$W/bin/llvm-ar" rcs "$W/libb.a" "$W/b.o"
run "$W/bin/clang" "${CF[@]}" -shared -Wl,-z,max-page-size=16384 -Wl,--no-undefined -o "$W/libsmoke.so" "$W/a.o" -Wl,--whole-archive "$W/libb.a" -Wl,--no-whole-archive
file "$W/a.o" "$W/b.o" "$W/libsmoke.so"
readelf -sW --dyn-syms "$W/libsmoke.so" | grep -E ' (add_c|f_ir|hello)$'
readelf -d "$W/libsmoke.so" | grep NEEDED
echo "SMOKE OK"
