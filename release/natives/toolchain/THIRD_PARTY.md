# Claysong on-device toolchain: third-party components

Adapted from Recompia's tools/android/ondevice/THIRD_PARTY.md (GPL-3.0-or-later), reduced to what this toolchain ships.

| Component | Version | License | Source | Shipped as |
|---|---|---|---|---|
| LLVM: clang, lld, llvm-ar (one multicall executable `libllvm_exec.so`) | 19.1.7 | Apache-2.0 WITH LLVM-exception | https://github.com/llvm/llvm-project/releases/download/llvmorg-19.1.7/llvm-project-19.1.7.src.tar.xz (sha256 82401fea7b79d0078043f7598b835284d6650a75b93e64b6f761ea7b63097501, GPG signature by Tobias Hieta D574BD5D1D0E98895E3BF90044F2485E45D59042 verified) | cross-built with NDK r28c (`scripts/build-llvm.sh`): Release, AArch64 only, `LLVM_TOOL_LLVM_DRIVER_BUILD=ON`, no zlib/zstd/terminfo/libxml2, libc++ static, stripped |
| libc++ / libc++abi (statically linked into `libllvm_exec.so`) | NDK r28c | Apache-2.0 WITH LLVM-exception | NDK r28c | inside the executable |
| clang resource headers (`lib/clang/19/include`) | 19.1.7 | Apache-2.0 WITH LLVM-exception | same as LLVM | from the same build (`clang-resource-headers`) |
| Android NDK sysroot: bionic headers, API 30 stub libraries (libc, libm, libdl, liblog), crt objects | NDK r28c (28.2.13676358) | BSD-2-Clause / BSD-3-Clause / Apache-2.0 (bionic, see `NOTICE.ndk`); Linux UAPI headers GPL-2.0-only WITH Linux-syscall-note | Android SDK `ndk;28.2.13676358` | copied by `scripts/make-sysroot.sh` (arm64 only, no C++ headers) |
| compiler-rt builtins (`libclang_rt.builtins-aarch64-android.a`), libunwind (`libunwind.a`) | NDK r28c (clang 19.0.1, r530567e) | Apache-2.0 WITH LLVM-exception | NDK r28c | copied by `scripts/make-sysroot.sh`; linked into the game library the phone builds (the LLVM exception waives attribution for that) |
| Build recipe (scripts/) | Recompia, modified | GPL-3.0-or-later | Recompia tools/android/ondevice/ | see NOTICE |

Apache-2.0 requires shipping the license text: the app's About screen should include llvm/LICENSE.TXT from the
llvm-project source and the NDK NOTICE (NOTICE.ndk). Not legal advice.
