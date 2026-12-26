#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Based on Recompia tools/android/ondevice/make-sysroot.sh (GPL-3.0-or-later), credited in ../NOTICE.
# Modified for Claysong, 2026-12-11 (GPL-3 section 5a): C-only sysroot (no libc++ headers, no libc++_shared.so: the phone
# compiles C and LLVM IR only), with what linking libclaysong.so on the phone needs (the app build's flags: -static-libstdc++,
# -landroid -laaudio -lmediandk -llog -ldl -lm -lz, crt_pad_segment.o), adds the NDK NOTICE file.
# The target files the phone's clang compiles and links against, from the NDK r28c (API 30, arm64 only):
#   $D/stage/toolchain/sysroot/usr/include           bionic headers (other ABIs' folders and c++/ dropped)
#   $D/stage/toolchain/sysroot/usr/lib/aarch64-linux-android/30/   crt objects and the stub libraries
#   $D/stage/toolchain/lib/clang/19/include          clang's own headers (arm_neon.h, ...) from OUR clang build (same version)
#   $D/stage/toolchain/lib/clang/19/lib/linux/       compiler-rt builtins + libunwind from the NDK
# Run after build-llvm.sh (it needs $D/llvm-android/lib/clang/19/include).
set -euo pipefail
: "${D:?set D}" "${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME}"
API=30
P=$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64
T=$D/stage/toolchain
rm -rf "$T"
mkdir -p "$T/sysroot/usr/lib/aarch64-linux-android/$API" "$T/lib/clang/19/lib/linux/aarch64"
(cd "$P/sysroot/usr" && tar -cf - --exclude=include/arm-linux-androideabi --exclude=include/i686-linux-android \
   --exclude=include/x86_64-linux-android --exclude=include/riscv64-linux-android --exclude=include/c++ include) | tar -xf - -C "$T/sysroot/usr"
L=$P/sysroot/usr/lib/aarch64-linux-android
for f in crtbegin_so.o crtend_so.o crtbegin_dynamic.o crtend_android.o crt_pad_segment.o libc.so libm.so libdl.so liblog.so \
  libandroid.so libaaudio.so libmediandk.so libz.so libc++.a; do
  cp "$L/$API/$f" "$T/sysroot/usr/lib/aarch64-linux-android/$API/"
done
cp "$L/libc++_static.a" "$L/libc++abi.a" "$T/sysroot/usr/lib/aarch64-linux-android/"
cp -a "$D/llvm-android/lib/clang/19/include" "$T/lib/clang/19/"
cp "$P/lib/clang/19/lib/linux/libclang_rt.builtins-aarch64-android.a" "$T/lib/clang/19/lib/linux/"
cp "$P/lib/clang/19/lib/linux/aarch64/libunwind.a" "$T/lib/clang/19/lib/linux/aarch64/"
cp "$ANDROID_NDK_HOME/NOTICE" "$T/NOTICE.ndk"
du -sh "$T/sysroot" "$T/lib/clang"
