# Prebuilt native libraries: provenance and licenses

The APK carries native libraries that are not built by this repository's Gradle build. They come from the
natives tarball (`natives.tar.zst`, see `.github/workflows/android.yml`). This file records where each one comes
from, how it was built and which license text in this folder covers it. SHA-256 values are of the files in the
v0.1.1 natives tarball (`jniLibs/arm64-v8a/`; tarball SHA-256
`983d6a6d2d99712c2332b8c12bcbfc8072ad72c13b8d75215a67ade0d53151c6`).

The build recipe is in this repository: [release/natives/build_natives.sh](../release/natives/build_natives.sh)
builds the first-party libraries, the libadrenotools hooks, the runtime archives and the tarball, and
[release/natives/toolchain/scripts/](../release/natives/toolchain/scripts/) builds and packs the on-device toolchain
(see [release/natives/README.md](../release/natives/README.md)).

## Turnip Vulkan driver (Mesa)

| File | SHA-256 | License |
|---|---|---|
| `libturnip_claysong.so` | `005f0417ac0e14a8d9b6ec3fd0fb187415d79b01b274e2537cdce10c6739d8ca` | MIT (`mesa-MIT.txt`, `mesa-license.rst`) |

- Source: Mesa `main` at `db6c407405a4353a1029704a344b565cf7f1fa48` (2026-11-06, 27.0.0-devel,
  https://gitlab.freedesktop.org/mesa/mesa), plus 14 Claysong commits ending at `1d818b8` ("ClaysongTurnip v6-D +
  opt-in TU_MULTI_TILE_SYSMEM_DRAWS"). The first of them applies the 9 patches of Anka Turnip 1.0.1
  (https://github.com/EddizEge/AnkaTurnip). The whole change against `db6c407` is in this folder as
  `turnip-claysong.patch` (`git diff db6c407 1d818b8`, 32 files; one hunk carries 1 line of leading context instead of 3).
- The driver text says `git-744dc92eb7`: the build pins the driver identity (`MESA_GIT_SHA1_OVERRIDE` and
  `-Dtu-build-id=772b1c4e5218f14cc360251852268555e619b45d`) so pipeline caches stay valid across rebuilds. It is not
  the source commit; the source is `1d818b8` above.
- Build: Android NDK r28c (28.2.13676358), `aarch64-linux-android34-clang`, meson cross file for aarch64 Android,
  `-Dbuildtype=release -Dplatforms=android -Dplatform-sdk-version=36 -Dandroid-stub=true -Dgallium-drivers=
  -Dvulkan-drivers=freedreno -Dfreedreno-kmds=kgsl -Dandroid-libbacktrace=disabled -Db_lto=false -Dllvm=disabled
  -Dzstd=disabled -Dexpat=disabled -Dvalgrind=disabled -Degl=disabled -Dopengl=false -Dgles1=disabled
  -Dgles2=disabled -Dglx=disabled -Dgbm=disabled -Dcpp_link_args=-static-libstdc++ -Dandroid-strict=false`,
  target `src/freedreno/vulkan/libvulkan_freedreno.so`, then `llvm-strip --strip-debug`.
- Some Mesa files carry other permissive licenses; `mesa-license.rst` (Mesa's `docs/license.rst`) lists them.

Not in the public natives set:
- `libturnip.so`: Anka Turnip 1.0.1 (Mesa `db6c407` + 9 patches, MIT, https://github.com/EddizEge/AnkaTurnip,
  zip SHA-256 `c9344a1f999b17e8bef453ec56ef187da2b0b261aa510982f0532353cf61082f`). Neither the app nor the engine loads
  it by name.
- Turnip builds without a recorded source and build recipe are not shipped (the CI refuses them).

## libadrenotools and its hooks

| File | SHA-256 |
|---|---|
| `libadrenotools.so` | `31a9edbb04a3d54d4ce71b1a35db6b848c380be1d3eb0ecbd4fb70e95abc0212` |
| `libhook_impl.so` | `3c6f77fc1f01afeb44d073a0cb3b708cb431f44dfcc8595258acfbd9d3b1d6ff` |
| `libmain_hook.so` | `9a6e61351dc8fbdef8225aa2f34f87de1904e0d2c79d3fa10d1bac3d59bbf8cd` |
| `libfile_redirect_hook.so` | `4de1fdffff874bc4f71188466be6f3515f822f16748c42a290d5fd3b5ea3a224` |
| `libgsl_alloc_hook.so` | `b459013654b48dcb43ae872046e176c299fa634aa0524095a1f5496a8ae3c793` |

- Source: https://github.com/bylaws/libadrenotools at `8fae8ce254dfc1344527e05301e43f37dea2df80` (2024-09-10), with
  its submodule `lib/linkernsbypass` at `aa3975893d83ef1bc84c321ec60c65fbf1287887`. Unmodified.
- Build: its own CMake project (targets `adrenotools`, `hook_impl`, `main_hook`, `file_redirect_hook`,
  `gsl_alloc_hook`), Android NDK r28c (28.2.13676358), arm64-v8a, then `llvm-strip --strip-debug`.
- License: BSD-2-Clause (`libadrenotools-BSD-2-Clause.txt`, `linkernsbypass-BSD-2-Clause.txt`).

## LLVM libc++

| File | SHA-256 | License |
|---|---|---|
| `libc++_shared.so` | `ab4e6c71b96b851de45a8a9bd86369e7dbc2130a44b3b4520564be94847910f2` | Apache-2.0 WITH LLVM-exception (`libcxx-Apache-2.0-WITH-LLVM-exception.txt`) |

- Copied unchanged from Android NDK r28c (28.2.13676358),
  `toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/lib/aarch64-linux-android/libc++_shared.so`.

## Game shim (`libclaysong_game_shim.so`)

- Built from this repository's `launcher/claysong-android/src/main/cpp-shim/claysong_game_shim.c` (GPL-3.0-or-later)
  with the NDK r28c clang: `--target=aarch64-linux-android30 -O2 -fPIC -shared -fuse-ld=lld -Wl,-z,max-page-size=16384
  -Wl,-z,now -landroid -llog -ldl`.

## On-device toolchain (`libllvm_exec.so`, `assets/claysong-toolchain.zip`)

The APK carries a small compiler toolchain so the phone can build the game library itself. Both files come from the
`ondevice-toolchain/` folder of the natives tarball.

| File | SHA-256 | License |
|---|---|---|
| `libllvm_exec.so` (`ondevice-toolchain/jniLibs/arm64-v8a/`) | `c8148cfac1b35859fb189c4338850a735f424827db1be23400c47f68fe5bafb9` | Apache-2.0 WITH LLVM-exception (`libcxx-Apache-2.0-WITH-LLVM-exception.txt`) |
| `claysong-toolchain.zip` (`ondevice-toolchain/assets/`) | `4c54f56bb4b67654db7b29e83d4dcfef404d40af427300ab1009bb1c7b7aa540` | mixed, see below and the zip's own `NOTICE` and `THIRD_PARTY.md` |

- `libllvm_exec.so`: one multicall executable for clang, lld and llvm-ar, LLVM 19.1.7, unmodified upstream source
  (https://github.com/llvm/llvm-project/releases/download/llvmorg-19.1.7/llvm-project-19.1.7.src.tar.xz, SHA-256
  `82401fea7b79d0078043f7598b835284d6650a75b93e64b6f761ea7b63097501`). Cross-built with NDK r28c: Release, AArch64
  target only, `LLVM_TOOL_LLVM_DRIVER_BUILD=ON`, no zlib/zstd/terminfo/libxml2, libc++ linked statically (NDK r28c,
  Apache-2.0 WITH LLVM-exception), stripped. The build recipe,
  [release/natives/toolchain/scripts/build-llvm.sh](../release/natives/toolchain/scripts/build-llvm.sh), is derived
  from Recompia's `tools/android/ondevice/` scripts (GPL-3.0-or-later, https://github.com/Dittobyte/Recompia); the
  sysroot comes from `make-sysroot.sh` and the zip from `package.sh` in the same folder.
- `claysong-toolchain.zip` holds:
  - the clang 19.1.7 resource headers (`lib/clang/19/include`, Apache-2.0 WITH LLVM-exception);
  - an Android NDK r28c (28.2.13676358) arm64 sysroot: bionic headers, API 30 stub libraries, crt objects, libc++ and
    libc++abi static archives, compiler-rt builtins and libunwind (BSD-2-Clause / BSD-3-Clause / Apache-2.0, see
    `NOTICE.ndk` in the zip; Linux UAPI headers GPL-2.0-only WITH Linux-syscall-note), copied unchanged from the NDK;
  - prebuilt runtime archives built from the engine source published with the same release (GPL-3.0-or-later):
    `runtime/libclaysong_rs.a` (the engine's Rust crates, `cargo build --locked --profile game -p claysong-rs
    --target aarch64-linux-android`, Rust 1.99.1), `runtime/libclaysong_host.a` (the engine's host C sources) and
    `runtime/libclaysong_tp.a` (libopus 1.5.2 and the zstd decoder, BSD-3-Clause, from the engine's `third_party/`);
  - engine source files the phone build reads (`tree/`, GPL-3.0-or-later, the same files as in the engine source).
  No game data is in the zip.

## Compiled into the engine libraries (`libclaysong_vk.so`, `libclaysong_builder.so`)

These are built from the engine source snapshot published with each release (GPL-3.0-or-later). Third-party code
compiled into them, with the texts in this folder:

- sirit (SPIR-V emitter, `gpu/vk/sirit/`): sirit v1.0.5 with Eden's mesh shader patch. Every source file is
  BSD-3-Clause (`sirit-BSD-3-Clause.txt`); the folder also carries Eden's AGPL-3.0 (`sirit-AGPL-3.0.txt`) and
  GPL-3.0 license files. The release treats the folder as AGPL-3.0 at most, see `release/ATTRIBUTION.md`.
- AMD FidelityFX: the FSR API headers (`third_party/fidelityfx/`, MIT, `fidelityfx-api-MIT.txt`) and the FSR 3.1
  GPU sources (`third_party/fidelityfx-sdk/`, MIT, `fidelityfx-sdk-MIT.txt`). No AMD binaries are shipped.
- Snapdragon Game Super Resolution (SGSR 1 and 2 shaders, `gpu/vk/vk_sgsr*.inc`): BSD-3-Clause
  (`sgsr-BSD-3-Clause.txt`).
